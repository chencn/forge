//! 表格预览的列筛选与排序弹窗绘制：沿用 Winc 弹出菜单的轻量无框行风格。

use cpui_render::{Color, Font, Frame, Rect, Stroke};
use winc_i18n::t;
use winc_preview::table::{MAX_UNIQUE_VALUES, SheetFilter, SortOrder};

use crate::app::App;
use crate::icons;
use crate::layout::drawn_scroll;
use crate::theme::RADIUS_ROW;
use crate::view::{fit, ui_baseline};

/// 弹窗宽度（逻辑像素）。
const POPOVER_W: f32 = 228.0;
/// 弹窗外内边距（逻辑像素，与弹出菜单一致）。
const PAD: f32 = 6.0;
/// 排序菜单行高（逻辑像素）。
const MENU_H: f32 = 28.0;
/// 搜索框高度（逻辑像素）。
const SEARCH_H: f32 = 28.0;
/// 复选框行高（逻辑像素）。
const ITEM_H: f32 = 26.0;
/// 候选值列表最大可见行数。
const MAX_VISIBLE_ITEMS: usize = 8;
/// 复选框尺寸（逻辑像素）。
const CHECKBOX_SIZE: f32 = 14.0;

/// 在 `area` 内紧贴列 `column_rect` 下沿绘制当前打开的列筛选与排序弹窗。
pub(super) fn draw(
    app: &mut App,
    frame: &mut Frame<'_>,
    area: Rect,
    column_rect: Rect,
    filter: Option<&SheetFilter>,
) {
    let Some(popover) = app.preview.table_layout.filter_popover.as_ref() else {
        return;
    };
    let column = popover.column;
    let search = popover.search.clone();
    let truncated = popover.truncated;
    let filtered_indices = popover.filtered_indices();
    let total_items = filtered_indices.len();
    let col_filter = filter.and_then(|f| f.columns.get(&column));
    let selected_count = filtered_indices
        .iter()
        .filter(|&&idx| col_filter.is_none_or(|cf| cf.is_selected(&popover.items[idx].0)))
        .count();

    let visible_rows = total_items.clamp(1, MAX_VISIBLE_ITEMS);
    let list_h = visible_rows as f32 * ITEM_H;
    let content_h = total_items as f32 * ITEM_H;
    let list_max_scroll = (content_h - list_h).max(0.0);
    let scroll = popover.scroll.clamp(0.0, list_max_scroll);
    let first = (scroll / ITEM_H).floor() as usize;
    let last = ((scroll + list_h) / ITEM_H).ceil() as usize;
    let last = last.min(total_items);
    let visible_items: Vec<(usize, usize, String, usize)> = filtered_indices
        .iter()
        .enumerate()
        .take(last)
        .skip(first)
        .map(|(display_idx, &item_idx)| {
            let (text, count) = &popover.items[item_idx];
            (display_idx, item_idx, text.clone(), *count)
        })
        .collect();

    let palette = std::sync::Arc::clone(&app.palette);
    let p = &*palette;
    let (mx, my) = app.mouse_position();
    let size = app.fonts.ui;
    let small = app.fonts.ui_small;
    let col_active =
        filter.is_some_and(|f| f.is_column_filtered(column) || f.column_sort(column).is_some());

    let w = POPOVER_W.min((area.w - 16.0).max(184.0));
    let inner_w = w - 2.0 * PAD;
    let trunc_h = if truncated { 20.0 } else { 0.0 };
    let footer_h = if col_active { 1.0 + 4.0 + MENU_H } else { 0.0 };
    // 顶部留白 + 2 条排序菜单项 + 分隔线 + 搜索框 + 全选行 + 列表 + 可选截断提示 + 可选底部重置 + 底部留白
    let total_h = PAD
        + MENU_H * 2.0
        + 4.0
        + 1.0
        + 6.0
        + SEARCH_H
        + 4.0
        + ITEM_H
        + 2.0
        + list_h
        + trunc_h
        + footer_h
        + PAD;

    let max_x = (area.right() - w - 8.0).max(area.x + 8.0);
    let x = column_rect.x.clamp(area.x + 8.0, max_x).round();
    let max_y = (area.bottom() - total_h - 8.0).max(area.y + 8.0);
    // 紧贴列名行下沿弹出，避免露出第 1 行单元格选区蓝边的细缝。
    let y = (column_rect.bottom() + 1.0).min(max_y).round();
    let card = Rect::new(x, y, w, total_h);

    crate::view::draw_floating_bar(frame, p, card, area);

    let mut cy = card.y + PAD;
    let lx = card.x + PAD;

    // 1. 排序菜单项（与 Winc 右键菜单完全一致的无框行）
    let active_sort = filter.and_then(|f| f.column_sort(column));
    let sort_asc = Rect::new(lx, cy, inner_w, MENU_H);
    draw_sort_item(
        app,
        frame,
        sort_asc,
        t!("preview-table-sort-asc"),
        true,
        active_sort == Some(SortOrder::Ascending),
        sort_asc.contains(mx, my),
        card,
    );
    cy += MENU_H;

    let sort_desc = Rect::new(lx, cy, inner_w, MENU_H);
    draw_sort_item(
        app,
        frame,
        sort_desc,
        t!("preview-table-sort-desc"),
        false,
        active_sort == Some(SortOrder::Descending),
        sort_desc.contains(mx, my),
        card,
    );
    cy += MENU_H + 4.0;

    // 唯一的主分隔线：区分排序与筛选
    frame.rect_clipped(
        Rect::new(card.x + 1.0, cy, card.w - 2.0, 1.0),
        0.0,
        p.separator,
        card,
    );
    cy += 7.0;

    // 2. 无框柔和搜索条
    let search_rect = Rect::new(lx + 2.0, cy, inner_w - 4.0, SEARCH_H);
    frame.rect_clipped(search_rect, [RADIUS_ROW; 4], p.sidebar_bg, card);
    icons::search(
        frame,
        (search_rect.x + 12.0, search_rect.y + search_rect.h / 2.0),
        0.82,
        p.text_dim,
        search_rect,
    );
    let text_x = search_rect.x + 24.0;
    let text_room = (search_rect.right() - text_x - 8.0).max(0.0);
    let baseline = ui_baseline(app, search_rect, small);
    let preedit = &app.ime.preedit;
    if search.is_empty() && preedit.is_empty() {
        let ph = fit(
            frame,
            t!("preview-table-filter-placeholder"),
            small,
            text_room,
            false,
        );
        frame.text(
            Font::ui(small),
            (text_x, baseline),
            &ph,
            p.text_dim,
            search_rect,
        );
    } else {
        let mut end = text_x;
        if !search.is_empty() {
            let fitted = fit(frame, &search, small, text_room, true);
            end = frame.text(
                Font::ui(small),
                (text_x, baseline),
                &fitted,
                p.text,
                search_rect,
            );
        }
        if !preedit.is_empty() {
            let pre_end = frame.text(
                Font::ui(small),
                (end, baseline),
                preedit,
                p.text,
                search_rect,
            );
            let underline = Rect::new(end, baseline + 2.0, (pre_end - end).max(0.0), 1.0);
            frame.rect_clipped(underline, 0.0, p.accent, search_rect);
            end = pre_end;
        }
        let caret = Rect::new(end + 1.0, search_rect.y + 6.0, 1.5, search_rect.h - 12.0);
        frame.rect_clipped(caret, 0.75, p.accent, search_rect);
    }
    cy += SEARCH_H + 4.0;

    // 3. 「全选」三态主复选框行
    let toggle_all_rect = Rect::new(lx, cy, inner_w, ITEM_H);
    if toggle_all_rect.contains(mx, my) {
        frame.rect_clipped(toggle_all_rect, [RADIUS_ROW; 4], p.hover, card);
    }
    let master_state = if total_items > 0 && selected_count == total_items {
        CheckState::Checked
    } else if selected_count > 0 {
        CheckState::Indeterminate
    } else {
        CheckState::Unchecked
    };
    let master_cb = Rect::new(
        toggle_all_rect.x + 8.0,
        toggle_all_rect.y + (toggle_all_rect.h - CHECKBOX_SIZE) / 2.0,
        CHECKBOX_SIZE,
        CHECKBOX_SIZE,
    );
    draw_checkbox(frame, p, master_cb, master_state, card);
    let summary = format!("{selected_count}/{total_items}");
    let sum_w = frame.measure(Font::ui(small), &summary);
    let sum_x = toggle_all_rect.right() - 8.0 - sum_w;
    let sum_base = ui_baseline(app, toggle_all_rect, small);
    frame.text(
        Font::ui(small),
        (sum_x, sum_base),
        &summary,
        p.text_dim,
        card,
    );
    let all_base = ui_baseline(app, toggle_all_rect, size);
    frame.text(
        Font::ui(size),
        (master_cb.right() + 8.0, all_base),
        t!("preview-table-filter-select-all"),
        p.text_muted,
        card,
    );
    cy += ITEM_H + 2.0;

    // 4. 候选唯一值列表
    let list_rect = Rect::new(lx, cy, inner_w, list_h);
    let drawn_y = drawn_scroll(scroll);
    let mut item_rects = Vec::new();

    if total_items == 0 {
        let msg = t!("preview-table-filter-empty");
        let baseline = ui_baseline(app, list_rect, small);
        let tw = frame.measure(Font::ui(small), msg);
        let tx = (list_rect.x + (list_rect.w - tw) / 2.0).round();
        frame.text(Font::ui(small), (tx, baseline), msg, p.text_dim, list_rect);
    } else {
        let scrollbar_pad = if list_max_scroll > 0.0 { 7.0 } else { 0.0 };

        for &(display_idx, item_idx, ref val, count) in &visible_items {
            let row_y = list_rect.y + display_idx as f32 * ITEM_H - drawn_y;
            let row = Rect::new(list_rect.x, row_y, list_rect.w - scrollbar_pad, ITEM_H);
            let visible = row.intersect(list_rect);
            if visible.h <= 0.0 {
                continue;
            }
            item_rects.push((visible, item_idx));

            if visible.contains(mx, my) {
                frame.rect_clipped(row, [RADIUS_ROW; 4], p.hover, list_rect);
            }

            let checked = col_filter.is_none_or(|cf| cf.is_selected(val));
            let cb = Rect::new(
                row.x + 8.0,
                row.y + (row.h - CHECKBOX_SIZE) / 2.0,
                CHECKBOX_SIZE,
                CHECKBOX_SIZE,
            );
            let state = if checked {
                CheckState::Checked
            } else {
                CheckState::Unchecked
            };
            draw_checkbox(frame, p, cb, state, list_rect);

            let count_str = count.to_string();
            let count_w = frame.measure(Font::ui(small), &count_str);
            let count_x = row.right() - 8.0 - count_w;
            let count_base = ui_baseline(app, row, small);
            frame.text(
                Font::ui(small),
                (count_x, count_base),
                &count_str,
                p.text_dim,
                list_rect,
            );

            let label_x = cb.right() + 8.0;
            let label_room = (count_x - label_x - 8.0).max(0.0);
            let (label, color) = if val.is_empty() {
                (t!("preview-table-filter-blanks"), p.text_dim)
            } else {
                (val.as_str(), p.text)
            };
            let first_line = label.lines().next().unwrap_or(label);
            let fitted = fit(frame, first_line, size, label_room, false);
            let base = ui_baseline(app, row, size);
            frame.text(Font::ui(size), (label_x, base), &fitted, color, list_rect);
        }

        if list_max_scroll > 0.0 {
            let track = Rect::new(
                list_rect.right() - 4.0,
                list_rect.y + 2.0,
                3.0,
                list_rect.h - 4.0,
            );
            let thumb_h = (track.h * list_h / content_h).max(18.0);
            let thumb_y = track.y + (track.h - thumb_h) * scroll / list_max_scroll;
            let thumb = Rect::new(track.x, thumb_y, track.w, thumb_h);
            frame.rect_clipped(thumb, 1.5, p.scrollbar, list_rect);
        }
    }
    cy = list_rect.bottom();

    if truncated {
        let note_rect = Rect::new(lx, cy + 2.0, inner_w, 18.0);
        let note = t!("preview-table-filter-truncated", limit = MAX_UNIQUE_VALUES);
        let fitted = fit(frame, &note, small, inner_w - 12.0, false);
        let base = ui_baseline(app, note_rect, small);
        frame.text(Font::ui(small), (lx + 8.0, base), &fitted, p.text_dim, card);
        cy += 20.0;
    }

    // 5. 底部「重置」操作行（仅在本列有生效筛选/排序时显示）
    let reset_rect = if col_active {
        frame.rect_clipped(
            Rect::new(card.x + 1.0, cy + 2.0, card.w - 2.0, 1.0),
            0.0,
            p.separator,
            card,
        );
        let rect = Rect::new(lx, cy + 5.0, inner_w, MENU_H);
        if rect.contains(mx, my) {
            frame.rect_clipped(rect, [RADIUS_ROW; 4], p.hover, card);
        }
        let label = t!("preview-table-filter-reset");
        let tw = frame.measure(Font::ui(small), label);
        let tx = (rect.x + (rect.w - tw) / 2.0).round();
        let base = ui_baseline(app, rect, small);
        frame.text(Font::ui(small), (tx, base), label, p.accent, card);
        rect
    } else {
        Rect::default()
    };

    if let Some(popover) = app.preview.table_layout.filter_popover.as_mut() {
        popover.rect = card;
        popover.sort_asc = sort_asc;
        popover.sort_desc = sort_desc;
        popover.search_rect = search_rect;
        popover.toggle_all_rect = toggle_all_rect;
        popover.reset_rect = reset_rect;
        popover.list_rect = list_rect;
        popover.list_max_scroll = list_max_scroll;
        popover.scroll = scroll;
        popover.item_rects = item_rects;
    }
}

/// 复选框的三态。
#[derive(Clone, Copy)]
enum CheckState {
    Unchecked,
    Indeterminate,
    Checked,
}

/// 绘制 14×14 圆角复选框。
fn draw_checkbox(
    frame: &mut Frame<'_>,
    p: &crate::theme::Palette,
    rect: Rect,
    state: CheckState,
    clip: Rect,
) {
    match state {
        CheckState::Checked => {
            frame.rect_clipped(rect, 3.5, p.accent_fill, clip);
            icons::check(
                frame,
                (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0),
                8.0,
                Color::hex(0xffffff),
                clip,
            );
        }
        CheckState::Indeterminate => {
            frame.rect_clipped(rect, 3.5, p.accent_fill, clip);
            let dash = Rect::new(
                rect.x + 3.5,
                (rect.y + rect.h / 2.0 - 0.75).round(),
                rect.w - 7.0,
                1.5,
            );
            frame.rect_clipped(dash, 0.75, Color::hex(0xffffff), clip);
        }
        CheckState::Unchecked => {
            let edge = Stroke::rounded_rect(rect.inset(0.5, 0.5), 3.0);
            frame.stroke(&edge, 1.0, p.text_dim, clip);
        }
    }
}

/// 绘制弹出菜单风格的排序项：左侧带竖杆的 `↑`/`↓` 箭头，右侧激活时显示勾选记号。
#[allow(clippy::too_many_arguments)]
fn draw_sort_item(
    app: &App,
    frame: &mut Frame<'_>,
    rect: Rect,
    label: &str,
    ascending: bool,
    active: bool,
    hovered: bool,
    clip: Rect,
) {
    let p = &*app.palette;
    let size = app.fonts.ui;
    if hovered {
        frame.rect_clipped(rect, [RADIUS_ROW; 4], p.hover, clip);
    }
    let icon_color = if active { p.accent } else { p.text_muted };
    let text_color = if active { p.accent } else { p.text };
    let cx = rect.x + 15.0;
    let cy = rect.y + rect.h / 2.0;
    draw_sort_arrow(frame, (cx, cy), ascending, icon_color, clip);
    let baseline = ui_baseline(app, rect, size);
    frame.text(
        Font::ui(size),
        (rect.x + 30.0, baseline),
        label,
        text_color,
        clip,
    );
    if active {
        icons::check(frame, (rect.right() - 14.0, cy), 9.0, p.accent, clip);
    }
}

/// 绘制带竖杆的排序箭头（`↑` 或 `↓`）。
fn draw_sort_arrow(
    frame: &mut Frame<'_>,
    (cx, cy): (f32, f32),
    up: bool,
    color: Color,
    clip: Rect,
) {
    let tip = if up { cy - 4.0 } else { cy + 4.0 };
    let wing = if up { cy - 1.0 } else { cy + 1.0 };
    let lines = [
        Stroke::Line(cx, cy - 4.0, cx, cy + 4.0),
        Stroke::Line(cx - 3.0, wing, cx, tip),
        Stroke::Line(cx + 3.0, wing, cx, tip),
    ];
    frame.stroke(&lines, 1.25, color, clip);
}

/// 绘制列名行右侧的迷你筛选漏斗图标（宽 9px、高 8px）。
pub(super) fn draw_funnel(frame: &mut Frame<'_>, (cx, cy): (f32, f32), color: Color, clip: Rect) {
    let lines = [
        Stroke::Line(cx - 4.0, cy - 3.2, cx + 4.0, cy - 3.2),
        Stroke::Line(cx - 4.0, cy - 3.2, cx - 1.1, cy + 0.2),
        Stroke::Line(cx + 4.0, cy - 3.2, cx + 1.1, cy + 0.2),
        Stroke::Line(cx - 1.1, cy + 0.2, cx - 1.1, cy + 2.8),
        Stroke::Line(cx + 1.1, cy + 0.2, cx + 1.1, cy + 3.4),
        Stroke::Line(cx - 1.1, cy + 2.8, cx + 1.1, cy + 3.4),
    ];
    frame.stroke(&lines, 1.15, color, clip);
}
