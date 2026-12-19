//! 左侧活动栏的绘制（Forge 风格 Islands 外观）：圆角按钮、选中底色和角标。

use super::*;
use crate::app::RailButton;

/// 把 `fg` 按 `t` 叠在不透明的 `bg` 上。
fn mix(fg: Color, bg: Color, t: f32) -> Color {
    Color {
        r: bg.r + (fg.r - bg.r) * t,
        g: bg.g + (fg.g - bg.g) * t,
        b: bg.b + (fg.b - bg.b) * t,
        a: 1.0,
    }
}

/// 绘制活动栏：底色沿用窗口外框，按钮按选中、悬停状态着色。
pub(in crate::view) fn draw_rail(app: &App, frame: &mut Frame<'_>) {
    let p = &*app.palette;
    let rail = app.layout.rail;
    if rail.w <= 0.0 || rail.h <= 0.0 {
        return;
    }
    // 底色沿用窗口背景（顶栏/活动栏的工程晕染或窗框底色），这里不再铺满实色。

    for (rect, button) in app.rail_buttons() {
        let active = app.rail_active(button);
        let hovered = app.pointer.hover == Hover::Rail(button);
        let clip = rail;

        if active {
            let ring = mix(p.accent, p.frame_bg, 0.55);
            let fill = mix(p.accent, p.frame_bg, 0.18);
            frame.rect_clipped(rect, RADIUS_ROW, ring, clip);
            frame.rect_clipped(rect.inset(1.0, 1.0), RADIUS_ROW - 1.0, fill, clip);
        } else if hovered {
            frame.rect_clipped(rect, RADIUS_ROW, p.hover, clip);
        }

        let color = if active || hovered {
            p.text
        } else {
            p.text_muted
        };
        let c = center(rect);
        match button {
            RailButton::Files => icons::forge::project(frame, c, 18.0, color, clip),
            RailButton::Commit => icons::forge::commit(frame, c, 18.0, color, clip),
            RailButton::Terminal => icons::forge::square_terminal(frame, c, 18.0, color, clip),
            RailButton::Run => icons::forge::play_outline(frame, c, 17.0, color, clip),
            RailButton::GitLog => icons::forge::vcs(frame, c, 18.0, color, clip),
        }

        // 有运行中的配置时，运行按钮右下角显示一颗绿点（Forge `.rail-dot`：6px，距右/下 3px，
        // 外圈 1.5px 与底色隔开）。
        if button == RailButton::Run && app.any_run_running() {
            let cx = rect.right() - 3.0 - 3.0;
            let cy = rect.bottom() - 3.0 - 3.0;
            let ring = if active {
                mix(p.accent, p.frame_bg, 0.18)
            } else {
                p.frame_bg
            };
            frame.rect_clipped(Rect::new(cx - 4.5, cy - 4.5, 9.0, 9.0), 4.5, ring, clip);
            frame.rect_clipped(
                Rect::new(cx - 3.0, cy - 3.0, 6.0, 6.0),
                3.0,
                Color::hex(0x55A76A),
                clip,
            );
        }

        if button == RailButton::Commit
            && let Some(count) = app.rail_badge(button)
        {
            let text_w = frame.measure(Font::ui(9.0), &count);
            let w = (text_w + 8.0).max(15.0);
            let badge = Rect::new(rect.right() - w + 2.0, rect.bottom() - 12.0, w, 14.0);
            frame.rect_clipped(badge, 7.0, p.accent, clip);
            let x = badge.x + (badge.w - text_w) / 2.0;
            label(frame, app, 9.0, (x, badge), &count, p.text_on_accent, clip);
        }
    }
}