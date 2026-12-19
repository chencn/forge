//! 绘制差异中按段替换的箭头，并记录点击区域。

use super::*;

/// 在每段改动旁绘制箭头：Git 差异只在左侧画「»」，用左侧替换右侧的该段；两个文件的比较在
/// 两侧各画一个，把该段复制到另一侧。
///
/// 箭头与该段第一行（没有行时为插入线）同高。Git 差异的右侧不是工作区的文件，或左侧为空
/// （新文件，替换会清空整个文件）时不画。
pub(super) fn draw_arrows(
    app: &App,
    frame: &mut Frame<'_>,
    view: &DiffView,
    parts: &DiffParts,
    hits: &mut Vec<(Rect, DiffTarget)>,
    row_y: impl Fn(usize, usize) -> f32,
    hunk_y: impl Fn(&DiffView, usize) -> Option<f32>,
) {
    let pair = view.file_pair.is_some();
    if !crate::app::diff::replaces_hunks(view) {
        return;
    }
    let body = parts.body;
    let lh = app.fonts.line_height;
    let p = &app.palette;
    for from in LEFT..=if pair { RIGHT } else { LEFT } {
        for (h, rows) in view.hunk_rows[from].iter().enumerate() {
            let mid = if let Some(y) = hunk_y(view, h) {
                y + lh / 2.0
            } else {
                row_y(from, rows.start) + lh / 2.0
            };
            if mid < body.y || mid > body.bottom() {
                continue;
            }
            let mid = mid.max(body.y + icons::LINE_BUTTON / 2.0);
            let x = if from == LEFT {
                parts.revert_x
            } else {
                parts.include_x
            };
            let target = if pair {
                DiffTarget::CopyHunk(h, 1 - from)
            } else {
                DiffTarget::Revert(h)
            };
            let hover = (app.pointer.hover == Hover::Diff(target)).then_some(p.hover);
            let draw = if from == LEFT {
                icons::line_replace
            } else {
                icons::line_replace_back
            };
            draw(frame, (x, mid), hover, p.accent, body);
            hits.push((icons::line_button_rect((x, mid)).intersect(body), target));
        }
    }
}
