//! 差异中的查找：在差异某一侧的文本中查找，不为此打开右侧的工作区文件。替换修改工作区文件，
//! 在该文件的文档中进行（见 [`App::in_diff_replace`]）。

use super::*;

use crate::app::scroll::set_scroll_line;

impl App {
    /// 是否可以在当前标签中替换：右侧没有对应工作区文件的差异（例如从 Git 日志打开的提交）、
    /// 「未提交的更改」、只读的表格预览和插件页面不能替换。
    pub(crate) fn can_replace(&self) -> bool {
        if self.table_find_subject() || self.searches_page() {
            return false;
        }
        let snapshot = (self.editor.active())
            .and_then(|doc| doc.diff.as_deref())
            .is_some_and(|view| {
                view.editable_path(
                    view.editing
                        .or_else(|| view.read_caret().map(|(side, _)| side))
                        .unwrap_or(RIGHT),
                )
                .is_none()
            });
        !snapshot && !self.combined_active() && !self.preview_has_focus()
    }

    /// 当前标签是否为可编辑的差异：替换在右侧对应的工作区文件中进行（见
    /// [`App::in_diff_replace`]）。
    pub(in crate::app) fn editable_diff_active(&self) -> bool {
        self.diff_active() && self.can_replace()
    }

    /// 返回差异中正在编辑的源文档。
    pub(crate) fn diff_editing_doc(&self, view: &DiffView) -> Option<&Document> {
        self.file_compare_document(view.editing_path()?)
    }

    /// 在差异中推进一个时间片的查找，返回（差异标签的标识，查找的起点所在的选区），当前标签不是
    /// 差异时返回 `None`。
    ///
    /// 查找的是差异中该侧的文字，右侧是工作区文件时同样不为此打开文件。查找光标或选区所在的一侧，
    /// 尚未在任一侧放置光标时查找右侧，右侧不存在（文件已删除）时查找左侧。起点是该侧的选区，
    /// 光标在右侧文件中时是该文件的选区，都没有时是该侧窗口顶部一行的行首。所查的一侧变化时，
    /// 等待中的跳转作废。
    pub(in crate::app) fn update_diff_find(&mut self) -> Option<(DocumentId, Selection)> {
        // 「未提交的更改」查的是各段接成的快照。
        if self.combined_active() {
            return self.update_combined_find();
        }
        let index = self.editor.active?;
        let doc = &self.editor.documents[index];
        let view = doc.diff.as_deref()?;
        let read = view.read_selection.filter(|s| !view.side(s.side).missing);
        let side = read
            .map(|s| s.side)
            .or(view.editing)
            .unwrap_or(if view.new.missing { LEFT } else { RIGHT });
        let selection = match (read, self.diff_editing_doc(view)) {
            (Some(read), _) => Selection::new(read.range.0, read.range.1),
            (None, Some(source)) => source.selection,
            (None, None) => {
                let line = self.diff_top_line(index, side);
                Selection::point(view.side(side).text.line_to_char(line))
            }
        };
        if self.bars.search.snapshot_side(doc) != Some(side) {
            self.bars.find.pending_jump = None;
        }
        let text = view.side(side);
        self.bars
            .search
            .update_snapshot(doc, side, text.revision(), &text.text);
        Some((doc.id, selection))
    }

    /// 选中第 `side` 侧位置 `start..end`（字符偏移）的匹配并滚动到可见位置，匹配位于折叠的
    /// 未改动段内时先展开该段。
    ///
    /// 右侧的文件已打开且差异显示的正是它的内容时，匹配选在该文件的文档中，否则是该侧的只读
    /// 选区，不为此打开文件。
    pub(in crate::app) fn reveal_diff_match(&mut self, side: usize, start: usize, end: usize) {
        if self.combined_active() {
            self.combined_reveal_match(start, end);
            return;
        }
        let tab_width = self.editor.active_tab_width();
        let Some(index) = self.editor.active else {
            return;
        };
        let Some(line) = (self.editor.documents[index].diff.as_deref())
            .map(|view| view.side(side).text.char_to_line(start))
        else {
            return;
        };
        // 匹配所在行的外层块固定在顶部时，匹配需要位于这些固定行之下。
        let sticky = self.diff_sticky_depth(index, side, line);
        let source = self.diff_shown_source(index, side);
        let Some(doc) = self.editor.active_mut() else {
            return;
        };
        let Some(view) = doc.diff.as_deref_mut() else {
            return;
        };
        let text = &view.side(side).text;
        let (line, col) = text.pos_to_line_col(start);
        let last_line = text.line_of(end.saturating_sub(1).max(start));
        let layout = DiffLayout::for_view(
            self.metrics.cell,
            self.diff.split_share,
            self.config.line_numbers != Some(false),
            view,
            self.git.status.as_ref(),
            self.git.commit.staging(),
        );
        let parts = diff_parts(self.layout.editor, view, layout);
        let pane = parts.panes[side].text;
        let at = |col| {
            self.metrics
                .text_x(0.0)
                .x(view.row_x_units(side, line, col, tab_width))
        };
        let x = at(col);
        // 跨行的匹配只按第一行计算右端。
        let end_col = match text.pos_to_line_col(end) {
            (end_line, end_col) if end_line == line => end_col,
            _ => text.line(line).len_chars(),
        };
        let x_end = at(end_col).max(x + self.metrics.cell);
        let visible = f64::from(parts.body.h / self.fonts.line_height);
        let covered = if self.layout.search.x < pane.right() && self.layout.search.h > 0.0 {
            f64::from((self.layout.search.bottom() - parts.body.y) / self.fonts.line_height)
        } else {
            0.0
        };

        view.editing = source.map(|_| side);
        view.read_selection = source.is_none().then_some(ReadSelection {
            side,
            range: (start, end),
        });
        view.reveal_line(side, line);
        view.reveal_line(side, last_line);
        let row = view.row_of_col(side, line, col) as f64;
        let (row, top) = if view.shares_scroll() {
            (view.pos_of(side, row), doc.scroll_line)
        } else {
            (row, view.side_scroll(side, doc.scroll_line, visible))
        };
        let wrapping = view.is_wrapping();
        if row < top + covered.max(sticky) || row + 1.0 > top + visible {
            let top = (row - visible / 2.0).max(0.0);
            let row = if view.shares_scroll() {
                top
            } else {
                view.pos_of_top(side, top, visible)
            };
            view.focus = None;
            set_scroll_line(doc, row);
        }
        if !wrapping {
            let width = (pane.w - 2.0 * DIFF_TEXT_PAD).max(self.metrics.cell);
            if x < doc.scroll_x || x_end > doc.scroll_x + width {
                // 匹配的起点放在中间；匹配较长时右移到能显示其末端，但不越过起点。
                let centered = (x - width / 2.0).max(0.0);
                doc.scroll_x = centered.max(x_end - width).min(x);
            }
        }
        if let Some(source) = source {
            let doc = &mut self.editor.documents[source];
            doc.collapse_selections();
            doc.selection = Selection::new(start, end);
            doc.goal_cell = None;
        }
        self.clamp_scroll();
        self.request_redraw();
    }

    /// 在光标所在的一侧执行替换。没有光标时从右侧视口的第一行开始。
    /// 该侧没有可编辑的源文档或文档尚未读好时返回 `None`。
    pub(in crate::app) fn in_diff_replace<R>(
        &mut self,
        f: impl FnOnce(&mut App) -> R,
    ) -> Option<R> {
        let index = self.editor.active?;
        let view = self.editor.documents[index].diff.as_deref()?;
        let side = view
            .editing
            .or_else(|| view.read_caret().map(|(side, _)| side))
            .unwrap_or(RIGHT);
        view.editable_path(side)?;
        if view.editing.is_none() {
            if view.read_selection.is_none() {
                let line = self.diff_top_line(index, side);
                if let Some(view) = self.editor.documents[index].diff.as_deref_mut() {
                    let pos = view.side(side).text.line_to_char(line);
                    view.read_selection = Some(ReadSelection {
                        side,
                        range: (pos, pos),
                    });
                }
            }
            self.edit_at_read_caret();
        }
        self.in_diff_source(f)
    }

    /// 返回差异 `index` 右侧文件已打开的文档下标，且差异右侧显示的正是该文档当前的内容。
    fn diff_shown_source(&self, index: usize, side: usize) -> Option<usize> {
        let view = self.editor.documents.get(index)?.diff.as_deref()?;
        let doc = self.file_compare_document(view.editable_path(side)?)?;
        let shown = match &view.file_pair {
            Some(pair) => pair.versions[side] == Some((doc.id, doc.revision)),
            None => view.source == Some(doc.revision),
        };
        if shown {
            self.editor.index_of(doc.id)
        } else {
            None
        }
    }
}
