//! 在后台监视读取插件时读过的目录，将清单更新交给所有窗口。

use std::collections::BTreeMap;
use std::sync::mpsc::{self, RecvTimeoutError, SyncSender};
use std::sync::{Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use notify::{RecommendedWatcher, RecursiveMode, Watcher as _};

use super::*;
use crate::app::plugins::{PluginCatalog, ReadDirs};

const QUIET: Duration = Duration::from_millis(180);

pub(super) struct PluginWatch {
    stop: Arc<AtomicBool>,
    wake: SyncSender<()>,
    started: Instant,
    dev: Vec<PathBuf>,
}

impl PluginWatch {
    fn start(dir: PathBuf, dev: Vec<PathBuf>, proxy: EventLoopProxy<Envelope>) -> Self {
        let (wake, changes) = mpsc::sync_channel(1);
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = Arc::clone(&stop);
        let notify = wake.clone();
        let started = Instant::now();
        let dev_dirs = dev.clone();
        thread::spawn(move || {
            if stopping.load(Ordering::Acquire) {
                return;
            }
            let dir = watch_path(&dir);
            crate::app::plugins::cleanup_stale_temps(&dir);
            // 插件目录和各开发插件的目录尚不存在时，由最近的现有上级目录得知它们的出现。
            let targets: Vec<PathBuf> = std::iter::once(dir.clone())
                .chain(dev_dirs.iter().map(|path| watch_path(path)))
                .collect();
            let reads = Arc::new(Mutex::new(ReadDirs::default()));
            let mut watcher = RecommendedWatcher::new(
                {
                    let (dir, targets, reads) = (dir.clone(), targets.clone(), Arc::clone(&reads));
                    move |event: notify::Result<notify::Event>| {
                        if event.as_ref().is_ok_and(|event| {
                            let reads = reads.lock().unwrap_or_else(PoisonError::into_inner);
                            !relevant(&targets, &reads, event) || only_temp(&dir, event)
                        }) {
                            return;
                        }
                        let _ = notify.try_send(());
                    }
                },
                notify::Config::default().with_follow_symlinks(false),
            );
            let mut watched = BTreeMap::new();
            let mut load = || {
                let active = || !stopping.load(Ordering::Acquire);
                let catalog = PluginCatalog::load(dir.clone(), &dev_dirs, active);
                let next = catalog.reads();
                let changed = (watcher.as_mut())
                    .is_ok_and(|watcher| update_watches(watcher, &targets, &next, &mut watched));
                *reads.lock().unwrap_or_else(PoisonError::into_inner) = next;
                (catalog, changed)
            };
            loop {
                if stopping.load(Ordering::Acquire) {
                    return;
                }
                // 监视的目录有增减时再读一遍：登记之前和重新登记期间的改动没有事件。
                let (mut catalog, changed) = load();
                if changed {
                    catalog = load().0;
                }
                let catalog = Arc::new(catalog);
                if stopping.load(Ordering::Acquire)
                    || proxy
                        .send_event(Envelope {
                            to: Recipient::Active,
                            event: UserEvent::PluginsLoaded(started, catalog),
                        })
                        .is_err()
                {
                    return;
                }
                if changes.recv().is_err() {
                    return;
                }
                loop {
                    if stopping.load(Ordering::Acquire) {
                        return;
                    }
                    match changes.recv_timeout(QUIET) {
                        Ok(()) => {}
                        Err(RecvTimeoutError::Timeout) => break,
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                }
            }
        });
        Self {
            stop,
            wake,
            started,
            dev,
        }
    }
}

impl Drop for PluginWatch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = self.wake.try_send(());
    }
}

/// 事件 `event` 是否可能改变读取的结果：涉及 `reads` 中读取的内容，或是某个目标目录及其
/// 上级目录的出现、消失和改名。
fn relevant(targets: &[PathBuf], reads: &ReadDirs, event: &notify::Event) -> bool {
    use notify::event::{EventKind, ModifyKind};

    if event.need_rescan() {
        return true;
    }
    if matches!(event.kind, EventKind::Access(_)) {
        return false;
    }
    let structural = matches!(
        event.kind,
        EventKind::Create(_) | EventKind::Remove(_) | EventKind::Modify(ModifyKind::Name(_))
    );
    event.paths.iter().any(|path| {
        reads.concerns(path, structural)
            || (structural && targets.iter().any(|dir| dir.starts_with(path)))
    })
}

/// 按读过的目录 `reads` 调整监视，返回监视的目录是否有增减。
///
/// 各目标目录最近的现有上级目录只登记直接变化。读过的各目录同样只登记直接变化。Windows 上
/// 目录被监视时它的上级目录不能移动和改名，更新和卸载插件都要移动插件的目录，因此改为登记
/// 各目标目录连同其下各级：那里这只占一个句柄，与目录的多少无关。
fn update_watches(
    watcher: &mut RecommendedWatcher,
    targets: &[PathBuf],
    reads: &ReadDirs,
    watched: &mut BTreeMap<PathBuf, RecursiveMode>,
) -> bool {
    let direct = |dir: &Path| (dir.to_path_buf(), RecursiveMode::NonRecursive);
    let roots = (targets.iter()).filter_map(|dir| theme_watch::watch_root(dir).ok());
    let mut next: BTreeMap<_, _> = roots.map(direct).collect();
    if cfg!(windows) {
        let present = targets.iter().filter(|dir| winc_backend::fs::is_dir(dir));
        next.extend(present.map(|dir| (dir.clone(), RecursiveMode::Recursive)));
    } else {
        next.extend(reads.dirs().map(direct));
    }
    if next == *watched {
        return false;
    }
    // 一次提交全部增减：部分系统上每次增减都要重新建立监视。
    let mut paths = watcher.paths_mut();
    let mut now = BTreeMap::new();
    for (path, mode) in watched.iter() {
        if next.get(path) == Some(mode) {
            now.insert(path.clone(), *mode);
        } else {
            let _ = paths.remove(path);
        }
    }
    for (path, mode) in &next {
        if now.contains_key(path) {
            continue;
        }
        match paths.add(path, *mode) {
            Ok(()) => drop(now.insert(path.clone(), *mode)),
            Err(error) => eprintln!("winc: {error}"),
        }
    }
    if let Err(error) = paths.commit() {
        eprintln!("winc: {error}");
    }
    let changed = now != *watched;
    *watched = now;
    changed
}

/// 事件是否只涉及插件目录 `dir` 中的临时目录：克隆的仓库和安装的中间内容不改变已安装的插件，
/// 安装最后移入插件目录时另有事件。
fn only_temp(dir: &Path, event: &notify::Event) -> bool {
    !event.need_rescan()
        && !event.paths.is_empty()
        && event.paths.iter().all(|path| {
            let mut parts = path
                .strip_prefix(dir)
                .into_iter()
                .flat_map(Path::components);
            parts.next().is_some_and(|first| {
                (first.as_os_str().to_string_lossy()).starts_with(crate::app::plugins::TEMP_PREFIX)
            })
        })
}

fn watch_path(path: &Path) -> PathBuf {
    let dir = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    theme_watch::watch_root(&dir)
        .ok()
        .and_then(|root| {
            let tail = dir.strip_prefix(root).ok()?;
            Some(winc_config::files::canonicalize(root).ok()?.join(tail))
        })
        .unwrap_or(dir)
}

fn start_if_enabled<T>(enabled: bool, start: impl FnOnce() -> Option<T>) -> Option<T> {
    if enabled { start() } else { None }
}

impl Winc {
    pub(super) fn sync_plugin_watch(&mut self) {
        let app = self.windows.first().map(|slot| &slot.app);
        let enabled = app.is_some_and(|app| app.plugins_enabled());
        let dev = app.map_or(&[][..], |app| app.development_plugins());
        if !enabled
            || self
                .plugin_watcher
                .as_ref()
                .is_some_and(|watcher| watcher.dev != dev)
        {
            self.plugin_watcher = None;
            self.plugin_catalog = None;
        }
        if self.plugin_watcher.is_none() {
            self.plugin_watcher = start_if_enabled(enabled, || {
                Some(PluginWatch::start(
                    winc_config::plugins_dir()?,
                    dev.to_vec(),
                    self.proxy.clone()?,
                ))
            });
        }
    }

    pub(super) fn refresh_plugin_watch(&self) {
        if let Some(watcher) = &self.plugin_watcher {
            let _ = watcher.wake.try_send(());
        }
    }

    pub(super) fn apply_plugins(&mut self, started: Instant, catalog: Arc<PluginCatalog>) {
        if !self
            .plugin_watcher
            .as_ref()
            .is_some_and(|watcher| watcher.started == started)
        {
            return;
        }
        self.plugin_catalog = Some(Arc::clone(&catalog));
        for slot in &mut self.windows {
            slot.app.receive_plugins(Some(Arc::clone(&catalog)));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    #[test]
    fn disabled_module_never_starts_discovery() {
        let attempts = Cell::new(0);
        let read = || {
            attempts.set(attempts.get() + 1);
            Some(())
        };
        assert!(start_if_enabled(false, read).is_none());
        assert_eq!(attempts.get(), 0);
        assert!(start_if_enabled(true, read).is_some());
        assert_eq!(attempts.get(), 1);
    }

    /// 只涉及临时目录的事件不触发重新读取，从临时目录移入插件目录的事件仍然触发。
    #[test]
    fn events_inside_temp_folders_alone_are_ignored() {
        use notify::event::{CreateKind, EventKind, ModifyKind, RenameMode};

        let dir = Path::new("/plugins");
        let temp = dir.join("~winc-plugin-1-0/data/plugin.json");
        let event = |kind, paths: &[&Path]| {
            let event = notify::Event::new(kind);
            (paths.iter()).fold(event, |event, path| event.add_path(path.to_path_buf()))
        };
        let create = EventKind::Create(CreateKind::File);
        assert!(only_temp(dir, &event(create, &[&temp])));
        assert!(!only_temp(
            dir,
            &event(create, &[&dir.join("acme/plugin.json")])
        ));
        let rename = EventKind::Modify(ModifyKind::Name(RenameMode::Both));
        let moved = [dir.join("~winc-plugin-1-0/data"), dir.join("acme")];
        assert!(!only_temp(dir, &event(rename, &[&moved[0], &moved[1]])));
        assert!(!only_temp(dir, &event(create, &[])));
    }

    /// 尚不存在的目标目录由上级目录的出现、消失和改名得知，上级目录中的其他变化不算。
    #[test]
    fn a_missing_target_is_noticed_through_its_parents() {
        use notify::event::{CreateKind, DataChange, EventKind, ModifyKind};

        let targets = [PathBuf::from("/home/me/winc/plugins")];
        let reads = ReadDirs::default();
        let event = |kind, path: &str| notify::Event::new(kind).add_path(path.into());
        let create = EventKind::Create(CreateKind::Folder);
        let write = EventKind::Modify(ModifyKind::Data(DataChange::Content));
        assert!(relevant(&targets, &reads, &event(create, "/home/me/winc")));
        assert!(relevant(
            &targets,
            &reads,
            &event(create, "/home/me/winc/plugins")
        ));
        assert!(!relevant(&targets, &reads, &event(write, "/home/me/winc")));
        assert!(!relevant(
            &targets,
            &reads,
            &event(create, "/home/me/winc/themes")
        ));
    }
}
