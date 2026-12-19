//! 读取进度：后台读文件时累计已读的字节数，界面线程据此显示读了多少；界面线程不再需要结果时
//! （关闭了标签）取消读取。

use std::io::{self, Read};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// 一次读取的进度，克隆后与读取的线程共享。
#[derive(Debug, Clone, Default)]
pub struct ReadProgress(Arc<Counts>);

#[derive(Debug, Default)]
struct Counts {
    read: AtomicU64,
    total: AtomicU64,
    cancelled: AtomicBool,
}

impl ReadProgress {
    /// 已读的比例（0 到 1）；还不知道文件大小时为 `None`。
    pub fn fraction(&self) -> Option<f32> {
        let total = self.0.total.load(Ordering::Relaxed);
        let read = self.0.read.load(Ordering::Relaxed);
        (total > 0).then(|| (read as f64 / total as f64).min(1.0) as f32)
    }

    /// 开始读一个 `total` 字节的文件。
    pub fn begin(&self, total: u64) {
        self.0.read.store(0, Ordering::Relaxed);
        self.0.total.store(total, Ordering::Relaxed);
    }

    /// 又读了 `bytes` 个字节。
    pub fn add(&self, bytes: u64) {
        self.0.read.fetch_add(bytes, Ordering::Relaxed);
    }

    /// 取消读取：正在进行的读取随即以错误结束。
    pub fn cancel(&self) {
        self.0.cancelled.store(true, Ordering::Relaxed);
    }

    /// 读取是否已取消。
    pub fn is_cancelled(&self) -> bool {
        self.0.cancelled.load(Ordering::Relaxed)
    }
}

/// 返回读取被取消时的错误。
///
/// 不用 [`io::ErrorKind::Interrupted`]：标准库的读取循环遇到它会重试，读取不会停止。
pub(crate) fn cancelled() -> io::Error {
    io::Error::other("read cancelled")
}

/// 把读到的字节数计入 `progress` 的读取器。
pub(crate) struct Counted<'a, R> {
    pub inner: R,
    pub progress: Option<&'a ReadProgress>,
}

impl<R: Read> Read for Counted<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.progress.is_some_and(ReadProgress::is_cancelled) {
            return Err(cancelled());
        }
        let n = self.inner.read(buf)?;
        if let Some(progress) = self.progress {
            progress.add(n as u64);
        }
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_bytes_read_through_it_until_cancelled() {
        let progress = ReadProgress::default();
        assert_eq!(progress.fraction(), None);
        progress.begin(8);
        let mut reader = Counted {
            inner: &b"abcdefgh"[..],
            progress: Some(&progress),
        };
        let mut buf = [0; 6];
        reader.read_exact(&mut buf).unwrap();
        assert_eq!(progress.fraction(), Some(0.75));
        let _ = reader.read(&mut buf).unwrap();
        assert_eq!(progress.fraction(), Some(1.0));
        // 取消后的读取报错，不再读下去。
        progress.cancel();
        assert!(reader.read(&mut buf).is_err());
    }
}
