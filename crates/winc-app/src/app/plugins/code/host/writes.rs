//! 普通写入按窗口和路径排队，页面取得写入权后拦截先前受理的写入。

use std::io;
use std::sync::Condvar;
use std::sync::atomic::AtomicU64;

use super::*;

const MAX_BYTES: usize = 256 << 10;

#[derive(Debug, Default)]
struct Changes {
    paths: VecDeque<(Instant, Arc<Path>)>,
    bytes: usize,
    discarded: Option<Instant>,
}

type Queues = HashMap<Arc<Path>, VecDeque<(u64, Instant)>>;

#[derive(Debug, Default)]
struct State {
    changes: Mutex<Changes>,
    epoch: AtomicU64,
    next: AtomicU64,
    queues: Mutex<Queues>,
    ready: Condvar,
}

/// 窗口内的进程共享页面占用记录和正在进行的写入。
#[derive(Debug, Default)]
pub(in crate::app::plugins::code) struct Writes(std::sync::OnceLock<Arc<State>>);

impl Writes {
    /// 只记录页面开始修改、取得和释放保存目标的时刻。
    pub(in crate::app::plugins::code) fn changed(&self, path: &Path) {
        let state = self.0.get_or_init(Arc::default);
        let path = Arc::<Path>::from(path);
        let mut changes = state.changes.lock().unwrap_or_else(PoisonError::into_inner);
        changes.bytes += path.as_os_str().len();
        changes.paths.push_back((Instant::now(), path.clone()));
        while changes.bytes > MAX_BYTES || changes.paths.len() > process::MAX_TABS {
            let Some((at, path)) = changes.paths.pop_front() else {
                break;
            };
            changes.bytes -= path.as_os_str().len();
            changes.discarded = Some(at);
        }
        state.epoch.fetch_add(1, Ordering::Release);
        drop(changes);
        // 失效的首块不再阻塞页面释放目标之后受理的新写入。
        let removed = state
            .queues
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&path);
        if removed.is_some() {
            state.ready.notify_all();
        }
    }

    /// 分派到工作线程之前确定顺序，首块持有位置直到发布或放弃。
    pub(in crate::app::plugins::code) fn begin(
        &self,
        received: Instant,
        path: &Path,
    ) -> Arc<Ordinary> {
        let path = Arc::<Path>::from(path);
        let state = self.0.get_or_init(Arc::default);
        let id = state.next.fetch_add(1, Ordering::Relaxed);
        let until = Instant::now() + FILE_TIMEOUT;
        state
            .queues
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(path.clone())
            .or_default()
            .push_back((id, until));
        Arc::new(Ordinary {
            received,
            id,
            path,
            state: state.clone(),
        })
    }
}

pub(in crate::app::plugins::code) struct Ordinary {
    received: Instant,
    id: u64,
    path: Arc<Path>,
    state: Arc<State>,
}

impl Drop for Ordinary {
    fn drop(&mut self) {
        let mut queues = self
            .state
            .queues
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(queue) = queues.get_mut(&self.path) {
            queue.retain(|(id, _)| *id != self.id);
            if queue.is_empty() {
                queues.remove(&self.path);
            }
        }
        self.state.ready.notify_all();
    }
}

impl Ordinary {
    /// 等待时释放队列锁，未收齐的旧分块到期后不得再发布。
    fn wait(&self, access: &fs::FileAccess<'_>) -> io::Result<()> {
        let mut queues = self
            .state
            .queues
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        loop {
            let queue = queues
                .get_mut(&self.path)
                .ok_or(io::ErrorKind::AlreadyExists)?;
            let (id, until) = queue.front_mut().ok_or(io::ErrorKind::TimedOut)?;
            let now = Instant::now();
            if (access.cancelled)() || now >= access.deadline {
                return Err(io::ErrorKind::TimedOut.into());
            }
            if *id == self.id {
                *until = access.deadline;
                return Ok(());
            }
            if *id > self.id {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            if now >= *until {
                queue.pop_front();
                continue;
            }
            let delay = ((*until).min(access.deadline) - now).min(Duration::from_millis(250));
            queues = self
                .state
                .ready
                .wait_timeout(queues, delay)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// 复制有限的路径记录后释放锁，别名由文件所在主机核对。
    fn protected(&self, reserved: &[PathBuf]) -> io::Result<(u64, Vec<PathBuf>)> {
        let (epoch, recent) = {
            let changes = self
                .state
                .changes
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if changes.discarded.is_some_and(|at| at >= self.received) {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            let paths = changes
                .paths
                .iter()
                .rev()
                .take_while(|(at, _)| *at >= self.received)
                .map(|(_, path)| path.clone())
                .collect::<Vec<_>>();
            (self.state.epoch.load(Ordering::Acquire), paths)
        };
        let mut protected = reserved.to_vec();
        let mut bytes = reserved.iter().map(|p| p.as_os_str().len()).sum::<usize>();
        let target = winc_backend::locate(&self.path).map(|at| at.target);
        for other in recent {
            if winc_backend::locate(&other).map(|at| at.target) == target {
                bytes += other.as_os_str().len();
                if other == self.path || protected.len() == process::MAX_TABS || bytes > MAX_BYTES {
                    return Err(io::ErrorKind::AlreadyExists.into());
                }
                protected.push(other.to_path_buf());
            }
        }
        Ok((epoch, protected))
    }

    /// 发布前补查新增的页面占用，普通写入不绑定旧磁盘版本。
    ///
    /// # Errors
    ///
    /// 目标被页面占用、请求失效或文件操作失败时返回错误。
    pub(super) fn write(
        &self,
        path: &Path,
        data: &[u8],
        reserved: &[PathBuf],
        access: &fs::FileAccess<'_>,
    ) -> io::Result<Vec<u8>> {
        self.guarded(path, reserved, access, |guarded, protected| {
            guarded.write_excluding(path, data, None, protected)
        })
    }

    pub(in crate::app::plugins::code) fn guarded<T>(
        &self,
        path: &Path,
        reserved: &[PathBuf],
        access: &fs::FileAccess<'_>,
        publish: impl FnOnce(&fs::FileAccess<'_>, &[PathBuf]) -> io::Result<T>,
    ) -> io::Result<T> {
        self.wait(access)?;
        let (epoch, protected) = self.protected(reserved)?;
        let checked = std::cell::Cell::new(epoch);
        let conflict = std::cell::Cell::new(false);
        let stale = || {
            if self.state.epoch.load(Ordering::Acquire) == checked.get() {
                return false;
            }
            let Ok((now, paths)) = self.protected(&[]) else {
                return true;
            };
            let blocked = if access.session.is_none() {
                access.check_local_write(path, &paths).is_err()
            } else {
                paths.iter().any(|p| !protected.contains(p))
            };
            checked.set(now);
            blocked || self.state.epoch.load(Ordering::Acquire) != now
        };
        let guarded = fs::FileAccess {
            cancelled: &|| {
                if stale() {
                    conflict.set(true);
                }
                conflict.get() || (access.cancelled)()
            },
            ..*access
        };
        let result = publish(&guarded, &protected);
        if conflict.get() {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        result
    }
}
