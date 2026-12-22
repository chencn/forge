//! 调试适配器协议（DAP）的客户端：启动适配器、收发消息，把应答和事件解码为具体的类型。
//!
//! 适配器是语言各自的调试程序，经标准输入输出或它监听的端口交换消息。它与被调试的项目在同一台
//! 主机上运行，启动方式与语言服务器相同（[`Launch`]）。启动、读写和解码都在后台线程进行，
//! 没有会话时没有线程。

mod adapters;
mod message;

use std::collections::{HashMap, VecDeque};
use std::io::{self, BufRead, BufReader, BufWriter, Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, SyncSender, channel, sync_channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

pub use adapters::{ADAPTERS, Adapter};
pub use message::{
    Ask, Breakpoint, Capabilities, Event, Frame, MAX_ITEMS, Reply, Request, RunInTerminal, Scope,
    StartDebugging, Thread, Variable,
};

use crate::transport::{self, Control, Launch, Process, Spawned};

/// 等待界面处理的事件的上限，满时读取线程等待：程序大量输出时占用的内存有上限。
const EVENTS: usize = 1024;
/// 保留的标准错误末尾的字节数（4 KiB），适配器意外退出时作为说明。
const LOG_BYTES: usize = 4 << 10;
/// 等待适配器写出监听地址的最长时间（30 秒）。有的适配器第一次运行时要先编译。
const LISTEN: Duration = Duration::from_secs(30);
/// 连接关闭后等待标准错误读完的最长时间（200 毫秒）。
const DRAIN: Duration = Duration::from_millis(200);

/// 连接适配器监听的端口的函数。
pub type Connect = Arc<dyn Fn(u16) -> io::Result<TcpStream> + Send + Sync>;

/// 已发出的请求的编号，应答中带回。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RequestId(u64);

/// 一个调试会话的连接，丢弃时结束由它启动的适配器。
pub struct Client {
    /// 发送线程的输入：每项是一条消息的正文。
    send: Sender<String>,
    /// 后台交来的事件。
    events: Receiver<Event>,
    shared: Arc<Shared>,
    wake: Wake,
}

/// 有新的事件时通知界面的函数。
type Wake = Arc<dyn Fn() + Send + Sync>;

/// 各线程共用的状态。
struct Shared {
    /// 已发出、还没有应答的请求，决定应答怎样解码。
    pending: Mutex<HashMap<u64, Request>>,
    /// 下一条发出消息的编号（主线程请求与后台自动应答共用）。
    next: AtomicU64,
    /// 适配器的进程，还没有启动或由另一个会话启动时为 `None`。
    process: Mutex<Option<Box<dyn Control>>>,
    /// 连接适配器监听的端口的函数。
    connect: Connect,
    /// 会话连接的端口，经标准输入输出交换消息时为 `None`。
    port: Mutex<Option<u16>>,
    /// 会话已结束：启动途中的适配器随即终止。
    stopped: AtomicBool,
    /// 已通知界面有新的事件，界面取走之前不再重复通知。
    notified: AtomicBool,
    /// 标准错误的末尾。
    log: Mutex<VecDeque<u8>>,
}

impl Shared {
    /// 取下一条发出消息的编号。
    fn seq(&self) -> u64 {
        self.next.fetch_add(1, Ordering::Relaxed)
    }

    /// 终止适配器。
    fn kill(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        let process = lock(&self.process).take();
        if let Some(mut process) = process {
            process.kill();
        }
    }
}

/// 后台线程交出事件的一端。
#[derive(Clone)]
struct Events {
    send: SyncSender<Event>,
    shared: Arc<Shared>,
    wake: Wake,
}

impl Events {
    /// 交出事件并唤醒界面，会话已丢弃时返回假。
    fn push(&self, event: Event) -> bool {
        let sent = self.send.send(event).is_ok();
        if sent && !self.shared.notified.swap(true, Ordering::SeqCst) {
            (self.wake)();
        }
        sent
    }
}

impl Client {
    /// 在后台以 `launch` 启动适配器，工作目录为 `root`（只用于本机的命令），有新的事件时调用
    /// `wake`。
    ///
    /// `listens` 为真时适配器在标准输出中写出监听的地址，以 `connect` 连接其中的端口，否则经它的
    /// 标准输入输出交换消息。
    ///
    /// 启动失败和连接关闭都作为 [`Event::Closed`] 交出。
    ///
    /// # Errors
    ///
    /// 无法创建线程时返回错误。
    pub fn start(
        root: PathBuf,
        listens: bool,
        connect: Connect,
        launch: impl FnOnce() -> io::Result<Launch> + Send + 'static,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> io::Result<Self> {
        Self::open(Arc::new(wake), connect, move |send, input, out| {
            run(root, listens, launch, send, input, out)
        })
    }

    /// 再建立一个与同一个适配器的连接，用于它请求开始的会话（[`Event::StartDebugging`]）。`port` 是
    /// 请求中指定的端口，为 `None` 时连接本会话的端口。
    ///
    /// 连接失败和连接关闭都作为 [`Event::Closed`] 交出。
    ///
    /// # Errors
    ///
    /// 没有可连接的端口，或无法创建线程时返回错误。
    pub fn join(&self, port: Option<u16>) -> io::Result<Self> {
        let port = port
            .or(*lock(&self.shared.port))
            .ok_or(io::ErrorKind::NotConnected)?;
        let connect = Arc::clone(&self.shared.connect);
        Self::open(Arc::clone(&self.wake), connect, move |send, input, out| {
            let stream = (out.shared.connect)(port)?;
            *lock(&out.shared.port) = Some(port);
            stream.set_nodelay(true)?;
            let reader = Box::new(stream.try_clone()?);
            let writer = Box::new(Port(stream, Box::new(io::sink())));
            exchange(reader, writer, None, send, input, out)
        })
    }

    /// 在后台线程中以 `work` 连接适配器并交换消息。
    fn open(
        wake: Wake,
        connect: Connect,
        work: impl FnOnce(Sender<String>, &Receiver<String>, &Events) -> io::Result<()> + Send + 'static,
    ) -> io::Result<Self> {
        let (send, input) = channel();
        let (event_send, events) = sync_channel(EVENTS);
        let shared = Arc::new(Shared {
            pending: Mutex::default(),
            next: AtomicU64::new(1),
            process: Mutex::new(None),
            connect,
            port: Mutex::new(None),
            stopped: AtomicBool::new(false),
            notified: AtomicBool::new(false),
            log: Mutex::default(),
        });
        let out = Events {
            send: event_send,
            shared: Arc::clone(&shared),
            wake: Arc::clone(&wake),
        };
        let reply = send.clone();
        std::thread::Builder::new()
            .name("winc-dap".into())
            .spawn(move || {
                if let Err(error) = work(reply, &input, &out) {
                    out.shared.kill();
                    out.push(Event::Closed(Some(describe(&error, &out.shared))));
                }
            })?;
        Ok(Self {
            send,
            events,
            shared,
            wake,
        })
    }

    /// 发出请求 `request`，参数 `arguments` 是 JSON 对象的原文，返回请求的编号。
    pub fn request(&mut self, request: Request, arguments: &str) -> RequestId {
        let seq = self.shared.seq();
        lock(&self.shared.pending).insert(seq, request);
        let command = request.command();
        let _ = self.send.send(format!(
            r#"{{"seq":{seq},"type":"request","command":"{command}","arguments":{arguments}}}"#
        ));
        RequestId(seq)
    }

    /// 应答适配器的请求 `ask`：`error` 为 `None` 表示已经照办。
    pub fn answer(&mut self, ask: Ask, error: Option<&str>) {
        let seq = self.shared.seq();
        let _ = self
            .send
            .send(response_json(seq, ask.seq, ask.command, error));
    }

    /// 同步终止适配器进程，用于应用退出前避免子进程残留。
    pub fn shutdown(&mut self) {
        self.shared.kill();
    }

    /// 取出一个等待处理的事件，没有时返回 `None`。
    pub fn poll(&self) -> Option<Event> {
        self.events.try_recv().ok().or_else(|| {
            // 先允许再次通知再检查一次：两次之间交来的事件不会没有通知。
            self.shared.notified.store(false, Ordering::SeqCst);
            self.events.try_recv().ok()
        })
    }
}

impl Drop for Client {
    /// 在后台终止适配器：回收进程要等待它退出。
    fn drop(&mut self) {
        self.shared.stopped.store(true, Ordering::SeqCst);
        let shared = Arc::clone(&self.shared);
        let _ = std::thread::Builder::new()
            .name("winc-dap-stop".into())
            .spawn(move || shared.kill());
    }
}

/// 启动适配器，然后与它交换消息，直到会话丢弃。
///
/// # Errors
///
/// 启动或连接适配器失败时返回错误。
fn run(
    root: PathBuf,
    listens: bool,
    launch: impl FnOnce() -> io::Result<Launch>,
    reply: Sender<String>,
    input: &Receiver<String>,
    out: &Events,
) -> io::Result<()> {
    let spawned = match launch()? {
        Launch::Command(mut command) => Process::spawn(command.current_dir(root))?.piped()?,
        Launch::Spawned(spawned) => spawned,
    };
    let Spawned {
        stdin,
        stdout,
        stderr,
        control,
    } = spawned;
    *lock(&out.shared.process) = Some(control);
    // 启动途中会话已经丢弃时，丢弃的一方可能没有看到进程。
    if out.shared.stopped.load(Ordering::SeqCst) {
        out.shared.kill();
        return Ok(());
    }
    let shared = Arc::clone(&out.shared);
    let log = spawn("winc-dap-stderr", move || keep_log(stderr, &shared.log))?;
    let (reader, writer): (Box<dyn Read + Send>, Box<dyn Write + Send>) = if listens {
        let mut stdout = BufReader::new(stdout);
        let port = listening_port(&mut stdout, &out.shared)?;
        let stream = (out.shared.connect)(port)?;
        *lock(&out.shared.port) = Some(port);
        stream.set_nodelay(true)?;
        let events = out.clone();
        // 程序与适配器共用标准输出时，其余的输出是程序的。
        spawn("winc-dap-stdout", move || forward_output(stdout, &events))?;
        (Box::new(stream.try_clone()?), Box::new(Port(stream, stdin)))
    } else {
        (stdout, stdin)
    };
    exchange(reader, writer, Some(log), reply, input, out)
}

/// 启动读取线程，然后在当前线程发送 `input` 中的消息，直到会话丢弃。`log` 是读取适配器标准错误的
/// 线程。
///
/// # Errors
///
/// 无法创建线程时返回错误。此后的错误由读取线程作为关闭事件交出。
fn exchange(
    reader: Box<dyn Read + Send>,
    writer: Box<dyn Write + Send>,
    log: Option<std::thread::JoinHandle<()>>,
    reply: Sender<String>,
    input: &Receiver<String>,
    out: &Events,
) -> io::Result<()> {
    let events = out.clone();
    spawn("winc-dap-reader", move || {
        let result = read(BufReader::new(reader), &reply, &events);
        let until = Instant::now() + DRAIN;
        while log.as_ref().is_some_and(|log| !log.is_finished()) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
        let error = result.err().map(|error| describe(&error, &events.shared));
        events.shared.kill();
        events.push(Event::Closed(error));
    })?;
    let mut writer = BufWriter::new(writer);
    for body in input {
        if transport::write(&mut writer, &body).is_err() {
            break;
        }
    }
    Ok(())
}

/// 启动名为 `name` 的线程。
fn spawn(
    name: &str,
    work: impl FnOnce() + Send + 'static,
) -> io::Result<std::thread::JoinHandle<()>> {
    std::thread::Builder::new().name(name.into()).spawn(work)
}

/// 与适配器的端口相连的套接字，同时保持适配器的标准输入打开：有的适配器在标准输入关闭时退出。
struct Port(
    TcpStream,
    #[allow(dead_code, reason = "只需保持打开")] Box<dyn Write + Send>,
);

impl Write for Port {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0.write(data)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

impl Drop for Port {
    /// 关闭连接，读取线程随之结束。
    fn drop(&mut self) {
        let _ = self.0.shutdown(std::net::Shutdown::Both);
    }
}

/// 读取适配器的标准输出，直到写出监听地址的一行，返回其中的端口。超过 [`LISTEN`] 时终止适配器，
/// 读取随之结束。
///
/// # Errors
///
/// 读取失败，或适配器没有写出地址就关闭了标准输出时返回错误。
fn listening_port(stdout: &mut impl BufRead, shared: &Arc<Shared>) -> io::Result<u16> {
    let (done, waiting) = channel::<()>();
    let timer = Arc::clone(shared);
    spawn("winc-dap-timeout", move || {
        if waiting.recv_timeout(LISTEN) == Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
            timer.kill();
        }
    })?;
    let mut line = Vec::new();
    loop {
        line.clear();
        if stdout.take(LOG_BYTES as u64).read_until(b'\n', &mut line)? == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        if let Some(port) = port_in(&String::from_utf8_lossy(&line)) {
            drop(done);
            return Ok(port);
        }
    }
}

/// 返回一行文字中以本机监听地址 `主机:端口` 结尾的端口，没有时返回 `None`。
///
/// 只接受 IP 地址（含带方括号的 IPv6）或 `localhost` 且非零的端口，避免把日志中的时间戳或
/// `文件:行号` 误判为监听地址。
fn port_in(line: &str) -> Option<u16> {
    let token = line.split_whitespace().last()?;
    let token = token.rsplit_once("://").map_or(token, |(_, rest)| rest);
    let (host, port) = token.rsplit_once(':')?;
    let port: u16 = port.parse().ok()?;
    if port == 0 {
        return None;
    }
    let valid_host = host.eq_ignore_ascii_case("localhost")
        || host.parse::<std::net::IpAddr>().is_ok()
        || host
            .strip_prefix('[')
            .and_then(|inner| inner.strip_suffix(']'))
            .is_some_and(|inner| inner.parse::<std::net::Ipv6Addr>().is_ok());
    valid_host.then_some(port)
}

/// 把程序写到适配器标准输出的内容作为输出事件交出，直到结束。
fn forward_output(mut stdout: impl BufRead, events: &Events) {
    let mut line = Vec::new();
    loop {
        line.clear();
        match (&mut stdout)
            .take(LOG_BYTES as u64)
            .read_until(b'\n', &mut line)
        {
            Ok(1..) => {
                let text = String::from_utf8_lossy(&line).into_owned();
                if !events.push(Event::Output { text, error: false }) {
                    return;
                }
            }
            _ => return,
        }
    }
}

/// 读取标准错误并保留末尾的 [`LOG_BYTES`] 字节。
fn keep_log(mut stderr: impl Read, log: &Mutex<VecDeque<u8>>) {
    let mut buffer = [0; LOG_BYTES];
    while let Ok(n @ 1..) = stderr.read(&mut buffer) {
        let mut log = lock(log);
        let excess = (log.len() + n).saturating_sub(LOG_BYTES);
        log.drain(..excess);
        log.extend(&buffer[..n]);
    }
}

/// 返回错误的说明：标准错误有内容时用它，否则用 `error` 本身，适配器没有说明就退出时为空。
fn describe(error: &io::Error, shared: &Shared) -> String {
    let mut log = lock(&shared.log);
    let text = String::from_utf8_lossy(log.make_contiguous())
        .trim()
        .to_owned();
    if text.is_empty() && error.kind() != io::ErrorKind::UnexpectedEof {
        error.to_string()
    } else {
        text
    }
}

/// 构造应答适配器的 JSON 消息。
fn response_json(seq: u64, request: u64, command: &str, error: Option<&str>) -> String {
    let success = error.is_none();
    let mut body = format!(
        r#"{{"seq":{seq},"type":"response","request_seq":{request},"success":{success},"command":"#
    );
    crate::json::string(&mut body, command);
    body.push_str(r#","body":{}"#);
    if let Some(error) = error {
        body.push_str(r#","message":"#);
        crate::json::string(&mut body, error);
    }
    body.push('}');
    body
}

/// 读取并解码消息，直到会话丢弃。
///
/// # Errors
///
/// 读取失败或适配器关闭了连接时返回错误。
fn read(mut reader: impl BufRead, reply: &Sender<String>, events: &Events) -> io::Result<()> {
    let mut body = Vec::new();
    loop {
        match transport::read(&mut reader, &mut body)? {
            transport::Frame::End => {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            transport::Frame::Skipped(_) => continue,
            transport::Frame::Message => {}
        }
        let Ok(text) = std::str::from_utf8(&body) else {
            continue;
        };
        let pending = |seq| lock(&events.shared.pending).remove(&seq);
        match message::decode(text, pending) {
            Some(message::Decoded::Event(event)) => {
                if !events.push(event) {
                    return Ok(());
                }
            }
            Some(message::Decoded::Unsupported { seq, command }) => {
                let message = response_json(
                    events.shared.seq(),
                    seq,
                    &command,
                    Some("unsupported request"),
                );
                let _ = reply.send(message);
            }
            None => {}
        }
    }
}

/// 取得锁，持有锁的线程异常退出后照常使用其中的内容。
fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn port_in_rejects_non_address_colons_and_zero_port() {
        assert_eq!(
            port_in("DAP server listening at: 127.0.0.1:54321\n"),
            Some(54321)
        );
        assert_eq!(
            port_in("Debug server listening at [::1]:45678\r\n"),
            Some(45678)
        );
        assert_eq!(port_in("Listening on localhost:9229"), Some(9229));
        assert_eq!(port_in("2026-12-20 12:34:56"), None);
        assert_eq!(port_in("main.go:42"), None);
        assert_eq!(port_in("src/main.go:42"), None);
        assert_eq!(port_in("127.0.0.1:0"), None);
    }

    #[test]
    fn unsupported_reverse_request_replies_with_error_without_hanging() {
        let request = r#"{"seq":7,"type":"request","command":"handshake"}"#;
        let framed = format!("Content-Length: {}\r\n\r\n{request}", request.len());
        let (reply_tx, reply_rx) = channel();
        let (event_tx, _event_rx) = sync_channel(8);
        let shared = Arc::new(Shared {
            pending: Mutex::default(),
            next: AtomicU64::new(1),
            process: Mutex::new(None),
            connect: Arc::new(|_| Err(io::ErrorKind::NotConnected.into())),
            port: Mutex::new(None),
            stopped: AtomicBool::new(false),
            notified: AtomicBool::new(false),
            log: Mutex::default(),
        });
        let events = Events {
            send: event_tx,
            shared,
            wake: Arc::new(|| {}),
        };
        let _ = read(io::Cursor::new(framed.into_bytes()), &reply_tx, &events);
        let reply = reply_rx
            .try_recv()
            .expect("unsupported reverse request must send a DAP response");
        assert!(reply.contains(r#""type":"response""#), "{reply}");
        assert!(reply.contains(r#""request_seq":7"#), "{reply}");
        assert!(reply.contains(r#""success":false"#), "{reply}");
        assert!(reply.contains(r#""command":"handshake""#), "{reply}");
    }
}
