//! 查找条：浮在编辑区右上角，第一行是查找输入框和选项、翻页按钮，展开后第二行是替换输入框。

use winc_i18n::t;

use super::*;
use crate::app::Focus;
use crate::icons::Direction;
use winc_layout::SearchButton;

/// 绘制一处匹配的底色，`current` 为真时使用更醒目的当前匹配底色。
pub(in crate::view) fn draw_match(
    frame: &mut Frame<'_>,
    p: &Palette,
    rect: Rect,
    radius: f32,
    current: bool,
    clip: Rect,
) {
    let fill = if current {
        p.search_current
    } else {
        p.search_match
    };
    frame.rect_clipped(rect, radius, fill, clip);
}

/// 绘制查找条或全局搜索面板的搜索历史下拉按钮。
pub(super) fn draw_history_button(
    app: &App,
    frame: &mut Frame<'_>,
    rect: Rect,
    clip: Rect,
    hovered: bool,
    global: bool,
) {
    let p = &*app.palette;
    let active = app.search_history_open(global);
    draw_button(frame, p, rect, clip, hovered, active);
    let color = if active {
        p.accent
    } else if app.state.search_history.is_empty() {
        p.text_dim
    } else {
        p.text_muted
    };
    icons::history(frame, center(rect), color, clip);
}

/// 绘制查找条（⌘F、⌥⌘F）：浮在编辑区右上角，内含查找输入框，展开后含替换输入框。
pub(super) fn draw_search(app: &mut App, frame: &mut Frame<'_>) {
    // 绘制时需要更新输入框中记录的几何信息：先将输入框从 `app` 中取出，绘制后放回。
    let mut find = std::mem::take(&mut app.bars.find.input);
    let mut replace = std::mem::take(&mut app.bars.find.replace_input);
    let count = match_count(app);
    // 有多行的文字先按输入框的宽度折好行（宽度与高度无关），查找条两行的高度按行数定，绘制时
    // 继续使用折好的行。单行的文字按单行输入框绘制，不折行。
    let wraps = {
        let parts = app.layout.search_parts();
        let find_w = find_text_area(app, frame, parts.field, &count.0).w;
        let mut wrap = |field: &mut TextField, width: f32, focus: Focus| {
            (width > 0.0 && field.text().contains('\n'))
                .then(|| wrap_ui_area(app, frame, width, field, app.focus == focus))
        };
        (
            wrap(&mut find, find_w, Focus::Search),
            wrap(&mut replace, parts.replace_field.w, Focus::Replace),
        )
    };
    let lines = |wrap: &Option<AreaWrap>| wrap.as_ref().map_or(1, AreaWrap::lines);
    app.set_find_field_lines((lines(&wraps.0), lines(&wraps.1)));
    let caret = draw_search_bar(app, frame, (&mut find, &mut replace), count, wraps);
    app.bars.find.input = find;
    app.bars.find.replace_input = replace;

    if caret.is_some() {
        app.ime.cursor = caret;
    }
}

/// 返回查找输入框右端的匹配计数及其颜色，查询为空时计数为空串。
fn match_count(app: &App) -> (String, Color) {
    if app.table_find_active() {
        return table_match_count(app);
    }
    let p = &*app.palette;
    let search = &app.bars.search;
    let query = &search.query;
    let (matches, current, searching, incomplete, invalid) =
        app.document_count().unwrap_or_else(|| {
            (
                search.total_matches(),
                search.current,
                !search.is_counted(),
                search.gave_up(),
                search.error().is_some(),
            )
        });
    let total = if incomplete {
        format!("{matches}+")
    } else {
        matches.to_string()
    };
    let count = match (matches, current) {
        (0, _) if query.is_empty() => String::new(),
        _ if invalid => t!("workspace-find-regex-invalid").to_owned(),
        (0, _) if searching => t!("workspace-find-searching").to_owned(),
        (0, _) => t!("workspace-find-no-results").to_owned(),
        (_, Some(i)) => format!("{}/{total}{}", i + 1, if searching { "…" } else { "" }),
        (_, None) => {
            let more = if incomplete { "+" } else { "" };
            let count = t!("workspace-find-count", count = matches, more = more);
            format!("{count}{}", if searching { "…" } else { "" })
        }
    };
    let failed = invalid || (!query.is_empty() && matches == 0 && !searching);
    (count, if failed { p.error } else { p.text_dim })
}

/// 表格查找的匹配计数：命中按单元格计数，扫描未完成时带上省略号。
fn table_match_count(app: &App) -> (String, Color) {
    let p = &*app.palette;
    let search = &app.preview.table_search;
    let query = &app.bars.search.query;
    let matches = search.total();
    let total = if search.exceeds_limit() {
        format!("{matches}+")
    } else {
        matches.to_string()
    };
    let searching = !search.is_complete();
    let count = match (matches, search.current_index()) {
        (0, _) if query.is_empty() => String::new(),
        _ if search.error().is_some() => t!("workspace-find-regex-invalid").to_owned(),
        (0, _) if searching => t!("workspace-find-searching").to_owned(),
        (0, _) => t!("workspace-find-no-results").to_owned(),
        (_, Some(i)) => format!("{}/{total}{}", i + 1, if searching { "…" } else { "" }),
        (_, None) => {
            let more = if search.exceeds_limit() { "+" } else { "" };
            let count = t!("workspace-find-count", count = matches, more = more);
            format!("{count}{}", if searching { "…" } else { "" })
        }
    };
    let failed = search.error().is_some() || (!query.is_empty() && matches == 0 && !searching);
    (count, if failed { p.error } else { p.text_dim })
}

/// 返回查找区域 `field` 中留给查找输入框的部分：匹配计数 `count` 靠右，输入框使用剩余的宽度。
fn find_text_area(app: &App, frame: &mut Frame<'_>, field: Rect, count: &str) -> Rect {
    let right = if count.is_empty() {
        field.right()
    } else {
        field.right() - frame.measure(Font::ui(app.fonts.ui_small), count) - 10.0
    };
    Rect::new(field.x, field.y, (right - field.x).max(0.0), field.h)
}

/// 在 `area` 中绘制查找条的一个输入框，返回有焦点时的光标矩形。
///
/// 文字有多行时按折好的行 `wrap` 绘制，文字行在第一行的高度上居中，超出高度时纵向滚动。
/// 只有一行时按单行输入框绘制在第一行。
fn draw_find_field(
    app: &App,
    frame: &mut Frame<'_>,
    area: Rect,
    field: &mut TextField,
    wrap: Option<AreaWrap>,
    placeholder: &str,
    focused: bool,
) -> Option<Rect> {
    let Some(wrap) = wrap else {
        let row = Rect::new(area.x, area.y, area.w, BAR_HEIGHT);
        return draw_bar_field(app, frame, row, field, placeholder, focused);
    };
    let pad = (BAR_HEIGHT - AREA_LINE) / 2.0;
    let lines = Rect::new(
        area.x,
        area.y + pad,
        area.w,
        (area.h - 2.0 * pad).max(AREA_LINE),
    );
    frame.within(area, |frame| {
        draw_ui_area(app, frame, lines, field, wrap, placeholder, focused)
    })
}

/// 绘制查找条的内容，返回有焦点的输入框的光标矩形（供输入法候选框定位）。
///
/// 第一行：左侧是展开替换的箭头和查找输入框，输入框右端是匹配计数；右侧是区分大小写、全字匹配、
/// 正则三个开关，竖线之后是上一个、下一个、关闭，以及「只显示匹配的行」开关。
/// 展开后第二行是替换输入框和两个替换按钮。`count` 是匹配计数及其颜色，`wraps` 是两个输入框
/// 折好的行（见 [`draw_find_field`]）。
fn draw_search_bar(
    app: &App,
    frame: &mut Frame<'_>,
    (find, replace): (&mut TextField, &mut TextField),
    (count, count_color): (String, Color),
    (find_wrap, replace_wrap): (Option<AreaWrap>, Option<AreaWrap>),
) -> Option<Rect> {
    let p = &*app.palette;
    let bar = app.layout.search;
    let parts = app.layout.search_parts();
    let search = &app.bars.search;
    let hovered = |button| app.pointer.hover == Hover::Search(button);
    let expanded = parts.replace_field.w > 0.0;
    let can_replace = app.can_replace();
    draw_card(frame, p, bar, RADIUS_BAR, p.popup_bg);

    draw_button(
        frame,
        p,
        parts.expand,
        bar,
        can_replace && hovered(SearchButton::Expand),
        false,
    );
    let direction = if expanded {
        Direction::Down
    } else {
        Direction::Right
    };
    icons::chevron(
        frame,
        center(parts.expand),
        8.0,
        direction,
        if can_replace {
            p.text_muted
        } else {
            p.text_dim
        },
        bar,
    );

    draw_history_button(
        app,
        frame,
        parts.history,
        bar,
        hovered(SearchButton::History),
        false,
    );

    // 匹配计数靠查找区域右端，在第一行的高度上居中。
    let field = parts.field;
    let text_area = find_text_area(app, frame, field, &count);
    let count_x = field.right() - frame.measure(Font::ui(app.fonts.ui_small), &count);
    let first_row = Rect::new(field.x, field.y, field.w, BAR_HEIGHT);
    ui_text_small(frame, app, count_x, first_row, &count, count_color, field);

    let focused = app.focus == Focus::Search;
    let placeholder = t!("workspace-find-placeholder");
    let mut caret = draw_find_field(app, frame, text_area, find, find_wrap, placeholder, focused);

    let toggles = [
        (
            parts.case_toggle,
            search.case_sensitive,
            hovered(SearchButton::Case),
        ),
        (
            parts.word_toggle,
            search.whole_word,
            hovered(SearchButton::Word),
        ),
        (
            parts.regex_toggle,
            search.regex,
            hovered(SearchButton::Regex),
        ),
    ];
    draw_search_options(app, frame, toggles, bar);

    frame.rect(parts.divider, p.popup_border);

    // 没有结果时，上一个、下一个、替换按钮都置灰，悬停也不响应。
    let can_step = app
        .document_count()
        .map_or_else(|| app.find_total_matches(), |c| c.0)
        > 0;
    let step = if can_step { p.text_muted } else { p.text_dim };
    for button in [SearchButton::Prev, SearchButton::Next] {
        let rect = parts.rect(button);
        draw_button(frame, p, rect, bar, can_step && hovered(button), false);
    }
    // 「只显示匹配的行」开关：开启时与三个选项开关一样铺强调色底色。差异标签里用不了（两侧
    // 按改动对齐），预览、表格和插件页面上也用不了（没有「行」），置灰。
    let on = app.bars.find.filter_lines;
    let filter_usable = app.editor.active().is_none_or(|d| d.diff.is_none())
        && !app.combined_active()
        && !app.markdown_focused()
        && !app.markdown_live()
        && !app.table_find_active()
        && !app.searches_page();
    draw_toggle(
        frame,
        p,
        parts.filter,
        bar,
        filter_usable && hovered(SearchButton::Filter),
        on,
    );
    let filter_color = match (filter_usable, on) {
        (false, _) => p.text_dim,
        (true, true) => p.accent,
        (true, false) => p.text_muted,
    };
    icons::filter(frame, center(parts.filter), filter_color, bar);
    let dock_usable = !search.query.is_empty() && app.active_searchable_document().is_some();
    draw_button(
        frame,
        p,
        parts.dock,
        bar,
        dock_usable && hovered(SearchButton::Dock),
        false,
    );
    let dock_color = if dock_usable {
        p.text_muted
    } else {
        p.text_dim
    };
    icons::panel(
        frame,
        center(parts.dock),
        app.result_tab_right(None),
        dock_color,
        bar,
    );
    draw_button(
        frame,
        p,
        parts.close,
        bar,
        hovered(SearchButton::Close),
        false,
    );
    icons::chevron(frame, center(parts.prev), 8.0, Direction::Up, step, bar);
    icons::chevron(frame, center(parts.next), 8.0, Direction::Down, step, bar);
    icons::close(frame, center(parts.close), 7.0, p.text_muted, bar);

    if !expanded {
        return caret;
    }

    let line = Rect::new(
        field.x,
        parts.replace_field.y,
        parts.close.right() - field.x,
        1.0,
    );
    frame.rect(line, p.popup_border);

    let focused = app.focus == Focus::Replace;
    let area = parts.replace_field;
    let placeholder = t!("workspace-find-replace-placeholder");
    let replace_caret = draw_find_field(
        app,
        frame,
        area,
        replace,
        replace_wrap,
        placeholder,
        focused,
    );
    caret = caret.or(replace_caret);

    // 「替换」「全部替换」是图标按钮，位于「下一个」「关闭」的正下方；没有结果时置灰。
    for button in [SearchButton::ReplaceOne, SearchButton::ReplaceAll] {
        let rect = parts.rect(button);
        draw_button(frame, p, rect, bar, can_step && hovered(button), false);

        if button == SearchButton::ReplaceOne {
            icons::replace_one(frame, center(rect), step, bar);
        } else {
            icons::replace_all(frame, center(rect), step, bar);
        }
    }

    caret
}
