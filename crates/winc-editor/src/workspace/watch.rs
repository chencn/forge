//! 监视打开的目录：其他程序在目录中新建、删除、重命名或改写文件时，系统发出通知（macOS 为
//! FSEvents，Linux 为 inotify，Windows 为 ReadDirectoryChangesW，均经由 `notify` crate 接入）。
//!
//! 文件树、⌘P 的文件表和已打开的文档据此按路径各自更新，不必重新遍历整个目录。收集在 `notify`
//! 自己的线程上进行，第一条变化到达时唤醒界面线程一次，界面线程稍后用 [`Watcher::take`] 一次取走
//! 全部变化，因此密集改动只处理一次。
//!
//! Windows 上 WSL 发行版中的目录由发行版内的程序监视（`distro`）：经文件共享的通知不一定送达。

mod distro;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use notify::event::EventKind;
use notify::{ErrorKind, RecommendedWatcher, RecursiveMode, Watcher as _};

pub(crate) use distro::{Helper, Report};

/// 一批变化最多记录的路径数（个）。
///
/// 超过该数量时不再逐个记录，改为重新扫描整个目录（切换分支、`npm install` 等一次改动成千上万个
/// 文件的情况）。该值取自调参。
const MAX_PATHS: usize = 4096;

/// 处理一批目录变化用了 `took` 之后到处理下一批之前的间隔，用时很短时不间隔。
///
/// 其他程序可以在几十秒内持续修改同一个目录。目录中文件很多时每批都要重新列出全部文件，间隔取
/// 用时的 9 倍（最长 2 秒），使其最多占用一个核心的十分之一左右。
pub fn rest_after(took: Duration) -> Option<Duration> {
    (took >= Duration::from_millis(5)).then(|| (took * 9).min(Duration::from_secs(2)))
}

/// 一批累积的文件系统变化。
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Changes {
    /// 发生变化的路径（绝对路径），对应的文件可能已被删除。
    pub paths: Vec<PathBuf>,
    /// 是否需要重新扫描整个目录：系统报告通知丢失、监视出错，或变化的路径超过 `MAX_PATHS` 个。
    ///
    /// 为 `true` 时 `paths` 不完整（此后的路径不再记录），调用方应当整个重新扫描，不依赖 `paths`。
    pub rescan: bool,
    /// 某个 `.git` 本身，或其中的 `HEAD`、`index`、`packed-refs`、`config`、`refs/` 是否变了：
    /// 提交、暂存、切换分支、改动远程以及新建、删除仓库等操作，Git 模块据此刷新或重新查找仓库。
    ///
    /// 这些路径不在 `paths` 里。
    pub git: bool,
    /// `git` 为 `true` 时，上述变化各自所在的 `.git` 或公共 Git 目录。
    pub git_dirs: Vec<PathBuf>,
    /// 本批 Git 通知中只有索引变化，无需重读分支、储藏和标签。
    pub git_index_only: bool,
    /// 某个 `.git` 本身是否变了（新建、删除仓库）；为 `true` 时 `git` 同样为 `true`。
    ///
    /// 移动仓库或其上级目录时，监视可能只在 `paths` 中报告目录路径。
    pub repository: bool,
    /// `.git/config` 或 `.git` 本身是否变了：远程列表、推送/变基配置、提交模板等低频元数据
    /// 仅在此类变化或首次刷新时重新读取。
    pub git_config: bool,
}

impl Changes {
    /// 是否没有任何变化：没有路径，`.git` 没变，也不需要重新扫描。
    pub fn is_empty(&self) -> bool {
        self.paths.is_empty() && !self.rescan && !self.git
    }
}

#[derive(Default)]
struct Pending {
    /// 只监视根目录这一层的直接子项（工作区外已打开文件的父目录）：不做 Git 或排除规则过滤。
    shallow: bool,
    track_root_entries: bool,
    root_entries_changed: bool,
    paths: HashSet<PathBuf>,
    rescan: bool,
    git: Option<GitChange>,
    /// `git` 记录的变化所在的 Git 目录。
    git_dirs: HashSet<PathBuf>,
    repository: bool,
    /// 是否超出了系统允许的监视数量且尚未告知用户。
    limit: bool,
    /// 本机的系统监视器是否超出过系统允许的监视数量，或已因出错而停止：有的目录没有监视，
    /// 通知不完整。
    limited: bool,
    /// 在打开的目录之外另外监视的公共 Git 目录。
    git_dir: Option<PathBuf>,
    /// 当前工作树自己的 Git 目录（主工作树为 `<repo>/.git`，附属工作树为
    /// `<repo>/.git/worktrees/<name>`）；用于过滤同仓库其他工作树的 `index`/`HEAD` 噪音。
    own_git_dir: Option<PathBuf>,
    /// 收集到第一条变化后是否已唤醒过界面线程；在 [`Watcher::take`] 取走之前不再重复唤醒。
    woken: bool,
}

impl Pending {
    /// 记录发生变化的路径 `paths`（`base` 是打开的目录）。
    fn add_paths(&mut self, base: &Path, paths: impl IntoIterator<Item = PathBuf>) {
        if self.shallow {
            if !self.rescan {
                for path in paths {
                    if path == base || path.parent() == Some(base) {
                        self.paths.insert(path);
                    }
                }
                if self.paths.len() > MAX_PATHS {
                    self.paths.clear();
                    self.rescan = true;
                }
            }
            return;
        }
        // 已经要重新扫描时不再记录路径（反正用不上），只看 `.git` 是否变化。
        for path in paths {
            if self.track_root_entries && (path == base || path.parent() == Some(base)) {
                self.root_entries_changed = true;
            }
            // 另外监视的公共 Git 目录不一定以 `.git` 结尾（子模块），其中的 `config` 同样算。
            let outside_config = (self.git_dir.as_deref())
                .is_some_and(|dir| path.parent() == Some(dir) && path.ends_with("config"));
            if outside_config {
                self.git = Some(GitChange::Config);
                self.git_dirs.extend(self.git_dir.clone());
            } else if let Some(change) = git_state(&path, self.own_git_dir.as_deref()) {
                self.git = self.git.max(Some(change));
                self.repository |= path.file_name() == Some(std::ffi::OsStr::new(".git"));
                if let Some(dir) = path.ancestors().find(|dir| dir.ends_with(".git"))
                    && !self.git_dirs.contains(dir)
                {
                    self.git_dirs.insert(dir.to_path_buf());
                }
            } else if (self.git_dir.as_ref()).is_some_and(|dir| path.starts_with(dir)) {
                // 公共 Git 目录里的其他文件不是打开的目录里的东西。
            } else if !self.rescan && !hidden(base, &path) {
                self.paths.insert(path);
            }
        }
        if self.paths.len() > MAX_PATHS {
            self.paths.clear();
            self.rescan = true;
        }
    }

    /// 记下本机的系统监视器超出了系统允许的监视数量。只在第一次时告知用户并要求重新扫描：此后
    /// 每新建一批目录都会再次超出。
    fn limit_reached(&mut self) {
        if !self.limited {
            self.limited = true;
            self.limit = true;
            self.rescan = true;
        }
    }

    /// 是否该唤醒界面线程：有内容且这一批还没有唤醒过；返回 `true` 时记为已唤醒。
    fn wake_due(&mut self) -> bool {
        let due = !self.woken
            && (self.rescan
                || self.git.is_some()
                || self.limit
                || self.root_entries_changed
                || !self.paths.is_empty());
        self.woken |= due;
        due
    }
}

/// 实际执行监视的部分，释放时停止监视。
enum Inner {
    /// 本机的系统监视器。
    System(RecommendedWatcher),
    /// WSL 发行版内的监视程序。
    Distro(Helper),
}

/// 目录监视器：后台线程累积变化，界面线程一次取走。
///
/// 释放（drop）`Watcher` 即停止监视。
pub struct Watcher {
    root: PathBuf,
    pending: Arc<Mutex<Pending>>,
    inner: Inner,
}

/// 链接 `link` 指向的目录 `real` 是否大到不能整棵监视：它包含链接自己（指向上级目录），或
/// 包含主目录 `home`。这样的链接只监视它的这一层。
///
/// 整棵监视在有的系统上要给每个子目录登记一次：指向上级目录、主目录或根目录的链接会把整棵
/// 树都登记上，占满系统的监视名额。
fn is_wide(link: &Path, real: &Path, home: Option<&Path>) -> bool {
    link.starts_with(real) || home.is_some_and(|home| home.starts_with(real))
}

impl Watcher {
    /// 开始递归监视 `root` 及其所有子目录。
    ///
    /// 有变化时在后台线程上调用 `wake`，同一批变化只调用一次。`root` 位于 WSL 发行版中时优先使用
    /// 发行版内的监视程序；程序不存在或无法启动时使用系统监视器，[`Watcher::reliable`] 为假。
    ///
    /// 子目录超出系统允许的监视数量时返回不监视任何目录的监视器，不调用 `wake`，由
    /// [`Watcher::take_limit`] 告知。
    ///
    /// # Errors
    ///
    /// 系统无法创建监视器或无法监视该目录时返回 `notify::Error`。
    pub fn start(root: &Path, wake: impl Fn() + Send + Sync + 'static) -> notify::Result<Watcher> {
        Self::start_with(root, false, wake)
    }

    /// 仅非递归监视 `root` 这一层的直接子项（不跟随子目录，不做排除规则过滤），用于追踪工作区外
    /// 已打开文件的外部修改；其余同 [`Watcher::start`]。
    ///
    /// # Errors
    ///
    /// 系统无法创建监视器或无法监视该目录时返回 `notify::Error`。
    pub fn start_shallow(
        root: &Path,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> notify::Result<Watcher> {
        Self::start_with(root, true, wake)
    }

    fn start_with(
        root: &Path,
        shallow: bool,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> notify::Result<Watcher> {
        let wake = Arc::new(wake);
        let initial_pending = || {
            Arc::new(Mutex::new(Pending {
                shallow,
                ..Pending::default()
            }))
        };
        // 远端主机上的目录由服务进程在那台主机上监视，经连接报告。须在后台线程上调用：
        // 界面线程不发出远端的请求。
        if let Some(at) = winc_backend::locate(root) {
            let target = at.target;
            let to_local = move |path: &str| winc_backend::virtual_path(&target, path.as_bytes());
            let pending = initial_pending();
            let (shared, base) = (Arc::clone(&pending), root.to_path_buf());
            let record = move |report| {
                if distro::apply(&shared, &base, report) {
                    wake();
                }
            };
            let helper = watch_remote(root, shallow, false, to_local, record);
            return Ok(Watcher {
                root: root.to_path_buf(),
                pending,
                inner: Inner::Distro(helper.map_err(notify::Error::io)?),
            });
        }
        let pending = initial_pending();
        let shared = Arc::clone(&pending);
        let base = root.to_path_buf();
        // `root` 是符号链接时，有的系统按它指向的真实路径报告变化：换回链接下的路径，文件树
        // 中的各行都在链接下面。
        let real = winc_config::files::canonicalize(root).ok();
        let real = real.filter(|real| real != root);
        // 监视真实路径：不跟随链接时，监视链接本身收不到它指向的目录中的变化。
        let watched = real.clone().unwrap_or_else(|| root.to_path_buf());
        let home =
            std::env::home_dir().and_then(|home| winc_config::files::canonicalize(home).ok());
        let wide = (real.as_deref()).is_some_and(|real| is_wide(root, real, home.as_deref()));

        // 不跟随符号链接：文件树不展开链接到的目录，监视它们只会多占监视名额；链接指向上级
        // 目录时还会把整个上级目录树都监视上。
        let config = notify::Config::default().with_follow_symlinks(false);
        let mut inner = RecommendedWatcher::new(
            move |event: notify::Result<notify::Event>| {
                let mut pending = shared.lock().unwrap_or_else(PoisonError::into_inner);
                match event {
                    Ok(event) if event.need_rescan() => pending.rescan = true,
                    // 打开、读取文件不算变化。
                    Ok(event) if matches!(event.kind, EventKind::Access(_)) => return,
                    Ok(event) => {
                        let below = |path: PathBuf| match &real {
                            Some(real) => match path.strip_prefix(real) {
                                Ok(rest) if !path.starts_with(&base) => base.join(rest),
                                _ => path,
                            },
                            None => path,
                        };
                        pending.add_paths(&base, event.paths.into_iter().map(below));
                    }
                    Err(error) if matches!(error.kind, ErrorKind::MaxFilesWatch) => {
                        pending.limit_reached();
                    }
                    Err(_) => {
                        // Windows 上读取通知出错后不再监视该目录。
                        pending.limited |= cfg!(windows);
                        pending.rescan = true;
                    }
                }
                if pending.wake_due() {
                    drop(pending);
                    wake();
                }
            },
            config,
        )?;
        let watching = match shallow || wide {
            true => inner.watch(&watched, RecursiveMode::NonRecursive),
            false => winc_watch::watch_tree(&mut inner, &watched),
        };
        match watching {
            Err(error) if matches!(error.kind, ErrorKind::MaxFilesWatch) => {
                let mut pending = pending.lock().unwrap_or_else(PoisonError::into_inner);
                (pending.limited, pending.limit) = (true, true);
            }
            watching => watching?,
        }
        Ok(Watcher {
            root: root.to_path_buf(),
            pending,
            inner: Inner::System(inner),
        })
    }

    /// 由 `command` 启动的监视程序监视 `root`；报告的路径经 `to_local` 转换为本机路径。
    #[cfg(all(test, unix))]
    fn in_distro(
        root: &Path,
        command: std::process::Command,
        to_local: impl Fn(&str) -> PathBuf + Send + 'static,
        wake: impl Fn() + Send + 'static,
    ) -> std::io::Result<Watcher> {
        let pending = Arc::new(Mutex::new(Pending::default()));
        let shared = Arc::clone(&pending);
        let base = root.to_path_buf();
        let record = move |report| {
            if distro::apply(&shared, &base, report) {
                wake();
            }
        };
        Ok(Watcher {
            root: root.to_path_buf(),
            pending,
            inner: Inner::Distro(distro::Helper::spawn(command, to_local, record)?),
        })
    }

    /// 变化通知是否可靠：为假时调用方应在窗口获得焦点时自行重新检查。
    ///
    /// 远端监视程序开始监视之前和退出之后都没有通知，本机超出系统允许的监视数量之后或 Windows 上
    /// 监视出错之后通知不完整。
    pub fn reliable(&self) -> bool {
        match &self.inner {
            Inner::System(_) => {
                let pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
                !pending.limited
            }
            Inner::Distro(helper) => helper.live(),
        }
    }

    /// 发行版内的监视程序是否监视过后退出了（如发行版被关闭）：发行版恢复后可以重新启动监视。
    pub fn exited(&self) -> bool {
        matches!(&self.inner, Inner::Distro(helper) if helper.exited())
    }

    /// 是否刚超出系统允许的监视数量；同一次只返回一次 `true`。
    pub fn take_limit(&self) -> bool {
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        std::mem::take(&mut pending.limit)
    }

    /// 让监视跟上当前仓库的公共 Git 目录 `dir`：不在打开的目录里时（附属工作树、打开的是仓库的
    /// 子目录）另外监视它，提交、分支这些状态都记在那里。监视不了时打开的目录仍然监视。
    pub fn watch_git_dir(&mut self, dir: Option<&Path>) {
        let dir = dir.filter(|dir| !dir.starts_with(&self.root));
        // 系统监视器改动时要等监视线程回复，而监视线程送通知时要拿这把锁：改动之前先放开，否则两边
        // 互相等待。
        let old = {
            let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
            if pending.git_dir.as_deref() == dir {
                return;
            }
            std::mem::replace(&mut pending.git_dir, dir.map(Path::to_path_buf))
        };
        match &mut self.inner {
            Inner::System(inner) => {
                if let Some(old) = old {
                    let _ = inner.unwatch(&old);
                }
                if let Some(dir) = dir
                    && winc_watch::watch_tree(inner, dir).is_err()
                {
                    let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
                    pending.git_dir = None;
                }
            }
            Inner::Distro(helper) => {
                let remote = |dir: &Path| {
                    winc_backend::locate(dir)
                        .map(|at| String::from_utf8_lossy(&at.path).into_owned())
                };
                if let Some(old) = old.as_deref().and_then(remote) {
                    helper.unwatch(&old);
                }
                if let Some(dir) = dir.and_then(remote) {
                    helper.watch(&dir);
                }
            }
        }
    }

    /// 记录当前工作树自己的 Git 目录（见 `Pending::own_git_dir`），避免同仓库其他工作树的
    /// 频繁暂存/状态写入触发当前窗口的 Git 刷新风暴。
    ///
    /// 对本机路径先做规范化（`canonicalize`），确保在 macOS `/var` → `/private/var` 或符号链接
    /// 目录下也能与系统监视器上报的路径精确匹配。
    pub fn set_own_git_dir(&self, dir: Option<&Path>) {
        let next = dir.map(|d| {
            if winc_backend::is_remote(d) {
                d.to_path_buf()
            } else {
                winc_config::files::canonicalize(d).unwrap_or_else(|_| d.to_path_buf())
            }
        });
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        if pending.own_git_dir != next {
            pending.own_git_dir = next;
        }
    }

    /// 返回被监视的根目录。
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// 记录根目录直接子项的变化，也包括排除规则隐藏的项。
    pub fn track_root_entries(&self, enabled: bool) {
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        pending.track_root_entries = enabled;
        if !enabled {
            pending.root_entries_changed = false;
        }
    }

    /// 取走并清空累积的变化，其中的 `paths` 已排序。
    pub fn take(&self) -> Changes {
        self.take_with_root_entries().0
    }

    /// 同时返回完整的根目录列表是否需要更新。
    pub fn take_with_root_entries(&self) -> (Changes, bool) {
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        let mut paths: Vec<PathBuf> = pending.paths.drain().collect();
        paths.sort();
        let rescan = std::mem::take(&mut pending.rescan);
        let git = pending.git.take();
        let git_dirs = pending.git_dirs.drain().collect();
        let repository = std::mem::take(&mut pending.repository);
        let root_entries_changed = std::mem::take(&mut pending.root_entries_changed);
        pending.woken = false;
        (
            Changes {
                paths,
                rescan,
                git: git.is_some(),
                git_dirs,
                git_index_only: git == Some(GitChange::Index),
                repository,
                git_config: git == Some(GitChange::Config),
            },
            root_entries_changed,
        )
    }
}

/// 在远端主机上监视虚拟路径 `root` 指向的目录，`shallow` 为真时只监视这一层。报告的路径（连接
/// 协议的写法）经 `to_local` 转换后在后台线程上交给 `record`，不做过滤。
///
/// `join` 为真时优先加入同一目录上已有的监视，避免重复占用那台主机的监视名额，这时也会收到该监视
/// 另外监视的目录中的变化。
///
/// 须在后台线程上调用。
///
/// # Errors
///
/// `root` 不是虚拟路径，或无法在那台主机上启动监视时返回错误。
pub(crate) fn watch_remote(
    root: &Path,
    shallow: bool,
    join: bool,
    to_local: impl Fn(&str) -> PathBuf + Send + 'static,
    record: impl FnMut(Report) + Send + 'static,
) -> std::io::Result<Helper> {
    let mut follower = distro::follower(to_local, record);
    if join {
        follower = match Helper::join(root, shallow, follower) {
            Ok(helper) => return Ok(helper),
            Err(follower) => follower,
        };
    }
    let at = winc_backend::locate(root).ok_or(std::io::ErrorKind::InvalidInput)?;
    let mut exec = winc_backend::remote::Exec::this_server().arg("watch");
    if shallow {
        exec = exec.arg("--shallow");
    }
    let exec = exec.arg(&at.path).keep_stdin();
    let running = winc_backend::remote::spawn(root, &exec)?;
    Helper::remote(running, root, shallow, follower)
}

/// 按刷新范围从小到大排列，一批通知取覆盖范围最大的一项。
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum GitChange {
    Index,
    Refs,
    Config,
}

/// `path` 是不是某个 `.git` 目录（打开的目录里可能有多个仓库）里记录仓库状态的文件：`HEAD`、
/// `index`、`packed-refs`、`config`、`refs/` 下的文件，以及当前工作树自己的 `HEAD`、`index`，
/// 或者是 `.git` 本身。索引变化单独记录，同批还有引用或配置变化时按完整的范围刷新。
///
/// 已知 `own_git_dir` 时，同一共享 `.git` 下属于**其他工作树**的 `worktrees/<other>/index`
/// 以及（当前为附属工作树时）主工作树的 `index` 直接忽略，防止多 Agent 并发操作多个工作树时
/// 触发无意义的全量刷新风暴；各工作树的 `HEAD` 仍保留，以便及时更新分支占用状态。
fn git_state(path: &Path, own_git_dir: Option<&Path>) -> Option<GitChange> {
    // `.git` 本身也是隐藏路径，在这里认出才不会被调用方的 `hidden` 丢弃。
    if path.file_name() == Some(std::ffi::OsStr::new(".git")) {
        return Some(GitChange::Config);
    }
    let git_dir = path.ancestors().find(|dir| dir.ends_with(".git"))?;
    let relative = path.strip_prefix(git_dir).ok()?;
    let own_in_same_repo = own_git_dir.filter(|own| own.starts_with(git_dir));
    let mut parts = relative.components().map(|c| c.as_os_str());
    match parts.next().and_then(|c| c.to_str()) {
        Some("config") if parts.next().is_none() => Some(GitChange::Config),
        Some("packed-refs") if parts.next().is_none() => Some(GitChange::Refs),
        Some("HEAD") if parts.next().is_none() => Some(GitChange::Refs),
        Some("index") if parts.next().is_none() => {
            // 当前处于附属工作树时，主工作树自己的 `index` 暂存变化不影响当前工作树。
            if let Some(own) = own_in_same_repo
                && own != git_dir
            {
                return None;
            }
            Some(GitChange::Index)
        }
        Some("worktrees") => {
            let file = parts.nth(1).and_then(|c| c.to_str());
            if !matches!(file, Some("HEAD" | "index")) || parts.next().is_some() {
                return None;
            }
            // 同仓库其他工作树的 `index` 高频暂存/状态写入不影响当前工作树；保留 `HEAD` 以便
            // 及时同步各工作树占用的分支（`held_branches`）。
            if file == Some("index")
                && let Some(own) = own_in_same_repo
                && path.parent() != Some(own)
            {
                return None;
            }
            Some(if file == Some("index") {
                GitChange::Index
            } else {
                GitChange::Refs
            })
        }
        Some("refs") => (!relative.to_string_lossy().ends_with(".lock")).then_some(GitChange::Refs),
        _ => None,
    }
}

/// `path` 是否位于文件树、⌘P 和全局搜索都排除的条目中（如 `.git`，见
/// [`winc_search::rules_for`]）。
///
/// 版本库操作会在这些目录中一次改动大量文件，因此在收集阶段直接丢弃。
fn hidden(root: &Path, path: &Path) -> bool {
    path.starts_with(root) && winc_search::rules_for(path).1.excludes_any(root, path)
}

#[cfg(test)]
mod tests;
