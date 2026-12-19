//! 编辑区右上角的提示条。

use super::*;
use crate::app::NoticeButton;

/// 绘制提示 `notice`：靠在所在区域（[`App::overlay_area`]）的右侧，上边位于 `top`。
///
/// 配置问题和服务器故障的说明按可用宽度换行，其他过长的说明从中间截短。
/// 正在进行的操作显示转动的图标和取消按钮。
pub(super) fn draw_notice(
    app: &App,
    frame: &mut Frame<'_>,
    notice: &Notice,
    top: f32,
) -> NoticeHit {
    let p = &*app.palette;
    let area = app.overlay_area();
    let (size, small) = (app.fonts.ui, app.fonts.ui_small);
    let label = notice.action.as_ref().map(NoticeAction::label);
    let secondary = notice
        .action
        .as_ref()
        .and_then(NoticeAction::secondary_label);
    let mut measure = |label: Option<&str>| {
        label.map_or(0.0, |label| frame.measure(Font::ui(size), label) + 24.0)
    };
    let (primary_w, secondary_w) = (measure(label), measure(secondary));
    let fix = matches!(
        notice.action,
        Some(NoticeAction::OpenConfig(_, _, _, Some(_)))
    )
    .then(|| winc_i18n::t!("config-move-options"));
    let button_w = primary_w + secondary_w + measure(fix);
    let closable = !notice.busy();
    let close_w = if closable { BUTTON_SMALL + 6.0 } else { 0.0 };
    // 左侧留给图标，文字右边留 16。
    let pad = NOTICE_TEXT_X + 16.0;
    let room = (area.w - 2.0 * NOTICE_MARGIN - 20.0 - pad - button_w - close_w).max(0.0);
    let message = ellipsize(frame, &notice.text, size, room);
    let detail = notice.detail.as_deref().unwrap_or_default();
    let wrap = matches!(
        notice.action,
        Some(NoticeAction::OpenConfig(..) | NoticeAction::LspFailure { .. })
    );
    let rows = wrap
        .then(|| notice.wrapped_rows(room, small, |text| detail_rows(frame, text, small, room)));
    let lines = rows
        .iter()
        .flatten()
        .take_while(|(start, end)| start < end)
        .map(|&(start, end)| &detail[start..end])
        .chain((!wrap).then_some(detail).into_iter().flat_map(str::lines));
    let mut text_w = frame.measure(Font::ui(size), &message);
    let mut count = 0;
    for line in lines.clone() {
        count += 1;
        text_w = text_w.max(frame.measure(Font::ui(small), line).min(room));
    }
    let width = text_w + pad + button_w + close_w;
    // 消息一行与上边的距离不随说明变化。说明每行的高度为小字号的行高，提示条加高同样的高度。
    let line_small = (small * LINE_HEIGHT_RATIO).round();
    let detail_h = count as f32 * line_small;
    let x = area.right() - NOTICE_MARGIN - width;
    let rect = Rect::new(x, top.round(), width, NOTICE_H + detail_h);
    let line_h = (size * LINE_HEIGHT_RATIO).round();
    let message_row = Rect::new(rect.x, rect.y + (NOTICE_H - line_h) / 2.0, rect.w, line_h);

    // 浮层统一用白底卡片，只用图标的颜色区分提示的种类，不整块铺底色。
    draw_card(frame, p, rect, RADIUS_BAR, p.popup_bg);
    let icon = (
        rect.x + NOTICE_ICON_X,
        text_icon_center_y(app, message_row, size, &message),
    );
    if notice.busy() {
        icons::refresh_turned(frame, icon, icons::spin_turn(), p.text_muted, rect);
    } else {
        draw_kind_icon(app, frame, notice.kind, icon, rect);
    }
    let text_x = rect.x + NOTICE_TEXT_X;
    ui_text(frame, app, text_x, message_row, &message, p.text, rect);
    for (i, line) in lines.enumerate() {
        let line = if wrap {
            Cow::Borrowed(line)
        } else {
            ellipsize(frame, line, small, room)
        };
        let y = message_row.bottom() + i as f32 * line_small;
        let row = Rect::new(rect.x, y, rect.w, line_small);
        ui_text_small(frame, app, text_x, row, &line, p.text_muted, rect);
    }

    let y = rect.y + (rect.h - BUTTON_SMALL) / 2.0;
    let close = closable.then(|| {
        let close = Rect::new(
            rect.right() - 6.0 - BUTTON_SMALL,
            y,
            BUTTON_SMALL,
            BUTTON_SMALL,
        );
        let hovered = app.pointer.hover == Hover::NoticeClose(notice.id);
        draw_button(frame, p, close, rect, hovered, false);
        let center = (close.x + close.w / 2.0, close.y + close.h / 2.0);
        icons::close(frame, center, 6.0, p.text_muted, close);
        close
    });
    let mut draw = |label: &str, left: f32, width: f32, secondary: NoticeButton| {
        let button = Rect::new(left, y, width - 8.0, BUTTON_SMALL);
        let hovered = app.pointer.hover == Hover::NoticeButton(notice.id, secondary);
        draw_button(frame, p, button, rect, hovered, false);
        ui_text(frame, app, button.x + 8.0, button, label, p.accent, rect);
        button
    };
    let left = rect.right() - close_w - button_w;
    let button = label.map(|label| draw(label, left, primary_w, NoticeButton::Primary));
    let secondary = secondary.map(|label| {
        draw(
            label,
            left + primary_w,
            secondary_w,
            NoticeButton::Secondary,
        )
    });
    let fix = fix.map(|label| {
        draw(
            label,
            left + primary_w + secondary_w,
            button_w - primary_w - secondary_w,
            NoticeButton::MoveOptions,
        )
    });
    NoticeHit {
        id: notice.id,
        card: rect,
        button,
        secondary,
        fix,
        close,
    }
}

/// 优先在空白处换行，过长的词按字素拆分，记录前九行的字节范围。
fn detail_rows(frame: &mut Frame<'_>, text: &str, size: f32, room: f32) -> [(usize, usize); 9] {
    let mut rows = [(0, 0); 9];
    let mut n = 0;
    let mut offset = 0;
    for chunk in text.split_inclusive('\n') {
        let mut line = chunk.trim_end_matches(['\r', '\n']);
        let stop = offset + line.len();
        offset += chunk.len();
        while !line.is_empty() {
            let mut width = 0.0;
            let mut end = line.len();
            let mut space = None;
            for (at, part) in line.grapheme_indices(true) {
                if at > 0 && part.trim().is_empty() {
                    space = Some(at);
                }
                width += frame.measure(Font::ui(size), part);
                if width > room && at > 0 {
                    end = space.unwrap_or(at);
                    break;
                }
            }
            let start = stop - line.len();
            rows[n] = (start, start + end);
            n += 1;
            if n == rows.len() {
                return rows;
            }
            line = line[end..].trim_start();
        }
    }
    rows
}
