//! 目标分支输入框旁的候选列表，在对话框卡片之外单独绘制。

use super::*;
use crate::app::git::form::branches::{Label, VISIBLE};
use crate::app::{PICKER_ROW, POPUP_PAD};
use crate::view::popup_menu::{MARGIN, RIGHT_PAD, ROW_INSET, band_ink};

pub(super) fn draw(app: &mut App, frame: &mut Frame<'_>, field: Rect) {
    let Some(dialog) = &mut app.overlays.form_dialog else {
        return;
    };
    let FormKind::Transfer(form) = &mut dialog.kind else {
        return;
    };
    let Some(list) = form.suggestions.as_deref_mut() else {
        return;
    };
    let n = list.hits().len();
    if n == 0 {
        return;
    }

    let window = app.layout.window;
    let below = field.bottom() + 4.0;
    let above = field.y - 4.0;
    let room = |h: f32| ((h - MARGIN - 2.0 * POPUP_PAD) / PICKER_ROW) as usize;
    let down = room(window.bottom() - below).min(VISIBLE).min(n);
    let up = room(above - window.y).min(VISIBLE).min(n);
    let rows = down.max(up);
    if rows == 0 || field.w <= 2.0 * RIGHT_PAD {
        list.rows = 0;
        list.card = Rect::default();
        list.selected = None;
        list.hover = None;
        return;
    }
    list.rows = rows;
    let h = rows as f32 * PICKER_ROW + 2.0 * POPUP_PAD;
    let y = if down >= up { below } else { above - h };
    let card = Rect::new(field.x, y, field.w, h);
    list.card = card;
    list.first = list.first.min(n - rows);
    if let Some(i) = list.selected {
        list.first = list.first.clamp((i + 1).saturating_sub(rows), i);
    }

    let size = app.fonts.ui;
    let width = card.w - 2.0 * RIGHT_PAD;
    for i in list.first..list.first + rows {
        let slot = i % VISIBLE;
        let for_row = Some((i, width, size));
        if list.labels[slot].for_row != for_row {
            let name = list.name(i);
            let shown = ellipsize(frame, name, size, width);
            let shortened = match shown {
                Cow::Borrowed(_) => None,
                Cow::Owned(s) => Some(s),
            };
            let marks = list.marks(shortened.as_deref().unwrap_or(name));
            list.labels[slot] = Label {
                for_row,
                shortened,
                marks,
            };
        }
    }

    let p = &*app.palette;
    crate::view::draw_card(frame, p, card, RADIUS_POPUP, p.popup_bg);
    let clip = card.inset(0.0, POPUP_PAD);
    let Some(list) = app.branch_suggestions() else {
        return;
    };
    for i in list.first..list.first + rows {
        let y = clip.y + (i - list.first) as f32 * PICKER_ROW;
        let row = Rect::new(clip.x, y, clip.w, PICKER_ROW);
        let band = row.inset(ROW_INSET, 1.0);
        let (ink, marks) = if list.selected == Some(i) {
            frame.rect_clipped(band, RADIUS_ROW, p.accent_fill, clip);
            (band_ink(p).0, &[][..])
        } else {
            if list.hover == Some(i) {
                frame.rect_clipped(band, RADIUS_ROW, p.hover, clip);
            }
            (p.text, list.labels[i % VISIBLE].marks.as_slice())
        };
        let text = list.labels[i % VISIBLE]
            .shortened
            .as_deref()
            .unwrap_or_else(|| list.name(i));
        marked_label(
            frame,
            app,
            size,
            (row.x + RIGHT_PAD, row),
            text,
            marks,
            ink,
            clip,
        );
    }
    let scroll = list.first as f32 * PICKER_ROW;
    if let Some(thumb) = scrollbar_thumb(clip, scroll, n as f32 * PICKER_ROW) {
        draw_thumb(
            frame,
            p,
            thumb,
            ThumbLook {
                opacity: 1.0,
                heat: 0.0,
            },
        );
    }
}
