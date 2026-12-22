//! 绘制各栏上的内置按钮和插件按钮，两者使用同样的底色和悬停效果。

use winc_config::plugin::ButtonLocation;

use super::*;
use crate::app::BarButtonId;
use crate::app::bar_buttons::{BuiltinButton, PLACED, STATUS};
use crate::app::plugins::{ICON_EDGE, MORE_BUTTON, VisibleButton};

pub(super) fn draw_placed_buttons(
    app: &App,
    frame: &mut Frame<'_>,
    bar: ButtonLocation,
    area: Rect,
) {
    for (&rect, button) in app.layout.bar_buttons.iter().zip(&PLACED) {
        if button.bar == bar && rect.w > 0.0 {
            draw_builtin(app, frame, button, rect, area);
        }
    }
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
    let hovered = app.pointer.hover == Hover::BarButton(BarButtonId::Plugin(bar, MORE_BUTTON));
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

/// 返回文件树标题行上全部插件按钮占的宽度，含各按钮右侧的间隔。
pub(super) fn sidebar_buttons_width(app: &App) -> f32 {
    (app.visible_plugin_buttons(ButtonLocation::Sidebar).iter())
        .map(|button| button.width.max(BUTTON_SMALL) + BUTTON_GAP)
        .sum()
}

/// 在文件树标题行 `header` 中 `left` 与 `right` 之间从右向左绘制插件按钮，放不下的不显示，返回
/// 各按钮的区域。
pub(super) fn draw_sidebar_buttons(
    app: &App,
    frame: &mut Frame<'_>,
    header: Rect,
    (left, mut right): (f32, f32),
) -> Vec<(Rect, usize)> {
    let location = ButtonLocation::Sidebar;
    let mut hits = Vec::new();
    for button in app.visible_plugin_buttons(location) {
        let width = button.width.max(BUTTON_SMALL);
        if right - width < left {
            break;
        }
        let y = header.y + (header.h - BUTTON_SMALL) / 2.0;
        let rect = Rect::new(right - width, y, width, BUTTON_SMALL);
        draw(app, frame, location, button, rect, header);
        right = rect.x - BUTTON_GAP;
        hits.push((rect, button.index));
    }
    hits
}

/// 绘制内置按钮 `button`：出现、消失时图标和底色随比例淡入淡出，图标随之缩放。
fn draw_builtin(app: &App, frame: &mut Frame<'_>, button: &BuiltinButton, rect: Rect, clip: Rect) {
    let p = &*app.palette;
    let id = BarButtonId::Builtin(button.action);
    let hovered = button.present(app) && app.pointer.hover == Hover::BarButton(id);
    let look = (button.look)(app);
    let pressed = look.pressed || hovered && app.bar_button_pressed(id);
    let color = look.color.unwrap_or(match hovered {
        true => p.text,
        false => p.text_muted,
    });
    let (share, opacity) = button.reveal(app);
    frame.with_opacity(opacity, |frame| {
        draw_button(frame, p, rect, clip, hovered, pressed);
        let clip = rect.intersect(clip);
        (look.icon)(frame, center(rect), 0.6 + 0.4 * share, color, clip);
        if let Some(mark) = look.mark {
            let dot = Rect::new(rect.right() - 7.0, rect.y + 2.0, 5.0, 5.0);
            frame.rect_clipped(dot, 2.5, terminal::mark_color(p, mark), clip);
        }
    });
}

/// 从 `right` 起向左绘制状态栏上的内置按钮，返回响应点击的按钮及其区域。
pub(super) fn draw_status_builtins(
    app: &App,
    frame: &mut Frame<'_>,
    bar: Rect,
    right: &mut f32,
) -> Vec<(Rect, Action)> {
    let mut hits = Vec::new();
    for button in &STATUS {
        let (share, _) = button.reveal(app);
        if share <= 0.0 {
            continue;
        }
        let (pill, _) = super::status::icon_slot(bar, right, 16.0, share);
        if pill.x < bar.x + super::status::MIN_RIGHT_X {
            continue;
        }
        draw_builtin(app, frame, button, pill, bar);
        if button.present(app) {
            hits.push((pill.intersect(bar), button.action));
        }
    }
    hits
}

pub(super) fn draw_status_buttons(
    app: &App,
    frame: &mut Frame<'_>,
    bar: Rect,
    right: &mut f32,
    gap: f32,
) -> Vec<(Rect, usize)> {
    let location = ButtonLocation::StatusBar;
    let mut hits = Vec::new();
    for button in app.visible_plugin_buttons(location) {
        if *right - button.width < bar.x + super::status::MIN_RIGHT_X {
            break;
        }
        let rect = Rect::new(
            *right - button.width,
            bar.y + 4.0,
            button.width,
            bar.h - 8.0,
        );
        draw(app, frame, location, button, rect, bar);
        *right -= button.width + gap;
        hits.push((rect.intersect(bar), button.index));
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
    let id = BarButtonId::Plugin(bar, content.index);
    let hovered = app.pointer.hover == Hover::BarButton(id);
    let pressed = hovered && app.bar_button_pressed(id);
    draw_button(frame, p, rect, clip, hovered, pressed);
    let clip = rect.intersect(clip);
    // 命令正在后台运行时显示转动的圆弧，悬停时显示停止图标，点击即停止。
    if app.plugin_button_running(bar, content.index) {
        if hovered {
            icons::stop(frame, center(rect), p.error, clip);
        } else {
            icons::spinner(frame, center(rect), 5.0, icons::spin_turn(), p.text, clip);
        }
    } else if let Some(icon) = content.builtin {
        let color = if hovered { p.text } else { p.text_muted };
        icons::stroke(frame, icon, center(rect), color, clip);
    } else if let Some(pixels) = &content.pixels {
        let pixels = &pixels[usize::from(hovered)];
        let scale = ICON_EDGE / pixels.width.max(pixels.height) as f32;
        let (w, h) = (pixels.width as f32 * scale, pixels.height as f32 * scale);
        let (x, y) = center(rect);
        let icon = Rect::new(x - w / 2.0, y - h / 2.0, w, h);
        frame.pixels_scaled(icon, pixels.width, pixels.height, &pixels.rgba, clip);
    } else if !content.svg {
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
