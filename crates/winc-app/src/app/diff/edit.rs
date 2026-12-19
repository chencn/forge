//! 在差异视图中编辑：按键、输入的文字和编辑命令转给源文档。

use super::*;

use crate::app::input::keyboard::EditorKey;

impl App {
    /// 仅供差异使用、关闭指定标签后不再被任何视图引用的源文档。
    pub(in crate::app) fn unused_diff_documents(&self, closing: &[DocumentId]) -> Vec<DocumentId> {
        let mut sources = self.editor.documents[self.editor.tab_count()..]
            .iter()
            .filter(|doc| !self.editor.has_tab(doc.id) && !closing.contains(&doc.id))
            .filter_map(|doc| Some((doc.path.as_deref()?, doc.id)))
            .collect::<std::collections::HashMap<_, _>>();
        if sources.is_empty() {
            return Vec::new();
        }
        let remains = |id| !closing.contains(&id) || self.editor.panes.elsewhere(id);
        for doc in &self.editor.documents {
            if remains(doc.id)
                && let Some(view) = doc.diff.as_deref()
            {
                for side in [LEFT, RIGHT] {
                    if let Some(path) = view.editable_path(side) {
                        sources.remove(path);
                    }
                }
            }
        }
        if let Some(tab) = self.combined_tab().filter(|tab| remains(tab.doc)) {
            for section in &tab.sections {
                if section.kind != DiffKind::Staged {
                    sources.remove(section.path.as_path());
                }
            }
        }
        self.editor
            .documents
            .iter()
            .filter(|doc| {
                doc.path
                    .as_deref()
                    .is_some_and(|path| sources.get(path) == Some(&doc.id))
            })
            .map(|doc| doc.id)
            .collect()
    }

    /// 替换差异预览会放弃原视图。仍有修改的文档成为普通标签，以便继续编辑和保存。
    pub(in crate::app) fn release_unused_diff_documents(&mut self) {
        if self.closing_pending() {
            return;
        }
        let mut clean = Vec::new();
        for id in self.unused_diff_documents(&[]) {
            if let Some(index) = self.editor.index_of(id) {
                if self.editor.documents[index].is_dirty()
                    || self.editor.documents[index].is_pending()
                {
                    self.editor.bring(index);
                } else {
                    clean.push(id);
                }
            }
        }
        if !clean.is_empty() {
            self.remove_tabs(&clean);
        }
    }

    /// 源文档读好后刷新相关差异，并执行仍对应当前选区的待处理输入。
    pub(in crate::app) fn diff_source_loaded(&mut self, index: usize) {
        let Some(path) = self
            .editor
            .documents
            .get(index)
            .and_then(|d| d.path.clone())
        else {
            return;
        };
        let input = self
            .diff
            .type_after_load
            .take_if(|(_, waiting, _)| *waiting == path);
        let selection = input.as_ref().and_then(|(tab, _, _)| {
            let active = self.editor.active().filter(|doc| doc.id == *tab)?;
            let view = active.diff.as_deref()?;
            let read = view.read_selection?;
            (view.editable_path(read.side) == Some(path.as_path())
                && (view.file_pair.is_none()
                    || self.editor.documents[index].text().rope()
                        == Some(&view.side(read.side).text)))
            .then_some(read)
        });
        let tabs: Vec<DocumentId> = (self.editor.documents.iter())
            .filter(|d| {
                d.diff.as_deref().is_some_and(|view| {
                    [LEFT, RIGHT]
                        .iter()
                        .any(|&side| view.editable_path(side) == Some(path.as_path()))
                })
            })
            .map(|d| d.id)
            .collect();
        for id in tabs {
            if let Some(tab) = self.editor.index_of(id) {
                self.sync_diff_source(tab);
            }
        }
        match self.diff.revert_after_load.take() {
            Some((tab, waiting, hunk)) if waiting == path => {
                if self.editor.active().map(|d| d.id) == Some(tab) {
                    self.revert_diff_hunk(hunk);
                }
            }
            other => self.diff.revert_after_load = other,
        }
        if let (Some((tab, _, text)), Some(selection)) = (input, selection)
            && let Some(view) = self
                .editor
                .active_mut()
                .filter(|doc| doc.id == tab)
                .and_then(|doc| doc.diff.as_deref_mut())
        {
            view.read_selection = Some(selection);
            self.diff_edit_text(&text);
        }
        self.finish_file_transfer(index);
        self.request_redraw();
    }

    /// 把按键交给光标所在侧的文档，返回是否已处理。
    pub(in crate::app) fn diff_edit_key(&mut self, event: &EditorKey, cmd: bool) -> bool {
        if *event.key == Key::Named(NamedKey::Escape) {
            let Some(view) = self.editor.active_mut().and_then(|d| d.diff.as_deref_mut()) else {
                return false;
            };
            if view.read_selection.take().is_some() {
                self.request_redraw();
                return true;
            }
            if view.editing.is_some() {
                view.editing = None;
                self.request_redraw();
                return true;
            }
            return false;
        }
        let control = cmd || (cfg!(target_os = "macos") && self.pointer.modifiers.control_key());
        if edits_text(event, control) {
            self.edit_at_read_caret();
            if let Some(text) = event.text.filter(|t| !t.contains(char::is_control)) {
                self.keep_typed_until_loaded(text);
            }
        } else if self.move_read_caret(event.key, cmd) {
            return true;
        }
        self.in_diff_source(|app| app.on_key_editor(event, cmd))
            .is_some()
    }

    /// 把输入法提交的文字交给光标所在侧的文档，返回是否已处理。
    pub(in crate::app) fn diff_edit_text(&mut self, text: &str) -> bool {
        // 「未提交的更改」：交给当前段；没有当前段时不写进标签（它下面是一个空文档）。
        if self.combined_active() {
            self.in_combined_current(|app| app.diff_edit_text(text));
            return true;
        }
        self.edit_at_read_caret();
        self.keep_typed_until_loaded(text);
        let text = text.to_owned();
        self.in_diff_source(|app| app.run(winc_editor::Command::Insert(text)))
            .is_some()
    }

    /// 光标在差异右侧时，把撤销、剪切、粘贴、保存、行操作等编辑命令交给右侧文档。
    ///
    /// 参与转发的命令由 [`Action::edits_in_diff`] 判定；返回 `None` 表示该命令不由右侧处理。
    pub(in crate::app) fn diff_edit_action(&mut self, action: Action) -> Option<bool> {
        use Action::*;
        if matches!(action, Save | SaveWithoutFormatting)
            && let Some(view) = self.editor.active().and_then(|doc| doc.diff.as_deref())
        {
            let side = view
                .editing
                .or_else(|| view.read_caret().map(|(side, _)| side));
            let path = match side {
                Some(side) => view.editable_path(side),
                None if view.file_pair.is_none() => view.editable_path(RIGHT),
                None => None,
            };
            if let Some(id) = path
                .and_then(|path| self.file_compare_document(path))
                .map(|doc| doc.id)
            {
                self.save_tab(id, action == SaveWithoutFormatting);
            }
            return Some(true);
        }
        // 只读一侧有选区时：复制选中的内容，全选则选中该侧的全部内容。
        if let Some(view) = self.editor.active_mut().and_then(|d| d.diff.as_deref_mut())
            && let Some(selection) = view.read_selection
        {
            match action {
                // 没有选中内容时复制只读光标所在的整行（同编辑区）。
                Copy => {
                    match view.read_selected() {
                        Some(text) => self.set_clipboard(text, false),
                        None => {
                            if let Some((side, pos)) = view.read_caret() {
                                let text = &view.side(side).text;
                                let mut line = text.line(text.char_to_line(pos)).to_string();
                                if !line.ends_with(['\n', '\r']) {
                                    line.push('\n');
                                }
                                self.set_clipboard(line, true);
                            }
                        }
                    }
                    return Some(true);
                }
                SelectAll => {
                    let side = selection.side;
                    let range = (0, view.side(side).text.len_chars());
                    view.read_selection = Some(ReadSelection { side, range });
                    self.request_redraw();
                    return Some(true);
                }
                _ => {}
            }
        }
        if action == Action::JumpToBracket && self.jump_diff_read_bracket() {
            return Some(true);
        }
        if !action.edits_in_diff() {
            return None;
        }
        if opens_file(action) {
            self.edit_at_read_caret();
        }
        self.in_diff_source(|app| app.run_action(action))
    }

    /// 源文件尚在读取时记下输入的文字，读好后写入（见 [`Self::diff_source_loaded`]）。
    fn keep_typed_until_loaded(&mut self, text: &str) {
        let Some(tab) = self.editor.active() else {
            return;
        };
        let Some(view) = tab.diff.as_deref().filter(|view| view.editing.is_none()) else {
            return;
        };
        let (id, Some(path)) = (
            tab.id,
            view.read_selection
                .and_then(|read| view.editable_path(read.side))
                .map(Path::to_owned),
        ) else {
            return;
        };
        let mut documents = self.editor.documents.iter();
        if !documents.any(|d| d.path.as_ref() == Some(&path) && d.is_pending()) {
            return;
        }
        match &mut self.diff.type_after_load {
            Some((tab, waiting, typed)) if *tab == id && *waiting == path => typed.push_str(text),
            slot => *slot = Some((id, path, text.to_owned())),
        }
    }

    /// 差异 `index` 的 `side` 侧是否已有可编辑的源文档。
    pub(super) fn diff_source_open(&mut self, index: usize, side: usize) -> bool {
        let path = (self.editor.documents.get(index))
            .and_then(|d| d.diff.as_deref())
            .and_then(|view| view.editable_path(side).map(Path::to_owned));
        path.and_then(|path| self.diff_source(&path, false))
            .is_some_and(|index| self.editor.documents[index].text_editable())
    }

    /// 在只读光标处开始编辑：按需加载源文档，并恢复该侧的选区。
    pub(in crate::app) fn edit_at_read_caret(&mut self) {
        let Some(view) = self.editor.active().and_then(|d| d.diff.as_deref()) else {
            return;
        };
        let (Some(read), None) = (view.read_selection, view.editing) else {
            return;
        };
        let Some(path) = view.editable_path(read.side).map(Path::to_owned) else {
            return;
        };
        let text = &view.side(read.side).text;
        let shown = view.file_pair.as_ref().map(|_| text.clone());
        let line_col = |pos: usize| {
            let pos = pos.min(text.len_chars());
            let line = text.char_to_line(pos);
            (line, pos - text.line_to_char(line))
        };
        let (anchor, head) = (line_col(read.range.0), line_col(read.range.1));
        let Some(source) = self.diff_source(&path, true) else {
            return;
        };
        if let Some(shown) = shown
            && self.editor.documents[source].text().rope() != Some(&shown)
        {
            if let Some(index) = self.editor.active {
                self.sync_file_pair(index, true);
            }
            self.flash(t!("editor-compare-changed"));
            return;
        }
        let doc = &mut self.editor.documents[source];
        let at = |(line, col)| doc.text().line_col_to_pos(line, col);
        let selection = Selection::new(at(anchor), at(head));
        doc.collapse_selections();
        doc.selection = selection;
        doc.goal_cell = None;
        if let Some(view) = self.editor.active_mut().and_then(|d| d.diff.as_deref_mut()) {
            view.editing = Some(read.side);
            view.read_selection = None;
        }
    }
}

/// 是否要在只读光标处先加载源文档，以修改文字或添加光标。
fn opens_file(action: Action) -> bool {
    use Action::*;
    !matches!(
        action,
        Save | SaveWithoutFormatting
            | Undo
            | Redo
            | Copy
            | SelectAll
            | CursorLineStart
            | CursorLineEnd
            | CursorParagraphUp
            | CursorParagraphDown
            | SelectParagraphUp
            | SelectParagraphDown
            | ExpandSelection
            | ShrinkSelection
            | SelectLine
            | RemoveSecondaryCursors
            | CursorUndo
            | CursorRedo
            | JumpToBracket
    )
}
