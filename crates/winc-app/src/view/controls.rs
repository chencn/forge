//! 设置和开始页共用的控件的绘制：点击后弹出菜单的值、开关、分段控件的底槽和凸起的一段。
//!
//! 这里只绘制，控件的位置、状态和点击区域由调用方决定。

use super::*;

/// 菜单控件扣除边距和箭头后可显示文字的宽度。
pub(in crate::view) fn popup_text_width(width: f32) -> f32 {
    (width - 10.0 - SETTINGS_GLYPH_PAD - 16.0).max(0.0)
}

/// 绘制点击后弹出菜单的值：平时是一段右对齐的淡色文本（未选择时 `dim` 为真，颜色更淡），
/// 其后一对上下小箭头表示可选；悬停时铺悬停底色。
///
/// 不绘制边框，样式与字体名等其他设置项一致。
pub(in crate::view) fn popup_value(
    app: &App,
    frame: &mut Frame<'_>,
    rect: Rect,
    text: &str,
    dim: bool,
    hovered: bool,
    clip: Rect,
) {
    let arrows = popup_text(app, frame, rect, text, dim, hovered, clip);
    icons::up_down(frame, arrows, app.palette.text_dim, clip);
}

/// 绘制 [`popup_value`] 中除箭头以外的部分，返回箭头的中心。
pub(in crate::view) fn popup_text(
    app: &App,
    frame: &mut Frame<'_>,
    rect: Rect,
    text: &str,
    dim: bool,
    hovered: bool,
    clip: Rect,
) -> (f32, f32) {
    let p = &*app.palette;
    if hovered {
        frame.rect_clipped(rect, RADIUS_ROW, p.hover, clip);
    }
    let area = Rect::new(
        rect.x + 10.0,
        rect.y,
        (rect.w - 10.0 - SETTINGS_GLYPH_PAD).max(0.0),
        rect.h,
    );
    let room = Rect::new(area.x, area.y, popup_text_width(rect.w), area.h);
    let text = ellipsize(frame, text, app.fonts.ui, room.w);
    let w = frame.measure(Font::ui(app.fonts.ui), &text);
    let color = if dim { p.text_dim } else { p.text_muted };
    ui_text(frame, app, room.right() - w, room, &text, color, room);
    (area.right() - 3.0, rect.y + rect.h / 2.0)
}

/// 绘制开关 `track`：圆角底色，开启时为强调色、圆钮在右侧，关闭时为灰色、圆钮在左侧。
///
/// `t` 是开启程度：0 为关闭，1 为开启，切换途中在两者之间，圆钮和强调色随之过渡。
pub(in crate::view) fn switch(frame: &mut Frame<'_>, p: &Palette, track: Rect, t: f32, clip: Rect) {
    let radius = track.h / 2.0;
    frame.rect_clipped(track, radius, p.switch_off, clip);
    if t > 0.0 {
        frame.rect_clipped(track, radius, p.accent.alpha(p.accent.a * t), clip);
    }
    let knob = track.h - 4.0;
    let left = track.x + 2.0;
    let x = left + (track.right() - 2.0 - knob - left) * t;
    let knob = Rect::new(x, track.y + 2.0, knob, knob);
    frame.rect_clipped(knob, knob.h / 2.0, p.switch_knob, clip);
}

/// 绘制分段控件的底槽 `track` 和其中凸起的一段 `slot`（没有选中项时为 `None`），各段的文字由
/// 调用方压在上面。`under` 是控件下面的底色，凸起段的颜色据此算出。
pub(in crate::view) fn segment_track(
    frame: &mut Frame<'_>,
    p: &Palette,
    track: Rect,
    under: Color,
    slot: Option<Rect>,
    clip: Rect,
) {
    frame.rect_clipped(track, RADIUS_ROW + 2.0, p.hover, clip);
    let track_bg = super::workspace::panel::over(under, p.hover);
    let (raised, edge) = super::workspace::panel::segment_colors(p, track_bg);
    if let Some(slot) = slot {
        frame.rect_clipped(slot, RADIUS_ROW, edge, clip);
        frame.rect_clipped(slot.inset(0.5, 0.5), RADIUS_ROW - 0.5, raised, clip);
    }
}
