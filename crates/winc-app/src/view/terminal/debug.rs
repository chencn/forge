//! 调试面板的绘制：工具栏，调用栈、变量和输出三个列表。可以点击的位置记入 `Hits::debug`。

use std::f32::consts::FRAC_PI_2;

use winc_pty::width::cells;

use super::*;
use crate::app::debug::{CONSOLE_PAD, DebugHit, PANE_PAD as PAD, PANE_TITLE, Row, State, Step};
use crate::app::{MenuButton, ScrollArea};
use crate::view::workspace::panel::over;
use crate::view::workspace::sidebar::NAME_FADE;
use winc_layout::DebugPane;
use winc_theme::{RADIUS_ROW, TREE_INDENT, TREE_ROW};

/// 上一次停下时的内容的不透明度。
const STALE: f32 = 0.5;
/// 配置选择按钮的宽度（逻辑像素），不随配置名变化。
const CHOOSE_WIDTH: f32 = 140.0;
/// 配置选择按钮中文字两侧的宽度（逻辑像素）：左边距 8、下拉箭头及其边距 20。
const CHOOSE_CHROME: f32 = 28.0;
/// 变量的值最多绘制的字符数，更长的只绘制开头。
const VALUE_CHARS: usize = 1000;
/// 工具栏分组分隔线的高度（逻辑像素）。
const GROUP_RULE: f32 = 14.0;
/// 状态胶囊的高度与圆点直径（逻辑像素）。
const STATUS_HEIGHT: f32 = 20.0;
pub(in crate::view) const STATUS_DOT: f32 = 6.0;
/// 状态胶囊两端的留白，以及圆点与文字的间距（逻辑像素）。
pub(in crate::view) const STATUS_PAD: f32 = 7.0;
pub(in crate::view) const STATUS_GAP: f32 = 5.0;
/// 状态胶囊中文字以外的宽度（逻辑像素），左右留白相同。
pub(in crate::view) const STATUS_CHROME: f32 = 2.0 * STATUS_PAD + STATUS_DOT + STATUS_GAP;

type DebugHits = Vec<(Rect, DebugHit)>;

/// 调试状态胶囊的文案与配色（圆点色、底色、文字色），供调试工具栏与底部状态栏共用。
pub(in crate::view) fn status_badge(
    app: &App,
    include_reason: bool,
) -> Option<(String, Color, Color, Color)> {
    let p = &*app.palette;
    let state = app.debug.state();
    if state.is_none() && !app.debug_building() {
        return None;
    }
    Some(match state {
        None | Some(State::Starting) => (
            t!("debug-starting").to_owned(),
            p.accent,
            p.hover.alpha(p.hover.a * 0.7),
            p.text_muted,
        ),
        Some(State::Running) => (
            t!("debug-running").to_owned(),
            p.git_added,
            p.git_added.alpha(p.git_added.a * 0.12),
            p.text_muted,
        ),
        Some(State::Ending) => (
            t!("debug-ending").to_owned(),
            p.text_dim,
            p.hover.alpha(p.hover.a * 0.7),
            p.text_muted,
        ),
        Some(State::Stopped { text: Some(reason) }) if include_reason => (
            t!("debug-paused-reason", reason = reason.as_str()),
            p.warning,
            p.warning.alpha(p.warning.a * 0.16),
            p.warning,
        ),
        Some(State::Stopped { .. }) => (
            t!("debug-paused").to_owned(),
            p.warning,
            p.warning.alpha(p.warning.a * 0.14),
            p.warning,
        ),
    })
}

/// 绘制整个面板。
pub(super) fn draw(app: &mut App, frame: &mut Frame<'_>) {
    let parts = app.debug_parts();
    let mut hits = Vec::new();
    // 分隔条命中区域优先登记，避免被列表行或标题行吞掉拖动事件。
    for (index, splitter) in parts.splitters.into_iter().enumerate() {
        if let Some(rect) = splitter {
            hits.push((rect, DebugHit::Splitter(index)));
        }
    }
    frame.within(parts.body, |frame| {
        draw_toolbar(app, frame, parts.toolbar, &mut hits);
        let p = &*app.palette;
        frame.rect(
            Rect::new(
                parts.toolbar.x,
                parts.toolbar.bottom() - 1.0,
                parts.toolbar.w,
                1.0,
            ),
            p.separator,
        );
        let frame_count = app
            .debug_rows()
            .into_iter()
            .filter(|row| matches!(row, Row::Frame(_)))
            .count();
        for pane in DebugPane::ALL {
            let index = pane as usize;
            let area = parts.panes[index];
            let p = &*app.palette;
            let collapsed = app.debug_pane_collapsed(pane);
            if index > 0 {
                let splitter = index - 1;
                let active_split = app.pointer.hover == Hover::Debug(DebugHit::Splitter(splitter))
                    || app.debug_splitter_dragging(splitter);
                let line_color = if active_split { p.accent } else { p.separator };
                let thickness = if active_split { 2.0 } else { 1.0 };
                if parts.wide {
                    frame.rect(Rect::new(area.x, area.y, thickness, area.h), line_color);
                } else {
                    frame.rect(Rect::new(area.x, area.y, area.w, thickness), line_color);
                }
            }
            let header = Rect::new(area.x, area.y, area.w, PANE_TITLE);
            let header_hovered =
                !parts.wide && app.pointer.hover == Hover::Debug(DebugHit::PaneHeader(pane));
            if header_hovered {
                let shade = Rect::new(
                    header.x + 4.0,
                    header.y + 2.0,
                    (header.w - 8.0).max(0.0),
                    header.h - 4.0,
                );
                frame.rect_clipped(shade, RADIUS_ROW, p.hover, header);
            }
            let title_x = if parts.wide {
                area.x + PAD
            } else {
                let turn = if collapsed { 0.0 } else { FRAC_PI_2 };
                let at = (area.x + PAD + 3.0, header.y + header.h / 2.0);
                icons::chevron_turned(frame, at, 6.0, turn, p.text_dim, header);
                area.x + PAD + 14.0
            };
            let title_w = (area.right() - PAD - title_x).max(0.0);
            let title = Rect::new(title_x, area.y, title_w, PANE_TITLE);
            let name = match pane {
                DebugPane::Stack => t!("debug-call-stack"),
                DebugPane::Variables => t!("debug-variables"),
                DebugPane::Console => t!("debug-output"),
            };
            let title_color = if header_hovered { p.text } else { p.text_muted };
            let title_end = ui_text_small(frame, app, title.x, title, name, title_color, title);
            if pane == DebugPane::Stack && frame_count > 0 {
                let count = frame_count.to_string();
                ui_text_small(
                    frame,
                    app,
                    title_end + 6.0,
                    title,
                    &count,
                    p.text_dim,
                    title,
                );
            }
            if pane == DebugPane::Console && !app.debug.console().is_empty() {
                let top = area.y + (PANE_TITLE - BUTTON_SMALL) / 2.0;
                let copy = Rect::new(
                    area.right() - PAD - BUTTON_SMALL,
                    top,
                    BUTTON_SMALL,
                    BUTTON_SMALL,
                );
                let clear = Rect::new(
                    copy.x - BUTTON_GAP - BUTTON_SMALL,
                    top,
                    BUTTON_SMALL,
                    BUTTON_SMALL,
                );
                let hovered_clear = app.pointer.hover == Hover::Debug(DebugHit::ClearOutput);
                draw_button(frame, p, clear, header, hovered_clear, false);
                let clear_ink = if hovered_clear { p.text } else { p.text_muted };
                icons::clear_results(frame, center(clear), clear_ink, header);
                hits.push((clear, DebugHit::ClearOutput));

                let hovered_copy = app.pointer.hover == Hover::Debug(DebugHit::CopyOutput);
                draw_button(frame, p, copy, header, hovered_copy, false);
                let copy_ink = if hovered_copy { p.text } else { p.text_muted };
                icons::copy(frame, center(copy), copy_ink, header);
                hits.push((copy, DebugHit::CopyOutput));
            }
            if !parts.wide {
                hits.push((header, DebugHit::PaneHeader(pane)));
            }
            if collapsed {
                continue;
            }
            frame.rect(
                Rect::new(
                    area.x + PAD,
                    header.bottom() - 1.0,
                    (area.w - 2.0 * PAD).max(0.0),
                    1.0,
                ),
                p.separator.alpha(p.separator.a * 0.5),
            );
            let list = parts.list(pane);
            let stale = app.debug_stale(pane);
            frame.with_opacity(if stale { STALE } else { 1.0 }, |frame| {
                frame.within(list, |frame| match pane {
                    DebugPane::Stack => draw_stack(app, frame, list, &mut hits),
                    DebugPane::Variables => draw_variables(app, frame, list, &mut hits),
                    DebugPane::Console => draw_console(app, frame, list),
                });
            });
            let (scroll, content) = (app.debug_scroll(pane), app.debug_content(pane));
            let scroll_area = match pane {
                DebugPane::Stack => ScrollArea::DebugStack,
                DebugPane::Variables => ScrollArea::DebugVariables,
                DebugPane::Console => ScrollArea::DebugConsole,
            };
            draw_scrollbar(app, frame, scroll_area, 0, list, scroll, content);
        }
    });
    app.hits.debug = hits;
}

/// 绘制工具栏：左端是分组后的调试控制按钮，右端是配置选择按钮，状态胶囊在它左边。
fn draw_toolbar(app: &App, frame: &mut Frame<'_>, bar: Rect, hits: &mut DebugHits) {
    let p = &*app.palette;
    let hovered = |hit| app.pointer.hover == Hover::Debug(hit);
    let y = bar.y + (bar.h - BUTTON) / 2.0;

    let selected_name = app.debug_name();
    let label = selected_name.as_deref().unwrap_or(t!("debug-no-selection"));
    // 面板较窄时只保留下拉箭头，确保所有调试按钮留在工具栏中。
    let controls_width = 6.0 * BUTTON + 3.0 * BUTTON_GAP + 2.0 * 13.0;
    let named = bar.w - PAD - 12.0 - controls_width >= CHOOSE_WIDTH;
    let choose_w = if named { CHOOSE_WIDTH } else { BUTTON };
    let choose = Rect::new(bar.right() - PAD - choose_w, y, choose_w, BUTTON);
    let open = app.overlays.menu_button == Some(MenuButton::DebugConfigs);
    let choose_hover = hovered(DebugHit::Choose);
    let mut background = p.editor_bg;
    if open || choose_hover {
        draw_button(frame, p, choose, bar, choose_hover, open);
        if open {
            background = over(background, p.selected_inactive);
        }
        if choose_hover {
            background = over(background, p.hover);
        }
    } else {
        let inner = choose.inset(1.0, 1.0);
        let radius = (RADIUS_ROW - 1.0).max(0.0);
        let tint = p.hover.alpha(p.hover.a * 0.45);
        frame.rect_clipped(choose, RADIUS_ROW, p.separator, bar);
        frame.rect_clipped(inner, radius, p.editor_bg, bar);
        frame.rect_clipped(inner, radius, tint, bar);
        background = over(background, tint);
    }
    if named {
        let text_color = if selected_name.is_some() {
            p.text
        } else {
            p.text_muted
        };
        let width = CHOOSE_WIDTH - CHOOSE_CHROME;
        let clip = Rect::new(choose.x + 8.0, choose.y + 1.0, width, choose.h - 2.0);
        ui_text(frame, app, clip.x, choose, label, text_color, clip);
        if frame.measure(Font::ui(app.fonts.ui), label) > width {
            let edge = Rect::new(clip.right() - NAME_FADE, clip.y, NAME_FADE, clip.h);
            fade(app, frame, edge, background, false);
        }
    }
    let arrow_x = if named {
        choose.right() - 11.0
    } else {
        choose.x + BUTTON / 2.0
    };
    let arrow_color = if open || choose_hover {
        p.text
    } else {
        p.text_muted
    };
    icons::chevron(
        frame,
        (arrow_x, choose.y + BUTTON / 2.0),
        8.0,
        icons::Direction::Down,
        arrow_color,
        bar,
    );
    hits.push((choose, DebugHit::Choose));

    let state = app.debug.state();
    let stopped = app.debug_stopped();
    let active = state.is_some();
    let running = active && !stopped;
    let building = app.debug_building();
    let first = if running {
        DebugHit::Pause
    } else {
        DebugHit::Start
    };
    let start_enabled = match first {
        DebugHit::Pause => matches!(state, Some(State::Running)),
        _ => !building && !matches!(state, Some(State::Starting | State::Ending)),
    };
    let groups: [&[(DebugHit, bool)]; 3] = [
        &[(first, start_enabled)],
        &[
            (DebugHit::Step(Step::Over), stopped),
            (DebugHit::Step(Step::Into), stopped),
            (DebugHit::Step(Step::Out), stopped),
        ],
        &[
            (
                DebugHit::Restart,
                active && !building && !matches!(state, Some(State::Ending)),
            ),
            (DebugHit::Stop, active || building || app.debug_waiting()),
        ],
    ];
    let mut x = bar.x + 8.0;
    for (group_index, group) in groups.into_iter().enumerate() {
        if group_index > 0 {
            x += 4.0;
            let rule_y = bar.y + (bar.h - GROUP_RULE) / 2.0;
            frame.rect(Rect::new(x, rule_y, 1.0, GROUP_RULE), p.separator);
            x += 6.0;
        }
        for &(hit, enabled) in group {
            let button = Rect::new(x, y, BUTTON, BUTTON);
            x += BUTTON + BUTTON_GAP;
            let is_hovered = hovered(hit);
            if enabled {
                draw_button(frame, p, button, bar, is_hovered, false);
                hits.push((button, hit));
            }
            let color = match hit {
                _ if !enabled => p.text_dim.alpha(p.text_dim.a * 0.45),
                DebugHit::Start => p.git_added,
                DebugHit::Pause => p.warning,
                DebugHit::Stop => p.error,
                _ if is_hovered => p.text,
                _ => p.text_muted,
            };
            let at = center(button);
            match hit {
                DebugHit::Start => icons::play(frame, at, color, bar),
                DebugHit::Pause => icons::pause(frame, at, color, bar),
                DebugHit::Step(Step::Over) => icons::step_over(frame, at, color, bar),
                DebugHit::Step(Step::Into) => icons::step_into(frame, at, color, bar),
                DebugHit::Step(Step::Out) => icons::step_out(frame, at, color, bar),
                DebugHit::Restart => icons::refresh(frame, at, color, bar),
                _ => icons::stop(frame, at, color, bar),
            }
        }
    }

    let Some((text, dot, tint, text_color)) = status_badge(app, true) else {
        return;
    };
    let available = choose.x - 8.0 - x - 6.0;
    if available < 42.0 {
        return;
    }
    let text_max = (available - STATUS_CHROME).max(0.0);
    let clipped = ellipsize(frame, &text, app.fonts.ui_small, text_max);
    let text_w = frame.measure(Font::ui(app.fonts.ui_small), &clipped);
    let pill_w = (text_w + STATUS_CHROME).min(available);
    let pill = Rect::new(
        choose.x - 8.0 - pill_w,
        bar.y + (bar.h - STATUS_HEIGHT) / 2.0,
        pill_w,
        STATUS_HEIGHT,
    );
    frame.rect_clipped(pill, STATUS_HEIGHT / 2.0, tint, bar);
    let dot_rect = Rect::new(
        pill.x + STATUS_PAD,
        pill.y + (pill.h - STATUS_DOT) / 2.0,
        STATUS_DOT,
        STATUS_DOT,
    );
    frame.rect_clipped(dot_rect, STATUS_DOT / 2.0, dot, bar);
    ui_text_small(
        frame,
        app,
        dot_rect.right() + STATUS_GAP,
        pill,
        &clipped,
        text_color,
        pill,
    );
}

/// 返回滚动到 `scroll` 时列表 `list` 中可见的行号和第一行的位置，每行高 `height`。
pub(super) fn visible(
    list: Rect,
    scroll: f32,
    height: f32,
    count: usize,
) -> (std::ops::Range<usize>, f32) {
    let first = ((scroll / height).floor().max(0.0) as usize).min(count);
    let shown = (list.h / height).ceil() as usize + 1;
    let y = list.y + first as f32 * height - scroll;
    (first..(first + shown).min(count), y)
}

/// 绘制一行的底色，返回可以点击的区域。
pub(super) fn draw_row_bg(
    p: &Palette,
    frame: &mut Frame<'_>,
    row: Rect,
    selected: bool,
    hovered: bool,
) -> Rect {
    let pill = Rect::new(
        row.x + 4.0,
        row.y + 1.0,
        (row.w - 8.0).max(0.0),
        row.h - 2.0,
    );
    if let Some(color) = row_color(p, selected, false, hovered) {
        frame.rounded(pill, RADIUS_ROW, color);
    }
    pill
}

/// 按命中项 `hit` 的悬停状态绘制一行的底色，返回可以点击的区域。
fn draw_row(app: &App, frame: &mut Frame<'_>, row: Rect, hit: DebugHit, selected: bool) -> Rect {
    let hovered = app.pointer.hover == Hover::Debug(hit);
    draw_row_bg(&app.palette, frame, row, selected, hovered)
}

/// 绘制一行左侧的树形缩进参考线，与文件树和大纲保持一致。
fn draw_indent_guides(
    frame: &mut Frame<'_>,
    list: Rect,
    row: Rect,
    base_x: f32,
    levels: usize,
    color: Color,
) {
    let guide = color.alpha(color.a * 0.55);
    for level in 0..levels {
        let gx = base_x + level as f32 * TREE_INDENT + 4.0;
        frame.rect_clipped(Rect::new(gx, row.y, 1.0, row.h), 0.0, guide, list);
    }
}

/// 绘制调用栈：函数名，右边是等宽字体的文件名和行号。
fn draw_stack(app: &App, frame: &mut Frame<'_>, list: Rect, hits: &mut DebugHits) {
    let p = &*app.palette;
    let rows = app.debug_rows();
    if rows.is_empty() {
        draw_empty_state(app, frame, (list, list), t!("debug-empty-stack"), None);
        return;
    }
    let scroll = drawn_scroll(app.debug_scroll(DebugPane::Stack));
    let (range, mut y) = visible(list, scroll, TREE_ROW, rows.len());
    let has_sessions = matches!(rows.first(), Some(Row::Session(_)));
    let has_threads = rows.iter().any(|row| matches!(row, Row::Thread(_)));
    let step = |found: bool| if found { TREE_INDENT } else { 0.0 };
    let thread_x = PAD + step(has_sessions);
    let frame_x = thread_x + step(has_threads);
    let frame_guides = usize::from(has_sessions) + usize::from(has_threads);
    for &row in &rows[range] {
        let rect = Rect::new(list.x, y, list.w, TREE_ROW);
        y += TREE_ROW;
        match row {
            Row::Session(index) | Row::Thread(index) => {
                let (found, hit, left, guides) = match row {
                    Row::Session(_) => (app.debug_session(index), DebugHit::Session(index), PAD, 0),
                    _ => (
                        app.debug_thread(index),
                        DebugHit::Thread(index),
                        thread_x,
                        usize::from(has_sessions),
                    ),
                };
                let Some((name, selected)) = found else {
                    continue;
                };
                let pill = draw_row(app, frame, rect, hit, false);
                draw_indent_guides(frame, list, rect, list.x + PAD, guides, p.separator);
                let turn = if selected { FRAC_PI_2 } else { 0.0 };
                let at = (rect.x + left + 4.0, rect.y + TREE_ROW / 2.0);
                icons::chevron_turned(frame, at, 6.0, turn, p.text_dim, list);
                let x = rect.x + left + 14.0;
                let mut right = list.right() - PAD;
                if let Row::Session(index) = row
                    && app.debug_session_stopped(index)
                {
                    let (text, size) = (t!("debug-paused"), app.fonts.ui_small);
                    let tw = frame.measure(Font::ui(size), text);
                    let badge_w = tw + 10.0;
                    let badge_h = 16.0;
                    let badge = Rect::new(
                        right - badge_w,
                        rect.y + (rect.h - badge_h) / 2.0,
                        badge_w,
                        badge_h,
                    );
                    frame.rect_clipped(
                        badge,
                        badge_h / 2.0,
                        p.warning.alpha(p.warning.a * 0.14),
                        list,
                    );
                    ui_text_small(frame, app, badge.x + 5.0, badge, text, p.warning, list);
                    right = badge.x - 8.0;
                }
                let name = ellipsize(frame, name, app.fonts.ui, (right - x).max(0.0));
                ui_text(frame, app, x, rect, &name, p.text_muted, list);
                hits.push((pill.intersect(list), hit));
            }
            Row::Frame(index) => {
                let Some((found, selected)) = app.debug_frame(index) else {
                    continue;
                };
                let hit = DebugHit::Frame(index);
                let pill = draw_row(app, frame, rect, hit, selected);
                draw_indent_guides(frame, list, rect, list.x + PAD, frame_guides, p.separator);
                if selected {
                    let bar_color = if index == 0 { p.warning } else { p.accent };
                    let indicator =
                        Rect::new(pill.x + 2.0, pill.y + 4.0, 2.0, (pill.h - 8.0).max(0.0));
                    frame.rect_clipped(indicator, 1.0, bar_color, list);
                }
                let x = rect.x + frame_x;
                let mut right = list.right() - PAD;
                if let Some(path) = &found.path {
                    let file = path.rsplit(['/', '\\']).next().unwrap_or_default();
                    let place = format!("{file}:{}", found.line + 1);
                    let size = app.fonts.ui_small;
                    let place = ellipsize_font(frame, &place, Font::mono(size), (right - x) / 2.0);
                    let place_w = frame.measure(Font::mono(size), &place);
                    right -= place_w;
                    let scale = size / app.fonts.ui;
                    let baseline = baseline_in(
                        rect,
                        app.metrics.ui.ascent * scale,
                        app.metrics.ui.descent * scale,
                    );
                    frame.text(
                        Font::mono(size),
                        (right, baseline),
                        &place,
                        p.text_muted,
                        list,
                    );
                    right -= 8.0;
                }
                let name = ellipsize(frame, &found.name, app.fonts.ui, (right - x).max(0.0));
                let color = if found.path.is_some() {
                    p.text
                } else {
                    p.text_dim
                };
                ui_text(frame, app, x, rect, &name, color, list);
                hits.push((pill.intersect(list), hit));
            }
        }
    }
}

/// 按值的字面形态选择语义颜色：字符串、布尔/空值、数字各用对应语法色，其余用正文色。
fn value_color(p: &Palette, value: &str) -> Color {
    let trimmed = value.trim();
    if trimmed.len() >= 2
        && ((trimmed.starts_with('"') && trimmed.ends_with('"'))
            || (trimmed.starts_with('\'') && trimmed.ends_with('\''))
            || (trimmed.starts_with('`') && trimmed.ends_with('`')))
    {
        return p.syntax_string;
    }
    if matches!(
        trimmed,
        "true" | "false" | "True" | "False" | "None" | "null" | "nil" | "undefined" | "NaN"
    ) {
        return p.syntax_keyword;
    }
    if !trimmed.is_empty()
        && (trimmed.parse::<f64>().is_ok()
            || trimmed
                .strip_prefix("0x")
                .or_else(|| trimmed.strip_prefix("0X"))
                .is_some_and(|hex| !hex.is_empty() && hex.bytes().all(|b| b.is_ascii_hexdigit())))
    {
        return p.syntax_number;
    }
    p.text
}

/// 按指定字体把 `text` 裁短到不超过 `max_w` 逻辑像素，超出时末尾加省略号。
fn ellipsize_font(frame: &mut Frame<'_>, text: &str, font: Font, max_w: f32) -> String {
    if max_w <= 0.0 || text.is_empty() {
        return String::new();
    }
    if frame.measure(font, text) <= max_w {
        return text.to_owned();
    }
    let ellipsis_w = frame.measure(font, "…");
    if ellipsis_w >= max_w {
        return String::new();
    }
    let limit = max_w - ellipsis_w;
    let mut end = 0;
    for (at, ch) in text.char_indices() {
        let next = at + ch.len_utf8();
        if frame.measure(font, &text[..next]) > limit {
            break;
        }
        end = next;
    }
    format!("{}…", &text[..end])
}

/// 绘制变量树：分组、变量名和等宽语义着色的值。
fn draw_variables(app: &App, frame: &mut Frame<'_>, list: Rect, hits: &mut DebugHits) {
    let p = &*app.palette;
    let nodes = app.debug_nodes();
    if nodes.is_empty() {
        draw_empty_state(app, frame, (list, list), t!("debug-empty-variables"), None);
        return;
    }
    let scroll = drawn_scroll(app.debug_scroll(DebugPane::Variables));
    let (range, mut y) = visible(list, scroll, TREE_ROW, nodes.len());
    let value_font = Font::mono(app.fonts.ui);
    for index in range {
        let node = &nodes[index];
        let rect = Rect::new(list.x, y, list.w, TREE_ROW);
        y += TREE_ROW;
        let hit = DebugHit::Variable(index);
        let x = rect.x + PAD + node.depth as f32 * TREE_INDENT;
        let label_x = x + 14.0;
        if node.more {
            draw_indent_guides(frame, list, rect, list.x + PAD, node.depth, p.separator);
            ui_text_small(
                frame,
                app,
                label_x,
                rect,
                t!("debug-more"),
                p.text_dim,
                list,
            );
            continue;
        }
        let copy_hit = DebugHit::CopyVariable(index);
        let row_hovered =
            app.pointer.hover == Hover::Debug(hit) || app.pointer.hover == Hover::Debug(copy_hit);
        let pill = draw_row_bg(p, frame, rect, false, row_hovered);
        draw_indent_guides(frame, list, rect, list.x + PAD, node.depth, p.separator);
        if node.reference > 0 {
            let turn = if node.open { FRAC_PI_2 } else { 0.0 };
            let at = (x + 4.0, rect.y + TREE_ROW / 2.0);
            icons::chevron_turned(frame, at, 6.0, turn, p.text_dim, list);
        }
        let mut right = list.right() - PAD;
        if node.depth > 0 && row_hovered && !node.value.is_empty() && pill.w > BUTTON_SMALL + 24.0 {
            let copy_rect = Rect::new(
                pill.right() - BUTTON_SMALL - 2.0,
                rect.y + (rect.h - BUTTON_SMALL) / 2.0,
                BUTTON_SMALL,
                BUTTON_SMALL,
            );
            let copy_hovered = app.pointer.hover == Hover::Debug(copy_hit);
            draw_button(frame, p, copy_rect, list, copy_hovered, false);
            let copy_ink = if copy_hovered { p.text } else { p.text_muted };
            icons::copy(frame, center(copy_rect), copy_ink, list);
            hits.push((copy_rect.intersect(list), copy_hit));
            right = copy_rect.x - 6.0;
        }
        hits.push((pill.intersect(list), hit));
        let room = (right - label_x).max(0.0);
        if node.depth == 0 {
            let name = ellipsize(frame, &node.name, app.fonts.ui_small, room);
            ui_text_small(frame, app, label_x, rect, &name, p.text_muted, list);
            continue;
        }
        let name = ellipsize(frame, &node.name, app.fonts.ui, room * 0.45);
        let end = ui_text(frame, app, label_x, rect, &name, p.syntax_property, list);
        let eq_end = ui_text(frame, app, end, rect, " = ", p.text_dim, list);
        let line = node.value.lines().next().unwrap_or_default();
        let cut = line.char_indices().nth(VALUE_CHARS);
        let line = &line[..cut.map_or(line.len(), |(at, _)| at)];
        let value = ellipsize_font(frame, line, value_font, (right - eq_end).max(0.0));
        let baseline = baseline_in(rect, app.metrics.ui.ascent, app.metrics.ui.descent);
        frame.text(
            value_font,
            (eq_end, baseline),
            &value,
            value_color(p, line),
            list,
        );
    }
}

/// 绘制输出的各行，放不下的行折成多行显示。
fn draw_console(app: &App, frame: &mut Frame<'_>, list: Rect) {
    let p = &*app.palette;
    if app.debug.console().is_empty() {
        if let Some(tab) = app.debug_terminal() {
            let text = t!("debug-output-terminal", tab = tab);
            draw_empty_state(app, frame, (list, list), &text, None);
        } else {
            draw_empty_state(app, frame, (list, list), t!("debug-empty-output"), None);
        }
        return;
    }
    let (columns, height) = (app.console_columns(), app.console_row());
    let font = Font::mono(app.fonts.code);
    let mut y = list.y + CONSOLE_PAD - drawn_scroll(app.debug_scroll(DebugPane::Console));
    for line in app.debug.console() {
        let next = y + line.rows(columns) as f32 * height;
        if y >= list.bottom() {
            break;
        }
        if next > list.y {
            let color = if line.error { p.error } else { p.text };
            let (mut start, mut column, mut row) = (0, 0, 0);
            let mut draw = |text: &str, row: usize| {
                let top = y + row as f32 * height;
                let rect = Rect::new(list.x, top, list.w, height);
                let baseline = baseline_in(rect, app.metrics.mono.ascent, app.metrics.mono.descent);
                frame.text(font, (list.x + PAD, baseline), text, color, list);
            };
            for ((at, _), (_, width)) in line.text.char_indices().zip(cells(&line.text)) {
                // 不占格的字符与前一个字同在一行。
                if width > 0 && column / columns > row {
                    draw(&line.text[start..at], row);
                    (start, row) = (at, column / columns);
                }
                column += width;
            }
            draw(&line.text[start..], row);
        }
        y = next;
    }
}
