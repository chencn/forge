//! 通用的 JSON-RPC 对端：复用语言服务器的进程与消息帧，正文在读取线程中交给调用方给出的函数
//! 转换后再取出。

use std::collections::VecDeque;
use std::io::{self, BufReader, BufWriter};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use crate::client::lock;
use crate::transport::{self, Control, Exit, Frame, Launch, Process, Spawned};

/// 收件箱最多保留的条目数。
const MAX_ITEMS: usize = 1024;
/// 收件箱保留的正文总量上限（16 MiB）。
///
/// 单条正文已受调用方的上限约束，总量上限防止许多条较大的正文同时积压。
const MAX_BYTES: usize = 16 << 20;
/// 待写入的消息数及编码前的总字节数上限，字节数包含正在写入的消息。
const MAX_QUEUED: usize = 1024;
const WRITE_BYTES: usize = 32 << 20;
/// 后台检查进程状态的间隔。
const EXIT_POLL: Duration = Duration::from_millis(50);
/// 单次写入允许连续没有进展的时间。
const WRITE_TIMEOUT: Duration = Duration::from_secs(60);
/// 进程退出后等待两个输出管道读完的最长时间。
///
/// 其他进程仍持有管道时到达时限，此时放弃等待，不再延迟报告退出。
const DRAIN_WAIT: Duration = Duration::from_millis(200);

/// 对端发来的一项内容。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Incoming<M = String> {
    /// 一条完整的消息正文经转换函数得到的结果，默认为原样的 UTF-8 文本。
    Message(M),
    /// 一帧被跳过，原因是正文超过上限或不是 UTF-8。值为声明的正文长度（字节）。
    Skipped(u64),
    /// 标准错误的一行，不含换行符，空行不投递，超过 16 KiB 的部分以省略号代替。
    ///
    /// 收件箱已满时先丢弃最早的标准错误行，没有时丢弃新行。
    Stderr(String),
    /// 进程已退出或输出已结束，附带结束的方式。
    Exited(Ended),
}

/// 进程结束的方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    /// 以退出码结束。
    Code(i32),
    /// 被信号终止，值为信号编号。
    Signal(i32),
    /// 无法得知，例如输出结束而进程状态查询失败。
    Unknown,
    /// 收发管道出错或收件箱无法继续接收消息。
    Transport,
}

/// 收件箱中的消息计入总量上限的字节数。
pub trait Body {
    /// 消息所占的字节数，通常为转换之前正文的长度。
    fn bytes(&self) -> usize;

    /// 从超长帧中提取应答所需的信息，默认跳过整帧。
    ///
    /// # Errors
    ///
    /// 读取失败时返回错误。
    fn oversized(_reader: &mut dyn io::Read, _length: u64) -> io::Result<Option<Self>>
    where
        Self: Sized,
    {
        Ok(None)
    }
}

impl Body for String {
    fn bytes(&self) -> usize {
        self.len()
    }
}

impl<M: Body> Incoming<M> {
    /// 条目占用的正文字节数。
    fn size(&self) -> usize {
        match self {
            Self::Message(body) => body.bytes(),
            Self::Stderr(line) => line.len(),
            Self::Skipped(_) | Self::Exited(_) => 0,
        }
    }
}

/// 标准错误的一行保留的字节数上限（16 KiB），超出的部分换成省略号。
const MAX_LINE: usize = 16 << 10;

/// 把标准错误的字节流切成行。
#[derive(Default)]
struct Lines {
    /// 当前行已读到的部分，不超过 [`MAX_LINE`] 字节加省略号。
    partial: Vec<u8>,
    /// 当前行是否已截断，为真时读到换行之前的内容都丢弃。
    cut: bool,
}

impl Lines {
    /// 读入 `chunk`，每读完一行调用一次 `emit`。
    fn feed(&mut self, chunk: &[u8], emit: &mut impl FnMut(String)) {
        let mut rest = chunk;
        while !rest.is_empty() {
            let newline = rest.iter().position(|&byte| byte == b'\n');
            let piece = &rest[..newline.unwrap_or(rest.len())];
            rest = &rest[newline.map_or(rest.len(), |at| at + 1)..];
            if !self.cut {
                let room = MAX_LINE - self.partial.len();
                if piece.len() > room {
                    self.partial.extend_from_slice(&piece[..room]);
                    self.partial.truncate(complete_end(&self.partial));
                    self.partial.extend_from_slice("…".as_bytes());
                    self.cut = true;
                } else {
                    self.partial.extend_from_slice(piece);
                }
            }
            if newline.is_some() {
                self.finish(emit);
            }
        }
    }

    /// 结束当前行：去掉行尾的回车，非空时交给 `emit`。
    fn finish(&mut self, emit: &mut impl FnMut(String)) {
        self.cut = false;
        let mut bytes = std::mem::take(&mut self.partial);
        if bytes.last() == Some(&b'\r') {
            bytes.pop();
        }
        if !bytes.is_empty() {
            emit(String::from_utf8_lossy(&bytes).into_owned());
        }
    }
}

/// 返回 `bytes` 去掉末尾不完整的 UTF-8 字符后的长度。
fn complete_end(bytes: &[u8]) -> usize {
    match std::str::from_utf8(bytes) {
        Err(error) if error.error_len().is_none() => error.valid_up_to(),
        _ => bytes.len(),
    }
}

/// 读取线程写入、调用方取出的条目。
struct Inbox<M> {
    /// 尚未取出的条目，按到达顺序排列。
    items: VecDeque<Incoming<M>>,
    /// `items` 中正文的总字节数。
    bytes: usize,
    /// 是否已经唤醒调用方且之后尚未取空。
    waking: bool,
}

impl<M> Default for Inbox<M> {
    fn default() -> Self {
        Self {
            items: VecDeque::new(),
            bytes: 0,
            waking: false,
        }
    }
}

/// 保留的标准错误末尾。
#[derive(Default)]
struct Log {
    /// 最近的标准错误字节。
    bytes: VecDeque<u8>,
    /// 标准错误是否已读到结束。
    closed: bool,
    stdout_closed: bool,
}

/// 供外部在终止子进程后短时间等待其监控线程完成 `wait()` 回收。
#[derive(Clone, Default)]
pub struct ExitHandle(Arc<(Mutex<bool>, Condvar)>);

impl ExitHandle {
    /// 最多等待 `timeout` 直到进程退出并被回收，已退出时返回 `true`。
    pub fn wait(&self, timeout: Duration) -> bool {
        let (done, cvar) = &*self.0;
        let guard = lock(done);
        let (guard, _) = cvar
            .wait_timeout_while(guard, timeout, |exited| !*exited)
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *guard
    }

    fn signal(&self) {
        let (done, cvar) = &*self.0;
        *lock(done) = true;
        cvar.notify_all();
    }
}

/// 句柄与后台线程共用的状态。
struct Shared<M> {
    /// 已到达的条目。
    inbox: Mutex<Inbox<M>>,
    received: AtomicU64,
    /// 标准错误末尾。
    log: Mutex<Log>,
    /// 标准错误读完时通知。
    log_closed: Condvar,
    /// 子进程完全回收后通知等待方。
    exit: ExitHandle,
    /// 句柄已释放，后台线程应尽快结束且不再唤醒调用方。
    stopping: AtomicBool,
    /// 已检测到退出或传输中断，停止写入，仍可接收剩余的输出。
    ended: AtomicBool,
    exit_queued: AtomicBool,
    draining_done: AtomicBool,
    writing: AtomicUsize,
    progress: AtomicU64,
    slots: AtomicUsize,
    send: Mutex<Option<SyncSender<Output>>>,
    control: Mutex<Option<Box<dyn Control>>>,
    /// 有新条目时的唤醒回调。
    wake: Box<dyn Fn() + Send + Sync>,
}

impl<M> Shared<M> {
    /// 通知监控线程立即重新检查状态（避免丢失唤醒）。
    fn wake_monitor(&self) {
        let _log = lock(&self.log);
        self.log_closed.notify_all();
    }

    /// 即使调用方正在等待先前消息，也要单独通知其停止写入。
    fn end(&self) {
        if !self.ended.swap(true, Ordering::AcqRel) && !self.stopping.load(Ordering::Acquire) {
            (self.wake)();
        }
        self.wake_monitor();
    }
}

impl<M: Body> Shared<M> {
    /// 标准错误行可以舍弃，协议消息无法入队时结束会话。结束事件只投递一次。
    fn push(&self, mut item: Incoming<M>) {
        let wake = {
            let mut inbox = lock(&self.inbox);
            if self.exit_queued.load(Ordering::Relaxed)
                || self.stopping.load(Ordering::Relaxed)
                || self.draining_done.load(Ordering::Relaxed)
                    && !matches!(item, Incoming::Exited(_))
            {
                return;
            }
            while !matches!(item, Incoming::Exited(_))
                && (inbox.items.len() >= MAX_ITEMS || item.size() > MAX_BYTES - inbox.bytes)
            {
                if let Some(at) = inbox
                    .items
                    .iter()
                    .position(|i| matches!(i, Incoming::Stderr(_)))
                {
                    if let Some(line) = inbox.items.remove(at) {
                        inbox.bytes -= line.size();
                    }
                } else if matches!(item, Incoming::Stderr(_)) {
                    return;
                } else {
                    item = Incoming::Exited(Ended::Transport);
                }
            }
            let exit = matches!(item, Incoming::Exited(_));
            if exit {
                self.exit_queued.store(true, Ordering::Release);
                self.ended.store(true, Ordering::Release);
            }
            inbox.bytes += item.size();
            let message = matches!(item, Incoming::Message(_));
            inbox.items.push_back(item);
            if message {
                self.received.fetch_add(1, Ordering::Release);
            }
            !std::mem::replace(&mut inbox.waking, true) || exit
        };
        if wake && !self.stopping.load(Ordering::Relaxed) {
            (self.wake)();
        }
    }
}

/// 管道分次接受同一帧时，每次成功写入都延长等待时间。
struct Progress<'a, W>(W, &'a AtomicU64);

impl<W: io::Write> io::Write for Progress<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let count = self.0.write(bytes)?;
        if count != 0 {
            self.1.fetch_add(1, Ordering::Relaxed);
        }
        Ok(count)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

/// 写入线程按入队顺序编码并发送。
struct Output {
    bytes: usize,
    encode: Box<dyn FnOnce() -> String + Send>,
}

/// 一个子进程上的 JSON-RPC 对端，所有操作都不阻塞调用线程。
///
/// 消息体按 `Content-Length` 定界，进程、管道与线程的处理与语言服务器客户端相同。
/// 释放句柄时终止进程及其派生的进程，回收工作交给后台线程。
pub struct Peer<M = String> {
    /// 与后台线程共用的状态。
    shared: Arc<Shared<M>>,
}

impl<M: Body + Send + 'static> Peer<M> {
    /// 收件箱的条目数与字节数上限。
    pub const INBOX_LIMITS: (usize, usize) = (MAX_ITEMS, MAX_BYTES);
    /// 写出队列的条目数与字节数上限。
    pub const OUTBOX_LIMITS: (usize, usize) = (MAX_QUEUED, WRITE_BYTES);
    /// 单行标准错误的字节数上限。
    pub const LOG_LINE_BYTES: usize = MAX_LINE;
    /// 进程退出后等待输出结束的时限。
    pub const DRAIN_TIMEOUT: Duration = DRAIN_WAIT;

    /// 按 `launch` 启动进程，接收的单条正文上限为 `max_message` 字节，每条正文在读取线程中经
    /// `decode` 转换后入队。
    ///
    /// `wake` 在后台线程中调用，收件箱非空时合并唤醒，检测到退出时单独唤醒。
    ///
    /// # Errors
    ///
    /// 进程无法启动或后台线程无法创建时返回错误。
    pub fn start_with(
        launch: Launch,
        max_message: u64,
        decode: impl Fn(String) -> M + Send + 'static,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> io::Result<Self> {
        let (spawned, input) = match launch {
            Launch::Command(mut command) => Process::rpc(&mut command)?,
            Launch::Spawned(spawned) => (spawned, None),
        };
        let Spawned {
            stdin,
            stdout,
            stderr,
            control,
        } = spawned;
        let (send, recv) = mpsc::sync_channel::<Output>(MAX_QUEUED);
        let shared = Arc::new(Shared {
            inbox: Mutex::default(),
            received: AtomicU64::new(0),
            log: Mutex::default(),
            log_closed: Condvar::new(),
            exit: ExitHandle::default(),
            stopping: AtomicBool::new(false),
            ended: AtomicBool::new(false),
            exit_queued: AtomicBool::new(false),
            draining_done: AtomicBool::new(false),
            writing: AtomicUsize::new(0),
            progress: AtomicU64::new(0),
            slots: AtomicUsize::new(0),
            send: Mutex::new(Some(send)),
            control: Mutex::new(Some(control)),
            wake: Box::new(wake),
        });
        let interrupts = [input, stdout.interrupt()?, stderr.interrupt()?];
        let peer = Self {
            shared: Arc::clone(&shared),
        };

        let writer = Arc::clone(&shared);
        let write_thread = std::thread::Builder::new()
            .name("winc-rpc-writer".into())
            .spawn(move || {
                let mut stdin = BufWriter::new(Progress(stdin, &writer.progress));
                while let Ok(output) = recv.recv() {
                    if writer.stopping.load(Ordering::Relaxed)
                        || writer.ended.load(Ordering::Acquire)
                    {
                        break;
                    }
                    let result = transport::write(&mut stdin, &(output.encode)());
                    writer.writing.fetch_sub(output.bytes, Ordering::Relaxed);
                    writer.slots.fetch_sub(1, Ordering::Release);
                    if result.is_err() {
                        writer.end();
                        if let Some(control) = lock(&writer.control).as_mut() {
                            control.kill();
                        }
                        break;
                    }
                }
            })?;
        let log_shared = Arc::clone(&shared);
        let log_thread = std::thread::Builder::new()
            .name("winc-rpc-stderr".into())
            .spawn(move || {
                let mut lines = Lines::default();
                let mut emit = |line| {
                    if !log_shared.stopping.load(Ordering::Relaxed) {
                        log_shared.push(Incoming::Stderr(line));
                    }
                };
                #[cfg(windows)]
                let stderr = PipeReader(stderr, &log_shared.draining_done);
                transport::read_chunks(stderr, |chunk| {
                    transport::retain_tail(&mut lock(&log_shared.log).bytes, chunk);
                    lines.feed(chunk, &mut emit);
                });
                lines.finish(&mut emit);
                lock(&log_shared.log).closed = true;
                log_shared.log_closed.notify_all();
            })?;
        let reader = Arc::clone(&shared);
        let read_thread = std::thread::Builder::new()
            .name("winc-rpc-reader".into())
            .spawn(move || {
                #[cfg(windows)]
                let stdout = PipeReader(stdout, &reader.draining_done);
                if read_frames(stdout, max_message, &reader, &decode).is_err()
                    && !reader.draining_done.load(Ordering::Acquire)
                {
                    reader.push(Incoming::Exited(Ended::Transport));
                }
                lock(&reader.log).stdout_closed = true;
                reader.log_closed.notify_all();
            })?;
        std::thread::Builder::new()
            .name("winc-rpc-monitor".into())
            .spawn(move || {
                let ended = finish(&shared);
                shared.draining_done.store(true, Ordering::Release);
                lock(&shared.send).take();
                for interrupt in interrupts.into_iter().flatten() {
                    interrupt();
                }
                shared.push(Incoming::Exited(ended));
                let control = lock(&shared.control).take();
                if let Some(mut control) = control {
                    let _ = control.wait();
                }
                let workers = [read_thread, log_thread, write_thread];
                let deadline = Instant::now() + Duration::from_secs(2);
                #[cfg(windows)]
                cancel_io(&workers, deadline);
                #[cfg(not(windows))]
                while Instant::now() < deadline && workers.iter().any(|w| !w.is_finished()) {
                    std::thread::sleep(EXIT_POLL);
                }
                for worker in workers {
                    if worker.is_finished() {
                        let _ = worker.join();
                    }
                }
                shared.exit.signal();
            })?;
        Ok(peer)
    }

    /// 已入队的协议消息总数，不包含可被淘汰的日志行。
    pub fn received(&self) -> u64 {
        self.shared.received.load(Ordering::Acquire)
    }

    /// 写入线程尚未释放的字节数。
    fn writing_bytes(&self) -> usize {
        self.shared.writing.load(Ordering::Relaxed)
    }

    /// 已检测到退出，调用方仍需依次读取剩余的输出和退出事件。
    pub fn ended(&self) -> bool {
        self.shared.ended.load(Ordering::Acquire)
    }

    /// 检查单个生产者能否提交下一条消息，计入正在写入的条目。
    pub fn can_send(&self, bytes: usize) -> bool {
        !self.ended()
            && self.shared.slots.load(Ordering::Acquire) < MAX_QUEUED
            && bytes <= WRITE_BYTES.saturating_sub(self.writing_bytes())
    }

    /// 尝试排入一条消息正文。管道已关闭或队列已满时返回假。
    pub fn send(&self, body: String) -> bool {
        self.send_with(body.len(), move || body)
    }

    /// 按编码前的字节数预留空间，在写入线程依次编码。未能入队时返回假。
    pub fn send_with(
        &self,
        bytes: usize,
        encode: impl FnOnce() -> String + Send + 'static,
    ) -> bool {
        let Ok(send) = self.shared.send.try_lock() else {
            return false;
        };
        let Some(queue) = send.as_ref() else {
            return false;
        };
        let writing = &self.shared.writing;
        if !self.can_send(bytes) {
            return false;
        }
        let was_empty = self.shared.slots.fetch_add(1, Ordering::Relaxed) == 0;
        writing.fetch_add(bytes, Ordering::Relaxed);
        if queue
            .try_send(Output {
                bytes,
                encode: Box::new(encode),
            })
            .is_err()
        {
            self.shared.slots.fetch_sub(1, Ordering::Relaxed);
            writing.fetch_sub(bytes, Ordering::Relaxed);
            return false;
        }
        if was_empty {
            self.shared.wake_monitor();
        }
        true
    }

    /// 非阻塞地取出下一项。第二个返回值表示还有剩余或锁正忙，调用方需要继续读取。
    pub fn try_recv(&self) -> (Option<Incoming<M>>, bool) {
        let Ok(mut inbox) = self.shared.inbox.try_lock() else {
            return (None, true);
        };
        let item = inbox.items.pop_front();
        if let Some(item) = &item {
            inbox.bytes -= item.size();
        }
        inbox.waking = !inbox.items.is_empty();
        (item, inbox.waking)
    }

    /// 关闭进程的标准输入，使其可以自行退出。此前排入的消息仍会写完。
    pub fn close(&self) {
        lock(&self.shared.send).take();
        self.shared.wake_monitor();
    }

    /// 返回目前保留的标准错误末尾。无效的 UTF-8 字节以替代字符显示。
    pub fn stderr_tail(&self) -> String {
        let Ok(log) = self.shared.log.try_lock() else {
            return String::new();
        };
        let bytes: Vec<_> = log.bytes.iter().copied().collect();
        String::from_utf8_lossy(&bytes).into_owned()
    }
}

impl<M> Drop for Peer<M> {
    fn drop(&mut self) {
        self.terminate();
    }
}

impl<M> Peer<M> {
    /// 返回用于在终止进程后等待其回收完成的句柄。
    pub fn exit_handle(&self) -> ExitHandle {
        self.shared.exit.clone()
    }

    /// 立即发出终止信号，后台线程负责等待并回收子进程。
    pub fn terminate(&self) {
        if self.shared.stopping.swap(true, Ordering::AcqRel) {
            return;
        }
        lock(&self.shared.send).take();
        if let Some(control) = lock(&self.shared.control).as_mut() {
            control.kill();
        }
        self.shared.wake_monitor();
    }
}

/// 逐帧读取标准输出，正文经 `decode` 转换后入队，读到结束时返回。
///
/// # Errors
///
/// 读取失败或报头无效时返回错误，此后无法在流中重新定位下一帧。
fn read_frames<M: Body>(
    stdout: impl io::Read,
    max_message: u64,
    shared: &Shared<M>,
    decode: &impl Fn(String) -> M,
) -> io::Result<()> {
    let mut stdout = BufReader::new(stdout);
    let mut body = Vec::new();
    loop {
        if shared.stopping.load(Ordering::Relaxed)
            || shared.exit_queued.load(Ordering::Acquire)
            || shared.draining_done.load(Ordering::Acquire)
        {
            return Ok(());
        }
        let mut overflow = None;
        let frame = transport::read_with_overflow(
            &mut stdout,
            &mut body,
            max_message,
            |reader, length| {
                overflow = M::oversized(reader, length)?;
                Ok(())
            },
        )?;
        match frame {
            Frame::Message => match String::from_utf8(std::mem::take(&mut body)) {
                Ok(text) => shared.push(Incoming::Message(decode(text))),
                Err(error) => shared.push(Incoming::Skipped(
                    u64::try_from(error.as_bytes().len()).unwrap_or(u64::MAX),
                )),
            },
            Frame::Skipped(length) => {
                shared.push(overflow.map_or(Incoming::Skipped(length), Incoming::Message))
            }
            Frame::End => return Ok(()),
        }
    }
}

/// 空闲时兜底检查子进程退出的间隔（1 秒），避免孙进程持有管道时永久挂起。
#[cfg(not(test))]
const IDLE_EXIT_POLL: Duration = Duration::from_secs(1);
#[cfg(test)]
const IDLE_EXIT_POLL: Duration = Duration::from_millis(50);

/// 独立检查进程退出，终止遗留的子进程，给两个管道共用一段收尾时间。
/// 空闲且无待写消息时按 [`IDLE_EXIT_POLL`] 低频唤醒检查子进程退出。
fn finish<M>(shared: &Shared<M>) -> Ended {
    let mut eof = None;
    let mut writing = None;
    let mut progress = 0;
    let mut saw_stderr_closed = false;
    let exit = loop {
        let status = {
            let mut guard = lock(&shared.control);
            let Some(control) = guard.as_mut() else {
                return Ended::Unknown;
            };
            control.try_wait()
        };
        match status {
            Ok(Some(exit)) => break Some(exit),
            Ok(None)
                if shared.stopping.load(Ordering::Relaxed)
                    || shared.ended.load(Ordering::Acquire) =>
            {
                break None;
            }
            Ok(None) => {
                let current = shared.progress.load(Ordering::Relaxed);
                let busy = shared.slots.load(Ordering::Acquire) != 0;
                if !busy || current != progress {
                    writing = None;
                    progress = current;
                }
                let write_wait = if busy {
                    let started = *writing.get_or_insert_with(Instant::now);
                    let left = WRITE_TIMEOUT.saturating_sub(started.elapsed());
                    if left.is_zero() {
                        break None;
                    }
                    Some(left)
                } else {
                    None
                };
                let log = lock(&shared.log);
                if shared.stopping.load(Ordering::Relaxed) || shared.ended.load(Ordering::Acquire) {
                    break None;
                }
                if log.closed && !saw_stderr_closed {
                    saw_stderr_closed = true;
                    continue;
                }
                let eof_wait = if log.stdout_closed {
                    let started = *eof.get_or_insert_with(Instant::now);
                    let left = EXIT_POLL.saturating_sub(started.elapsed());
                    if left.is_zero() {
                        break None;
                    }
                    Some(left)
                } else {
                    None
                };
                let wait = match (write_wait, eof_wait) {
                    (Some(a), Some(b)) => Some(a.min(b)),
                    (a, b) => a.or(b),
                };
                // 再次确认 slots 未在读 log 锁之前刚从 0 变成 1，防止丢失唤醒。
                if wait.is_none() && shared.slots.load(Ordering::Acquire) != 0 {
                    continue;
                }
                let timeout = wait.unwrap_or(IDLE_EXIT_POLL);
                let _log = shared
                    .log_closed
                    .wait_timeout(log, timeout)
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .0;
            }
            Err(_) => break None,
        }
    };
    shared.end();
    // 进程留下的子进程可能仍持有输出管道。
    if let Some(control) = lock(&shared.control).as_mut() {
        control.kill();
    }
    let until = Instant::now() + DRAIN_WAIT;
    let mut log = lock(&shared.log);
    while !(log.closed && log.stdout_closed) && !shared.stopping.load(Ordering::Relaxed) {
        let wait = until.saturating_duration_since(Instant::now());
        if wait.is_zero() {
            break;
        }
        log = shared
            .log_closed
            .wait_timeout(log, wait)
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .0;
    }
    drop(log);
    exit.as_ref().map_or(Ended::Transport, ended)
}

/// 管道持续有数据时，两次读取之间也检查收尾时限。
#[cfg(windows)]
struct PipeReader<'a, R>(R, &'a AtomicBool);

#[cfg(windows)]
impl<R: io::Read> io::Read for PipeReader<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.1.load(Ordering::Acquire) {
            return Ok(0);
        }
        self.0.read(buf)
    }
}

/// 线程可能刚通过停止检查，须覆盖检查后才开始的同步读写。
#[cfg(windows)]
#[allow(unsafe_code, reason = "取消指定工作线程的同步管道读写")]
fn cancel_io(workers: &[std::thread::JoinHandle<()>], deadline: Instant) {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::IO::CancelSynchronousIo;

    while Instant::now() < deadline && workers.iter().any(|worker| !worker.is_finished()) {
        for worker in workers.iter().filter(|worker| !worker.is_finished()) {
            // SAFETY: 线程句柄由监控线程持有，取消操作不转移所有权。
            unsafe { CancelSynchronousIo(worker.as_raw_handle()) };
        }
        std::thread::sleep(EXIT_POLL);
    }
}

/// 优先使用退出码；旧控制器只提供描述时，从描述中提取退出码或信号。
fn ended(exit: &Exit) -> Ended {
    if let Some(code) = exit.code {
        return Ended::Code(code);
    }
    if exit.success {
        return Ended::Code(0);
    }
    let number = |text: &str| -> Option<i32> {
        let digits = text.trim_start();
        let end = (digits.find(|c: char| !c.is_ascii_digit() && c != '-')).unwrap_or(digits.len());
        digits[..end].parse().ok()
    };
    if let Some(rest) = exit.text.strip_prefix("signal:") {
        return number(rest).map_or(Ended::Unknown, Ended::Signal);
    }
    (exit.text.rsplit(':').next())
        .and_then(number)
        .map_or(Ended::Unknown, Ended::Code)
}

#[cfg(all(test, unix))]
#[test]
fn grandchild_holding_pipes_does_not_hang_exit_detection() {
    let mut command = std::process::Command::new("sh");
    command.args(["-c", "sleep 30 & exit 0"]);
    let peer = Peer::start_with(Launch::Command(command), 1 << 20, |s| s, || {}).unwrap();
    let exit = peer.exit_handle();
    assert!(exit.wait(Duration::from_secs(5)));
}
