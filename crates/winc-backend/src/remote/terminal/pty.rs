//! 远端主机上的一侧：打开伪终端，在其中运行命令，在它和标准输入输出之间传送字节。

// 伪终端只能经 libc 打开和设置。
#![allow(unsafe_code)]

use std::ffi::{CStr, OsStr, OsString};
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command};
use std::thread;
use std::time::{Duration, Instant};

use super::{INPUT, RESIZE, START, TerminalSize};

/// 一次读取的最大字节数（64 KiB，常见的管道缓冲区大小）。
const CHUNK: usize = 64 << 10;

/// 命令结束后最多再读取的字节数（256 KiB）：大于系统为伪终端保留的输出，命令的输出不会缺少，留在
/// 后台不断输出的程序也不会使终端一直不结束。
const LAST_OUTPUT: usize = 256 << 10;

/// 命令被信号结束时的退出码，与 `ssh` 相同。
const SIGNALLED: u8 = 255;

/// 挂断终端后等待程序退出的时间（毫秒），与本机的终端相同。
const HANGUP_GRACE: Duration = Duration::from_millis(500);

/// 挂断终端后查询程序是否已退出的间隔（毫秒）。
const HANGUP_POLL: Duration = Duration::from_millis(5);

/// 打开伪终端的最多次数。
const OPEN_TRIES: u64 = 5;

/// 作为 `winc-server terminal` 运行：从标准输入读取消息，直到命令结束或标准输入结束，返回退出码。
/// 消息和输出的格式见 [`open_terminal`](super::open_terminal) 所在的模块。
pub fn serve_terminal() -> u8 {
    serve().unwrap_or_else(|error| {
        // 标准错误用于报告字节数，说明写到终端的输出中。
        let _ = write!(io::stdout(), "winc-server: {error}\r\n");
        1
    })
}

fn serve() -> io::Result<u8> {
    // 连接的服务进程取消命令时强制结束命令所在的进程组。离开那个组，才能在标准输入结束后自己
    // 挂断终端。失败时留在组中，由系统挂断。
    // SAFETY: 三个调用都不访问内存，只改变本进程所在的进程组。
    unsafe { libc::setpgid(0, libc::getpgid(libc::getppid())) };
    // 直接读写描述符：`poll` 看不到标准库缓冲区中的字节，输出也不需要按行缓冲。
    let mut input = File::from(io::stdin().as_fd().try_clone_to_owned()?);
    let mut output = File::from(io::stdout().as_fd().try_clone_to_owned()?);
    let mut buf = vec![0; CHUNK];
    let mut received = Vec::new();
    let (size, command) = loop {
        if let Some((START, body)) = next_message(&mut received)
            && let Some((size, command)) = body.split_first_chunk()
        {
            break (decode_size(size), OsStr::from_bytes(command).to_owned());
        }
        match input.read(&mut buf)? {
            0 => return Ok(SIGNALLED),
            n => received.extend_from_slice(&buf[..n]),
        }
    };
    // 命令结束时管道的写端关闭，`poll` 随之返回。
    let (ended, running) = io::pipe()?;
    let (mut master, mut child) = start(size, &command)?;
    let shell = child.id().cast_signed();
    thread::spawn(move || {
        wait_exit(shell);
        drop(running);
    });
    let finished = relay(
        (&mut input, received),
        &mut output,
        &mut master,
        ended.as_fd(),
    );
    if !has_ended(ended.as_fd()) {
        hang_up(master, shell, ended.as_fd());
    }
    let status = child.try_wait()?;
    Ok(match (finished?, status.and_then(|status| status.code())) {
        (true, Some(code)) => code as u8,
        _ => SIGNALLED,
    })
}

/// 在标准输入输出和伪终端 `master` 之间传送字节，`received` 是已从 `input` 读出的部分。命令结束、
/// 最后的输出写完时返回真，标准输入先结束时返回假。`ended` 见 [`has_ended`]。
fn relay(
    (input, mut received): (&mut File, Vec<u8>),
    output: &mut File,
    master: &mut File,
    ended: BorrowedFd<'_>,
) -> io::Result<bool> {
    let mut buf = vec![0; CHUNK];
    let mut pending = Vec::new();
    // 从端都关闭之后不再等待伪终端，只等命令结束。
    let mut open = true;
    loop {
        while let Some((kind, body)) = next_message(&mut received) {
            match (kind, body.first_chunk()) {
                (INPUT, _) => pending.extend_from_slice(&body),
                (RESIZE, Some(size)) => set_size(master, decode_size(size)),
                _ => {}
            }
        }
        let events = match pending.is_empty() {
            true => libc::POLLIN,
            false => libc::POLLIN | libc::POLLOUT,
        };
        let fds = [
            Some((input.as_fd(), libc::POLLIN)),
            open.then_some((master.as_fd(), events)),
            Some((ended, libc::POLLIN)),
        ];
        let [from_input, from_master, exited] = poll(fds, -1)?;
        if from_input != 0 {
            match input.read(&mut buf)? {
                0 => return Ok(false),
                n => received.extend_from_slice(&buf[..n]),
            }
        }
        if from_master & libc::POLLOUT != 0
            && let Ok(n) = master.write(&pending)
        {
            pending.drain(..n);
            io::stderr().write_all(&(n as u32).to_le_bytes())?;
        }
        if exited != 0 {
            let mut left = LAST_OUTPUT;
            while left > 0
                && let Ok(n @ 1..) = master.read(&mut buf)
            {
                output.write_all(&buf[..n])?;
                left = left.saturating_sub(n);
            }
            return Ok(true);
        }
        if from_master & !libc::POLLOUT != 0 {
            match master.read(&mut buf) {
                Ok(n @ 1..) => output.write_all(&buf[..n])?,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                // 从端都关闭时 Linux 上返回 `EIO`，macOS 上读到结尾。
                _ => open = false,
            }
        }
    }
}

/// 等到进程 `shell` 结束，不回收它：回收之前它的进程号不会分配给别的程序。
fn wait_exit(shell: libc::pid_t) {
    // SAFETY: `siginfo_t` 是普通的 C 结构体，全零是合法的值，`waitid` 只写入这个本地变量。
    unsafe {
        let mut info: libc::siginfo_t = std::mem::zeroed();
        let options = libc::WEXITED | libc::WNOWAIT;
        while libc::waitid(libc::P_PID, shell as _, &mut info, options) < 0
            && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted
        {}
    }
}

/// 命令是否已经结束：结束时管道 `ended` 的写端关闭。
fn has_ended(ended: BorrowedFd<'_>) -> bool {
    poll([Some((ended, libc::POLLIN))], 0).is_ok_and(|[ended]| ended != 0)
}

/// 挂断终端：通知 `shell` 所在的进程组和前台的进程组，到期仍未退出的强制结束。`shell` 尚未回收。
fn hang_up(master: File, shell: libc::pid_t, ended: BorrowedFd<'_>) {
    // SAFETY: `tcgetpgrp` 只查询，主端的描述符有效。
    let job = unsafe { libc::tcgetpgrp(master.as_raw_fd()) };
    // 开着作业控制的 shell 把前台的程序放在单独的进程组中。
    let job = (job > 1 && job != shell).then_some(job);
    signal_group(shell, libc::SIGHUP);
    if let Some(job) = job {
        signal_group(job, libc::SIGHUP);
    }
    drop(master);
    let deadline = Instant::now() + HANGUP_GRACE;
    while !has_ended(ended) || job.is_some_and(|job| signal_group(job, 0)) {
        if Instant::now() >= deadline {
            signal_group(shell, libc::SIGKILL);
            if let Some(job) = job {
                // SAFETY: `getsid` 只查询，没有这个进程时返回 -1。
                let session = unsafe { libc::getsid(job) };
                // 在别的会话中时，这个号码已经分配给别的程序。
                if session < 0 || session == shell {
                    signal_group(job, libc::SIGKILL);
                }
            }
            return;
        }
        thread::sleep(HANGUP_POLL);
    }
    // shell 退出后，同组的子进程仍可忽略挂断。保留组长的进程号直到宽限期结束。
    if signal_group(shell, 0) {
        thread::sleep(deadline.saturating_duration_since(Instant::now()));
        signal_group(shell, libc::SIGKILL);
    }
}

/// 向进程组 `group` 发信号，返回组中是否有进程。信号 0 只检查，不发送。
fn signal_group(group: libc::pid_t, signal: libc::c_int) -> bool {
    if group <= 1 {
        return false;
    }
    // SAFETY: `kill` 只发送信号，不访问内存。`group` 大于 1，取负后表示整个进程组。
    unsafe { libc::kill(-group, signal) == 0 }
}

/// 取出 `received` 开头的一条消息，返回类型和载荷。还不完整时返回 `None`。
fn next_message(received: &mut Vec<u8>) -> Option<(u8, Vec<u8>)> {
    let (&[kind, ref len @ ..], rest) = received.split_first_chunk::<5>()?;
    let len = u32::from_le_bytes(*len) as usize;
    let body = rest.get(..len)?.to_vec();
    received.drain(..5 + len);
    Some((kind, body))
}

fn decode_size(bytes: &[u8; 8]) -> TerminalSize {
    let [a, b, c, d, e, f, g, h] = *bytes;
    [[a, b], [c, d], [e, f], [g, h]].map(u16::from_le_bytes)
}

fn winsize([ws_col, ws_row, ws_xpixel, ws_ypixel]: TerminalSize) -> libc::winsize {
    libc::winsize {
        ws_row,
        ws_col,
        ws_xpixel,
        ws_ypixel,
    }
}

/// 在新的伪终端中由用户的 shell 运行 `command`，返回伪终端的主端和子进程。
///
/// 与 `sshd` 一样，shell 是新会话的首进程，以 `-c` 运行，留在当前目录（用户的主目录）。
fn start(size: TerminalSize, command: &OsStr) -> io::Result<(File, Child)> {
    let mut tries = 1;
    let (master, slave, name) = loop {
        match open(size) {
            // 负数是系统内核内部的错误码：macOS 上多个进程同时打开伪终端时偶尔返回，重试即可。
            Err(e) if tries < OPEN_TRIES && e.raw_os_error().is_some_and(|code| code < 0) => {
                thread::sleep(Duration::from_millis(5 * tries));
                tries += 1;
            }
            result => break result?,
        }
    };
    let shell = (std::env::var_os("SHELL"))
        .filter(|shell| !shell.is_empty())
        .unwrap_or_else(|| "/bin/sh".into());
    let mut shell = Command::new(shell);
    shell
        .arg("-c")
        .arg(command)
        // 引导脚本和服务进程不算外层的 shell。
        .env_remove("SHLVL")
        .stdin(slave.try_clone()?)
        .stdout(slave.try_clone()?)
        .stderr(slave);
    if std::env::var_os("SSH_CONNECTION").is_some() {
        shell.env("SSH_TTY", name);
    }
    // SAFETY: 闭包在 fork 之后的子进程中运行，只调用异步信号安全的 `setsid` 和 `ioctl`，不分配
    // 内存。此时描述符 0 已是从端。
    unsafe {
        shell.pre_exec(|| {
            check(libc::setsid())?;
            check(libc::ioctl(0, libc::TIOCSCTTY as _, 0))
        });
    }
    Ok((master, shell.spawn()?))
}

/// 打开一个伪终端，返回非阻塞的主端、从端和从端的路径。
fn open(size: TerminalSize) -> io::Result<(File, OwnedFd, OsString)> {
    let (mut master, mut slave) = (-1, -1);
    let mut name = [0u8; libc::PATH_MAX as usize];
    let mut size = winsize(size);
    // SAFETY: 两个描述符和尺寸指向本地变量，`name` 容得下系统中最长的路径，终端设置用默认值（空
    // 指针）。
    check(unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            name.as_mut_ptr().cast(),
            std::ptr::null_mut(),
            &raw mut size,
        )
    })?;
    // SAFETY: `openpty` 成功后两个描述符都是新打开的，只在这里接管一次。
    let (master, slave) = unsafe { (File::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };
    // SAFETY: `fcntl` 只设置这两个描述符的标志。`termios` 是普通的 C 结构体，全零是合法的值，
    // `tcgetattr` 成功后由 `tcsetattr` 写回。
    unsafe {
        check(libc::fcntl(
            master.as_raw_fd(),
            libc::F_SETFD,
            libc::FD_CLOEXEC,
        ))?;
        check(libc::fcntl(
            slave.as_raw_fd(),
            libc::F_SETFD,
            libc::FD_CLOEXEC,
        ))?;
        check(libc::fcntl(
            master.as_raw_fd(),
            libc::F_SETFL,
            libc::O_NONBLOCK,
        ))?;
        // 按行输入时退格删除整个字符。
        let mut termios: libc::termios = std::mem::zeroed();
        check(libc::tcgetattr(slave.as_raw_fd(), &mut termios))?;
        termios.c_iflag |= libc::IUTF8;
        check(libc::tcsetattr(slave.as_raw_fd(), libc::TCSANOW, &termios))?;
    }
    let name = CStr::from_bytes_until_nul(&name).map_or(&[][..], CStr::to_bytes);
    Ok((master, slave, OsString::from_vec(name.to_vec())))
}

/// 修改伪终端的尺寸，系统通知前台的程序。
fn set_size(master: &File, size: TerminalSize) {
    let size = winsize(size);
    // SAFETY: `TIOCSWINSZ` 读取一个 `winsize`，指向本地变量。
    unsafe { libc::ioctl(master.as_raw_fd(), libc::TIOCSWINSZ, &size) };
}

/// 等到 `fds` 中的一个描述符上有所等待的事件，返回各自的事件。`None` 不等待。`timeout` 是最长的
/// 等待时间（毫秒），-1 表示不限。
fn poll<const N: usize>(
    fds: [Option<(BorrowedFd<'_>, i16)>; N],
    timeout: libc::c_int,
) -> io::Result<[i16; N]> {
    let mut fds = fds.map(|fd| libc::pollfd {
        fd: fd.map_or(-1, |(fd, _)| fd.as_raw_fd()),
        events: fd.map_or(0, |(_, events)| events),
        revents: 0,
    });
    // SAFETY: 指针和个数来自同一个数组，其中的描述符在调用期间保持打开。
    match check(unsafe { libc::poll(fds.as_mut_ptr(), N as libc::nfds_t, timeout) }) {
        Err(error) if error.kind() != io::ErrorKind::Interrupted => Err(error),
        _ => Ok(fds.map(|fd| fd.revents)),
    }
}

/// 系统调用返回负数时转换为错误。
fn check(result: libc::c_int) -> io::Result<()> {
    match result {
        ..0 => Err(io::Error::last_os_error()),
        _ => Ok(()),
    }
}
