//! 图片差异正文的几何布局。

use cpui_render::Rect;

use super::{DiffPane, DiffParts};

/// 图片差异左右两栏平分正文区域，中间留出分隔线。
pub(super) fn parts(
    banner: Rect,
    files: Rect,
    files_w: f32,
    header: Rect,
    body: Rect,
) -> DiffParts {
    let gap = 1.0;
    let free = (body.w - gap).max(0.0);
    let left_width = (free / 2.0).floor();
    let left = Rect::new(body.x, body.y, left_width, body.h);
    let ribbon = Rect::new(left.right(), body.y, gap, body.h);
    let right = Rect::new(
        ribbon.right(),
        body.y,
        (body.right() - ribbon.right()).max(0.0),
        body.h,
    );
    let pane = |rect: Rect| DiffPane {
        rect,
        gutter: Rect::new(rect.x, rect.y, 0.0, rect.h),
        number_end: rect.x,
        blame: Rect::new(rect.x, rect.y, 0.0, rect.h),
        text: rect,
    };
    let none = Rect::new(body.x, body.y, 0.0, body.h);
    DiffParts {
        banner,
        files,
        files_w,
        header,
        body,
        panes: [pane(left), pane(right)],
        ribbon,
        split_free: 0.0,
        checks: none,
        line_checks: [none; 2],
        revert_x: body.x,
        include_x: body.x,
    }
}
