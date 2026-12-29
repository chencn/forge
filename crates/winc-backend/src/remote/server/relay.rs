//! 运行中的命令向本机提问的通道：命令的 askpass 程序（服务进程自身，见 [`answer_from_server`]）
//! 连上通道提问，服务进程把提示转给对端，等到用户答复后写回。
//!
//! Unix 上通道是一个套接字，放在新建的、权限为 0700 的临时目录里，只有用户本人可以访问。Windows
//! 上是只监听本机回环地址的 TCP 端口，连上来的一方先出示随机的口令，口令只在命令的环境中。

use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, PoisonError, mpsc};
use std::thread;

use super::{Job, Output, kind, write_frame};
use crate::remote::wire::Writer;

/// 一次提问的内容上限（字节，64 KiB）：提示是一两行文字，远小于此；超出的部分不读。
const ASK_MAX: usize = 64 << 10;

/// 一个命令的提问通道；丢弃时停止接受连接并清理。
pub(super) struct Relay {
    /// 交给命令的地址，写进环境变量 [`ASKPASS_SOCKET`](crate::remote::ASKPASS_SOCKET)。
    address: std::ffi::OsString,
    done: Arc<AtomicBool>,
    /// Unix 上套接字所在的临时目录。
    #[cfg(unix)]
    dir: std::path::PathBuf,
    /// Windows 上监听的本机地址。
    #[cfg(windows)]
    local: std::net::SocketAddr,
}

impl Relay {
    /// 交给命令的地址。
    pub(super) fn address(&self) -> &std::ffi::OsStr {
        &self.address
    }

    /// 建立通道并开始接受连接；`id` 是命令的请求号。
    pub(super) fn open(id: u32, job: &Arc<Job>, output: &Output) -> io::Result<Self> {
        let done = Arc::new(AtomicBool::new(false));
        #[cfg(unix)]
        let (relay, accept) = {
            use std::os::unix::fs::DirBuilderExt;

            let name = format!("winc-ask-{}-{id}", std::process::id());
            let dir = std::env::temp_dir().join(name);
            std::fs::DirBuilder::new().mode(0o700).create(&dir)?;
            let socket = dir.join("ask");
            let listener = match std::os::unix::net::UnixListener::bind(&socket) {
                Ok(listener) => listener,
                Err(error) => {
                    let _ = std::fs::remove_dir(&dir);
                    return Err(error);
                }
            };
            let relay = Self {
                address: socket.into_os_string(),
                done: Arc::clone(&done),
                dir,
            };
            let accept = move || {
                listener
                    .accept()
                    .map(|(stream, _)| (stream, None::<String>))
            };
            (relay, accept)
        };
        #[cfg(windows)]
        let (relay, accept) = {
            let listener = std::net::TcpListener::bind(("127.0.0.1", 0))?;
            let local = listener.local_addr()?;
            let token = token();
            let relay = Self {
                address: format!("{local} {token}").into(),
                done: Arc::clone(&done),
                local,
            };
            let accept = move || {
                listener
                    .accept()
                    .map(|(stream, _)| (stream, Some(token.clone())))
            };
            (relay, accept)
        };
        let (job, output) = (Arc::clone(job), Arc::clone(output));
        thread::spawn(move || {
            let mut ticket = 0;
            // 等连接时不轮询：通道关闭时自己连上来一次，把这里唤醒（见 `Drop`）。
            while let Ok((stream, token)) = accept() {
                if done.load(Ordering::Relaxed) {
                    return;
                }
                ticket += 1;
                let (job, output) = (Arc::clone(&job), Arc::clone(&output));
                // 每次提问各用一个线程：等用户答复期间不耽误别的提问。
                thread::spawn(move || {
                    let _ = relay_one(stream, token.as_deref(), (id, ticket), &job, &output);
                });
            }
        });
        Ok(relay)
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.done.store(true, Ordering::Relaxed);
        #[cfg(unix)]
        {
            let _ = std::os::unix::net::UnixStream::connect(&self.address);
            let _ = std::fs::remove_file(&self.address);
            let _ = std::fs::remove_dir(&self.dir);
        }
        #[cfg(windows)]
        let _ = std::net::TcpStream::connect(self.local);
    }
}

/// 返回一个随机的口令（32 位十六进制）。
#[cfg(windows)]
fn token() -> String {
    use std::hash::{BuildHasher, RandomState};

    // 每个 `RandomState` 带有系统随机数生成的种子，两次取值互不相关。
    let half = || RandomState::new().hash_one(std::process::id());
    format!("{:016x}{:016x}", half(), half())
}

/// 处理 askpass 程序的一次提问：读入它发来的提问方式和提示，转给对端，等到答复后写回。
///
/// 发来的内容是口令（只在 Windows 上有）、提问的方式、提示的文字，前两项各以换行结束；写回的
/// 第一个字节是有没有答复，其后是答复。口令不符时不转给对端，按没有答复处理。
fn relay_one(
    mut stream: impl Read + Write,
    token: Option<&str>,
    (id, ticket): (u32, u32),
    job: &Job,
    output: &Output,
) -> io::Result<()> {
    let mut request = Vec::new();
    (&mut stream)
        .take(ASK_MAX as u64)
        .read_to_end(&mut request)?;
    let mut rest = request.as_slice();
    if let Some(token) = token {
        let (given, after) = split_line(rest);
        if given != token.as_bytes() {
            return stream.write_all(&[0]);
        }
        rest = after;
    }
    let (mode, prompt) = split_line(rest);
    let (sender, answer) = mpsc::channel();
    {
        let mut asks = job.asks.lock().unwrap_or_else(PoisonError::into_inner);
        if asks.closed {
            return stream.write_all(&[0]);
        }
        asks.waiting.insert(ticket, sender);
    }
    let payload = Writer::default().u32(ticket).bytes(mode).bytes(prompt);
    write_frame(output, kind::ASK, id, &payload.finish())?;
    // 命令结束、连接断开时发送端被丢弃：按没有答复处理。
    match answer.recv().ok().flatten() {
        Some(reply) => {
            stream.write_all(&[1])?;
            stream.write_all(&reply)
        }
        None => stream.write_all(&[0]),
    }
}

/// 把 `bytes` 在第一个换行处分开，返回换行之前和之后的部分；没有换行时前一部分为空。
fn split_line(bytes: &[u8]) -> (&[u8], &[u8]) {
    match bytes.iter().position(|&b| b == b'\n') {
        Some(at) => (&bytes[..at], &bytes[at + 1..]),
        None => (&[], bytes),
    }
}

/// 作为命令的 askpass 程序运行时调用：把提示 `prompt` 交给启动该命令的服务进程（经环境变量
/// [`ASKPASS_SOCKET`](crate::remote::ASKPASS_SOCKET) 给出的通道），返回用户的答复；用户没有
/// 答复时返回 `None`。
///
/// # Errors
///
/// 没有该环境变量，或无法连接、读写通道时返回对应的 `io::Error`。
pub fn answer_from_server(prompt: &[u8]) -> io::Result<Option<Vec<u8>>> {
    let address = std::env::var_os(crate::remote::ASKPASS_SOCKET)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no askpass socket"))?;
    let mode = std::env::var_os("SSH_ASKPASS_PROMPT").unwrap_or_default();
    let mut message = Vec::new();
    #[cfg(unix)]
    let mut stream = std::os::unix::net::UnixStream::connect(&address)?;
    #[cfg(windows)]
    let mut stream = {
        let address = address.to_string_lossy();
        let (local, token) = address
            .split_once(' ')
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "bad askpass address"))?;
        message.extend_from_slice(token.as_bytes());
        message.push(b'\n');
        std::net::TcpStream::connect(local)?
    };
    message.extend_from_slice(&crate::host_path::bytes(&mode));
    message.push(b'\n');
    message.extend_from_slice(prompt);
    stream.write_all(&message)?;
    stream.shutdown(std::net::Shutdown::Write)?;
    let mut reply = Vec::new();
    stream.read_to_end(&mut reply)?;
    Ok(match reply.split_first() {
        Some((1, answer)) => Some(answer.to_vec()),
        _ => None,
    })
}
