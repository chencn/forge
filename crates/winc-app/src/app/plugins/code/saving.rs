//! 文件页面的修改版本、保存和放弃修改。各标签独立等待应答。

mod staged;
use std::sync::atomic::{AtomicBool, Ordering};

use super::messages::{Inbound, MAX_INTEGER, Reason, integer};
use super::*;
use crate::app::plugins::pages::{DiskVersion, Editing, MAX_CONTROLS};
use crate::app::{CloseRequest, SavePrompt};

/// 应答成功后继续执行的步骤。
#[derive(Debug)]
enum After {
    Done,
    Save(SavePrompt),
    Discard(Discard),
}

/// 只放弃选择时已确认的版本，整批共用一个截止时间。
#[derive(Debug)]
struct Discard {
    remaining: usize,
    prompt: SavePrompt,
    until: Instant,
}

/// 同一窗口同时等待的页面数上限。
pub(super) const MAX_REQUESTS: usize = 8;
pub(super) const MAX_CHECKPOINT: usize = 64 << 10;

pub(super) type DeferredClose = (CloseRequest, Vec<(DocumentId, (u64, u64))>);

/// 请求随进程释放。标签、路径和版本必须仍与发出请求时一致。
#[derive(Debug)]
pub(super) struct Pending {
    /// 接收请求的插件标识。
    pub(super) plugin: String,
    id: u64,
    pub(super) tab: DocumentId,
    file: PathBuf,
    to: Option<PathBuf>,
    version: u64,
    local_revision: u64,
    started: Instant,
    cancelled: bool,
    /// 保存期间内容又有修改，并再次要求保存：这一次确认后接着保存。
    again: bool,
    close_if_deleted: bool,
    pub(super) until: Instant,
    after: After,
    pub(super) deferred: Vec<DeferredClose>,
    disk: DiskVersion,
    stage: Option<Box<staged::Output>>,
    token: Option<String>,
    /// 发出请求时有效的工作区和目标连接。
    pub(super) receipt: workspace::Receipt,
    /// 仅请求持有强引用，请求结束时工作线程失去写入资格。
    written: Arc<AtomicBool>,
}

impl Pending {
    /// 失效应答以及工作线程已经取得的写入资格。
    pub(super) fn cancel(&mut self, now: Instant) {
        self.until = now;
        self.cancelled = true;
        self.written = Arc::new(AtomicBool::new(false));
    }

    /// 尚在等待附件的本地输入还未分配协议版本，两者都没有变化才可确认保存。
    fn current(&self, app: &App) -> bool {
        app.plugin_page_file(self.tab) == Some(&self.file)
            && app
                .editor
                .document(self.tab)
                .is_some_and(|doc| app.close_revision(doc) == (self.version, self.local_revision))
    }

    /// 放弃操作不占用保存目标。
    pub(super) fn destination(&self) -> Option<&Path> {
        self.token
            .as_ref()
            .map(|_| self.to.as_deref().unwrap_or(&self.file))
    }

    /// 保存标识、所属进程、文件和有效期必须同时匹配。
    pub(super) fn writer(
        &self,
        plugin: &str,
        token: &str,
        path: &Path,
        received: Instant,
    ) -> Option<(DiskVersion, std::sync::Weak<AtomicBool>, Instant)> {
        if self.stage.is_some()
            || self.plugin != plugin
            || self.token.as_deref() != Some(token)
            || self.destination() != Some(path)
            || self.started > received
            || Instant::now() >= self.until
        {
            return None;
        }
        self.written.store(false, Ordering::Release);
        Some((self.disk.clone(), Arc::downgrade(&self.written), self.until))
    }
}

/// 只有指定标签的文件页面可以参与保存。
///
/// # Errors
///
/// 页面、标签、修改状态或版本无效时返回参数错误。
pub(super) fn set_dirty(params: &Json) -> Result<Inbound, Reason> {
    let bad = |field| Reason::BadParams {
        method: "winc/setDirty",
        field,
    };
    let number = |field| integer(params.get(field), 0.0, MAX_INTEGER).ok_or_else(|| bad(field));
    let edits = params.get("edits").map(|list| {
        let items = list
            .as_array()
            .filter(|items| items.len() <= MAX_CONTROLS)?;
        items
            .iter()
            .map(|item| {
                item.as_str()
                    .filter(|id| messages::valid_id(id))
                    .map(str::to_owned)
            })
            .collect::<Option<_>>()
            .map(Arc::new)
    });
    Ok(Inbound::Dirty {
        checkpoint: params
            .get("checkpoint")
            .map(|text| {
                text.as_str()
                    .filter(|s| s.len() <= MAX_CHECKPOINT)
                    .map(Arc::from)
                    .ok_or_else(|| bad("checkpoint"))
            })
            .transpose()?,
        edits: match edits {
            Some(ids) => Some(ids.ok_or_else(|| bad("edits"))?),
            None => None,
        },
        page: params
            .get("page")
            .and_then(Json::as_str)
            .ok_or_else(|| bad("page"))?
            .to_owned(),
        tab: number("tab")?,
        dirty: params
            .get("dirty")
            .and_then(Json::as_bool)
            .ok_or_else(|| bad("dirty"))?,
        version: params
            .get("version")
            .map(|_| number("version"))
            .transpose()?,
    })
}

/// 确认开始时已收到的消息和已受理的页面文件操作，均只属于本次运行。
#[derive(Debug)]
pub(crate) struct PageLimit {
    pub(in crate::app) plugin: String,
    generation: u64,
    messages: u64,
    files: u64,
}

/// 合并已确认放弃的文档及其版本，重复文档保留较后一次确认的版本。
fn merge_discarded(into: &mut Vec<(DocumentId, (u64, u64))>, from: &[(DocumentId, (u64, u64))]) {
    for &(id, rev) in from {
        match into.iter_mut().find(|(doc, _)| *doc == id) {
            Some((_, slot)) => *slot = rev,
            None => into.push((id, rev)),
        }
    }
}

/// 把被保存阻塞的关闭请求并入等待队列：同窗格的标签合并，跨窗格的标签各自保留，退出请求升级并保留已确认放弃的版本。
fn push_deferred(
    deferred: &mut Vec<DeferredClose>,
    request: &CloseRequest,
    discarded: &[(DocumentId, (u64, u64))],
) {
    if let Some((_, prev_discarded)) = deferred
        .iter_mut()
        .find(|(req, _)| *req == CloseRequest::Quit)
    {
        merge_discarded(prev_discarded, discarded);
        return;
    }
    if *request == CloseRequest::Quit {
        let mut combined = Vec::new();
        for (_, prev_discarded) in deferred.drain(..) {
            merge_discarded(&mut combined, &prev_discarded);
        }
        merge_discarded(&mut combined, discarded);
        deferred.push((CloseRequest::Quit, combined));
        return;
    }
    if let CloseRequest::Tabs(pane, ids) = request {
        if let Some((CloseRequest::Tabs(_, prev_ids), prev_discarded)) = deferred
            .iter_mut()
            .find(|(req, _)| matches!(req, CloseRequest::Tabs(p, _) if p == pane))
        {
            for &tab in ids {
                if !prev_ids.contains(&tab) {
                    prev_ids.push(tab);
                }
            }
            merge_discarded(prev_discarded, discarded);
            return;
        }
        let mut own = Vec::new();
        merge_discarded(&mut own, discarded);
        deferred.push((request.clone(), own));
        return;
    }
    if let Some((prev_req, prev_discarded)) = deferred
        .iter_mut()
        .find(|(req, _)| !matches!(req, CloseRequest::Tabs(..)))
    {
        *prev_req = request.clone();
        merge_discarded(prev_discarded, discarded);
        return;
    }
    let mut own = Vec::new();
    merge_discarded(&mut own, discarded);
    deferred.push((request.clone(), own));
}

impl App {
    pub(in crate::app) fn page_messages_pending(&self, doc: DocumentId) -> bool {
        let Some(page) = self
            .plugin_page(doc)
            .filter(|p| p.file.is_some() && !p.detached())
        else {
            return false;
        };
        self.plugins
            .as_ref()
            .and_then(|p| p.code.running.get(&page.plugin))
            .is_some_and(|p| {
                p.receiving() && (p.has_unread() || p.files.limit(|id| id == doc) != 0)
            })
    }

    /// 只等待本轮确认前已入队的协议消息和文件操作，后续输出不延长等待。
    pub(crate) fn page_inbox(&self, request: &CloseRequest) -> Vec<PageLimit> {
        let owners = if let CloseRequest::Tabs(pane, ids) = request {
            let owners: std::collections::HashSet<_> = ids
                .iter()
                .filter_map(|&id| {
                    let page = self.plugin_page(id)?;
                    (page.file.is_some()
                        && !page.detached()
                        && !Self::tab_survives(&self.editor, *pane, id))
                    .then_some(page.plugin.as_str())
                })
                .collect();
            Some(owners)
        } else {
            None
        };
        self.plugins
            .iter()
            .flat_map(|p| &p.code.running)
            .filter_map(|(id, process)| {
                let messages = if owners.as_ref().is_none_or(|set| set.contains(id.as_str())) {
                    process.peer.as_ref().map_or(0, Peer::received)
                } else {
                    0
                };
                let files = process.files.limit(|doc| match request {
                    CloseRequest::Tabs(pane, ids) => {
                        ids.contains(&doc) && !Self::tab_survives(&self.editor, *pane, doc)
                    }
                    _ => true,
                });
                (process.receiving() && (process.read < messages || files != 0)).then(|| {
                    PageLimit {
                        plugin: id.clone(),
                        generation: process.generation,
                        messages,
                        files,
                    }
                })
            })
            .collect()
    }

    /// 已退出的进程不再占用关闭流程，新进程不继承旧进程的序号。
    pub(crate) fn page_inbox_pending(&self, limits: &[PageLimit]) -> bool {
        limits.iter().any(|limit| {
            self.plugins
                .as_ref()
                .and_then(|p| p.code.running.get(&limit.plugin))
                .is_some_and(|p| {
                    p.generation == limit.generation
                        && p.receiving()
                        && (p.read < limit.messages || p.files.waiting(limit.files))
                })
        })
    }

    /// 文件任务只属于原进程。失效时仍保存其他插件和普通文档。
    pub(in crate::app) fn page_inputs_current(
        &self,
        doc: DocumentId,
        limits: &[PageLimit],
    ) -> bool {
        let Some(page) = self.plugin_page(doc) else {
            return true;
        };
        limits
            .iter()
            .filter(|limit| limit.plugin == page.plugin)
            .all(|limit| {
                self.plugins
                    .as_ref()
                    .and_then(|p| p.code.running.get(&limit.plugin))
                    .is_some_and(|p| p.generation == limit.generation && p.running())
            })
    }

    /// 保存前只等待涉及的标签，检查修改状态时要计入回退为文字的粘贴。
    pub(in crate::app) fn pending_file_inputs(&self, ids: &[DocumentId]) -> Vec<PageLimit> {
        self.plugins
            .iter()
            .flat_map(|p| &p.code.running)
            .filter_map(|(id, process)| {
                let files = process.files.limit(|doc| ids.contains(&doc));
                (files != 0 && process.running()).then(|| PageLimit {
                    plugin: id.clone(),
                    generation: process.generation,
                    messages: 0,
                    files,
                })
            })
            .collect()
    }

    /// 文件页面已启用保存。
    pub(in crate::app) fn editable_page(&self, id: DocumentId) -> bool {
        self.plugin_page(id)
            .is_some_and(|page| !matches!(page.editing, Editing::Inactive))
    }

    /// 本地编辑立即阻止预览替换和无提示退出，发送合并后的事件时才分配版本。
    pub(in crate::app::plugins) fn page_modified(
        &mut self,
        id: DocumentId,
    ) -> Option<&mut winc_editor::Document> {
        self.plugin_page_mut(id)?.fields_dirty = true;
        self.mark_page_unsaved(id)
    }

    /// 批注与持久化控件共用文件写入保护。
    pub(in crate::app::plugins) fn mark_page_unsaved(
        &mut self,
        id: DocumentId,
    ) -> Option<&mut winc_editor::Document> {
        let active = self.editor.active().is_some_and(|doc| doc.id == id);
        let dirty = if active {
            self.editor.active()?.is_dirty()
        } else {
            self.editor.document(id)?.is_dirty()
        };
        if !dirty
            && let Some(plugins) = self.plugins.as_ref()
            && let Some(file) = plugins.pages.get(id).and_then(|p| p.file.as_deref())
        {
            plugins.code.writes.changed(file);
        }
        self.forget_preview_tab(id);
        let doc = if active {
            self.editor.active_mut()?
        } else {
            self.editor.document_mut(id)?
        };
        doc.history.mark_unsaved();
        Some(doc)
    }

    /// 在发送修改事件之前为对应标签分配版本。
    pub(super) fn next_page_version(&mut self, id: DocumentId) -> Option<u64> {
        let doc = self.page_modified(id)?;
        doc.revision += 1;
        Some(doc.revision)
    }

    /// 只接受文件页面所属进程报告的当前版本或更新版本。
    pub(super) fn page_dirty(
        &mut self,
        plugin: &str,
        page: &str,
        id: DocumentId,
        dirty: bool,
        (version, checkpoint): (Option<u64>, Option<Arc<str>>),
        edits: Option<Arc<std::collections::HashSet<String>>>,
    ) {
        if !dirty && self.discarding_document(id) {
            return;
        }
        let Some(plugins) = self.plugins.as_mut() else {
            return;
        };
        let Some(open) = plugins
            .pages
            .get_mut(id)
            .filter(|p| p.plugin == plugin && p.page == page && p.file.is_some() && !p.detached())
        else {
            return;
        };
        if let Some(c) = plugins.code.staged.get(&id)
            && c.ready()
        {
            c.release()
        }
        let Some(doc) = self.editor.document_mut(id) else {
            return;
        };
        if version.is_some_and(|v| v < doc.revision) {
            return;
        }
        let pending = plugins.code.saving.iter().find(|p| p.tab == id);
        let barrier = plugins.code.views.as_ref().and_then(|v| v.barrier(id));
        if !dirty && let Some(request) = pending {
            if let Some(v) = version
                && let Some(b) = barrier
                && b.version < v
                && open.fields_dirty
                && let Some(views) = plugins.code.views.as_mut()
            {
                views.reported(id, true, Some(v));
            }
            if let Some(v) = version
                && request.stage.is_some()
                && barrier.is_none()
            {
                doc.revision = v
            }
            return;
        }
        if plugins
            .code
            .views
            .as_mut()
            .is_some_and(|v| !v.reported(id, dirty, version))
        {
            return;
        }
        if !dirty
            && plugins.code.running.get(plugin).is_some_and(|p| {
                p.files.has_edits(open)
                    || p.phase == Phase::Draining
                        && open
                            .inputs
                            .iter()
                            .filter_map(|s| s.active())
                            .any(|f| f.local && open.editing.persists(&f.id, true))
            })
        {
            return;
        }
        if edits.is_some() || matches!(open.editing, Editing::Inactive) {
            open.editing = Editing::Active(edits);
        }
        if dirty {
            if checkpoint.is_some() || barrier.is_none() {
                open.fields_dirty = true;
            }
            if !doc.is_dirty()
                && let Some(file) = &open.file
            {
                plugins.code.writes.changed(file);
            }
            if checkpoint.is_some() {
                open.checkpoint = checkpoint;
            }
            doc.revision = version.unwrap_or(doc.revision + 1);
            doc.history.mark_unsaved();
            self.forget_preview_tab(id);
        } else if pending.is_none() && (version.is_some() || doc.revision == 0) {
            if let Some(v) = version {
                doc.revision = v
            }
            open.fields_dirty = false;
            open.checkpoint = None;
            for input in open.active_inputs() {
                input.local = false;
            }
            doc.history.mark_saved();
        }
        self.request_redraw();
    }

    /// 正在接收输入法组字的页面。
    pub(in crate::app::plugins) fn composing_page(&self) -> Option<DocumentId> {
        self.awaiting_page_commit()
    }

    /// 可编辑页面尚有未提交的组字。
    pub(in crate::app) fn page_composing(&self) -> bool {
        self.composing_page()
            .is_some_and(|id| self.editable_page(id))
    }

    /// 只发送已提交的输入，涉及组字所在标签的操作等输入法结束后再执行。
    pub(in crate::app) fn prepare_page_save(
        &mut self,
        affects: impl Fn(DocumentId) -> bool,
    ) -> bool {
        if self.plugins.is_none() {
            return true;
        }
        self.flush_page_inputs();
        if self
            .composing_page()
            .is_some_and(|id| self.editable_page(id) && affects(id))
        {
            self.notify(NoticeKind::Error, t!("plugin-page-composing"));
            return false;
        }
        self.finish_ink_inputs(affects)
    }

    /// 同一批次内等待放弃的文档不参与自动保存。
    pub(in crate::app) fn discarding_document(&self, id: DocumentId) -> bool {
        let Some(plugins) = &self.plugins else {
            return false;
        };
        self.awaiting_discard(id)
            || plugins.code.saving.iter().any(|pending| {
                pending
                    .deferred
                    .iter()
                    .any(|(_, discarded)| discarded.iter().any(|d| d.0 == id))
                    || matches!(&pending.after, After::Discard(batch)
                    if batch.prompt.dirty.iter().any(|d| d.0 == id))
                    || matches!(&pending.after, After::Save(prompt)
                    if prompt.confirmed.iter().any(|d| d.0 == id))
            })
    }

    /// 标签是否正在等待保存或放弃应答。
    pub(in crate::app) fn page_request_pending(&self, id: DocumentId) -> bool {
        self.plugins
            .as_ref()
            .is_some_and(|p| p.code.saving.iter().any(|req| req.tab == id))
    }

    /// 页面请求是否正在进行，指定退出时只检查退出请求。
    pub(in crate::app) fn page_saving(&self, quitting: bool) -> bool {
        self.plugins.as_ref().is_some_and(|plugins| {
            plugins.code.saving.iter().any(|p| {
                !quitting
                    || p.deferred.iter().any(|(req, _)| *req == CloseRequest::Quit)
                    || match &p.after {
                        After::Save(prompt) => prompt.request == Some(CloseRequest::Quit),
                        After::Discard(batch) => batch.prompt.request == Some(CloseRequest::Quit),
                        After::Done => false,
                    }
            })
        })
    }

    /// 保存进行中时保留整次关闭请求；已保存的标签也要随同一决定复核。
    /// 还有页面保存占用本次关闭涉及的标签时，先不要消费关闭决定。
    pub(in crate::app) fn close_saving_blocked(&self, request: &CloseRequest) -> bool {
        let Some(plugins) = self.plugins.as_ref() else {
            return false;
        };
        let saving = &plugins.code.saving;
        match request {
            CloseRequest::Tabs(pane, ids) => saving.iter().any(|pending| {
                ids.contains(&pending.tab) && !Self::tab_survives(&self.editor, *pane, pending.tab)
            }),
            _ => !saving.is_empty(),
        }
    }

    pub(in crate::app) fn defer_page_close(
        &mut self,
        request: &CloseRequest,
        discarded: &[(DocumentId, (u64, u64))],
    ) -> bool {
        let Some(plugins) = self.plugins.as_mut() else {
            return false;
        };
        let saving = &mut plugins.code.saving;
        if let CloseRequest::Tabs(pane, ids) = request {
            let mut deferred = false;
            for pending in saving.iter_mut().filter(|pending| {
                ids.contains(&pending.tab) && !Self::tab_survives(&self.editor, *pane, pending.tab)
            }) {
                deferred = true;
                push_deferred(&mut pending.deferred, request, discarded);
            }
            return deferred;
        }
        let Some(pending) = saving.first_mut() else {
            return false;
        };
        push_deferred(&mut pending.deferred, request, discarded);
        true
    }

    /// 源或目的路径移动或删除后，保存不能继续向旧位置发布。
    pub(in crate::app::plugins) fn cancel_saves_under(&mut self, paths: &[PathBuf], deleted: bool) {
        let Some(plugins) = &mut self.plugins else {
            return;
        };
        let now = Instant::now();
        for pending in &mut plugins.code.saving {
            if pending.destination().is_some_and(|to| {
                paths
                    .iter()
                    .any(|from| pending.file.starts_with(from) || to.starts_with(from))
            }) {
                pending.cancel(now);
                if deleted && paths.iter().any(|path| pending.file.starts_with(path)) {
                    pending.close_if_deleted = true;
                }
            }
        }
    }

    fn abandon_save_prompt(prompt: Option<&SavePrompt>) {
        if prompt.is_some_and(|p| matches!(p.request, Some(CloseRequest::Quit))) {
            crate::app::lifecycle::closing::quit_abandoned();
        }
    }

    /// 保存文件页面，另存为时把目标位置一并发给插件。
    pub(in crate::app) fn save_page(
        &mut self,
        tab: DocumentId,
        to: Option<PathBuf>,
        then: Option<SavePrompt>,
    ) {
        if self.plugin_page(tab).is_some_and(|page| page.recoverable()) {
            Self::abandon_save_prompt(then.as_ref());
            self.notify_optional(
                NoticeKind::Warning,
                t!("plugin-page-recovery"),
                None,
                Some(NoticeAction::RecoverPage(tab)),
            );
            return;
        }
        let limits = self.pending_file_inputs(&[tab]);
        if !limits.is_empty() {
            self.defer_input_save(tab, limits, move |app| app.save_ready_page(tab, to, then));
            return;
        }
        self.save_ready_page(tab, to, then);
    }

    fn save_ready_page(&mut self, tab: DocumentId, to: Option<PathBuf>, then: Option<SavePrompt>) {
        if !self.prepare_page_save(|id| id == tab) {
            Self::abandon_save_prompt(then.as_ref());
            return;
        }
        let to = to.map(|path| self.editor.document_path(&path));
        // 全部保存和单页保存可能在同一批文件处理完成后同时恢复。
        if then.is_none()
            && self.plugins.as_ref().is_some_and(|plugins| {
                plugins.code.saving.iter().any(|pending| {
                    pending.tab == tab
                        && pending.token.is_some()
                        && pending.to == to
                        && pending.current(self)
                })
            })
        {
            return;
        }
        if then.is_none()
            && to.is_none()
            && let Some(plugins) = &mut self.plugins
            && let Some(pending) = (plugins.code.saving.iter_mut())
                .find(|p| p.tab == tab && p.token.is_some() && p.to.is_none() && !p.cancelled)
        {
            pending.again = true;
            return;
        }
        if self.page_request_pending(tab)
            && let Some(prompt) = then
        {
            self.resume_close_after_save(prompt);
            return;
        }
        let quit = then
            .as_ref()
            .is_some_and(|p| matches!(p.request, Some(CloseRequest::Quit)));
        if self
            .begin_page_request(tab, to, then.map_or(After::Done, After::Save))
            .is_some()
        {
            if quit {
                crate::app::lifecycle::closing::quit_abandoned();
            }
            self.notify(NoticeKind::Error, t!("plugin-page-save-failed"));
        }
    }

    /// 放弃只需本地确认，进程可以在短暂的等待期内恢复自己的状态。
    pub(in crate::app) fn discard_pages(&mut self, mut prompt: SavePrompt) {
        let remaining = prompt.dirty.len();
        prompt.dirty.append(&mut prompt.confirmed);
        self.continue_discard(Discard {
            remaining,
            prompt,
            until: Instant::now() + Duration::from_secs(2),
        });
    }

    fn continue_discard(&mut self, mut batch: Discard) {
        while batch.remaining > 0 && Instant::now() < batch.until {
            batch.remaining -= 1;
            let (tab, revision) = batch.prompt.dirty[batch.remaining];
            if self.composing_page() == Some(tab)
                || matches!(&batch.prompt.request, Some(CloseRequest::Tabs(pane, _))
                    if Self::tab_survives(&self.editor, *pane, tab))
            {
                batch.prompt.dirty.swap_remove(batch.remaining);
                continue;
            }
            if !self.editable_page(tab)
                || self
                    .editor
                    .document(tab)
                    .is_none_or(|doc| !doc.is_dirty() || revision != self.close_revision(doc))
            {
                continue;
            }
            let Some(After::Discard(rest)) =
                self.begin_page_request(tab, None, After::Discard(batch))
            else {
                return;
            };
            batch = rest;
        }
        if let Some(request) = batch.prompt.request {
            self.resume_close_after_discard(request, batch.prompt.dirty);
        }
    }

    /// 无法发送时归还后续步骤。
    fn begin_page_request(
        &mut self,
        tab: DocumentId,
        to: Option<PathBuf>,
        after: After,
    ) -> Option<After> {
        let Some(plugins) = self.plugins.as_mut() else {
            return Some(after);
        };
        if plugins.code.saving.len() >= MAX_REQUESTS
            || plugins.code.saving.iter().any(|p| p.tab == tab)
        {
            return Some(after);
        }
        let Some(open) = plugins
            .pages
            .get(tab)
            .filter(|p| matches!(p.editing, Editing::Active(_)))
        else {
            return Some(after);
        };
        let Some((file, disk)) = open.file.as_ref().zip(open.disk.as_ref()) else {
            return Some(after);
        };
        let Some(doc) = self.editor.document(tab) else {
            return Some(after);
        };
        let barrier = plugins.code.views.as_ref().and_then(|v| v.barrier(tab));
        let saving = !matches!(after, After::Discard(_));
        if barrier.is_some_and(|b| !saving || !b.valid) {
            return Some(after);
        }
        let staged =
            barrier.is_some() || saving && plugins.code.staged.get(&tab).is_some_and(|c| c.ready());
        let Some(process) = plugins
            .code
            .running
            .get_mut(&open.plugin)
            .filter(|p| p.phase == Phase::Running)
        else {
            return Some(after);
        };
        let target = to.as_ref().unwrap_or(file);
        let Ok(receipt) = plugins.code.source.capture().bind(saving.then_some(target)) else {
            return Some(after);
        };
        let mut direct = false;
        if saving {
            if plugins
                .code
                .saving
                .iter()
                .any(|request| request.destination() == Some(target))
            {
                return Some(after);
            }
            let Some(spec) = plugins.active.code.get(&open.plugin) else {
                return Some(after);
            };
            direct = !staged
                && spec.grants.contains(&Permission::AllFiles)
                && disk.try_lock().is_ok_and(|version| version.unread());
        }
        let (path, remote) = place::file_fields(Some(target));
        if path == Json::Null && remote == Json::Null {
            return Some(after);
        }
        let version = doc.revision;
        let mut fields = vec![
            ("page", Json::String(open.page.clone())),
            ("tab", Json::Number(tab.0 as f64)),
            ("path", path),
            ("remote", remote),
            ("version", Json::Number(version as f64)),
        ];
        process.tokens += 1;
        let id = process.tokens;
        let (method, token) = if matches!(after, After::Discard(_)) {
            ("winc/revert", None)
        } else {
            let token = format!("{}:{id}", process.generation);
            fields.push(("saveToken", Json::String(token.clone())));
            ("winc/save", Some(token))
        };
        let body = messages::request(Json::Number(id as f64), method, Json::object(fields));
        let now = Instant::now();
        if !staged && !process.send(body, now) {
            return Some(after);
        }
        if saving {
            plugins.code.writes.changed(target);
        }
        let until = match &after {
            After::Discard(batch) => batch.until,
            _ => now + host::FILE_TIMEOUT,
        };
        // 另存为新目标时不沿用原文件的版本。
        let disk = if to.as_ref().is_some_and(|path| path != file) {
            DiskVersion::default()
        } else {
            disk.clone()
        };
        plugins.code.saving.push(Pending {
            deferred: Vec::new(),
            stage: staged.then(|| Box::new(staged::Output::new(process.generation, barrier))),
            disk,
            token,
            receipt,
            written: Arc::new(AtomicBool::new(direct)),
            plugin: open.plugin.clone(),
            tab,
            id,
            version,
            local_revision: open.local_revision,
            file: file.clone(),
            to,
            after,
            started: now,
            cancelled: false,
            again: false,
            close_if_deleted: false,
            until,
        });
        self.forget_preview_tab(tab);
        self.request_redraw();
        None
    }

    /// 超时的保存保留修改，放弃操作按已确认的版本继续。
    pub(super) fn page_save_tick(&mut self, now: Instant) -> Option<Instant> {
        for _ in 0..MAX_REQUESTS {
            if !self.advance_stages(now) {
                break;
            }
        }
        loop {
            let pending = &mut self.plugins.as_mut()?.code.saving;
            let (at, first) = pending
                .iter()
                .enumerate()
                .filter(|(_, p)| now < p.until || !p.publishing())
                .min_by_key(|(_, p)| p.until)?;
            if now < first.until {
                return Some(first.until);
            }
            let expired = pending.swap_remove(at);
            self.complete_page_request(expired, false, true);
        }
    }

    /// 过期的应答不能清除后来产生的改动或继续关闭。
    pub(super) fn page_reply(&mut self, plugin: &str, id: u64, success: bool, received: Instant) {
        let Some(plugins) = self.plugins.as_mut() else {
            return;
        };
        let pending = &mut plugins.code.saving;
        let Some(at) = pending.iter().position(|p| {
            p.stage.is_none() && p.plugin == plugin && p.id == id && p.started <= received
        }) else {
            return;
        };
        let reply = pending.swap_remove(at);
        let expired = Instant::now() >= reply.until;
        self.complete_page_request(reply, success, expired);
    }

    fn complete_page_request(&mut self, pending: Pending, success: bool, expired: bool) {
        // 发布允许额外的传输时间，但迁移或停止已明确撤回的请求不能再确认。
        let expired = expired || pending.cancelled;
        if let Some(target) = pending.destination()
            && let Some(plugins) = &self.plugins
        {
            plugins.code.writes.changed(target);
        }
        let staged = pending.stage.is_some();
        let written = staged || pending.written.load(Ordering::Acquire);
        self.flush_page_inputs();
        let tab = pending.tab;
        let current = pending.current(self);
        let published = success && !expired && written;
        let confirmed = published
            && pending.receipt.valid()
            && self.plugin_page_file(tab) == Some(pending.file.as_path());
        let current = self.confirm_output(&pending, published) && current;
        drop(pending.written);
        if confirmed
            && let Some(path) = pending.to
            && let Some(doc) = self.editor.document_mut(tab)
            && let Some(plugins) = &mut self.plugins
            && let Some(page) = plugins.pages.get_mut(tab)
        {
            doc.title = Some(winc_editor::display_name(&path).into_owned());
            page.file = Some(path);
            page.disk = Some(pending.disk);
            plugins.pages.index_files();
            self.request_redraw();
        }
        let mut retries: Vec<SavePrompt> = pending
            .deferred
            .into_iter()
            .map(|(request, confirmed)| SavePrompt {
                request: Some(request),
                dirty: Vec::new(),
                confirmed,
            })
            .collect();
        if let After::Discard(batch) = pending.after {
            self.continue_discard(batch);
        } else if confirmed && current {
            if let Some(page) = self.plugin_page_mut(tab) {
                page.fields_dirty = false;
                page.checkpoint = None;
                for input in page.active_inputs() {
                    input.local = false;
                }
            }
            if let Some(doc) = self.editor.document_mut(tab) {
                doc.history.mark_saved();
            }
            self.request_redraw();
            if let After::Save(prompt) = pending.after {
                self.resume_close_after_save(prompt);
            }
        } else {
            if !confirmed {
                self.notify(
                    NoticeKind::Error,
                    pending
                        .stage
                        .as_ref()
                        .and_then(|s| s.failure.as_deref())
                        .unwrap_or(t!("plugin-page-save-failed")),
                );
            }
            if let After::Save(prompt) = pending.after {
                if expired
                    && retries.is_empty()
                    && let Some(request) = prompt.request
                {
                    retries.push(SavePrompt {
                        request: Some(request),
                        dirty: Vec::new(),
                        confirmed: prompt.confirmed,
                    });
                } else {
                    Self::abandon_save_prompt(Some(&prompt));
                }
            }
        }
        let again = pending.again && confirmed && retries.is_empty() && !pending.close_if_deleted;
        for prompt in retries {
            self.resume_close_after_save(prompt);
        }
        if pending.close_if_deleted {
            self.close_deleted_page(tab, pending.file);
        }
        self.resume_page_close();
        if again && self.editor.document(tab).is_some_and(|doc| doc.is_dirty()) {
            self.save_page(tab, None, None);
        }
    }
}
