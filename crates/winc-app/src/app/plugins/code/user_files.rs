//! 用户亲手交给插件的文件：放到页面上的文件和文件选择对话框选中的文件。
//!
//! 这些文件不受清单中文件权限范围的限制，但进程只能读取其中确切的路径，不能写入，也不能读取
//! 同一目录下的其他文件。授权随进程结束而失效。

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};

use super::*;
use crate::app::plugins::page_input::images::Content;
use crate::app::plugins::pages::{PageAction, PluginPage};
use crate::field::DeferredEdit;

/// 一次放下或一次选择最多交给插件的文件数。
pub(in crate::app::plugins) const MAX_PATHS: usize = 32;
/// 一个进程同时持有读取授权的文件数，超过时放弃最早的。
pub(super) const MAX_GRANTED: usize = 256;
/// 一次粘贴最多交给插件的图片文件数。
pub(in crate::app::plugins) const MAX_PASTED: usize = 8;

/// 同时保留的批次数量上限，每批可能含有多张图片。
const MAX_PENDING: usize = 2;
/// 达到上限后不再接收动作，只合并每个输入框的最后一份文字。
const MAX_ACTIONS: usize = 32;

/// 进程可以读取的用户文件。
#[derive(Debug, Default)]
pub(super) struct UserFiles {
    paths: VecDeque<PathBuf>,
    pending: VecDeque<Batch>,
    serial: u64,
}

#[derive(Debug)]
pub(super) struct Batch {
    serial: u64,
    doc: Option<DocumentId>,
    id: String,
    paste: bool,
    position: Option<DeferredEdit>,
    after: Vec<PageEvent>,
    result: Receiver<Content>,
}

impl UserFiles {
    pub(super) fn limit(&self, affects: impl Fn(DocumentId) -> bool) -> u64 {
        self.pending
            .iter()
            .rev()
            .find(|b| b.doc.is_some_and(&affects))
            .map_or(0, |b| b.serial)
    }

    pub(super) fn waiting(&self, through: u64) -> bool {
        self.pending
            .iter()
            .any(|b| b.doc.is_some() && b.serial <= through)
    }

    /// 等待投递的编辑还没有协议版本，旧的保存确认不能清除它们。
    pub(super) fn has_edits(&self, page: &PluginPage) -> bool {
        self.pending.iter().any(|batch| {
            batch.doc == Some(page.doc) && batch.after.iter().any(|event| page.edits(event))
        })
    }

    /// 插件明确替换输入框时，撤销针对旧内容的输入、提交和文字回退。
    pub(super) fn replaced(&mut self, doc: DocumentId, id: &str) {
        for batch in self.pending.iter_mut().filter(|b| b.doc == Some(doc)) {
            if batch.id == id {
                batch.position = None;
            }
            batch.after.retain(|event| {
                !matches!(event,
                PageEvent::Input { id: target, .. } | PageEvent::Submit { id: target, .. }
                | PageEvent::Key { id: target, .. } if target == id)
            });
        }
    }

    /// 只在实际发布时淘汰语义变化的控件，拒绝或推迟的页面更新不影响队列。
    pub(super) fn replacing(
        &mut self,
        page: &PluginPage,
        next: &pages::PageTree,
        removal: Option<&(String, usize, usize, bool)>,
    ) {
        let compatible = |id: &str| {
            page.inputs
                .iter()
                .find(|s| s.id == id)
                .and_then(|s| s.active())
                .is_some_and(|field| field.compatible(next))
        };
        for batch in self.pending.iter_mut().filter(|b| b.doc == Some(page.doc)) {
            if batch.paste && !compatible(&batch.id) {
                batch.id.clear();
                batch.position = None;
            }
            batch.after.retain_mut(|event| match event {
                PageEvent::Change { id, property, value } => {
                    if let Some(r) = removal.filter(|r| *property == "selected" && r.0 == *id) {
                        pages::remap_selection(value, r);
                    }
                    page.keeps_change(next, id, removal.map(|r| r.0.as_str()))
                }
                PageEvent::Submit { id, .. } => compatible(id),
                PageEvent::Key { id, key } => compatible(id)
                    && matches!(next.find(id).map(|n| &n.kind), Some(pages::NodeKind::Input { keys, .. }) if keys.has(key)),
                PageEvent::Input { id, value } if !compatible(id) => {
                    // 普通输入框切换行模式时沿用本地文字，和 sync_fields 同步替换换行符。
                    let Some(pages::NodeKind::Input { multiline, language, .. }) = next.find(id).map(|n| &n.kind) else {
                        return false;
                    };
                    if !value.applies() || language.is_some() || !page.inputs.iter().any(|s| s.id == *id && s.language.is_none()) {
                        return false;
                    }
                    if !multiline {
                        value.make_single_line();
                    }
                    true
                }
                _ => true,
            });
        }
    }

    /// 页面重绘后即使复用标识也不能重放已失效的动作。
    pub(super) fn reconcile(&mut self, page: &mut PluginPage) {
        let doc = page.doc;
        for batch in self.pending.iter_mut().filter(|b| b.doc == Some(doc)) {
            batch.validate(page);
        }
    }

    /// 同一标签上的操作按发生顺序归入最近的附件批次，不能越过之前的提交或点击。
    pub(super) fn defer(&mut self, doc: DocumentId, event: &PageEvent) -> Option<&mut Batch> {
        if !matches!(
            event,
            PageEvent::Click(_)
                | PageEvent::ClickItem { .. }
                | PageEvent::Expand { .. }
                | PageEvent::Change { .. }
                | PageEvent::ViewClick(..)
                | PageEvent::Activate(_)
                | PageEvent::ClickUrl(_)
                | PageEvent::Submit { .. }
                | PageEvent::Key { .. }
                | PageEvent::Input { .. }
        ) {
            return None;
        }
        self.pending
            .iter_mut()
            .rev()
            .find(|batch| batch.doc == Some(doc))
    }

    /// 页面关闭时放弃尚未完成的附件和排队的动作，释放批次槽位，保留此前已冲刷的控件取值改动。
    fn forget_page(&mut self, doc: DocumentId, out: &mut Vec<PageEvent>) {
        let mut i = 0;
        while i < self.pending.len() {
            if self.pending[i].doc == Some(doc) {
                if let Some(batch) = self.pending.remove(i) {
                    for event in batch.after {
                        push_closing_value(out, event);
                    }
                }
            } else {
                i += 1;
            }
        }
    }

    /// 授权读取 `paths` 中的本机普通文件（保存规范化路径），已授权的路径不重复登记。
    pub(super) fn grant(&mut self, paths: &[PathBuf]) -> Vec<String> {
        let mut granted = Vec::with_capacity(paths.len());
        for path in paths {
            let Some(canonical) = canonical_user_file(path) else {
                continue;
            };
            let Some(text) = canonical.to_str().map(str::to_owned) else {
                continue;
            };
            if !self.paths.contains(&canonical) {
                self.paths.push_back(canonical);
            }
            granted.push(text);
        }
        while self.paths.len() > MAX_GRANTED {
            self.paths.pop_front();
        }
        granted
    }

    /// `path` 是否仍是授权过的那个本机普通文件（拒绝事后被替换为符号链接的路径）。
    pub(super) fn allows(&self, path: &Path) -> bool {
        if self.paths.is_empty() {
            return false;
        }
        canonical_user_file(path).is_some_and(|canonical| self.paths.contains(&canonical))
    }
}

impl Batch {
    /// 隐藏或禁用附件目标只取消附件和相关动作，保留仍在页面上的普通输入。
    fn validate(&mut self, page: &mut PluginPage) {
        let invalidated = !self.id.is_empty() && !page.accepts_files(&self.id, self.paste);
        self.after.retain(|event| match event {
            PageEvent::Input { id, .. } => page
                .inputs
                .iter()
                .any(|i| i.id == *id && i.active().is_some()),
            PageEvent::Submit { id, .. } | PageEvent::Key { id, .. } => {
                (!invalidated || *id != self.id)
                    && matches!(page.action_of(id), Some(PageAction::Field))
            }
            PageEvent::Change {
                id,
                property,
                value,
            } => page.accepts_change(id, property, value),
            _ => !invalidated && page.accepts_action(event),
        });
        if invalidated {
            if self.position.is_some()
                && let Some(input) = page.active_inputs().find(|i| i.id == self.id)
            {
                input.field.cancel_deferred_edits();
            }
            self.id.clear();
            self.position = None;
        }
        if self.id.is_empty() && self.after.is_empty() {
            self.doc = None;
        }
    }

    /// 两次动作之间，每个输入框只保留最后一份文字快照。
    pub(super) fn push(&mut self, event: PageEvent) -> bool {
        let is_value = is_value_event(&event);
        if is_value {
            if let Some(old) = self
                .after
                .iter_mut()
                .rev()
                .take_while(|e| is_value_event(e))
                .find(|e| same_value_event(e, &event))
            {
                replace_value_event(old, event);
                return true;
            }
        } else if self.after.len() >= MAX_ACTIONS {
            return false;
        }
        self.after.push(event);
        true
    }
}

fn is_value_event(event: &PageEvent) -> bool {
    matches!(event, PageEvent::Input { .. } | PageEvent::Change { .. })
}

fn same_value_event(a: &PageEvent, b: &PageEvent) -> bool {
    match (a, b) {
        (PageEvent::Input { id, .. }, PageEvent::Input { id: key, .. }) => id == key,
        (
            PageEvent::Change { id, property, .. },
            PageEvent::Change {
                id: key,
                property: name,
                ..
            },
        ) => id == key && property == name,
        _ => false,
    }
}

fn replace_value_event(slot: &mut PageEvent, mut event: PageEvent) {
    if let (
        PageEvent::Input {
            value: previous, ..
        },
        PageEvent::Input { value, .. },
    ) = (&*slot, &mut event)
    {
        value.deferred_only &= previous.deferred_only;
    }
    *slot = event;
}

fn push_closing_value(events: &mut Vec<PageEvent>, event: PageEvent) {
    if !is_value_event(&event) {
        return;
    }
    if let Some(old) = events.iter_mut().find(|e| same_value_event(e, &event)) {
        replace_value_event(old, event);
        return;
    }
    events.push(event);
}

fn canonical_user_file(path: &Path) -> Option<PathBuf> {
    if !path.is_absolute() || winc_backend::is_remote(path) {
        return None;
    }
    if !winc_backend::fs::symlink_metadata(path).is_ok_and(|m| m.kind.is_file()) {
        return None;
    }
    let canonical = winc_config::files::canonicalize(path).ok()?;
    if !canonical.to_str().is_some_and(|text| !text.contains('\0')) {
        return None;
    }
    winc_backend::fs::symlink_metadata(&canonical)
        .is_ok_and(|m| m.kind.is_file())
        .then_some(canonical)
}

/// 一次交互中检查的候选路径上限，包括目录和不可用路径。
pub(in crate::app::plugins) const MAX_CANDIDATES: usize = MAX_PATHS * 4;

/// 在 `paths` 中保留本机的、非符号链接且规范化路径为有效文字的普通文件，至多 [`MAX_PATHS`] 个。
pub(in crate::app::plugins) fn usable(paths: &[PathBuf]) -> Vec<PathBuf> {
    paths
        .iter()
        .filter_map(|path| canonical_user_file(path))
        .take(MAX_PATHS)
        .collect()
}

impl App {
    /// 每次运行只保留少量未交付的批次，退出时随文件记录一起释放。
    pub(in crate::app::plugins) fn prepare_page_files(
        &mut self,
        plugin: String,
        doc: DocumentId,
        id: String,
        paste: bool,
        fallback: Option<&str>,
        work: impl FnOnce() -> Content + Send + 'static,
    ) {
        self.flush_page_inputs();
        let position = fallback.and_then(|text| self.begin_page_paste(doc, &id, text));
        let Some(process) = self
            .plugins
            .as_mut()
            .and_then(|p| p.code.running.get_mut(&plugin))
            .filter(|p| p.running())
        else {
            return;
        };
        let (send, receive) = mpsc::channel();
        process.files.serial += 1;
        process.files.pending.push_back(Batch {
            serial: process.files.serial,
            doc: Some(doc),
            id,
            paste,
            position,
            after: Vec::new(),
            result: receive,
        });
        let proxy = self.link.proxy.clone();
        winc_editor::background::spawn(move || {
            if send.send(work()).is_ok()
                && let Some(proxy) = proxy
            {
                let _ = proxy.send_event(UserEvent::CodePlugin(plugin));
            }
        });
    }

    pub(in crate::app::plugins) fn page_files_full(&self, plugin: &str) -> bool {
        self.plugins
            .as_ref()
            .and_then(|p| p.code.running.get(plugin))
            .is_some_and(|p| p.files.pending.len() >= MAX_PENDING)
    }

    pub(in crate::app::plugins) fn page_files_busy(&mut self, plugin: &str) -> bool {
        let busy = self.page_files_full(plugin);
        if busy {
            self.notify(NoticeKind::Warning, t!("plugin-page-files-busy"));
        }
        busy
    }

    #[cfg(test)]
    pub(in crate::app) fn wait_page_files(&mut self, plugin: &str) {
        let until = Instant::now() + Duration::from_secs(3);
        while self
            .plugins
            .as_ref()
            .and_then(|p| p.code.running.get(plugin))
            .is_some_and(|p| !p.files.pending.is_empty())
        {
            assert!(Instant::now() < until);
            self.code_wake(plugin);
            std::thread::sleep(Duration::from_millis(1));
        }
        self.code_tick(Instant::now());
    }

    /// 后完成的任务不能越过先提交的任务。只有发起操作的进程持有接收端。
    pub(super) fn take_page_files(&mut self, plugin: &str) {
        while let Some(process) = self
            .plugins
            .as_mut()
            .and_then(|p| p.code.running.get_mut(plugin))
            .filter(|p| p.running())
        {
            let Some(next) = process.files.pending.front() else {
                break;
            };
            // 分批发布期间，附件完成也不能让同一批的选择抢在删除判定之前发出。
            if process
                .broadcast
                .as_ref()
                .is_some_and(|b| b.removing_from(next.doc))
                && next.after.iter().any(|event| {
                    matches!(
                        event,
                        PageEvent::Change {
                            property: "selected",
                            ..
                        }
                    )
                })
            {
                break;
            }
            let result = next.result.try_recv();
            if matches!(result, Err(mpsc::TryRecvError::Empty)) {
                break;
            }
            let Some(mut batch) = process.files.pending.pop_front() else {
                break;
            };
            let Some(doc) = batch.doc else {
                continue;
            };
            let Some(page) = self
                .plugin_page_mut(doc)
                .filter(|page| page.plugin == plugin && !page.detached())
            else {
                continue;
            };
            batch.validate(page);
            let name = page.page.clone();
            let deliver =
                |app: &mut App, event| app.deliver_page_event(plugin, &name, Some(doc), event);
            if !batch.id.is_empty()
                && let Ok(content) = result
                && let Some(value) =
                    self.finish_page_files(doc, &batch.id, content, batch.position.take(), deliver)
                && !matches!(batch.after.first(), Some(PageEvent::Input { id, .. }) if id == &batch.id)
            {
                deliver(
                    self,
                    PageEvent::Input {
                        id: batch.id,
                        value,
                    },
                );
            }
            for event in batch.after {
                deliver(self, event);
            }
        }
    }

    /// 页面关闭前取消其尚未完成的附件批次，并合并已排队与尚未发出的控件改动。
    pub(in crate::app::plugins) fn closing_page_events(
        &mut self,
        plugin: &str,
        doc: DocumentId,
    ) -> Vec<PageEvent> {
        let mut events = Vec::new();
        let Some(plugins) = self.plugins.as_mut() else {
            return events;
        };
        if let Some(process) = plugins.code.running.get_mut(plugin) {
            process.files.forget_page(doc, &mut events);
        }
        for event in plugins.pages.closing_events(doc) {
            push_closing_value(&mut events, event);
        }
        events
    }

    /// 授权插件 `plugin` 读取 `paths`，返回这些路径的文字，供发给插件。进程不在运行时不授权。
    pub(in crate::app::plugins) fn code_grant_files(
        &mut self,
        plugin: &str,
        paths: &[PathBuf],
    ) -> Vec<String> {
        let Some(process) = (self.plugins.as_mut()).and_then(|p| p.code.running.get_mut(plugin))
        else {
            return Vec::new();
        };
        process.files.grant(paths)
    }

    /// 插件 `plugin` 是否被用户授权读取 `path`。
    pub(super) fn code_user_file(&self, plugin: &str, path: &Path) -> bool {
        (self.plugins.as_ref())
            .and_then(|p| p.code.running.get(plugin))
            .is_some_and(|process| process.files.allows(path))
    }
}
