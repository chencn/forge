//! 位置浮窗：在名字上转到定义（多处定义）、在定义上转到定义（用法）、列出书签时，挂在光标所在
//! 名字旁边的卡片。
//!
//! 卡片分标题行（名字、发起查找的文件、数量）、列表（文件图标、文件名、行号和
//! 该行代码，名字铺查找结果的琥珀色底）、选中处周围的代码和底栏（选中项的完整路径和行号）。
//!
//! 出现时从名字那一侧滑出并淡入，关掉时原地淡出（`Picker::places_in`、`Picker::places_out`）；
//! 选择、筛选、滚动和键盘操作与快速打开面板共用（`picker_*`），这里只负责绘制。

use std::fmt::Write as _;

use winc_i18n::t;
use winc_syntax::{Token, TokenKind};

use super::*;
use crate::app::editor::definition::{Place, Places, PlacesKind};
use crate::app::hits::SearchPreview;
use crate::app::workspace::search_dialog::preview::Preview;
use crate::app::{Focus, PICKER_ICON_X, PICKER_ROW, PICKER_TEXT_X, PlacesGhost};
use crate::view::workspace::search_dialog::draw_context;
use winc_layout::PickerParts;

/// 文件名与行号之后、代码之前的间距（逻辑像素）。
const CODE_GAP: f32 = 16.0;
/// 文件名和行号一栏最多占整行宽度的比例；更长的文件名截短。
const LABEL_SHARE: f32 = 0.38;
/// 代码的不透明度：代码只是上下文，比编辑区里淡，名字和选中行更突出。
const CODE_ALPHA: f32 = 0.72;
/// 出现时浮窗滑动的距离（逻辑像素）：从名字那一侧滑出，只滑过很短的距离，表明浮窗来自哪里。
const SLIDE: f32 = 4.0;

/// 绘制浮窗所需的内容：打开时取自快速打开面板的状态，淡出时取自关掉那一刻保存下来的状态。
pub(in crate::view) struct PlacesView<'a> {
    places: &'a Places,
    /// 筛选后留下的条目在 `places.items` 中的序号。
    hits: &'a [usize],
    /// 选中的是 `hits` 中的第几条。
    selected: usize,
    /// 鼠标悬停的是 `hits` 中的第几条。
    hovered: Option<usize>,
    /// 列表的滚动量（逻辑像素）。
    scroll: f32,
    filter: &'a str,
    /// 是否绘制筛选文字的光标（浮窗有焦点、光标处于亮的一拍）。
    caret: bool,
    /// 选中处的代码预览和预览区的高度（逻辑像素）。
    preview: Option<&'a (Preview, f32)>,
}

impl<'a> PlacesView<'a> {
    /// 列出 `places` 中 `hits` 各条的列表，没有筛选文字。
    pub(in crate::view) fn of(
        places: &'a Places,
        hits: &'a [usize],
        selected: usize,
        hovered: Option<usize>,
        scroll: f32,
    ) -> PlacesView<'a> {
        PlacesView {
            places,
            hits,
            selected,
            hovered,
            scroll,
            filter: "",
            caret: false,
            preview: None,
        }
    }

    /// 打开中的浮窗。
    fn live(app: &'a App) -> Option<PlacesView<'a>> {
        Some(PlacesView {
            places: app.overlays.picker.places()?,
            hits: &app.overlays.picker.hits,
            selected: app.overlays.picker.selected,
            hovered: match app.pointer.hover {
                Hover::PickerRow(i) => Some(i),
                _ => None,
            },
            scroll: app.overlays.picker.scroll,
            filter: app.overlays.picker.input.text(),
            caret: app.focus == Focus::Picker && app.blink.visible,
            preview: Some(&app.overlays.picker.preview),
        })
    }

    /// 正在淡出的浮窗。
    fn ghost(ghost: &'a PlacesGhost) -> PlacesView<'a> {
        PlacesView {
            places: &ghost.places,
            hits: &ghost.hits,
            selected: ghost.selected,
            hovered: None,
            scroll: ghost.scroll,
            filter: &ghost.filter,
            caret: false,
            preview: Some(&ghost.preview),
        }
    }
}

/// 绘制打开中的浮窗并记录可点击、可滚动的部分，返回筛选文字的光标矩形（供输入法候选框定位）。
///
/// 刚打开的一百多毫秒里从名字那一侧滑出并淡入：不透明度按二次缓出（很快就看得清），位置按
/// 三次缓出（最后一段慢慢停稳）。
pub(in crate::view) fn draw_live(app: &mut App, frame: &mut Frame<'_>, rect: Rect) -> Option<Rect> {
    app.load_places_preview();
    app.hits.picker_parts.clear();
    let view = PlacesView::live(app)?;
    let t = app
        .overlays
        .picker
        .places_in
        .map_or(1.0, |clock| clock.linear());
    let opacity = 1.0 - (1.0 - t).powi(2);
    let rect = slid(rect, app.places_above(), (1.0 - t).powi(3));
    let (caret, preview) =
        frame.with_opacity(opacity, |frame| draw_places(app, frame, rect, &view));
    app.hits.places_preview = preview;
    caret
}

/// 绘制关掉之后正在淡出的浮窗：原地淡出，不透明度按二次缓入（先慢后快，开头不会立即变淡）。
pub(in crate::view) fn draw_ghost(app: &App, frame: &mut Frame<'_>, ghost: &PlacesGhost) {
    let t = ghost.clock.linear();
    let view = PlacesView::ghost(ghost);
    frame.with_opacity(1.0 - t * t, |frame| {
        draw_places(app, frame, ghost.rect, &view);
    });
}

/// 返回向名字那一侧移动了 `away`（0–1，乘以 [`SLIDE`]）的浮窗：浮窗在名字下方时向上移，
/// 在上方（`above`）时向下移。
fn slid(rect: Rect, above: bool, away: f32) -> Rect {
    let toward_name = if above { 1.0 } else { -1.0 };
    Rect::new(rect.x, rect.y + toward_name * SLIDE * away, rect.w, rect.h)
}

/// 绘制位置浮窗的内容（标题行、分隔线、结果列表、代码预览和底栏），返回筛选文字的光标矩形和
/// 预览中代码的几何。
fn draw_places(
    app: &App,
    frame: &mut Frame<'_>,
    rect: Rect,
    view: &PlacesView,
) -> (Option<Rect>, Option<SearchPreview>) {
    let p = &*app.palette;
    let parts = PickerParts::places(rect, view.preview.map_or(0.0, |preview| preview.1));
    draw_card(frame, p, rect, RADIUS_BAR, p.popup_bg);

    let caret = draw_header(app, frame, &parts, view);
    if rect.h <= BAR_HEIGHT {
        return (caret, None);
    }
    let line = |y: f32| Rect::new(rect.x + 1.0, y, rect.w - 2.0, 1.0);
    frame.rect_clipped(line(parts.bar.bottom()), 0.0, p.separator, rect);

    let list = parts.list;
    if view.hits.is_empty() {
        let row = Rect::new(list.x, list.y, list.w, list.h.min(PICKER_ROW));
        let x = list.x + PICKER_TEXT_X;
        let message = t!("editor-places-no-match");
        ui_text(frame, app, x, row, message, p.text_dim, list);
    } else {
        draw_rows(app, frame, &parts, view);
    }

    let selected = view
        .hits
        .get(view.selected)
        .and_then(|&i| view.places.items.get(i));
    let area = parts.preview();
    let mut shown = None;
    if area.h >= 1.0 {
        frame.rect_clipped(line(area.y), 0.0, p.separator, rect);
        let lines = view.preview.and_then(|(preview, _)| preview.lines());
        if let (Some(place), Some(lines)) = (selected, lines) {
            let len = place.marks.first().map(|mark| mark.len());
            let x = view.preview.and_then(|(preview, _)| preview.x);
            shown = Some(frame.within(area, |frame| {
                draw_context(app, frame, area, lines, (place, len), x)
            }));
        }
    }

    if parts.footer.h > 0.0 {
        frame.rect_clipped(line(parts.footer.y), 0.0, p.separator, rect);
        if let Some(place) = selected {
            let path = format!("{}:{}", place.relative, place.line + 1);
            let room = parts.footer.w - 2.0 * PICKER_ICON_X;
            let path = ellipsize(frame, &path, app.fonts.ui_small, room);
            let x = parts.footer.x + PICKER_ICON_X;
            ui_text_small(frame, app, x, parts.footer, &path, p.text_dim, rect);
        }
    }

    (caret, shown)
}

/// 绘制标题行：左侧是名字和查找的种类、发起查找的文件，右侧是数量。有筛选文字时数量左边是
/// 筛选胶囊。
///
/// 返回筛选文字的光标矩形。
fn draw_header(
    app: &App,
    frame: &mut Frame<'_>,
    parts: &PickerParts,
    view: &PlacesView,
) -> Option<Rect> {
    let (p, bar, places) = (&*app.palette, parts.bar, view.places);

    // 筛选时显示「剩下的 / 全部」。
    let count = if view.filter.is_empty() {
        places_count(places)
    } else {
        let shown: usize = view
            .hits
            .iter()
            .filter_map(|&i| places.items.get(i))
            .map(weight)
            .sum();
        format!("{shown} / {}", places_count(places))
    };
    let count_w = frame.measure(Font::ui(app.fonts.ui_small), &count);
    let count_x = bar.right() - PICKER_ICON_X - count_w;
    ui_text_small(frame, app, count_x, bar, &count, p.text_dim, bar);

    // 筛选：有输入时是一枚胶囊（放大镜 + 文字 + 光标）。没有输入时什么也不绘制，直接打字即可。
    let mut caret = None;
    let right = if view.filter.is_empty() {
        count_x
    } else {
        let max = (bar.w * 0.3).max(60.0);
        let text = ellipsize(frame, view.filter, app.fonts.ui, max);
        let text_w = frame.measure(Font::ui(app.fonts.ui), &text);
        let pill_w = 26.0 + text_w + 10.0;
        let pill = Rect::new(count_x - 12.0 - pill_w, bar.y + 7.0, pill_w, bar.h - 14.0);
        frame.rect_clipped(pill, pill.h / 2.0, p.selected_inactive, bar);
        let glass = (pill.x + 13.0, pill.y + pill.h / 2.0);
        icons::magnifier(frame, glass, p.text_dim, bar);
        let end = ui_text(frame, app, pill.x + 22.0, pill, &text, p.text, bar);
        let cursor = Rect::new(end + 1.0, pill.y + 4.0, 1.5, pill.h - 8.0);
        if view.caret {
            frame.rect_clipped(cursor, 0.0, p.caret, bar);
        }
        if app.focus == Focus::Picker {
            caret = Some(cursor);
        }
        pill.x
    };

    let clip = Rect::new(bar.x, bar.y, (right - 16.0 - bar.x).max(0.0), bar.h);
    draw_title(app, frame, bar, places, clip);
    caret
}

/// 一处位置的权重：同一行的几处合并成一项，数量按用法计，几处都算上。
fn weight(place: &Place) -> usize {
    place.marks.len().max(1)
}

/// 返回 `places` 全部条目的数量文字，如「3 个书签」。
pub(in crate::view) fn places_count(places: &Places) -> String {
    places.kind.count(places.items.iter().map(weight).sum())
}

/// 在标题行 `bar` 中绘制标题：名字（正文色）加种类（淡色），后面是发起查找的文件（更淡的小字），
/// 都限制在 `clip` 中。
pub(in crate::view) fn draw_title(
    app: &App,
    frame: &mut Frame<'_>,
    bar: Rect,
    places: &Places,
    clip: Rect,
) {
    let p = &*app.palette;
    let mut x = bar.x + PICKER_ICON_X;
    let name = places.name.as_str();
    let (title, kind) = match places.kind {
        PlacesKind::Usages => (name, t!("editor-places-usages-suffix")),
        PlacesKind::Definitions => (name, t!("editor-places-definitions-suffix")),
        PlacesKind::Implementations => (name, t!("editor-places-implementations-suffix")),
        PlacesKind::Supertypes => (name, t!("editor-places-supertypes-suffix")),
        PlacesKind::Declarations => (name, t!("editor-places-declarations-suffix")),
        PlacesKind::TypeDefinitions => (name, t!("editor-places-type-definitions-suffix")),
        PlacesKind::Bookmarks => (t!("editor-places-bookmarks"), ""),
        PlacesKind::JumpHistory => (t!("editor-places-jump-history"), ""),
        PlacesKind::Search => (name, ""),
    };
    let title = ellipsize(frame, title, app.fonts.ui, (clip.right() - x) * 0.5);
    x = ui_text(frame, app, x, bar, &title, p.text, clip);
    x = ui_text(frame, app, x, bar, kind, p.text_muted, clip);
    let left = (clip.right() - x - 10.0).max(0.0);
    if left > 24.0 {
        let origin = ellipsize(frame, &places.origin, app.fonts.ui_small, left);
        ui_text_small(frame, app, x + 10.0, bar, &origin, p.text_dim, clip);
    }
}

/// 绘制列表中可见的几行：文件图标、文件名与行号、那一行的代码。
pub(in crate::view) fn draw_rows(
    app: &App,
    frame: &mut Frame<'_>,
    parts: &PickerParts,
    view: &PlacesView,
) {
    let (p, list, scroll) = (&*app.palette, parts.list, drawn_scroll(view.scroll));
    let rows: Vec<(usize, &Place)> = parts
        .visible(scroll, view.hits.len())
        .filter_map(|i| Some((i, view.places.items.get(*view.hits.get(i)?)?)))
        .collect();

    // 两端对齐：代码片段靠左占满可用空间，文件名与行号靠右对齐（单行上限 `LABEL_SHARE`）。
    // 行号写进同一个缓冲区，不必每条分配一个字符串。
    let mut number = String::new();
    let line_of = |number: &mut String, place: &Place| {
        number.clear();
        let _ = write!(number, "{}", place.line + 1);
    };
    let max_label = (list.w * LABEL_SHARE).max(0.0);
    let icon_slot = icons::FILE_WIDTH + 6.0;

    for (i, place) in rows {
        let row = parts.row(i, scroll);
        let clip = row.intersect(list);
        let selected = i == view.selected;
        if selected {
            frame.rect_clipped(row.inset(6.0, 1.0), RADIUS_ROW, p.selected, clip);
        } else if view.hovered == Some(i) {
            frame.rect_clipped(row.inset(6.0, 1.0), RADIUS_ROW, p.hover, clip);
        }

        // 右侧：文件图标、文件名（超宽时省略）与行号，整体靠右对齐。
        let right = row.right() - 12.0;
        let name = file_name(place);
        line_of(&mut number, place);
        let line = number.as_str();
        let line_w = frame.measure(Font::ui(app.fonts.ui_small), line);
        let gap = if name.is_empty() { 0.0 } else { 6.0 };
        let name_room = (max_label - icon_slot - line_w - gap).max(0.0);
        let name = ellipsize(frame, name, app.fonts.ui, name_room);
        let name_w = frame.measure(Font::ui(app.fonts.ui), &name);
        let block_w = icon_slot + name_w + gap + line_w;
        let label_x = (right - block_w).max(row.x + 12.0);
        let label_clip =
            Rect::new(label_x, row.y, (right - label_x).max(0.0), row.h).intersect(clip);

        let cy = icon_center_y(app, row, app.fonts.ui);
        draw_file_icon(frame, app, (label_x, cy), file_name(place), label_clip);
        let color = if selected { p.text } else { p.text_muted };
        ui_text(
            frame,
            app,
            label_x + icon_slot,
            row,
            &name,
            color,
            label_clip,
        );
        ui_text_small(
            frame,
            app,
            right - line_w,
            row,
            line,
            p.text_dim,
            label_clip,
        );

        // 左侧：匹配到的代码行，从左边缘起占满到右侧文件名之前的全部宽度。
        let code_x = row.x + 12.0;
        let code_w = (label_x - CODE_GAP - code_x).max(0.0);
        let code = Rect::new(code_x, row.y, code_w, row.h);
        frame.within(clip, |frame| draw_code(app, frame, place, code));
    }
}

/// 在 `area` 中用编辑区的等宽字体绘制 `place` 那一行的代码：语法颜色调淡（[`CODE_ALPHA`]），
/// 名字用正文色，铺上与查找结果相同的琥珀色圆角底。
///
/// 一行放不下时从左边截掉一些（前面加「…」），保证名字露在可见范围内。
fn draw_code(app: &App, frame: &mut Frame<'_>, place: &Place, area: Rect) {
    draw_code_with(app, frame, place, area, CODE_ALPHA);
}

/// 与 [`draw_code`] 相同，语法颜色的不透明度为 `alpha`；语言和行首的高亮状态见
/// [`App::place_highlight`]。
pub(in crate::view) fn draw_code_with(
    app: &App,
    frame: &mut Frame<'_>,
    place: &Place,
    area: Rect,
    alpha: f32,
) {
    let highlight = app.place_highlight(place);
    draw_code_from(app, frame, place, (area, None), alpha, &highlight);
}

/// 使用原文的词法范围绘制预览行。
///
/// 指定横向滚动量时，按该位置裁剪整行。
pub(in crate::view) fn draw_code_from(
    app: &App,
    frame: &mut Frame<'_>,
    place: &Place,
    (area, scroll): (Rect, Option<f32>),
    alpha: f32,
    tokens: &[Token],
) {
    if area.w <= 0.0 {
        return;
    }
    let chars: Vec<char> = place.preview.chars().collect();
    let p = &*app.palette;

    let cell = app.metrics.cell;
    let widths = loose_units(
        &chars,
        text::CellRule::plain(4).with_advance(app.metrics.advance),
    );
    let fit = app.metrics.text_x(0.0).units(area.w);
    let skip = match place.marks.first() {
        Some(_) if scroll.is_some() => 0,
        Some(mark) => {
            let mut end = widths[..mark.end.min(chars.len())].iter().sum::<usize>();
            let mut skip = 0;
            if end + 2 * text::SUB > fit {
                while skip < mark.start.min(chars.len()) && end + 4 * text::SUB > fit {
                    end -= widths[skip];
                    skip += 1;
                }
            }
            skip
        }
        _ => 0,
    };
    let origin = area.x - scroll.unwrap_or(0.0);
    let (ascent, descent) = (app.metrics.mono.ascent, app.metrics.mono.descent);
    let baseline = (area.y + (area.h - (ascent + descent)) / 2.0 + ascent).round();
    let size = app.fonts.code;
    let italic_comments = app.italic_comments();

    // 先排好每个字符的位置（格），再绘制名字的底色，最后绘制字。
    let lead = usize::from(skip > 0);
    let mut cells = lead * text::SUB;
    let x_of = |units| app.metrics.text_x(origin).x(units);
    let placed: Vec<(usize, char, usize, usize)> = chars
        .iter()
        .enumerate()
        .skip(skip)
        .map(|(col, &c)| {
            let width = widths[col];
            let at = cells;
            cells += width;
            (col, c, at, width)
        })
        .take_while(|&(_, _, at, _)| x_of(at) <= area.right())
        .filter(|&(_, _, at, width)| x_of(at + width) >= area.x)
        .collect();

    for mark in &place.marks {
        let span: Vec<_> = placed
            .iter()
            .filter(|(col, ..)| mark.contains(col))
            .collect();
        if let (Some(first), Some(last)) = (span.first(), span.last()) {
            let x0 = x_of(first.2) - 2.0;
            let x1 = x_of(last.2 + last.3) + 2.0;
            let back = Rect::new(x0, area.y + 3.0, x1 - x0, area.h - 6.0);
            frame.rect_clipped(back, 3.0, p.search_match, area);
        }
    }

    if skip > 0 {
        let x = area.x;
        frame.cell_char(
            Font::mono(size),
            (x, baseline),
            cell,
            1,
            '…',
            p.text_dim,
            area,
        );
    }
    let mut token = 0;
    // emoji 序列随首字符整体绘制；`joined` 之前的字符已经绘制。
    let mut joined = 0;
    for (col, c, at, width) in placed {
        if c.is_whitespace() || col < joined {
            continue;
        }
        while tokens.get(token).is_some_and(|t| t.end <= col) {
            token += 1;
        }
        let kind = tokens
            .get(token)
            .filter(|t| t.start <= col)
            .map_or(TokenKind::Text, |t| t.kind);
        let named = place.marks.iter().any(|m| m.contains(&col));
        let color = if named {
            p.text
        } else {
            let c = p.token(kind);
            c.alpha(c.a * alpha)
        };
        let slot = x_of(at + width) - x_of(at);
        let at = (x_of(at), baseline);
        let font = (token_font(kind, size, italic_comments), cell, slot);
        joined = col + draw_grid_char(frame, font, at, (&chars, col), color, area);
    }
}

fn file_name(place: &Place) -> &str {
    place
        .relative
        .rsplit_once('/')
        .map_or(place.relative.as_str(), |(_, name)| name)
}
