//! 在后台合并主题目录的变化并读取配色，由事件循环更新各窗口。

use std::sync::mpsc::{self, RecvTimeoutError, SyncSender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use notify::event::{EventKind, ModifyKind};
use notify::{RecommendedWatcher, RecursiveMode, Watcher as _};

use super::*;
use crate::app::NoticeKind;

/// 最后一条变化之后再等多久才读取主题目录（毫秒）。
///
/// 编辑器保存一个文件时常先写临时文件再改名，一次保存产生多条通知。等到这段时间内没有新的通知
/// 再读取，一次保存只读取一遍，也不会读到写了一半的文件。取值远小于人能察觉的延迟。
const SAVE_QUIET: Duration = Duration::from_millis(180);

/// 监视用户主题目录的后台线程；变化平静 [`SAVE_QUIET`] 之后重新读取，结果经
/// [`UserEvent::ThemesLoaded`] 交给事件循环。
pub(super) struct ThemeWatcher {
    /// 唤醒线程：目录有变化，或要求线程退出。
    wake: SyncSender<()>,
    /// 是否要求线程退出。
    stopping: Arc<AtomicBool>,
    /// 线程的句柄，结束监视时等待线程退出。
    worker: Option<JoinHandle<()>>,
}

impl ThemeWatcher {
    fn start(dir: PathBuf, proxy: EventLoopProxy<Envelope>) -> std::io::Result<Self> {
        let (wake, changes) = mpsc::sync_channel(1);
        let stopping = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&stopping);
        let notify = wake.clone();
        let worker = thread::Builder::new()
            .name("winc-themes".to_owned())
            .spawn(move || {
                let watch = || -> notify::Result<()> {
                    let dir = std::path::absolute(dir)?;
                    let root = watch_root(&dir)?;
                    let dir = winc_config::files::canonicalize(root)?
                        .join(dir.strip_prefix(root).expect("监视路径是主题目录的上级"));
                    let change_dir = dir.clone();
                    let mut watcher = RecommendedWatcher::new(
                        move |event: notify::Result<notify::Event>| {
                            if event
                                .as_ref()
                                .is_ok_and(|event| !theme_event(&change_dir, event))
                            {
                                return;
                            }
                            let _ = notify.try_send(());
                        },
                        notify::Config::default().with_follow_symlinks(false),
                    )?;
                    let mut watched = Vec::new();
                    update_watches(
                        &mut watcher,
                        &dir,
                        &mut watched,
                        RecursiveMode::NonRecursive,
                    )?;

                    // 首次读取覆盖启动时读取列表与登记监视之间的改动。
                    while !stop.load(Ordering::Acquire) {
                        loop {
                            match changes.recv_timeout(SAVE_QUIET) {
                                Err(RecvTimeoutError::Timeout) => break,
                                _ if stop.load(Ordering::Acquire) => return Ok(()),
                                Err(RecvTimeoutError::Disconnected) => return Ok(()),
                                Ok(()) => {}
                            }
                        }
                        if stop.load(Ordering::Acquire) {
                            break;
                        }
                        if let Err(error) = update_watches(
                            &mut watcher,
                            &dir,
                            &mut watched,
                            RecursiveMode::NonRecursive,
                        ) {
                            eprintln!("winc: {error}");
                        }
                        let started = Instant::now();
                        let loaded = Box::new(Themes::load(Some(&dir)));
                        let event = Envelope {
                            to: Recipient::Active,
                            event: UserEvent::ThemesLoaded(started, loaded),
                        };
                        if proxy.send_event(event).is_err() || changes.recv().is_err() {
                            break;
                        }
                    }
                    Ok(())
                };
                if let Err(error) = watch() {
                    eprintln!("winc: {error}");
                }
            })?;
        Ok(Self {
            wake,
            stopping,
            worker: Some(worker),
        })
    }
}

impl Drop for ThemeWatcher {
    fn drop(&mut self) {
        self.stopping.store(true, Ordering::Release);
        let _ = self.wake.try_send(());
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

pub(super) fn theme_event(dir: &Path, event: &notify::Event) -> bool {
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
    event
        .paths
        .iter()
        .any(|path| path.starts_with(dir) || (structural && dir.starts_with(path)))
}

#[allow(clippy::disallowed_methods, reason = "只检查本机配置目录及其上级目录")]
pub(super) fn watch_root(dir: &Path) -> notify::Result<&Path> {
    dir.ancestors()
        .skip(1)
        .find(|path| path.is_dir())
        .ok_or_else(|| notify::Error::path_not_found().add_path(dir.to_path_buf()))
}

/// 按目标目录现在是否存在调整监视的目录。
///
/// 最近的现有上级目录只登记直接变化。目标目录存在时，按 `mode` 登记目标目录。
#[allow(clippy::disallowed_methods, reason = "只检查本机配置目录及其上级目录")]
pub(super) fn update_watches(
    watcher: &mut RecommendedWatcher,
    dir: &Path,
    watched: &mut Vec<PathBuf>,
    mode: RecursiveMode,
) -> notify::Result<()> {
    let mut next = vec![watch_root(dir)?.to_path_buf()];
    if dir.is_dir() {
        next.push(dir.to_path_buf());
    }
    if next == *watched {
        return Ok(());
    }
    for path in watched.iter().filter(|path| !next.contains(path)) {
        let _ = watcher.unwatch(path);
    }
    for path in next.iter().filter(|path| !watched.contains(path)) {
        let mode = if path == dir {
            mode
        } else {
            RecursiveMode::NonRecursive
        };
        watcher.watch(path, mode)?;
    }
    *watched = next;
    Ok(())
}

impl Winc {
    /// 有事件循环且可以新建窗口时，开始监视用户主题。
    pub(crate) fn watch_themes(&mut self, dir: Option<PathBuf>) {
        if self.theme_watcher.is_none()
            && let (Some(_), Some(dir), Some(proxy)) = (&self.template, dir, self.proxy.clone())
        {
            match ThemeWatcher::start(dir, proxy) {
                Ok(watcher) => self.theme_watcher = Some(watcher),
                Err(error) => eprintln!("winc: {error}"),
            }
        }
    }

    /// 换用重新读取的主题列表：列表有变化时交给各窗口，问题与上一次不同时在当前窗口提示。
    pub(super) fn apply_theme_reload(
        &mut self,
        started: Instant,
        themes: Themes,
        mut problems: Vec<String>,
    ) {
        let Some(template) = self.template.as_mut() else {
            return;
        };
        if self.windows.iter().any(|slot| {
            slot.app
                .appearance
                .themes_edited_at
                .is_some_and(|time| time > started)
        }) {
            if let Some(watcher) = &self.theme_watcher {
                let _ = watcher.wake.try_send(());
            }
            return;
        }
        if *template.themes != themes {
            template.themes = Arc::new(themes);
        }
        for slot in &mut self.windows {
            if slot.app.appearance.themes != template.themes {
                slot.app.reload_themes(Arc::clone(&template.themes));
            } else {
                slot.app.appearance.themes = Arc::clone(&template.themes);
            }
        }

        problems.sort_unstable();
        problems.dedup();
        if self.theme_problems != problems {
            for problem in &problems {
                eprintln!("winc: {problem}");
            }
            if !problems.is_empty() && !self.windows.is_empty() {
                let target = self
                    .windows
                    .iter()
                    .position(|slot| slot.app.window.focused)
                    .unwrap_or(0);
                self.windows[target]
                    .app
                    .notify(NoticeKind::Warning, problems.join("\n"));
            }
            self.theme_problems = problems;
        }
    }
}
