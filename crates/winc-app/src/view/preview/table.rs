//! 表格预览的绘制：xlsx 工作簿和 csv、tsv 显示成只读的表格。
//!
//! 表格的读取（xlsx 包、数字格式、单元格文字）在 `winc_preview::table`，这一层只负责排版、
//! 绘制和命中测试。列名和行号滚动时固定；单元格只显示第一行，放不下时截短，数字靠右；
//! 合并的单元格画成一格，选中的区域有底色和边框，单选一格时浮出卡片显示完整文字；
//! 多张工作表或表格被截断时，底部一栏列出各张工作表，超出宽度时可以横向滚动。

mod filter_popover;

use std::borrow::Cow;
use std::sync::Arc;

use unicode_segmentation::UnicodeSegmentation;

use cpui_render::{Font, Frame, Rect};
use winc_editor::DocumentId;
use winc_i18n::t;
use winc_preview::table::{
    Area, ColumnHeader, Sheet, SortOrder, Table, column_name, parse_numeric,
};

use crate::app::App;
use crate::icons::{self, Direction};
use crate::view::find_bar::draw_match;
use crate::view::workspace::top_bar::TAB_FADE;
use crate::view::{ScrollArea, fade, fit, ui_baseline};
use winc_layout::drawn_scroll;
use winc_theme::RADIUS_ROW;

/// 单元格左右的留白（逻辑像素，取自调参）。
const PAD: f32 = 8.0;
/// 列宽的下限（逻辑像素）：文字窄的列也保持这个宽度，相邻列不至于挨在一起。
const COLUMN_MIN: f32 = 64.0;
/// 列宽的上限（逻辑像素）：更长的文字截短显示，完整内容由当前格的卡片显示。
const COLUMN_MAX: f32 = 320.0;
/// 定列宽时看前多少行（行）：再往下的行不影响列宽，打开大表时不必量遍所有单元格。
const MEASURED_ROWS: usize = 200;
/// 底部工作表一栏的高度（逻辑像素，取自调参）。
const BAR: f32 = 36.0;
/// 当前格卡片的最小宽度（逻辑像素，取自调参）；格子更宽时按格子的宽度。
const CARD_MIN_W: f32 = 280.0;
/// 当前格卡片的最大宽度（逻辑像素，取自调参）；更宽时靠换行把文字排成更多行。
const CARD_MAX_W: f32 = 480.0;
/// 当前格卡片的最大高度（逻辑像素，取自调参）；文字更多时在卡片中滚动。
const CARD_MAX_H: f32 = 320.0;
/// 不放在行首的字符：换行时留在上一行末尾，含常见的中英文标点和百分号。
const NO_LINE_START: &str = "，。、；：！？）」』》】〕,.;:!?)]}%";
/// 当前格卡片的内边距（逻辑像素，取自调参）。
const CARD_PAD: f32 = 12.0;
/// 卡片与格子、与表格边缘的间距（逻辑像素，取自调参）。
const CARD_GAP: f32 = 4.0;
/// 独立列头中 `PK` 标记与列名之间的间距（逻辑像素）。
const HEADER_PK_GAP: f32 = 5.0;
/// 独立列头中列名与类型名之间的间距（逻辑像素）。
const HEADER_TYPE_GAP: f32 = 6.0;

fn header_meta_size(app: &App) -> f32 {
    (app.fonts.ui_small - 1.0).max(10.0)
}

/// 在 `area`（窗口坐标，逻辑像素）中绘制第 `index` 个文档读好的表格。
///
/// 文档没有读好的表格时不绘制。
///
/// # Panics
///
/// `index` 超出 `app.editor.documents` 的范围时 panic。
pub(in crate::view) fn draw(app: &mut App, frame: &mut Frame<'_>, index: usize, area: Rect) {
    let doc = &app.editor.documents[index];
    let Some(view) = doc.table.as_deref() else {
        return;
    };
    let (id, sheet_index, scroll) = (doc.id, view.sheet, view.scroll);
    let (selection, card_scroll, card_closed) =
        (view.selection, view.card_scroll, view.card_closed);
    let visible_rows = view.visible_rows.clone();
    let active_filter = view.active_filter().cloned();
    let Some(table) = view.table().map(Arc::clone) else {
        return;
    };
    let Some(sheet) = table.sheets.get(sheet_index) else {
        return;
    };
    let filtered = visible_rows.is_some();
    let display_rows = visible_rows
        .as_ref()
        .map_or_else(|| sheet.row_count(), |rows| rows.len());
    let sheet_row = |display: usize| {
        visible_rows.as_ref().map_or(display, |rows| {
            rows.get(display).copied().unwrap_or(display)
        })
    };

    let palette = std::sync::Arc::clone(&app.palette);

    let p = &*palette;
    app.preview.table_layout.area = area;
    frame.surface(area, p.editor_bg);
    let bar = (table.sheets.len() > 1 || sheet.has_headers() || sheet.truncated || filtered)
        .then(|| Rect::new(area.x, area.bottom() - BAR, area.w, BAR));

    let head = selection.1;
    let grid = Rect::new(area.x, area.y, area.w, area.h - bar.map_or(0.0, |b| b.h));

    let size = app.fonts.ui;
    let row_h = (size * 2.0).round();
    let numbers_w =
        frame.measure(Font::ui(size), &sheet.row_count().max(1).to_string()) + 2.0 * PAD;
    let numbers_w = numbers_w.max(40.0).round();
    let widths = column_widths(
        app,
        frame,
        (id, Arc::as_ptr(&table) as usize, sheet_index),
        sheet,
    );
    let mut edges = Vec::with_capacity(widths.len() + 1);
    edges.push(0.0);
    for w in &widths {
        edges.push(edges.last().copied().unwrap_or(0.0) + w);
    }

    let body = Rect::new(
        grid.x + numbers_w,
        grid.y + row_h,
        (grid.w - numbers_w).max(0.0),
        (grid.h - row_h).max(0.0),
    );
    let header = Rect::new(body.x, grid.y, body.w, row_h);
    let numbers = Rect::new(grid.x, body.y, numbers_w, body.h);
    let content = (
        edges.last().copied().unwrap_or(0.0),
        display_rows as f32 * row_h,
    );
    let tall = display_rows as f64 * f64::from(row_h);
    let max_scroll = (
        (content.0 - body.w).max(0.0),
        (tall - f64::from(body.h)).max(0.0),
    );
    let (sx, sy) = (
        scroll.0.clamp(0.0, max_scroll.0),
        scroll.1.clamp(0.0, max_scroll.1),
    );
    let layout = &mut app.preview.table_layout;
    layout.max_scroll = max_scroll;
    layout.body = body;
    layout.header = header;
    layout.numbers = numbers;
    layout.row_h = row_h;
    layout.size = (display_rows, sheet.columns);
    // 第 `row` 行上边缘的纵坐标（窗口坐标）：先用 `f64` 求出相对视口的位置，行数很多时不失精度。
    let drawn_sy = sy.round();
    let row_y = |row: usize| body.y + (row as f64 * f64::from(row_h) - drawn_sy) as f32;
    // 区域在窗口中的矩形（逻辑像素）：左上角的横纵坐标由列边界和行号换算。列号超出表格时取
    // 最右的边界，区域的宽度为 0。
    let edge = |column: usize| edges.get(column).or(edges.last()).copied().unwrap_or(0.0);
    let area_rect = |a: &Area| {
        let x = body.x + edge(a.left) - sx;
        // 行数很多时纵坐标超出 `f32` 能精确表示的范围，先用 `f64` 求出相对视口的位置。
        let y = row_y(a.top);
        Rect::new(
            x,
            y,
            edge(a.right + 1) - edge(a.left),
            (a.bottom.saturating_sub(a.top) + 1) as f32 * row_h,
        )
    };

    // 可见的列：（列号，左边的横坐标，宽度）。
    let columns: Vec<(usize, f32, f32)> = widths
        .iter()
        .enumerate()
        .map(|(c, &w)| (c, body.x + edges[c] - sx, w))
        .skip_while(|&(_, x, w)| x + w <= body.x)
        .take_while(|&(_, x, _)| x < body.right())
        .collect();
    let (top, row) = (sy, f64::from(row_h));
    let first = (top / row).floor() as usize;
    let last = (((top + f64::from(body.h)) / row).ceil() as usize).min(display_rows);
    let visible = match (columns.first(), columns.last()) {
        (Some(l), Some(r)) if first < last => Some(Area {
            top: first,
            left: l.0,
            bottom: last - 1,
            right: r.0,
        }),
        _ => None,
    };
    let merges: Vec<Area> = if filtered {
        Vec::new()
    } else {
        visible.map_or_else(Vec::new, |v| {
            sheet
                .merges()
                .iter()
                .filter(|m| m.overlaps(&v))
                .copied()
                .collect()
        })
    };

    // 选中的区域：底色（当前格除外）先铺上，文字画在上面。
    let selected = if filtered {
        Area::spanning(selection.0, selection.1)
    } else {
        sheet.cover_merges(Area::spanning(selection.0, selection.1))
    };
    let current = if filtered {
        Area::spanning(head, head)
    } else {
        sheet
            .merge_at(head.0, head.1)
            .unwrap_or(Area::spanning(head, head))
    };
    let has_cells = sheet.columns > 0 && display_rows > 0;
    let selected_rect = has_cells.then(|| {
        area_rect(&Area {
            bottom: selected.bottom.min(display_rows.saturating_sub(1)),
            right: selected.right.min(sheet.columns - 1),
            ..selected
        })
    });
    if let Some(rect) = selected_rect
        && selected != current
    {
        frame.rect_clipped(rect, 0.0, p.selection, body);
        frame.surface_clipped(area_rect(&current), 0.0, p.editor_bg, body);
    }

    // 表格查找的命中：直接在有序切片上二分，零堆分配且不遗漏顶行滚出视口的合并单元格。
    let table_find = app.table_find_active() && app.preview.table_search.is_for(id, sheet_index);
    // 命中的格子返回是否为当前一处。
    let found = |cell: (usize, usize)| {
        if !table_find {
            return None;
        }
        let search = &app.preview.table_search;
        search.matches().binary_search(&cell).ok()?;
        Some(search.current_match() == Some(cell))
    };

    // 单元格和格线；合并区域中的格之后整个画。横向格线止于数据列最右边界，不在右侧空白区拖尾。
    let grid_w = (content.0 - sx).clamp(0.0, body.w);
    for row in first..last {
        let y = row_y(row);
        let raw_row = sheet_row(row);
        let header_row = filtered && !sheet.has_headers() && row == 0;
        if header_row {
            frame.rect_clipped(
                Rect::new(body.x, y, grid_w, row_h),
                0.0,
                p.sidebar_bg.alpha(0.5),
                body,
            );
        }
        for &(column, x, w) in &columns {
            let cell = Rect::new(x, y, w, row_h);
            // 查找命中铺在文字下面，当前一处加上描边。
            if let Some(current) = found((row, column)) {
                draw_match(frame, p, cell, 0.0, current, body);
            }
            let text = sheet.cell(raw_row, column);
            if text.is_empty() || merges.iter().any(|m| m.contains(row, column)) {
                continue;
            }
            draw_cell(app, frame, cell, text, cell.intersect(body));
        }
        let line_color = if header_row { p.border } else { p.separator };
        frame.rect_clipped(
            Rect::new(body.x, y + row_h - 1.0, grid_w, 1.0),
            0.0,
            line_color,
            body,
        );
    }
    for &(_, x, w) in &columns {
        let below = (tall - sy).min(f64::from(body.h)) as f32;
        let line = Rect::new(x + w - 1.0, grid.y, 1.0, row_h + below);
        frame.rect_clipped(
            line,
            0.0,
            p.separator,
            Rect::new(body.x, grid.y, body.w, grid.h),
        );
    }
    // 合并区域：遮住内部的格线（在选区中的用选区的底色），文字放在整个区域中。
    for merge in &merges {
        let rect = area_rect(merge);
        let inner = Rect::new(rect.x, rect.y, rect.w - 1.0, rect.h - 1.0);
        let picked = selected != current && *merge != current && selected.overlaps(merge);
        if picked {
            frame.rect_clipped(inner, 0.0, p.selection, body);
        } else {
            frame.surface_clipped(inner, 0.0, p.editor_bg, body);
        }
        // 合并区域的文字在左上角那一格上，命中按这一格记。
        if let Some(current) = found((merge.top, merge.left)) {
            draw_match(frame, p, inner, 0.0, current, body);
        }
        let text = sheet.cell(merge.top, merge.left);
        if !text.is_empty() {
            draw_cell(app, frame, rect, text, rect.intersect(body));
        }
    }

    // 列名一行和行号一列：底色遮住滚到下面的单元格，选中的列、行加底色。
    let (mx, my) = app.mouse_position();
    let open_filter_col = app
        .preview
        .table_layout
        .filter_popover
        .as_ref()
        .filter(|pop| pop.doc == id && pop.sheet == sheet_index)
        .map(|pop| pop.column);
    let can_filter = sheet.row_count() > sheet.data_start_row();
    let mut header_filters = Vec::new();
    let mut popover_anchor = None;

    let popover_blocks_hover = app
        .preview
        .table_layout
        .filter_popover
        .as_ref()
        .is_some_and(|pop| pop.doc == id && pop.sheet == sheet_index && pop.rect.contains(mx, my));

    frame.surface(header, p.sidebar_bg);
    for &(column, x, w) in &columns {
        let cell = Rect::new(x, grid.y, w, row_h);
        let picked = has_cells && (selected.left..=selected.right).contains(&column);
        let sort = active_filter.as_ref().and_then(|f| f.column_sort(column));
        let col_filtered = active_filter
            .as_ref()
            .is_some_and(|f| f.is_column_filtered(column));
        let is_open = open_filter_col == Some(column);
        let hovered = !popover_blocks_hover && cell.intersect(header).contains(mx, my);
        let show_trigger =
            can_filter && w >= 32.0 && (is_open || hovered || sort.is_some() || col_filtered);
        // 有筛选/排序图标时列名在左侧余下宽度内绘制，避免与图标拥挤。
        let label_pad = if show_trigger { 20.0 } else { 0.0 };
        if let Some(col_header) = sheet.headers.get(column) {
            draw_column_header(app, frame, cell, header, col_header, picked, label_pad);
        } else {
            draw_label(
                app,
                frame,
                cell,
                header,
                &column_name(column),
                picked,
                true,
                false,
                label_pad,
            );
        }
        if can_filter && w >= 32.0 {
            let btn_w = 18.0_f32.min(w - 4.0);
            let trigger = Rect::new(cell.right() - btn_w - 3.0, cell.y + 4.0, btn_w, row_h - 8.0);
            let visible_trigger = trigger.intersect(header);
            if visible_trigger.w > 0.0 {
                header_filters.push((column, visible_trigger));
                if show_trigger {
                    if is_open || (!popover_blocks_hover && visible_trigger.contains(mx, my)) {
                        frame.rect_clipped(trigger, [RADIUS_ROW; 4], p.hover, header);
                    }
                    let center = (trigger.x + trigger.w / 2.0, trigger.y + trigger.h / 2.0);
                    match (sort, col_filtered) {
                        (Some(order), _) => {
                            let dir = match order {
                                SortOrder::Ascending => Direction::Up,
                                SortOrder::Descending => Direction::Down,
                            };
                            icons::chevron(frame, center, 7.0, dir, p.accent, header);
                            if col_filtered {
                                let dot =
                                    Rect::new(trigger.right() - 4.5, trigger.y + 2.5, 3.5, 3.5);
                                frame.rect_clipped(dot, 1.75, p.accent, header);
                            }
                        }
                        (None, true) => {
                            filter_popover::draw_funnel(frame, center, p.accent, header);
                        }
                        (None, false) => {
                            let color = if is_open { p.accent } else { p.text_muted };
                            icons::chevron(frame, center, 6.5, Direction::Down, color, header);
                        }
                    }
                }
            }
            if open_filter_col == Some(column) {
                popover_anchor = Some(cell);
            }
        }
    }
    let has_col_filter = active_filter
        .as_ref()
        .is_some_and(|f| f.columns.values().any(|c| c.is_active()));
    frame.surface(numbers, p.sidebar_bg);
    for row in first..last {
        let y = row_y(row);
        let cell = Rect::new(grid.x, y, numbers_w, row_h);
        let picked = has_cells && (selected.top..=selected.bottom).contains(&row);
        let raw_row = sheet_row(row);
        let accent = has_col_filter && row >= sheet.data_start_row();
        draw_label(
            app,
            frame,
            cell,
            numbers,
            &(raw_row + 1).to_string(),
            picked,
            false,
            accent,
            0.0,
        );
    }
    frame.surface(Rect::new(grid.x, grid.y, numbers_w, row_h), p.sidebar_bg);
    frame.rect(Rect::new(grid.x, body.y - 1.0, grid.w, 1.0), p.border);
    frame.rect(Rect::new(body.x - 1.0, grid.y, 1.0, grid.h), p.border);

    // 选中的区域四边等宽 2px 边框：画在列头与行号分隔线之上，左上允许压住 1px 灰线，
    // 确保贴着第 1 行或第 1 列时四边粗细仍然严格一致。
    if let Some(rect) = selected_rect {
        let edge = 2.0;
        let clip = Rect::new(body.x - 1.0, body.y - 1.0, body.w + 1.0, body.h + 1.0);
        for side in [
            Rect::new(rect.x - 1.0, rect.y - 1.0, rect.w + 1.0, edge),
            Rect::new(rect.x - 1.0, rect.bottom() - edge, rect.w + 1.0, edge),
            Rect::new(rect.x - 1.0, rect.y - 1.0, edge, rect.h + 1.0),
            Rect::new(rect.right() - edge, rect.y - 1.0, edge, rect.h + 1.0),
        ] {
            frame.rect_clipped(side, 0.0, p.accent, clip);
        }
    }

    if sheet.columns == 0 || display_rows == 0 {
        let message = if filtered {
            t!("preview-table-filter-empty")
        } else {
            t!("preview-table-empty")
        };
        let text_w = frame.measure(Font::ui(size), message);
        let row = Rect::new(body.x, body.y + 24.0, body.w, row_h);
        let left = (body.x + (body.w - text_w) / 2.0).round();
        let baseline = ui_baseline(app, row, size);
        frame.text(Font::ui(size), (left, baseline), message, p.text_dim, body);
    }

    // 当前格的卡片：只选了一格（或一个合并区域）、文字没有显示全时浮在格子旁边；拖着选的
    // 时候、按 Esc 收起以后不显示。
    app.preview.table_layout.card = Rect::default();
    let text = if has_cells {
        sheet.cell(sheet_row(current.top), current.left)
    } else {
        ""
    };
    let cell = area_rect(&current);
    let show_card = has_cells
        && selected == current
        && !card_closed
        && open_filter_col.is_none()
        && !text.is_empty()
        && !app.table_dragging()
        && cell.intersect(body).w > 0.0
        && cell.intersect(body).h > 0.0
        && cut_off(frame, text, size, cell);
    if show_card {
        let key = (
            Arc::as_ptr(&table) as usize,
            sheet_index,
            (sheet_row(current.top), current.left),
        );
        draw_cell_card(app, frame, (body, cell), (id, key), text, card_scroll);
    }

    let content = (body.w + max_scroll.0, body.h + max_scroll.1 as f32);
    let area_scroll = ScrollArea::Table;
    crate::view::draw_scrollbar(app, frame, area_scroll, id.0, body, sy as f32, content.1);
    let thumb = winc_layout::hscrollbar_thumb(body, sx, content.0);
    let area_hscroll = ScrollArea::TableHorizontal;
    let look = app.scrollbar_look(area_hscroll, id.0, sx, thumb.map(|_| body));
    if let Some(thumb) = thumb {
        crate::view::draw_thumb(frame, &app.palette, thumb, look);
    }

    let layout = &mut app.preview.table_layout;
    layout.edges = edges;
    layout.header_filters = header_filters;
    layout.clear_filters_btn = Rect::default();
    layout.sheets_btn = Rect::default();
    layout.sheets.clear();
    (layout.bar, layout.bar_max) = (Rect::default(), 0.0);
    if let Some(bar) = bar {
        let start = sheet.data_start_row();
        let filter_counts = filtered.then(|| {
            (
                display_rows.saturating_sub(start),
                sheet.row_count().saturating_sub(start),
            )
        });
        draw_bar(app, frame, bar, index, &table, filter_counts);
    }

    if let Some(anchor) = popover_anchor {
        filter_popover::draw(app, frame, area, anchor, active_filter.as_ref());
    } else if open_filter_col.is_some() {
        app.preview.table_layout.filter_popover = None;
    }
}

/// 绘制列名或行号的一格：`picked` 时加底色；`centered` 时居中（列名），否则靠右（行号）。
#[allow(clippy::too_many_arguments)]
fn draw_label(
    app: &App,
    frame: &mut Frame<'_>,
    cell: Rect,
    clip: Rect,
    label: &str,
    picked: bool,
    centered: bool,
    accent: bool,
    right_reserve: f32,
) {
    let p = &*app.palette;
    let size = app.fonts.ui_small;
    let clip = cell.intersect(clip);
    if picked {
        frame.rect_clipped(cell, 0.0, p.selected, clip);
    }
    let text_w = frame.measure(Font::ui(size), label);
    let left = if centered {
        let avail = (cell.w - right_reserve).max(text_w);
        (cell.x + (avail - text_w) / 2.0).round()
    } else {
        cell.right() - PAD - text_w
    };
    let baseline = ui_baseline(app, cell, size);
    let color = if accent {
        p.accent
    } else if picked {
        p.text
    } else {
        p.text_muted
    };
    frame.text(Font::ui(size), (left, baseline), label, color, clip);
    if centered {
        let line = Rect::new(cell.right() - 1.0, cell.y, 1.0, cell.h);
        frame.rect_clipped(line, 0.0, p.border, clip);
    } else {
        let line = Rect::new(cell.x, cell.bottom() - 1.0, cell.w, 1.0);
        frame.rect_clipped(line, 0.0, p.separator, clip);
    }
}

/// 绘制 SQLite 数据表的固定列头：列名 + 弱化声明类型名（主键带紧凑 `PK` 标记）。
fn draw_column_header(
    app: &App,
    frame: &mut Frame<'_>,
    cell: Rect,
    header_clip: Rect,
    col: &ColumnHeader,
    picked: bool,
    right_reserve: f32,
) {
    let p = &*app.palette;
    let clip = cell.intersect(header_clip);
    if picked {
        frame.rect_clipped(cell, 0.0, p.selected, clip);
    }
    let name_size = app.fonts.ui;
    let meta_size = header_meta_size(app);
    let baseline = ui_baseline(app, cell, name_size);
    let mut x = cell.x + PAD;
    let right_limit = (cell.right() - PAD - right_reserve).max(x);

    if col.primary_key {
        let pk_w = frame.measure(Font::ui(meta_size), "PK");
        if x + pk_w + HEADER_PK_GAP < right_limit {
            frame.text(Font::ui(meta_size), (x, baseline), "PK", p.accent, clip);
            x += pk_w + HEADER_PK_GAP;
        }
    }

    let avail = (right_limit - x).max(0.0);
    let name_w = frame.measure(Font::ui(name_size), &col.name);
    let fitted_name = fit(frame, &col.name, name_size, avail, false);
    frame.text(
        Font::ui(name_size),
        (x, baseline),
        &fitted_name,
        p.text,
        clip,
    );

    if !col.type_name.is_empty() && name_w + HEADER_TYPE_GAP < avail {
        let tx = x + name_w + HEADER_TYPE_GAP;
        let type_avail = (right_limit - tx).max(0.0);
        if type_avail >= 16.0 {
            let fitted_type = fit(frame, &col.type_name, meta_size, type_avail, false);
            frame.text(
                Font::ui(meta_size),
                (tx, baseline),
                &fitted_type,
                p.text_dim,
                clip,
            );
        }
    }

    let line = Rect::new(cell.right() - 1.0, cell.y, 1.0, cell.h);
    frame.rect_clipped(line, 0.0, p.border, clip);
}

/// 绘制当前格的卡片，显示单元格 `cell` 中完整的文字 `text`。
///
/// 卡片浮在 `cell` 下方，下方放不下时在上方，浮在表格上、不挤动表格；文字按卡片宽度换行，
/// 高过 [`CARD_MAX_H`] 时在卡片中按 `scroll` 滚动。第四个参数是（文档，（表格的 `Arc` 指针
/// 地址，工作表序号，单元格））：同一格、同一宽度下换行的结果缓存起来，不必每帧重新量文字。
fn draw_cell_card(
    app: &mut App,
    frame: &mut Frame<'_>,
    (body, cell): (Rect, Rect),
    (id, (table, sheet, at)): (DocumentId, (usize, usize, (usize, usize))),
    text: &str,
    scroll: f32,
) {
    let p = &*app.palette;
    let size = app.fonts.ui;
    let line_h = (size * 1.5).round();
    let room = body.inset(CARD_GAP, CARD_GAP);
    let w = cell.w.clamp(CARD_MIN_W, CARD_MAX_W).min(room.w);
    if w <= 2.0 * CARD_PAD || room.h <= 0.0 {
        return;
    }
    let key = (id, table, sheet, at, w.to_bits(), size.to_bits());
    let lines = match app.preview.table_layout.card_lines.take() {
        Some((cached, lines)) if cached == key => lines,
        _ => wrap(frame, text, size, w - 2.0 * CARD_PAD),
    };
    let content = lines.len() as f32 * line_h;
    let max_h = CARD_MAX_H.min(room.h * 0.6).max(line_h + 2.0 * CARD_PAD);
    let h = (content + 2.0 * CARD_PAD).min(max_h).round();
    let x = cell.x.min(room.right() - w).max(room.x);
    let below = cell.bottom() + CARD_GAP;
    let above = cell.y - CARD_GAP - h;
    let y = if below + h <= room.bottom() {
        below
    } else if above >= room.y {
        above
    } else {
        (room.bottom() - h).max(room.y)
    };
    let card = Rect::new(x.round(), y.round(), w.round(), h);
    let max_scroll = (content - (h - 2.0 * CARD_PAD)).max(0.0);
    let scroll = scroll.clamp(0.0, max_scroll);
    app.preview.table_layout.card = card;
    app.preview.table_layout.card_max = max_scroll;

    crate::view::draw_floating_bar(frame, p, card, body);
    let clip = card.inset(1.0, CARD_PAD - 4.0).intersect(body);
    for (i, line) in lines.iter().enumerate() {
        let top = card.y + CARD_PAD + i as f32 * line_h - drawn_scroll(scroll);
        if top + line_h < card.y || top > card.bottom() {
            continue;
        }
        let row = Rect::new(card.x + CARD_PAD, top, w - 2.0 * CARD_PAD, line_h);
        let baseline = ui_baseline(app, row, size);
        frame.text(Font::ui(size), (row.x, baseline), line, p.text, clip);
    }
    // 文字比卡片高时，右边一条细的滑块表示还能滚动、滚动到的位置。
    if max_scroll > 0.0 {
        let track = card.inset(3.0, 6.0);
        let thumb_h = (track.h * (h - 2.0 * CARD_PAD) / content).max(16.0);
        let y = track.y + (track.h - thumb_h) * scroll / max_scroll;
        let thumb = Rect::new(track.right() - 3.0, y, 3.0, thumb_h);
        frame.rect_clipped(thumb, 1.5, p.scrollbar, card);
    }
    app.preview.table_layout.card_lines = Some((key, lines));
}

/// 单元格 `cell` 中的文字 `text` 是否没有显示全：有多行，或者第一行放不下。
fn cut_off(frame: &mut Frame<'_>, text: &str, size: f32, cell: Rect) -> bool {
    let (_, over, more) = visible(frame, text, size, cell.w - 2.0 * PAD);
    over || more
}

/// 返回单元格文字的第一行中显示得到的部分。
///
/// 返回（这部分文字，是否超过了 `room`，换行之后是否还有文字）。逐个字素量到总宽超过 `room`
/// 或遇到换行为止，超过时返回的部分包含越界的那个字素。只量开头，单元格的文字再长，每帧的
/// 开销也只和格子的宽度有关。
fn visible<'a>(
    frame: &mut Frame<'_>,
    text: &'a str,
    size: f32,
    room: f32,
) -> (&'a str, bool, bool) {
    let mut width = 0.0;
    for (i, g) in text.grapheme_indices(true) {
        if g.ends_with('\n') {
            let more = !text[i..].trim_start().is_empty();
            return (&text[..i], false, more);
        }
        width += frame.measure(Font::ui(size), g);
        if width > room {
            return (&text[..i + g.len()], true, false);
        }
    }
    (text, false, false)
}

/// 把 `text` 按宽度 `max`（逻辑像素）换成多行。
///
/// 先按原有的换行分段，段内在放不下的地方断开：有空格时在最后一个空格处断，没有空格（如中文）
/// 时在字与字之间断。逗号、句号、右括号这类不放在行首的标点留在上一行末尾，允许稍微超出宽度。
fn wrap(frame: &mut Frame<'_>, text: &str, size: f32, max: f32) -> Vec<String> {
    let mut lines = Vec::new();
    for paragraph in text.split('\n') {
        let paragraph = paragraph.strip_suffix('\r').unwrap_or(paragraph);
        let mut line = String::new();
        let mut width = 0.0;
        for c in paragraph.chars() {
            let w = frame.measure(Font::ui(size), c.encode_utf8(&mut [0; 4]));
            if width + w > max && !line.is_empty() && !NO_LINE_START.contains(c) {
                let rest = match line.rfind(' ') {
                    Some(at) if at > 0 && !c.is_whitespace() => line.split_off(at + 1),
                    _ => String::new(),
                };
                lines.push(std::mem::replace(&mut line, rest));
                width = frame.measure(Font::ui(size), &line);
                // 断在空格处时，空格不留到下一行的开头。
                if c == ' ' {
                    continue;
                }
            }
            line.push(c);
            width += w;
        }
        lines.push(line);
    }
    lines
}

/// 绘制一个单元格的文字：只取第一行，放不下时截短；看起来是数字的靠右。
fn draw_cell(app: &App, frame: &mut Frame<'_>, cell: Rect, text: &str, clip: Rect) {
    let size = app.fonts.ui;
    let room = cell.w - 2.0 * PAD;
    if room <= 0.0 {
        return;
    }
    let (first, over, more) = visible(frame, text, size, room);
    let shown = if over || more {
        Cow::Owned(format!("{first}…"))
    } else {
        Cow::Borrowed(first)
    };
    let fitted = fit(frame, &shown, size, room, false);
    let baseline = ui_baseline(app, cell, size);
    let left = if !over && parse_numeric(first).is_some() {
        cell.right() - PAD - frame.measure(Font::ui(size), &fitted)
    } else {
        cell.x + PAD
    };
    frame.text(
        Font::ui(size),
        (left, baseline),
        &fitted,
        app.palette.text,
        clip,
    );
}

/// 绘制第 `index` 个文档底部的一栏：左边各张工作表的标签（当前的一张有底色），右边说明表格
/// 是否被截断。标签超出宽度时横向滚动，滚出的一侧渐隐。
fn draw_bar(
    app: &mut App,
    frame: &mut Frame<'_>,
    bar: Rect,
    index: usize,
    table: &Table,
    filter_counts: Option<(usize, usize)>,
) {
    let p = &*app.palette;
    let size = app.fonts.ui_small;
    let (mx, my) = app.mouse_position();
    frame.surface(bar, p.sidebar_bg);
    frame.rect(Rect::new(bar.x, bar.y, bar.w, 1.0), p.border);
    let Some(view) = app.editor.documents[index].table.as_deref() else {
        return;
    };
    let (current, mut bar_scroll, revealed) = (view.sheet, view.bar_scroll, view.bar_revealed);

    let mut right = bar.right() - 12.0;
    let mut clear_btn = Rect::default();
    if let Some((shown, total)) = filter_counts {
        let clear_label = t!("preview-table-filter-clear-all");
        let clear_w = frame.measure(Font::ui(size), clear_label) + 14.0;
        let btn = Rect::new(right - clear_w, bar.y + 6.0, clear_w, bar.h - 12.0);
        if btn.contains(mx, my) {
            frame.rect_clipped(btn, [RADIUS_ROW; 4], p.hover, bar);
        }
        let baseline = ui_baseline(app, btn, size);
        frame.text(
            Font::ui(size),
            (btn.x + 7.0, baseline),
            clear_label,
            p.accent,
            bar,
        );
        clear_btn = btn;
        right = btn.x - 10.0;

        let summary = t!("preview-table-filter-summary", shown = shown, total = total);
        let sw = frame.measure(Font::ui(size), &summary);
        right -= sw;
        let baseline = ui_baseline(app, bar, size);
        frame.text(
            Font::ui(size),
            (right, baseline),
            &summary,
            p.text_muted,
            bar,
        );
        right -= 16.0;
    }
    if table.sheets.get(current).is_some_and(|s| s.truncated) {
        let note = t!("preview-table-truncated");
        let w = frame.measure(Font::ui(size), note);
        right -= w;
        let baseline = ui_baseline(app, bar, size);
        frame.text(Font::ui(size), (right, baseline), note, p.text_dim, bar);
        right -= 16.0;
    }
    // 多张工作表、或带独立列头的单表（如单表 SQLite 数据库）显示底栏表名标签；
    // 单张 CSV/TSV 只展示右侧的筛选摘要或截断提示。
    let show_single_tab = table.sheets.first().is_some_and(Sheet::has_headers);
    if table.sheets.len() <= 1 && !show_single_tab {
        let layout = &mut app.preview.table_layout;
        layout.sheets.clear();
        layout.sheets_btn = Rect::default();
        layout.bar = Rect::default();
        layout.bar_max = 0.0;
        layout.clear_filters_btn = clear_btn;
        return;
    }

    // 多张表时在底栏最左侧放一个紧凑的列表图标按钮，点击向上弹出所有表的菜单，方便快速切换。
    let mut sheets_btn = Rect::default();
    let strip_x = if table.sheets.len() > 1 {
        let side = bar.h - 12.0;
        let btn = Rect::new(bar.x + 6.0, bar.y + 6.0, side, side);
        let open = app.overlays.menu_button == Some(crate::app::MenuButton::TableSheets);
        let hovered = btn.contains(mx, my);
        if open {
            frame.rect_clipped(btn, [RADIUS_ROW; 4], p.selected, bar);
        } else if hovered {
            frame.rect_clipped(btn, [RADIUS_ROW; 4], p.hover, bar);
        }
        let icon_color = if open || hovered {
            p.text
        } else {
            p.text_muted
        };
        icons::list_view(
            frame,
            (btn.x + btn.w / 2.0, btn.y + btn.h / 2.0),
            icon_color,
            bar,
        );
        sheets_btn = btn;
        btn.right() + 4.0
    } else {
        bar.x + 8.0
    };
    let strip = Rect::new(strip_x, bar.y, (right - strip_x).max(0.0), bar.h);

    // 各标签的名字、宽度和相对第一个标签的偏移。
    let names: Vec<(String, f32)> = (table.sheets.iter().enumerate())
        .map(|(i, sheet)| {
            let name = if sheet.name.is_empty() {
                t!("preview-table-sheet", number = i + 1)
            } else {
                sheet.name.clone()
            };
            let name = fit(frame, &name, size, 200.0, false).into_owned();
            let w = frame.measure(Font::ui(size), &name) + 2.0 * 10.0;
            (name, w)
        })
        .collect();
    let offsets: Vec<f32> = (names.iter())
        .scan(0.0, |x, (_, w)| {
            let left = *x;
            *x += w + 4.0;
            Some(left)
        })
        .collect();
    let content = offsets
        .last()
        .zip(names.last())
        .map_or(0.0, |(x, (_, w))| x + w);
    let max = (content - strip.w).max(0.0);

    // 当前的标签滚入可见范围，两侧留出渐隐的宽度。
    if !revealed && let (Some(&start), Some((_, w))) = (offsets.get(current), names.get(current)) {
        let margin = if max > 0.0 { TAB_FADE } else { 0.0 };
        if start - margin < bar_scroll {
            bar_scroll = start - margin;
        } else if start + w + margin > bar_scroll + strip.w {
            bar_scroll = start + w + margin - strip.w;
        }
    }
    let bar_scroll = bar_scroll.clamp(0.0, max);
    if let Some(view) = app.editor.documents[index].table.as_deref_mut() {
        (view.bar_scroll, view.bar_revealed) = (bar_scroll, true);
    }
    // 取整到物理像素：小数位移下文字逐帧按不同的亚像素位置光栅化，表现为闪烁。
    let scroll = (bar_scroll * frame.scale()).round() / frame.scale();

    let mut tabs = Vec::with_capacity(names.len());
    for (i, ((name, w), left)) in names.iter().zip(&offsets).enumerate() {
        let tab = Rect::new(strip.x - scroll + left, bar.y + 6.0, *w, bar.h - 12.0);
        let visible = tab.intersect(strip);
        if visible.w <= 0.0 {
            tabs.push(Rect::default());
            continue;
        }
        tabs.push(visible);
        let selected = i == current;
        if selected {
            frame.rect_clipped(tab, [RADIUS_ROW; 4], p.selected, strip);
        }
        let color = if selected { p.text } else { p.text_muted };
        let baseline = ui_baseline(app, tab, size);
        frame.text(Font::ui(size), (tab.x + 10.0, baseline), name, color, strip);
    }

    // 渐隐强度在离两端 `TAB_FADE` 内线性变化，滚到两端时不突然出现或消失。
    let fade_h = bar.h - 1.0;
    let left = (scroll / TAB_FADE).min(1.0);
    if left > 0.0 {
        let rect = Rect::new(strip.x, bar.y + 1.0, TAB_FADE, fade_h);
        frame.with_opacity(left, |frame| fade(app, frame, rect, p.sidebar_bg, true));
    }
    let rest = ((max - scroll) / TAB_FADE).min(1.0);
    if rest > 0.0 {
        let rect = Rect::new(strip.right() - TAB_FADE, bar.y + 1.0, TAB_FADE, fade_h);
        frame.with_opacity(rest, |frame| fade(app, frame, rect, p.sidebar_bg, false));
    }

    let layout = &mut app.preview.table_layout;
    layout.sheets = tabs;
    layout.sheets_btn = sheets_btn;
    layout.bar = strip;
    layout.bar_max = max;
    layout.clear_filters_btn = clear_btn;
}

/// 返回各列的宽度（逻辑像素），按前 [`MEASURED_ROWS`] 行中最宽的文字确定。
///
/// 宽度限制在 [`COLUMN_MIN`] 到 [`COLUMN_MAX`] 之间；横向合并的格不参与测量（标题常跨多列）。
/// 同一张表只测量一次，结果缓存在 `table_layout` 中。
fn column_widths(
    app: &mut App,
    frame: &mut Frame<'_>,
    key: (DocumentId, usize, usize),
    sheet: &Sheet,
) -> Vec<f32> {
    if let Some((cached, widths)) = &app.preview.table_layout.widths
        && *cached == key
    {
        return widths.clone();
    }
    let size = app.fonts.ui;
    let meta_size = header_meta_size(app);
    let mut widths = vec![COLUMN_MIN; sheet.columns];
    for (column, header) in sheet.headers.iter().enumerate().take(sheet.columns) {
        let mut w = frame.measure(Font::ui(size), &header.name) + 2.0 * PAD + 14.0;
        if header.primary_key {
            w += frame.measure(Font::ui(meta_size), "PK") + HEADER_PK_GAP;
        }
        if !header.type_name.is_empty() {
            w += frame.measure(Font::ui(meta_size), &header.type_name) + HEADER_TYPE_GAP;
        }
        widths[column] = widths[column].max(w.min(COLUMN_MAX).ceil());
    }
    for r in 0..sheet.row_count().min(MEASURED_ROWS) {
        for (column, text) in sheet.row(r).enumerate() {
            let first = text.lines().next().unwrap_or_default();
            let spans = sheet.merge_at(r, column).is_some_and(|m| m.right > m.left);
            if first.is_empty() || spans {
                continue;
            }
            let w = frame.measure(Font::ui(size), first) + 2.0 * PAD;
            widths[column] = widths[column].max(w.min(COLUMN_MAX).ceil());
        }
    }
    app.preview.table_layout.widths = Some((key, widths.clone()));
    widths
}
