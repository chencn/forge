//! 颜色装饰器的交互式取色器浮窗绘制：基于 `cpui_render` 原生线性渐变与圆角描边，保持与
//! Winc 浮窗一致的轻盈层次与视觉规范。

use cpui_render::{Color, ColorStop, Font, Frame, GradientShape, Rect, StrokeStyle};

use crate::app::App;
use crate::app::editor::color_picker::hsv_to_rgb;
use crate::app::plugins::code::views::PALETTE;

/// 绘制颜色选择器浮窗（未打开时不绘制）。
pub(in crate::view) fn draw_color_picker(app: &App, frame: &mut Frame<'_>) {
    let Some(picker) = app.overlays.color_picker.as_ref() else {
        return;
    };
    let p = &*app.palette;
    let parts = picker.parts(app.layout.window.w, app.layout.window.h);
    let clip = parts.panel;

    // 浮窗底板与柔和阴影（与 Winc 其余浮窗一致）。
    frame.shadow(parts.panel, 10.0, 20.0, 6.0, p.shadow.alpha(0.22), None);
    frame.rounded(parts.panel, 10.0, p.popup_bg);
    frame.stroke_rounded(
        parts.panel,
        10.0,
        StrokeStyle::new(1.0),
        p.popup_border,
        parts.panel,
    );

    // 1. 饱和度 / 明度二维渐变色域（纯色相底 + 水平白色渐隐 + 垂直黑色渐显，无任何像素块）。
    let [hr, hg, hb] = hsv_to_rgb(picker.h, 1.0, 1.0);
    let pure_hue = rgb_f32_to_color(hr, hg, hb, 1.0);
    frame.rect_clipped(parts.sv_box, 6.0, pure_hue, clip);
    let white_fade = [
        ColorStop::new(Color::hex(0xffffff), 0.0),
        ColorStop::new(Color::hex(0xffffff).alpha(0.0), 1.0),
    ];
    frame.fill_gradient(
        parts.sv_box,
        6.0,
        GradientShape::Linear(90.0),
        &white_fade,
        clip,
    );
    let black_fade = [
        ColorStop::new(Color::hex(0x000000).alpha(0.0), 0.0),
        ColorStop::new(Color::hex(0x000000), 1.0),
    ];
    frame.fill_gradient(
        parts.sv_box,
        6.0,
        GradientShape::Linear(180.0),
        &black_fade,
        clip,
    );
    frame.stroke_rounded(
        parts.sv_box,
        6.0,
        StrokeStyle::new(1.0),
        p.popup_border.alpha(0.35),
        clip,
    );

    let new_color = rgba_to_color(picker.rgba());
    let old_color = rgba_to_color(picker.original.0);
    draw_thumb(
        frame,
        parts.sv_box.x + picker.s * parts.sv_box.w,
        parts.sv_box.y + (1.0 - picker.v) * parts.sv_box.h,
        6.0,
        new_color.alpha(1.0),
        clip,
    );

    // 2. 中间控制行：左侧圆角预览色块 + 右侧双胶囊滑块（色相 & 透明度）。
    let preview_box = Rect::new(
        parts.preview_old.x,
        parts.preview_old.y,
        parts.preview_old.w + parts.preview_new.w,
        parts.preview_old.h,
    );
    draw_checkerboard(frame, preview_box, 4.0, p.sidebar_bg, p.popup_border);
    if picker.rgba() == picker.original.0 {
        frame.rect_clipped(preview_box, 6.0, new_color, preview_box);
    } else {
        frame.rect_clipped(parts.preview_old, 0.0, old_color, preview_box);
        frame.rect_clipped(parts.preview_new, 0.0, new_color, preview_box);
        frame.round_corners(preview_box, 6.0, p.popup_bg);
    }
    frame.stroke_rounded(
        preview_box,
        6.0,
        StrokeStyle::new(1.0),
        p.popup_border.alpha(0.25),
        clip,
    );

    // 色相滑块（6 段原生平滑色谱胶囊，无额外边框）。
    let hue_stops = [
        ColorStop::new(Color::hex(0xff0000), 0.0),
        ColorStop::new(Color::hex(0xffff00), 1.0 / 6.0),
        ColorStop::new(Color::hex(0x00ff00), 2.0 / 6.0),
        ColorStop::new(Color::hex(0x00ffff), 3.0 / 6.0),
        ColorStop::new(Color::hex(0x0000ff), 4.0 / 6.0),
        ColorStop::new(Color::hex(0xff00ff), 5.0 / 6.0),
        ColorStop::new(Color::hex(0xff0000), 1.0),
    ];
    let bar_r = parts.hue_bar.h / 2.0;
    frame.fill_gradient(
        parts.hue_bar,
        bar_r,
        GradientShape::Linear(90.0),
        &hue_stops,
        clip,
    );
    draw_slider_thumb(frame, parts.hue_bar, picker.h / 360.0, pure_hue, clip);

    // 透明度滑块（浅棋盘格底 + 原生平滑渐变胶囊，无额外边框）。
    draw_checkerboard(frame, parts.alpha_bar, 3.5, p.sidebar_bg, p.popup_border);
    frame.round_corners(parts.alpha_bar, bar_r, p.popup_bg);
    let alpha_stops = [
        ColorStop::new(new_color.alpha(0.0), 0.0),
        ColorStop::new(new_color.alpha(1.0), 1.0),
    ];
    frame.fill_gradient(
        parts.alpha_bar,
        bar_r,
        GradientShape::Linear(90.0),
        &alpha_stops,
        clip,
    );
    draw_slider_thumb(frame, parts.alpha_bar, picker.alpha, new_color, clip);

    // 3. 底部信息栏：轻底色胶囊承托等宽色值与格式切换按钮（无多余边框）。
    let readout = Rect::new(
        parts.sv_box.x,
        parts.format_button.y,
        (parts.format_button.x - 6.0 - parts.sv_box.x).max(0.0),
        parts.format_button.h,
    );
    frame.rect_clipped(readout, 6.0, p.sidebar_bg, clip);
    draw_centered_label(
        frame,
        readout,
        Font::mono(app.fonts.ui_small),
        app.fonts.ui_small,
        &picker.formatted(),
        p.text,
    );

    frame.rect_clipped(parts.format_button, 6.0, p.sidebar_bg, clip);
    draw_centered_label(
        frame,
        parts.format_button,
        Font::ui(app.fonts.ui_small),
        app.fonts.ui_small,
        picker.format_tag(),
        p.text_muted,
    );

    // 4. 批注的预设颜色：圆形色块，与当前颜色相同的外加一圈强调色。
    let [r, g, b, _] = picker.rgba();
    for (rect, rgb) in parts.swatches.iter().flatten().zip(PALETTE) {
        let radius = rect.h / 2.0;
        frame.rect_clipped(*rect, radius, Color::hex(rgb), clip);
        let line = StrokeStyle::new(1.0);
        frame.stroke_rounded(*rect, radius, line, p.popup_border, clip);
        if rgb == u32::from_be_bytes([0, r, g, b]) {
            let ring = rect.inset(-3.0, -3.0);
            frame.stroke_rounded(ring, radius + 3.0, StrokeStyle::new(1.5), p.accent, clip);
        }
    }
}

fn draw_slider_thumb(frame: &mut Frame<'_>, bar: Rect, t: f32, fill: Color, clip: Rect) {
    let r = bar.h / 2.0;
    let cx = (bar.x + t * bar.w).clamp(bar.x + 5.5, bar.right() - 5.5);
    draw_thumb(frame, cx, bar.y + r, 5.5, fill, clip);
}

fn draw_centered_label(
    frame: &mut Frame<'_>,
    rect: Rect,
    font: Font,
    size: f32,
    text: &str,
    color: Color,
) {
    let w = frame.measure(font, text);
    let x = rect.x + ((rect.w - w) / 2.0).max(4.0);
    let y = (rect.y + (rect.h + size * 0.72) / 2.0).round();
    frame.text(font, (x, y), text, color, rect);
}

fn rgba_to_color([r, g, b, a]: [u8; 4]) -> Color {
    let rgb = u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b);
    Color::hex(rgb).alpha(f32::from(a) / 255.0)
}

fn rgb_f32_to_color(r: f32, g: f32, b: f32, a: f32) -> Color {
    let byte = |x: f32| (x.clamp(0.0, 1.0) * 255.0).round() as u8;
    rgba_to_color([byte(r), byte(g), byte(b), byte(a)])
}

fn draw_checkerboard(frame: &mut Frame<'_>, rect: Rect, step: f32, light: Color, dark: Color) {
    frame.rect_clipped(rect, 0.0, light, rect);
    let cols = (rect.w / step).ceil() as usize;
    let rows = (rect.h / step).ceil() as usize;
    for r in 0..rows {
        for c in 0..cols {
            if (r + c) % 2 == 1 {
                let cell = Rect::new(
                    rect.x + c as f32 * step,
                    rect.y + r as f32 * step,
                    step,
                    step,
                );
                frame.rect_clipped(cell, 0.0, dark.alpha(0.28), rect);
            }
        }
    }
}

fn draw_thumb(frame: &mut Frame<'_>, cx: f32, cy: f32, radius: f32, fill: Color, clip: Rect) {
    let outer = Rect::new(
        cx - radius - 1.0,
        cy - radius - 1.0,
        (radius + 1.0) * 2.0,
        (radius + 1.0) * 2.0,
    );
    let ring = Rect::new(cx - radius, cy - radius, radius * 2.0, radius * 2.0);
    let inner = Rect::new(
        cx - radius + 2.0,
        cy - radius + 2.0,
        (radius - 2.0) * 2.0,
        (radius - 2.0) * 2.0,
    );
    frame.rect_clipped(outer, radius + 1.0, Color::hex(0x000000).alpha(0.28), clip);
    frame.rect_clipped(ring, radius, Color::hex(0xffffff), clip);
    frame.rect_clipped(inner, radius - 2.0, fill, clip);
}
