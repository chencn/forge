//! 按服务器登记的模式监视文件，把其他程序造成的新建、修改和删除报告给服务器。
//!
//! 服务器经 `client/registerCapability` 登记 `workspace/didChangeWatchedFiles` 的模式。系统通知
//! （经由 `notify` crate）在监视线程合并 [`SETTLE`] 后，按文件此刻是否存在判定变化类型，再按模式
//! 和监视类型筛选，合成一条通知交给写入线程。服务器在远端主机上时，通知来自那台主机（见
//! [`RemoteFiles`]），其余相同。

mod remote;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use globset::{GlobBuilder, GlobMatcher};
use notify::event::EventKind;
use notify::{RecommendedWatcher, RecursiveMode, Watcher as _};

pub use remote::{RemoteChange, RemoteFiles, RemoteReport, RemoteWatch};

use super::{Input, Sender, Shared, lock};
use crate::json::{self, Value};

/// 收到第一条变化后等待合并的时间（毫秒，100）。
///
/// 保存、切换分支、格式化整个项目会在短时间内连续写入，合并后只发一条通知；该值越大，服务器得知
/// 变化越晚。
const SETTLE: Duration = Duration::from_millis(100);

/// 等待远端监视发出开始信号的最长时间（5 秒）。
///
/// 避免远端连接停滞或超大目录遍历长期阻塞 `client/registerCapability` 应答；超时后仍保留尚未
/// 失败的远端监视，待其启动完成后继续报告变化。
const REMOTE_START_TIMEOUT: Duration = Duration::from_secs(5);

/// 远端监视启动等待与停机唤醒的共享状态。
#[derive(Default)]
struct RemoteWait {
    stopped: bool,
    epoch: u64,
    pending: usize,
}

/// 远端监视启动完成或提前结束时递减等待计数并标记启动结束。
struct StartGuard {
    wait: Arc<(Mutex<RemoteWait>, Condvar)>,
    epoch: u64,
    done: Arc<AtomicBool>,
}

impl Drop for StartGuard {
    fn drop(&mut self) {
        self.done.store(true, Ordering::Relaxed);
        let mut state = lock(&self.wait.0);
        if state.epoch == self.epoch && state.pending > 0 {
            state.pending -= 1;
            if state.pending == 0 {
                self.wait.1.notify_all();
            }
        }
    }
}

/// `WatchKind` 中新建、修改、删除的位，取值依据 LSP 规范。
const CREATE: u8 = 1;
const CHANGE: u8 = 2;
const DELETE: u8 = 4;

/// 报告给服务器的变化类型，取值依据 LSP 规范的 `FileChangeType`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Change {
    Created = 1,
    Changed = 2,
    Deleted = 3,
}

impl Change {
    /// 返回对应的 `WatchKind` 位。
    fn kind(self) -> u8 {
        match self {
            Self::Created => CREATE,
            Self::Changed => CHANGE,
            Self::Deleted => DELETE,
        }
    }
}

/// 一条监视模式：起点目录、相对于起点的 glob 和要报告的变化类型。
#[derive(Clone)]
struct Rule {
    /// 起点目录。
    base: PathBuf,
    /// 相对于起点、以 `/` 分隔的路径要匹配的 glob。
    glob: GlobMatcher,
    /// glob 是否涉及起点以下的子目录。
    recursive: bool,
    /// 要报告的 `WatchKind` 位。
    kinds: u8,
}

impl Rule {
    /// 解码一个 `FileSystemWatcher`。字符串模式不是绝对路径时以服务器根目录 `root` 为起点。
    /// `remote` 为服务器所在的远端主机，本机时为 `None`。
    fn parse(watcher: Value<'_>, root: &Path, remote: Option<&dyn RemoteFiles>) -> Option<Rule> {
        let kinds = (watcher.field("kind").and_then(Value::number::<u8>))
            .unwrap_or(CREATE | CHANGE | DELETE);
        let pattern = watcher.field("globPattern")?;
        let (base, glob) = match pattern.string() {
            Some(text) => split(&text, root, remote),
            None => {
                let uri = pattern.field("baseUri")?;
                let uri = uri.string().or_else(|| uri.field("uri")?.string())?;
                (
                    remote::path(remote, &uri)?,
                    pattern.field("pattern")?.text()?,
                )
            }
        };
        let matcher = GlobBuilder::new(&glob)
            .literal_separator(true)
            .case_insensitive(remote::windows(remote))
            .build()
            .ok()?
            .compile_matcher();
        Some(Rule {
            base,
            recursive: glob.contains('/') || glob.contains("**"),
            glob: matcher,
            kinds,
        })
    }

    /// `path` 是否落在起点以下且与 glob 匹配。
    fn matches(&self, path: &Path) -> bool {
        let Ok(relative) = path.strip_prefix(&self.base) else {
            return false;
        };
        let parts: Vec<_> = relative.iter().map(|part| part.to_string_lossy()).collect();
        !parts.is_empty() && self.glob.is_match(parts.join("/"))
    }
}

/// 把字符串模式拆成起点目录和其余的 glob。
///
/// 相对模式以 `root` 为起点。绝对模式取不含通配符的前几段为起点，至少留最后一段作 glob。
fn split(pattern: &str, root: &Path, remote: Option<&dyn RemoteFiles>) -> (PathBuf, String) {
    let windows = remote::windows(remote);
    let mut pattern = match windows {
        true => pattern.replace('\\', "/"),
        false => pattern.to_owned(),
    };
    // 远端路径中盘符是第一段。
    if remote.is_some() && windows && pattern.get(1..3) == Some(":/") {
        pattern[..1].make_ascii_uppercase();
        pattern.insert(0, '/');
    }
    let absolute = match remote {
        None => Path::new(&pattern).is_absolute(),
        Some(_) => pattern.starts_with('/'),
    };
    if !absolute {
        return (root.to_path_buf(), pattern);
    }
    let parts: Vec<&str> = pattern.split('/').collect();
    let literal = (parts.iter())
        .take_while(|part| !part.contains(['*', '?', '[', '{']))
        .count()
        .min(parts.len() - 1);
    let mut base = parts[..literal].join("/");
    // `/` 与 `C:/` 的前缀拆开后只剩空串或盘符，补回分隔符才是目录。
    if base.is_empty() || base.ends_with(':') {
        base.push('/');
    }
    (PathBuf::from(base), parts[literal..].join("/"))
}

/// 一个受系统监视的目录。
#[derive(Debug, Clone, PartialEq, Eq)]
struct Watched {
    /// 模式中写的目录。
    base: PathBuf,
    /// 解析符号链接后的真实路径，与 `base` 相同时为 `None`。系统按真实路径报告变化。
    real: Option<PathBuf>,
    /// 是否连同子目录一起监视。
    recursive: bool,
}

/// 各登记的模式和据此监视的目录，供读取线程与监视线程共用。
#[derive(Default)]
struct Rules {
    /// 按登记标识分组的模式。
    registered: Vec<(String, Vec<Rule>)>,
    /// 正在监视的目录。
    watched: Vec<Watched>,
}

impl Rules {
    /// 把系统报告的真实路径换回模式中写的路径。
    fn local(&self, path: PathBuf) -> PathBuf {
        for watched in &self.watched {
            if let Some(real) = &watched.real
                && !path.starts_with(&watched.base)
                && let Ok(rest) = path.strip_prefix(real)
            {
                return watched.base.join(rest);
            }
        }
        path
    }

    /// 返回与 `path` 匹配的各模式要报告的 `WatchKind` 位之并。
    fn kinds(&self, path: &Path) -> u8 {
        (self.registered.iter().flat_map(|(_, rules)| rules))
            .filter(|rule| rule.matches(path))
            .fold(0, |kinds, rule| kinds | rule.kinds)
    }
}

/// 返回各模式需要监视的目录及是否递归，已去掉被递归监视覆盖的项。
///
/// 包含服务器根目录 `root` 的上级目录只监视这一层：递归监视会把根目录之外的整棵上级目录树都登记
/// 到系统，有的系统按目录计数，会占满监视名额。
fn plan(rules: &[(String, Vec<Rule>)], root: &Path) -> Vec<(PathBuf, bool)> {
    let mut wanted: Vec<(PathBuf, bool)> = (rules.iter().flat_map(|(_, rules)| rules))
        .map(|rule| {
            let above = root.starts_with(&rule.base) && rule.base != root;
            (rule.base.clone(), rule.recursive && !above)
        })
        .collect();
    // 同一目录递归的排在前面，去重时保留它。
    wanted.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)));
    wanted.dedup_by(|next, kept| next.0 == kept.0);
    let covered = |(dir, _): &(PathBuf, bool), all: &[(PathBuf, bool)]| {
        all.iter()
            .any(|(other, recursive)| *recursive && other != dir && dir.starts_with(other))
    };
    let all = wanted.clone();
    wanted.retain(|item| !covered(item, &all));
    wanted
}

/// 返回 `base` 解析符号链接后的真实路径；与 `base` 相同或无法解析时返回 `None`。
///
/// 只有 macOS 的系统通知按真实路径报告变化，其他系统沿用监视时写的路径，无需换算。
#[cfg(target_os = "macos")]
#[allow(
    clippy::disallowed_methods,
    reason = "macOS 的路径没有 Windows 的扩展长度前缀；按分层本 crate 不依赖 winc-config"
)]
fn real_path(base: &Path) -> Option<PathBuf> {
    std::fs::canonicalize(base).ok().filter(|real| real != base)
}

/// 返回 `base` 解析符号链接后的真实路径；只有 macOS 需要换算，见上。
#[cfg(not(target_os = "macos"))]
fn real_path(_base: &Path) -> Option<PathBuf> {
    None
}

/// 交给监视线程的工作。
enum Work {
    /// 一条系统通知。
    Event(notify::Result<notify::Event>),
    /// 远端主机报告的一项变化。
    Remote(RemoteChange),
    /// 按当前登记的模式调整监视的目录，完成后把附带的应答交给写入线程。
    Rewatch(String),
    /// 停止监视并结束线程。
    Stop,
}

/// 一台服务器的文件监视。登记在读取线程上记录，监视目录的调整和变化的合并在监视线程上进行：
/// 递归监视大目录时系统逐个登记子目录，耗时与目录数成正比，不阻塞读取。释放时监视线程结束。
pub(super) struct FileWatch {
    /// 服务器根目录，相对模式的起点。
    root: PathBuf,
    /// 服务器所在的远端主机，本机时为 `None`。
    remote: Option<Arc<dyn RemoteFiles>>,
    /// 登记的模式和正在监视的目录。
    rules: Arc<Mutex<Rules>>,
    /// 向写入线程提交应答和通知的通道。
    send: Sender<Input>,
    /// 记录丢失通知的日志。
    shared: Arc<Shared>,
    /// 向监视线程提交工作的通道，首次登记模式时创建。
    worker: Option<mpsc::Sender<Work>>,
    /// 远端监视启动等待与停机通知，释放时立即唤醒阻塞中的 `adjust_remote`。
    wait: Arc<(Mutex<RemoteWait>, Condvar)>,
}

impl FileWatch {
    /// 服务器所在主机是否为 Windows。
    pub(super) fn windows(&self) -> bool {
        remote::windows(self.remote.as_deref())
    }

    /// 为服务器准备监视，此时尚不监视任何目录。`uri` 为服务器根目录的 URI，`root` 为本机上的
    /// 根目录，服务器在远端主机 `remote` 上时改用 `uri` 中的路径。
    pub(super) fn new(
        root: PathBuf,
        uri: &str,
        remote: Option<Arc<dyn RemoteFiles>>,
        send: Sender<Input>,
        shared: Arc<Shared>,
    ) -> Self {
        let root = match remote.as_deref() {
            Some(files) => remote::path(Some(files), uri).unwrap_or(root),
            None => root,
        };
        Self {
            root,
            remote,
            rules: Arc::default(),
            send,
            shared,
            worker: None,
            wait: Arc::default(),
        }
    }

    /// 按 `client/registerCapability` 的参数登记文件监视，忽略其他方法的登记。
    ///
    /// 应答 `reply` 在监视目录调整完成后发出，服务器收到应答时匹配的变化已能报告。
    pub(super) fn register(&mut self, params: Value<'_>, reply: String) {
        let mut added = Vec::new();
        let items = params.field("registrations").and_then(Value::array);
        for item in items.into_iter().flatten() {
            let method = item.field("method").and_then(Value::string);
            if method.as_deref() != Some("workspace/didChangeWatchedFiles") {
                continue;
            }
            let Some(id) = item.field("id").and_then(Value::text) else {
                continue;
            };
            let watchers = (item.field("registerOptions"))
                .and_then(|options| options.field("watchers")?.array());
            let rules = watchers
                .into_iter()
                .flatten()
                .filter_map(|watcher| Rule::parse(watcher, &self.root, self.remote.as_deref()))
                .collect();
            added.push((id, rules));
        }
        if added.is_empty() {
            let _ = self.send.send(Input::Reply(reply));
            return;
        }
        lock(&self.rules).registered.extend(added);
        self.rewatch(reply);
    }

    /// 按 `client/unregisterCapability` 的参数撤销登记，应答 `reply` 在监视目录调整完成后发出。
    pub(super) fn unregister(&mut self, params: Value<'_>, reply: String) {
        // 规范中该字段的拼写即为 `unregisterations`。
        let items = params.field("unregisterations").and_then(Value::array);
        let ids: Vec<String> = (items.into_iter().flatten())
            .filter_map(|item| item.field("id").and_then(Value::text))
            .collect();
        lock(&self.rules)
            .registered
            .retain(|(id, _)| !ids.contains(id));
        self.rewatch(reply);
    }

    /// 请监视线程按登记的模式调整监视的目录，需要时先启动监视线程。
    ///
    /// 没有监视线程且没有模式，或监视线程无法启动时，直接发出应答 `reply`。
    fn rewatch(&mut self, reply: String) {
        if self.worker.is_none() && !lock(&self.rules).registered.is_empty() {
            self.worker = self.start();
        }
        let reply = match &self.worker {
            Some(worker) => match worker.send(Work::Rewatch(reply)) {
                Ok(()) => return,
                Err(mpsc::SendError(Work::Rewatch(reply))) => reply,
                Err(_) => return,
            },
            None => reply,
        };
        let _ = self.send.send(Input::Reply(reply));
    }

    /// 启动监视线程；失败时返回 `None`，服务器收不到文件变化。
    fn start(&self) -> Option<mpsc::Sender<Work>> {
        let (work, inbox) = mpsc::channel();
        let mut worker = Worker {
            root: self.root.clone(),
            remote: self.remote.clone(),
            rules: Arc::clone(&self.rules),
            send: self.send.clone(),
            shared: Arc::clone(&self.shared),
            work: work.clone(),
            wait: Arc::clone(&self.wait),
            watcher: None,
            far: Vec::new(),
        };
        std::thread::Builder::new()
            .name("winc-lsp-files".into())
            .spawn(move || worker.run(&inbox))
            .ok()?;
        Some(work)
    }
}

impl Drop for FileWatch {
    fn drop(&mut self) {
        lock(&self.wait.0).stopped = true;
        self.wait.1.notify_all();
        if let Some(worker) = &self.worker {
            let _ = worker.send(Work::Stop);
        }
    }
}

/// 远端主机上的一项活跃或启动中的目录监视。
struct FarWatch {
    target: (PathBuf, bool),
    watch: Box<dyn RemoteWatch>,
    done: Arc<AtomicBool>,
}

impl FarWatch {
    /// 监视仍在运行或尚未结束启动阶段时返回 `true`。
    fn active(&self) -> bool {
        self.watch.live() || !self.done.load(Ordering::Relaxed)
    }
}

/// 监视线程的状态：系统监视器及合并变化所需的共享数据。
struct Worker {
    /// 服务器根目录。
    root: PathBuf,
    /// 服务器所在的远端主机，本机时为 `None`。
    remote: Option<Arc<dyn RemoteFiles>>,
    /// 登记的模式和正在监视的目录。
    rules: Arc<Mutex<Rules>>,
    /// 向写入线程提交应答和通知的通道。
    send: Sender<Input>,
    /// 记录丢失通知的日志。
    shared: Arc<Shared>,
    /// 本线程的工作通道，交给系统监视器投递通知。
    work: mpsc::Sender<Work>,
    /// 远端监视启动等待与停机唤醒。
    wait: Arc<(Mutex<RemoteWait>, Condvar)>,
    /// 系统监视器，有要监视的目录时才创建。
    watcher: Option<RecommendedWatcher>,
    /// 远端主机上监视的目录及是否递归，与各自的监视和启动状态。
    far: Vec<FarWatch>,
}

impl Worker {
    /// 处理工作直到收到停止请求：收到第一条通知后再等 [`SETTLE`]，把这一批交给写入线程。
    fn run(&mut self, inbox: &Receiver<Work>) {
        while let Ok(first) = inbox.recv() {
            let mut batch = Batch::default();
            match first {
                Work::Event(event) => batch.add(event),
                Work::Remote(change) => batch.add_remote(change),
                Work::Rewatch(reply) => {
                    if !self.rewatch(reply) {
                        return;
                    }
                    continue;
                }
                Work::Stop => return,
            }
            let until = Instant::now() + SETTLE;
            loop {
                match inbox.recv_timeout(until.saturating_duration_since(Instant::now())) {
                    Ok(Work::Event(event)) => batch.add(event),
                    Ok(Work::Remote(change)) => batch.add_remote(change),
                    Ok(Work::Rewatch(reply)) => {
                        if !self.rewatch(reply) {
                            return;
                        }
                    }
                    Ok(Work::Stop) | Err(RecvTimeoutError::Disconnected) => return,
                    Err(RecvTimeoutError::Timeout) => break,
                }
            }
            if batch.lost {
                super::reader::warn(&self.shared, "Some file changes could not be reported");
            }
            if let Some(message) = notification(&self.rules, batch, self.remote.as_deref())
                && self.send.send(Input::Watched(message)).is_err()
            {
                return;
            }
        }
    }

    /// 让系统监视跟上登记的模式：停止多余的目录，开始新增的目录；之后发出应答 `reply`。
    /// 期间收到停机信号时返回 `false`，由调用方尽快退出并释放监视。
    fn rewatch(&mut self, reply: String) -> bool {
        if !self.adjust() {
            return false;
        }
        let _ = self.send.send(Input::Reply(reply));
        true
    }

    /// 停止多余的目录，开始新增的目录；收到停机信号时返回 `false`。
    fn adjust(&mut self) -> bool {
        let wanted = plan(&lock(&self.rules).registered, &self.root);
        if let Some(remote) = self.remote.clone() {
            return self.adjust_remote(remote.as_ref(), &wanted);
        }
        if wanted.is_empty() {
            self.watcher = None;
            lock(&self.rules).watched.clear();
            return true;
        }
        if self.watcher.is_none() {
            let work = self.work.clone();
            // 不跟随符号链接：链接指向上级目录时会把整个上级目录树都监视上。
            let config = notify::Config::default().with_follow_symlinks(false);
            let watcher = RecommendedWatcher::new(
                move |event| {
                    let _ = work.send(Work::Event(event));
                },
                config,
            );
            self.watcher = watcher.ok();
        }
        let Some(watcher) = &mut self.watcher else {
            return true;
        };
        let old = std::mem::take(&mut lock(&self.rules).watched);
        let mut kept = Vec::new();
        for watched in old {
            if wanted.contains(&(watched.base.clone(), watched.recursive)) {
                kept.push(watched);
            } else {
                let _ = watcher.unwatch(watched.real.as_ref().unwrap_or(&watched.base));
            }
        }
        for (base, recursive) in wanted {
            if kept
                .iter()
                .any(|w| w.base == base && w.recursive == recursive)
            {
                continue;
            }
            let real = real_path(&base);
            let dir = real.as_ref().unwrap_or(&base);
            let watched = match recursive {
                true => winc_watch::watch_tree(watcher, dir),
                false => watcher.watch(dir, RecursiveMode::NonRecursive),
            };
            // 不存在的目录监视不了；之后再有登记变化时重试。
            if watched.is_ok() {
                kept.push(Watched {
                    base,
                    real,
                    recursive,
                });
            }
        }
        lock(&self.rules).watched = kept;
        true
    }

    /// 让远端主机 `remote` 上的监视跟上 `wanted`，在时限 [`REMOTE_START_TIMEOUT`] 内等待新增的
    /// 目录开始监视或启动失败；期间收到停机信号时立即返回 `false`。
    ///
    /// 先开始新增的再停止多余的：启动要往返一次并遍历目录，期间原有的监视继续报告。没能开始或
    /// 已经结束的监视丢弃，之后再有登记变化时重试；超时后仍在启动中的监视予以保留。
    fn adjust_remote(&mut self, remote: &dyn RemoteFiles, wanted: &[(PathBuf, bool)]) -> bool {
        self.far.retain(FarWatch::active);
        let epoch = {
            let mut state = lock(&self.wait.0);
            if state.stopped {
                return false;
            }
            state.epoch += 1;
            state.pending = 0;
            state.epoch
        };
        for item in wanted {
            if self.far.iter().any(|kept| kept.target == *item) {
                continue;
            }
            let done = Arc::new(AtomicBool::new(false));
            {
                let mut state = lock(&self.wait.0);
                if state.stopped {
                    return false;
                }
                state.pending += 1;
            }
            let work = self.work.clone();
            let mut guard = Some(StartGuard {
                wait: Arc::clone(&self.wait),
                epoch,
                done: Arc::clone(&done),
            });
            let report = Box::new(move |change| match change {
                RemoteChange::Started => drop(guard.take()),
                change => {
                    let _ = work.send(Work::Remote(change));
                }
            });
            if let Ok(watch) = remote.watch(&item.0, item.1, report) {
                self.far.push(FarWatch {
                    target: item.clone(),
                    watch,
                    done,
                });
            }
        }
        let (state, _) = self
            .wait
            .1
            .wait_timeout_while(lock(&self.wait.0), REMOTE_START_TIMEOUT, |state| {
                !state.stopped && state.pending > 0
            })
            .unwrap_or_else(PoisonError::into_inner);
        let stopped = state.stopped;
        drop(state);
        if stopped {
            return false;
        }
        self.far
            .retain(|entry| wanted.contains(&entry.target) && entry.active());
        true
    }
}

/// 一批合并中的变化。
#[derive(Default)]
struct Batch {
    /// 发生变化的路径，及其间是否新建或改名到这里。
    paths: HashMap<PathBuf, bool>,
    /// 系统报告通知丢失或监视出错。
    lost: bool,
}

impl Batch {
    /// 记下一条系统通知。打开、读取文件不算变化。
    fn add(&mut self, event: notify::Result<notify::Event>) {
        let event = match event {
            Ok(event) if !event.need_rescan() => event,
            _ => {
                self.lost = true;
                return;
            }
        };
        if matches!(event.kind, EventKind::Access(_)) {
            return;
        }
        let arrived = winc_watch::arrived(&event.kind);
        for path in event.paths {
            *self.paths.entry(path).or_default() |= arrived;
        }
    }

    /// 记下远端主机报告的一项变化。
    fn add_remote(&mut self, change: RemoteChange) {
        match change {
            RemoteChange::Started => {}
            RemoteChange::Path { path, arrived } => {
                *self.paths.entry(path).or_default() |= arrived;
            }
            RemoteChange::Lost => self.lost = true,
        }
    }
}

/// 把一批变化编码为 `workspace/didChangeWatchedFiles` 通知；没有要报告的变化时返回 `None`。
///
/// 文件此刻不存在记为删除；存在且其间新建或改名到这里的记为新建，其余记为修改。先按模式筛选再
/// 读取文件信息：构建目录中大量不匹配的变化不必逐个访问磁盘。远端主机 `remote` 上的文件一次
/// 查询整批，查询期间不占用 `rules`，读取线程仍可登记。
fn notification(
    rules: &Mutex<Rules>,
    batch: Batch,
    remote: Option<&dyn RemoteFiles>,
) -> Option<String> {
    let mut paths: Vec<(PathBuf, bool, u8)> = {
        let rules = lock(rules);
        (batch.paths.into_iter())
            .filter_map(|(path, arrived)| {
                let path = rules.local(path);
                let kinds = rules.kinds(&path);
                (kinds != 0).then_some((path, arrived, kinds))
            })
            .collect()
    };
    if paths.is_empty() {
        return None;
    }
    paths.sort();
    let names: Vec<&Path> = paths.iter().map(|(path, ..)| path.as_path()).collect();
    let exist = match remote {
        Some(remote) => remote.exist(&names),
        None => (names.iter())
            .map(|path| std::fs::symlink_metadata(path).is_ok())
            .collect(),
    };
    let mut out = String::new();
    for (&(ref path, arrived, kinds), exists) in paths.iter().zip(exist) {
        let change = match exists {
            false => Change::Deleted,
            true if arrived => Change::Created,
            true => Change::Changed,
        };
        let uri = remote::uri(remote, path).filter(|_| kinds & change.kind() != 0);
        let Some(uri) = uri else {
            continue;
        };
        out.push_str(if out.is_empty() { "" } else { "," });
        out.push_str(r#"{"uri":"#);
        json::string(&mut out, &uri);
        out.push_str(&format!(r#","type":{}}}"#, change as u8));
    }
    (!out.is_empty()).then(|| {
        format!(
            r#"{{"jsonrpc":"2.0","method":"workspace/didChangeWatchedFiles","params":{{"changes":[{out}]}}}}"#
        )
    })
}

// 测试中的路径按 Unix 写法。
#[cfg(all(test, unix))]
mod tests;
