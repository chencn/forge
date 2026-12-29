//! 监视已打开的目录：其他程序新建、删除、改名或改写文件时，增量更新界面。
//!
//! 受影响的部分包括文件树、`⌘P` 面板的文件表、已打开的文档，以及全局搜索结果中涉及的文件。
//! 各部分只处理变化涉及的路径，不需要切换窗口，也不需要重新遍历整个目录。
//!
//! 收到系统通知后立即唤醒界面，但等待 [`SETTLE`] 之后才处理：切换分支、解压、格式化整个
//! 项目等操作产生的密集改动合并为一批，只更新一次。

use std::sync::{PoisonError, mpsc};
use std::time::{Duration, Instant};

use winc_editor::diff_view::DiffView;
use winc_editor::{
    Changes, DirListing, DiskChange, DiskRead, DiskSync, DiskTaken, EncodingRead, OpenError,
    Watcher,
};

use super::*;
use crate::app::tickets::Tickets;

/// 收到文件变化通知后到开始处理之前的等待时间。
///
/// 取 100 ms：该值越大，合并的连续通知越多，界面反映变化的时间越晚。
const SETTLE: Duration = Duration::from_millis(100);

/// 后台返回的一次结果：文档、读取代号、结果。
type ReadBack = (DocumentId, u64, DiskBack);

/// 后台对一个文档完成的一步磁盘检查。
pub(crate) enum DiskBack {
    /// 读到的文件元数据：成功时交给 `Document::check_disk_with`，失败时 `Err(true)` 表示文件
    /// 已不存在（`is_absent`），`Err(false)` 表示暂时无法访问。
    Checked(Result<winc_backend::fs::Metadata, bool>),
    /// 读到的文件内容（末尾追加的部分或整个文件），交给 `Document::apply_reread`。
    Read(DiskRead),
    /// 按用户选择的编码读到的文件内容，交给 `Document::finish_reopen_with_encoding`。
    Reencoded(EncodingRead),
    /// 「使用磁盘版本」读到的内容和比较结果，交给 `Document::finish_take_disk_version`。
    Taken(DiskTaken),
    /// 冲突的文档与磁盘版本比较的结果，以及比较时的文档版本，交给
    /// [`App::finish_compare_with_disk`]。
    Compared(u64, Result<Box<DiffView>, OpenError>),
}

/// 在后台检查、重读被其他程序修改过的文件。
///
/// 界面线程不访问磁盘：网络盘、外接硬盘刚唤醒时，读取元数据都可能阻塞很久；整个重读（读文件、
/// 解码、建 rope）和读取末尾追加的大段内容都与文件大小成正比。先在后台读元数据，界面线程据此
/// 判断文件没有变化、存在冲突还是需要读取；需要读取时再交给后台，读好之后核对文档期间没有变化
/// 才换上。
pub(crate) struct Rereads {
    /// 各文档最近一次发出的检查或重读：同一个文件连续被修改时只采用最后一次。
    pub(in crate::app) tickets: Tickets<DocumentId>,
    /// 各文档最近一次由用户发起的读取：「通过编码重新打开」、「使用磁盘版本」和「比较」。
    ///
    /// 与 `tickets` 分开：确认框关闭后窗口重新获得焦点，会对所有文档发出检查，共用读取代号时
    /// 这次检查会使用户发起的读取作废。
    pub(in crate::app) reencodes: Tickets<DocumentId>,
    /// 后台检查、重读结果的通道：发送端交给工作线程，接收端由界面线程轮询。
    pub(in crate::app) results: (mpsc::Sender<ReadBack>, mpsc::Receiver<ReadBack>),
}

impl Default for Rereads {
    fn default() -> Self {
        Self {
            tickets: Tickets::default(),
            reencodes: Tickets::default(),
            results: mpsc::channel(),
        }
    }
}

/// 工作区外同时监视的文档父目录上限：避免打开分散在大量不同目录中的文件时耗尽系统监视名额，
/// 超出上限的外部文件仍会在窗口获焦或手动重新加载时同步。
const MAX_DOC_WATCHERS: usize = 32;

/// 后台启动好的监视：目录、是否仅非递归监视，以及监视器（启动失败时为 `None`）。
pub(in crate::app) type Started = Arc<Mutex<Vec<(PathBuf, bool, Option<Watcher>)>>>;

/// 后台重读的一批目录：各目录的读取代号（按读取顺序）、目录内容和重读的原因。
type ScanBack = (Vec<u64>, DirListing, Scanned);

/// 重读的原因。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(in crate::app) enum Scanned {
    /// 首次读取需要显示的目录。
    Shown,
    /// 磁盘上的目录有变化，附重读所用的时间。
    Changed(Duration),
    /// 读好后要继续做这个编号的事。
    Then(u64),
}

/// 文件树重读完成后在界面线程上继续做的事（选中、展开到某一行）。
type AfterScan = Box<dyn FnOnce(&mut App)>;

/// 在后台重读的、文件树中被其他程序修改过的目录。
///
/// 界面线程只挑出需要读取的目录，读好后再换入缓存。
pub(crate) struct TreeScans {
    /// 各目录最近一次发出的重读：同一个目录连续被修改时只采用最后一次，不同目录互不影响。
    pub(in crate::app) tickets: Tickets<PathBuf>,
    /// 后台重读结果的通道：发送端交给工作线程，接收端由界面线程轮询。
    pub(in crate::app) results: (mpsc::Sender<ScanBack>, mpsc::Receiver<ScanBack>),
    /// 因磁盘变化而发出的重读是否还没有读好，同时只进行一次。
    running: bool,
    /// 因磁盘变化而重读的目录在此时刻之后才再次重读。
    rest: Option<Instant>,
    /// 有变化、等待重读的目录。
    waiting: std::collections::BTreeSet<PathBuf>,
    /// 等某一批重读读好后要做的事：编号、是否改为等下一批（这一批里有目录被更新的重读取代）。
    after: Vec<(u64, bool, AfterScan)>,
    /// 已经发出过几件要继续做的事，用作编号。
    issued: u64,
    /// 后台为展开、定位读好的目录的通道，和各自读好后要做的事（按编号）。
    fetched: (mpsc::Sender<FetchBack>, mpsc::Receiver<FetchBack>),
    then: Vec<(u64, AfterFetch)>,
    /// 最近一次定位的编号：更早发出的读好后不再定位。
    reveals: u64,
    /// 定位的路径还在等目录读好，读好选中后要滚到那里。
    scroll_to_revealed: bool,
    /// 定位的路径选中之后要在其中新建文件的目录，为 `None` 时只定位。
    new_file: Option<PathBuf>,
}

/// 后台为展开、定位读好的目录：要继续做的事的编号和读到的内容。
type FetchBack = (u64, winc_editor::DirFetched);

/// 目录读好并放进文件树的缓存后要做的事，参数是递归展开的范围。
type AfterFetch = Box<dyn FnOnce(&mut App, winc_editor::Expansion)>;

impl Default for TreeScans {
    fn default() -> Self {
        Self {
            tickets: Tickets::default(),
            results: mpsc::channel(),
            running: false,
            rest: None,
            waiting: Default::default(),
            after: Vec::new(),
            issued: 0,
            fetched: mpsc::channel(),
            then: Vec::new(),
            reveals: 0,
            scroll_to_revealed: false,
            new_file: None,
        }
    }
}

/// 同一工作区的目录属于同一主机，递归监视和快速打开的文件索引共用该主机的开关。
pub(super) fn watch_enabled(config: &Config, folder: &Path) -> bool {
    winc_backend::locate(folder)
        .and_then(|at| config.host(at.target.as_str()))
        .and_then(|host| host.watch)
        .unwrap_or(true)
}

impl App {
    /// 当前工作区是否启用了目录监视与快速打开文件索引。
    pub(crate) fn workspace_watch_enabled(&self) -> bool {
        self.editor
            .root()
            .is_none_or(|root| watch_enabled(&self.config, root))
    }

    /// 只在当前工作区的监视开关发生变化时更新监视和索引。工作区外的文档只监视父目录。
    pub(in crate::app) fn update_workspace_watch(&mut self, old: &Config) {
        let Some(root) = self.editor.root() else {
            return;
        };
        let enabled = watch_enabled(&self.config, root);
        if enabled == watch_enabled(old, root) {
            return;
        }
        if enabled {
            self.start_watcher(root.to_path_buf(), false);
            self.watch_extra_folders();
            self.reveal_filtered();
        } else {
            self.disk.watcher = None;
            self.disk.extra_watchers.clear();
            self.overlays.picker.index.cancel();
            self.overlays.picker.index = FileIndex::default();
            self.forget_checked_links();
        }
        if self.overlays.picker.open {
            self.picker_refresh();
        }
    }

    /// 开始监视已打开的目录；目录改变时改为监视新目录。
    ///
    /// 没有事件循环（测试中）时不监视，测试直接把变化传给 [`App::apply_changes`]。
    pub(in crate::app) fn watch_folder(&mut self) {
        if self.plugins_wanted() {
            if self.plugins.is_none() {
                self.plugins_config_changed();
            } else {
                self.load_project_plugins();
            }
        }
        let root = self.editor.root().map(Path::to_path_buf);
        if self.disk.watcher.as_ref().map(Watcher::root) == root.as_deref() {
            return;
        }
        self.disk.watcher = None;
        self.disk.changes_due = None;
        // 换了目录或关闭了目录：原来附加的目录不再监视。
        self.watch_extra_folders();
        self.git_folder_changed();
        let Some(root) = root.filter(|_| self.link.proxy.is_some()) else {
            return;
        };
        // 启动在后台进行：远端要发出请求，本机在有的系统上要走遍整棵目录树。启动失败（例如超出
        // 系统允许的监视数量）时没有监视，由 `check_disk` 在窗口重新获得焦点时检查。
        self.start_watcher(root, false);
        self.index_folder();
    }

    /// 发行版内的监视程序监视过后退出了、发行版已恢复时重新启动监视，附加目录与工作区外文档的
    /// 父目录也一样。开始监视后程序要求重新扫描。
    pub(in crate::app) fn restart_exited_watcher(&mut self) {
        if self.link.proxy.is_none() {
            return;
        }
        // 远端的监视随连接中断而结束：连接恢复后重新启动。
        let restarts = |watcher: &Watcher| {
            watcher.exited()
                && winc_backend::locate(watcher.root())
                    .is_none_or(|at| winc_backend::remote::is_connected(&at.target))
        };
        let main = self.disk.watcher.take_if(|watcher| restarts(watcher));
        let extra = self.disk.extra_watchers.extract_if(.., |w| restarts(w));
        let docs = self.disk.doc_watchers.extract_if(.., |w| restarts(w));
        // 先移除再启动：同一目录已有监视时，新启动的会被丢弃。
        let roots: Vec<(PathBuf, bool)> = (main.into_iter().chain(extra))
            .map(|watcher| (watcher.root().to_path_buf(), false))
            .chain(docs.map(|watcher| (watcher.root().to_path_buf(), true)))
            .collect();
        for (root, shallow) in roots {
            self.start_watcher(root, shallow);
        }
    }

    /// 在后台启动对目录 `folder` 的监视，启动好后由 [`App::poll_watchers`] 接收；已经在启动
    /// 的不再启动一次。`shallow` 为真时仅非递归监视该目录的直接子项。
    ///
    /// 启动失败时没有监视，变化由 `check_disk` 在窗口重新获得焦点时检查。
    fn start_watcher(&mut self, folder: PathBuf, shallow: bool) {
        let Some(proxy) = self.link.proxy.clone() else {
            return;
        };
        if !shallow && !watch_enabled(&self.config, &folder) {
            return;
        }
        let key = (folder.clone(), shallow);
        if self.disk.starting.contains(&key) {
            return;
        }
        self.disk.starting.push(key);
        let started = Arc::clone(&self.disk.started);
        self.spawn_blocking_then(UserEvent::WatcherStarted, move || {
            let wake = move || {
                let _ = proxy.send_event(UserEvent::FilesChanged);
            };
            let watcher = if shallow {
                Watcher::start_shallow(&folder, wake).ok()
            } else {
                Watcher::start(&folder, wake).ok()
            };
            let mut started = started.lock().unwrap_or_else(PoisonError::into_inner);
            started.push((folder, shallow, watcher));
        });
    }

    /// 接收后台启动好的监视：打开的目录、附加目录、展开的链接目录和工作区外文档的父目录各归其位；
    /// 期间不再需要监视的目录丢弃，监视随之结束。
    ///
    /// 启动期间磁盘上的变化没有通知：启动好后重读文件树，检查打开的文档。
    pub(in crate::app) fn poll_watchers(&mut self) {
        let started = {
            let mut started = (self.disk.started.lock()).unwrap_or_else(PoisonError::into_inner);
            std::mem::take(&mut *started)
        };
        let mut extra = self.extra_folders();
        extra.extend(self.expanded_links());
        let doc_dirs = self.external_document_dirs();
        let mut watching = false;
        let mut synced_doc_dirs = Vec::new();
        for (folder, shallow, watcher) in started {
            self.disk
                .starting
                .retain(|starting| *starting != (folder.clone(), shallow));
            let Some(watcher) = watcher else {
                continue;
            };
            // 后台启动期间可能已在配置中关闭递归监视。
            if !shallow && !watch_enabled(&self.config, &folder) {
                continue;
            }
            let watched = |w: &Watcher| w.root() == folder;
            if shallow {
                if doc_dirs.contains(&folder) && !self.disk.doc_watchers.iter().any(watched) {
                    synced_doc_dirs.push(folder);
                    self.disk.doc_watchers.push(watcher);
                }
            } else if Some(folder.as_path()) == self.editor.root() {
                if self.plugin_tracks_root() {
                    watcher.track_root_entries(true);
                }
                self.disk.watcher = Some(watcher);
                watching = true;
            } else if extra.contains(&folder) && !self.disk.extra_watchers.iter().any(watched) {
                self.disk.extra_watchers.push(watcher);
                watching = true;
            }
        }
        if watching {
            self.plugin_root_changed(true, &[]);
            self.rescan_tree(|_| {});
            self.sync_documents(|_| true);
            // 启动时就超出监视数量的，由 `changes_tick` 告知用户。
            self.files_changed();
        } else if !synced_doc_dirs.is_empty() {
            // 仅同步刚纳入监视的外部文档所在目录，不触发工作区文件树重扫。
            self.sync_documents(|path| {
                path.parent()
                    .is_some_and(|dir| synced_doc_dirs.iter().any(|d| d == dir))
            });
            // 接收之前已经积累的变化不会再次唤醒界面线程，在此安排取走。
            self.files_changed();
        }
    }

    /// 记录系统发来的目录变化通知，并在 [`SETTLE`] 之后统一处理。
    ///
    /// 已有等待中的批次时不重新计时。
    pub(in crate::app) fn files_changed(&mut self) {
        if self.disk.changes_due.is_none() {
            self.disk.changes_due = Some(Instant::now() + SETTLE);
        }
    }

    /// 到达处理时间后处理已累积的变化，返回下一次需要检查的时刻；没有待处理的批次时返回 `None`。
    pub(in crate::app) fn changes_tick(&mut self, now: Instant) -> Option<Instant> {
        let waiting = self.waiting_changes_tick(now);
        let Some(due) = self.disk.changes_due else {
            return waiting;
        };
        if now < due {
            return Some(waiting.map_or(due, |waiting| waiting.min(due)));
        }
        self.disk.changes_due = None;
        self.forget_checked_links();
        if self.disk.watcher.as_ref().is_some_and(Watcher::take_limit) {
            let name = self.editor.root().map(winc_editor::display_name);
            let name = name.as_deref().unwrap_or_default();
            self.notify(
                NoticeKind::Warning,
                winc_i18n::t!("workspace-watch-limit", name = name),
            );
        }
        if let Some((changes, root_changed)) = self
            .disk
            .watcher
            .as_ref()
            .map(Watcher::take_with_root_entries)
        {
            let origin = self.disk.watcher.as_ref().map(|w| w.root().to_path_buf());
            self.apply_workspace_changes(changes, root_changed, origin.as_deref());
        }
        let limited: Vec<PathBuf> = (self.disk.extra_watchers.iter())
            .filter(|watcher| watcher.take_limit())
            .map(|watcher| watcher.root().to_path_buf())
            .collect();
        for folder in limited {
            let name = winc_editor::display_name(&folder);
            self.notify(
                NoticeKind::Warning,
                winc_i18n::t!("workspace-watch-limit", name = name),
            );
        }
        let extra: Vec<(PathBuf, Changes)> = self
            .disk
            .extra_watchers
            .iter()
            .map(|watcher| (watcher.root().to_path_buf(), watcher.take()))
            .collect();
        for (origin, changes) in extra {
            self.apply_workspace_changes(changes, false, Some(&origin));
        }
        let doc_changes: Vec<(PathBuf, Changes)> = self
            .disk
            .doc_watchers
            .iter()
            .map(|watcher| (watcher.root().to_path_buf(), watcher.take()))
            .collect();
        for (origin, changes) in doc_changes {
            self.apply_document_dir_changes(changes, &origin);
        }
        self.waiting_changes_tick(now)
    }

    /// 间隔已过时处理文件树、文件表和插件暂存的变化，返回下一次需要检查的时刻。
    fn waiting_changes_tick(&mut self, now: Instant) -> Option<Instant> {
        let eager = self.file_index_shown();
        let index = self.overlays.picker.index.apply_queued(now, eager);
        [self.scan_waiting(now), index, self.plugin_root_tick(now)]
            .into_iter()
            .flatten()
            .min()
    }

    /// 文件表的内容是否正在显示。
    fn file_index_shown(&self) -> bool {
        self.overlays.picker.open || self.panels.tree.filter.is_some()
    }

    /// 使附加目录的监视与工作区一致：新添加的开始监视，已移除的停止；同时更新工作区外已打开
    /// 文档的父目录监视。
    ///
    /// 文件树中展开了的链接目录同样各自监视：打开的目录的监视不跟随符号链接，链接指向的目录
    /// 只在用户展开它时才监视。没有事件循环（测试中）时不监视。监视启动失败的目录在窗口重新
    /// 获得焦点时由 `check_disk` 检查。
    pub(in crate::app) fn watch_extra_folders(&mut self) {
        let mut folders = self.extra_folders();
        folders.extend(self.expanded_links());
        (self.disk.extra_watchers).retain(|watcher| folders.iter().any(|f| f == watcher.root()));
        for folder in folders {
            if !self.disk.extra_watchers.iter().any(|w| w.root() == folder) {
                self.start_watcher(folder, false);
            }
        }
        self.watch_document_dirs();
    }

    /// 使工作区外已打开文档所在父目录的非递归监视与当前打开的标签保持一致。
    ///
    /// 新打开工作区外文件时为其父目录启动非递归监视，关闭该目录下最后一个标签（或该目录已纳入
    /// 工作区监视范围）时停止监视；没有事件循环（测试中）时不启动。
    pub(in crate::app) fn watch_document_dirs(&mut self) {
        let dirs = self.external_document_dirs();
        (self.disk.doc_watchers).retain(|watcher| dirs.iter().any(|d| d == watcher.root()));
        for dir in dirs {
            if !self.disk.doc_watchers.iter().any(|w| w.root() == dir) {
                self.start_watcher(dir, true);
            }
        }
    }

    /// 返回当前已打开但不在任何工作区监视根目录下的文档所对应的去重父目录列表（最多
    /// [`MAX_DOC_WATCHERS`] 个）。
    fn external_document_dirs(&self) -> Vec<PathBuf> {
        let mut watched_roots: Vec<PathBuf> = self
            .editor
            .root()
            .into_iter()
            .map(Path::to_path_buf)
            .collect();
        watched_roots.extend(self.extra_folders());
        watched_roots.extend(self.expanded_links());

        let mut dirs: Vec<PathBuf> = Vec::new();
        for doc in &self.editor.documents {
            let Some(path) = doc.path.as_deref() else {
                continue;
            };
            if watched_roots.iter().any(|root| path.starts_with(root)) {
                continue;
            }
            let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) else {
                continue;
            };
            if !dirs.iter().any(|d| d == parent) {
                dirs.push(parent.to_path_buf());
                if dirs.len() >= MAX_DOC_WATCHERS {
                    break;
                }
            }
        }
        dirs
    }

    /// 处理来自工作区外文档父目录监视器（`origin`）的变化：只同步受影响的已打开文档，不触发
    /// 文件树、Git 或全局搜索刷新。
    fn apply_document_dir_changes(&mut self, changes: Changes, origin: &Path) {
        if changes.is_empty() {
            return;
        }
        let dir_changed = changes.rescan || changes.paths.iter().any(|p| p == origin);
        self.sync_documents(|path| {
            (dir_changed && path.parent() == Some(origin))
                || changes.paths.iter().any(|p| p == path)
        });
    }

    /// 从磁盘重新加载：重新扫描打开的目录和附加的目录，按磁盘核对全部已打开的文档（外部改过的
    /// 重新读取，有未保存修改的提示冲突），刷新 `⌘P` 的文件表、全局搜索结果、运行配置和 Git
    /// 状态；中断的监视重新启动。
    ///
    /// 与监视报告丢失通知时的处理相同，用于补上监视漏掉的变化；读取在后台进行，不重建窗口。
    pub(in crate::app) fn reload_from_disk(&mut self) {
        self.restart_exited_watcher();
        self.watch_extra_folders();
        self.apply_changes(Changes {
            rescan: true,
            git: true,
            ..Changes::default()
        });
        self.flash(winc_i18n::t!("workspace-reloaded-from-disk"));
    }

    /// 按 `changes` 更新界面。
    ///
    /// - 文件树：重读受影响的目录。
    /// - `⌘P` 面板：在后台更新文件表。
    /// - 已打开的文档：从磁盘重新读取；有未保存修改的文档提示冲突。
    /// - 全局搜索结果：重新搜索变化涉及的文件。
    pub(in crate::app) fn apply_changes(&mut self, changes: Changes) {
        self.apply_workspace_changes(changes, false, None);
    }

    fn apply_workspace_changes(
        &mut self,
        changes: Changes,
        root_changed: bool,
        origin: Option<&Path>,
    ) {
        let root_rescan = changes.rescan
            && origin.is_none_or(|dir| {
                self.editor
                    .root()
                    .is_some_and(|root| root.starts_with(dir) || dir.starts_with(root))
            });
        let git_hosts = changes.git && self.plugin_tracks_git_hosts();
        self.plugin_root_changed(
            root_changed || root_rescan || changes.repository || git_hosts,
            &changes.paths,
        );
        if changes.is_empty() {
            return;
        }

        // 监视通知丢失时 paths 可能为空。先登记规则，随后只扫描一次目录。
        let mut relisted = changes.rescan && self.refresh_exclude();
        if !changes.rescan {
            for path in changes
                .paths
                .iter()
                .filter(|p| p.ends_with(".winc/config.json"))
            {
                relisted |= self.project_config_changed(path);
            }
        }

        if !relisted && let Some(ws) = &self.editor.workspace {
            let scan = if changes.rescan {
                ws.scan_under(origin)
            } else {
                ws.scan(Some(changes.paths.as_slice()))
            };
            self.scan_changed(scan);
        }

        self.run_configs_changed(changes.rescan, &changes.paths);
        if self.lsp_enabled() {
            self.lsp_projects_changed(changes.rescan, &changes.paths);
        }
        if self.plugins_wanted()
            && self.editor.root().is_some_and(|root| {
                root_rescan
                    || changes
                        .paths
                        .contains(&winc_config::project_config_path(root))
            })
        {
            self.load_project_plugins();
        }
        self.snippet_paths_changed(root_rescan, &changes.paths);
        self.code_files_changed(changes.rescan, &changes.paths, origin);
        let icon_changed = self.editor.root().is_some_and(|root| {
            root_rescan
                || changes
                    .paths
                    .iter()
                    .any(|path| project_icon::is_icon_path(root, path))
        });
        if icon_changed {
            self.reload_project_icon();
        }
        self.sync_documents(|path| {
            (changes.rescan && origin.is_none_or(|dir| path.starts_with(dir)))
                || changes.paths.iter().any(|p| p == path)
        });
        self.git_paths_changed(&changes, origin);
        // 全局搜索只重搜变化涉及的文件：打开的目录较大（例如整个主目录）时，其他程序持续写入，
        // 每次都全部重搜的开销过大。只有系统报告丢失通知（`rescan`）时才全部重搜。
        if !relisted {
            if changes.rescan {
                self.files_changed_under_results();
            } else {
                self.results_touched(&changes.paths);
            }
            let eager = self.file_index_shown();
            if self.overlays.picker.index.apply_when(changes, eager) {
                self.overlays.picker.stale = true;
            }
        }

        self.relayout();
        self.clamp_scroll();
        self.request_redraw();
    }

    /// 把已打开的文档中 `touched` 返回 `true` 的那些与磁盘内容同步。
    ///
    /// 只在后台读取元数据（见 [`Rereads`]），读好后由 [`App::poll_rereads`] 判断：没有未保存修改
    /// 的文档在后台重新读取；有未保存修改的文档标记为冲突，当前文档由冲突卡片提示（见
    /// `conflict.rs`），其余标签在右上角提示一次。窗口重新获得焦点时，文件可能在未被监视的位置
    /// 被修改，因此对所有文档调用。
    pub(in crate::app) fn sync_documents(&mut self, touched: impl Fn(&Path) -> bool) {
        let mut checks = Vec::new();
        for doc in &self.editor.documents {
            // 正在后台保存的文档不同步：写出的文件来自本程序，保存完成后再检查
            // （见 `background_save.rs`）。
            let Some(path) = doc.path.as_deref().filter(|p| touched(p)) else {
                continue;
            };
            if !self.disk.saves.running.contains(&doc.id) {
                let ticket = self.disk.rereads.tickets.issue(doc.id);
                checks.push((doc.id, ticket, path.to_path_buf()));
            }
        }
        if checks.is_empty() {
            return;
        }
        let sender = self.disk.rereads.results.0.clone();
        self.spawn_then(UserEvent::Reread, move || {
            // 各文档的文件信息一次取回：远端路径由一次请求完成。
            let paths: Vec<&Path> = checks.iter().map(|(_, _, path)| path.as_path()).collect();
            let found = winc_backend::fs::metadata_many(&paths);
            for ((id, ticket, _path), metadata) in checks.iter().zip(found) {
                let checked = metadata.map_err(|error| winc_backend::fs::is_absent(&error));
                let _ = sender.send((*id, *ticket, DiskBack::Checked(checked)));
            }
        });
    }

    /// 按 `paths` 在后台重读文件树中受影响的已缓存目录；没有受影响的目录时不做任何事。
    pub(in crate::app) fn rescan_tree_paths(&mut self, paths: &[PathBuf]) {
        if let Some(ws) = &self.editor.workspace {
            let scan = ws.scan(Some(paths));
            if !scan.dirs().is_empty() {
                self.spawn_scan(scan, Scanned::Shown);
            }
        }
    }

    /// 在后台重读文件树中全部已缓存的目录，读好换入后在界面线程上调用 `after`。
    ///
    /// 用于本程序刚改过磁盘（删除、复制、粘贴）或用户要求刷新时；没有打开目录时不调用 `after`。
    pub(in crate::app) fn rescan_tree(&mut self, after: impl FnOnce(&mut App) + 'static) {
        let Some(scan) = self.editor.workspace.as_ref().map(|ws| ws.scan(None)) else {
            return;
        };
        let scans = &mut self.panels.tree.scans;
        scans.issued += 1;
        let batch = scans.issued;
        scans.after.push((batch, false, Box::new(after)));
        self.spawn_scan(scan, Scanned::Then(batch));
    }

    /// 重读磁盘上有变化的目录 `scan`。上一次还没有读好或仍在间隔中时先记下，到时一并重读。
    fn scan_changed(&mut self, scan: winc_editor::DirScan) {
        if scan.dirs().is_empty() {
            return;
        }
        let scans = &mut self.panels.tree.scans;
        if scans.running || scans.rest.is_some_and(|rest| Instant::now() < rest) {
            scans.waiting.extend(scan.dirs().iter().cloned());
            return;
        }
        scans.running = true;
        self.spawn_scan(scan, Scanned::Changed(Duration::ZERO));
    }

    /// 间隔已过时重读记下的目录，返回仍要等到的时刻。
    fn scan_waiting(&mut self, now: Instant) -> Option<Instant> {
        let scans = &mut self.panels.tree.scans;
        if scans.running || scans.waiting.is_empty() {
            return None;
        }
        if let Some(rest) = scans.rest.filter(|rest| now < *rest) {
            return Some(rest);
        }
        let dirs = std::mem::take(&mut scans.waiting);
        if let Some(ws) = &self.editor.workspace {
            self.scan_changed(ws.scan_dirs(dirs.iter().map(PathBuf::as_path)));
        }
        None
    }

    /// 在后台执行 `scan`，读好后由 [`App::poll_tree_scans`] 换入。
    fn spawn_scan(&mut self, scan: winc_editor::DirScan, reason: Scanned) {
        let tickets = (scan.dirs().iter())
            .map(|dir| self.panels.tree.scans.tickets.issue(dir.clone()))
            .collect();
        let sender = self.panels.tree.scans.results.0.clone();
        self.spawn_then(UserEvent::TreeScanned, move || {
            let start = Instant::now();
            let listing = scan.run();
            let reason = match reason {
                Scanned::Changed(_) => Scanned::Changed(start.elapsed()),
                reason => reason,
            };
            let _ = sender.send((tickets, listing, reason));
        });
    }

    /// 在后台执行 `fetch`，读到的目录放进文件树的缓存后在界面线程上调用 `after`。
    ///
    /// 用于展开目录、定位文件之前；期间换了打开的目录时不调用 `after`。
    pub(in crate::app) fn fetch_dirs_then(
        &mut self,
        fetch: winc_editor::DirFetch,
        after: impl FnOnce(&mut App, winc_editor::Expansion) + 'static,
    ) {
        let scans = &mut self.panels.tree.scans;
        scans.issued += 1;
        let id = scans.issued;
        scans.then.push((id, Box::new(after)));
        let sender = scans.fetched.0.clone();
        self.spawn_then(UserEvent::TreeScanned, move || {
            let _ = sender.send((id, fetch.run()));
        });
    }

    /// 收取后台为展开、定位读好的目录（见 [`App::fetch_dirs_then`]），放进缓存后继续做该做的事。
    fn poll_tree_fetches(&mut self) {
        while let Ok((id, fetched)) = self.panels.tree.scans.fetched.1.try_recv() {
            let then = &mut self.panels.tree.scans.then;
            let Some(at) = then.iter().position(|(issued, _)| *issued == id) else {
                continue;
            };
            let (_, after) = then.remove(at);
            let workspace = self.editor.workspace.as_mut();
            if let Some(expansion) = workspace.and_then(|ws| ws.adopt(fetched)) {
                after(self, expansion);
            }
        }
    }

    /// 记下一次新的定位并返回它的编号；见 [`App::is_latest_reveal`]。
    pub(in crate::app) fn next_reveal(&mut self) -> u64 {
        let scans = &mut self.panels.tree.scans;
        scans.reveals += 1;
        scans.scroll_to_revealed = false;
        scans.new_file = None;
        scans.reveals
    }

    /// 编号为 `reveal` 的定位之后是否没有再发出别的定位。
    pub(in crate::app) fn is_latest_reveal(&self, reveal: u64) -> bool {
        self.panels.tree.scans.reveals == reveal
    }

    /// 定位的路径所在的目录读好、选中它之后滚到那里。
    pub(in crate::app) fn scroll_once_revealed(&mut self) {
        self.panels.tree.scans.scroll_to_revealed = true;
    }

    /// 最近一次定位选中路径之后，在目录 `dir` 中新建文件（[`App::take_revealed_new_file`]）。
    pub(in crate::app) fn new_file_once_revealed(&mut self, dir: PathBuf) {
        self.panels.tree.scans.new_file = Some(dir);
    }

    /// 取走定位之后要在其中新建文件的目录。
    pub(in crate::app) fn take_revealed_new_file(&mut self) -> Option<PathBuf> {
        self.panels.tree.scans.new_file.take()
    }

    /// 收取后台重读完成的目录（见 [`TreeScans`]）并换入文件树；之后又发出过重读的目录不换。
    pub(in crate::app) fn poll_tree_scans(&mut self) {
        let mut changed = false;
        let mut revealed = false;
        while let Ok((tickets, mut listing, reason)) = self.panels.tree.scans.results.1.try_recv() {
            if let Scanned::Changed(took) = reason {
                let now = Instant::now();
                let scans = &mut self.panels.tree.scans;
                scans.running = false;
                if self.link.proxy.is_some() {
                    scans.rest = winc_editor::rest_after(took).map(|rest| now + rest);
                }
                self.scan_waiting(now);
            }
            let mut tickets = tickets.into_iter();
            let scans = &mut self.panels.tree.scans.tickets;
            let mut superseded = false;
            listing.retain(|dir| {
                let current = tickets.next().is_some_and(|t| scans.redeem(dir, t));
                superseded |= !current;
                current
            });
            let mut unreadable = None;
            if let Some(ws) = &mut self.editor.workspace {
                let waiting = ws.awaits_reveal();
                changed |= ws.apply_scan(listing);
                revealed |= waiting && !ws.awaits_reveal();
                unreadable = ws.take_open_failure().then(|| ws.name.clone());
            }
            // 刚打开的目录读不出来（没有权限等）：文件树是空的，说明原因。
            if let Some(name) = unreadable {
                let message = winc_i18n::t!("workspace-open-folder-unreadable", name = name);
                self.notify(NoticeKind::Error, message);
            }
            // 这一批要继续做的事，连同之前改为等下一批的；有目录被取代时内容还不是最新的，再等。
            let after = std::mem::take(&mut self.panels.tree.scans.after);
            for (id, late, run) in after {
                if (late || reason == Scanned::Then(id)) && !superseded {
                    run(self);
                } else {
                    let late = late || reason == Scanned::Then(id);
                    self.panels.tree.scans.after.push((id, late, run));
                }
            }
        }
        if changed {
            self.panels.tree.motion = None;
            // 正在输入名字的目标目录或原条目已被删除：关闭输入行。
            if self.panels.name_input.is_some() && self.name_input_row().is_none() {
                self.close_name_input();
            }
            self.clamp_tree_scroll();
            // 换入的目录中可能又露出尚未读取的目录，随重绘的请求一并读取。
            self.request_redraw();
        }
        if revealed && std::mem::take(&mut self.panels.tree.scans.scroll_to_revealed) {
            self.scroll_to_selected_row();
            self.start_revealed_new_file();
        }
        self.poll_tree_fetches();
    }

    /// 在后台读取文件树中需要显示但尚未读取的目录（界面线程不等待远端的目录），读好后由
    /// [`App::poll_tree_scans`] 换入。
    pub(in crate::app) fn fetch_tree(&mut self) {
        let Some(scan) = (self.editor.workspace.as_mut()).and_then(|ws| ws.take_missing()) else {
            return;
        };
        self.spawn_scan(scan, Scanned::Shown);
    }

    /// 收取后台检查、重读的结果（见 [`Rereads`]）。
    ///
    /// 只采用各文档最近一次发出的读取。读元数据后得知需要读取文件内容时再交给后台；读到的内容
    /// 换入文档，期间文档被编辑过（或者换了路径）就不换，改为再检查一次磁盘，此时有未保存修改的
    /// 文档会得出冲突。
    pub(in crate::app) fn poll_rereads(&mut self) {
        let mut report = DiskReport::default();
        let mut recheck = Vec::new();
        let mut rereads = Vec::new();
        let mut reencoded = Vec::new();
        let mut taken = Vec::new();
        let mut compared = Vec::new();
        let mut reloaded = Vec::new();
        let mut current = Vec::new();
        let active = self.editor.active().map(|d| d.id);

        while let Ok((id, ticket, back)) = self.disk.rereads.results.1.try_recv() {
            let tickets = match back {
                DiskBack::Reencoded(_) | DiskBack::Taken(_) | DiskBack::Compared(..) => {
                    &mut self.disk.rereads.reencodes
                }
                _ => &mut self.disk.rereads.tickets,
            };
            if !tickets.redeem(&id, ticket) || self.disk.saves.running.contains(&id) {
                continue;
            }
            let Some(doc) = self.editor.document_mut(id) else {
                continue;
            };
            let read = match back {
                DiskBack::Checked(checked) => {
                    let metadata = match checked {
                        Ok(metadata) => {
                            if doc.set_deleted_on_disk(false) {
                                report.marked = true;
                            }
                            Some(metadata)
                        }
                        Err(absent) => {
                            if absent && doc.set_deleted_on_disk(true) {
                                report.marked = true;
                            }
                            None
                        }
                    };
                    match doc.check_disk_with(metadata.as_ref()) {
                        DiskSync::Reread(reread) => rereads.push((id, reread)),
                        DiskSync::Done(DiskChange::Reloaded) => {
                            report.reloaded.push(doc.name().into_owned());
                            reloaded.push(id);
                        }
                        DiskSync::Done(DiskChange::Conflict) => {
                            report.marked = true;
                            if active != Some(id) {
                                report.conflicts.push(doc.name().into_owned());
                            }
                        }
                        DiskSync::Done(_) => {}
                    }
                    continue;
                }
                DiskBack::Read(read) => read,
                DiskBack::Reencoded(read) => {
                    reencoded.push((id, read));
                    continue;
                }
                DiskBack::Taken(read) => {
                    taken.push((id, read));
                    continue;
                }
                DiskBack::Compared(revision, view) => {
                    compared.push((id, revision, view));
                    continue;
                }
            };
            if !read.applies_to(doc) {
                recheck.extend(doc.path.clone());
                continue;
            }
            // 光标在最后一行且没有选区时，文件末尾追加内容后光标跟随到新的末尾（跟随日志）；
            // 光标在其他位置时不移动。
            let at_end = doc.selection.is_empty()
                && doc.text().line_of(doc.selection.head) + 1 == doc.text().line_count();
            let back = doc.apply_reread(read);
            if matches!(back, Ok(DiskChange::Reloaded | DiskChange::Appended)) {
                current.extend(doc.path.clone());
            }
            match back {
                Ok(DiskChange::Reloaded) => {
                    report.reloaded.push(doc.name().into_owned());
                    reloaded.push(id);
                    self.editor.refresh_file_association(id);
                }
                Ok(DiskChange::Appended) => {
                    report.changed = true;
                    if at_end {
                        doc.selection = Selection::point(doc.text().end_pos());
                        report.follow |= active == Some(id);
                    }
                }
                Ok(DiskChange::Unchanged | DiskChange::Conflict) => {}
                Err(error) => {
                    report.failed.push(format!("{}: {error}", doc.name()));
                }
            }
        }

        for (id, reread) in rereads {
            let ticket = self.disk.rereads.tickets.issue(id);
            let sender = self.disk.rereads.results.0.clone();
            self.spawn_then(UserEvent::Reread, move || {
                let _ = sender.send((id, ticket, DiskBack::Read(reread.read())));
            });
        }
        for (id, read) in reencoded {
            self.finish_reopen_with_encoding(id, read);
        }
        for (id, read) in taken {
            self.finish_take_disk_version(id, read);
        }
        for (id, revision, view) in compared {
            self.finish_compare_with_disk(id, revision, view);
        }
        // 重读的内容正是命令看到的那一版时（命令自己改写了文件），装回它的报错。
        for id in reloaded {
            if let Some(index) = self.editor.index_of(id) {
                self.run_problems_opened(index);
            }
        }
        self.sync_lsp_documents();
        // 插件在文件变化时读到的可能还是标签中原来的文本，换上新内容后再告知一次。
        self.code_files_changed(false, &current, None);
        self.report_disk(report);
        if !recheck.is_empty() {
            self.sync_documents(|path| recheck.iter().any(|p| p == path));
        }
    }

    /// 按 `report` 重画、跟随到末尾，并提示重新加载或冲突的文档。
    fn report_disk(&mut self, report: DiskReport) {
        if !report.reloaded.is_empty() || report.marked || report.changed || report.follow {
            self.request_redraw();
            self.caches.sticky_cache.clear();
        }
        if report.follow {
            self.relayout();
            self.ensure_caret_visible();
        }
        if !report.failed.is_empty() {
            let messages = report
                .failed
                .join(winc_i18n::t!("workspace-list-separator"));
            self.notify(NoticeKind::Error, messages);
        } else if !report.conflicts.is_empty() {
            let names: Vec<String> = report
                .conflicts
                .iter()
                .map(|n| winc_i18n::t!("workspace-quoted-name", name = n.as_str()))
                .collect();
            let names = names.join(winc_i18n::t!("workspace-list-separator"));
            self.notify(
                NoticeKind::Warning,
                winc_i18n::t!("workspace-disk-conflicts", names = names),
            );
        } else if !report.reloaded.is_empty() {
            let names = report
                .reloaded
                .join(winc_i18n::t!("workspace-list-separator"));
            self.flash(winc_i18n::t!("workspace-reloaded", names = names));
        }
    }
}

/// 一批检查、重读结果中需要告知用户的内容。
#[derive(Default)]
struct DiskReport {
    /// 重新加载了的文档名。
    reloaded: Vec<String>,
    /// 重读失败的文档及原因。
    failed: Vec<String>,
    /// 标记为冲突的非当前文档名。
    conflicts: Vec<String>,
    /// 有文档标记为冲突（包括当前文档）。
    marked: bool,
    /// 有文档末尾接上了内容。
    changed: bool,
    /// 当前文档的光标跟随到了新的末尾。
    follow: bool,
}
