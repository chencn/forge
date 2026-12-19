//! 书签的界面命令：切换、跳转到上一个或下一个、列出全部、清除。
//!
//! 书签按文件保存：关闭标签、退出程序后再次打开该文件，书签仍然存在；
//! 一个工作区目录的书签随该目录的现场保存。数据结构见 `winc_editor::bookmarks`。
//! 列出书签时列出整个工作区的书签，包括未打开的文件，切换、跳转和清除只作用于当前文档。

use std::hash::{Hash, Hasher};

use winc_i18n::t;

use super::*;
use crate::app::editor::definition::{Place, PlacesKind};

impl App {
    /// 切换光标所在行的书签（`⌥⌘K`）：没有则添加，已有则移除。
    ///
    /// 当前标签不显示文本，或是不对应文件的输出标签时不做任何事。
    pub(in crate::app) fn toggle_bookmark(&mut self) {
        self.apply_bookmark(None);
    }

    /// 添加（`on` 为真）或删除光标所在行的书签；对应菜单里的「添加书签」「删除书签」。
    pub(in crate::app) fn set_bookmark(&mut self, on: bool) {
        self.apply_bookmark(Some(on));
    }

    /// 让光标所在行的书签变成 `want`（`None` 表示切换）：已经是这样时不做任何事，否则切换并在
    /// 状态栏提示。
    ///
    /// 当前标签不显示文本，或是不对应文件的输出标签时不做任何事。
    fn apply_bookmark(&mut self, want: Option<bool>) {
        let Some(doc) = self.editor.active_mut() else {
            return;
        };
        if !doc.shows_text() || doc.title.is_some() {
            return;
        }
        if let Some(on) = want {
            let line = doc.text().line_of(doc.selection.head);
            if doc.bookmarks().lines().contains(&line) == on {
                return;
            }
        }
        let on = doc.toggle_bookmark();
        self.flash(if on {
            t!("editor-bookmark-added")
        } else {
            t!("editor-bookmark-removed")
        });
        self.request_redraw();
    }

    /// 跳转到光标之后（`forward` 为真）或之前的书签；越过最后一个或第一个书签时回绕到另一端。
    ///
    /// 当前文档没有书签时在状态栏提示。
    pub(in crate::app) fn cycle_bookmark(&mut self, forward: bool) {
        let Some(doc) = self.editor.active() else {
            return;
        };
        let line = doc.text().line_of(doc.selection.head);
        let target = if forward {
            doc.bookmarks().next(line)
        } else {
            doc.bookmarks().previous(line)
        };
        match target {
            Some(target) => self.jump_to(target, 0, 0),
            None => self.flash(t!("editor-bookmark-none")),
        }
    }

    /// 在位置浮窗中列出整个工作区的书签（`⌥⌘L`），当前文档的书签在前（见
    /// [`App::bookmark_places`]）。
    ///
    /// 输入内容可筛选，回车打开选中的书签所在的文件并跳转到该行。哪里都没有书签时在状态栏提示。
    pub(in crate::app) fn list_bookmarks(&mut self) {
        let Some(doc) = self.editor.active() else {
            return;
        };
        let items = self.bookmark_places(Some(doc.id));
        if items.is_empty() {
            self.flash(t!("editor-bookmark-none-workspace"));
            return;
        }

        self.show_places(PlacesKind::Bookmarks, String::new(), items);
        self.request_redraw();
    }

    /// 清除当前文档的全部书签（`⌘K ⌥⌘K`），并在状态栏提示清除的数量。
    pub(in crate::app) fn clear_bookmarks(&mut self) {
        let Some(doc) = self.editor.active_mut() else {
            return;
        };
        let count = doc.bookmark_lines().len();
        if count == 0 {
            self.flash(t!("editor-bookmark-none"));
            return;
        }
        doc.clear_bookmarks();
        self.flash(t!("editor-bookmark-cleared", count = count));
        self.request_redraw();
    }

    /// 返回整个工作区的书签，供位置浮窗和辅助栏列出。
    ///
    /// 包括本窗口中各个已打开文档的书签（按当前的行号）和本工作区中未打开的文件保存在现场里的
    /// 书签（[`winc_editor::Editor::bookmarks`]），不读取文件。文档 `first` 的书签排在最前，
    /// 其余按路径排列，同一文件内按行号排列。未命名的文档只在它是 `first` 时列出，其条目的路径
    /// 为空。没有读入文字的文件，条目没有预览。
    pub(in crate::app) fn bookmark_places(&self, first: Option<DocumentId>) -> Vec<Place> {
        let mut all = self.editor.all_bookmarks();
        let mut places = Vec::new();
        if let Some(doc) = first.and_then(|id| self.editor.document(id)) {
            match &doc.path {
                Some(path) => {
                    if let Some(marks) = all.remove(path) {
                        self.push_bookmarks(&mut places, path, marks.lines());
                    }
                }
                None => places.extend(doc.bookmark_lines().iter().map(|&line| Place {
                    path: PathBuf::new(),
                    relative: doc.name().into_owned(),
                    line,
                    col: None,
                    protocol_range: None,
                    preview: doc.bookmark_preview(line),
                    marks: Vec::new(),
                })),
            }
        }
        for (path, marks) in &all {
            self.push_bookmarks(&mut places, path, marks.lines());
        }
        places
    }

    /// 把文件 `path` 中第 `lines` 各行的书签加入 `places`。文件已打开且读入了文字时取该行作为
    /// 预览，否则预览为空。
    fn push_bookmarks(&self, places: &mut Vec<Place>, path: &Path, lines: &[usize]) {
        let relative = match self.editor.workspace.as_ref() {
            Some(workspace) => workspace.labelled_path(path),
            None => winc_editor::display_name(path).into_owned(),
        };
        let doc = (self.editor.documents.iter()).find(|doc| {
            doc.path.as_deref() == Some(path) && doc.unsupported.is_none() && !doc.is_pending()
        });
        places.extend(lines.iter().map(|&line| {
            Place {
                path: path.to_path_buf(),
                relative: relative.clone(),
                line,
                col: None,
                protocol_range: None,
                preview: doc
                    .map(|doc| doc.bookmark_preview(line))
                    .unwrap_or_default(),
                marks: Vec::new(),
            }
        }));
    }

    /// 返回整个工作区书签的摘要：书签增删、移动，或有书签的已打开文档修改了文字（预览随之改变）
    /// 之后，摘要不同。辅助栏据此判断是否重新列出，每次唤醒时调用，因此不分配内存。
    pub(in crate::app) fn bookmarks_digest(&self) -> u64 {
        let mut hasher = std::hash::DefaultHasher::new();
        for (path, marks) in &self.editor.bookmarks {
            path.hash(&mut hasher);
            marks.lines().hash(&mut hasher);
        }
        for doc in &self.editor.documents {
            if doc.bookmark_lines().is_empty() {
                continue;
            }
            doc.id.hash(&mut hasher);
            doc.revision.hash(&mut hasher);
            doc.path.hash(&mut hasher);
            doc.bookmark_lines().hash(&mut hasher);
        }
        hasher.finish()
    }

    /// 打开书签所在的文件 `path`（已打开时切换过去）并跳转到第 `line` 行（从 0 起），不选中
    /// 文字。路径为空的是未命名文档 `first` 的书签，在该文档中跳转。
    ///
    /// 未打开的文件在保存书签之后可能变短，行号超出末尾时停在最后一行。
    pub(in crate::app) fn open_bookmark(
        &mut self,
        first: Option<DocumentId>,
        path: &Path,
        line: usize,
    ) {
        if !path.as_os_str().is_empty() {
            self.open_path_then(path, move |app| app.jump_to(line, 0, 0));
            return;
        }
        let Some(index) = first.and_then(|id| self.editor.index_of(id)) else {
            return;
        };
        self.activate_tab(index);
        self.jump_to(line, 0, 0);
    }
}
