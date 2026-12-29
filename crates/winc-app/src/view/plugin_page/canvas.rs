//! 画布节点最近一帧图片的绘制，尺寸变化期间拉伸到新的范围。

use super::*;
use crate::app::plugins::code::views::{CanvasSpec, Status};

pub(super) fn draw(
    app: &mut App,
    frame: &mut Frame<'_>,
    paint: &RowPaint,
    id: &Arc<str>,
    spec: &CanvasSpec,
    row: Rect,
) {
    let full = spec.height.is_none();
    let area = if full { paint.area } else { row };
    let clip = area.intersect(paint.area);
    if clip.w <= 0. || clip.h <= 0. {
        return;
    }
    let scale = frame.scale();
    let mut band = clip;
    let status = app.paint_canvas(paint.doc, id, spec, (area, clip, scale), |px| {
        band.h = band.h.min(BUTTON_H);
        let fits = (area.w * scale).round() as u32 == px.width
            && (area.h * scale).round() as u32 == px.height;
        if fits {
            frame.pixels((area.x, area.y), px.width, px.height, &px.rgba, clip);
        } else {
            frame.pixels_scaled(area, px.width, px.height, &px.rgba, clip);
        }
    });
    let label = match &status {
        Some(Status::Ready) => None,
        Some(Status::Loading) => Some(t!("plugin-canvas-loading")),
        Some(Status::Message(message)) => Some(&**message),
        Some(Status::Failed) | None => Some(t!("plugin-canvas-failed")),
    };
    if let Some(label) = label {
        let color = app.palette.text_dim;
        frame.rect_clipped(band, 0., paint.base, clip);
        ui_text(frame, app, band.x + 8., band, label, color, band);
    }
    if paint.focused(id) {
        let (ring, clip) = if full {
            (area.inset(1., 1.), clip)
        } else {
            (area.inset(-2., -2.), paint.ring)
        };
        let color = app.palette.accent;
        crate::view::dialog::focus_outline(frame, ring, RADIUS_ROW + 2., color, clip);
    }
}
