//! 在差异视图中编辑：按键、输入的文字和编辑命令转给源文档。

use std::path::PathBuf;

use super::*;
use crate::app::git::changes::in_document_ending;
use crate::app::input::keyboard::EditorKey;

pub(in crate::app) struct DeferredRevert {
    tab: DocumentId,
    section: Option<u32>,
    path: PathBuf,
    old_path: Option<PathBuf>,
    old: ropey::Rope,
    new: ropey::Rope,
    hunk: usize,
    lines: winc_core::diff::LineHunk,
}

impl DeferredRevert {
    pub(in crate::app) fn new(
        tab: DocumentId,
        section: Option<u32>,
        view: &DiffView,
        hunk: usize,
    ) -> Option<Self> {
        Some(Self {
            tab,
            section,
            path: view.new.path.clone()?,
            old_path: view.old.path.clone(),
            old: view.old.text.clone(),
            new: view.new.text.clone(),
            hunk,
            lines: view.hunks.get(hunk)?.clone(),
        })
    }

    fn still_shown(&self, view: &DiffView) -> bool {
        view.old.path == self.old_path
            && view.old.text == self.old
            && view.new.text == self.new
            && view.hunks.get(self.hunk) == Some(&self.lines)
    }
}

pub(in crate::app) struct DeferredTyping {
    pub(in crate::app) tab: DocumentId,
    pub(in crate::app) section: Option<u32>,
    pub(in crate::app) source: DocumentId,
    pub(in crate::app) path: PathBuf,
    pub(in crate::app) selection: ReadSelection,
    pub(in crate::app) shown: ropey::Rope,
    pub(in crate::app) text: String,
}

fn pending_diff_selection(view: &DiffView) -> Option<ReadSelection> {
    view.read_selection
        .filter(|selection| view.editing.is_none() && view.editable_path(selection.side).is_some())
}

impl App {
    /// 关闭的本机文件没有撤销记录，磁盘内容须与差异一致才写入。`inserted` 取自基准 `base`。
    fn write_closed_diff_hunk(
        &self,
        path: &Path,
        [base, shown]: [&ropey::Rope; 2],
        range: std::ops::Range<usize>,
        inserted: String,
    ) -> Result<Option<ropey::Rope>, String> {
        let mut doc =
            Document::open(DocumentId(u64::MAX), path.to_owned()).map_err(|e| e.to_string())?;
        if doc.text().rope() != Some(shown) {
            return Err(t!("editor-original-changed").to_owned());
        }
        let private = self.is_user_config(path);
        if private
            && let Some(error) =
                crate::app::settings::diagnostics::user_config_encoding_error(doc.encoding)
        {
            return Err(error.to_owned());
        }
        let inserted = in_document_ending(&doc, winc_core::LineEnding::detect(base), inserted);
        replace_lines(&mut doc, range, inserted).map_err(str::to_owned)?;
        let written = if private {
            doc.save_private(None)
        } else {
            doc.save()
        };
        written.map_err(|e| e.to_string())?;
        Ok(doc.text().rope().cloned())
    }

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
        let Some(doc) = self.editor.documents.get(index) else {
            return;
        };
        let (source, Some(path)) = (doc.id, doc.path.clone()) else {
            return;
        };
        let revert = self
            .diff
            .revert_after_load
            .take_if(|step| step.path == path);
        let typed = self
            .diff
            .type_after_load
            .take_if(|step| step.source == source);
        if revert.is_some() || typed.is_some() {
            let apply = |app: &mut Self| {
                let still_target = |app: &Self, tab, section| {
                    app.combined_inside_id() == section
                        && app.editor.active().is_some_and(|d| {
                            d.id == tab
                                && d.diff.as_deref().and_then(|v| v.new.path.as_ref())
                                    == Some(&path)
                        })
                };
                if let Some(revert) = revert
                    && still_target(app, revert.tab, revert.section)
                {
                    let shown = app.editor.active().and_then(|doc| doc.diff.as_deref());
                    let loaded = app.editor.documents[index].text().rope();
                    if loaded == Some(&revert.new) && shown.is_some_and(|v| revert.still_shown(v)) {
                        app.revert_diff_hunk(revert.hunk);
                    } else {
                        app.flash(t!("editor-original-changed"));
                    }
                }
                if let Some(typed) = typed
                    && typed.path == path
                    && app.combined_inside_id() == typed.section
                    && app.editor.active().is_some_and(|doc| {
                        doc.id == typed.tab
                            && doc.diff.as_deref().is_some_and(|view| {
                                view.editable_path(typed.selection.side) == Some(path.as_path())
                                    && pending_diff_selection(view) == Some(typed.selection)
                            })
                    })
                {
                    if app.editor.documents[index].text().rope() == Some(&typed.shown) {
                        app.diff_edit_text(&typed.text);
                    } else {
                        app.flash(t!("editor-original-changed"));
                    }
                }
            };
            if self.combined_active() {
                self.in_combined_current(apply);
            } else {
                apply(self);
            }
        }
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
                // 只有比较两个文件时左侧才可编辑，其余差异总是保存右侧的文件。
                _ if view.file_pair.is_none() => view.editable_path(RIGHT),
                Some(side) => view.editable_path(side),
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
        // Git 差异中修改过右侧代码后，即使焦点离开右侧（如点击左侧、切换标签或执行还原块导致
        // `view.editing` 清空），只要右侧源文档仍在内存中，撤销/重做仍应作用于该文档。
        if matches!(action, Undo | Redo)
            && let Some(path) = self
                .editor
                .active()
                .and_then(|doc| doc.diff.as_deref())
                .filter(|view| view.editing.is_none() && view.file_pair.is_none())
                .and_then(|view| view.editable_path(RIGHT).map(Path::to_owned))
            && self.diff_source(&path, false).is_some()
            && let Some(view) = self.editor.active_mut().and_then(|d| d.diff.as_deref_mut())
        {
            view.editing = Some(RIGHT);
            view.read_selection = None;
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
        let Some(view) = tab.diff.as_deref() else {
            return;
        };
        let Some(selection) = pending_diff_selection(view) else {
            return;
        };
        let (id, Some(path)) = (
            tab.id,
            view.editable_path(selection.side).map(Path::to_owned),
        ) else {
            return;
        };
        let shown = &view.side(selection.side).text;
        let Some(source) = self
            .editor
            .documents
            .iter()
            .find(|d| d.path.as_ref() == Some(&path) && d.is_pending())
            .map(|d| d.id)
        else {
            return;
        };
        let section = self.combined_inside_id();
        match &mut self.diff.type_after_load {
            Some(step)
                if step.tab == id
                    && step.section == section
                    && step.source == source
                    && step.selection == selection
                    && step.shown == *shown
                    && step.path == path =>
            {
                step.text.push_str(text);
            }
            slot => {
                *slot = Some(DeferredTyping {
                    tab: id,
                    section,
                    source,
                    path,
                    selection,
                    shown: shown.clone(),
                    text: text.to_owned(),
                });
            }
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
        let text = view.side(read.side).text.clone();
        let line_col = |pos: usize| {
            let pos = pos.min(text.len_chars());
            let line = text.char_to_line(pos);
            (line, pos - text.line_to_char(line))
        };
        let (anchor, head) = (line_col(read.range.0), line_col(read.range.1));
        let Some(source) = self.diff_source(&path, true) else {
            return;
        };
        if self.editor.documents[source]
            .text()
            .rope()
            .is_none_or(|loaded| !loaded.is_instance(&text) && loaded != &text)
        {
            if let Some(index) = self.editor.active {
                if let Some(view) = self.editor.documents[index].diff.as_deref_mut() {
                    view.read_selection = None;
                }
                self.sync_file_pair(index, true);
                self.sync_diff(index, false);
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

impl App {
    /// 用左侧内容替换右侧第 `hunk` 段改动。
    ///
    /// 文件已打开时修改编辑器中的文档，⌘Z 可撤销，保存仍然可用；未打开时直接写回磁盘，
    /// 不为这一处修改额外打开标签。
    pub(in crate::app) fn revert_diff_hunk(&mut self, hunk: usize) {
        let Some(index) = self.editor.active else {
            return;
        };
        // 点击时看到的是重算之前的各段：重算后同一序号换成了另一段时不替换。
        let drawn = |app: &Self| {
            let view = app.editor.documents[index].diff.as_deref()?;
            view.hunks.get(hunk).cloned()
        };
        let clicked = drawn(self);
        self.sync_diff(index, true);
        if clicked.is_none() || drawn(self) != clicked {
            return;
        }
        let Some(view) = self.editor.documents[index].diff.as_deref() else {
            return;
        };
        if !replaces_hunks(view) {
            self.flash(t!("git-diff-none-at-caret"));
            return;
        }
        let (Some(path), Some(h)) = (view.new.path.clone(), view.hunks.get(hunk).cloned()) else {
            return;
        };
        let inserted = view.old_lines(hunk);
        // 差异右侧显示的那份内容：行号是按它算的。
        let shown = view.new.text.clone();
        let base = view.old.text.clone();
        // 记录该段改动首行与视图顶部的距离，替换后使该行停留在原位置。按改动对齐时其间右侧可能
        // 留空，按滚动位置计算。
        let scroll = self.editor.documents[index].scroll_line;
        let aligned = view.is_aligned();
        let offset = if aligned {
            view.hunk_pos(hunk) - scroll
        } else {
            view.hunk_rows[RIGHT][hunk].start as f64 - view.row_at(RIGHT, scroll)
        };
        let doc_id = self.editor.documents[index].id;
        let fade = DiffFade {
            doc: doc_id,
            left: h.old.clone(),
            right: h.new.start..h.new.start + h.old.len(),
            kind: HunkKind::of(&h),
            clock: Clock::new(REPLACE_FADE),
        };
        match self.diff_source(&path, false) {
            Some(source) => {
                let doc = &mut self.editor.documents[source];
                let inserted =
                    in_document_ending(doc, winc_core::LineEnding::detect(&base), inserted);
                if let Err(reason) = replace_lines(doc, h.new, inserted) {
                    self.flash(reason);
                    return;
                }
                self.sync_diff(index, true);
            }
            // 远端文件在后台读入文档，读好后经文档替换（见 `diff_source_loaded`）。
            None if winc_backend::is_remote(&path) => {
                let section = self.combined_inside_id();
                self.diff.revert_after_load = self.editor.documents[index]
                    .diff
                    .as_deref()
                    .and_then(|view| DeferredRevert::new(doc_id, section, view, hunk));
                self.diff_source(&path, true);
                return;
            }
            None => {
                let written = self.write_closed_diff_hunk(&path, [&base, &shown], h.new, inserted);
                match written {
                    Ok(rope) => {
                        if let Some((view, rope)) =
                            self.editor.documents[index].diff.as_deref_mut().zip(rope)
                        {
                            view.set_new_text(rope);
                        }
                    }
                    Err(e) => {
                        self.notify(NoticeKind::Error, t!("git-diff-revert-failed", error = e));
                        return;
                    }
                }
            }
        }
        // 替换后这些行不再有改动，会被折入「n 行未改动」：只保持这些行及其上下相邻的行展开，
        // 其余仍然折叠；视图位置不变，替换后的行仍在原处。
        if let Some(doc) = self.editor.documents.get_mut(index)
            && let Some(view) = doc.diff.as_deref_mut()
        {
            view.pin_new(fade.right.clone());
            let row = view.row_of_new(fade.right.start) as f64;
            let row = if aligned {
                (view.pos_of(RIGHT, row) - offset).max(0.0)
            } else {
                view.pos_of(RIGHT, (row - offset).max(0.0))
            };
            set_scroll_line(doc, row);
        }
        self.clamp_scroll();
        // 被替换的改动不立即失去颜色，而是在原处淡出；动态效果关闭时不显示淡出。
        self.diff.fade = self
            .clock(REPLACE_FADE)
            .map(|clock| DiffFade { clock, ..fade });
        self.flash(t!("git-change-reverted"));
        self.request_redraw();
    }

    /// 在差异标签中执行「回滚光标处的改动」。
    ///
    /// 光标在右侧时回滚光标所在的改动，否则回滚视口第四行所在的改动。
    pub(in crate::app) fn revert_diff_hunk_here(&mut self) {
        let Some(index) = self.editor.active else {
            return;
        };
        self.sync_diff_source(index);
        let hunk = match self.diff_caret_line(index) {
            Some(_) => self.diff_caret_hunk(),
            None => {
                let doc = &self.editor.documents[index];
                doc.diff
                    .as_deref()
                    .and_then(|v| v.hunk_at_pos(doc.scroll_line.max(0.0) + 3.0))
            }
        };
        match hunk {
            Some(hunk) => self.revert_diff_hunk(hunk),
            None => self.flash(t!("git-diff-none-at-caret")),
        }
    }

    /// 返回右侧光标所在改动的序号；光标不在右侧或不在改动上时为 `None`。
    pub(in crate::app) fn diff_caret_hunk(&self) -> Option<usize> {
        let index = self.editor.active?;
        let view = self.editor.documents[index].diff.as_deref()?;
        if !replaces_hunks(view) {
            return None;
        }
        let line = self.diff_caret_line(index)?;
        view.hunks
            .iter()
            .position(|h| h.new.contains(&line) || (h.new.is_empty() && h.new.start == line))
    }
}
