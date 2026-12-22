//! 一直开着的外部程序：标准输出按需一段一段地读（`git log` 的提交列表）。
//!
//! 没有读者时，程序写满管道缓冲区（64 KB 左右）就阻塞在写操作上，不继续计算；需要下一段时
//! 继续读取，不必像 `--skip` 那样从头重新执行；释放（`Drop`）时连同它启动的子进程一起终止并回收。
//!
//! 工作目录在远端主机上的程序在那台主机上运行（见 `winc_backend::remote::spawn`）：输出经连接
//! 随到随读，释放时通知远端结束它。远端不等读取就持续发送，尚未读取的部分留在本机的内存中，
//! 上限同样是 [`MAX_OUTPUT`]。

use std::io::{self, BufRead, BufReader, Read};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use winc_i18n::t;

use super::{Cancel, MAX_OUTPUT, Pipe, Registration, RunError, remote_exec};

/// [`Stream::read_records`] 失败的原因。
#[derive(Debug)]
pub(crate) enum StreamError {
    /// 没能运行完：启动失败、读管道出错，或者超时被终止。
    Run(RunError),
    /// 程序退出了，退出码不是 0；内容是它的标准错误。
    Exited(Vec<u8>),
}

/// 一直开着、按需读输出的程序。
pub(crate) struct Stream {
    /// 读完或出错后释放命令。
    source: Option<Source>,
}

/// 程序在哪里运行。
enum Source {
    /// 本机的子进程。
    Local(Local),
    /// 远端主机上的命令。
    Remote(BufReader<winc_backend::remote::Running>),
}

struct Local {
    child: Child,
    stdout: BufReader<Pipe<ChildStdout>>,
    /// 在另一个线程上读完的标准错误（最多 [`MAX_OUTPUT`] 字节）：程序退出以后用来说明失败
    /// 的原因。
    ///
    /// 不同时读，程序写满标准错误的管道时会停住，标准输出也就读不到了。
    stderr: mpsc::Receiver<Vec<u8>>,
    /// 已登记的进程组：取消时终止程序，读取的一端随即读到文件结尾。
    registration: Registration,
}

/// 读满一批或到达文件末尾。最后一条记录可以没有分隔符。
fn read_some(
    reader: &mut impl BufRead,
    separator: u8,
    count: usize,
) -> Result<(Vec<u8>, bool), StreamError> {
    let mut out = Vec::new();
    for _ in 0..count {
        let n = reader.read_until(separator, &mut out).map_err(|error| {
            StreamError::Run(match error.kind() {
                io::ErrorKind::TimedOut => RunError::Timeout,
                io::ErrorKind::FileTooLarge => RunError::TooLarge,
                _ => RunError::Spawn(error),
            })
        })?;
        if n == 0 || out.last() != Some(&separator) {
            return Ok((out, true));
        }
    }
    Ok((out, false))
}

impl Stream {
    /// 启动 `command`：标准输入接空设备，标准输出、标准错误接管道；进程自成一个进程组
    /// （与 [`super::run`] 相同）。启动前去掉 `WSLENV` 中命令上没有设置的变量（见
    /// `wsl::drop_unset`）。工作目录在远端主机上时在那台主机上启动。
    ///
    /// # Errors
    ///
    /// 程序无法启动时返回 [`RunError::Spawn`]。
    pub(crate) fn spawn(command: &mut Command) -> Result<Self, RunError> {
        Self::spawn_cancellable(command, &Cancel::default())
    }

    /// 同 [`Stream::spawn`]，`cancel` 取消时终止本机的程序（可以在另一个线程上取消正在进行的
    /// 读取）。远端主机上的命令不随之终止，读取继续进行，释放时结束。
    ///
    /// # Errors
    ///
    /// 程序无法启动时返回 [`RunError::Spawn`]，已经取消时返回 [`RunError::Cancelled`]。
    pub(crate) fn spawn_cancellable(
        command: &mut Command,
        cancel: &Cancel,
    ) -> Result<Self, RunError> {
        if let Some(dir) = command.get_current_dir()
            && winc_backend::is_remote(dir)
        {
            if cancel.is_cancelled() {
                return Err(RunError::Cancelled);
            }
            let exec = remote_exec(command, Vec::new()).limit(MAX_OUTPUT);
            let running = winc_backend::remote::spawn(dir, &exec).map_err(RunError::Spawn)?;
            return Ok(Self {
                source: Some(Source::Remote(BufReader::new(running))),
            });
        }
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let (mut child, registration) = super::spawn(command, cancel)?;
        let pipe = child
            .stdout
            .take()
            .ok_or_else(|| RunError::Spawn(io::Error::other(t!("editor-process-no-stdout"))))?;
        let stdout = BufReader::new(Pipe::new(pipe, &registration.group));
        let (sender, stderr) = mpsc::channel();
        if let Some(pipe) = child.stderr.take() {
            let pipe = Pipe::new(pipe, &registration.group);
            thread::spawn(move || {
                let mut out = Vec::new();
                let _ = pipe.take(MAX_OUTPUT as u64).read_to_end(&mut out);
                let _ = sender.send(out);
            });
        }
        Ok(Self {
            source: Some(Source::Local(Local {
                child,
                stdout,
                stderr,
                registration,
            })),
        })
    }

    /// 读取接下来 `count` 条以 `separator` 结尾的记录，最多等待 `timeout`；返回字节和是否读完。
    ///
    /// 字节含分隔符。输出读完时（不满 `count` 条）顺带等程序退出，退出码非 0 时返回标准错误的原因。
    ///
    /// # Errors
    ///
    /// 超时（终止程序）返回 [`RunError::Timeout`]，读管道出错返回 [`RunError::Spawn`]，程序失败时
    /// 返回 [`StreamError::Exited`]。
    pub(crate) fn read_records(
        &mut self,
        separator: u8,
        count: usize,
        timeout: Duration,
    ) -> Result<(Vec<u8>, bool), StreamError> {
        let deadline = Instant::now() + timeout;
        let mut local = match self.source.take() {
            None => return Ok((Vec::new(), true)),
            Some(Source::Local(local)) => local,
            Some(Source::Remote(mut running)) => {
                running.get_mut().read_until(Some(deadline));
                let (out, eof) = read_some(&mut running, separator, count)?;
                if !eof {
                    self.source = Some(Source::Remote(running));
                } else if running.get_ref().code() != Some(Some(0)) {
                    return Err(StreamError::Exited(running.get_ref().stderr().to_vec()));
                }
                return Ok((out, eof));
            }
        };
        if local.registration.cancel.is_cancelled() {
            local.stop();
            return Err(StreamError::Exited(Vec::new()));
        }
        local.stdout.get_mut().deadline = Some(deadline);
        match read_some(&mut local.stdout, separator, count) {
            Ok((out, true)) => {
                let (status, _, diagnostic) =
                    local
                        .registration
                        .finish::<()>(local.child, deadline, None, local.stderr);
                match status {
                    Ok(status) if status.success() => Ok((out, true)),
                    Ok(_) | Err(RunError::Cancelled) => Err(StreamError::Exited(diagnostic)),
                    Err(error) => Err(StreamError::Run(error)),
                }
            }
            batch @ Ok(_) => {
                self.source = Some(Source::Local(local));
                batch
            }
            Err(error) => {
                local.stop();
                Err(error)
            }
        }
    }
}

impl Local {
    fn stop(mut self) {
        // 即使启动程序已经退出，同组子进程仍可能在运行。先终止整组，再回收组长。
        self.registration.group.kill();
        drop(self.registration);
        let _ = self.child.wait();
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        if let Some(Source::Local(local)) = self.source.take() {
            local.stop();
        }
    }
}
