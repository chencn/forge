//! 使用栏上的按钮底色绘制插件图标和文字。

use winc_config::plugin::ButtonLocation;

use super::*;
use crate::app::plugins::{ICON_EDGE, MORE_BUTTON, VisibleButton};

pub(super) fn draw_placed_buttons(
    app: &App,
    frame: &mut Frame<'_>,
    bar: ButtonLocation,
    area: Rect,
) {
    let buttons = app.visible_plugin_buttons(bar);
    for &(button, index) in app.plugin_button_rects(bar) {
        if index == MORE_BUTTON {
            draw_more(app, frame, bar, button, area);
        } else if let Some(content) = buttons.iter().find(|entry| entry.index == index) {
            draw(app, frame, bar, content, button, area);
        }
    }
}

/// 绘制工具栏的「更多」按钮，菜单打开时显示为按下状态。
fn draw_more(app: &App, frame: &mut Frame<'_>, bar: ButtonLocation, rect: Rect, clip: Rect) {
    let p = &app.palette;
    let open = app.overlays.menu_button == Some(MenuButton::PluginOverflow);
    let hovered = app.pointer.hover == Hover::PluginButton(bar, MORE_BUTTON);
    draw_button(frame, p, rect, clip, hovered, open);
    let color = if hovered || open {
        p.text
    } else {
        p.text_muted
    };
    icons::more(frame, center(rect), color, rect.intersect(clip));
}

pub(super) fn draw_toolbar(app: &App, frame: &mut Frame<'_>) {
    let bar = app.layout.plugin_toolbar;
    if bar.h <= 0.0 {
        return;
    }
    let line = Rect::new(bar.x, bar.y, bar.w, 1.0_f32.min(bar.h));
    frame.rect(line, app.palette.separator);
    draw_placed_buttons(app, frame, ButtonLocation::Toolbar, bar);
}

pub(super) fn draw_status_buttons(
    app: &App,
    frame: &mut Frame<'_>,
    bar: Rect,
    right: &mut f32,
) -> Vec<(Rect, usize)> {
    let location = ButtonLocation::StatusBar;
    let mut hits = Vec::new();
    for button in app.visible_plugin_buttons(location) {
        if *right - button.width < bar.x {
            break;
        }
        let rect = Rect::new(
            *right - button.width,
            bar.y + 4.0,
            button.width,
            bar.h - 8.0,
        );
        draw(app, frame, location, button, rect, bar);
        *right -= button.width + TAB_GAP;
        hits.push((rect, button.index));
    }
    hits
}

fn draw(
    app: &App,
    frame: &mut Frame<'_>,
    bar: ButtonLocation,
    content: &VisibleButton,
    rect: Rect,
    clip: Rect,
) {
    let p = &app.palette;
    let hovered = app.pointer.hover == Hover::PluginButton(bar, content.index);
    let pressed = hovered && app.plugin_button_pressed(bar, content.index);
    draw_button(frame, p, rect, clip, hovered, pressed);
    let clip = rect.intersect(clip);
    // 命令正在后台运行时显示转动的圆弧，悬停时显示停止图标，点击即停止。
    if app.plugin_button_running(bar, content.index) {
        if hovered {
            icons::stop(frame, center(rect), p.error, clip);
        } else {
            icons::spinner(frame, center(rect), 5.0, icons::spin_turn(), p.text, clip);
        }
    } else if let Some(pixels) = &content.pixels {
        let pixels = &pixels[usize::from(hovered)];
        let scale = ICON_EDGE / pixels.width.max(pixels.height) as f32;
        let (w, h) = (pixels.width as f32 * scale, pixels.height as f32 * scale);
        let (x, y) = center(rect);
        let icon = Rect::new(x - w / 2.0, y - h / 2.0, w, h);
        frame.pixels_scaled(icon, pixels.width, pixels.height, &pixels.rgba, clip);
    } else if !content.icon {
        let size = if bar == ButtonLocation::TabBar {
            app.fonts.ui
        } else {
            app.fonts.ui_small
        };
        let text = ellipsize(
            frame,
            &content.title,
            size,
            (rect.w - TAB_GAP * 2.0).max(0.0),
        );
        let x = rect.x + (rect.w - frame.measure(Font::ui(size), &text)) / 2.0;
        let color = if hovered { p.text } else { p.text_muted };
        label(frame, app, size, (x, rect), &text, color, clip);
    }
}
