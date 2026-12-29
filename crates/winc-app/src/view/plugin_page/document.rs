//! 文档视图沿用页面滚动条，图块与文字标记裁剪到同一视口。

mod toolbar;
use super::*;
use crate::app::plugins::code::views::{Paint, Status};
use crate::app::plugins::pages::DocumentSpec;

/// 选区叠在页面图块上的不透明度。
const MARK_ALPHA: f32 = 0.4;
/// 纸张的颜色。
const PAPER: Color = Color::hex(0xffffff);

pub(super) fn draw(
    app: &mut App,
    frame: &mut Frame<'_>,
    paint: &mut RowPaint,
    id: &Arc<str>,
    spec: &DocumentSpec,
    row: Rect,
) {
    let area = if spec.height.is_none() {
        paint.area
    } else {
        row
    };
    let clip = area.intersect(paint.area);
    if clip.w <= 0. || clip.h <= 0. {
        return;
    }
    let toolbar = spec
        .tools
        .as_ref()
        .and_then(|_| app.ink_toolbar(paint.doc, id));
    let view = toolbar.as_ref().map(|(v, _)| *v);
    let area = toolbar.map_or(area, |bar| {
        toolbar::draw(app, frame, (paint.doc, id, paint.keyboard), bar, area, clip)
    });
    let clip = area.intersect(clip);
    let scale = frame.scale();
    let p = app.palette.clone();
    let mut picture = false;
    let state = app.paint_document(
        paint.doc,
        id,
        spec,
        (area, clip, scale),
        |r, item| match item {
            Paint::Page { picture: is } => {
                picture = is;
                let paper = if is { p.editor_bg } else { PAPER };
                frame.rect_clipped(r.inset(-1., -1.), 0., p.border, clip);
                frame.rect_clipped(r, 0., paper, clip);
            }
            Paint::Pixels(px) => {
                // 图片的透明部分以白色为底，尚未绘制的部分沿用编辑器底色。
                if picture {
                    frame.rect_clipped(r, 0., PAPER, clip);
                }
                if (r.w * scale).round() as u32 == px.width
                    && (r.h * scale).round() as u32 == px.height
                {
                    frame.pixels((r.x, r.y), px.width, px.height, &px.rgba, clip);
                } else {
                    frame.pixels_scaled(r, px.width, px.height, &px.rgba, clip);
                }
            }
            Paint::Mark(selected, current) => {
                // 文字在图块像素里，标记用半透明色叠在上面，字形仍可辨认。
                let color = if selected {
                    p.selection.alpha(MARK_ALPHA)
                } else {
                    p.search_overlay(current)
                };
                frame.rect_clipped(r, 0., color, clip);
            }
        },
    );
    if let Some(view) = view {
        let focused = app.focus == Focus::PageField
            && app.keyboard_page() == Some(paint.doc)
            && !paint.background;
        app.paint_ink(view, frame, (focused, paint.background));
    }
    let (scroll, max, status) = state.unwrap_or((0., 0., Status::Failed));
    if !matches!(status, Status::Ready) {
        let label = if let Status::Message(ref message) = status {
            message.as_ref()
        } else if matches!(status, Status::Loading) {
            t!("plugin-view-loading")
        } else {
            t!("plugin-view-failed")
        };
        let w = frame.measure(Font::ui(app.fonts.ui), label);
        let x = (clip.x + (clip.w - w) * 0.5).max(clip.x + 12.).round();
        let row = Rect::new(clip.x, clip.y + (clip.h - 24.).max(0.) * 0.42, clip.w, 24.);
        ui_text(frame, app, x, row, label, p.text_dim, clip);
    }
    if app.preview_page() == Some(paint.doc) {
        app.preview_errors(paint.doc, id, |r, label| {
            frame.rect_clipped(r, 0., p.editor_bg, clip);
            ui_text_small(frame, app, r.x + 8., r, label, p.error, clip);
        });
    }
    if let Some((thumb, look)) = paint
        .bars
        .show(app, Some((id, false)), area, clip, scroll, max)
    {
        frame.within(clip, |frame| draw_thumb(frame, &p, thumb, look));
    }
}
