//! 差异标签中的鼠标操作：右键菜单、点击、拖选、列选择，以及判断鼠标下方是哪一侧的文字。

use super::*;

/// 拖选中的差异：所在的区域、差异，能否继续上下滚动，以及横向滚动的位置（见
/// [`App::diff_drag_autoscrolling`]）。
pub(in crate::app) struct DragView<'a> {
    pub area: Rect,
    pub view: &'a DiffView,
    /// 还能向上滚动。
    pub up: bool,
    /// 还能向下滚动。
    pub down: bool,
    pub scroll_x: f32,
}

impl App {
    /// 处理差异文字上的右键点击，返回差异标签以及是否为可编辑的右侧，不在文字上时返回 `None`。
    ///
    /// 点在选区外时先把光标移到点击处，点在选区内时保留选区，菜单作用于该选区。右侧的文件未打开
    /// 时光标同样是只读光标，不为此打开文件：剪切、粘贴等修改时才打开（见
    /// [`App::edit_at_read_caret`]）。
    pub(in crate::app) fn diff_context_target(
        &mut self,
        x: f32,
        y: f32,
    ) -> Option<(DocumentId, bool)> {
        if !self.over_diff_text(x, y) {
            return None;
        }
        let index = self.editor.active?;
        let id = self.editor.documents[index].id;
        self.set_focus(Focus::Editor);
        self.ime.preedit.clear();
        let editable_side = self.diff_editable_side_at(x, y);
        let editable = editable_side.is_some();
        if !editable_side.is_some_and(|side| self.diff_source_open(index, side)) {
            let view = self.editor.documents[index].diff.as_deref()?;
            let side = self.diff_text_side_at(view, x, y);
            let pos = self.diff_read_pos_at(side, x, y);
            let view = self.editor.documents[index].diff.as_deref_mut()?;
            view.editing = None;
            if let Some(pos) = pos {
                let inside = view.read_selection.is_some_and(|s| {
                    let (a, b) = s.range;
                    s.side == side && (a.min(b)..=a.max(b)).contains(&pos)
                });
                if !inside {
                    let range = (pos, pos);
                    view.read_selection = Some(ReadSelection { side, range });
                }
            }
            self.reset_blink();
            self.request_redraw();
            return Some((id, editable));
        }
        let side = editable_side?;
        let (source, pos) = self.diff_pos_at(side, x, y, false)?;
        let doc = &mut self.editor.documents[source];
        let inside = doc
            .selections()
            .0
            .iter()
            .any(|s| (s.from()..=s.to()).contains(&pos));
        if !inside {
            doc.collapse_selections();
            doc.selection = Selection::point(pos);
            doc.goal_cell = None;
        }
        let view = self.editor.documents[index].diff.as_deref_mut()?;
        view.editing = Some(side);
        view.read_selection = None;
        self.reset_blink();
        self.request_redraw();
        Some((id, true))
    }

    /// 返回编辑侧的光标行号，或右侧只读光标的行号。
    pub(super) fn diff_caret_line(&self, index: usize) -> Option<usize> {
        let view = self.editor.documents.get(index)?.diff.as_deref()?;
        if view.editing.is_none() {
            let (side, pos) = view.read_caret()?;
            return (side == RIGHT).then(|| view.new.text.char_to_line(pos));
        }
        let source = self.diff_editing_doc(view)?;
        Some(source.text().pos_to_line_col(source.selection.head).0)
    }

    /// 返回窗口坐标 (`x`, `y`) 在右侧可编辑文字上对应的右侧文档标签、行和显示列。
    ///
    /// 位于最后一行下方时取最后一行，`past_end` 为 `true`。`open` 为 `true` 时，
    /// 文件尚未打开则在后台打开。
    fn diff_line_spot(&mut self, side: usize, x: f32, y: f32, open: bool) -> Option<DiffSpot> {
        let index = self.editor.active?;
        let doc = self.editor.documents.get(index)?;
        let view = doc.diff.as_deref()?;
        let path = view.editable_path(side)?.to_owned();
        let parts = self.diff_parts(view);
        if y < parts.body.y {
            return None;
        }
        let lh = self.fonts.line_height;
        let below = f64::from((y - parts.body.y) / lh);
        let visible = f64::from(parts.body.h / lh);
        let row = view.row_under(side, doc.scroll_line.max(0.0), visible, below);
        let (line, past_end) = match view.rows[side].get(row) {
            Some(SideRow::Line { line, .. }) => (*line, false),
            Some(SideRow::Fold { .. }) => return None,
            None => (usize::MAX, true),
        };
        let units = self.diff_at_units(view, side, row, x);
        let source = self.diff_source(&path, open)?;
        let lines = self.editor.documents[source].text().line_count();
        Some(DiffSpot {
            source,
            line: line.min(lines.saturating_sub(1)),
            units,
            past_end,
        })
    }

    /// 返回窗口坐标 (`x`, `y`) 在右侧可编辑文字上对应的右侧文档标签和位置（字符偏移）。
    ///
    /// 位于最后一行下方时取文本末尾。
    ///
    /// `open` 同 [`App::diff_line_spot`]。
    fn diff_pos_at(&mut self, side: usize, x: f32, y: f32, open: bool) -> Option<(usize, usize)> {
        let spot = self.diff_line_spot(side, x, y, open)?;
        let tab_width = self.editor.active_tab_width();
        let doc = &self.editor.documents[spot.source];
        if spot.past_end {
            return Some((spot.source, doc.text().end_pos()));
        }
        let col = doc.x_to_col(spot.line, spot.units, tab_width);
        let pos = doc.text().line_col_to_pos(spot.line, col);
        Some((spot.source, movement::snap_to_grapheme(doc.text(), pos)))
    }

    /// 处理差异文字上的点击，返回是否已处理。
    ///
    /// 行为同编辑区：单击放置光标（`⇧` 单击扩大选区），双击选词，三击或点击行号选整行，
    /// 按住后继续拖动时按相同单位扩展。左侧只读，选中后可以复制；右侧不是工作区文件时同样只读。
    /// 右侧是工作区文件时可以编辑，之后输入的文字写入右侧文件，文件未打开时在开始修改时才打开。
    /// `⌥` 单击添加或移除光标，`⌥` 拖动添加一个选区（IDEA 方案中进行列选择），`⇧⌥` 拖动进行列
    /// 选择。点在选区外时收起选区。
    pub(in crate::app) fn click_diff(&mut self, x: f32, y: f32) -> bool {
        // 过渡期间行的位置逐帧变化：先结束过渡，点击按最终的排版判定。
        self.finish_diff_fold(true);
        let Some(index) = self.editor.active else {
            return false;
        };
        let Some(view) = self.editor.documents[index].diff.as_deref() else {
            return false;
        };
        let parts = self.diff_parts(view);
        if view.image.is_some() {
            self.set_focus(Focus::Editor);
            return true;
        }
        let (unified, has_new) = (view.is_unified(), view.new.text.len_chars() > 0);
        self.set_focus(Focus::Editor);
        // 点击后光标不再停在跳转到的那一段，因此清除当前段标记。
        if let Some(view) = self.editor.documents[index].diff.as_deref_mut() {
            view.focus = None;
        }
        let count = self.click_count(x, y);
        let (shift, alt) = (
            self.pointer.modifiers.shift_key(),
            self.pointer.modifiers.alt_key(),
        );

        let on_pane = |pane: &DiffPane| pane.text.contains(x, y) || pane.gutter.contains(x, y);
        let on_left = on_pane(&parts.panes[LEFT]);
        let on_right = on_pane(&parts.panes[RIGHT]);
        let on_gutter = parts.panes.iter().any(|pane| pane.gutter.contains(x, y));
        let side = match (on_left, on_right) {
            (false, false) => {
                if let Some(view) = self.editor.documents[index].diff.as_deref_mut() {
                    view.editing = None;
                    view.read_selection = None;
                }
                self.request_redraw();
                return true;
            }
            _ if unified => self.diff_unified_side_at(y).unwrap_or(
                if has_new || self.diff_path_at(index, RIGHT).is_some() {
                    RIGHT
                } else {
                    LEFT
                },
            ),
            (true, _) => LEFT,
            _ => RIGHT,
        };
        let writable = self.diff_path_at(index, side).is_some()
            && ((alt && !on_gutter) || self.diff_source_open(index, side));
        // `⌘` 单击转到定义，其他平台上为 `Ctrl` 单击（同编辑区）：先放光标，再在该处查找。
        let jump = self.command_held() && !on_gutter;
        if !writable {
            let unit = if on_gutter {
                SelectUnit::Line
            } else {
                SelectUnit::of(count)
            };
            let pos = self.diff_read_pos_at(side, x, y);
            if let Some(view) = self.editor.documents[index].diff.as_deref_mut() {
                view.editing = None;
                if let Some(pos) = pos {
                    let held = view.read_selection.filter(|s| s.side == side);
                    let origin = match held {
                        Some(held) if shift && unit == SelectUnit::Char => {
                            (held.range.0, held.range.0)
                        }
                        _ => unit.around(&view.side(side).text, pos),
                    };
                    let range = unit.extend(&view.side(side).text, origin, pos);
                    view.read_selection = Some(ReadSelection { side, range });
                    if !jump {
                        self.pointer.drag = crate::app::Drag::DiffSelectRead { side, unit, origin };
                    }
                }
            }
            if jump {
                self.navigate_in_diff(false);
            }
            self.reset_blink();
            self.request_redraw();
            return true;
        }
        // `⌥` 单击在只读光标之外再添加一个光标：先把只读光标放进文档。
        if alt
            && !shift
            && !on_gutter
            && self.editor.documents[index]
                .diff
                .as_deref()
                .and_then(|view| view.read_selection)
                .is_some_and(|selection| selection.side == side)
        {
            self.edit_at_read_caret();
        }
        if alt && shift && !on_gutter {
            self.start_diff_columns(x, y);
            return true;
        }
        let Some((source, pos)) = self.diff_pos_at(side, x, y, true) else {
            return true;
        };
        let unit = if on_gutter {
            SelectUnit::Line
        } else {
            SelectUnit::of(count)
        };
        let doc = &mut self.editor.documents[source];
        doc.goal_cell = None;
        let mut drag = true;
        let add = alt && !on_gutter;
        if add {
            // `⌥` 单击添加或移除一个光标；点在已有光标上时移除该光标，不继续拖动。
            if count == 1 {
                let before = doc.selections().0.len();
                doc.record_cursors();
                doc.toggle_cursor(pos);
                drag = doc.selections().0.len() > before;
            } else {
                let (from, to) = unit.around(doc.text(), pos);
                doc.add_selection(Selection::new(from, to));
            }
        } else {
            // 普通点击恢复为单光标；点击前的光标可以用 ⌘U 恢复。
            doc.record_cursors();
            doc.collapse_selections();
        }
        let origin = match unit {
            SelectUnit::Char if shift && !add => (doc.selection.anchor, doc.selection.anchor),
            _ => unit.around(doc.text(), pos),
        };
        if !add {
            let (anchor, head) = unit.extend(doc.text(), origin, pos);
            doc.selection = Selection::new(anchor, head);
        }
        if let Some(view) = self.editor.documents[index].diff.as_deref_mut() {
            view.editing = Some(side);
            view.read_selection = None;
        }
        self.ime.preedit.clear();
        if jump && !add {
            self.navigate_in_diff(false);
            return true;
        }
        if add && count == 1 && Self::alt_drag_selects_columns() {
            if let Some(spot) = self.diff_line_spot(side, x, y, false) {
                self.pointer.drag = crate::app::Drag::DiffColumnClick {
                    origin: (x, y),
                    anchor: (spot.line, spot.units),
                };
            }
        } else if drag {
            self.pointer.drag = crate::app::Drag::DiffSelect { unit, origin, add };
        }
        self.reset_blink();
        self.request_redraw();
        true
    }

    /// 拖选到差异的边缘之外时按经过的时间滚动，并把坐标限制在显示范围内。
    ///
    /// `sideways` 为 `false` 时只按上下边缘滚动（例如在行号栏上拖选整行）。
    fn diff_drag_scroll(&mut self, side: usize, x: f32, y: f32, sideways: bool) -> (f32, f32) {
        let Some(view) = self.editor.active().and_then(|d| d.diff.as_deref()) else {
            return (x, y);
        };
        let parts = self.diff_parts(view);
        let pane = parts.panes[side].text;
        let bars = DiffHScroll::of(
            &parts,
            view,
            self.metrics.cell,
            self.editor.active_tab_width(),
        );
        let track = bars.tracks[side].or(bars.tracks[RIGHT]).unwrap_or(pane);
        let rect = Rect::new(track.x, parts.body.y, track.w, parts.body.h);
        if self.scroll_outside_rect(rect, (sideways && bars.max > 0.0).then_some(x), y) {
            self.clamp_scroll();
        }
        let x = if sideways {
            x.clamp(pane.x, pane.right())
        } else {
            x
        };
        let y = y.clamp(
            parts.body.y + 1.0,
            (parts.body.bottom() - 1.0).max(parts.body.y + 1.0),
        );
        (x, y)
    }

    /// 差异中拖选或列选择时，鼠标停在边缘之外且该方向仍可滚动时返回 `true`。
    pub(in crate::app) fn diff_drag_autoscrolling(&self) -> bool {
        let own = self.editor.active().and_then(|doc| {
            Some(DragView {
                area: self.layout.editor,
                view: doc.diff.as_deref()?,
                up: doc.scroll_line > 0.0,
                down: doc.scroll_line < self.max_scroll_line(),
                scroll_x: doc.scroll_x,
            })
        });
        let Some(DragView {
            area,
            view,
            up,
            down,
            scroll_x,
        }) = own.or_else(|| self.combined_drag_diff_view())
        else {
            return false;
        };
        let (side, sideways) = match self.pointer.drag {
            crate::app::Drag::DiffSelect { unit, .. } => {
                (view.editing.unwrap_or(RIGHT), unit != SelectUnit::Line)
            }
            crate::app::Drag::DiffColumns { .. } => (view.editing.unwrap_or(RIGHT), true),
            crate::app::Drag::DiffSelectRead { side, unit, .. } => (side, unit != SelectUnit::Line),
            _ => return false,
        };
        let parts = self.diff_parts_in(area, view);
        let bars = DiffHScroll::of(
            &parts,
            view,
            self.metrics.cell,
            self.editor.active_tab_width(),
        );
        let track = bars.tracks[side].or(bars.tracks[RIGHT]);
        let (x, y) = self.pointer.mouse;
        (y < parts.body.y && up)
            || (y > parts.body.bottom() && down)
            || (sideways
                && bars.max > 0.0
                && track.is_some_and(|t| {
                    (x < t.x && scroll_x > 0.0) || (x > t.right() && scroll_x < bars.max)
                }))
    }

    /// 在右侧拖选：按按下时的单位从 `origin` 扩展到鼠标处；`add` 为 `true` 时只修改主选区。
    pub(in crate::app) fn drag_diff_select(
        &mut self,
        x: f32,
        y: f32,
        unit: SelectUnit,
        origin: (usize, usize),
        add: bool,
    ) {
        let Some(side) = self
            .editor
            .active()
            .and_then(|doc| doc.diff.as_deref()?.editing)
        else {
            return;
        };
        let (x, y) = self.diff_drag_scroll(side, x, y, unit != SelectUnit::Line);
        if let Some((source, pos)) = self.diff_pos_at(side, x, y, false) {
            let doc = &mut self.editor.documents[source];
            let (anchor, head) = unit.extend(doc.text(), origin, pos);
            if add {
                doc.set_primary(Selection::new(anchor, head));
            } else {
                doc.selection = Selection::new(anchor, head);
            }
            self.reset_blink();
            self.request_redraw();
        }
    }

    /// 在右侧开始列选择（`⇧⌥` 拖动、中键拖动）：先在按下处放置一个光标，拖动时选择一列。
    pub(in crate::app) fn start_diff_columns(&mut self, x: f32, y: f32) {
        self.set_focus(Focus::Editor);
        self.ime.preedit.clear();
        let Some(side) = self.diff_editable_side_at(x, y) else {
            return;
        };
        let Some(spot) = self.diff_line_spot(side, x, y, true) else {
            return;
        };
        self.editor.documents[spot.source].record_cursors();
        if let Some(view) = self.editor.active_mut().and_then(|d| d.diff.as_deref_mut()) {
            view.editing = Some(side);
            view.read_selection = None;
        }
        let anchor = (spot.line, spot.units);
        self.pointer.drag = crate::app::Drag::DiffColumns { anchor };
        self.drag_diff_columns(x, y, anchor);
    }

    /// 列选择拖动到 (`x`, `y`)：从 `anchor`（行，显示列）到鼠标处，每行一个选区。
    pub(in crate::app) fn drag_diff_columns(&mut self, x: f32, y: f32, anchor: (usize, usize)) {
        let Some(side) = self
            .editor
            .active()
            .and_then(|doc| doc.diff.as_deref()?.editing)
        else {
            return;
        };
        let (x, y) = self.diff_drag_scroll(side, x, y, true);
        let tab_width = self.editor.active_tab_width();
        if let Some(spot) = self.diff_line_spot(side, x, y, false) {
            self.editor.documents[spot.source].select_columns_units(
                anchor,
                (spot.line, spot.units),
                tab_width,
            );
            self.reset_blink();
            self.request_redraw();
        }
    }

    /// 返回窗口坐标 (`x`, `y`) 对应第 `side` 侧文本中的位置（字符偏移）。
    ///
    /// 位于折叠的行上时为 `None`，位于最后一行下方时取文本末尾。
    fn diff_read_pos_at(&self, side: usize, x: f32, y: f32) -> Option<usize> {
        let doc = self.editor.active()?;
        let view = doc.diff.as_deref()?;
        let parts = self.diff_parts(view);
        let lh = self.fonts.line_height;
        let below = f64::from((y - parts.body.y) / lh);
        let visible = f64::from(parts.body.h / lh);
        let row = view.row_under(side, doc.scroll_line.max(0.0), visible, below);
        let line = match view.rows[side].get(row) {
            Some(SideRow::Line { line, .. }) => *line,
            Some(SideRow::Fold { .. }) => return None,
            None => return Some(view.side(side).text.len_chars()),
        };
        let units = self.diff_at_units(view, side, row, x);
        self.diff_read_pos(side, line, units)
    }

    /// 返回窗口横坐标 `x` 在第 `side` 侧显示行 `row` 中对应的显示列（自动换行时从该行的
    /// 开头算起）。
    pub(super) fn diff_at_units(&self, view: &DiffView, side: usize, row: usize, x: f32) -> usize {
        let scroll_x = self.editor.active().map_or(0.0, |doc| doc.scroll_x);
        let pane = self.diff_parts(view).panes[side];
        let units = self
            .metrics
            .text_x(pane.text.x + DIFF_TEXT_PAD - scroll_x)
            .units(x);
        view.line_x_units(side, row, units)
    }

    /// 返回第 `side` 侧第 `line` 行定点位置 `units` 处的位置（字符偏移），不超过该行的末尾。
    pub(super) fn diff_read_pos(&self, side: usize, line: usize, units: usize) -> Option<usize> {
        let view = self.editor.active()?.diff.as_deref()?;
        let text = &view.side(side).text;
        if line >= text.len_lines() {
            return None;
        }
        let slice = text.line(line);
        let content = slice.len_chars()
            - slice
                .chars_at(slice.len_chars())
                .reversed()
                .take_while(|c| matches!(c, '\n' | '\r'))
                .count();
        use winc_core::text::{CellLayout, Gaps, Units};
        let rule = view.cell_rule(self.editor.active_tab_width());
        let col = Units {
            rule,
            gaps: Gaps::NONE,
        }
        .cell_to_col(slice, units);
        let pos = text.line_to_char(line) + col.min(content);
        Some(winc_core::movement::snap_to_grapheme(text, pos))
    }

    /// 在只读一侧拖选：按按下时的单位从 `origin` 扩展到鼠标处。
    pub(in crate::app) fn drag_diff_select_read(
        &mut self,
        x: f32,
        y: f32,
        side: usize,
        unit: SelectUnit,
        origin: (usize, usize),
    ) {
        let (x, y) = self.diff_drag_scroll(side, x, y, unit != SelectUnit::Line);
        if let Some(pos) = self.diff_read_pos_at(side, x, y)
            && let Some(view) = self.editor.active_mut().and_then(|d| d.diff.as_deref_mut())
        {
            let range = unit.extend(&view.side(side).text, origin, pos);
            view.read_selection = Some(ReadSelection { side, range });
            self.reset_blink();
            self.request_redraw();
        }
    }

    /// 鼠标位于差异文字上时，返回所在侧（`LEFT` 或 `RIGHT`）与该侧文本中的字符偏移。
    pub(in crate::app) fn diff_side_and_pos_at(&self, x: f32, y: f32) -> Option<(usize, usize)> {
        if !self.over_diff_text(x, y) {
            return None;
        }
        let view = self.editor.active()?.diff.as_deref()?;
        let side = self.diff_text_side_at(view, x, y);
        let pos = self.diff_read_pos_at(side, x, y)?;
        Some((side, pos))
    }

    fn diff_text_side_at(&self, view: &DiffView, x: f32, y: f32) -> usize {
        match self.diff_unified_side_at(y) {
            Some(side) => side,
            None if self.diff_parts(view).panes[RIGHT].text.contains(x, y) => RIGHT,
            None => LEFT,
        }
    }

    /// 鼠标是否位于差异两侧的文字上（只读一侧可以选中，可编辑一侧可以编辑）。
    pub(in crate::app) fn over_diff_text(&self, x: f32, y: f32) -> bool {
        let Some(view) = self.editor.active().and_then(|d| d.diff.as_deref()) else {
            return false;
        };
        if view.image.is_some() {
            return false;
        }
        let parts = self.diff_parts(view);
        parts.panes[LEFT].text.contains(x, y) || parts.panes[RIGHT].text.contains(x, y)
    }

    /// 鼠标是否位于差异中可编辑的文字上。
    pub(in crate::app) fn over_diff_editable(&self, x: f32, y: f32) -> bool {
        self.diff_editable_side_at(x, y).is_some()
    }

    fn diff_editable_side_at(&self, x: f32, y: f32) -> Option<usize> {
        let view = self.editor.active()?.diff.as_deref()?;
        let parts = self.diff_parts(view);
        let pane = if parts.panes[RIGHT].text.contains(x, y) {
            RIGHT
        } else if parts.panes[LEFT].text.contains(x, y) {
            LEFT
        } else {
            return None;
        };
        let side = self.diff_unified_side_at(y).unwrap_or(pane);
        let path = view.editable_path(side)?;
        self.file_compare_document(path)
            .is_none_or(Document::text_editable)
            .then_some(side)
    }

    fn diff_path_at(&self, index: usize, side: usize) -> Option<&Path> {
        self.editor.documents[index]
            .diff
            .as_deref()?
            .editable_path(side)
    }

    /// 返回单栏时窗口纵坐标 `y` 处的显示行所属的一侧；并排时或该位置没有行时为 `None`。
    fn diff_unified_side_at(&self, y: f32) -> Option<usize> {
        let doc = self.editor.active()?;
        let view = doc.diff.as_deref().filter(|v| v.is_unified())?;
        let body = self.diff_parts(view).body;
        let index = doc.scroll_line.max(0.0) + f64::from((y - body.y) / self.fonts.line_height);
        view.unified_row(index.floor().max(0.0) as usize)
            .map(|(side, _)| side)
    }
}
