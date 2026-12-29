//! 结果对应的文档：只在打开的文件中搜索时（「包含」右端的开关）收集打开的文档，并按结果的键找回
//! 已打开的文档。未命名的文档在结果中以键（[`winc_editor::untitled_key`]）区分，打开、替换、取
//! 一行文字都按文档处理，不访问磁盘。

use std::path::{Path, PathBuf};

use ropey::Rope;
use winc_editor::{Document, Untitled, untitled_id};

use super::*;

impl App {
    /// 是否只在打开的文件中搜索：打开了「包含」右端的开关，或者没有打开目录。
    pub(crate) fn searches_open_only(&self) -> bool {
        self.panels.global.open_only || self.editor.workspace.is_none()
    }

    /// 返回只在打开的文件中搜索时（[`App::searches_open_only`]）的范围：有路径的文档（有未保存
    /// 修改时附带当前内容）和未命名的文档。终端、差异、日志、输出等不是文件内容的标签不在其中。
    ///
    /// 内容共享持有，不复制；耗时与打开的标签数有关。
    pub(in crate::app::workspace) fn open_search_documents(
        &self,
    ) -> (Vec<(PathBuf, Option<Rope>)>, Vec<Untitled>) {
        let mut files = Vec::new();
        let mut untitled = Vec::new();
        let docs = self.editor.documents.iter();
        for doc in docs.filter(|d| !d.terminal && d.title.is_none() && d.edits_text()) {
            match &doc.path {
                Some(path) => {
                    let rope = doc.is_dirty().then(|| doc.text().rope().cloned());
                    files.push((path.clone(), rope.flatten()));
                }
                None => {
                    if let Some(text) = doc.text().rope() {
                        let name = doc.name().into_owned();
                        let text = text.clone();
                        untitled.push(Untitled {
                            id: doc.id,
                            name,
                            text,
                        });
                    }
                }
            }
        }
        (files, untitled)
    }

    /// 返回结果的键 `path` 对应的已打开文档：未命名的文档按键换回的标识找，其余按路径（含解开符号
    /// 链接后的文档路径）找；尚未读取的不算，它的内容以磁盘为准。
    pub(in crate::app) fn document_at(&mut self, path: &Path) -> Option<&mut Document> {
        let index = self.result_document_index(path)?;
        self.editor.documents.get_mut(index)
    }

    /// 同 [`App::document_at`]，只读。
    pub(in crate::app) fn result_document(&self, path: &Path) -> Option<&Document> {
        let index = self.result_document_index(path)?;
        self.editor.documents.get(index)
    }

    /// 返回结果的键 `path` 对应的已打开文档序号；先按原路径直接匹配，未命中且存在同名已打开文档时再
    /// 按 [`winc_editor::Editor::document_path`] 解开符号链接匹配。
    pub(in crate::app) fn result_document_index(&self, path: &Path) -> Option<usize> {
        let id = untitled_id(path);
        let docs = &self.editor.documents;
        if let Some(index) = docs.iter().position(|d| is_result_of(d, path, id)) {
            return Some(index);
        }
        if id.is_some() || winc_backend::is_remote(path) {
            return None;
        }
        let name = path.file_name()?;
        let has_same_name = docs.iter().any(|d| {
            !d.is_pending()
                && d.path
                    .as_deref()
                    .and_then(Path::file_name)
                    .is_some_and(|n| n == name)
        });
        if !has_same_name {
            return None;
        }
        let resolved = self.editor.document_path(path);
        docs.iter().position(|d| is_result_of(d, &resolved, None))
    }

    /// 返回重新搜索结果中的 `path` 时按哪份内容搜索：未命名的文档总是内存中的内容，其余只在有
    /// 未保存的修改时用内存中的内容（[`App::dirty_rope`]），否则为 `None`，读磁盘。
    pub(super) fn result_rope(&self, path: &Path) -> Option<Rope> {
        let doc = self.result_document(path)?;
        (untitled_id(path).is_some() || doc.is_dirty())
            .then(|| doc.text().rope().cloned())
            .flatten()
    }

    /// 切换到结果中未命名文档（键为 `path`）的标签，再执行 `then`；文档已经关闭时把它移出结果。
    pub(super) fn open_untitled_result(&mut self, path: &Path, then: impl FnOnce(&mut App)) {
        let index = untitled_id(path).and_then(|id| self.editor.index_of(id));
        let Some(index) = index else {
            self.panels.global.engine.remove_file(path);
            self.panels.global.rebuild_rows();
            return;
        };
        self.activate_tab(index);
        then(self);
    }

    /// 返回有未保存修改的文档的路径和当前内容（rope 共享持有，不复制），项目搜索据此按内存中的
    /// 内容搜索这些文件。
    ///
    /// 未命名的文档不在其中。
    pub(in crate::app) fn dirty_ropes(&self) -> Vec<(PathBuf, Rope)> {
        self.editor
            .documents
            .iter()
            .filter(|d| d.is_dirty())
            .filter_map(|d| Some((d.path.clone()?, d.text().rope()?.clone())))
            .collect()
    }

    /// 返回路径为 `path`、有未保存修改的文档的当前内容；没有这样的文档时返回 `None`。
    pub(in crate::app) fn dirty_rope(&self, path: &Path) -> Option<Rope> {
        let doc = self.result_document(path)?;
        doc.is_dirty().then(|| doc.text().rope().cloned()).flatten()
    }
}

/// 文档 `doc` 是否是结果的键 `path` 对应的文档；`id` 是键换回的未命名文档的标识。尚未读取的
/// 文档不算。
fn is_result_of(doc: &Document, path: &Path, id: Option<winc_editor::DocumentId>) -> bool {
    let same = match id {
        Some(id) => doc.id == id,
        None => doc.path.as_deref() == Some(path),
    };
    same && !doc.is_pending()
}
