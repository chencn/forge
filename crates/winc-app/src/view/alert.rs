//! 窗口里画出来的提示框（没有系统提示框时，见 `app/lifecycle/alert.rs`）：窗口上铺一层遮罩，
//! 中间一张卡片，上面是主句和说明，下面左边是「不再询问」这样的勾选框，右边一排按钮。
//! 第一个按钮是默认按钮（↩），排在最右边、铺强调色；危险操作的按钮文字用错误色。一行放不下
//! 按钮时先把卡片略微加宽，还不够再改为纵向排列，每个按钮占满内容区的宽度，默认按钮在最上面，
//! 过长的按钮文字截短。卡片的内边距，按钮和勾选框的样式，以及出现、消失时连同遮罩一起淡入淡出，
//! 都与功能对话框（`view/dialog.rs`）相同。各部分的位置记回提示框，悬停和点击按它判断。

use super::*;
use crate::app::{AlertPart, AlertParts, InAppAlert};

/// 卡片的内边距（逻辑像素）。
const PAD: f32 = SETTINGS_PAD;
/// 按钮的高度（逻辑像素）。
const BUTTON_H: f32 = SETTINGS_CONTROL_H;
/// 相邻两个按钮的间距（逻辑像素）。
const BUTTON_GAP: f32 = 8.0;
/// 主句、说明一行的高度（逻辑像素）。
const LINE: f32 = 20.0;
/// 卡片的最小宽度（逻辑像素）；内容更宽时加宽，最宽与功能对话框相同（`DIALOG_W`）。
const MIN_W: f32 = 320.0;
/// 为放下一行按钮，卡片最多加宽到的宽度（逻辑像素）。
const WIDE_W: f32 = 560.0;

/// 绘制窗口内的提示框（打开着时），并把各部分的位置记回提示框；关闭后淡出期间绘制最后一帧。
pub(super) fn draw(app: &mut App, frame: &mut Frame<'_>) {
    app.track_card(Card::Alert, app.overlays.alert.is_some());
    let Some(alert) = app.overlays.alert.as_ref() else {
        if let Some((clock, _, _)) = app.motion.alert_card.closing() {
            let fade = dialog_curve(false, clock).0;
            let scrim = app.palette.scrim;
            frame.rect(app.layout.window, scrim.alpha(scrim.a * fade));
        }
        draw_card_ghost(app, frame, Card::Alert);
        return;
    };
    let p = &*app.palette;
    let window = app.layout.window;
    let (size, small) = (app.fonts.ui, app.fonts.ui_small);
    let (buttons, checkbox) = row_widths(frame, size, alert);
    // 一行按钮比 `DIALOG_W` 的内容区宽一点时（英文的按钮文字较长），卡片加宽到刚好放下，
    // 再宽就纵向排列。
    let regular = (natural_width(frame, (size, small), alert) + 2.0 * PAD).clamp(MIN_W, DIALOG_W);
    let row = buttons.ceil() + 2.0 * PAD;
    let widened = if row <= WIDE_W {
        regular.max(row)
    } else {
        regular
    };
    // 向上取整，避免本来放得下的一行因少了不足一个像素而再次折行。
    let width = widened.ceil().min(window.w - 32.0).max(160.0);
    let text_w = width - 2.0 * PAD;

    let message: Vec<String> = lines(frame, size, &alert.message, text_w);
    let detail: Vec<String> = if alert.detail.is_empty() {
        Vec::new()
    } else {
        lines(frame, small, &alert.detail, text_w)
    };
    let text_h = message.len() as f32 * LINE
        + if detail.is_empty() {
            0.0
        } else {
            6.0 + detail.len() as f32 * (LINE - 2.0)
        };
    // 按钮一行放不下时纵向排列。需要勾选确认或勾选框与按钮排不下时另起一行，长标签不被截短。
    let vertical = buttons > text_w;
    let stacked =
        checkbox > 0.0 && (vertical || alert.require_checked || buttons + checkbox > text_w);
    let extra = if stacked { BUTTON_H + BUTTON_GAP } else { 0.0 };
    let footer_h = PAD + extra + buttons_h(alert.buttons.len(), vertical) + PAD;
    let max_height = (window.h - 32.0).max(160.0);
    let max_body_h = (max_height - PAD - footer_h).max(LINE);
    let body_h = text_h.min(max_body_h);
    let max_scroll = (text_h - body_h).max(0.0);
    let height = PAD + body_h + footer_h;
    let card = Rect::new(
        (window.x + (window.w - width) / 2.0).round(),
        (window.y + (window.h - height) / 2.0).round(),
        width,
        height,
    );

    let fade = match app.motion.alert_card.motion {
        Some((true, clock)) => dialog_curve(true, clock).0,
        _ => 1.0,
    };
    frame.rect(window, p.scrim.alpha(p.scrim.a * fade));
    draw_moving_card(app, frame, Card::Alert, card, |app, frame| {
        draw_contents(
            app,
            frame,
            card,
            (&message, &detail),
            (vertical, stacked),
            (body_h, max_scroll),
        );
    });
}

/// 绘制卡片 `card` 和其中的主句、说明、按钮、勾选框，并把各部分的位置记回提示框。
fn draw_contents(
    app: &mut App,
    frame: &mut Frame<'_>,
    card: Rect,
    (message, detail): (&[String], &[String]),
    (vertical, stacked): (bool, bool),
    (body_h, max_scroll): (f32, f32),
) {
    let Some((scroll, keyboard)) = app.overlays.alert.as_mut().map(|alert| {
        alert.scroll = alert.scroll.clamp(0.0, max_scroll);
        (alert.scroll, alert.keyboard)
    }) else {
        return;
    };
    let palette = std::sync::Arc::clone(&app.palette);
    let p = &*palette;
    let size = app.fonts.ui;
    let text_w = card.w - 2.0 * PAD;
    draw_card(frame, p, card, RADIUS_CARD, p.editor_bg);

    // 主句和说明：内容超出卡片可用高度时在视口内裁剪滚动，底部勾选框和按钮固定可见。
    let body = Rect::new(card.x + PAD, card.y + PAD, text_w, body_h);
    let mut y = body.y - scroll;
    for line in message {
        let row = Rect::new(body.x, y, text_w, LINE);
        if row.bottom() >= body.y && row.y <= body.bottom() {
            ui_text(frame, app, row.x, row, line, p.text, body);
        }
        y += LINE;
    }
    if !detail.is_empty() {
        y += 6.0;
        for line in detail {
            let row = Rect::new(body.x, y, text_w, LINE - 2.0);
            if row.bottom() >= body.y && row.y <= body.bottom() {
                ui_text_small(frame, app, row.x, row, line, p.text_muted, body);
            }
            y += LINE - 2.0;
        }
    }
    if max_scroll > 0.0 && body.h > 0.0 {
        let track = Rect::new(body.x, body.y, card.w - PAD - 4.0, body.h);
        let thumb = winc_layout::settings_thumb(track, scroll, max_scroll);
        let look = app.scrollbar_look(ScrollArea::Alert, 0, scroll, thumb.map(|_| track));
        if let Some(thumb) = thumb
            && look.opacity > 0.0
        {
            frame.rounded(thumb, 2.0, look.color(p.scrollbar, p.scrollbar_active));
        }
        let sep_y = (body.bottom() + PAD / 2.0).round();
        frame.rect_clipped(
            Rect::new(card.x + PAD, sep_y, text_w, 1.0),
            0.0,
            p.separator,
            card,
        );
    }

    let Some(alert) = app.overlays.alert.as_ref() else {
        return;
    };
    // 按钮：一行时第一个在最右边，其余依次向左；纵向时第一个在最上面，其余依次向下。
    let top = card.bottom() - PAD - buttons_h(alert.buttons.len(), vertical);
    let mut right = card.right() - PAD;
    let mut buttons = Vec::with_capacity(alert.buttons.len());
    for (i, button) in alert.buttons.iter().enumerate() {
        let rect = if vertical {
            let y = top + i as f32 * (BUTTON_H + BUTTON_GAP);
            Rect::new(card.x + PAD, y, text_w, BUTTON_H)
        } else {
            let w = fitted_button_w(frame, size, &button.title);
            let rect = Rect::new(right - w, top, w, BUTTON_H);
            right = rect.x - BUTTON_GAP;
            rect
        };
        let title = match vertical {
            true => truncate_end(frame, &button.title, size, rect.w - 2.0 * DIALOG_BUTTON_PAD),
            false => Cow::Borrowed(button.title.as_str()),
        };
        let enabled = alert.button_enabled(i);
        let hovered = enabled && alert.hover == Some(AlertPart::Button(i));
        let primary = i == 0 && button.key.is_none();
        let role = match (primary, button.destructive) {
            (true, true) => ButtonRole::PrimaryDestructive,
            (true, false) => ButtonRole::Primary,
            (false, true) => ButtonRole::Destructive,
            (false, false) => ButtonRole::Normal,
        };
        draw_action_button(app, frame, rect, &title, role, enabled, hovered);
        if keyboard && enabled && alert.focus == AlertPart::Button(i) {
            ring(frame, rect, p.accent, card);
        }
        buttons.push(rect);
    }

    // 勾选框在按钮那一行的左边。需要勾选确认或排不下时在所有按钮上方占一行。
    let checkbox = alert.suppression.as_ref().map(|text| {
        let w = frame.measure(Font::ui(size), text) + 20.0;
        let (y, room) = match stacked {
            true => (top - BUTTON_GAP - BUTTON_H, text_w),
            false => (top, right - card.x - PAD),
        };
        let row = Rect::new(card.x + PAD, y, w.min(room), BUTTON_H);
        let label = truncate_end(frame, text, size, row.w - 20.0);
        draw_check_option(app, frame, row, &label, alert.checked);
        if keyboard && alert.focus == AlertPart::Checkbox {
            ring(frame, row, p.accent, card);
        }
        row
    });

    if let Some(alert) = app.overlays.alert.as_mut() {
        alert.parts = AlertParts {
            buttons,
            checkbox,
            body,
            max_scroll,
        };
    }
}

/// 在 `rect` 外绘制键盘焦点环。
fn ring(frame: &mut Frame<'_>, rect: Rect, color: Color, clip: Rect) {
    super::dialog::focus_outline(frame, rect.inset(-2.0, -2.0), RADIUS_ROW + 2.0, color, clip);
}

/// 返回 `count` 个按钮占的高度（逻辑像素）：纵向时一个一行，否则都在一行。
fn buttons_h(count: usize, vertical: bool) -> f32 {
    let rows = if vertical { count } else { 1 };
    rows as f32 * (BUTTON_H + BUTTON_GAP) - BUTTON_GAP
}

/// 返回不折行时提示框内容的宽度（逻辑像素）：主句、说明各段与按钮一行（含勾选框）中最宽的。
fn natural_width(frame: &mut Frame<'_>, (size, small): (f32, f32), alert: &InAppAlert) -> f32 {
    let mut widest = |size: f32, text: &str| {
        (text.split('\n'))
            .map(|line| frame.measure(Font::ui(size), line))
            .fold(0.0, f32::max)
    };
    let text = widest(size, &alert.message).max(widest(small, &alert.detail));
    let (buttons, checkbox) = row_widths(frame, size, alert);
    if alert.require_checked {
        text.max(buttons).max(checkbox)
    } else {
        text.max(buttons + checkbox)
    }
}

/// 返回按钮一行的宽度，以及勾选框连同它与按钮之间距离的宽度（没有勾选框时为 0）。
fn row_widths(frame: &mut Frame<'_>, size: f32, alert: &InAppAlert) -> (f32, f32) {
    let buttons: f32 = (alert.buttons.iter())
        .map(|b| fitted_button_w(frame, size, &b.title))
        .sum::<f32>()
        + BUTTON_GAP * alert.buttons.len().saturating_sub(1) as f32;
    let checkbox = (alert.suppression.as_deref()).map_or(0.0, |text| {
        frame.measure(Font::ui(size), text) + 20.0 + 2.0 * BUTTON_GAP
    });
    (buttons, checkbox)
}

/// 按宽度 `width` 折好 `text`：先按换行符分段，每段再折行；空行保留。
fn lines(frame: &mut Frame<'_>, size: f32, text: &str, width: f32) -> Vec<String> {
    let mut out = Vec::new();
    for paragraph in text.split('\n') {
        if paragraph.is_empty() {
            out.push(String::new());
            continue;
        }
        out.extend(
            git::log::wrap(frame, size, paragraph, width)
                .into_iter()
                .map(str::to_owned),
        );
    }
    out
}
