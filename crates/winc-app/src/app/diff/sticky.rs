//! 差异中的粘滞滚动：点击固定在顶部的行，以及跳转时让出固定行，使目标行不被遮住。

use super::*;

/// 跳转到一段改动时该段上方至少留出的行数（显示行）：留几行上文，看得出改动所在的位置；粘滞
/// 滚动固定的行更多时改为让出那些行，见 [`App::diff_hunk_scroll`]。
const HUNK_MARGIN: f64 = 3.0;

impl App {
    /// 处理固定行上的点击：光标放到该行上点击处的列，并滚动使该行位于固定行之下（行为同
    /// 编辑区的固定行）。
    ///
    /// 右侧是已打开的工作区文件时光标放在右侧文档中，否则在该侧放置只读光标：文件未打开时不为
    /// 此打开，开始修改时才打开。
    pub(super) fn click_diff_sticky(&mut self, side: usize, line: usize) {
        let max = self.max_scroll_line();
        let x = self.pointer.mouse.0;
        let Some(index) = self.editor.active else {
            return;
        };
        let depth = self.diff_sticky_depth(index, side, line);
        let Some(view) = self.editor.documents[index].diff.as_deref() else {
            return;
        };
        let row = view.row_of(side, line);
        let scroll = self.editor.documents[index].scroll_x;
        let origin = self.diff_parts(view).panes[side].text.x + DIFF_TEXT_PAD - scroll;
        let units = self.metrics.text_x(origin).units(x);
        let source = view
            .editable_path(side)
            .map(Path::to_owned)
            .and_then(|path| self.diff_source(&path, false));
        if let Some(source) = source {
            let tab_width = self.editor.active_tab_width();
            let doc = &mut self.editor.documents[source];
            let line = line.min(doc.text().line_count().saturating_sub(1));
            let col = doc.x_to_col(line, units, tab_width);
            let pos = doc.text().line_col_to_pos(line, col);
            doc.collapse_selections();
            doc.selection =
                Selection::point(winc_core::movement::snap_to_grapheme(doc.text(), pos));
            doc.goal_cell = None;
        }
        let read = source
            .is_none()
            .then(|| self.diff_read_pos(side, line, units))
            .flatten();
        let doc = &mut self.editor.documents[index];
        let Some(view) = doc.diff.as_deref_mut() else {
            return;
        };
        view.editing = source.map(|_| side);
        view.read_selection = read.map(|pos| ReadSelection {
            side,
            range: (pos, pos),
        });
        let visible =
            f64::from(diff_body_height(self.layout.editor, view) / self.fonts.line_height);
        let row = row as f64;
        let top = if view.shares_scroll() {
            view.pos_of(side, row) - depth
        } else {
            view.pos_of_top(side, (row - depth).max(0.0), visible)
        };
        let before = doc.scroll_line;
        set_scroll_line(doc, top.clamp(0.0, max.max(0.0)));
        self.set_focus(Focus::Editor);
        self.glide_scroll(before);
        self.reset_blink();
    }

    /// 返回第 `side` 侧第 `line` 行显示在固定行下方时，顶部固定区域的高度（显示行）。
    ///
    /// 光标或查找到的匹配移到该行时，滚动需要再让出这些行；折叠了未改动内容或关闭了粘滞
    /// 滚动时为 0。高度按目标行计算，不依赖当前画面。并排时固定区域横贯两侧，高度取较深的
    /// 一侧：另一侧取与该行显示在同一高度的行。
    pub(super) fn diff_sticky_depth(&mut self, index: usize, side: usize, line: usize) -> f64 {
        if self.config.sticky_scroll == Some(false) {
            return 0.0;
        }
        let tab_width = self.editor.active_tab_width();
        let lh = self.fonts.line_height;
        let editor = self.layout.editor;
        let Some(view) = self.editor.documents[index].diff.as_deref_mut() else {
            return 0.0;
        };
        if view.collapses() {
            return 0.0;
        }
        let body = diff_body_height(editor, view) / lh;
        let max = sticky_limit(body as usize);
        let own = view.side_mut(side).scope_depth(line, tab_width).min(max);
        if view.is_unified() {
            return own as f64;
        }
        let other = if side == LEFT { RIGHT } else { LEFT };
        let visible = f64::from(body);
        let row = view.row_of(side, line) as f64;
        let beside = if view.is_aligned() {
            view.row_at(other, view.pos_of(side, row))
        } else {
            let top = view.pos_of_top(side, (row - own as f64).max(0.0), visible);
            view.side_scroll(other, top, visible) + own as f64
        };
        let beside = view.line_at(other, beside.floor() as usize);
        let deeper = beside.map_or(0, |l| view.side_mut(other).scope_depth(l, tab_width));
        own.max(deeper.min(max)) as f64
    }

    /// 刚打开的差异标签 `index` 滚动到第一处改动。固定在顶部的行按版面计算，因此在重新排版之后
    /// 调用。
    pub(in crate::app) fn show_first_hunk(&mut self, index: usize) {
        if let Some(top) = self.diff_hunk_scroll(index, 0) {
            set_scroll_line(&mut self.editor.documents[index], top);
        }
        self.clamp_scroll();
    }

    /// 返回标签 `index` 中的差异跳转到第 `hunk` 段改动时的滚动位置；没有这段改动时为 `None`。
    ///
    /// 该段上方通常留出三行。展开未改动的内容时，包含该段的块固定在顶部；层数多于三层时改为
    /// 让出这些固定行，使该段的第一行显示在固定行之下，不被遮住。两侧都有改动的行时按较深的
    /// 一侧计算。
    pub(in crate::app) fn diff_hunk_scroll(&mut self, index: usize, hunk: usize) -> Option<f64> {
        let view = self.editor.documents[index].diff.as_deref()?;
        let lines = view
            .hunks
            .get(hunk)
            .map(|h| [h.old.clone(), h.new.clone()])?;
        let pos = view.hunk_pos(hunk);
        let mut margin = HUNK_MARGIN;
        for (side, lines) in [LEFT, RIGHT].into_iter().zip(lines) {
            if !lines.is_empty() {
                margin = margin.max(self.diff_sticky_depth(index, side, lines.start));
            }
        }
        Some((pos - margin).max(0.0))
    }
}
