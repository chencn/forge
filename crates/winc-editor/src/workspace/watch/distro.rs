//! 在文件所在的机器上运行的监视程序：启动、接收它报告的变化，以及另外监视公共 Git 目录。
//!
//! WSL 发行版内是程序 `winc-watch`，标准输入结束时自行退出，因此 winc 异常退出时不会留下
//! 进程。远端主机上由服务进程运行同样的监视，经连接读取它的输出、写入命令，连接断开时由服务进程
//! 结束。
//! 消息格式见 `winc_watch` 的说明。

use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin};
#[cfg(all(test, unix))]
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use super::Pending;

/// 正常退出的最长等待时间（秒），超过时强制结束。
///
/// 程序读到标准输入结束后立即退出，这段时间用于 `wsl.exe` 转发。未经实测；等待在后台线程上进行，
/// 取值只决定异常情况下强制结束的时机。
const EXIT_GRACE: Duration = Duration::from_secs(2);
/// 等待退出时检查的间隔（毫秒）。
const EXIT_POLL: Duration = Duration::from_millis(20);

/// 已启动，尚未开始监视。
const STARTING: u8 = 0;
/// 正在监视。
const LIVE: u8 = 1;
/// 监视过，之后退出了；或已由 [`Helper`] 释放。
const EXITED: u8 = 2;
/// 未开始监视就退出了（发行版配置不允许运行等），重试也不会成功。
const FAILED: u8 = 3;
/// 超出系统允许的监视数量，重试也不会成功。
const LIMITED: u8 = 4;
/// 开始监视后超出系统允许的监视数量：已有的目录仍在监视，新建的目录不一定。
const PARTIAL: u8 = 5;

/// 接收监视程序的一条消息（不含结尾 NUL）。
type Follower = Box<dyn FnMut(&[u8]) + Send>;

/// 共用一项监视的各方及其编号，监视结束后为 `None`。
type Followers = Arc<Mutex<Option<Vec<(u64, Follower)>>>>;

/// 正在运行的远端监视，供同一目录的其他使用者加入。
static REMOTES: Mutex<Vec<Weak<Remote>>> = Mutex::new(Vec::new());

/// 下一个使用者的编号。
static NEXT: AtomicU64 = AtomicU64::new(0);

/// 远端主机上的一项监视，最后一个使用者释放时结束。
struct Remote {
    /// 监视的目录（虚拟路径）。
    dir: PathBuf,
    /// 是否只监视这一层。
    shallow: bool,
    /// 发给监视的命令，由后台线程写出。
    commands: mpsc::Sender<Vec<u8>>,
    stopper: winc_backend::remote::Stopper,
    followers: Followers,
    state: Arc<AtomicU8>,
}

impl Drop for Remote {
    fn drop(&mut self) {
        self.state.store(EXITED, Ordering::Relaxed);
        self.stopper.stop();
    }
}

/// 返回把消息中的路径经 `to_local` 转换后交给 `record` 的接收方。
pub(super) fn follower(
    to_local: impl Fn(&str) -> PathBuf + Send + 'static,
    mut record: impl FnMut(Report) + Send + 'static,
) -> Follower {
    Box::new(move |message| {
        if let Some(report) = parse(message, &to_local) {
            record(report);
        }
    })
}

/// 运行中的监视程序。释放时结束它，与其他使用者共用时只退出共用。
pub(crate) struct Helper {
    child: Option<Child>,
    stdin: Option<ChildStdin>,
    /// 远端主机上的监视，和这个使用者的编号。
    remote: Option<(Arc<Remote>, u64)>,
    state: Arc<AtomicU8>,
}

impl Helper {
    /// 运行 `command`，在后台线程上把报告的路径（经 `to_local` 转换）交给 `record`。
    ///
    /// `command` 只需设置程序和参数。监视之后意外结束时要求重新扫描一次。
    ///
    /// # Errors
    ///
    /// `command` 无法启动时返回错误。
    #[cfg(all(test, unix))]
    pub(super) fn spawn(
        mut command: Command,
        to_local: impl Fn(&str) -> PathBuf + Send + 'static,
        record: impl Fn(Report) + Send + 'static,
    ) -> io::Result<Helper> {
        let state = Arc::new(AtomicU8::new(STARTING));
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let stdin = child.stdin.take().expect("stdin 是管道");
        let stdout = child.stdout.take().expect("stdout 是管道");
        read(stdout, Arc::clone(&state), follower(to_local, record))?;
        Ok(Helper {
            child: Some(child),
            stdin: Some(stdin),
            remote: None,
            state,
        })
    }

    /// 加入目录 `dir`（虚拟路径）上正在运行的远端监视，`shallow` 为真时只需监视这一层。
    ///
    /// 已经开始监视时立即告知 `follower`。
    ///
    /// # Errors
    ///
    /// 没有可以加入的监视时交还 `follower`。
    pub(super) fn join(dir: &Path, shallow: bool, follower: Follower) -> Result<Helper, Follower> {
        let remote = (lock(&REMOTES).iter().filter_map(Weak::upgrade))
            .find(|remote| remote.dir == dir && (shallow || !remote.shallow));
        let Some(remote) = remote else {
            return Err(follower);
        };
        let mut followers = lock(&remote.followers);
        let state = remote.state.load(Ordering::Relaxed);
        let Some(all) = followers
            .as_mut()
            .filter(|_| matches!(state, STARTING | LIVE | PARTIAL))
        else {
            return Err(follower);
        };
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        all.push((id, follower));
        if state != STARTING
            && let Some((_, follower)) = all.last_mut()
        {
            follower(b"S");
            if state == PARTIAL {
                follower(b"E");
            }
        }
        drop(followers);
        Ok(Helper {
            child: None,
            stdin: None,
            state: Arc::clone(&remote.state),
            remote: Some((remote, id)),
        })
    }

    /// 读取目录 `dir` 上的远端监视 `running` 的输出，消息交给 `follower`，之后可以由其他使用者
    /// 加入。`running` 须以保持打开的标准输入启动，`shallow` 表示它只监视这一层。
    ///
    /// # Errors
    ///
    /// 无法创建读写的线程时返回错误。
    pub(super) fn remote(
        running: winc_backend::remote::Running,
        dir: &Path,
        shallow: bool,
        follower: Follower,
    ) -> io::Result<Helper> {
        let stopper = running.stopper();
        // 写出和关闭输入都可能等待停滞的网络，不能在界面线程上进行。线程持有输入，发送端
        // 丢弃后关闭。
        let mut input = running.input();
        let (commands, queued) = mpsc::channel::<Vec<u8>>();
        thread::Builder::new()
            .name("winc-watch 写".into())
            .spawn(move || {
                for command in queued {
                    if input.write_all(&command).is_err() {
                        return;
                    }
                }
            })?;
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let state = Arc::new(AtomicU8::new(STARTING));
        let followers: Followers = Arc::new(Mutex::new(Some(vec![(id, follower)])));
        let remote = Arc::new(Remote {
            dir: dir.to_path_buf(),
            shallow,
            commands,
            stopper,
            followers: Arc::clone(&followers),
            state: Arc::clone(&state),
        });
        let shared = Shared(followers);
        read(
            running,
            Arc::clone(&state),
            Box::new(move |message| shared.send(message)),
        )?;
        let mut remotes = lock(&REMOTES);
        remotes.retain(|remote| remote.strong_count() > 0);
        remotes.push(Arc::downgrade(&remote));
        drop(remotes);
        Ok(Helper {
            child: None,
            stdin: None,
            remote: Some((remote, id)),
            state,
        })
    }

    /// 程序是否正在监视整个目录。
    pub(super) fn live(&self) -> bool {
        self.state.load(Ordering::Relaxed) == LIVE
    }

    /// 程序是否正在监视，包括只监视部分目录。
    pub(crate) fn watching(&self) -> bool {
        matches!(self.state.load(Ordering::Relaxed), LIVE | PARTIAL)
    }

    /// 程序是否在监视过之后退出了：发行版恢复后重新启动可能成功。
    pub(super) fn exited(&self) -> bool {
        self.state.load(Ordering::Relaxed) == EXITED
    }

    /// 让程序另外监视它所在系统上的目录 `path`。
    pub(super) fn watch(&mut self, path: &str) {
        self.send(b'W', path);
    }

    /// 让程序不再监视它所在系统上的目录 `path`。
    pub(super) fn unwatch(&mut self, path: &str) {
        self.send(b'U', path);
    }

    /// 向代替程序的测试脚本发送一行，推进脚本。
    #[cfg(all(test, unix))]
    pub(super) fn send_line(&mut self) {
        if let Some(stdin) = &mut self.stdin {
            let _ = stdin.write_all(b"go\n").and_then(|()| stdin.flush());
        }
    }

    /// 发送一条命令；程序已退出时什么也不做，退出由读线程发现。
    fn send(&mut self, kind: u8, path: &str) {
        let mut message = vec![kind];
        message.extend_from_slice(path.as_bytes());
        message.push(0);
        if let Some((remote, _)) = &self.remote {
            let _ = remote.commands.send(message);
        } else if let Some(stdin) = &mut self.stdin {
            let _ = stdin.write_all(&message).and_then(|()| stdin.flush());
        }
    }
}

impl Drop for Helper {
    /// 关闭标准输入让程序自行退出，超时后才强制结束：结束 `wsl.exe` 不一定能结束发行版内的进程。
    /// 远端主机上的监视由服务进程结束。
    fn drop(&mut self) {
        if let Some((remote, id)) = self.remote.take() {
            if let Some(followers) = lock(&remote.followers).as_mut() {
                followers.retain(|(other, _)| *other != id);
            }
            return;
        }
        self.state.store(EXITED, Ordering::Relaxed);
        drop(self.stdin.take());
        let Some(mut child) = self.child.take() else {
            return;
        };
        thread::spawn(move || {
            let deadline = Instant::now() + EXIT_GRACE;
            while Instant::now() < deadline {
                if !matches!(child.try_wait(), Ok(None)) {
                    return;
                }
                thread::sleep(EXIT_POLL);
            }
            let _ = child.kill();
            let _ = child.wait();
        });
    }
}

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}

/// 共用监视的各方，释放时不再接受加入，并释放各方。
struct Shared(Followers);

impl Shared {
    /// 把消息依次交给各方。
    fn send(&self, message: &[u8]) {
        for (_, follower) in lock(&self.0).iter_mut().flatten() {
            follower(message);
        }
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        let followers = lock(&self.0).take();
        drop(followers);
    }
}

/// 在后台线程上读取监视程序的输出 `stdout`，更新 `state` 并把消息交给 `follower`。监视之后意外
/// 结束时要求重新扫描一次。
fn read(
    stdout: impl io::Read + Send + 'static,
    state: Arc<AtomicU8>,
    mut follower: Follower,
) -> io::Result<()> {
    thread::Builder::new()
        .name("winc-watch 读".into())
        .spawn(move || {
            // 由 `Helper` 释放时状态已经是 `EXITED`，不再改变。
            let exchange =
                |from, to| state.compare_exchange(from, to, Ordering::Relaxed, Ordering::Relaxed);
            for message in BufReader::new(stdout).split(0).map_while(Result::ok) {
                match message.first() {
                    Some(b'S') => _ = exchange(STARTING, LIVE),
                    Some(b'E') if exchange(LIVE, PARTIAL).is_err() => {
                        let _ = exchange(STARTING, LIMITED);
                    }
                    _ => {}
                }
                follower(&message);
            }
            if exchange(LIVE, EXITED).is_ok() {
                follower(b"R");
            } else if exchange(PARTIAL, LIMITED).is_err() {
                let _ = exchange(STARTING, FAILED);
            }
        })?;
    Ok(())
}

/// 监视程序报告的一项内容。
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Report {
    /// 开始监视。
    Started,
    /// 路径发生变化。
    Path {
        /// 发生变化的路径。
        path: PathBuf,
        /// 是否新建或改名到这里。
        arrived: bool,
    },
    /// 需要重新扫描整个目录。
    Rescan,
    /// 超出系统允许的监视数量。
    Limit,
}

/// 解析一条不含结尾 NUL 的消息；未知的消息返回 `None`。
fn parse(message: &[u8], to_local: &impl Fn(&str) -> PathBuf) -> Option<Report> {
    match message.split_first()? {
        (b'S', _) => Some(Report::Started),
        (kind @ (b'P' | b'C'), path) => Some(Report::Path {
            path: to_local(&String::from_utf8_lossy(path)),
            arrived: *kind == b'C',
        }),
        (b'R', _) => Some(Report::Rescan),
        (b'E', _) => Some(Report::Limit),
        _ => None,
    }
}

/// 把 `report` 记入 `pending`，需要唤醒界面线程时返回 `true`。
pub(super) fn apply(pending: &Mutex<Pending>, base: &Path, report: Report) -> bool {
    let mut pending = pending.lock().unwrap_or_else(PoisonError::into_inner);
    match report {
        Report::Path { path, .. } => pending.add_paths(base, [path]),
        // 开始监视时重新扫描一次，弥补打开目录到开始监视之间的变化。
        Report::Started | Report::Rescan => pending.rescan = true,
        Report::Limit => pending.limit = true,
    }
    pending.wake_due()
}
