//! 把标签页移到其他窗口：移过去的文档带着未保存的修改、撤销记录和光标。

use super::*;
use winc_editor::Document;

use crate::winc::{Handoff, MovedTab, MovingTab, Request, WindowKey};

/// 文档 `doc` 能否移到其他窗口：有路径的文件和未命名的文档。终端、差异、日志、正在进行 LSP
/// 临时重命名的文档以及不对应文件的只读标签由所在窗口管理，不能移。
pub(in crate::app) fn movable(doc: &Document) -> bool {
    !doc.in_provisional()
        && (doc.path.is_some() || (!doc.terminal && doc.title.is_none() && doc.edits_text()))
}

impl App {
    /// 把 `ids` 中能移的文档（见 [`movable`]）移到新窗口：等它们在后台的保存完成后从本窗口的
    /// 各窗格去掉，连同未保存的修改、撤销记录和光标交给新窗口。不能移的留在本窗口。
    ///
    /// 远端连接没有响应、保存仍未完成的文档也留在本窗口并提示：保存结果按文档标识交回本窗口。
    pub(in crate::app) fn move_tabs_to_new_window(&mut self, ids: &[DocumentId]) {
        let Some(key) = self.link.key else {
            return;
        };
        let ids: Vec<DocumentId> = (ids.iter().copied())
            .filter(|&id| self.editor.document(id).is_some_and(movable))
            .collect();
        if ids.is_empty() {
            return;
        }
        for &id in &ids {
            self.wait_for_save(id);
        }
        let documents = self.take_movable_tabs(ids);
        if !documents.is_empty() {
            self.link
                .shared
                .request(Request::MoveToNewWindow(key, Handoff::new(documents)));
        }
    }

    /// 把 `ids` 中能复制的文档（见 [`movable`]）复制一份并在新窗口中打开，原窗口中的标签页
    /// 保持不变。副本包含执行复制时的当前内容（含未保存修改）。
    pub(in crate::app) fn copy_tabs_to_new_window(&mut self, ids: &[DocumentId]) {
        if self.link.key.is_none() {
            return;
        }
        let documents: Vec<MovedTab> = ids
            .iter()
            .filter_map(|&id| {
                let doc = self.editor.document(id).filter(|d| movable(d))?;
                let copy = doc.clone_for_window(id)?;
                Some(MovedTab {
                    document: copy,
                    wait: Default::default(),
                })
            })
            .collect();
        if !documents.is_empty() {
            self.link
                .shared
                .request(Request::CopyToNewWindow(Handoff::new(documents)));
        }
    }

    /// 记录执行命令时的标签选择，由应用列出其他窗口。
    pub(in crate::app) fn move_tabs_to_other_window(&mut self, ids: &[DocumentId]) {
        if let Some(from) = self.link.key
            && self.link.shared.others()
            && ids
                .iter()
                .any(|&id| self.editor.document(id).is_some_and(movable))
        {
            self.link
                .shared
                .request(Request::PickTabWindow(from, ids.to_vec()));
        }
    }

    /// 在后台解析路径，文档留在来源窗口，直到目标窗口接收。
    pub(in crate::app) fn move_tabs_into(&mut self, to: WindowKey, ids: Vec<DocumentId>) {
        let mut tabs: Vec<_> = ids
            .into_iter()
            .filter_map(|id| {
                let path = self.editor.document(id)?.path.clone();
                Some(MovingTab {
                    id,
                    path,
                    real: None,
                })
            })
            .collect();
        let resolve = move || {
            for tab in &mut tabs {
                tab.real = tab.path.as_deref().map(winc_editor::canonical_path);
            }
            UserEvent::TabsResolved(to, tabs)
        };
        if let Some(proxy) = self.link.proxy.clone() {
            winc_editor::background::spawn_blocking(move || {
                let _ = proxy.send_event(resolve());
            });
        } else {
            self.finished(resolve());
        }
    }

    /// 按目标窗口的目录链接还原文档路径，与该窗口全部文档及本批已选路径比较。
    pub(crate) fn take_tabs_for(
        &mut self,
        to: WindowKey,
        target: &Editor,
        tabs: Vec<MovingTab>,
    ) -> Vec<MovedTab> {
        self.poll_saves();
        // 解析期间文档可能另存为其他文件，按当前路径重新检查整批标签。
        if tabs.iter().any(|tab| {
            self.editor
                .document(tab.id)
                .is_some_and(|d| d.path != tab.path)
        }) {
            self.move_tabs_into(to, tabs.into_iter().map(|tab| tab.id).collect());
            return Vec::new();
        }
        let links = target.folder_links();
        let mut ids = Vec::new();
        let mut paths = std::collections::HashMap::new();
        let mut duplicates = Vec::new();
        for tab in tabs {
            let Some(doc) = self.editor.document(tab.id).filter(|d| movable(d)) else {
                continue;
            };
            if let Some(real) = tab.real {
                let path = links.logical(&real).unwrap_or(real);
                if target
                    .documents
                    .iter()
                    .any(|d| d.path.as_ref() == Some(&path))
                    || paths.values().any(|p| p == &path)
                {
                    duplicates.push(doc.name().into_owned());
                    continue;
                }
                paths.insert(tab.id, path);
            }
            ids.push(tab.id);
        }
        if !duplicates.is_empty() {
            let names = duplicates.join(winc_i18n::t!("settings-list-separator"));
            self.notify(
                NoticeKind::Warning,
                winc_i18n::t!("workspace-move-already-open", names = names),
            );
        }
        let mut documents = self.take_movable_tabs(ids);
        for MovedTab { document: doc, .. } in &mut documents {
            if let Some(path) = paths.remove(&doc.id)
                && doc.path.as_ref() != Some(&path)
            {
                let original = doc.path.replace(path);
                doc.opened_path = doc.opened_path.take().or(original);
            }
        }
        documents
    }

    fn take_movable_tabs(&mut self, ids: Vec<DocumentId>) -> Vec<MovedTab> {
        let (saving, ids): (Vec<DocumentId>, Vec<DocumentId>) =
            ids.into_iter().partition(|&id| self.saving(id));
        self.announce_still_saving(&saving);
        if ids.is_empty() {
            return Vec::new();
        }
        self.leave_other_panes(&ids);
        let mut waits = self.take_waits(&ids);
        let documents = self.take_tabs(&ids, false);
        self.refresh_closed(&documents);
        (documents.into_iter())
            .map(|document| MovedTab {
                wait: waits.remove(&document.id).unwrap_or_default(),
                document,
            })
            .collect()
    }

    /// 提示 `saving` 中的文档仍在保存、没有移动，列表为空时不提示。
    fn announce_still_saving(&mut self, saving: &[DocumentId]) {
        let message = match saving {
            [] => return,
            [id] => {
                let name = self.editor.document(*id).map(|d| d.name().into_owned());
                winc_i18n::t!("workspace-move-saving-one", name = name.unwrap_or_default())
            }
            _ => winc_i18n::t!("workspace-move-saving-many", count = saving.len()),
        };
        self.notify(NoticeKind::Warning, message);
    }

    /// 窗口当前能否接收来自其他窗口的标签：排除设置窗口、隐藏窗口、正在等待关闭确认
    /// 以及正打开搜索/表单/弹窗/设置界面的窗口，避免丢失未保存修改或抢夺输入焦点。
    pub(crate) fn accepts_moved_tabs(&self) -> bool {
        !self.is_settings_window()
            && !self.window.hidden
            && !self.closing_pending()
            && !self.search_dialog.open
            && !self.overlays.has_dialog()
            && !self.modal_open()
            && !self.settings.open
    }

    /// 接过其他窗口移来的文档 `documents`（见 [`App::move_tabs_to_new_window`]）：依次放在前台
    /// 窗格的最后，最后一个成为当前标签，恢复编辑区可见后焦点回到编辑区。
    ///
    /// 尚未读取的文档在原窗口的读取结果按原来的标识交回、不再使用，当前标签在本窗口重新读取。
    /// 本窗口只有启动时新建的空白文件时，移入的文档替换它。
    pub(crate) fn adopt_documents(&mut self, documents: Vec<MovedTab>) {
        if documents.is_empty() {
            return;
        }
        let startup = self.startup_file_index().and(self.startup_file);
        for MovedTab { document, wait } in documents {
            let index = self.editor.adopt_document(document);
            self.resume_wait(self.editor.documents[index].id, wait);
        }
        if let Some(startup) = startup {
            self.discard_tab(startup);
        }
        self.make_room_for_editor();
        self.set_focus(Focus::Editor);
        self.load_active_in_background();
        self.lsp_documents_changed();
        self.watch_document_dirs();
        self.relayout();
        self.ensure_caret_visible();
        self.request_redraw();
    }
}
