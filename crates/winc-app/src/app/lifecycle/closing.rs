//! 关闭标签、切换目录和退出，以及有未保存修改时的「保存」「不保存」「取消」选择；「全部保存」
//! 使用同一条依次保存的流程。

use std::collections::HashSet;
use winc_editor::Document;
use winc_editor::panes::PaneId;
use winc_i18n::t;

use crate::app::git::form::FormKind;
use crate::app::plugins::code::PageLimit;
use crate::app::workspace::ClosedView;
use crate::app::{AlertButton, AlertKey};

use super::*;

/// 要关闭的对象。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CloseRequest {
    /// 指定的几个标签。
    Tabs(PaneId, Vec<DocumentId>),
    /// 退出：关闭所有标签。
    Quit,
    /// 关闭窗口而不退出应用（macOS）：关闭所有标签和目录，隐藏窗口。
    CloseWindow,
    /// 切换到另一个目录：关闭所有标签，再打开该目录。
    Switch(PathBuf),
    /// 关闭目录，回到开始页。指定主机时在关闭完成后断开连接。
    CloseFolder(Option<winc_backend::Target>),
}

/// 提示框上被点击的按钮。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveChoice {
    /// 保存修改后再关闭。
    Save,
    /// 放弃修改并关闭。
    Discard,
    /// 取消，不关闭任何内容。
    Cancel,
    /// 关闭目录时，未命名的文档留在窗口里，不再属于该目录。
    Keep,
}

impl SaveChoice {
    /// 提示框按钮的顺序，下标即按钮序号。
    ///
    /// `NSAlert` 的按钮按序号从右向左排列，因此从右向左依次为：保存（`↩`，默认按钮）、
    /// 取消（`Esc`）、不保存（`⌘D`）、保留为未命名（只在关闭目录时出现）。
    const BUTTONS: [SaveChoice; 4] = [
        SaveChoice::Save,
        SaveChoice::Cancel,
        SaveChoice::Discard,
        SaveChoice::Keep,
    ];

    /// 返回按钮序号 `index` 对应的选择；序号超出范围时视为取消。
    fn from_index(index: usize) -> SaveChoice {
        Self::BUTTONS
            .get(index)
            .copied()
            .unwrap_or(SaveChoice::Cancel)
    }
}

/// 一次依次保存：哪些文档有未保存的修改需要保存，全部保存后要关闭什么。
#[derive(Debug, Clone)]
pub struct SavePrompt {
    /// 全部保存后要执行的关闭请求；「全部保存」只保存、不关闭任何内容时为 `None`。
    pub request: Option<CloseRequest>,
    /// 按保存顺序记录文档和提示时的版本。
    pub dirty: Vec<(DocumentId, (u64, u64))>,
    /// 同一次关闭中已经确认放弃且版本未变的文档。
    pub(in crate::app) confirmed: Vec<(DocumentId, (u64, u64))>,
}

/// 文档是否是有未保存内容的未命名文档。
pub(in crate::app) fn is_unsaved_untitled(doc: &Document) -> bool {
    doc.path.is_none()
        && doc.title.is_none()
        && !doc.terminal
        && doc.reading != Some(winc_editor::Reading::Page)
        && doc.is_dirty()
}

impl App {
    /// 关闭确认同时约束文档版本和本地输入，合并发送不影响确认范围。
    pub(in crate::app) fn close_revision(&self, doc: &Document) -> (u64, u64) {
        (
            doc.revision,
            self.plugin_page(doc.id).map_or(0, |p| p.local_revision),
        )
    }

    /// 逐窗确认后再次核对未备份的修改。
    pub(crate) fn unsaved_on_quit(&self) -> Vec<(DocumentId, (u64, u64))> {
        self.editor
            .documents
            .iter()
            .filter(|d| d.is_dirty() && !self.kept_on_quit(d))
            .map(|d| (d.id, self.close_revision(d)))
            .collect()
    }

    /// 关闭第 `index` 个标签；有未保存的修改时先询问。
    pub(in crate::app) fn close_tab(&mut self, index: usize) {
        if let Some(doc) = self.editor.documents.get(index) {
            let ids = [doc.id];
            if !self.confirm_editor_terminal_tabs(&ids) {
                self.request_close(CloseRequest::Tabs(self.editor.panes.focused, ids.to_vec()));
            }
        }
    }

    /// 一次关闭多个标签：没有修改的直接关闭，有修改的合并为一次询问。
    pub(in crate::app) fn close_tabs(&mut self, ids: Vec<DocumentId>) {
        if ids.is_empty() {
            return;
        }
        if !self.confirm_editor_terminal_tabs(&ids) {
            self.request_close(CloseRequest::Tabs(self.editor.panes.focused, ids));
        }
    }

    /// 直接退出前检查终端、插件进程、未备份文档和仍在编辑或保存的页面。
    pub(crate) fn asks_before_quit(&self) -> bool {
        self.config.confirm_close == Some(true)
            || self.terminal_busy()
            || self.has_code_processes()
            || self.plugins.is_some() && (self.page_saving(false) || self.page_composing())
            || !self.unsaved_on_quit().is_empty()
    }

    /// 处理退出请求：`⌘Q`、程序坞菜单中的「退出」、命令面板中的「退出」。
    ///
    /// 下次启动时恢复会话（设置中关掉了「恢复上次的会话」时除外）。
    pub(crate) fn request_quit(&mut self) {
        if !self.confirm_terminal_quit(CloseRequest::Quit) {
            self.request_close(CloseRequest::Quit);
        }
    }

    /// 重新启动 Winc：要求退出后再次启动（见 [`crate::relaunch`]），之后与退出相同，未保存的
    /// 内容写入备份，启动后恢复。已经下载好更新时一并安装。
    ///
    /// 是明确要求的操作，不经关闭前确认（`confirm_close`）和终端确认（安装更新时终端里的
    /// 程序不能拦住重启）；退出在保存询问中被取消时不再重新启动，也不再安装更新。
    pub(in crate::app) fn restart(&mut self) {
        self.cancel_lsp_rename();
        crate::relaunch::request();
        if matches!(
            *self.link.shared.update_state.borrow(),
            crate::winc::UpdateState::Ready(_)
        ) {
            crate::updates::restart();
            self.request_quit_for_update();
            return;
        }
        self.request_quit();
    }

    /// 处理更新安装触发的退出：跳过关闭前确认和终端确认，未保存的内容仍按退出流程写入备份；
    /// 无法备份时仍显示保存询问，取消保存会取消这次更新重启（见 [`quit_abandoned`]）。
    pub(crate) fn request_quit_for_update(&mut self) {
        self.cancel_lsp_rename();
        self.closing.force_quit = true;
        self.request_close(CloseRequest::Quit);
    }

    /// 处理用户发起的退出：开了关闭前确认（`confirm_close`）时先询问，之后同
    /// [`App::request_quit`]。
    pub(crate) fn ask_quit(&mut self) {
        self.cancel_lsp_rename();
        if !self.ask_before_close(CloseRequest::Quit) {
            self.request_quit();
        }
    }

    /// 处理关闭窗口：标题栏左侧的关闭按钮、`⇧⌘W`，以及没有标签时的 `⌘W`；开了关闭前确认
    /// 时先询问。
    pub(in crate::app) fn request_close_window(&mut self) {
        if self.is_settings_window() {
            self.close_settings();
            return;
        }
        self.cancel_lsp_rename();
        if !self.ask_before_close(CloseRequest::CloseWindow) {
            self.close_window_confirmed();
        }
    }

    /// 开了关闭前确认时弹出确认框并返回真，确认后由 [`UserEvent::CloseConfirmed`] 继续
    /// `request`；没开、窗口已隐藏时返回假。
    fn ask_before_close(&mut self, request: CloseRequest) -> bool {
        if self.closing.confirming.is_some() {
            return true;
        }
        if self.config.confirm_close != Some(true) || self.window.hidden {
            return false;
        }
        let quits =
            request == CloseRequest::Quit || !self.link.shared.others() && self.last_window_quits();
        let (message, button) = if quits {
            (t!("close-confirm-quit"), t!("cmd-quit"))
        } else {
            (t!("close-confirm-window"), t!("cmd-close-window"))
        };
        let buttons = vec![
            AlertButton::new(button),
            AlertButton::cancel(t!("common-cancel")),
        ];
        let done = |i, _| Some(UserEvent::CloseConfirmed(i == 0));
        if self.show_alert(message, "", buttons, None, done) {
            self.closing.confirming = Some(request);
        } else if request == CloseRequest::Quit {
            quit_abandoned();
        }
        true
    }

    /// 关闭前确认的结果：确认时继续退出或关闭窗口。
    pub(in crate::app) fn close_confirmed(&mut self, ok: bool) {
        match self.closing.confirming.take() {
            Some(CloseRequest::Quit) if ok => self.request_quit(),
            Some(CloseRequest::Quit) => quit_abandoned(),
            Some(_) if ok => self.close_window_confirmed(),
            _ => {}
        }
    }

    /// 关闭最后一个窗口是否退出应用：macOS 以外的平台上总是退出，macOS 上按设置
    /// `editor.quitOnLastWindowClose`。
    fn last_window_quits(&self) -> bool {
        !cfg!(target_os = "macos") || self.config.quit_on_last_window_close == Some(true)
    }

    /// 关闭窗口，不再询问是否关闭。
    ///
    /// macOS 上关闭窗口默认不退出应用：关闭目录和所有标签，隐藏窗口，应用留在程序坞中，点击
    /// 图标时窗口带着开始页回来，退出用 ⌘Q；开了 `editor.quitOnLastWindowClose` 时与其他平台
    /// 相同，关闭最后一个窗口就是退出。还有别的窗口时只关闭当前窗口。开着目录的窗口与退出一样不逐个询问，未保存的内容写入备份；没开目录的窗口逐个
    /// 询问。窗口关闭后其中的终端随之结束，有程序在运行时先确认。
    fn close_window_confirmed(&mut self) {
        if self.link.shared.others() || !self.last_window_quits() {
            if !self.confirm_terminal_quit(CloseRequest::CloseWindow) {
                self.request_close(CloseRequest::CloseWindow);
            }
        } else {
            self.request_quit();
        }
    }

    /// 退出还没有结果：正在问要不要保存、在等另存为面板、在为关闭而格式化，或者在问要不要
    /// 结束终端里的程序。
    ///
    /// 应用层据此判断一次 ⌘Q 是还在进行还是被取消了。
    pub(crate) fn closing_pending(&self) -> bool {
        self.page_saving(false)
            || self.close_dialog_pending()
            || !self.closing.saved.is_empty()
            || !self.closing.discarded.is_empty()
    }

    /// 正在进行的关闭步骤（不包括等待插件收件箱）。
    fn close_step_active(&self) -> bool {
        self.closing.prompt.is_some()
            || self.closing.continuation.is_some()
            || self.format.then_close.is_some()
            || self.closing.confirming.is_some()
    }

    /// 是否有排在插件收件箱或对话之后的待恢复关闭步骤。
    pub(in crate::app) fn has_queued_page_closes(&self) -> bool {
        self.closing.waiting.is_some()
            || !self.closing.discarded.is_empty()
            || !self.closing.saved.is_empty()
    }

    /// 询问、另存为与格式化会占用关闭流程中的对话框。
    pub(in crate::app) fn close_dialog_pending(&self) -> bool {
        self.closing.waiting.is_some() || self.close_step_active()
    }

    /// 是否正在为退出询问（要不要保存、要不要结束终端里的程序），而不是为别的关闭。
    pub(crate) fn quit_pending(&self) -> bool {
        let quits = |p: &Option<SavePrompt>| {
            p.as_ref()
                .is_some_and(|p| p.request == Some(CloseRequest::Quit))
        };
        let discarded_quit = self
            .closing
            .discarded
            .iter()
            .any(|w| w.request == CloseRequest::Quit);
        self.page_saving(true)
            || discarded_quit
            || self
                .closing
                .saved
                .iter()
                .any(|p| p.request == Some(CloseRequest::Quit))
            || self
                .closing
                .waiting
                .as_ref()
                .is_some_and(|w| w.request == CloseRequest::Quit)
            || quits(&self.closing.prompt)
            || quits(&self.closing.continuation)
            || quits(&self.format.then_close)
            || self.closing.confirming == Some(CloseRequest::Quit)
    }

    /// 关闭目录（项目名菜单中的「关闭目录」）：先记录它的现场，再关闭所有标签和终端，回到开始页。
    pub(in crate::app) fn close_folder(&mut self) {
        self.request_folder_close(None);
    }

    /// 同 [`Self::close_folder`]，关闭完成后断开到 `disconnect` 的连接，中途取消时保留连接。
    pub(in crate::app) fn request_folder_close(
        &mut self,
        disconnect: Option<winc_backend::Target>,
    ) {
        if self.editor.workspace.is_none() {
            return;
        }
        self.remember_session();
        let request = CloseRequest::CloseFolder(disconnect);
        if !self.confirm_terminal_quit(request.clone()) {
            self.request_close(request);
        }
    }

    /// 处理关闭请求 `request`：没有修改的标签直接关闭，有未保存修改的先询问。
    ///
    /// 退出、关闭目录窗口或切换目录时先备份未保存的内容，已备份的文档不再询问。只关闭标签且
    /// 开了 `editor.closeWithoutSaving` 时不询问，与在提示框中选择「不保存」相同。
    pub(in crate::app) fn request_close(&mut self, request: CloseRequest) {
        if !self.close_dialog_pending() {
            self.closing.keep.clear();
        }
        self.close_checked(request, Vec::new());
    }

    /// 关闭后台窗格的标签时保留其他窗格的副本。
    fn remove_requested(&mut self, pane: PaneId, ids: &[DocumentId]) {
        if pane == self.editor.panes.focused {
            self.remove_tabs(ids);
            return;
        }
        let mut last = Vec::new();
        for &id in ids {
            self.editor.remove_from_pane(pane, id);
            if !self.editor.panes.elsewhere(id) && !self.editor.tabs().iter().any(|d| d.id == id) {
                last.push(id);
            }
        }
        self.remove_tabs(&last);
        self.forget_closed_panes();
    }

    /// 只在移除指定窗格中的标签后仍有副本时跳过保存。
    pub(in crate::app) fn tab_survives(
        editor: &winc_editor::Editor,
        pane: PaneId,
        id: DocumentId,
    ) -> bool {
        let panes = &editor.panes;
        if pane == panes.focused {
            return panes.elsewhere(id);
        }
        editor.tabs().iter().any(|doc| doc.id == id)
            || panes
                .others
                .iter()
                .any(|p| p.id != pane && p.tabs.contains(&id))
    }

    /// 异步应答后重新检查所有文档和备份，只跳过已明确放弃的版本。
    fn close_checked(
        &mut self,
        request: CloseRequest,
        mut discarded: Vec<(DocumentId, (u64, u64))>,
    ) {
        discarded.sort_unstable_by_key(|(id, _)| id.0);
        if self.closing.waiting.is_some() || self.closing.prompt.is_some() {
            let already_quitting = self
                .closing
                .waiting
                .as_ref()
                .is_some_and(|w| matches!(w.request, CloseRequest::Quit))
                || self
                    .closing
                    .prompt
                    .as_ref()
                    .is_some_and(|p| matches!(p.request, Some(CloseRequest::Quit)));
            if matches!(request, CloseRequest::Quit) && !already_quitting {
                quit_abandoned();
            }
            return;
        }
        if self.plugins.is_some() {
            let limits = self.page_inbox(&request);
            if !limits.is_empty() {
                self.closing.waiting = Some(Box::new(Waiting {
                    request,
                    discarded,
                    limits,
                }));
                return;
            }
        }
        self.check_documents(request, discarded);
    }

    /// 等待已收到的消息期间，仍须暂停已确认放弃的文档的自动保存。
    pub(in crate::app) fn awaiting_discard(&self, id: DocumentId) -> bool {
        self.closing
            .waiting
            .iter()
            .map(Box::as_ref)
            .chain(&self.closing.discarded)
            .any(|w| {
                w.discarded
                    .binary_search_by_key(&id.0, |(doc, _)| doc.0)
                    .is_ok()
            })
            || self
                .closing
                .saved
                .iter()
                .any(|prompt| prompt.confirmed.iter().any(|(doc, _)| doc.0 == id.0))
            || self
                .closing
                .prompt
                .as_ref()
                .is_some_and(|prompt| prompt.confirmed.iter().any(|(doc, _)| doc.0 == id.0))
    }

    /// 固定操作开始时的收件位置，后续消息不延长等待。
    pub(in crate::app) fn after_page_messages(
        &mut self,
        plugin: Option<&str>,
        replaced: Option<DocumentId>,
        action: impl FnOnce(&mut App) + Send + 'static,
    ) {
        let mut limits = self.page_inbox(&CloseRequest::Quit);
        limits.retain(|limit| plugin.is_none_or(|id| id == limit.plugin));
        if limits.is_empty() {
            action(self);
            return;
        }
        let target = ActionTarget::Change(plugin.map(str::to_owned), replaced);
        self.defer_page_action(target, limits, action);
    }

    /// 同一目标只保留最后一次请求，保存与替换标签互不覆盖。
    fn defer_page_action(
        &mut self,
        target: ActionTarget,
        limits: Vec<PageLimit>,
        run: impl FnOnce(&mut App) + Send + 'static,
    ) {
        self.closing.actions.retain(|a| a.target != target);
        self.closing.actions.push_back(PageAction {
            target,
            limits,
            run: Box::new(run),
        });
        self.request_redraw();
    }

    pub(in crate::app) fn defer_input_save(
        &mut self,
        tab: DocumentId,
        limits: Vec<PageLimit>,
        run: impl FnOnce(&mut App) + Send + 'static,
    ) {
        self.defer_page_action(ActionTarget::Save(tab), limits, run);
    }

    /// 将保存的后续步骤放回关闭流程，避免抢占其他确认或保存面板。
    pub(in crate::app) fn resume_close_after_save(&mut self, mut prompt: SavePrompt) {
        if !self.closing.quit_requested && !self.window.hidden {
            if prompt.dirty.is_empty()
                && let Some(existing) = self
                    .closing
                    .saved
                    .iter_mut()
                    .find(|p| p.dirty.is_empty() && p.request == prompt.request)
            {
                for (id, rev) in prompt.confirmed {
                    match existing.confirmed.iter_mut().find(|(doc, _)| *doc == id) {
                        Some((_, slot)) => *slot = rev,
                        None => existing.confirmed.push((id, rev)),
                    }
                }
                existing.confirmed.sort_unstable_by_key(|(id, _)| id.0);
            } else {
                prompt.confirmed.sort_unstable_by_key(|(id, _)| id.0);
                self.closing.saved.push_back(prompt);
            }
            self.resume_saved_page_closes();
        }
    }

    /// 接收异步放弃的完成结果，保留用户确认的文档版本和收件水位。
    pub(in crate::app) fn resume_close_after_discard(
        &mut self,
        request: CloseRequest,
        mut discarded: Vec<(DocumentId, (u64, u64))>,
    ) {
        if self.closing.quit_requested || self.window.hidden {
            return;
        }
        discarded.sort_unstable_by_key(|(id, _)| id.0);
        let limits = self.page_inbox(&request);
        self.closing.discarded.push_back(Waiting {
            request,
            discarded,
            limits,
        });
        self.resume_page_close();
    }

    fn save_resume_blocked(&self) -> bool {
        self.close_dialog_pending() || self.close_modal_open()
    }

    fn close_modal_open(&self) -> bool {
        if self.overlays.alert.is_some() {
            return true;
        }
        #[cfg(target_os = "macos")]
        if self
            .window
            .handle
            .as_deref()
            .is_some_and(crate::macos::has_sheet)
        {
            return true;
        }
        false
    }

    fn resume_saved_page_closes(&mut self) {
        if self.closing.saved.is_empty()
            || self.closing.quit_requested
            || self.window.hidden
            || self.save_resume_blocked()
            || self.closing.saved.front().is_some_and(|prompt| {
                prompt
                    .request
                    .as_ref()
                    .is_some_and(|request| self.close_saving_blocked(request))
            })
        {
            return;
        }
        if self.closing.saved.front().is_some_and(|prompt| {
            prompt
                .dirty
                .iter()
                .find(|(id, _)| self.editor.document(*id).is_some_and(|doc| doc.is_dirty()))
                .is_some_and(|(id, _)| self.page_request_pending(*id))
        }) {
            return;
        }
        if let Some(prompt) = self.closing.saved.pop_front() {
            self.save_then_close(prompt);
        }
        if !self.closing.saved.is_empty() {
            self.request_redraw();
        }
    }

    /// 收件箱仍按通常的配额分批处理，到达确认位置后只复核一次。
    pub(in crate::app) fn resume_page_close(&mut self) {
        // 先启动已请求的保存，关闭才能复用正在进行的保存并等待应答。
        if let Some(i) = self.closing.actions.iter().position(|a| {
            !matches!(a.target, ActionTarget::Change(..)) && !self.page_inbox_pending(&a.limits)
        }) && let Some(action) = self.closing.actions.remove(i)
        {
            match action.target {
                ActionTarget::Documents(ids)
                    if ids
                        .iter()
                        .any(|&id| !self.page_inputs_current(id, &action.limits)) =>
                {
                    self.notify(NoticeKind::Error, t!("plugin-page-save-failed"));
                    let current: Vec<_> = ids
                        .iter()
                        .copied()
                        .filter(|&id| self.page_inputs_current(id, &action.limits))
                        .collect();
                    self.save_ready_documents(&current);
                }
                ActionTarget::Save(id) if !self.page_inputs_current(id, &action.limits) => {
                    self.notify(NoticeKind::Error, t!("plugin-page-save-failed"));
                }
                _ => (action.run)(self),
            }
            if !self.closing.actions.is_empty() {
                self.request_redraw();
                return;
            }
        }
        let inbox_ready = self.closing.waiting.as_ref().is_some_and(|waiting| {
            !self.page_inbox_pending(&waiting.limits)
                && !self.close_step_active()
                && !self.close_modal_open()
                && !self.close_saving_blocked(&waiting.request)
        });
        if inbox_ready && let Some(waiting) = self.closing.waiting.take() {
            self.check_documents(waiting.request, waiting.discarded);
        }
        let discard_ready = self.closing.discarded.front().is_some_and(|waiting| {
            !self.page_inbox_pending(&waiting.limits)
                && !self.close_saving_blocked(&waiting.request)
        });
        if !self.save_resume_blocked()
            && discard_ready
            && let Some(waiting) = self.closing.discarded.pop_front()
        {
            self.check_documents(waiting.request, waiting.discarded);
            if !self.closing.discarded.is_empty() {
                self.request_redraw();
            }
        }
        self.resume_saved_page_closes();
        if self.plugins.is_none() {
            self.closing.actions.clear();
            return;
        }
        if let Some(i) = self
            .closing
            .actions
            .iter()
            .position(|next| !self.page_inbox_pending(&next.limits))
            && let Some(next) = self.closing.actions.remove(i)
        {
            (next.run)(self);
            if !self.closing.actions.is_empty() {
                self.request_redraw();
            }
        }
    }

    fn check_documents(
        &mut self,
        mut request: CloseRequest,
        discarded: Vec<(DocumentId, (u64, u64))>,
    ) {
        if let CloseRequest::Tabs(pane, ids) = &mut request
            && (self.editor.panes.is_split() || *pane != self.editor.panes.focused)
        {
            if ids.len() <= 1 {
                if *pane == self.editor.panes.focused {
                    ids.retain(|id| self.editor.tabs().iter().any(|doc| doc.id == *id));
                } else if let Some(other) = self.editor.panes.other(*pane) {
                    ids.retain(|id| other.tabs.contains(id));
                } else {
                    return;
                }
            } else {
                let present: HashSet<_> = if *pane == self.editor.panes.focused {
                    self.editor.tabs().iter().map(|d| d.id).collect()
                } else if let Some(other) = self.editor.panes.other(*pane) {
                    other.tabs.iter().copied().collect()
                } else {
                    return;
                };
                ids.retain(|id| present.contains(id));
            }
        }
        if let Some(prompt) = &mut self.format.then_close {
            if prompt.request.is_none() {
                for (id, rev) in discarded {
                    match prompt.confirmed.iter_mut().find(|(doc, _)| *doc == id) {
                        Some((_, slot)) => *slot = rev,
                        None => prompt.confirmed.push((id, rev)),
                    }
                }
                prompt.confirmed.sort_unstable_by_key(|(id, _)| id.0);
                prompt.request = Some(request);
            } else if matches!(request, CloseRequest::Quit)
                && !matches!(prompt.request, Some(CloseRequest::Quit))
            {
                quit_abandoned();
            }
            return;
        }
        if self.defer_page_close(&request, &discarded) {
            return;
        }
        let mut owns_dirty_sources = false;
        let request = match request {
            CloseRequest::Tabs(pane, mut ids) => {
                // 没有要关闭的标签（或确认期间标签已经关闭）时不做处理，避免无谓排版、重绘，或
                // 在空窗口上误触发 `close_when_empty`。
                ids.retain(|&id| self.editor.index_of(id).is_some());
                if ids.is_empty() {
                    return;
                }
                let closing_docs: Vec<_> = ids
                    .iter()
                    .copied()
                    .filter(|&id| !Self::tab_survives(&self.editor, pane, id))
                    .collect();
                let sources = self.unused_diff_documents(&closing_docs);
                owns_dirty_sources = sources
                    .iter()
                    .any(|&id| self.editor.document(id).is_some_and(Document::is_dirty));
                ids.extend(sources);
                CloseRequest::Tabs(pane, ids)
            }
            other => other,
        };
        // 后台在存的文档先存完：要不要问、备份哪些，都按存完以后的样子算。只关几个标签时只等
        // 这几个文档：别的文档的保存（经远端连接的、在等系统授权的）不应拦住无关的标签。
        let closing_tabs: Option<Vec<DocumentId>> = match &request {
            CloseRequest::Tabs(pane, ids) => Some(
                ids.iter()
                    .copied()
                    .filter(|&id| !Self::tab_survives(&self.editor, *pane, id))
                    .collect(),
            ),
            _ => None,
        };
        match &closing_tabs {
            Some(ids) => ids.iter().copied().for_each(|id| self.wait_for_save(id)),
            None => self.wait_for_saves(),
        }
        // 已经在询问时（例如提示框打开期间再次按 `⌘Q`）不再询问第二次。
        if self.closing.prompt.is_some() {
            return;
        }

        // 已备份的文档在下次启动或再次打开原目录时恢复。没有打开目录的窗口单独关闭时逐个询问。
        if !self.prepare_page_save(|id| closing_tabs.as_ref().is_none_or(|ids| ids.contains(&id))) {
            return;
        }
        let backed_up = match request {
            CloseRequest::Quit => self.back_up_for_quit(),
            CloseRequest::CloseWindow | CloseRequest::Switch(_)
                if self.editor.workspace.is_some() =>
            {
                self.back_up_for_quit()
            }
            _ => {
                self.keep_no_backups();
                Default::default()
            }
        };
        let discards = matches!(request, CloseRequest::Tabs(..))
            && self.config.close_without_saving == Some(true);
        let (confirmed, dirty): (Vec<_>, Vec<_>) = self
            .editor
            .documents
            .iter()
            .filter(|d| {
                d.is_dirty()
                    && !backed_up.contains(&d.id)
                    && (!discards || self.editable_page(d.id))
            })
            .filter(|d| match &request {
                // 其他窗格里还开着的文档只是去掉这里的标签，不用询问。
                CloseRequest::Tabs(pane, ids) => {
                    ids.contains(&d.id) && !Self::tab_survives(&self.editor, *pane, d.id)
                }
                CloseRequest::CloseFolder(_) => !self.closing.keep.contains(&d.id),
                CloseRequest::Quit | CloseRequest::CloseWindow | CloseRequest::Switch(_) => true,
            })
            .map(|d| (d.id, self.close_revision(d)))
            .partition(|(id, revision)| {
                discarded
                    .binary_search_by_key(&id.0, |(d, _)| d.0)
                    .is_ok_and(|at| discarded[at].1 == *revision)
            });

        // 没有修改的标签先关闭，只有剩下的才需要询问。
        let request = match request {
            CloseRequest::Tabs(pane, ids) if !owns_dirty_sources => {
                let clean: Vec<_> = ids
                    .iter()
                    .copied()
                    .filter(|id| !dirty.iter().any(|(doc, _)| doc == id))
                    .collect();
                self.remove_requested(pane, &clean);
                CloseRequest::Tabs(pane, dirty.iter().map(|d| d.0).collect())
            }
            other => other,
        };

        if dirty.is_empty() {
            self.finish_close(request);
            return;
        }

        let prompt = SavePrompt {
            request: Some(request),
            confirmed,
            dirty,
        };
        if discards {
            self.discard_pages(prompt);
        } else {
            self.closing.prompt = Some(prompt);
            self.show_save_prompt();
        }
    }

    /// 弹出保存提示框。
    ///
    /// 没有窗口（测试中）时只保留 `Closing::prompt`，等待测试代码直接回答。
    fn show_save_prompt(&mut self) {
        let Some(prompt) = &self.closing.prompt else {
            return;
        };
        let names: Vec<String> = prompt
            .dirty
            .iter()
            .filter_map(|&(id, _)| self.editor.document(id))
            .map(|d| d.name().into_owned())
            .collect();
        // 关闭目录时，未命名的文档可以留在窗口里，不必保存。
        let keeps = matches!(prompt.request, Some(CloseRequest::CloseFolder(_)))
            && (prompt.dirty.iter())
                .any(|&(id, _)| self.editor.document(id).is_some_and(is_unsaved_untitled));

        let (message, detail, save) = if let [name] = names.as_slice() {
            (
                t!("workspace-close-save-one", name = name.as_str()),
                t!("workspace-close-save-detail").to_owned(),
                t!("workspace-close-save"),
            )
        } else {
            // 文件过多时只列出前 `SHOWN` 个，避免提示框高度超过屏幕。`SHOWN` 的单位为个，取自调参。
            const SHOWN: usize = 10;
            let mut list = names.iter().take(SHOWN).cloned().collect::<Vec<_>>();
            if names.len() > SHOWN {
                list.push(t!(
                    "workspace-close-more-files",
                    count = names.len() - SHOWN
                ));
            }
            (
                t!("workspace-close-save-many", count = names.len()),
                format!(
                    "{}\n\n{}",
                    list.join("\n"),
                    t!("workspace-close-save-detail")
                ),
                t!("workspace-close-save-all"),
            )
        };

        // 没有窗口（测试中）时不弹出，由测试直接回答（`answer_save_prompt`）。
        if self.window.handle.is_none() {
            return;
        }
        let mut buttons = vec![
            AlertButton::new(save).mnemonic('s'),
            AlertButton::cancel(t!("common-cancel")),
            AlertButton {
                key: Some(AlertKey::Command('d')),
                ..AlertButton::new(t!("workspace-close-dont-save"))
            }
            .mnemonic('n'),
        ];
        let mut detail = detail;
        if keeps {
            buttons.push(AlertButton::new(t!("workspace-close-keep-untitled")).mnemonic('k'));
            detail = format!("{detail}\n\n{}", t!("workspace-close-keep-detail"));
        }
        let shown = self.show_alert(&message, &detail, buttons, None, move |index, _| {
            Some(UserEvent::SaveChoice(SaveChoice::from_index(index)))
        });
        // 窗口上已有其他面板，提示框没有弹出：放弃这次询问，不关闭任何内容。
        if !shown {
            if self
                .closing
                .prompt
                .take()
                .is_some_and(|p| p.request == Some(CloseRequest::Quit))
            {
                quit_abandoned();
            }
            self.closing.keep.clear();
        }
    }

    /// 处理提示框上的选择 `choice`：取消则不做任何事，不保存则直接关闭，保存则先保存再关闭。
    pub(in crate::app) fn answer_save_prompt(&mut self, choice: SaveChoice) {
        let Some(prompt) = self.closing.prompt.take() else {
            return;
        };

        match choice {
            SaveChoice::Cancel => {
                if prompt.request == Some(CloseRequest::Quit) {
                    self.closing.force_quit = false;
                    quit_abandoned();
                }
                self.closing.keep.clear();
            }
            SaveChoice::Discard => {
                self.flush_page_inputs();
                self.discard_pages(prompt);
            }
            SaveChoice::Save => self.save_then_close(prompt),
            SaveChoice::Keep => self.keep_untitled(prompt),
        }

        self.resume_saved_page_closes();
        self.request_redraw();
    }

    /// 关闭目录时选择了「保留为未命名」：未命名的文档留在窗口里，其余有修改的文档再询问一次
    /// 保存还是放弃。
    ///
    /// 在真正关闭之前不改动任何文档和备份，中途取消时一切照旧。
    fn keep_untitled(&mut self, mut prompt: SavePrompt) {
        if !matches!(prompt.request, Some(CloseRequest::CloseFolder(_))) {
            return;
        }
        let (keep, dirty): (Vec<_>, Vec<_>) = (prompt.dirty.iter().copied())
            .partition(|&(id, _)| self.editor.document(id).is_some_and(is_unsaved_untitled));
        self.closing.keep.extend(keep.into_iter().map(|(id, _)| id));
        prompt.dirty = dirty;
        if prompt.dirty.is_empty() {
            self.save_then_close(prompt);
        } else {
            self.closing.prompt = Some(prompt);
            self.show_save_prompt();
        }
    }

    /// 「全部保存」：依次保存所有有未保存修改的文档，先保存有路径的，再为未命名的逐个弹出
    /// 「另存为」面板。
    ///
    /// 与直接保存相同，开启了保存时格式化的文档先格式化；磁盘上已被其他程序修改的文档由冲突卡片
    /// 决定。某个文档保存失败或取消选择路径时停止，之后的文档保持未保存。
    pub(in crate::app) fn save_all(&mut self) {
        let ids: Vec<DocumentId> = self.editor.documents.iter().map(|doc| doc.id).collect();
        self.save_documents(&ids);
    }

    /// 依次保存 `ids` 中有未保存修改的文档，不切换活动标签：有路径的在前，未命名的随后逐个
    /// 弹出「另存为」面板。
    pub(in crate::app) fn save_documents(&mut self, ids: &[DocumentId]) {
        // 关闭流程正在依次保存时不再开始一轮，两轮会争用同一个另存为面板。
        if self.close_dialog_pending() {
            return;
        }
        let limits = self.pending_file_inputs(ids);
        if !limits.is_empty() {
            let ids: std::sync::Arc<[DocumentId]> = ids.into();
            let deferred = ids.clone();
            self.defer_page_action(ActionTarget::Documents(ids), limits, move |app| {
                app.save_ready_documents(&deferred);
            });
            return;
        }
        self.save_ready_documents(ids);
    }

    fn save_ready_documents(&mut self, ids: &[DocumentId]) {
        if !self.prepare_page_save(|id| ids.contains(&id)) {
            return;
        }
        let (named, untitled): (Vec<&Document>, Vec<&Document>) = (self.editor.documents.iter())
            .filter(|doc| {
                ids.contains(&doc.id)
                    && doc.is_dirty()
                    && (doc.title.is_none()
                        || self.editable_page(doc.id) && !self.page_request_pending(doc.id))
            })
            .partition(|doc| doc.path.is_some() || self.editable_page(doc.id));
        let dirty = named
            .into_iter()
            .chain(untitled)
            .map(|doc| (doc.id, self.close_revision(doc)))
            .collect();
        self.save_then_close(SavePrompt {
            request: None,
            confirmed: Vec::new(),
            dirty,
        });
    }

    /// 按顺序保存 `prompt.dirty` 中的文档，全部保存后再执行关闭（有关闭请求时）。
    ///
    /// 遇到未命名的文档时弹出「另存为」面板，选好路径后由 `on_picked` 回到这里；开启了保存时
    /// 格式化的文档先格式化，格式化并保存完成后由 `save_with_note` 回到这里。保存失败时中止，
    /// 不关闭。
    pub(in crate::app) fn save_then_close(&mut self, mut prompt: SavePrompt) {
        while let Some(&(id, _)) = prompt.dirty.first() {
            let Some(doc) = self.editor.document(id).filter(|d| d.is_dirty()) else {
                prompt.dirty.remove(0);
                continue;
            };

            if doc.reading == Some(winc_editor::Reading::Page) {
                if self.page_request_pending(id) {
                    self.closing.saved.push_front(prompt);
                    return;
                }
                self.save_page(id, None, Some(prompt));
                return;
            }
            if doc.path.is_none() {
                self.closing.continuation = Some(prompt);
                self.pick(Pick::SaveAs(id));
                return;
            }
            if self.prepares_on_save(id) {
                self.format.then_close = Some(prompt);
                self.format_then_save(id);
                return;
            }
            if !self.save_document(id, None) {
                if prompt.request == Some(CloseRequest::Quit) {
                    quit_abandoned();
                }
                return;
            }
            prompt.dirty.remove(0);
        }

        match prompt.request {
            Some(request) if self.save_resume_blocked() || self.close_saving_blocked(&request) => {
                self.resume_close_after_save(SavePrompt {
                    request: Some(request),
                    dirty: Vec::new(),
                    confirmed: prompt.confirmed,
                });
                self.resume_page_close();
            }
            Some(request) => self.close_checked(request, prompt.confirmed),
            None => {
                self.resume_page_close();
                self.request_redraw();
            }
        }
    }

    /// 在所有未保存的修改都已保存或放弃之后，执行 `request` 对应的关闭。
    fn finish_close(&mut self, request: CloseRequest) {
        if !matches!(request, CloseRequest::Tabs(..)) {
            self.closing.saved.clear();
            self.closing.discarded.clear();
        }
        let keep = if matches!(request, CloseRequest::CloseFolder(_)) {
            std::mem::take(&mut self.closing.keep)
        } else {
            self.closing.keep.clear();
            Vec::new()
        };
        match request {
            CloseRequest::Tabs(pane, ids) => {
                self.remove_requested(pane, &ids);
                // 没有打开目录的窗口关掉了最后一个标签：开了「自动关闭空窗口」时随之关闭。
                let empty = self.editor.workspace.is_none() && self.editor.documents.is_empty();
                if empty && self.config.close_when_empty == Some(true) {
                    self.request_close_window();
                } else if self.has_queued_page_closes() {
                    self.resume_page_close();
                }
            }
            // 退出时不关闭标签：退出前还需要把标签记入现场。
            CloseRequest::Quit => {
                self.quit_backups();
                self.closing.approved = self.unsaved_on_quit();
                self.closing.quit_requested = true;
            }
            CloseRequest::CloseWindow => self.close_window_now(),
            CloseRequest::Switch(folder) => {
                self.stage_closed_workspace();
                self.remove_all_tabs();
                self.close_all_terminal_tabs();
                self.open_folder_now(&folder);
            }
            CloseRequest::CloseFolder(disconnect) => {
                self.remove_tabs_except(&keep);
                self.close_all_terminal_tabs();
                self.set_terminal_open(false);
                self.drop_closed_backups();
                self.close_folder_now();
                if let Some(target) = disconnect {
                    winc_backend::remote::disconnect(&target);
                }
            }
        }
        self.relayout();
        self.request_redraw();
    }

    /// 关掉后台项目会话：记下现场并备份未保存内容，结束终端、标签和语言服务器，但不隐藏或销毁
    /// 共用的系统窗口。
    pub(crate) fn close_project_session(&mut self) {
        if self.is_settings_window() {
            return;
        }
        self.cancel_lsp_rename();
        self.vim_persist();
        self.remember_window();
        self.stage_closed_workspace();
        self.close_all_terminal_tabs();
        self.remove_all_tabs();
        self.discard_debugging();
        if self.editor.workspace.is_some() {
            self.close_folder_now();
        }
        self.stop_plugin_update_all();
        self.stop_all_plugin_runs();
        if self
            .overlays
            .form_dialog
            .as_ref()
            .is_some_and(|dialog| matches!(dialog.kind, FormKind::PluginGit(_)))
        {
            self.close_form_dialog();
        }
        self.close_settings();
        self.leave_lsp();
    }

    /// 关闭窗口而不退出应用（macOS）；询问过的文档都已保存或放弃。
    ///
    /// 与退出时一样留下已备份的内容，并记下目录的现场；再把这些备份交给磁盘保管（不随标签
    /// 关闭而删除），关闭所有标签和目录，停止后台运行的插件命令，隐藏窗口。以后从最近列表打开
    /// 该目录时，标签和未保存的内容都恢复。
    fn close_window_now(&mut self) {
        self.vim_persist();
        self.remember_window();
        self.stage_closed_workspace();
        self.close_all_terminal_tabs();
        self.remove_all_tabs();
        // 窗口隐藏前释放最后一份预览并结束渲染线程。
        self.advance_markdown();
        self.advance_pdf();
        self.close_sidebar_pages();
        self.discard_debugging();
        if self.editor.workspace.is_some() {
            self.close_folder_now();
        }
        self.stop_plugin_update_all();
        self.stop_all_plugin_runs();
        self.stop_code_plugins();
        if self
            .overlays
            .form_dialog
            .as_ref()
            .is_some_and(|dialog| matches!(dialog.kind, FormKind::PluginGit(_)))
        {
            self.close_form_dialog();
        }
        self.close_settings();
        self.leave_lsp();
        self.hits.plugin_page.clear();
        self.hits.page_images.clear();
        self.hits.page_media.clear();
        self.hits.page_items.clear();
        self.hits.page_tables.clear();
        self.hide_window();
    }

    /// 在移除标签之前，仅保留已确认的备份，记录现场并交还备份目录的锁。
    fn stage_closed_workspace(&mut self) {
        self.quit_backups();
        self.remember_session();
        self.leave_backups_on_disk();
    }

    fn remove_all_tabs(&mut self) {
        self.remove_tabs_except(&[]);
    }

    /// 关闭除 `keep` 之外的所有标签，不询问。
    fn remove_tabs_except(&mut self, keep: &[DocumentId]) {
        // 各窗格的文档都关掉：先合并成一个窗格。
        self.unsplit_editor();
        let ids: Vec<DocumentId> = (self.editor.documents.iter())
            .map(|d| d.id)
            .filter(|id| !keep.contains(id))
            .collect();
        self.remove_tabs(&ids);
    }

    /// 直接关闭文档 `ids`，各窗格里的标签都去掉，不询问；用于文件删掉了、另存为覆盖了它。
    pub(in crate::app) fn close_documents(&mut self, ids: &[DocumentId]) {
        self.leave_other_panes(ids);
        self.remove_tabs(ids);
    }

    /// 从前台以外的各窗格去掉文档 `ids` 的标签，之后由 [`App::take_tabs`] 整个去掉这些文档。
    pub(in crate::app) fn leave_other_panes(&mut self, ids: &[DocumentId]) {
        for &id in ids {
            let panes: Vec<_> = (self.editor.panes.others.iter())
                .filter(|p| p.tabs.contains(&id))
                .map(|p| p.id)
                .collect();
            for pane in panes {
                self.editor.remove_from_pane(pane, id);
            }
        }
    }

    /// 直接关闭 `ids` 对应的标签，不询问。
    pub(in crate::app) fn remove_tabs(&mut self, ids: &[DocumentId]) {
        let closed = self.take_tabs(ids, true);
        self.refresh_closed(&closed);
    }

    /// 文档 `closed` 不再在本窗口打开：右侧或某一侧跟随它们的差异和文件比较改用磁盘上的内容。
    pub(in crate::app) fn refresh_closed(&mut self, closed: &[Document]) {
        for doc in closed {
            self.refresh_closed_compare_side(doc);
        }
        self.refresh_closed_diffs(closed);
    }

    /// 从窗口中去掉 `ids` 对应的标签，不询问，返回因此不再打开的文档。
    ///
    /// `closing` 为 `false` 时文档交给其他窗口（见 [`App::move_tabs_to_new_window`]），不记入最近
    /// 关闭的标签。全部去掉以后才重新排版一次：逐个排版时，中途轮到当前的每个文档都会按自动换行
    /// 整篇折一遍，下一步又被去掉。
    pub(in crate::app) fn take_tabs(&mut self, ids: &[DocumentId], closing: bool) -> Vec<Document> {
        if ids.is_empty() {
            return Vec::new();
        }
        // 前台窗格的标签全部关掉时窗格随之去掉：先记下现在的样子，供过渡使用。
        if self.editor.panes.is_split() && self.editor.tabs().iter().all(|d| ids.contains(&d.id)) {
            self.capture_panes();
        }
        if closing {
            self.remember_text_places(ids);
        }
        let mut taken = Vec::new();
        let mut closed = false;
        for id in ids {
            if let Some(index) = self.editor.index_of(*id) {
                taken.extend(self.remove_tab(index, closing));
                closed = true;
            }
        }
        if closed {
            // 前台窗格的标签都关掉了：窗格跟着去掉。
            self.drop_empty_pane();
            self.forget_closed_panes();
            self.lsp_documents_changed();
            self.watch_document_dirs();
            if closing && self.editor.workspace.is_none() && self.editor.documents.is_empty() {
                self.remember_session();
            }
            self.relayout();
            self.request_redraw();
        }
        taken
    }

    /// 直接关闭标签 `id`，不询问、不播放关闭动画、不记入最近关闭的标签；用于替换预览标签。
    pub(in crate::app) fn discard_tab(&mut self, id: DocumentId) {
        let Some(index) = self.editor.index_of(id) else {
            return;
        };
        self.remember_text_places(&[id]);
        self.cancel_format(id);
        if self.vim.is_some() {
            self.vim_store_marks(id);
        }
        if let Some(doc) = self.editor.close(index) {
            self.forget_preview_tab(doc.id);
            self.lsp_documents_changed();
            self.watch_document_dirs();
            self.http.responses.remove(&doc.id);
            self.cancel_load(doc.id);
            self.forget_git_document(doc.id, doc.path.as_deref());
            self.forget_previews(doc.id);
            self.forget_plugin_page(doc.id);
            self.refresh_closed(std::slice::from_ref(&doc));
        }
        if self.tabs.preview == Some(id) {
            self.tabs.preview = None;
        }
        self.bars.search.current = None;
        self.check_waiting();
    }

    /// 直接去掉第 `index` 个标签，不询问，也不重新排版（由 [`App::take_tabs`] 统一排版）；返回
    /// 因此不再打开的文档。`closing` 的含义同 [`App::take_tabs`]。
    fn remove_tab(&mut self, index: usize, closing: bool) -> Option<Document> {
        if let Some(doc) = self.editor.documents.get(index) {
            let id = doc.id;
            let edited_preview =
                doc.history.has_changes() && self.preview_tabs().any(|tab| tab == id);
            if closing {
                if let Some(path) = doc.path.clone() {
                    self.remember_closed(path, ClosedView::Text(doc.selection.head));
                } else if let Some(path) = self.plugin_page_file(id)
                    && let Some(page) = self.session_page(id)
                {
                    self.remember_closed(path.to_owned(), ClosedView::Page(page));
                }
            }
            if edited_preview {
                self.queue_recent_file(index);
            }
            if self.tabs.preview == Some(id) {
                self.tabs.preview = None;
            }
            self.cancel_format(id);
            if self.vim.is_some() {
                self.vim_store_marks(id);
            }
        }
        self.animate_tab_close(index);
        // 不是前台窗格的标签：已经从各窗格去掉了，文档直接关掉。
        let closed = match self.editor.documents.get(index) {
            Some(doc) if index >= self.editor.tab_count() => self.editor.close_everywhere(doc.id),
            _ => self.editor.close(index),
        };
        if let Some(doc) = &closed {
            self.forget_preview_tab(doc.id);
            self.debug.forget_opened(doc.id);
            if doc.terminal {
                self.close_editor_terminal_session(doc.id);
            }
            self.http.responses.remove(&doc.id);
            self.panels.global.result_editors.remove(&doc.id);
            self.cancel_load(doc.id);
            self.forget_git_document(doc.id, doc.path.as_deref());
            self.forget_previews(doc.id);
            self.forget_plugin_page(doc.id);
        }
        self.bars.search.current = None;
        self.check_waiting();

        if self.editor.documents.is_empty() {
            // 最后一个标签关闭后，查找条和跳转条随之关闭。「只显示匹配的行」也必须关闭，
            // 否则之后打开其他文件并查找下一个时，该文件会因残留的筛选状态而被隐藏一部分行。
            self.bars.find.open = false;
            self.bars.find.filter_lines = false;
            let goto_open = self.bars.goto_input.take().is_some();

            // 文件树中输入名字同样使用 `Focus::Prompt`；只有跳转条打开时，该焦点才属于跳转条。
            if matches!(self.focus, Focus::Search | Focus::Replace)
                || (goto_open && self.focus == Focus::Prompt)
            {
                self.set_focus(Focus::Editor);
            }
        }
        closed
    }

    /// 记录已关闭的文件标签，同一个文件只保留最近一次。
    fn remember_closed(&mut self, path: PathBuf, view: ClosedView) {
        // 最多保留的已关闭标签数（个，取自调参），超出时丢弃最早的。
        const MAX_CLOSED: usize = 20;

        self.history.closed.retain(|(p, _)| *p != path);
        self.history.closed.push((path, view));
        if self.history.closed.len() > MAX_CLOSED {
            self.history.closed.remove(0);
        }
    }

    /// 重新打开最近关闭的标签（`⇧⌘T`），光标回到关闭时的位置。
    ///
    /// 文件已不存在时跳过该项，继续向更早的记录查找；文件已经打开时直接切换到该标签。
    /// 没有可重新打开的标签时在状态栏提示。
    pub(in crate::app) fn reopen_closed(&mut self) {
        while let Some((path, view)) = self.history.closed.pop() {
            if !self.may_be_file(&path) {
                continue;
            }

            let caret = match view {
                ClosedView::Text(caret) => caret,
                ClosedView::Page(page) => {
                    self.reopen_file_page(&path, page);
                    self.request_redraw();
                    return;
                }
            };
            // 读好以后再恢复光标位置。
            self.open_path_then(&path.clone(), move |app| {
                if let Some(doc) = app.editor.active_mut()
                    && doc.path.as_deref() == Some(path.as_path())
                {
                    let end = doc.text().end_pos();
                    doc.selection = Selection::point(caret.min(end));
                }
                app.ensure_caret_visible();
            });
            self.request_redraw();
            return;
        }

        self.flash(t!("workspace-reopen-tab-none"));
    }
}

#[derive(PartialEq, Eq)]
enum ActionTarget {
    Change(Option<String>, Option<DocumentId>),
    Save(DocumentId),
    Documents(std::sync::Arc<[DocumentId]>),
}

struct PageAction {
    target: ActionTarget,
    limits: Vec<PageLimit>,
    run: Box<dyn FnOnce(&mut App) + Send>,
}

struct Waiting {
    request: CloseRequest,
    discarded: Vec<(DocumentId, (u64, u64))>,
    limits: Vec<PageLimit>,
}

/// 关闭与退出流程的状态，包括进行中的确认和退出条件。
#[derive(Default)]
pub struct Closing {
    actions: std::collections::VecDeque<PageAction>,
    waiting: Option<Box<Waiting>>,
    /// 页面保存已结束，但还需等待其他对话结束才能继续的关闭请求。
    saved: std::collections::VecDeque<SavePrompt>,
    discarded: std::collections::VecDeque<Waiting>,
    /// 正在询问「要保存修改吗」。
    pub(crate) prompt: Option<SavePrompt>,
    /// 已选择「保存」、正在等待另存为面板：保存完成后继续处理余下的步骤。
    pub(crate) continuation: Option<SavePrompt>,
    /// 正在确认关闭（关闭前确认，或结束终端中运行的程序）时，确认后要执行的关闭（退出或
    /// 关闭窗口）。
    ///
    /// 为 `Some` 期间，退出流程尚未得出结果（见 [`crate::winc`]）。
    pub(crate) confirming: Option<CloseRequest>,
    /// 退出前的处理均已完成；当前一轮事件处理结束后退出。
    pub(crate) quit_requested: bool,
    /// 这次退出是安装更新触发的：跳过终端确认，其他窗口随应用退出时也跳过。
    pub(crate) force_quit: bool,
    /// 同意退出时允许放弃的文档及其版本。
    pub(crate) approved: Vec<(DocumentId, (u64, u64))>,
    /// 关闭目录时选择留在窗口里的未命名文档。
    keep: Vec<DocumentId>,
}

/// 退出在开始之前被取消（关闭前确认、终端确认中选了取消）：之后的退出不再重新启动，也不再
/// 启动新版本。
pub(in crate::app) fn quit_abandoned() {
    crate::relaunch::cancel();
    crate::updates::cancel_restart();
}
