//! 诊断卡片：与悬停说明相同的卡片，依次是各条诊断（级别圆点、说明、来源与编号）、指针所指
//! 名字的说明，以及打开代码操作菜单的「快速修复」。各部分之间以细线分隔。

use std::cell::RefMut;

use super::*;
use crate::app::hits::DiagnosticCardHit;
use crate::app::lsp::card::{DiagnosticCard, EntryKey, EntryLayout, EntryLine};
use crate::app::lsp::hover::{HoverLine, TipLayout};
use crate::app::lsp::tip::{TipCard, TipHit, TipSection, TipSource};
use crate::keymap::Action;
use crate::theme::{BUTTON_GAP, BUTTON_SMALL};
use crate::view::popover::{
    EDGE, FOOTER_PAD, LINE_CENTER, PAD_X, RULE_GAP, pad_y, rule_y, text_box,
};
use crate::view::popup_menu::{ROW, ROW_INSET, SEPARATOR_INSET, band_ink};
use crate::view::tooltip::{
    TIP_LINE, draw_tip_rows, draw_tip_selection, hover_above, language_anchor, language_rect,
    tip_font, tip_layout, tip_span,
};

/// 来源与编号一行的高度（逻辑像素，18）：小号字，与悬停说明的行高 [`TIP_LINE`] 相同。
const DETAIL_LINE: f32 = TIP_LINE;

/// 相邻两条诊断之间的空隙（逻辑像素，4）。
///
/// 取自调参：各条诊断可以区分，卡片不显得松散。
const ENTRY_GAP: f32 = 4.0;

/// 绘制挂在 `card.at` 处的诊断卡片，返回卡片的位置和命中范围；位置不在屏幕上时不绘制。
///
/// 位置、宽度上限、圆角和阴影与悬停说明相同（见 `tooltip::language_rect`），开启
/// `editor.hoverAbove` 时优先放在所在行的上方。`hover` 为合并显示的名字说明，`fix` 为是否有
/// 可用的快速修复，`tip` 为卡片的种类，`opacity` 为不透明度。
/// 内容高于文字区域的一半时在卡片内滚动，「快速修复」固定在底部。
pub(super) fn draw_diagnostic_card(
    app: &App,
    frame: &mut Frame<'_>,
    (card, hover, fix): (&DiagnosticCard, Option<&[HoverLine]>, bool),
    (tip, opacity): (TipCard, f32),
    anchor: Option<Rect>,
) -> Option<(DiagnosticCardHit, TipHit)> {
    if app.overlay_area() != app.layout.editor {
        return None;
    }
    let anchor = anchor.or_else(|| language_anchor(app, card.at))?;
    let mark = 2.0 * PROBLEM_DOT;
    let max_w = TOOLTIP_MAX_WIDTH.min(app.layout.window.w - 8.0);
    let p = &*app.palette;
    let (font, small) = (Font::ui(app.fonts.ui), app.fonts.ui_small);
    // 复制按钮位于右上角，与首行同高；说明的右侧为它留出位置，出现时不遮住文字。
    let inset = LINE_CENTER - BUTTON_SMALL / 2.0;
    let reserve = (inset + BUTTON_SMALL + BUTTON_GAP - PAD_X).max(0.0);
    let room = (max_w - 2.0 * PAD_X - mark - reserve).max(1.0);
    let top_pad = pad_y(LINE_HEIGHT);
    // 有「快速修复」时末尾是一行菜单项，离卡片下边 `FOOTER_PAD`。
    let footer = if fix {
        RULE_GAP + ROW + FOOTER_PAD
    } else {
        0.0
    };
    let max_h = (app.layout.text.h / 2.0 - 2.0 * top_pad - footer).max(LINE_HEIGHT);

    let slot = usize::from(tip == TipCard::Hint);
    let entries = entry_layout(app, frame, slot, card, room);
    if !(entries.lines.iter()).any(|line| matches!(line, EntryLine::Message(..))) {
        return None;
    }
    let height = entries.map.height();
    // 名字的说明排在诊断之后。
    let layout = hover
        .filter(|lines| !lines.is_empty())
        .map(|lines| {
            tip_layout(
                app,
                app.lsp_tip_layout(),
                frame,
                lines,
                max_w,
                (false, false),
            )
        })
        .filter(|layout| !layout.rows.is_empty());
    let mut width = entries.width + mark + reserve;
    if let Some(layout) = &layout {
        width = width.max(layout.width);
    }
    let label = t!("lsp-quick-fix");
    let key = fix
        .then(|| crate::keymap::shortcut(Action::LspCodeActions))
        .flatten();
    if fix {
        // 快捷键与名称之间至少相隔 16 逻辑像素，与悬停提示的两栏相同。
        let key_w = (key.as_deref()).map_or(0.0, |key| 16.0 + frame.measure(Font::ui(small), key));
        width = width.max(frame.measure(font, label) + key_w);
    }
    let hover_h = layout
        .as_ref()
        .map_or(0.0, |layout| RULE_GAP + layout.height);
    let content = height + hover_h;
    let view_h = content.min(max_h);
    // 没有「快速修复」时，末行文字的中线与首行一样距卡片边缘 `LINE_CENTER`。
    let last = match (&layout, entries.lines.last()) {
        (Some(_), _) => TIP_LINE,
        (None, Some(EntryLine::Detail(_))) => DETAIL_LINE,
        (None, _) => LINE_HEIGHT,
    };
    let bottom_pad = if fix { footer } else { pad_y(last) };
    let w = (width + 2.0 * PAD_X).min(max_w).ceil();
    let h = top_pad + view_h + bottom_pad;
    let rect = language_rect(app, anchor, hover_above(app), (w, h));
    let view = Rect::new(rect.x, rect.y + top_pad, rect.w, view_h);
    let fix_rect = Rect::new(rect.x, rect.bottom() - FOOTER_PAD - ROW, rect.w, ROW);
    let text_x = rect.x + PAD_X + mark;
    // 卡片的细边框外沿紧挨诊断所在的行，指针从诊断移到卡片上时不经过卡片以外。
    let zone = Rect::new(rect.x, rect.y - EDGE, rect.w, rect.h + 2.0 * EDGE);
    let stamp = entries.stamp
        ^ layout
            .as_ref()
            .map_or(0, |layout| layout.stamp.rotate_left(1));
    let section = |source, x, y| TipSection { source, x, y };
    let hit = TipHit {
        card: tip,
        stamp,
        zone,
        view,
        content,
        sections: [
            Some(section(TipSource::Entries(slot), text_x, 0.0)),
            (layout.as_ref()).map(|_| section(TipSource::Tip, rect.x + PAD_X, height + RULE_GAP)),
        ],
    };
    let top = view.y - app.lsp_tip_scroll(tip, stamp).min(hit.max_scroll());
    let (mx, my) = app.mouse();
    let button_x = rect.right() - inset - BUTTON_SMALL;
    let button = Rect::new(button_x, rect.y + inset, BUTTON_SMALL, BUTTON_SMALL);
    let copy = zone.contains(mx, my).then_some(button);

    frame.with_opacity(opacity, |frame| {
        draw_card(frame, p, rect, RADIUS_POPUP, p.popup_bg);
        // 诊断末行的字形框下沿；分隔线位于它与下一部分首行字形框上沿的正中。
        let above = last_entry_box(app, frame, &entries, (rect, top));
        let rule = |frame: &mut Frame<'_>, (above, below): (f32, f32), clip: Rect| {
            let y = rule_y(above, below, frame.scale());
            let width = rect.w - 2.0 * SEPARATOR_INSET;
            let line = Rect::new(rect.x + SEPARATOR_INSET, y, width, 1.0);
            frame.rect_clipped(line, 0.0, p.separator, clip);
        };
        // 有「快速修复」时内容不越过其上方的分隔线。
        let footer_rule = fix.then(|| {
            let below = text_box(app, frame, fix_rect, font).0;
            let last = (layout.as_ref()).map_or(above, |layout| {
                last_tip_box(app, frame, layout, (rect, top + content))
            });
            (last.min(view.bottom()), below)
        });
        let clip = match footer_rule {
            Some((above, below)) => {
                let y = rule_y(above, below, frame.scale());
                Rect::new(rect.x, rect.y, rect.w, y - rect.y)
            }
            None => rect,
        };
        if let Some(span) = tip_span(app, &hit, 0) {
            draw_tip_selection(frame, p, &entries.map, (text_x, top), (clip, span));
        }
        draw_entries(app, frame, &entries, (rect, text_x, top), clip);
        if let Some(layout) = &layout {
            let start = top + height + RULE_GAP;
            let first = Rect::new(rect.x, start, rect.w, TIP_LINE);
            let below = text_box(app, frame, first, tip_font(layout.rows.first(), small)).0;
            rule(frame, (above, below), clip);
            let select = tip_span(app, &hit, 1);
            let text = (&**layout, None, false);
            draw_tip_rows(app, frame, text, (rect.x + PAD_X, start), (clip, select));
        }
        if let Some(bounds) = footer_rule {
            rule(frame, bounds, rect);
            draw_fix(app, frame, (rect, fix_rect), (label, key.as_deref()));
        }
        if let Some(button) = copy {
            draw_copy(app, frame, rect, button);
        }
    });
    let card_hit = DiagnosticCardHit {
        zone,
        fix: fix.then_some(fix_rect),
        copy,
        slot,
        doc: card.doc,
        at: card.at,
    };
    Some((card_hit, hit))
}

/// 在 `clip` 内绘制各条诊断：级别圆点、说明和来源；`rect` 为卡片，`text_x` 为文字的起点，
/// `top` 为第一行的上沿（窗口坐标，已减去滚动距离）。
fn draw_entries(
    app: &App,
    frame: &mut Frame<'_>,
    entries: &EntryLayout,
    (rect, text_x, top): (Rect, f32, f32),
    clip: Rect,
) {
    let p = &*app.palette;
    for line in &entries.lines {
        let (EntryLine::Message(row, _) | EntryLine::Detail(row)) = *line;
        let Some(row) = entries.map.rows.get(row) else {
            continue;
        };
        let band = Rect::new(rect.x, top + row.top, rect.w, row.height);
        if band.bottom() <= clip.y || band.y >= clip.bottom() {
            continue;
        }
        let text = entries.map.paras.get(row.para).and_then(Option::as_deref);
        let text = text
            .and_then(|text| text.get(row.bytes.clone()))
            .unwrap_or("");
        match *line {
            EntryLine::Message(_, dot) => {
                if let Some(severity) = dot {
                    let cy = icon_center_y(app, band, app.fonts.ui);
                    let r = PROBLEM_DOT / 2.0;
                    let dot = Rect::new(rect.x + PAD_X, cy - r, PROBLEM_DOT, PROBLEM_DOT);
                    frame.rect_clipped(dot, r, severity_color(p, severity), clip);
                }
                ui_text(frame, app, text_x, band, text, p.text, clip);
            }
            EntryLine::Detail(_) => {
                ui_text_small(frame, app, text_x, band, text, p.text_dim, clip);
            }
        }
    }
}

/// 在卡片 `rect` 底部的 `row` 中绘制「快速修复」一行：名称 `label` 与快捷键 `key`。
///
/// 该行是一行菜单项：悬停时底色与文字颜色与菜单相同。
fn draw_fix(
    app: &App,
    frame: &mut Frame<'_>,
    (rect, row): (Rect, Rect),
    (label, key): (&str, Option<&str>),
) {
    let p = &*app.palette;
    let (mx, my) = app.mouse();
    let (ink, dim) = if row.contains(mx, my) {
        let band = row.inset(ROW_INSET, 1.0);
        frame.rect_clipped(band, RADIUS_ROW, p.accent_fill, rect);
        band_ink(p)
    } else {
        (p.accent, p.text_dim)
    };
    ui_text(frame, app, rect.x + PAD_X, row, label, ink, rect);
    if let Some(key) = key {
        let key_w = frame.measure(Font::ui(app.fonts.ui_small), key);
        let x = rect.right() - PAD_X - key_w;
        ui_text_small(frame, app, x, row, key, dim, rect);
    }
}

/// 在卡片 `rect` 的 `button` 处绘制复制按钮；内容滚动到其下时由卡片底色遮住。
fn draw_copy(app: &App, frame: &mut Frame<'_>, rect: Rect, button: Rect) {
    let p = &*app.palette;
    let (mx, my) = app.mouse();
    let hovered = button.contains(mx, my);
    frame.rect_clipped(button, RADIUS_ROW, p.popup_bg, rect);
    draw_button(frame, p, button, rect, hovered, false);
    let center = (button.x + button.w / 2.0, button.y + button.h / 2.0);
    let ink = if hovered { p.text } else { p.text_muted };
    icons::copy(frame, center, ink, rect);
}

/// 返回诊断末行字形框的下沿；`card` 为卡片，`top` 为第一行的上沿（窗口坐标）。没有诊断时
/// 返回 `top`。
fn last_entry_box(
    app: &App,
    frame: &Frame<'_>,
    entries: &EntryLayout,
    (card, top): (Rect, f32),
) -> f32 {
    let Some(&line) = entries.lines.last() else {
        return top;
    };
    let (row, size) = match line {
        EntryLine::Message(row, _) => (row, app.fonts.ui),
        EntryLine::Detail(row) => (row, app.fonts.ui_small),
    };
    let Some(row) = entries.map.rows.get(row) else {
        return top;
    };
    let band = Rect::new(card.x, top + row.top, card.w, row.height);
    text_box(app, frame, band, Font::ui(size)).1
}

/// 返回说明 `layout` 末行字形框的下沿；`bottom` 为说明各行的下沿，`card` 为卡片。
fn last_tip_box(
    app: &App,
    frame: &Frame<'_>,
    layout: &TipLayout,
    (card, bottom): (Rect, f32),
) -> f32 {
    let row = Rect::new(card.x, bottom - TIP_LINE, card.w, TIP_LINE);
    text_box(
        app,
        frame,
        row,
        tip_font(layout.rows.last(), app.fonts.ui_small),
    )
    .1
}

/// 返回第 `slot` 个诊断排版缓存（见 `App::lsp_entry_layout`）中按说明宽度 `room`（逻辑像素）
/// 排版的 `card`；诊断与排版条件不变时复用缓存。
fn entry_layout<'a>(
    app: &'a App,
    frame: &mut Frame<'_>,
    slot: usize,
    card: &DiagnosticCard,
    room: f32,
) -> RefMut<'a, EntryLayout> {
    let ui = app.metrics.ui;
    let key = EntryKey {
        room,
        sizes: (app.fonts.ui, app.fonts.ui_small),
        font: (ui.ascent, ui.cell),
    };
    let mut layout = app.lsp_entry_layout(slot).borrow_mut();
    if !layout.matches(card, &key) {
        lay_out_entries(frame, &mut layout, card, key);
    }
    layout
}

/// 将各条诊断排成行写入 `layout`：说明按宽度折行，其后是来源与编号，最后注明未列出的条数；
/// 同时记下每个字符边界的位置，供选择文字使用。
fn lay_out_entries(
    frame: &mut Frame<'_>,
    layout: &mut EntryLayout,
    card: &DiagnosticCard,
    key: EntryKey,
) {
    let (font, small) = (Font::ui(key.sizes.0), Font::ui(key.sizes.1));
    layout.key = Some((card.clone(), key));
    layout.stamp = card.stamp();
    layout.lines.clear();
    layout.map.clear();
    let (mut width, mut top) = (0.0_f32, 0.0_f32);
    let mut chars = Vec::new();
    // `gap` 为该段之前的空隙（逻辑像素）。
    let mut add = |layout: &mut EntryLayout, text: &str, (font, height, gap): (Font, f32, f32)| {
        top += gap;
        let para = layout.map.push_para(Some(text), &[]);
        let mut rows = Vec::new();
        for piece in hint_lines(text, key.room, |piece| frame.measure(font, piece)) {
            // 空的说明由 `hint_lines` 返回一个不属于 `text` 的空行。
            let start = (piece.as_ptr() as usize)
                .checked_sub(text.as_ptr() as usize)
                .filter(|&start| start + piece.len() <= text.len())
                .unwrap_or(0);
            width = width.max(frame.measure(font, piece));
            chars.clear();
            chars.extend(piece.chars());
            let advances = frame.advances(font, &chars);
            let bytes = start..start + piece.len();
            rows.push(layout.map.rows.len());
            layout.map.push_row(para, bytes, (top, height), &advances);
            top += height;
        }
        rows
    };
    for (i, entry) in card.entries.iter().enumerate() {
        let gap = if i > 0 { ENTRY_GAP } else { 0.0 };
        let rows = add(layout, entry.shown(), (font, LINE_HEIGHT, gap));
        for (j, row) in rows.into_iter().enumerate() {
            let dot = (j == 0).then_some(entry.severity);
            layout.lines.push(EntryLine::Message(row, dot));
        }
        if let Some(text) = &entry.detail {
            for row in add(layout, text, (small, DETAIL_LINE, 0.0)) {
                layout.lines.push(EntryLine::Detail(row));
            }
        }
    }
    if card.hidden > 0 {
        let text = t!("lsp-problems-hidden", count = card.hidden);
        for row in add(layout, &text, (small, DETAIL_LINE, 0.0)) {
            layout.lines.push(EntryLine::Detail(row));
        }
    }
    layout.width = width;
}
