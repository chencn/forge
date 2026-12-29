//! 等插件读好之后再换成文件页面的文本标签：恢复的现场中的文件页面标签，以及启动时命令行给出
//! 的文件。
//!
//! 插件在窗口建好之后才在后台读好，这些文件先作为文本标签打开。

use super::*;

/// 等插件读好之后换成文件页面的文本标签。
#[derive(Debug, Default)]
pub(crate) struct PageWaits {
    /// 文本标签的文档，以及要换成的页面，为 `None` 时换成打开该文件的第一个页面。
    items: Vec<DocumentId>,
    pages: std::collections::HashMap<DocumentId, Option<FilePage>>,
}

impl App {
    /// 等插件读好之后把 `items` 中的文本标签换成文件页面标签，见 [`App::settle_page_waits`]。
    pub(crate) fn wait_for_pages(
        &mut self,
        items: impl IntoIterator<Item = (DocumentId, Option<FilePage>)>,
    ) {
        if !self.plugins_enabled() {
            return;
        }
        for (id, page) in items {
            if let std::collections::hash_map::Entry::Vacant(entry) =
                self.page_waits.pages.entry(id)
            {
                entry.insert(page);
                self.page_waits.items.push(id);
            }
        }
        self.settle_page_waits();
    }

    /// 插件读好以后把等着的文本标签换成文件页面标签，标签留在原位置。
    ///
    /// 有未保存的修改的标签、不在磁盘上的文件、插件已不可用或不再打开该文件的页面，以及插件
    /// 功能关闭时，标签留作文本标签。没有等着的标签时立即返回。
    pub(in crate::app) fn settle_page_waits(&mut self) {
        if self.page_waits.items.is_empty() {
            return;
        }
        if !self.plugins_enabled() {
            self.page_waits = PageWaits::default();
            return;
        }
        if !(self.plugins.as_ref()).is_some_and(|plugins| plugins.settled()) {
            return;
        }
        let PageWaits { items, mut pages } = std::mem::take(&mut self.page_waits);
        if self.contributions().is_none_or(|all| all.opens.is_empty()) {
            return;
        }
        let positions: std::collections::HashMap<_, _> = self
            .editor
            .documents
            .iter()
            .enumerate()
            .filter(|(_, doc)| {
                pages.contains_key(&doc.id) && !doc.is_dirty() && !self.awaiting_text_commit(doc.id)
            })
            .map(|(index, doc)| (doc.id, index))
            .collect();
        let mut replaced = false;
        for id in items {
            let Some(&index) = positions.get(&id) else {
                continue;
            };
            let Some(path) = self.editor.documents[index].path.clone() else {
                continue;
            };
            let opened = self.editor.documents[index]
                .opened_path
                .as_deref()
                .unwrap_or(&path);
            let from_workspace = self.file_in_workspace(opened) || self.file_in_workspace(&path);
            let file = self.editor.document_path(&path);
            if self.is_protected_config_or_manifest(&path)
                || self.is_protected_config_or_manifest(opened)
                || self.is_protected_config_or_manifest(&file)
            {
                continue;
            }
            let page = pages.remove(&id).flatten();
            let chosen = match page {
                Some(page) => self.matching_file_page(&file, page),
                None => self.file_page_for(&file),
            };
            let Some((plugin, page)) = chosen.filter(|_| self.may_be_file(&path)) else {
                continue;
            };
            if self.escapes_workspace(&plugin, from_workspace, &file) {
                continue;
            }
            let title = self.code_page_title(&plugin, &page, Some(&file));
            let Some(plugins) = self.plugins.as_mut() else {
                break;
            };
            if plugins.pages.full()
                || plugins.pages.file_page(&plugin, &file).is_some()
                || !self.editor.restore_page(index, &title)
            {
                continue;
            }
            plugins.pages.register_tab(id, &plugin, &page, Some(&file));
            self.cancel_load(id);
            self.cancel_format(id);
            self.forget_git_document(id, Some(&path));
            self.activate_page(&plugin, id, true);
            replaced = true;
        }
        if replaced {
            self.lsp_documents_changed();
            self.relayout();
            self.remember_session();
            self.request_redraw();
        }
    }

    /// 文档 `doc` 在现场中记作的文件页面：文件页面标签所示的页面，或者等着换成文件页面的文本
    /// 标签要换成的页面。
    pub(in crate::app) fn session_page(&self, doc: DocumentId) -> Option<FilePage> {
        if let Some(open) = self.plugin_page(doc).filter(|open| open.file.is_some()) {
            return Some((open.plugin.clone(), open.page.clone()));
        }
        self.page_waits.pages.get(&doc).cloned().flatten()
    }
}
