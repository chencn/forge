//! 差异视图中的查找标记。

use super::*;

/// 按是否为当前匹配选择颜色，空匹配保留两个逻辑像素的宽度。
pub(super) fn mark(
    app: &App,
    frame: &mut Frame<'_>,
    range: (usize, usize),
    (x0, x1, y): (f32, f32, f32),
    clip: Rect,
) {
    let color = if app.bars.search.current_match() == Some(range) {
        app.palette.search_current
    } else {
        app.palette.search_match
    };
    let rect = Rect::new(x0, y + 1.0, (x1 - x0).max(2.0), app.fonts.line_height - 2.0);
    frame.rect_clipped(rect, 3.0, color, clip);
}

/// 差异没有为末尾空行分配显示行，该处的空匹配与光标一样绘制在最后一行下方。
pub(super) fn mark_empty_last_line(
    app: &App,
    frame: &mut Frame<'_>,
    view: &DiffView,
    parts: &DiffParts,
    searched: Option<(usize, usize)>,
    (scroll_x, ends): (f32, [f32; 2]),
) {
    let Some((side, base)) = searched else {
        return;
    };
    let text = &view.side(side).text;
    let end = text.len_chars();
    let line = text.len_lines() - 1;
    if text.line_to_char(line) == end && view.row_of(side, line) == view.rows[side].len() {
        let pos = base + end;
        if app.bars.search.matches_in(pos, pos).contains(&(pos, pos)) {
            let clip = parts.panes[side].text;
            let x = clip.x + DIFF_TEXT_PAD - scroll_x;
            mark(app, frame, (pos, pos), (x, x, ends[side]), clip);
        }
    }
}
