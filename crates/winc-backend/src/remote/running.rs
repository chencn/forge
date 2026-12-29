//! 输出随到随读的远端命令：输出按需发送，标准错误累积或随到随交，标准输入可以保持打开。

use std::io;
use std::path::Path;
use std::sync::{Arc, mpsc};
use std::time::Instant;

use super::wire::{self, Frame, Reader, Writer, kind};
use super::{Connection, Exec, Unavailable, connection, finish, unavailable};
use crate::Target;

/// 在远端运行、输出随到随读的命令，由 [`spawn`] 启动。
///
/// 实现了 [`io::Read`]：读到的是标准输出，命令结束且输出读完时返回 0。标准错误另行累积，
/// 见 [`Running::stderr`]。丢弃时命令若仍在运行，通知对端强制结束它。
///
/// 输出按需发送：对端发出 256 KiB（`wire::WINDOW`）之后等这里读走再发，尚未读取的部分不会
/// 在本机的内存中越积越多。全部输出合计不超过 [`Exec::limit`] 设置的上限。
pub struct Running {
    connection: Arc<Connection>,
    id: u32,
    replies: mpsc::Receiver<Frame>,
    /// 已收到、尚未读走的标准输出，以及其中已读走的字节数。
    stdout: (Vec<u8>, usize),
    stderr: Vec<u8>,
    /// 随到随交的标准错误的接收方，见 [`Running::forward_stderr`]；为 `None` 时累积在 `stderr`。
    errors: Option<ErrorSink>,
    received: usize,
    limit: Option<usize>,
    /// 已读走、还没有告诉对端的输出字节数。
    taken: usize,
    /// 命令已结束时为其退出码（被信号结束时是 `None`）。
    code: Option<Option<i32>>,
    /// 读取等待的最后期限，见 [`Running::read_until`]。
    deadline: Option<Instant>,
    submission: Option<Instant>,
}

impl Running {
    pub(super) fn new(
        connection: Arc<Connection>,
        id: u32,
        replies: mpsc::Receiver<Frame>,
        limit: Option<usize>,
        submission: Option<Instant>,
    ) -> Self {
        Self {
            connection,
            id,
            replies,
            stdout: (Vec::new(), 0),
            stderr: Vec::new(),
            errors: None,
            received: 0,
            limit,
            taken: 0,
            code: None,
            deadline: submission,
            submission,
        }
    }

    /// 设置此后读取的最后期限：到时仍没有输出时读取返回 [`io::ErrorKind::TimedOut`]。
    pub fn read_until(&mut self, deadline: Option<Instant>) {
        self.deadline = deadline;
    }

    /// 命令已结束时返回其退出码（被信号结束时是 `None`）；仍在运行时返回外层的 `None`。
    pub fn code(&self) -> Option<Option<i32>> {
        self.code
    }

    /// 返回到目前为止收到的标准错误。
    pub fn stderr(&self) -> &[u8] {
        &self.stderr
    }

    /// 此后收到的标准错误不再累积，随到随交给 `sink`（在读取标准输出的线程上调用）。
    pub fn forward_stderr(&mut self, sink: impl FnMut(&[u8]) + Send + 'static) {
        self.errors = Some(Box::new(sink));
    }

    /// 返回写入命令标准输入的句柄；命令须以 [`Exec::keep_stdin`] 启动。句柄丢弃时关闭输入。
    pub fn input(&self) -> Feed {
        Feed {
            connection: Arc::clone(&self.connection),
            id: self.id,
            closed: false,
        }
    }

    /// 返回可以在其他线程上结束这条命令的句柄：读取的线程正等待输出时，由它来结束。
    pub fn stopper(&self) -> Stopper {
        Stopper {
            connection: Arc::clone(&self.connection),
            id: self.id,
        }
    }

    /// 读走了 `count` 字节的输出：累计到半个 [`wire::WINDOW`] 时告诉对端可以再发同样多的字节。
    ///
    /// 攒到一半再发：如果每读一次就发一帧，帧数与读取的次数一样多。
    fn release(&mut self, count: usize) -> io::Result<()> {
        self.taken += count;
        if self.taken < wire::WINDOW / 2 || self.code.is_some() {
            return Ok(());
        }
        let credit = Writer::default().u32(self.taken as u32).finish();
        let link = &self.connection.link;
        if let Some(deadline) = self.submission {
            link.enqueue(kind::CREDIT, self.id, credit, deadline, &|| false)?;
        } else {
            link.write(kind::CREDIT, self.id, &credit)?;
        }
        self.taken = 0;
        Ok(())
    }

    /// 收下一帧：输出累积起来，最后一帧记下退出码。
    fn accept(&mut self, frame: Frame) -> io::Result<()> {
        if frame.kind != kind::CHUNK {
            let reply = match finish(frame) {
                Ok(reply) => reply,
                // 命令被结束（见 `Stopper`）：没有退出码，输出到此为止，不是读取的错误。
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                    self.code = Some(None);
                    return Ok(());
                }
                Err(error) => return Err(error),
            };
            let mut reply = Reader::new(&reply);
            let has_code = reply.u8()? != 0;
            let code = reply.u32()?.cast_signed();
            reply.finish()?;
            self.code = Some(has_code.then_some(code));
            return Ok(());
        }
        let mut chunk = Reader::new(&frame.payload);
        let stream = chunk.u8()?;
        let data = chunk.bytes()?;
        chunk.finish()?;
        self.received += data.len();
        if self.limit.is_some_and(|limit| self.received > limit) {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        match stream {
            kind::STDOUT => self.stdout.0.extend_from_slice(data),
            kind::STDERR => {
                self.release(data.len())?;
                match &mut self.errors {
                    Some(sink) => sink(data),
                    None => self.stderr.extend_from_slice(data),
                }
            }
            _ => return Err(wire::invalid("unknown output stream")),
        }
        Ok(())
    }
}

/// 随到随交的标准错误的接收方，见 [`Running::forward_stderr`]。
type ErrorSink = Box<dyn FnMut(&[u8]) + Send>;

/// 写入由 [`spawn`] 启动、保持输入打开的命令的标准输入，见 [`Running::input`]。
pub struct Feed {
    connection: Arc<Connection>,
    id: u32,
    /// 是否已关闭输入。
    closed: bool,
}

impl Feed {
    /// 关闭命令的标准输入；已经关闭或连接已断开时没有效果。
    pub fn close(&mut self) {
        if !std::mem::replace(&mut self.closed, true) {
            let _ = self.connection.link.write(kind::INPUT_END, self.id, &[]);
        }
    }
}

impl io::Write for Feed {
    /// 按不超过一次读取的长度分帧发出：服务进程按到达的顺序写入。
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.closed {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        let count = buf.len().min(wire::MAX_READ as usize);
        self.connection
            .link
            .write(kind::INPUT, self.id, &buf[..count])?;
        Ok(count)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Drop for Feed {
    fn drop(&mut self) {
        self.close();
    }
}

/// 结束一条由 [`spawn`] 启动的命令，见 [`Running::stopper`]。
pub struct Stopper {
    connection: Arc<Connection>,
    id: u32,
}

impl Stopper {
    /// 通知对端强制结束命令（连同它启动的子进程）；命令已经结束或连接已断开时没有效果。
    /// 读取的一方随后读到输出结束。
    ///
    /// 不等待写出：连接的写入一端可能正被停滞的网络占着。
    pub fn stop(&self) {
        self.connection.link.cancel(self.id);
    }
}

impl io::Read for Running {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.read_cancellable(buf, &|| false)
    }
}

impl Running {
    /// 在每帧之间检查取消状态。
    ///
    /// # Errors
    ///
    /// 取消时返回中断，超过时限或连接失败时返回相应错误。
    pub fn read_cancellable(
        &mut self,
        buf: &mut [u8],
        cancelled: &dyn Fn() -> bool,
    ) -> io::Result<usize> {
        loop {
            if cancelled() {
                return Err(io::ErrorKind::Interrupted.into());
            }
            if self.deadline.is_some_and(|at| Instant::now() >= at) {
                return Err(io::ErrorKind::TimedOut.into());
            }
            let (data, taken) = &mut self.stdout;
            if *taken < data.len() {
                let count = buf.len().min(data.len() - *taken);
                buf[..count].copy_from_slice(&data[*taken..*taken + count]);
                *taken += count;
                if *taken == data.len() {
                    data.clear();
                    *taken = 0;
                }
                self.release(count)?;
                return Ok(count);
            }
            if self.code.is_some() || buf.is_empty() {
                return Ok(0);
            }
            let frame = match self.deadline {
                None => self
                    .replies
                    .recv()
                    .map_err(|_| unavailable(Unavailable::Lost))?,
                Some(deadline) => super::session::receive(&self.replies, deadline, cancelled)?,
            };
            self.accept(frame)?;
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        if self.code.is_none() {
            self.connection.link.forget(self.id);
            self.connection.link.cancel(self.id);
        }
    }
}

/// 在目录 `dir` 所在的主机上以 `dir` 为工作目录启动 `exec`，返回按需读取其输出的 [`Running`]。
///
/// # Errors
///
/// 同 [`exec`](super::exec)；命令启动之后的错误在读取时返回。
pub fn spawn(dir: &Path, exec: &Exec) -> io::Result<Running> {
    let Some(at) = crate::locate(dir) else {
        return Err(io::ErrorKind::InvalidInput.into());
    };
    let mut exec = exec.clone();
    exec.cwd = at.path;
    start(&at.target, exec)
}

/// 在 `target` 上启动 `exec`，见 [`spawn`]。
pub(super) fn start(target: &Target, mut exec: Exec) -> io::Result<Running> {
    let connection = connection(target)?;
    let cwd = std::mem::take(&mut exec.cwd);
    exec.set_directory(connection.host(), cwd);
    // 输出随到随读的命令没有答复输入请求的一方。
    exec.ask = false;
    exec.paced = true;
    let (id, replies) = connection.link.send(kind::EXEC, &exec.encode())?;
    Ok(Running::new(connection, id, replies, exec.limit, None))
}
