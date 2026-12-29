//! 远端 TCP 端口转发隧道（[`kind::CONNECT`]）：建立到远端 `host:port` 的连接并双向转发。

use super::*;

/// 连接远端目标主机和端口的超时时间（秒）。
const TUNNEL_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// 端口转发隧道单次读取缓冲区大小（64 KiB）。
const TUNNEL_CHUNK: usize = 64 << 10;

/// 登记并启动一条 TCP 端口转发隧道（[`kind::CONNECT`]）。
///
/// 在收到帧的线程上先行登记任务与输入通道，避免紧随其后的 [`kind::INPUT`] / [`kind::CANCEL`]
/// 在远端连接尚未建立时丢失。
pub(super) fn start_tunnel(frame: Frame, output: &Output, running: &Running) {
    let id = frame.id;
    let job = Arc::new(Job::default());
    let (tx, rx) = mpsc::sync_channel(128);
    *job.input.lock().unwrap_or_else(PoisonError::into_inner) = Some(InputSender::Bounded(tx));
    *job.queued.lock().unwrap_or_else(PoisonError::into_inner) = Some(rx);
    *job.credit.lock().unwrap_or_else(PoisonError::into_inner) = wire::WINDOW;
    running
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(id, Arc::clone(&job));
    let output = Arc::clone(output);
    let running = Arc::clone(running);
    thread::spawn(move || {
        match run_tunnel(&frame.payload, id, &output, &job) {
            Ok(true) => {
                let _ = reply(&output, id, Ok(Vec::new()));
            }
            Ok(false) => {
                let err = io::Error::new(io::ErrorKind::Interrupted, "cancelled");
                let _ = reply(&output, id, Err(err));
            }
            Err(err) => {
                let _ = reply(&output, id, Err(err));
            }
        }
        job.cancel();
        running
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&id);
    });
}

/// 连接到目标地址并双向转发数据，收到远端 EOF 后先发送空 [`kind::CHUNK`] 告知客户端写半部
/// 结束（保留回复通道以便上传流控继续接收 [`kind::CREDIT`]），待写线程结束后再回送终结
/// [`kind::OK`]。返回 `Ok(false)` 表示被取消、尚未回送终结帧。
fn run_tunnel(payload: &[u8], id: u32, output: &Output, job: &Arc<Job>) -> io::Result<bool> {
    let mut input = Reader::new(payload);
    let host = std::str::from_utf8(input.bytes()?)
        .map_err(|_| wire::invalid("host not utf-8"))?
        .to_owned();
    let port = u16::try_from(input.u32()?).map_err(|_| wire::invalid("port out of range"))?;
    input.finish()?;

    if job.cancelled.load(Ordering::Relaxed) {
        return Ok(false);
    }
    let mut stream = connect_remote(&host, port)?;
    let _ = stream.set_nodelay(true);
    // Windows 上 `shutdown(Both)` 不一定唤醒阻塞中的 `recv`，设短超时以便及时感知取消。
    let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
    let mut write_half = stream.try_clone()?;
    {
        let mut slot = job.socket.lock().unwrap_or_else(PoisonError::into_inner);
        *slot = Some(stream.try_clone()?);
    }
    if job.cancelled.load(Ordering::Relaxed) {
        let _ = stream.shutdown(std::net::Shutdown::Both);
        return Ok(false);
    }

    let rx = job
        .queued
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
    let writer_output = Arc::clone(output);
    let writer = thread::spawn(move || {
        if let Some(rx) = rx {
            let mut written = 0usize;
            while let Ok(data) = rx.recv() {
                if write_half.write_all(&data).is_err() {
                    break;
                }
                written += data.len().max(wire::TUNNEL_UPLOAD_CHARGE);
                if written >= wire::WINDOW / 2 {
                    let credit = Writer::default().u32(written as u32).finish();
                    if write_frame(&writer_output, kind::CREDIT, id, &credit).is_err() {
                        break;
                    }
                    written = 0;
                }
            }
        }
        let _ = write_half.shutdown(std::net::Shutdown::Write);
    });

    let mut buf = vec![0u8; TUNNEL_CHUNK];
    let read_result = loop {
        match stream.read(&mut buf) {
            Ok(0) => {
                let _ = write_frame(output, kind::CHUNK, id, &[]);
                break Ok(true);
            }
            Ok(n) => {
                if !tunnel_credit(job, n) {
                    break Ok(false);
                }
                if let Err(err) = write_frame(output, kind::CHUNK, id, &buf[..n]) {
                    break Err(err);
                }
            }
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err)
                if matches!(
                    err.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                if job.cancelled.load(Ordering::Relaxed) {
                    break Ok(false);
                }
            }
            Err(_) if job.cancelled.load(Ordering::Relaxed) => break Ok(false),
            Err(err) => break Err(err),
        }
    };
    if !matches!(read_result, Ok(true)) {
        // 先关连接与输入通道让写线程立即退出，由调用方统一回送终结错误帧。
        job.cancel();
    }
    // 远端关闭写半部（`OK`）后保留任务登记，等待客户端写完并发送 `INPUT_END` 或 `CANCEL`。
    let _ = writer.join();
    read_result
}

/// 解析并连接到远端 `host:port`（每个候选地址最多等待 [`TUNNEL_CONNECT_TIMEOUT`]）。
fn connect_remote(host: &str, port: u16) -> io::Result<std::net::TcpStream> {
    use std::net::{TcpStream, ToSocketAddrs};
    let mut last_err = None;
    for addr in (host, port).to_socket_addrs()? {
        match TcpStream::connect_timeout(&addr, TUNNEL_CONNECT_TIMEOUT) {
            Ok(stream) => return Ok(stream),
            Err(err) => last_err = Some(err),
        }
    }
    Err(last_err.unwrap_or_else(|| io::Error::new(io::ErrorKind::AddrNotAvailable, "no address")))
}

/// 隧道发送前等待对端流控额度，返回是否允许继续发送。
fn tunnel_credit(job: &Job, bytes: usize) -> bool {
    let mut credit = job.credit.lock().unwrap_or_else(PoisonError::into_inner);
    while *credit < bytes && !job.cancelled.load(Ordering::Relaxed) {
        credit = job
            .granted
            .wait(credit)
            .unwrap_or_else(PoisonError::into_inner);
    }
    if job.cancelled.load(Ordering::Relaxed) {
        return false;
    }
    *credit -= bytes;
    true
}
