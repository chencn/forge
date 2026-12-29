//! 依据文档事件维护订阅，快照与增量按入队顺序在写入线程编码。

use winc_editor::shell::PLUGIN_TEXT_LIMIT;
use winc_editor::{Document, DocumentId};
use winc_lsp::{Change, DocumentChanges};

use super::annotations::forget_notes;
use super::colors::forget_colors;
use super::decorations::Refresh;
use super::editor::{describe, text_document};
use super::marks::forget_line_marks;
use super::*;

pub(super) const SENT_REVISIONS: usize = 64;
/// 每轮最多核对的订阅数及允许提交的文本字节数。
pub(super) const CHECKS: usize = 32;
pub(super) const BYTES: usize = PLUGIN_TEXT_LIMIT;
pub(super) const RETRY: Duration = Duration::from_millis(20);

#[derive(Debug, Default)]
struct Follower {
    count: usize,
    denied: bool,
}

/// 文档订阅列表及跨轮保留的投递进度。
#[derive(Debug, Default)]
pub(super) struct Subscriptions {
    /// 前段为当前订阅，末尾临时保留需要发送关闭通知的插件。
    plugins: Vec<Arc<str>>,
    previews: HashMap<String, HashMap<DocumentId, Follower>>,
    active: usize,
    pending: Option<(DocumentId, Option<usize>, usize, bool)>,
    activation: Option<Instant>,
    ready: VecDeque<(Arc<str>, u64)>,
    pub(super) retired: VecDeque<(
        String,
        u64,
        std::collections::hash_map::IntoKeys<DocumentId, Followed>,
    )>,
}

/// 每个进程只保留一个正在核对的文档，后续事件按文档合并。
#[derive(Default)]
pub(super) struct Deliveries {
    retry: Option<Pending>,
    changes: BTreeMap<u64, Option<usize>>,
    /// 各订阅方独立按文档标识继续扫描，窗格切换不改变区间。
    scan: Option<(u64, u64)>,
    /// 保存的版本和路径不能合并，按发生顺序保留，正文由各进程共享。
    saves: VecDeque<Pending>,
    saved_bytes: usize,
}

impl Deliveries {
    /// 同一标签连续原子保存时，磁盘上的文件号可能已属于队列中的后一次保存。
    /// 只认可同一工作区、同一路径、由 Winc 实际写出的后续版本。
    fn matches_save(
        &self,
        id: DocumentId,
        saved: &SavedText,
        file: &scope::Identity,
        roots: (Option<&Path>, Option<&Path>),
    ) -> bool {
        let Some(source) = &saved.source else {
            return false;
        };
        if source.matches_identity(file, roots) {
            return true;
        }
        source.same_path(file, roots)
            && self
                .saves
                .iter()
                .rev()
                .filter(|item| item.id == id)
                .filter_map(|item| item.sync.as_deref())
                .any(|new| {
                    new.revision > saved.revision
                        && new.path == saved.path
                        && new.receipt.valid()
                        && new.source.as_ref() == Some(file)
                })
    }

    /// 是否已投递全部文档事件。
    pub(super) fn is_empty(&self) -> bool {
        self.retry.is_none()
            && self.changes.is_empty()
            && self.scan.is_none()
            && self.saves.is_empty()
    }

    fn changed(&mut self, id: DocumentId, index: Option<usize>, scan: bool, followed: bool) {
        if let Some(index) = index {
            if !scan && self.changes.len() < Peer::<messages::Parsed>::OUTBOX_LIMITS.0 {
                self.changes.insert(id.0, Some(index));
            } else {
                let (first, last) = self.scan.get_or_insert((id.0, id.0));
                *first = (*first).min(id.0);
                *last = (*last).max(id.0);
            }
        } else if followed || self.changes.contains_key(&id.0) {
            // 关闭后无法再按下标发现，每个已跟踪的文档至多保留一个关闭事件。
            self.changes.insert(id.0, None);
        }
    }

    fn next(&mut self, editor: &Editor) -> Option<Pending> {
        if let Some(item) = self.retry.take().or_else(|| self.saves.pop_front()) {
            return Some(item);
        }
        if let Some((id, index)) = self.changes.pop_first() {
            return Some(Pending::new(DocumentId(id), index));
        }
        let (first, last) = self.scan.take()?;
        let (id, index) = editor.plugin_document_in(first..=last)?;
        if id.0 < last {
            self.scan = Some((id.0 + 1, last));
        }
        Some(Pending::new(id, Some(index)))
    }

    fn defer(&mut self, item: Pending, result: &Delivery, now: Instant) -> Instant {
        self.retry = Some(item);
        if matches!(result, Delivery::Defer) {
            now
        } else {
            now + RETRY
        }
    }
}

struct Pending {
    check: Option<Box<scope::Check>>,
    id: DocumentId,
    index: Option<usize>,
    saved: Option<Arc<str>>,
    sync: Option<Box<SavedText>>,
    denied: bool,
}

/// 保留保存时的共享文本，关闭或继续编辑都不改变本次投递。
struct SavedText {
    revision: u64,
    changes: DocumentChanges,
    lines: usize,
    bytes: usize,
    path: PathBuf,
    source: Option<scope::Identity>,
    stamp: (Option<fs::Stamp>, u64),
    receipt: workspace::Receipt,
}

impl Pending {
    fn new(id: DocumentId, index: Option<usize>) -> Self {
        Self {
            id,
            index,
            saved: None,
            sync: None,
            check: None,
            denied: false,
        }
    }

    fn save_bytes(&self) -> usize {
        self.saved
            .as_ref()
            .map_or(0, |body| body.len() + std::mem::size_of::<Self>())
            + self.sync.as_ref().map_or(0, |s| {
                std::mem::size_of::<SavedText>()
                    + s.bytes
                    + s.path.as_os_str().len()
                    + s.source.as_ref().map_or(0, scope::Identity::bytes)
            })
    }
}

impl Subscriptions {
    /// 预览所需的文档是否未通过权限检查。
    pub(super) fn denied(&self, plugin: &str, id: DocumentId) -> bool {
        self.previews
            .get(plugin)
            .and_then(|docs| docs.get(&id))
            .is_some_and(|f| f.denied)
    }

    /// 将保存通知排在同一文档的文本同步之后。
    pub(super) fn saved(
        &mut self,
        plugin: &str,
        process: &mut Process,
        (doc, index): (&Document, usize),
        (revision, snapshot): (u64, Option<&ropey::Rope>),
        source: &workspace::Workspace,
        body: Arc<str>,
    ) {
        let id = doc.id;
        let work = &mut process.deliveries;
        let mut item = Pending::new(id, Some(index));
        item.saved = Some(body);
        if let Some(followed) = process.followed.get(&id)
            && followed.language == doc.highlighter.language().id
            && (followed.path != doc.path || doc.plugin_attached(process.generation))
            && followed
                .sent
                .back()
                .is_some_and(|&(last, _)| last < revision)
            && let Some(path) = &doc.path
            && let Some(text) = snapshot.or_else(|| {
                (doc.revision == revision)
                    .then(|| doc.text().rope())
                    .flatten()
            })
            && text.len_bytes() <= BYTES
            && let Ok(receipt) = source.capture().bind(Some(path))
        {
            // 同一文档的前一批尚未送达时，增量的起始版本可能发生变化。
            // 首次保存或另存为后原订阅仍指向旧路径。若标签已关闭，按新路径重新
            // 核对权限并发送保存时的完整快照，不能把新版本的增量接到旧路径上。
            let delta = (followed.path == doc.path
                && revision == doc.revision
                && followed.refresh == Refresh::Current
                && work.saves.len() < CHECKS
                && !work.saves.iter().any(|s| s.id == id)
                && !work
                    .retry
                    .as_ref()
                    .is_some_and(|s| s.id == id && s.saved.is_some()))
            .then(|| doc.plugin_changes(process.generation))
            .flatten();
            let (changes, bytes) = if let Some(DocumentChanges::Incremental(items)) = delta
                && delta_bytes(&items) < text.len_bytes()
            {
                let bytes = delta_bytes(&items);
                (DocumentChanges::Incremental(items), bytes)
            } else {
                (DocumentChanges::Full(text.clone()), text.len_bytes())
            };
            item.sync = Some(Box::new(SavedText {
                revision,
                changes,
                bytes,
                lines: text.len_lines(),
                path: path.clone(),
                source: scope::Identity::saved(doc),
                stamp: doc.disk_stamp(),
                receipt,
            }));
        }
        let size = item.save_bytes();
        if work.saves.len() >= Peer::<messages::Parsed>::OUTBOX_LIMITS.0
            || size > Peer::<messages::Parsed>::OUTBOX_LIMITS.1 - work.saved_bytes
        {
            // 丢弃超额的保存快照，已订阅的文档在队列排空后按当前正文重新同步。
            if let Some(followed) = process.followed.get_mut(&id) {
                followed.refresh = Refresh::Queued;
                if work.is_empty() {
                    self.ready
                        .push_back((Arc::from(plugin), process.generation));
                }
                work.changed(id, Some(index), true, true);
            }
            return;
        }
        if work.is_empty() {
            self.ready
                .push_back((Arc::from(plugin), process.generation));
        }
        if item.sync.is_some()
            && work
                .retry
                .as_ref()
                .is_some_and(|r| r.id == id && r.saved.is_none())
        {
            work.retry = None;
            work.changed(id, Some(index), false, true);
        }
        work.saved_bytes += size;
        work.saves.push_back(item);
    }

    /// 崩溃等待期结束后，重新检查未发生编辑的文档。
    pub(super) fn reconsider(&mut self, now: Instant) {
        if self.active > 0 {
            let at = now + EXIT_WINDOW;
            self.activation = Some(self.activation.map_or(at, |old| old.min(at)));
        }
    }

    /// 转交已结束进程的文档索引，供后续分批释放。
    pub(super) fn retire(
        &mut self,
        plugin: &str,
        generation: u64,
        followed: HashMap<DocumentId, Followed>,
    ) {
        self.retired
            .push_back((plugin.to_owned(), generation, followed.into_keys()));
    }
}

enum Delivery {
    Checking,
    Accepted(usize),
    Defer,
    Full,
}

/// 立即同步文档时的结果。
pub(super) enum Flush {
    Ready,
    Pending,
    Denied,
}

impl App {
    /// 多处预览共享进程中的同一条文档事件流。
    pub(in crate::app::plugins) fn follow_preview(
        &mut self,
        plugin: &str,
        doc: DocumentId,
        open: bool,
    ) {
        let Some(p) = self.plugins.as_mut() else {
            return;
        };
        let list = &mut p.code.documents.previews;
        if open {
            list.entry(plugin.into())
                .or_default()
                .entry(doc)
                .or_default()
                .count += 1;
        } else if let Some(docs) = list.get_mut(plugin) {
            if let Some(n) = docs.get_mut(&doc) {
                n.count -= 1;
                if n.count == 0 {
                    docs.remove(&doc);
                }
            }
            if docs.is_empty() {
                list.remove(plugin);
            }
        }
        self.code_subscriptions();
    }

    /// 声明变化时才更新订阅列表。原有订阅仍需发送关闭通知。
    pub(in crate::app) fn code_subscriptions(&mut self) {
        let Some(plugins) = &mut self.plugins else {
            return;
        };
        plugins.watch_keys();
        let code = &mut plugins.code;
        let subscriptions = &mut code.documents;
        subscriptions.plugins.clear();
        for (id, spec) in &plugins.active.code {
            if spec.follows_any() || subscriptions.previews.contains_key(id) {
                subscriptions.plugins.push(Arc::from(id.as_str()));
            }
        }
        subscriptions.active = subscriptions.plugins.len();
        for (id, process) in &code.running {
            if !process.followed.is_empty()
                && !subscriptions.previews.contains_key(id)
                && plugins
                    .active
                    .code
                    .get(id)
                    .is_some_and(|c| !c.follows_any())
            {
                subscriptions.plugins.push(Arc::from(id.as_str()));
            }
        }
        if subscriptions.plugins.is_empty() {
            subscriptions.pending = None;
            subscriptions.activation = None;
        } else if let Some((_, _, next, _)) = &mut subscriptions.pending {
            *next = 0;
        }
        self.editor
            .watch_plugin_documents(!subscriptions.plugins.is_empty());
    }

    /// 移除已结束订阅的记录，保留后续进程重新登记的颜色和行标记。
    fn clean_subscriptions(&mut self, now: Instant) -> Option<Instant> {
        let code = &mut self.plugins.as_mut()?.code;
        for _ in 0..CHECKS {
            let Some((plugin, generation, ids)) = code.documents.retired.front_mut() else {
                break;
            };
            let Some(id) = ids.next() else {
                code.documents.retired.pop_front();
                continue;
            };
            if let Some(at) = self.editor.plugin_document_index(id) {
                self.editor.documents[at].detach_plugin(*generation);
            }
            if !code
                .running
                .get(plugin)
                .is_some_and(|p| p.followed.contains_key(&id))
            {
                forget_colors(&mut code.colors, id, plugin);
                forget_line_marks(&mut code.line_marks, id, plugin);
                forget_notes(&mut code.notes, id, plugin);
                code.charge(id);
            }
        }
        let mut due = (!code.documents.retired.is_empty()).then_some(now);
        if let Some(at) = code.documents.activation {
            if now >= at {
                code.documents.activation = None;
                self.editor.watch_plugin_documents(true);
            } else {
                due = Some(due.map_or(at, |old| old.min(at)));
            }
        }
        due
    }

    /// 只在窗格切入被回收的文档时排队，沿用订阅的权限检查和写入配额。
    fn refresh_decorations(&mut self) {
        let Some(plugins) = &mut self.plugins else {
            return;
        };
        let code = &mut plugins.code;
        if code.running.is_empty() {
            return;
        }
        let visible = self
            .editor
            .active()
            .map(|d| d.id)
            .into_iter()
            .chain(self.editor.panes.others.iter().filter_map(|p| p.active));
        let previous = &mut code.decorations.visible;
        if previous.iter().copied().eq(visible.clone()) {
            return;
        }
        for id in visible.clone().filter(|id| !previous.contains(id)) {
            let Some(index) = self.editor.plugin_document_index(id) else {
                continue;
            };
            for (plugin, process) in &mut code.running {
                if let Some(f) = process.followed.get_mut(&id)
                    && f.refresh == Refresh::Evicted
                {
                    f.refresh = Refresh::Queued;
                    if process.deliveries.is_empty() {
                        code.documents
                            .ready
                            .push_back((Arc::from(plugin.as_str()), process.generation));
                    }
                    process.deliveries.changed(id, Some(index), false, true);
                }
            }
        }
        previous.clear();
        previous.extend(visible);
    }

    /// 每轮为新事件保留至少一半的检查次数，阻塞的进程每轮至多重试一次。
    pub(super) fn code_documents_tick(&mut self, now: Instant) -> Option<Instant> {
        let mut due = self.clean_subscriptions(now);
        self.refresh_decorations();
        let mut bytes = BYTES;
        let retries = self.plugins.as_ref()?.code.documents.ready.len();
        let attempts = retries.min(CHECKS / 2);
        let share = CHECKS / 2 / attempts.max(1);
        let mut checks = CHECKS;
        for _ in 0..attempts {
            let code = &mut self.plugins.as_mut()?.code;
            let (plugin, generation) = code.documents.ready.pop_front()?;
            let Some(process) = code
                .running
                .get_mut(&*plugin)
                .filter(|p| p.generation == generation)
            else {
                continue;
            };
            if process.phase == Phase::Starting {
                code.documents.ready.push_back((plugin, generation));
                continue;
            }
            if !process.running() {
                continue;
            }
            for _ in 0..share {
                let process = self.plugins.as_mut()?.code.running.get_mut(&*plugin)?;
                let Some(mut item) = process.deliveries.next(&self.editor) else {
                    break;
                };
                checks -= 1;
                let result = self.deliver_document(&plugin, &mut item, bytes, now);
                let code = &mut self.plugins.as_mut()?.code;
                let process = code.running.get_mut(&*plugin)?;
                let work = &mut process.deliveries;
                if let Delivery::Accepted(n) = result {
                    bytes -= n;
                    work.saved_bytes -= item.save_bytes();
                    continue;
                }
                let at = work.defer(item, &result, now);
                due = Some(due.map_or(at, |old| old.min(at)));
                if matches!(result, Delivery::Defer) {
                    // 下一轮先给未取得足够文本配额的订阅方投递。
                    code.documents.ready.push_front((plugin, generation));
                    return self.send_documents(now, checks, bytes, Some(now));
                }
                break;
            }
            let code = &mut self.plugins.as_mut()?.code;
            let process = code.running.get(&*plugin)?;
            if process.running() && !process.deliveries.is_empty() {
                if process.deliveries.retry.is_none() {
                    due = Some(now);
                }
                code.documents.ready.push_back((plugin, generation));
            }
        }
        if retries > attempts {
            let at = now + RETRY;
            due = Some(due.map_or(at, |old| old.min(at)));
        }
        self.send_documents(now, checks, bytes, due)
    }

    fn send_documents(
        &mut self,
        now: Instant,
        checks: usize,
        mut bytes: usize,
        mut due: Option<Instant>,
    ) -> Option<Instant> {
        for _ in 0..checks {
            let list = &mut self.plugins.as_mut()?.code.documents;
            if list.plugins.is_empty() {
                return due;
            }
            let Some((id, index, next, scan)) = list.pending.take().or_else(|| {
                let scan = self.editor.plugin_scan_position().is_some();
                self.editor
                    .next_plugin_document()
                    .map(|(id, index)| (id, index, 0, scan))
            }) else {
                if list.plugins.len() > list.active && list.ready.is_empty() {
                    list.plugins.truncate(list.active);
                    if list.active == 0 {
                        self.editor.watch_plugin_documents(false);
                    }
                }
                return due;
            };
            let index = index.and_then(|at| {
                if self.editor.documents.get(at).is_some_and(|d| d.id == id) {
                    Some(at)
                } else {
                    self.editor.plugin_document_index(id)
                }
            });
            let plugin = Arc::clone(list.plugins.get(next)?);
            if next + 1 < list.plugins.len() {
                list.pending = Some((id, index, next + 1, scan));
            }
            let mut item = Pending::new(id, index);
            let plugins = self.plugins.as_ref()?;
            let process = plugins.code.running.get(&*plugin);
            if process.is_none_or(|p| matches!(p.phase, Phase::Exiting(_)))
                && !plugins.code.missing_programs.contains(&*plugin)
                && index
                    .and_then(|at| self.editor.documents.get(at))
                    .is_some_and(|d| {
                        d.id == id
                            && eligible(d)
                            && plugins
                                .active
                                .code
                                .get(&*plugin)
                                .is_some_and(|c| c.follows_document(d))
                    })
            {
                if let Some(at) = plugins
                    .code
                    .crashes
                    .iter()
                    .rev()
                    .find(|(name, _)| name == &*plugin)
                    .map(|(_, at)| *at + EXIT_WINDOW)
                    .filter(|at| *at > now)
                {
                    let next = &mut self.plugins.as_mut()?.code.documents.activation;
                    *next = Some(next.map_or(at, |old| old.min(at)));
                    due = Some(due.map_or(at, |old| old.min(at)));
                } else {
                    let _ = self.code_activate(&plugin, false);
                }
            }
            let code = &mut self.plugins.as_mut()?.code;
            let Some(process) = code.running.get_mut(&*plugin).filter(|p| p.running()) else {
                continue;
            };
            if !process.deliveries.is_empty() {
                let followed = process.followed.contains_key(&id);
                process.deliveries.changed(id, index, scan, followed);
                continue;
            }
            let result = self.deliver_document(&plugin, &mut item, bytes, now);
            if let Delivery::Accepted(n) = result {
                bytes -= n;
                continue;
            }
            let code = &mut self.plugins.as_mut()?.code;
            let process = code.running.get_mut(&*plugin)?;
            let at = process.deliveries.defer(item, &result, now);
            due = Some(due.map_or(at, |old| old.min(at)));
            code.documents.ready.push_back((plugin, process.generation));
        }
        Some(now)
    }

    /// 立即把文档 `id` 尚未送达的修改交给插件 `plugin`，并保留进行中的 `check`。
    /// 已有排队的投递时返回 [`Flush::Pending`]；权限拒绝时返回 [`Flush::Denied`]。
    pub(super) fn code_flush_document(
        &mut self,
        plugin: &str,
        id: DocumentId,
        revision: u64,
        check: &mut Option<Box<scope::Check>>,
    ) -> Flush {
        let queued = (self.plugins.as_ref())
            .and_then(|p| p.code.running.get(plugin))
            .is_none_or(|process| !process.deliveries.is_empty());
        let Some(index) = self.editor.plugin_document_index(id).filter(|_| !queued) else {
            return Flush::Pending;
        };
        let mut item = Pending::new(id, Some(index));
        item.check = check.take();
        match self.deliver_document(plugin, &mut item, BYTES, Instant::now()) {
            Delivery::Checking => {
                *check = item.check;
                return Flush::Pending;
            }
            Delivery::Accepted(_) if item.denied => return Flush::Denied,
            Delivery::Accepted(_) => {}
            Delivery::Defer | Delivery::Full => return Flush::Pending,
        }
        let Some(process) = (self.plugins.as_ref()).and_then(|p| p.code.running.get(plugin)) else {
            return Flush::Pending;
        };
        let ready = process.running()
            && (self.editor.document(id)).is_some_and(|doc| {
                doc.revision == revision && doc.plugin_attached(process.generation)
            })
            && (process.followed.get(&id))
                .and_then(|followed| followed.sent.back())
                .is_some_and(|&(sent, _)| sent == revision);
        if ready { Flush::Ready } else { Flush::Pending }
    }

    fn deliver_document(
        &mut self,
        plugin: &str,
        item: &mut Pending,
        budget: usize,
        now: Instant,
    ) -> Delivery {
        let Some(plugins) = self.plugins.as_mut() else {
            return Delivery::Accepted(0);
        };
        if let Some(body) = &item.saved
            && plugins
                .code
                .running
                .get(plugin)
                .is_some_and(|p| !p.ready(body.len()))
        {
            return Delivery::Full;
        }
        let index = item.index.and_then(|at| {
            self.editor
                .documents
                .get(at)
                .filter(|doc| doc.id == item.id)
                .map(|_| at)
                .or_else(|| self.editor.plugin_document_index(item.id))
        });
        let roots = super::super::file_pages::editor_roots(&self.editor);
        let folder = roots.0;
        let doc = index.and_then(|at| self.editor.documents.get(at));
        let retained = item.sync.as_ref().filter(|saved| {
            doc.is_none_or(|d| d.revision != saved.revision || d.path.as_ref() != Some(&saved.path))
        });
        let mut wanted = doc.is_some_and(|doc| {
            eligible(doc)
                && plugins.active.code.get(plugin).is_some_and(|c| {
                    c.follows_document(doc)
                        || plugins
                            .code
                            .documents
                            .previews
                            .get(plugin)
                            .is_some_and(|docs| docs.contains_key(&doc.id))
                })
        });
        let mut scope_denied = false;
        if retained.is_none()
            && wanted
            && let Some(doc) = doc
        {
            let grants = plugins
                .active
                .code
                .get(plugin)
                .map_or(&[][..], |code| &code.grants);
            if let Some(path) = &doc.path {
                let followed = plugins
                    .code
                    .running
                    .get(plugin)
                    .and_then(|p| p.followed.get(&doc.id));
                let attached = grants.contains(&Permission::AllFiles)
                    || followed.is_some_and(|f| {
                        f.path.as_ref() == Some(path)
                            && f.folder.as_deref() == folder
                            && f.stamp == doc.disk_stamp()
                            && f.source
                                .as_ref()
                                .is_some_and(|source| source.matches(doc, roots))
                    });
                if !attached {
                    let receipt = plugins.code.source.capture().bind(Some(path));
                    let Some(allowed) = receipt.as_ref().map_or(Some(false), |receipt| {
                        scope::Check::permitted(&mut item.check, grants, roots, doc, receipt)
                    }) else {
                        return Delivery::Checking;
                    };
                    wanted = allowed;
                    scope_denied = !allowed;
                }
            } else {
                wanted = scope::untitled_permitted(grants);
                scope_denied = !wanted;
            }
        }
        if retained.is_none()
            && let Some(f) = plugins
                .code
                .documents
                .previews
                .get_mut(plugin)
                .and_then(|docs| docs.get_mut(&item.id))
        {
            f.denied = !wanted;
        }
        let (result, save_allowed) = if let Some(saved) = retained {
            let grants = plugins
                .active
                .code
                .get(plugin)
                .map_or(&[][..], |c| &c.grants);
            let allowed =
                if saved.receipt.valid() {
                    scope::Check::permitted_file(
                        &mut item.check,
                        grants,
                        roots,
                        (item.id, &saved.path, saved.stamp),
                        &saved.receipt,
                        |file| {
                            plugins.code.running.get(plugin).is_some_and(|p| {
                                p.deliveries.matches_save(item.id, saved, file, roots)
                            })
                        },
                    )
                } else {
                    Some(false)
                };
            let Some(allowed) = allowed else {
                return Delivery::Checking;
            };
            let delivery = if allowed && let Some(process) = plugins.code.running.get_mut(plugin) {
                let doc = index.and_then(|at| self.editor.documents.get_mut(at));
                saved.deliver(process, item.id, doc, budget, now)
            } else {
                Delivery::Accepted(0)
            };
            (delivery, allowed)
        } else if item.saved.is_some() && doc.is_none() {
            (Delivery::Accepted(0), true)
        } else {
            let folder = if item.check.is_some() {
                folder.map(Path::to_owned)
            } else {
                None
            };
            let doc = index.and_then(|at| self.editor.documents.get_mut(at));
            let delivery =
                plugins
                    .code
                    .sync_document(plugin, doc, item, (wanted, folder), budget, now);
            if scope_denied && matches!(delivery, Delivery::Accepted(_)) {
                item.denied = true;
            }
            (delivery, !scope_denied)
        };
        if let Delivery::Accepted(_) = result
            && !plugins
                .code
                .running
                .get(plugin)
                .is_some_and(|p| p.followed.contains_key(&item.id))
        {
            plugins.code.charge(item.id);
        }
        if let Delivery::Accepted(_) = result
            && save_allowed
            && let Some(body) = &item.saved
            && let Some(process) = plugins.code.running.get_mut(plugin)
        {
            // 文本刚好占用最后一个写入槽时，保存通知排在其后，下一项等待写入恢复。
            let body = Arc::clone(body);
            if !process.send_or_defer(body.len(), move || body.to_string()) {
                return Delivery::Full;
            }
        }
        result
    }
}

fn delta_bytes(items: &[Change]) -> usize {
    items.iter().map(|c| c.text.len() + 128).sum()
}

impl SavedText {
    fn deliver(
        &self,
        process: &mut Process,
        id: DocumentId,
        doc: Option<&mut Document>,
        budget: usize,
        now: Instant,
    ) -> Delivery {
        let Some(&(base, _)) = process.followed.get(&id).and_then(|f| f.sent.back()) else {
            return Delivery::Accepted(0);
        };
        let revision = self.revision;
        if base >= revision {
            return Delivery::Accepted(0);
        }
        let bytes = self.bytes;
        if bytes > budget {
            return Delivery::Defer;
        }
        let changes = match &self.changes {
            DocumentChanges::Full(text) => DocumentChanges::Full(text.clone()),
            DocumentChanges::Incremental(items) => DocumentChanges::Incremental(items.clone()),
        };
        if !process.enqueue(bytes + 256, now, move || {
            changed(id, revision, false, base, changes, false)
        }) {
            return Delivery::Full;
        }
        if let Some(doc) = doc {
            // 新版本的增量以旧文本为起点，下次按完整版本同步。
            doc.drain_plugin_changes(process.generation);
            if let Some(followed) = process.followed.get_mut(&id) {
                followed.refresh = Refresh::Queued;
            }
        }
        record(process.followed.get_mut(&id), (revision, self.lines));
        Delivery::Accepted(bytes)
    }
}

fn eligible(doc: &Document) -> bool {
    text_document(doc)
        && doc.shows_text()
        && doc
            .text()
            .rope()
            .is_some_and(|r| r.len_bytes() <= PLUGIN_TEXT_LIMIT)
}

impl CodeProcesses {
    fn sync_document(
        &mut self,
        plugin: &str,
        mut doc: Option<&mut Document>,
        work: &Pending,
        (wanted, folder): (bool, Option<PathBuf>),
        budget: usize,
        now: Instant,
    ) -> Delivery {
        let Some(process) = self.running.get_mut(plugin).filter(|p| p.running()) else {
            return Delivery::Accepted(0);
        };
        let id = work.id;
        let link = process.generation;
        if let Some(previous) = process.followed.get(&id)
            && (!wanted
                || doc.as_ref().is_none_or(|d| {
                    previous.language != d.highlighter.language().id
                        || previous.path != d.path
                        || !d.plugin_attached(link)
                }))
        {
            if !process.enqueue(128, now, move || closed(id)) {
                return Delivery::Full;
            }
            if let Some(doc) = &mut doc {
                doc.detach_plugin(link);
            }
            process.followed.remove(&id);
            forget_colors(&mut self.colors, id, plugin);
            forget_line_marks(&mut self.line_marks, id, plugin);
            forget_notes(&mut self.notes, id, plugin);
        }
        let Some(doc) = doc.filter(|_| wanted) else {
            return Delivery::Accepted(0);
        };
        let Some(text) = doc.text().rope() else {
            return Delivery::Accepted(0);
        };
        let revision = doc.revision;
        let sent = (revision, text.len_lines());
        let Some(&(base, _)) = process
            .followed
            .get(&id)
            .and_then(|followed| followed.sent.back())
        else {
            let bytes = text.len_bytes();
            if bytes > budget {
                return Delivery::Defer;
            }
            let mut fields = describe(doc);
            let snapshot = text.clone();
            if !process.enqueue(bytes + 1024, now, move || {
                fields.insert("text".into(), Json::String(snapshot.to_string()));
                messages::notification("winc/documentOpened", Json::Object(fields))
            }) {
                return Delivery::Full;
            }
            doc.follow_plugin(link, &process.owner);
            forget_colors(&mut self.colors, id, plugin);
            forget_line_marks(&mut self.line_marks, id, plugin);
            forget_notes(&mut self.notes, id, plugin);
            process.followed.insert(
                id,
                Followed {
                    language: doc.highlighter.language().id,
                    path: doc.path.clone(),
                    folder,
                    stamp: doc.disk_stamp(),
                    source: work.check.as_deref().and_then(scope::Check::identity),
                    sent: VecDeque::from([sent]),
                    marked: None,
                    annotated: None,
                    refresh: Refresh::Current,
                },
            );
            return Delivery::Accepted(bytes);
        };
        if let Some(followed) = process.followed.get_mut(&id)
            && work.check.is_some()
        {
            followed.folder = folder;
            followed.stamp = doc.disk_stamp();
            followed.source = work.check.as_deref().and_then(scope::Check::identity);
        }
        let refresh = process
            .followed
            .get(&id)
            .is_some_and(|f| f.refresh == Refresh::Queued);
        let changes = if refresh {
            DocumentChanges::Full(text.clone())
        } else if let Some(changes) = doc.plugin_changes(link) {
            changes
        } else if base != revision {
            DocumentChanges::Full(text.clone())
        } else {
            return Delivery::Accepted(0);
        };
        let bytes = match &changes {
            DocumentChanges::Full(text) => text.len_bytes(),
            DocumentChanges::Incremental(items) => delta_bytes(items),
        };
        let (changes, bytes) = if bytes > BYTES {
            (DocumentChanges::Full(text.clone()), text.len_bytes())
        } else {
            (changes, bytes)
        };
        if bytes > budget {
            return Delivery::Defer;
        }
        let modified = doc.is_dirty();
        if !process.enqueue(bytes + 256, now, move || {
            changed(
                id,
                revision,
                modified,
                base,
                changes,
                refresh && base == revision,
            )
        }) {
            return Delivery::Full;
        }
        doc.drain_plugin_changes(link);
        if refresh && let Some(f) = process.followed.get_mut(&id) {
            f.refresh = Refresh::Current;
            f.sent.clear();
        }
        record(process.followed.get_mut(&id), sent);
        Delivery::Accepted(bytes)
    }
}

/// 记下发给进程的版本及其行数 `sent`，只保留最近 [`SENT_REVISIONS`] 个。
fn record(followed: Option<&mut Followed>, sent: (u64, usize)) {
    if let Some(Followed {
        sent: revisions, ..
    }) = followed
    {
        if revisions.len() == SENT_REVISIONS {
            revisions.pop_front();
        }
        revisions.push_back(sent);
    }
}

/// `winc/documentClosed` 通知。
fn closed(id: DocumentId) -> String {
    let params = Json::object([("document", Json::Number(id.0 as f64))]);
    messages::notification("winc/documentClosed", params)
}

/// 文档 `id` 的 `winc/documentChanged` 通知，增量携带起始版本。
fn changed(
    id: DocumentId,
    revision: u64,
    modified: bool,
    base: u64,
    changes: DocumentChanges,
    refresh: bool,
) -> String {
    let incremental = matches!(changes, DocumentChanges::Incremental(_));
    let field = match changes {
        DocumentChanges::Full(text) => ("text", Json::String(text.to_string())),
        DocumentChanges::Incremental(changes) => (
            "changes",
            Json::Array(changes.into_iter().map(change).collect()),
        ),
    };
    let mut params = Json::object([
        ("document", Json::Number(id.0 as f64)),
        ("revision", Json::Number(revision as f64)),
        ("modified", Json::Bool(modified)),
        field,
    ]);
    if incremental && let Json::Object(fields) = &mut params {
        fields.insert("baseRevision".into(), Json::Number(base as f64));
    }
    if refresh && let Json::Object(fields) = &mut params {
        fields.insert("refresh".into(), Json::Bool(true));
    }
    messages::notification("winc/documentChanged", params)
}

/// 一处改动：改动之前文本中的起止位置（行号和列号从 1 起，列按字符计）和新的文字。
fn change(change: Change) -> Json {
    let point = |at: winc_lsp::Position| {
        Json::object([
            ("line", Json::Number((at.line + 1) as f64)),
            ("column", Json::Number((at.character + 1) as f64)),
        ])
    };
    Json::object([
        ("start", point(change.range.start)),
        ("end", point(change.range.end)),
        ("text", Json::String(change.text)),
    ])
}
