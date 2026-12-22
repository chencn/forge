//! 关闭标签、切换目录和退出，以及有未保存修改时的「保存」「不保存」「取消」选择；「全部保存」
//! 使用同一条依次保存的流程。

use winc_editor::Document;
use winc_i18n::t;

use crate::app::git::form::FormKind;
use crate::app::{AlertButton, AlertKey};

use super::*;

/// 要关闭的对象。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CloseRequest {
    /// 指定的几个标签。
    Tabs(Vec<DocumentId>),
    /// 退出：关闭所有标签。
    Quit,
    /// 关闭窗口而不退出应用（macOS）：关闭所有标签和目录，隐藏窗口。
    CloseWindow,
    /// 切换到另一个目录：关闭所有标签，再打开该目录。
    Switch(PathBuf),
    /// 关闭目录，回到开始页。
    CloseFolder,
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
    /// 有未保存修改、需要询问的文档，按保存顺序排列。
    pub dirty: Vec<DocumentId>,
    /// 关闭目录时留在窗口里的未命名文档，关闭后不再属于该目录。
    pub keep: Vec<DocumentId>,
}

/// 文档是否是有未保存内容的未命名文档。
pub(in crate::app) fn is_unsaved_untitled(doc: &Document) -> bool {
    doc.path.is_none() && doc.title.is_none() && !doc.terminal && doc.is_dirty()
}

impl App {
    /// 关闭第 `index` 个标签；有未保存的修改时先询问。
    pub(in crate::app) fn close_tab(&mut self, index: usize) {
        if let Some(doc) = self.editor.documents.get(index) {
            let ids = [doc.id];
            if !self.confirm_editor_terminal_tabs(&ids) {
                self.request_close(CloseRequest::Tabs(ids.to_vec()));
            }
        }
    }

    /// 一次关闭多个标签：没有修改的直接关闭，有修改的合并为一次询问。
    pub(in crate::app) fn close_tabs(&mut self, ids: Vec<DocumentId>) {
        if ids.is_empty() {
            return;
        }
        if !self.confirm_editor_terminal_tabs(&ids) {
            self.request_close(CloseRequest::Tabs(ids));
        }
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
        #[cfg(not(target_os = "macos"))]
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
        self.closing.prompt.is_some()
            || self.closing.continuation.is_some()
            || self.format.then_close.is_some()
            || self.closing.confirming.is_some()
    }

    /// 是否正在为退出询问（要不要保存、要不要结束终端里的程序），而不是为别的关闭。
    pub(crate) fn quit_pending(&self) -> bool {
        let quits = |p: &Option<SavePrompt>| {
            p.as_ref()
                .is_some_and(|p| p.request == Some(CloseRequest::Quit))
        };
        quits(&self.closing.prompt)
            || quits(&self.closing.continuation)
            || quits(&self.format.then_close)
            || self.closing.confirming == Some(CloseRequest::Quit)
    }

    /// 关闭目录（项目名菜单中的「关闭目录」）：先记录它的现场，再关闭所有标签和终端，回到开始页。
    pub(in crate::app) fn close_folder(&mut self) {
        if self.editor.workspace.is_none() {
            return;
        }
        self.remember_session();
        if !self.confirm_terminal_quit(CloseRequest::CloseFolder) {
            self.request_close(CloseRequest::CloseFolder);
        }
    }

    /// 处理关闭请求 `request`：没有修改的标签直接关闭，有未保存修改的先询问。
    ///
    /// 退出、关闭目录窗口或切换目录时先备份未保存的内容，已备份的文档不再询问。只关闭标签且
    /// 开了 `editor.closeWithoutSaving` 时不询问，与在提示框中选择「不保存」相同。
    pub(in crate::app) fn request_close(&mut self, request: CloseRequest) {
        // 正在为关闭而保存或格式化时，等待其完成，不重复处理。
        if self.format.then_close.is_some() {
            return;
        }
        let mut owns_dirty_sources = false;
        let request = match request {
            CloseRequest::Tabs(mut ids) => {
                // 没有要关闭的标签（或确认期间标签已经关闭）时不做处理，避免无谓排版、重绘，或
                // 在空窗口上误触发 `close_when_empty`。
                ids.retain(|&id| self.editor.index_of(id).is_some());
                if ids.is_empty() {
                    return;
                }
                let sources = self.unused_diff_documents(&ids);
                owns_dirty_sources = sources
                    .iter()
                    .any(|&id| self.editor.document(id).is_some_and(Document::is_dirty));
                ids.extend(sources);
                CloseRequest::Tabs(ids)
            }
            other => other,
        };
        // 后台在存的文档先存完：要不要问、备份哪些，都按存完以后的样子算。只关几个标签时只等
        // 这几个文档：别的文档的保存（经远端连接的、在等系统授权的）不应拦住无关的标签。
        match &request {
            CloseRequest::Tabs(ids) => ids
                .clone()
                .into_iter()
                .for_each(|id| self.wait_for_save(id)),
            _ => self.wait_for_saves(),
        }
        // 已经在询问时（例如提示框打开期间再次按 `⌘Q`）不再询问第二次。
        if self.closing.prompt.is_some() {
            return;
        }

        // 已备份的文档在下次启动或再次打开原目录时恢复。没有打开目录的窗口单独关闭时逐个询问。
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
        let discards = matches!(request, CloseRequest::Tabs(_))
            && self.config.close_without_saving == Some(true);
        let dirty: Vec<DocumentId> = self
            .editor
            .documents
            .iter()
            .filter(|d| !discards && d.is_dirty() && !backed_up.contains(&d.id))
            .filter(|d| match &request {
                // 其他窗格里还开着的文档只是去掉这里的标签，不用询问。
                CloseRequest::Tabs(ids) => {
                    ids.contains(&d.id) && !self.editor.panes.elsewhere(d.id)
                }
                CloseRequest::Quit
                | CloseRequest::CloseWindow
                | CloseRequest::Switch(_)
                | CloseRequest::CloseFolder => true,
            })
            .map(|d| d.id)
            .collect();

        // 没有修改的标签先关闭，只有剩下的才需要询问。
        let request = match request {
            CloseRequest::Tabs(ids) if !owns_dirty_sources => {
                let clean: Vec<_> = ids
                    .iter()
                    .copied()
                    .filter(|id| !dirty.contains(id))
                    .collect();
                self.remove_tabs(&clean);
                CloseRequest::Tabs(dirty.clone())
            }
            other => other,
        };

        if dirty.is_empty() {
            self.finish_close(request, &[]);
            return;
        }

        self.closing.prompt = Some(SavePrompt {
            request: Some(request),
            dirty,
            keep: Vec::new(),
        });
        self.show_save_prompt();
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
            .filter_map(|&id| self.editor.document(id))
            .map(|d| d.name().into_owned())
            .collect();
        // 关闭目录时，未命名的文档可以留在窗口里，不必保存。
        let keeps = prompt.request == Some(CloseRequest::CloseFolder)
            && (prompt.dirty.iter())
                .any(|&id| self.editor.document(id).is_some_and(is_unsaved_untitled));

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
            self.closing.prompt = None;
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
            }
            SaveChoice::Discard => {
                if let Some(request) = prompt.request {
                    self.finish_close(request, &prompt.keep);
                }
            }
            SaveChoice::Save => self.save_then_close(prompt),
            SaveChoice::Keep => self.keep_untitled(prompt),
        }

        self.request_redraw();
    }

    /// 关闭目录时选择了「保留为未命名」：未命名的文档留在窗口里，其余有修改的文档再询问一次
    /// 保存还是放弃。
    ///
    /// 在真正关闭之前不改动任何文档和备份，中途取消时一切照旧。
    fn keep_untitled(&mut self, mut prompt: SavePrompt) {
        if prompt.request != Some(CloseRequest::CloseFolder) {
            return;
        }
        let (keep, dirty): (Vec<_>, Vec<_>) = (prompt.dirty.iter().copied())
            .partition(|&id| self.editor.document(id).is_some_and(is_unsaved_untitled));
        prompt.keep = keep;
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
        if self.closing_pending() {
            return;
        }
        let (named, untitled): (Vec<&Document>, Vec<&Document>) = (self.editor.documents.iter())
            .filter(|doc| ids.contains(&doc.id) && doc.is_dirty() && doc.title.is_none())
            .partition(|doc| doc.path.is_some());
        let dirty: Vec<DocumentId> = named
            .into_iter()
            .chain(untitled)
            .map(|doc| doc.id)
            .collect();
        self.save_then_close(SavePrompt {
            request: None,
            dirty,
            keep: Vec::new(),
        });
    }

    /// 按顺序保存 `prompt.dirty` 中的文档，全部保存后再执行关闭（有关闭请求时）。
    ///
    /// 遇到未命名的文档时弹出「另存为」面板，选好路径后由 `on_picked` 回到这里；开启了保存时
    /// 格式化的文档先格式化，格式化并保存完成后由 `save_with_note` 回到这里。保存失败时中止，
    /// 不关闭。
    pub(in crate::app) fn save_then_close(&mut self, mut prompt: SavePrompt) {
        while let Some(&id) = prompt.dirty.first() {
            let Some(doc) = self.editor.document(id).filter(|d| d.is_dirty()) else {
                prompt.dirty.remove(0);
                continue;
            };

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
                return;
            }
            prompt.dirty.remove(0);
        }

        match prompt.request {
            Some(request) => self.finish_close(request, &prompt.keep),
            None => self.request_redraw(),
        }
    }

    /// 在所有未保存的修改都已保存或放弃之后，执行 `request` 对应的关闭。
    ///
    /// 关闭目录时 `keep` 中的文档不关闭，留在没有目录的窗口里。
    fn finish_close(&mut self, request: CloseRequest, keep: &[DocumentId]) {
        match request {
            CloseRequest::Tabs(ids) => {
                self.remove_tabs(&ids);
                // 没有打开目录的窗口关掉了最后一个标签：开了「自动关闭空窗口」时随之关闭。
                let empty = self.editor.workspace.is_none() && self.editor.documents.is_empty();
                if empty && self.config.close_when_empty == Some(true) {
                    self.request_close_window();
                }
            }
            // 退出时不关闭标签：退出前还需要把标签记入现场。
            CloseRequest::Quit => {
                self.quit_backups();
                self.closing.quit_requested = true;
            }
            CloseRequest::CloseWindow => self.close_window_now(),
            CloseRequest::Switch(folder) => {
                self.stage_closed_workspace();
                self.remove_all_tabs();
                self.close_all_terminal_tabs();
                self.open_folder_now(&folder);
            }
            CloseRequest::CloseFolder => {
                self.remove_tabs_except(keep);
                self.close_all_terminal_tabs();
                self.set_terminal_open(false);
                self.close_folder_now();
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
        for doc in &closed {
            self.refresh_closed_compare_side(doc);
        }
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
            self.cancel_load(doc.id);
            self.forget_git_document(doc.id, doc.path.as_deref());
            self.preview.markdown.forget(doc.id);
            self.preview.latex.forget(doc.id);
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
                self.remember_closed(doc.path.clone(), doc.selection.head);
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
            self.cancel_load(doc.id);
            self.forget_git_document(doc.id, doc.path.as_deref());
            self.preview.markdown.forget(doc.id);
            self.preview.latex.forget(doc.id);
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

    /// 记录已关闭的标签（路径和光标位置，`caret` 为字符偏移）。
    ///
    /// 未命名的文档无法重新打开，不记录；同一个文件只保留最近一次。
    fn remember_closed(&mut self, path: Option<PathBuf>, caret: usize) {
        // 最多保留的已关闭标签数（个，取自调参），超出时丢弃最早的。
        const MAX_CLOSED: usize = 20;

        let Some(path) = path else {
            return;
        };
        self.history.closed.retain(|(p, _)| *p != path);
        self.history.closed.push((path, caret));
        if self.history.closed.len() > MAX_CLOSED {
            self.history.closed.remove(0);
        }
    }

    /// 重新打开最近关闭的标签（`⇧⌘T`），光标回到关闭时的位置。
    ///
    /// 文件已不存在时跳过该项，继续向更早的记录查找；文件已经打开时直接切换到该标签。
    /// 没有可重新打开的标签时在状态栏提示。
    pub(in crate::app) fn reopen_closed(&mut self) {
        while let Some((path, caret)) = self.history.closed.pop() {
            if !self.may_be_file(&path) {
                continue;
            }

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

/// 关闭与退出流程的状态：进行中的保存确认、终端确认，以及是否已可以退出。
#[derive(Default)]
pub struct Closing {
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
}

/// 退出在开始之前被取消（关闭前确认、终端确认中选了取消）：之后的退出不再重新启动，也不再
/// 启动新版本。
pub(in crate::app) fn quit_abandoned() {
    crate::relaunch::cancel();
    #[cfg(not(target_os = "macos"))]
    crate::updates::cancel_restart();
}
