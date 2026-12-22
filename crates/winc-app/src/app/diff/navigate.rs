//! 差异中的导航：转到定义、查找用法，以及转到符号用到的光标位置。
//!
//! 光标在右侧、右侧是工作区中的文件时，导航交给该文件的文档（[`App::in_diff_navigation`]）：
//! 语言服务和按文字查找都与在编辑器中相同；结果在同一文件中时差异滚动到该处，在其他文件中时
//! 打开那个文件。光标在只读的一侧（`HEAD`、暂存区、历史版本）时，按光标处的名字在项目中查找。
//! 「未提交的更改」按当前段处理。

use winc_syntax::Language;

use super::*;

impl App {
    /// 当前标签是差异时，在光标处转到定义（`references` 为假）或查找用法，返回真；不是差异时
    /// 返回假。
    pub(in crate::app) fn navigate_in_diff(&mut self, references: bool) -> bool {
        if self.combined_active() {
            self.in_combined_current(|app| app.navigate_in_diff(references));
            return true;
        }
        let Some(view) = self.editor.active().and_then(|d| d.diff.as_deref()) else {
            return false;
        };
        let on_file = view
            .editing
            .or_else(|| view.read_caret().map(|(side, _)| side))
            .is_some_and(|side| view.editable_path(side).is_some());
        let run = |app: &mut App| match references {
            true => app.find_references(),
            false => app.go_to_definition(),
        };
        if on_file && self.in_diff_navigation(run).is_some() {
            return true;
        }
        if let Some((name, language)) = self.diff_read_name() {
            match references {
                true => self.references_of(&name),
                false => self.definition_by_name(name, language),
            }
        }
        true
    }

    /// 以差异右侧文件的文档为当前文档运行 `f`（转到定义、查找用法，及其后到达的结果）。右侧不是
    /// 工作区中的文件，或光标在左侧时不运行，返回 `None`。
    ///
    /// 文件未打开时在后台打开，光标放到差异中的相同位置。`f` 之后仍在该文档中时（跳到同一文件中
    /// 的定义、列出用法）换回差异，差异滚动到光标处；`f` 打开了其他文件时停在那里。差异中没有
    /// 名字处的提示所挂的位置，提示改在状态栏显示。
    pub(in crate::app) fn in_diff_navigation<R>(
        &mut self,
        f: impl FnOnce(&mut App) -> R,
    ) -> Option<R> {
        let index = self.editor.active?;
        let id = self.editor.documents[index].id;
        self.edit_at_read_caret();
        let path = self.editor.documents[index]
            .diff
            .as_deref()?
            .editing_path()?
            .to_owned();
        let source = self.diff_source(&path, true)?;
        let source_id = self.editor.documents[source].id;
        self.editor.active = Some(source);
        let result = f(self);
        if self.editor.active().map(|d| d.id) == Some(source_id)
            && let Some(index) = self.editor.index_of(id)
        {
            self.editor.active = Some(index);
            // 列出的定义、用法属于差异：面板随差异留着，不当作换了标签而关闭。
            if self.overlays.picker.doc == Some(source_id) {
                self.overlays.picker.doc = Some(id);
            }
            let hint =
                (self.jumps.name_hint).take_if(|hint| hint.doc == source_id && hint.card.is_none());
            if let Some(hint) = hint {
                self.flash(hint.text);
            }
            self.relayout();
            self.sync_diff_source(index);
            self.diff_caret_visible(index);
        }
        self.reset_blink();
        self.request_redraw();
        Some(result)
    }

    /// 在当前标签的差异中运行 `f`：「未提交的更改」换入当前段运行，没有当前段时为 `None`。
    pub(in crate::app) fn in_active_diff<R>(&mut self, f: impl FnOnce(&mut App) -> R) -> Option<R> {
        match self.combined_active() {
            true => self.in_combined_current(f),
            false => Some(f(self)),
        }
    }

    /// 当前标签的差异：普通的差异标签，或「未提交的更改」的当前段（该段还没比较好时没有）。
    pub(in crate::app) fn active_diff_view(&self) -> Option<&DiffView> {
        if let Some(view) = self.editor.active().and_then(|d| d.diff.as_deref()) {
            return Some(view);
        }
        let tab = self.combined_tab().filter(|_| self.combined_active())?;
        match &tab.sections.get(tab.current?)?.body {
            crate::app::git::combined::Body::Ready(view) => Some(view),
            _ => None,
        }
    }

    /// 差异的光标在右侧文件中时，返回该文件的文档（不为此打开文件）。
    pub(in crate::app) fn diff_navigation_doc(&self) -> Option<&Document> {
        self.diff_editing_doc(self.active_diff_view()?)
    }

    /// 导航的结果到达时核对的当前位置：（文档，光标）。差异的光标在右侧文件中时取该文件的文档，
    /// 与从差异中发起时记下的一致（见 [`App::in_diff_navigation`]）。
    pub(in crate::app) fn navigation_here(&self) -> Option<(DocumentId, usize)> {
        let doc = self
            .diff_navigation_doc()
            .or_else(|| self.editor.active())?;
        Some((doc.id, doc.selection.head))
    }

    /// 差异中光标在窗口中的位置：横坐标和所在显示行的顶边（逻辑像素），行的位置算法同差异的
    /// 绘制；没有光标或光标不在可见的行上时为 `None`。列出的位置挂在这里（见
    /// `App::anchor_point`）。自动换行时横坐标取该行开头。
    pub(crate) fn diff_caret_point(&self) -> Option<(f32, f32)> {
        let doc = self.editor.active()?;
        let view = doc.diff.as_deref()?;
        let (side, line, col) = if let Some(side) = view.editing {
            let source = self.diff_editing_doc(view)?;
            let (line, col) = source.text().pos_to_line_col(source.selection.head);
            (side, line, col)
        } else {
            let (side, pos) = view.read_caret()?;
            let (line, col) = view.side(side).text.pos_to_line_col(pos);
            (side, line, col)
        };
        let parts = self.diff_parts(view);
        let lh = self.fonts.line_height;
        let pos = doc.scroll_line.max(0.0);
        let row = view.row_of_col(side, line, col) as f64;
        let top = if view.is_unified() {
            view.unified_map().pos_of(side, row) - pos
        } else if view.aligned {
            view.unified_map().aligned_pos(side, row) - pos
        } else {
            row - view.side_scroll(side, pos, f64::from(parts.body.h / lh))
        };
        let y = parts.body.y + top as f32 * lh;
        let units = view.row_x_units(side, line, col, self.editor.active_tab_width());
        let x = parts.panes[side].text.x + DIFF_TEXT_PAD - doc.scroll_x;
        let shown = y >= parts.body.y && y + lh <= parts.body.bottom();
        shown.then_some((self.metrics.text_x(x).x(units), y))
    }

    /// 当前标签是否为右侧显示文件 `path` 的差异。
    pub(in crate::app) fn diff_shows(&self, path: &Path) -> bool {
        self.active_diff_view()
            .is_some_and(|view| view.new.path.as_deref() == Some(path))
    }

    /// 差异中光标所在的一侧和行：光标在右侧文件中时取该文件的光标，否则取只读光标；都没有时
    /// 取右侧（右侧为空时取左侧）窗口顶部的一行。
    pub(in crate::app) fn diff_caret_place(&self) -> Option<(usize, usize)> {
        let index = self.editor.active?;
        let view = self.editor.documents[index].diff.as_deref()?;
        if let Some(side) = view.editing
            && let Some(line) = self.diff_caret_line(index)
        {
            return Some((side, line));
        }
        if let Some((side, pos)) = view.read_caret() {
            return Some((side, view.side(side).text.char_to_line(pos)));
        }
        let side = if view.new.text.len_chars() > 0 {
            RIGHT
        } else {
            LEFT
        };
        Some((side, self.diff_top_line(index, side)))
    }

    /// 选中差异第 `side` 侧第 `line` 行第 `col` 列起的 `len` 个字符，并滚动到可见：右侧是工作区
    /// 中的文件时选在该文件的文档中，否则用只读一侧的选区。
    pub(in crate::app) fn diff_select(
        &mut self,
        side: usize,
        (line, col): (usize, usize),
        len: usize,
    ) {
        let Some(view) = self.editor.active_mut().and_then(|d| d.diff.as_deref_mut()) else {
            return;
        };
        let text = &view.side(side).text;
        let line = line.min(text.len_lines().saturating_sub(1));
        let start = (text.line_to_char(line) + col).min(text.len_chars());
        let range = (start, (start + len).min(text.len_chars()));
        view.editing = None;
        view.read_selection = Some(ReadSelection { side, range });
        if view.editable_path(side).is_some()
            && self
                .in_diff_navigation(|app| app.jump_to(line, col, len))
                .is_some()
        {
            return;
        }
        self.diff_read_caret_visible(0.0);
        self.reset_blink();
        self.request_redraw();
    }

    /// 第 `side` 侧第 `line` 行滚动到可见：所在行被折叠时先展开。
    pub(in crate::app) fn diff_reveal(&mut self, side: usize, line: usize) {
        if let Some(index) = self.editor.active {
            self.diff_scroll_to(index, side, (line, 0), 0);
            self.request_redraw();
        }
    }

    /// 差异中只读光标处的名字（有选区时为选中的文字）和所在一侧的语言；不在名字上时在状态栏
    /// 提示并返回 `None`。
    fn diff_read_name(&mut self) -> Option<(String, &'static Language)> {
        let view = self.editor.active().and_then(|d| d.diff.as_deref())?;
        let (side, pos) = view.read_caret()?;
        let language = view.side(side).highlighter.language();
        let word = match view.read_selected().filter(|text| !text.is_empty()) {
            Some(selected) => selected,
            None => {
                let text = &view.side(side).text;
                let line = text.char_to_line(pos);
                let chars: Vec<char> = text.line(line).chars().collect();
                let range = language.name_range(&chars, pos - text.line_to_char(line));
                range.map(|r| chars[r].iter().collect()).unwrap_or_default()
            }
        };
        if language.is_name(&word) {
            Some((word, language))
        } else {
            self.flash(t!("editor-definition-no-name"));
            None
        }
    }
}
