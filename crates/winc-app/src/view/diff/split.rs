//! 并排差异连接带的命中区与高亮。

use super::*;

/// 返回连接带在正文中的命中区，排在其他差异部件之后。
pub(super) fn hit(parts: &DiffParts) -> Option<(Rect, DiffTarget)> {
    let area = parts.ribbon.intersect(parts.body);
    (area.w > 0.0 && area.h > 0.0).then_some((area, DiffTarget::Split))
}

/// 悬停或拖动连接带时在其中间画一条 2 像素宽的强调色竖线。
pub(super) fn draw(app: &App, frame: &mut Frame<'_>, parts: &DiffParts) {
    if app.diff_split_active()
        && let Some((area, _)) = hit(parts)
    {
        let x = parts.ribbon.x + parts.ribbon.w / 2.0 - 1.0;
        frame.rect_clipped(
            Rect::new(x, area.y, 2.0, area.h),
            0.0,
            app.palette.accent,
            area,
        );
    }
}
