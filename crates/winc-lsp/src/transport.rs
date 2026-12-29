//! 标准输入输出的帧格式与服务器进程的管道。
//!
//! 服务器可以是本机的子进程（[`Process`]），也可以是调用方启动的其他进程，例如经连接在远端
//! 运行的命令（[`Spawned`]）；两者都经 [`Control`] 检查退出和终止。

use std::collections::VecDeque;
use std::io::{self, BufRead, Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;

use crate::RemoteFiles;

/// 接收的单帧消息头上限（8 KiB）。
///
/// 常见报头只包含长度和类型。留出附加字段的空间，同时限制缺失结束空行时读取的数据量。
const MAX_HEADER: u64 = 8 << 10;
/// 接收的单帧正文上限（64 MiB）。
///
/// 诊断与补全可能一次返回许多条目。限制缓冲区的开销，同时允许接收较大的正常响应。
const MAX_MESSAGE: u64 = 64 << 20;
/// 两帧之间保留的正文缓冲区容量（64 KiB）。
///
/// 读过更大的消息后，在等待下一帧之前释放多余容量，使一次大响应不在空闲时持续占用内存。
/// 取值与每台服务器保留的标准错误上限相同，使空闲时的两块缓冲区处于同一量级。
const RETAINED_BODY: usize = 64 << 10;

/// 每台服务器保留的标准错误上限（64 KiB）。
///
/// 保留最近的输出供排查启动和运行问题。持续输出时移除最早的字节，使日志内存不随运行时间增长。
pub(crate) const LOG_BYTES: usize = 64 << 10;

/// 读取一帧的结果。
pub(crate) enum Frame {
    /// `body` 中是一条完整的正文。
    Message,
    /// 正文超过上限，已读出并丢弃。值为声明的正文长度（字节）。
    Skipped(u64),
    /// 帧前遇到文件结束。
    End,
}

/// 读取一帧，在 `body` 中写入按 `Content-Length` 定界的正文。
///
/// 正文超过上限时读出并丢弃该帧，连接仍可继续使用。帧之前以换行结尾的非报头行会被跳过，例如
/// 服务器的子进程写入标准输出的提示。
///
/// # Errors
///
/// 读取失败、报头无效或帧未读完时返回错误。
pub(crate) fn read(reader: &mut impl BufRead, body: &mut Vec<u8>) -> io::Result<Frame> {
    read_limited(reader, body, MAX_MESSAGE)
}

/// 按指定的正文上限（字节）读取一帧。
///
/// 帧的第一个报头字段之前，不是报头且以换行结尾的行被丢弃，并重新计算报头长度上限。
/// 已读到报头字段之后，无效的行返回错误。
///
/// # Errors
///
/// 读取失败、报头无效或帧未读完时返回错误。
fn read_limited(reader: &mut impl BufRead, body: &mut Vec<u8>, max: u64) -> io::Result<Frame> {
    read_with_overflow(reader, body, max, |_, _| Ok(()))
}

/// 超长帧可先由调用方流式读取，未读完的部分在下一帧之前丢弃。
///
/// # Errors
///
/// 读取失败、报头无效或帧未读完时返回错误。
pub(crate) fn read_with_overflow(
    reader: &mut impl BufRead,
    body: &mut Vec<u8>,
    max: u64,
    overflow: impl FnOnce(&mut dyn Read, u64) -> io::Result<()>,
) -> io::Result<Frame> {
    body.clear();
    body.shrink_to(RETAINED_BODY);
    let mut header = Vec::new();
    let mut reader = reader.take(MAX_HEADER);
    let mut length = None;
    let mut started = false;
    loop {
        header.clear();
        if reader.read_until(b'\n', &mut header)? == 0 {
            if reader.limit() == MAX_HEADER {
                return Ok(Frame::End);
            }
            return Err(invalid("Incomplete language server header"));
        }
        if started && header == b"\r\n" {
            break;
        }
        let Some(field) = std::str::from_utf8(&header)
            .ok()
            .filter(|line| line.is_ascii())
            .and_then(|line| line.strip_suffix("\r\n"))
            .and_then(|line| line.split_once(':'))
            .filter(|(name, _)| {
                if started {
                    !name.is_empty()
                        && name
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
                } else {
                    name.eq_ignore_ascii_case("Content-Length")
                        || name.eq_ignore_ascii_case("Content-Type")
                }
            })
        else {
            if started || !header.ends_with(b"\n") {
                return Err(invalid("Invalid language server header"));
            }
            reader.set_limit(MAX_HEADER);
            continue;
        };
        started = true;
        if field.0.eq_ignore_ascii_case("Content-Length") {
            let number = field.1.trim();
            if length.is_some() || !number.bytes().all(|b| b.is_ascii_digit()) {
                return Err(invalid("Invalid Content-Length"));
            }
            length = Some(
                number
                    .parse::<u64>()
                    .map_err(|_| invalid("Invalid Content-Length"))?,
            );
        }
    }
    let length = length.ok_or_else(|| invalid("Missing Content-Length"))?;
    let mut rest = reader.into_inner().take(length);
    // 声明的长度来自服务器，不据此预先分配：缓冲区只随实际到达的字节增长。
    let frame = if length > max {
        overflow(&mut rest, length)?;
        io::copy(&mut rest, &mut io::sink())?;
        Frame::Skipped(length)
    } else {
        rest.read_to_end(body)?;
        Frame::Message
    };
    if rest.limit() > 0 {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "Incomplete language server message",
        ));
    }
    Ok(frame)
}

/// 构造报头数据无效时的读取错误。
fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// 按 UTF-8 字节数写入帧头和正文，然后刷新写入缓冲区。
///
/// # Errors
///
/// 写入或刷新失败时返回管道错误。
pub(crate) fn write(writer: &mut impl Write, body: &str) -> io::Result<()> {
    write!(writer, "Content-Length: {}\r\n\r\n", body.len())?;
    writer.write_all(body.as_bytes())?;
    writer.flush()
}

/// 阻塞读取 `stderr` 直到结束，每读到一段数据就交给 `keep`。读取出错时同样结束。
pub(crate) fn read_chunks(mut stderr: impl Read, mut keep: impl FnMut(&[u8])) {
    /// 每次读取标准错误的缓冲区大小（8 KiB）。
    ///
    /// 取标准库 `BufReader` 目前的默认容量。标准错误只用于保留日志，不需要更大的单次读取。
    const CHUNK: usize = 8 << 10;
    let mut buffer = [0; CHUNK];
    loop {
        match stderr.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => keep(&buffer[..n]),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
}

/// 把 `chunk` 追加到日志 `log`，总量超过 [`LOG_BYTES`] 时移除最早的字节。
pub(crate) fn retain_tail(log: &mut VecDeque<u8>, chunk: &[u8]) {
    let excess = (log.len() + chunk.len()).saturating_sub(LOG_BYTES);
    log.drain(..excess.min(log.len()));
    log.extend(chunk);
}

/// 取出本机子进程的三个管道，与进程一起作为已启动的服务器。
///
/// # Errors
///
/// 进程缺少某个管道时返回错误。
pub(crate) fn local(process: Process) -> io::Result<Spawned> {
    process.piped()
}

/// 客户端连接服务器所需的设置。
#[derive(Debug, Clone)]
pub struct Setup {
    /// 项目根目录：本机命令的工作目录，以及客户端监视本机文件的起点。
    pub root: PathBuf,
    /// 发给服务器的根目录 URI。
    pub uri: String,
    /// 初始化请求中 `initializationOptions` 的 JSON 原文，调用方保证其为合法的 JSON。
    pub options: Option<String>,
    /// 服务器查询的设置（`workspace/configuration`）的 JSON 原文，为对象；调用方保证其为合法的
    /// JSON。运行中可以改用 [`crate::Client::configure`] 更新。
    pub settings: Option<String>,
    /// 服务器所在的远端主机，客户端经它监视服务器登记的文件模式。为 `None` 时监视本机的文件。
    pub remote: Option<Arc<dyn RemoteFiles>>,
    /// 初始化请求中告知服务器的客户端进程号（`processId`）。服务器在其他主机或其他进程号空间中
    /// 运行时为 `None`：服务器在它所在的系统中查不到这个进程号，会认为客户端已退出而自行结束。
    pub process_id: Option<u32>,
    /// 初始化握手的最长等待时间；为 `None` 时使用默认 15 秒。
    pub initialize_timeout: Option<std::time::Duration>,
}

impl Setup {
    /// 创建本机项目 `root`（绝对路径）的设置，由客户端监视文件并告知服务器本进程号。路径不能表示
    /// 为 URI 时返回 `None`。
    pub fn local(root: PathBuf, options: Option<String>) -> Option<Self> {
        let uri = crate::file_uri(&root)?;
        Some(Self {
            root,
            uri,
            options,
            settings: None,
            remote: None,
            process_id: Some(std::process::id()),
            initialize_timeout: None,
        })
    }
}

/// 启动服务器的方式。
pub enum Launch {
    /// 以项目根目录为工作目录启动的本机命令。
    Command(Command),
    /// 调用方已启动的进程。
    Spawned(Spawned),
}

/// 后台回收时中断管道操作。
pub(crate) type Interrupt = Box<dyn FnOnce() + Send>;

/// 可读的进程输出，支持在回收阶段中断本机套接字读取。
pub trait OutputReader: Read + Send {
    /// 返回用于唤醒阻塞读取的操作。
    ///
    /// # Errors
    ///
    /// 无法复制句柄时返回错误。
    fn interrupt(&self) -> io::Result<Option<Box<dyn FnOnce() + Send>>> {
        Ok(None)
    }
}

impl OutputReader for std::process::ChildStdout {}
impl OutputReader for std::process::ChildStderr {}
impl OutputReader for io::PipeReader {}

#[cfg(unix)]
impl OutputReader for std::os::unix::net::UnixStream {
    fn interrupt(&self) -> io::Result<Option<Box<dyn FnOnce() + Send>>> {
        let stream = self.try_clone()?;
        Ok(Some(Box::new(move || {
            let _ = stream.shutdown(std::net::Shutdown::Read);
        })))
    }
}

/// 调用方已启动的服务器：三个管道与进程的控制。
pub struct Spawned {
    /// 服务器的标准输入。
    pub stdin: Box<dyn Write + Send>,
    /// 服务器的标准输出。
    pub stdout: Box<dyn OutputReader>,
    /// 服务器的标准错误。
    pub stderr: Box<dyn OutputReader>,
    /// 检查退出与终止。
    pub control: Box<dyn Control>,
}

/// 服务器进程的退出与终止。
pub trait Control: Send {
    /// 本机进程号；不在本机运行时为 `None`。
    fn id(&self) -> Option<u32>;
    /// 已退出时返回退出状态，仍在运行时返回 `None`。
    ///
    /// # Errors
    ///
    /// 无法查询时返回错误。
    fn try_wait(&mut self) -> io::Result<Option<Exit>>;
    /// 等待退出并返回退出状态。
    ///
    /// # Errors
    ///
    /// 无法等待时返回错误。
    fn wait(&mut self) -> io::Result<Exit>;
    /// 终止服务器及其派生的进程；已终止时没有效果。
    fn kill(&mut self);
}

/// 服务器的退出状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Exit {
    /// 进程退出码，信号终止或连接中断时没有退出码。
    pub code: Option<i32>,
    /// 是否正常退出（退出码为 0）。
    pub success: bool,
    /// 用于错误说明的状态描述，例如 `exit status: 1`。
    pub text: String,
}

impl From<std::process::ExitStatus> for Exit {
    fn from(status: std::process::ExitStatus) -> Self {
        Self {
            code: status.code(),
            success: status.success(),
            text: status.to_string(),
        }
    }
}

/// 服务器子进程及其派生的进程，释放时一并终止并回收服务器。
///
/// Unix 上服务器自成一个进程组，终止时向整组发信号。Windows 上服务器位于作业对象中，
/// 终止作业即结束其中的全部进程；作业句柄关闭时其中的进程同样随之结束。
pub(crate) struct Process(
    /// 可取出管道或检查退出状态的子进程句柄。
    pub Child,
    /// 是否已经终止过。整组终止后不会再有进程加入，再次发信号只会作用于复用了组号的进程。
    bool,
    /// 服务器所在的作业对象；系统拒绝嵌套作业时为 `None`，此时只终止服务器进程本身。
    #[cfg(windows)]
    Option<std::os::windows::io::OwnedHandle>,
);

impl Process {
    /// 启动服务器，将标准输入、标准输出和标准错误接至管道。
    ///
    /// Unix 上为服务器建立独立进程组。Windows 上将挂起的进程加入作业后再恢复执行。
    ///
    /// # Errors
    ///
    /// 进程无法启动或无法创建管道时返回错误。
    pub fn spawn(command: &mut Command) -> io::Result<Self> {
        Self::spawn_with(command, Stdio::piped(), Stdio::piped(), Stdio::piped())
    }

    /// 三路管道使用独立的流，回收进程时可从监控线程中断读写。
    ///
    /// # Errors
    ///
    /// 无法创建套接字或启动进程时返回错误。
    #[cfg(unix)]
    pub(crate) fn rpc(command: &mut Command) -> io::Result<(Spawned, Option<Interrupt>)> {
        use std::os::fd::OwnedFd;
        use std::os::unix::net::UnixStream;

        struct Input(std::sync::Arc<UnixStream>);
        impl Write for Input {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                (&*self.0).write(bytes)
            }

            fn flush(&mut self) -> io::Result<()> {
                (&*self.0).flush()
            }
        }

        let (stdin, input) = UnixStream::pair()?;
        let stdin = std::sync::Arc::new(stdin);
        let cancel = std::sync::Arc::downgrade(&stdin);
        let (stdout, out) = UnixStream::pair()?;
        let (stderr, err) = UnixStream::pair()?;
        let process = Self::spawn_with(
            command,
            OwnedFd::from(input).into(),
            OwnedFd::from(out).into(),
            OwnedFd::from(err).into(),
        )?;
        Ok((
            Spawned {
                stdin: Box::new(Input(stdin)),
                stdout: Box::new(stdout),
                stderr: Box::new(stderr),
                control: Box::new(process),
            },
            Some(Box::new(move || {
                if let Some(stream) = cancel.upgrade() {
                    let _ = stream.shutdown(std::net::Shutdown::Write);
                }
            })),
        ))
    }

    /// 使用同步管道，监控线程可按工作线程取消尚未完成的读写。
    ///
    /// # Errors
    ///
    /// 无法创建管道或启动进程时返回错误。
    #[cfg(windows)]
    pub(crate) fn rpc(command: &mut Command) -> io::Result<(Spawned, Option<Interrupt>)> {
        let (input, stdin) = io::pipe()?;
        let (stdout, out) = io::pipe()?;
        let (stderr, err) = io::pipe()?;
        let process = Self::spawn_with(command, input.into(), out.into(), err.into())?;
        Ok((
            Spawned {
                stdin: Box::new(stdin),
                stdout: Box::new(stdout),
                stderr: Box::new(stderr),
                control: Box::new(process),
            },
            None,
        ))
    }

    /// 启动经管道通信的进程。
    ///
    /// # Errors
    ///
    /// 无法创建管道或启动进程时返回错误。
    #[cfg(not(any(unix, windows)))]
    pub(crate) fn rpc(command: &mut Command) -> io::Result<(Spawned, Option<Interrupt>)> {
        Ok((local(Self::spawn(command)?)?, None))
    }

    fn spawn_with(
        command: &mut Command,
        stdin: Stdio,
        stdout: Stdio,
        stderr: Stdio,
    ) -> io::Result<Self> {
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(command, 0);
        // 服务器在后台运行，不需要控制台窗口，也不接收发给应用控制台的 Ctrl+C。
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(
            command,
            windows_sys::Win32::System::Threading::CREATE_NEW_PROCESS_GROUP
                | windows_sys::Win32::System::Threading::CREATE_SUSPENDED
                | windows_sys::Win32::System::Threading::CREATE_NO_WINDOW,
        );
        let result = command.stdin(stdin).stdout(stdout).stderr(stderr).spawn();
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(
            command,
            windows_sys::Win32::System::Threading::CREATE_NO_WINDOW,
        );
        let child = result?;
        #[cfg(windows)]
        let job = match job_for(&child) {
            Ok(job) => job,
            Err(error) => {
                let mut child = child;
                let _ = child.kill();
                let _ = child.wait();
                return Err(error);
            }
        };
        Ok(Self(
            child,
            false,
            #[cfg(windows)]
            job,
        ))
    }

    /// 取出三个管道，与进程一起作为已启动的服务器。
    ///
    /// # Errors
    ///
    /// 进程缺少某个管道时返回错误。
    pub fn piped(mut self) -> io::Result<Spawned> {
        let missing = |name: &str| io::Error::other(format!("Missing server {name}"));
        let stdin = self.0.stdin.take().ok_or_else(|| missing("stdin"))?;
        let stdout = self.0.stdout.take().ok_or_else(|| missing("stdout"))?;
        let stderr = self.0.stderr.take().ok_or_else(|| missing("stderr"))?;
        Ok(Spawned {
            stdin: Box::new(stdin),
            stdout: Box::new(stdout),
            stderr: Box::new(stderr),
            control: Box::new(self),
        })
    }

    /// 终止服务器及其派生的进程。服务器已退出时，只结束仍在运行的派生进程。
    ///
    /// 只在首次调用时生效。
    #[allow(unsafe_code, reason = "按进程组或作业对象终止服务器及其派生的进程")]
    pub fn kill(&mut self) {
        if std::mem::replace(&mut self.1, true) {
            return;
        }
        #[cfg(not(unix))]
        let reaped = matches!(self.0.try_wait(), Ok(Some(_)));
        #[cfg(unix)]
        if let Ok(group) = libc::pid_t::try_from(self.0.id())
            && exited_without_reaping(self.0.id(), libc::WNOHANG).is_ok()
        {
            // SAFETY: 负的进程号指定该进程组。`kill` 只发送信号，不访问内存，失败时返回 -1。
            unsafe { libc::kill(-group, libc::SIGKILL) };
            let _ = self.0.kill();
        }
        #[cfg(windows)]
        if let Some(job) = &self.2 {
            use std::os::windows::io::AsRawHandle;
            // SAFETY: 作业句柄由当前对象持有，调用期间有效。
            unsafe {
                windows_sys::Win32::System::JobObjects::TerminateJobObject(job.as_raw_handle(), 1)
            };
        }
        #[cfg(not(unix))]
        if !reaped {
            let _ = self.0.kill();
        }
    }
}

impl Control for Process {
    fn id(&self) -> Option<u32> {
        Some(self.0.id())
    }

    fn try_wait(&mut self) -> io::Result<Option<Exit>> {
        #[cfg(unix)]
        if !self.1 {
            if !exited_without_reaping(self.0.id(), libc::WNOHANG)? {
                return Ok(None);
            }
            self.kill();
        }
        Ok(self.0.try_wait()?.map(Exit::from))
    }

    fn wait(&mut self) -> io::Result<Exit> {
        #[cfg(unix)]
        if !self.1 {
            exited_without_reaping(self.0.id(), 0)?;
            self.kill();
        }
        Ok(self.0.wait()?.into())
    }

    fn kill(&mut self) {
        Process::kill(self);
    }
}

impl Drop for Process {
    /// 终止服务器及其派生的进程，并等待服务器退出以回收进程。
    fn drop(&mut self) {
        self.kill();
        let _ = self.0.wait();
    }
}

/// 观察退出但保留组长的进程号，直到清理进程组后再由 `Child` 回收。
#[cfg(unix)]
#[allow(unsafe_code, reason = "观察退出但不回收子进程")]
fn exited_without_reaping(pid: u32, flags: libc::c_int) -> io::Result<bool> {
    loop {
        let mut info = std::mem::MaybeUninit::<libc::siginfo_t>::zeroed();
        // SAFETY: info 是可写的 siginfo_t，WNOWAIT 保留子进程身份。
        if unsafe {
            libc::waitid(
                libc::P_PID,
                pid,
                info.as_mut_ptr(),
                libc::WEXITED | libc::WNOWAIT | flags,
            )
        } == 0
        {
            // SAFETY: waitid 成功，非阻塞且没有可用状态时字段为零。
            return Ok(unsafe { info.assume_init_ref().si_pid() } != 0);
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

/// 尝试将挂起的进程放入随关闭终止的作业对象，随后恢复进程执行；嵌套作业受限时退回无作业运行。
#[cfg(windows)]
#[allow(unsafe_code, reason = "调用 Windows API 建立作业对象并放入服务器进程")]
fn job_for(child: &Child) -> io::Result<Option<std::os::windows::io::OwnedHandle>> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject,
    };

    let job = (|| {
        // SAFETY: 两个参数均可为空，表示默认的安全属性且不命名；失败时返回空句柄。
        let raw = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if raw.is_null() {
            return None;
        }
        // SAFETY: `raw` 是刚建立、未交给他处的有效句柄，此后由 `OwnedHandle` 负责关闭。
        let job = unsafe { OwnedHandle::from_raw_handle(raw) };
        // SAFETY: 全零是该结构的合法值，表示没有任何限制。
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let size = u32::try_from(std::mem::size_of_val(&limits)).ok()?;
        // SAFETY: 指针指向大小为 `size` 的有效结构，调用期间不被修改。
        let set = unsafe {
            SetInformationJobObject(
                job.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                std::ptr::from_ref(&limits).cast(),
                size,
            )
        };
        // SAFETY: 作业句柄由 `job` 持有，进程句柄由 `child` 持有，调用期间都有效。
        let assigned = set != 0
            && unsafe { AssignProcessToJobObject(job.as_raw_handle(), child.as_raw_handle()) } != 0;
        assigned.then_some(job)
    })();
    resume_process(child)?;
    Ok(job)
}

/// 按需解析 `ntdll.dll` 中的 `NtResumeProcess`，恢复挂起的子进程。
#[cfg(windows)]
#[allow(
    unsafe_code,
    reason = "按需解析 ntdll!NtResumeProcess 恢复挂起的服务器进程"
)]
fn resume_process(child: &Child) -> io::Result<()> {
    use std::os::windows::io::AsRawHandle;
    use std::sync::OnceLock;
    use windows_sys::Win32::Foundation::{HANDLE, NTSTATUS, RtlNtStatusToDosError};
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};

    type NtResumeProcess = unsafe extern "system" fn(HANDLE) -> NTSTATUS;
    static RESUME: OnceLock<Option<NtResumeProcess>> = OnceLock::new();
    let resume = (*RESUME.get_or_init(|| {
        let name: Vec<u16> = "ntdll.dll\0".encode_utf16().collect();
        // SAFETY: `ntdll.dll` 随进程加载且常驻；两个名字均以 NUL 结尾，签名与 `NtResumeProcess` 一致。
        unsafe {
            let module = GetModuleHandleW(name.as_ptr());
            if module.is_null() {
                return None;
            }
            let address = GetProcAddress(module, c"NtResumeProcess".as_ptr().cast())?;
            Some(std::mem::transmute::<
                unsafe extern "system" fn() -> isize,
                NtResumeProcess,
            >(address))
        }
    }))
    .ok_or_else(|| io::Error::new(io::ErrorKind::Unsupported, "NtResumeProcess unavailable"))?;
    // SAFETY: 句柄属于刚创建的挂起子进程，调用期间一直有效。
    let status = unsafe { resume(child.as_raw_handle()) };
    if status >= 0 {
        return Ok(());
    }
    // SAFETY: `status` 是系统调用返回的 `NTSTATUS`。
    let error = unsafe { RtlNtStatusToDosError(status) };
    Err(io::Error::from_raw_os_error(error as i32))
}

#[cfg(test)]
mod tests;
