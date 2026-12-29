//! 等待输入法连接的数据，并在到达时唤醒事件循环。

use std::io;
use std::net::Shutdown;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::time::Duration;

/// 在后台线程中等待一个连接的数据。
///
/// 每次唤醒之后暂停等待，直到 [`Watch::drained`] 表明数据已经取完。丢弃时关闭连接并结束线程。
pub(super) struct Watch {
    /// 连接的另一个描述符。`UnixStream` 只用于关闭连接，连接本身也可以是 TCP。
    stream: Arc<UnixStream>,
    /// 已经唤醒事件循环，线程正在等待数据取完。
    woken: Arc<AtomicBool>,
    resume: Sender<()>,
}

impl Watch {
    /// 开始等待 `connection` 的数据，到达时调用 `wake`。
    pub(super) fn start(
        connection: BorrowedFd<'_>,
        wake: impl Fn() + Send + 'static,
    ) -> io::Result<Self> {
        let stream = Arc::new(UnixStream::from(connection.try_clone_to_owned()?));
        let woken = Arc::new(AtomicBool::new(false));
        let (resume, resumed) = channel();
        let watch = Watch {
            stream: stream.clone(),
            woken: woken.clone(),
            resume,
        };
        std::thread::Builder::new()
            .name("winc-xim".to_owned())
            .spawn(move || {
                loop {
                    if !readable(stream.as_fd(), None) {
                        continue;
                    }
                    woken.store(true, Ordering::Release);
                    wake();
                    if resumed.recv().is_err() {
                        return;
                    }
                }
            })?;
        Ok(watch)
    }

    /// 连接中已经没有数据，继续等待。
    pub(super) fn drained(&self) {
        if self.woken.swap(false, Ordering::AcqRel) {
            let _ = self.resume.send(());
        }
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        let _ = self.stream.shutdown(Shutdown::Both);
    }
}

/// 等到 `connection` 有数据或已经断开，最多等待 `timeout`，`None` 表示不限。返回是否等到。
pub(super) fn readable(connection: BorrowedFd<'_>, timeout: Option<Duration>) -> bool {
    let mut fd = libc::pollfd {
        fd: connection.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    // 不足一毫秒的部分进位，到期之前不会反复以零超时查询。
    let timeout = timeout.map_or(-1, |timeout| {
        timeout.as_micros().div_ceil(1000).try_into().unwrap_or(-1)
    });
    // SAFETY: 指针指向一个本地的 `pollfd`，其中的描述符在调用期间保持打开。
    unsafe { libc::poll(&raw mut fd, 1, timeout) > 0 }
}
