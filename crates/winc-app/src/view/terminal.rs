//! 终端面板的绘制：标签栏、网格（看回滚时显示的是回滚缓冲中的行）、选区和查找的匹配、光标、输入法组
//! 字、查找条；有 shell 集成时还有命令块：色带、时长和退出码、折起的输出、吸顶的命令行。
//!
//! 网格按终端字体等宽排版（每格宽 `app.metrics.terminal_cell`、每行高 `terminal_line_height`，字形
//! 缓存与编辑区共用）：一行先画所有样式段的底色，再画选区和查找的底色，最后画字和下划线，宽字符不会
//! 被后一段的底色遮住；对比度不够时按 `terminal.minimumContrast` 调整文字的颜色，以颜色拼接图形的字
//! 符（制表符、方块元素、Powerline 分隔符）除外。

mod box_drawing;
mod debug;
mod problems;

pub(in crate::view) use debug::{STATUS_CHROME, STATUS_DOT, STATUS_GAP, STATUS_PAD};
mod grid;
mod list;
mod powerline;
mod tabs;

/// 返回底部状态栏使用的调试状态胶囊（不含异常原因后缀）。
pub(in crate::view) fn debug_status_badge(app: &App) -> Option<(String, Color, Color, Color)> {
    debug::status_badge(app, false)
}

use grid::*;

use cpui_render::{Color, Font, Frame, Rect};
use winc_i18n::t;
use winc_pty::protocol::{Attrs, Block, Color as TermColor, Line, Modes, Style, Underline};
use winc_pty::width::cells;

use super::*;
use crate::app::Focus;
use crate::app::MARK_W;
use crate::app::terminal::strip::{TAB_GAP, TAB_STANDARD};
use crate::app::terminal::{
    BAND_X, BlockHit, Dock, FIND_OPTIONS_MIN, FindPart, HEADER, HeaderHit, RUN_TOOLBAR_H, TabEnd,
    TermTab, ViewRow, format_duration, header_height, tab_inset,
};
use crate::theme::{BUTTON, BUTTON_GAP, BUTTON_SMALL, RADIUS_TAB, TOGGLE_W, readable};

/// 标签栏上一个标签的高度（逻辑像素），与编辑区的标签相同。
const TAB_H: f32 = 22.0;
/// 标签左内边距（逻辑像素），与编辑区标签相同。
pub(super) const TAB_PAD_X: f32 = 10.0;
/// 状态点的直径（逻辑像素），与编辑区标签的未保存圆点相同。
const TAB_DOT: f32 = 6.0;
/// 终端标签文字离左沿的距离（逻辑像素）：左内边距 8px；有状态点时再让出圆点。
pub(super) const TAB_TEXT_X: f32 = 8.0;
/// 状态点占的水平位置（直径 6 + 左侧 10 + 与文字间隔 4）。
pub(super) fn tab_text_x(tab: &TermTab) -> f32 {
    if tab.run.is_some() {
        // 运行会话页签：左 8 + 13 图标 + 6 间隔；运行/失败时再多一颗 7px 状态点和 6 间隔。
        if run_tab_has_dot(tab) { 40.0 } else { 27.0 }
    } else if tab.pane_count() > 1 {
        // 上游拆分指示条居中于左内边距后约 14px、最宽约 12.5px，文字从 22px 起不与之重叠。
        22.0
    } else if tab.group_mark().is_some() {
        20.0
    } else {
        TAB_TEXT_X
    }
}

/// 运行会话页签是否画状态点：Forge 只在运行中（绿）和失败（红）时显示，完成/停止不画。
pub(super) fn run_tab_has_dot(tab: &TermTab) -> bool {
    matches!(
        tab.group_mark(),
        Some(crate::app::terminal::TabMark::Busy | crate::app::terminal::TabMark::Failed)
    )
}
/// 名字宽 `text`、文字左起 `text_x`（逻辑像素）的标签需要的宽度：名字向上取整，使标签宽度
/// 和名字可用的宽度都是整数逻辑像素，小数缩放下名字也不会因为舍入少一点点而被省略。
pub(super) fn tab_width(text: f32, text_x: f32) -> f32 {
    text.ceil() + text_x + workspace::top_bar::TAB_TAIL
}
/// 最右端的按钮离面板右边的距离（逻辑像素），与编辑区标签栏相同。
const BUTTONS_END: f32 = 8.0;
/// 成功命令色带的不透明度（0–1）：大多数命令都成功，满色的长条会比失败的红色更显眼。
///
/// 取自调参：对照深色和浅色主题，长输出旁的色带可辨认且不抢正文。鼠标悬停时恢复满色。
const SUCCESS_BAND_ALPHA: f32 = 0.45;
/// 「重新启动」按钮上回车图标占的宽度，含与文字的间距（逻辑像素）。
const RESTART_ICON: f32 = icons::RETURN_KEY_WIDTH + 5.0;
/// 显示命令时长的下限（毫秒）：时长保留一位小数（秒），不足该值时会显示为 0.0 s。
const MIN_SHOWN_DURATION: u32 = 50;

/// 绘制终端面板。
///
/// 面板关着时什么也不绘制。
pub(super) fn draw_terminal(app: &mut App, frame: &mut Frame<'_>) {
    if app.run_pane_empty() {
        draw_run_pane_empty(app, frame);
        return;
    }
    draw_panel(app, frame);
    draw_tab_drop(app, frame);
    draw_aux_drop(app, frame);
}

/// 运行工具窗口还没有任何运行输出时的空状态：左上角标题「运行」，
/// 下面一行提示「选一个配置，点运行」）。普通终端标签保留在后台，切回终端时再画出来。
fn draw_run_pane_empty(app: &mut App, frame: &mut Frame<'_>) {
    app.hits.terminal.clear();
    for hits in &mut app.hits.terminal_groups {
        hits.clear();
    }
    let p = std::sync::Arc::clone(&app.palette);
    let area = app.layout.terminal;
    if area.w <= 0.0 || area.h <= 0.0 {
        return;
    }
    frame.rect_clipped(area, RADIUS_ISLAND, p.editor_bg, area);
    let header = Rect::new(area.x + 12.0, area.y, (area.w - 12.0).max(0.0), 32.0);
    let title = t!("run-pane-title");
    label(
        frame,
        app,
        11.0,
        (area.x + 12.0, header),
        title,
        p.text_muted,
        area,
    );
    let mut hits = Vec::new();
    // 标题栏右侧和 Git/终端一致：第一个按钮把面板作为编辑器页签显示，第二个收起面板。
    let by = area.y + (32.0 - 24.0) / 2.0;
    let hide = Rect::new(area.x + area.w - 8.0 - 24.0, by, 24.0, 24.0);
    let editor = Rect::new(hide.x - 4.0 - 24.0, by, 24.0, 24.0);
    let secondary = forge_secondary(&p);
    // 运行工具窗口页签与底部运行窗口一致：始终可以把整个窗口作为页签显示（即使还没有会话）。
    let ed_hover = app.pointer.hover == Hover::TerminalHeader(HeaderHit::Editor);
    if ed_hover {
        frame.rect_clipped(editor, RADIUS_ROW, p.hover, area);
    }
    let ed_color = if ed_hover { p.text } else { secondary };
    // Forge 底部面板右侧按钮：底部停靠时是 `Maximize2`（15），工具栏/移出时是 `PanelBottom`（15）。
    icons::forge::maximize_2(frame, center(editor), 15.0, ed_color, area);
    hits.push((editor, HeaderHit::Editor));
    let hide_hover = app.pointer.hover == Hover::TerminalHeader(HeaderHit::Hide);
    if hide_hover {
        frame.rect_clipped(hide, RADIUS_ROW, p.hover, area);
    }
    icons::forge::minus(
        frame,
        center(hide),
        15.0,
        if hide_hover { p.text } else { secondary },
        area,
    );
    hits.push((hide, HeaderHit::Hide));
    // 空状态同样保留运行窗口第二行动作条（按钮全部禁用）。
    let header_rect = Rect::new(area.x, area.y, area.w, 32.0);
    draw_run_toolbar(app, frame, area, header_rect, &mut hits);
    draw_run_hint(app, frame, area, area);
    app.hits.terminal = hits;
}

/// 运行工具窗口的空状态提示（底部停靠和编辑区页签共用）：位于标题行和动作条下方。
fn draw_run_hint(app: &App, frame: &mut Frame<'_>, card: Rect, clip: Rect) {
    let p = &*app.palette;
    let hint = t!("run-pane-hint");
    ui_text(
        frame,
        app,
        card.x + 12.0,
        Rect::new(
            card.x,
            card.y + 32.0 + RUN_TOOLBAR_H + 10.0,
            (card.w - 24.0).max(0.0),
            22.0,
        ),
        &hint,
        p.text_muted,
        clip,
    );
}

/// 拖出的辅助标签：标出松开后放进的辅助栏（收着时是编辑区靠那一侧的一条）或侧栏，一张写着
/// 标签名的卡片跟着鼠标，与拖动终端标签相同。
fn draw_aux_drop(app: &App, frame: &mut Frame<'_>) {
    let Some(tab) = app.dragged_aux_tab() else {
        return;
    };
    let p = &*app.palette;
    let (x, y) = app.mouse();
    if let Some((_, area)) = app.aux_drop_at(tab, x, y) {
        let area = area.inset(6.0, 6.0);
        frame.rect_clipped(area, RADIUS_ISLAND - 4.0, p.drop_target, area);
    }
    let (card, icon_x, cy) = super::draw_move_card(app, frame, tabs::aux_label(app, tab));
    icons::panel(frame, (icon_x + 6.0, cy), true, p.text_muted, card);
}

/// 拖出标签栏的终端标签：标出松开后放进的栏、插入处的竖线或拆出的那一半（同编辑区拖动标签），
/// 一张写着标签名的卡片跟着鼠标。
fn draw_tab_drop(app: &App, frame: &mut Frame<'_>) {
    use crate::app::terminal::groups::GroupDrop;
    if !app.terminal_tab_dragged_out() {
        return;
    }
    let p = &*app.palette;
    match app.terminal_tab_drop() {
        Some((GroupDrop::Into { at: Some(_), .. }, line)) => frame.rect(line, p.accent),
        Some((_, area)) => {
            let area = area.inset(6.0, 6.0);
            frame.rect_clipped(area, RADIUS_ISLAND - 4.0, p.drop_target, area);
        }
        None => {}
    }
    if let Some((drop, area)) = app.terminal_editor_drop() {
        match drop {
            crate::app::workspace::panes::TabDrop::Into { at: Some(_), .. } => {
                frame.rect(area, p.accent);
            }
            _ => {
                let area = area.inset(6.0, 6.0);
                frame.rect_clipped(area, RADIUS_ISLAND - 4.0, p.drop_target, area);
            }
        }
    }
    let tab = (app.dragged_terminal_id())
        .and_then(|id| app.terminal.tabs.iter().find(|tab| tab.id == id));
    let Some(tab) = tab else {
        return;
    };
    let name = super::ellipsize(frame, tab.label(), app.fonts.ui, 240.0);
    // 终端标签只能挪，不能复制：卡片上不注明按住 ⌥ 复制。
    let (card, icon_x, cy) = super::draw_move_card(app, frame, &name);
    icons::terminal(frame, (icon_x + 6.0, cy), p.text_muted, card);
}

/// 临时切换到终端配色执行 `f`，结束后恢复窗口配色。
fn with_terminal_palette<R>(app: &mut App, f: impl FnOnce(&mut App) -> R) -> R {
    let next = app.terminal_palette();
    let saved = std::mem::replace(&mut app.palette, next);
    let out = f(app);
    app.palette = saved;
    out
}

/// 绘制标签栏和内容区，查找条之外的部分。
///
/// 分栏时各栏依次换进来绘制，正在用的一栏最后画，它的按钮留在 `hits.terminal` 里。
fn draw_panel(app: &mut App, frame: &mut Frame<'_>) {
    let term_palette = app.terminal_palette();
    let editor_bg = app.palette.editor_bg;
    for dock in Dock::ALL {
        let card = app.terminal_dock_card(dock);
        if card.w > 0.0 && card.h > 0.0 {
            let target_bg = app
                .shown_aux_tab_in(dock)
                .map_or(term_palette.terminal_bg, |_| editor_bg);
            if let Some(bg) = app.terminal_dock_bg(dock, Some(target_bg)) {
                frame.surface(card, bg);
            }
        } else {
            app.terminal_dock_bg(dock, None);
        }
    }
    // 显示辅助标签的面板只画第一栏的标签栏，下面是标签的内容。
    let aux_groups: Vec<usize> = (Dock::ALL.into_iter())
        .filter(|&dock| app.shown_aux_tab_in(dock).is_some())
        .filter_map(|dock| app.terminal.dock_groups(dock).next())
        .collect();
    let cards = app.terminal_group_cards();
    let focused = app.terminal.group_at;
    let under = app.terminal_group_under_pointer();
    app.hits
        .terminal_groups
        .resize_with(app.terminal.group_count(), Vec::new);
    let groups: Vec<_> = app
        .terminal
        .panel_groups()
        .filter(|&at| {
            let card = cards[at];
            card.h > 0.0
                && card.w > 0.0
                && (aux_groups.contains(&at)
                    || app.shown_aux_tab_in(app.terminal.group_dock(at)).is_none())
        })
        .collect();
    let dock_fade = |app: &App, dock| {
        app.terminal
            .dock(dock)
            .theme_fade
            .map_or(1.0, |(_, _, clock)| clock.progress())
    };
    let previous = std::mem::take(&mut app.hits.terminal);
    for at in groups
        .iter()
        .copied()
        .filter(|&at| at != focused)
        .chain(groups.iter().copied().filter(|&at| at == focused))
    {
        // 悬停只画在鼠标所在的那一栏：各栏的按钮用的是同样的值。
        let hover = app.pointer.hover;
        let elsewhere = matches!(hover, Hover::TerminalHeader(_) | Hover::TerminalSplit(_));
        if elsewhere && under != Some(at) {
            app.pointer.hover = Hover::None;
        }
        let fade = dock_fade(app, app.terminal.group_dock(at));
        app.with_terminal_group(at, |app| {
            frame.with_opacity(fade, |frame| {
                if aux_groups.contains(&at) {
                    app.note_terminal_tabs();
                    let card = app.terminal_dock_card(app.terminal.group_dock(at));
                    draw_header(app, frame, card);
                } else {
                    with_terminal_palette(app, |app| draw_group(app, frame, cards[at]));
                }
            });
            app.hits.terminal_groups[at].clone_from(&app.hits.terminal);
        });
        app.pointer.hover = hover;
    }
    if !groups.contains(&focused) {
        app.hits.terminal = if app.terminal_in_editor() {
            previous
        } else {
            Vec::new()
        };
    }
    for dock in Dock::ALL {
        let Some(tab) = app.shown_aux_tab_in(dock) else {
            continue;
        };
        frame.with_opacity(dock_fade(app, dock), |frame| match tab {
            crate::app::AuxTab::Result(_) => workspace::search_dialog::draw_dock(app, frame),
            crate::app::AuxTab::Outline => workspace::outline::draw_outline(app, frame),
            crate::app::AuxTab::Page(doc) => {
                let area = app.dock_page_area();
                super::plugin_page::draw_panel(app, frame, doc, area);
            }
            crate::app::AuxTab::Debug => debug::draw(app, frame),
            crate::app::AuxTab::Problems => problems::draw(app, frame),
        });
    }
    // 分栏之间的分隔线，悬停或拖动时加深。
    let active = app.active_terminal_group_split();
    for (i, line) in app.terminal_group_dividers().into_iter().enumerate() {
        let color = if active == Some(i) {
            term_palette.accent
        } else {
            term_palette.border
        };
        frame.rect(line, color);
    }
}

/// 在当前编辑器窗格绘制其终端，共用网格、拆分和查找；终端面板的标签栏不绘制。
pub(in crate::view) fn draw_editor_terminal(app: &mut App, frame: &mut Frame<'_>) {
    let Some((id, run_pane)) = app
        .editor
        .active()
        .filter(|doc| doc.terminal)
        .map(|doc| (doc.id, doc.run_pane))
    else {
        return;
    };
    let Some(at) =
        (0..app.terminal.group_count()).find(|&at| app.terminal.editor_at(at) == Some(id))
    else {
        return;
    };
    let focused = app.terminal.group_at == at && !app.panes.drawing_background;
    app.hits
        .terminal_groups
        .resize_with(app.terminal.group_count(), Vec::new);
    let previous = std::mem::take(&mut app.hits.terminal);
    app.hits.terminal = Vec::new();
    app.with_terminal_group(at, |app| {
        with_terminal_palette(app, |app| {
            frame.surface(app.layout.editor, app.palette.editor_bg);
            let card = app.editor_terminal_card(id);
            draw_forge_header(app, frame, card, true, run_pane);
            if !run_pane {
                draw_editor_rename(app, frame);
            }
            if run_pane && app.terminal.tab().is_none() {
                draw_run_hint(app, frame, card, card);
            } else {
                draw_panes(app, frame);
            }
            draw_find(app, frame);
        });
        app.hits.terminal_groups[at].clone_from(&app.hits.terminal);
    });
    if !focused {
        app.hits.terminal = previous;
    }
}

/// 编辑区中的终端标签正在改名时，在标签栏中该标签的位置绘制输入框。
fn draw_editor_rename(app: &mut App, frame: &mut Frame<'_>) {
    let Some(index) = app.editor.active else {
        return;
    };
    let Some(rect) = app
        .hits
        .tabs
        .iter()
        .find(|hit| hit.index == index)
        .map(|hit| hit.tab)
    else {
        return;
    };
    let Some(mut rename) = app.terminal.rename.take() else {
        return;
    };
    let mut hits = Vec::new();
    let clip = rect.intersect(app.tabs.view);
    let caret = draw_terminal_tab(
        app,
        frame,
        app.terminal.active,
        rect,
        clip,
        &mut hits,
        Some(&mut rename),
    );
    app.terminal.rename = Some(rename);
    app.hits.terminal.extend(hits);
    if caret.is_some() {
        app.ime.cursor = caret;
    }
}

/// 绘制正在用的一栏（在 `card`）：标签栏、竖排标签列表和各个终端。
fn draw_group(app: &mut App, frame: &mut Frame<'_>, card: Rect) {
    app.note_terminal_tabs();
    draw_header(app, frame, card);
    let opacity = app
        .terminal
        .strip
        .position
        .opacity(app.config.terminal_vertical_tabs == Some(true));
    if opacity > 0.0 {
        frame.with_opacity(opacity, |frame| list::draw_list(app, frame));
    }
    draw_panes(app, frame);
    draw_find(app, frame);
}

/// 绘制当前终端标签的各个拆分：先画不在前台的，再画分隔线，最后画前台的。
fn draw_panes(app: &mut App, frame: &mut Frame<'_>) {
    let palette = std::sync::Arc::clone(&app.palette);
    let p = &*palette;
    let focused = app.focus == Focus::Terminal && !app.panes.drawing_background;
    // 拆分过的标签：先画不在前台的终端，最后画前台的。
    let count = app.terminal.tab().map_or(1, |t| t.pane_count());
    let at = app.terminal.tab().map_or(0, |t| t.pane_at());
    for k in (0..count).filter(|&k| k != at) {
        app.with_terminal_pane(k, |app| draw_content(app, frame, false));
    }
    // 悬停或拖动的分隔线加深，与编辑区窗格的分隔线相同。
    let active = app.active_terminal_split();
    for (i, divider) in app.terminal_pane_dividers().into_iter().enumerate() {
        let color = if active == Some(i) {
            p.accent
        } else {
            p.border
        };
        frame.rect(divider.line, color);
    }
    // 不在用的栏里的终端不显示成有焦点的样子。
    draw_content(app, frame, focused && !app.terminal.borrowed());
}

/// 绘制前台终端的内容：网格、命令块、选区、光标和滚动条。
fn draw_content(app: &mut App, frame: &mut Frame<'_>, focused: bool) {
    // 当前栏按工具窗口过滤标签时，正在看的标签不属于这个窗口（例如终端窗口里残留的运行会话）
    // 就不画它的内容，避免运行输出串进终端窗口。
    if app.window_filtered_group(app.terminal.group_at)
        && !app.tab_visible_in_window(app.terminal.group_at, app.terminal.active)
    {
        return;
    }
    let palette = std::sync::Arc::clone(&app.palette);
    let p = &*palette;
    let card = app.terminal_content_card();

    let grid = app.terminal_grid();
    if let Some(error) = &app.terminal.error {
        let row = Rect::new(grid.x, grid.y, grid.w, app.fonts.terminal_line_height);
        ui_text(frame, app, grid.x, row, error, p.error, grid);
        return;
    }
    if app.terminal.tabs.is_empty()
        && let Some(host) = app.terminal_awaited_host()
    {
        let row = Rect::new(grid.x, grid.y, grid.w, app.fonts.terminal_line_height);
        let note = t!("terminal-preparing", host = host.as_str());
        ui_text(frame, app, grid.x, row, &note, p.text_dim, grid);
        return;
    }
    // 滚动条：先取显示状态（同时记下滚动位置），滑块最后绘制，压在吸顶的命令行上面。
    let bar = app.terminal_scrollbar().map(|(track, scroll, content)| {
        let thumb = scrollbar_thumb(track, scroll, content);
        let id = app.terminal.tab().map_or(0, |t| u64::from(t.id));
        let look = app.scrollbar_look(ScrollArea::Terminal, id, scroll, thumb.map(|_| track));
        (thumb, look)
    });
    let Some(tab) = app.terminal.tab() else {
        return;
    };

    let (cell, lh) = (app.metrics.terminal_cell, app.fonts.terminal_line_height);
    let (ascent, descent) = (app.metrics.terminal.ascent, app.metrics.terminal.descent);
    let colors = Colors {
        p,
        reverse: tab.modes.has(Modes::REVERSE),
        min: app.terminal_contrast(),
        bright: app.config.terminal_bold_is_bright == Some(true),
    };
    // 整屏反色时默认底色同样反转；标签栏属于面板，不反转。
    if colors.reverse {
        let top = card.y + header_height(card);
        let content = Rect::new(card.x, top, card.w, card.bottom() - top);
        frame.rect(content, colors.default_bg());
    }
    let find = app.terminal.find.as_ref().filter(|f| f.tab == tab.id);
    let jumped = tab
        .jump
        .and_then(|id| tab.blocks.iter().find(|b| b.id == id));
    let mut cursor_y = None;
    // 色带和文字裁到内容区域：滚动时最上面和最下面的行只露出一部分。
    let view = app.terminal_view();
    let band_clip = Rect::new(card.x, view.y, card.w, view.h);
    let (first, origin) = app.terminal_origin();
    let count = tab.grid_rows() as u64 + 2;
    if !tab.images.is_empty() {
        draw_images(frame, tab, grid, view, (cell, lh), (first, origin), true);
    }
    for (r, view_row) in tab.rows_from(first, count).into_iter().enumerate() {
        let y = origin + r as f32 * lh;
        if y >= view.bottom() {
            break;
        }
        let row = Rect::new(grid.x, y, grid.w, lh);
        draw_band(app, frame, tab, view_row, row, band_clip);
        let number = match view_row {
            ViewRow::Line(number) => number,
            ViewRow::Fold(block, hidden) => {
                draw_fold(app, frame, row, (block, hidden), view);
                continue;
            }
        };
        if number == tab.history.1 + u64::from(tab.cursor.row) {
            cursor_y = Some(y);
        }
        let Some(line) = tab.line(number) else {
            continue;
        };
        // ⌘↑ ⌘↓ 跳到的命令行、选区和查找的匹配：绘制在样式的底色之上、字的下面。
        let mut marks = Vec::new();
        if jumped.is_some_and(|b| b.command == number) {
            marks.push((0, usize::from(tab.size.cols), p.current_line));
        }
        if let Some((start, end)) = tab.selected_cols(number) {
            let selection = if focused {
                p.terminal_selection
            } else {
                p.terminal_selection_inactive
            };
            marks.push((start, end.min(usize::from(tab.size.cols)), selection));
        }
        // 匹配绘制在选区之上：当前匹配同时也是选区，否则无法与其他匹配区分。
        if let Some(find) = find {
            // 匹配按位置升序排列：二分查找与这一行相交的第一处，每帧开销与匹配总数无关。软换行的
            // 匹配可能跨多行。
            let first = find.matches.partition_point(|(_, end)| end.line < number);
            let here = find.matches[first..]
                .iter()
                .take_while(|(start, _)| start.line <= number);
            for (i, &(start, end)) in (first..).zip(here) {
                let from = if start.line == number { start.col } else { 0 };
                let to = if end.line == number {
                    end.col
                } else {
                    usize::from(tab.size.cols)
                };
                let color = if find.current == Some(i) {
                    p.search_current
                } else {
                    p.search_match
                };
                marks.push((from, to, color));
            }
        }
        let baseline = baseline_in(row, ascent, descent);
        draw_line(app, frame, &colors, line, row, baseline, &marks, view);
        // 按住 ⌘ 时鼠标下的链接：强调色的下划线。
        if let Some(link) = app
            .terminal
            .link
            .as_ref()
            .filter(|l| l.tab == tab.id && l.line == number)
        {
            let under = Rect::new(
                grid.x + link.start as f32 * cell,
                baseline + 2.0,
                (link.end - link.start) as f32 * cell,
                1.0,
            );
            frame.rect_clipped(under, 0.0, p.accent, view);
        }
        if let Some(block) = tab.block_at(number).map(|i| &tab.blocks[i])
            && block.command == number
        {
            draw_outcome(app, frame, block, line, row, view);
        }
    }
    if !tab.images.is_empty() {
        draw_images(frame, tab, grid, view, (cell, lh), (first, origin), false);
    }
    if let Some(block) = tab.sticky() {
        draw_sticky(app, frame, tab, &colors, block, card);
    }
    if let Some(find) = find {
        draw_find_marks(frame, app, tab, find, card, view);
    }
    if let Some((Some(thumb), look)) = bar {
        draw_thumb(frame, p, thumb, look);
    }
    if tab.ended.is_some() || app.terminal.crashed {
        // 往上翻着时看不到最后一行，也不写说明；↩ 仍然可以重新启动。
        if let Some(y) = cursor_y {
            let blank = (tab.rows.get(usize::from(tab.cursor.row)))
                .is_none_or(|line| line.trimmed().is_empty());
            let y = (y + if blank { 0.0 } else { lh }).min(view.bottom() - lh);
            let row = Rect::new(grid.x, y, grid.w, lh);
            draw_end_notice(app, frame, row, view);
        }
        return;
    }

    // 往上翻着时光标不在可见范围里。
    let Some(y) = cursor_y else {
        return;
    };
    let cursor = tab.cursor;
    let Some(line) = tab.rows.get(usize::from(cursor.row)) else {
        return;
    };
    let x = grid.x + f32::from(cursor.col) * cell;
    let at = Rect::new(
        x,
        y,
        cell * width_at(line, usize::from(cursor.col)) as f32,
        lh,
    );
    // 同类终端共用焦点枚举，组字层只属于实际持有焦点的栏或拆分终端。
    let preedit = if focused {
        app.preedit_at(Focus::Terminal)
    } else {
        ""
    };
    let start = preedit_x(x, preedit, cell, view.right());
    let mut anchor = start;
    if !preedit.is_empty() {
        let baseline = baseline_in(at, ascent, descent);
        anchor = draw_preedit(app, frame, (start, y), baseline, view).unwrap_or(start);
    } else if cursor.visible && tab.settle.is_none() {
        draw_cursor(app, frame, &colors, tab, at, focused, view);
    }
    if focused {
        // 候选窗对齐组字中的光标，没有光标时对齐组字文字的左边；超出左边界时对齐可见范围。
        app.ime.cursor = Some(Rect::new(anchor.max(view.x), y, cell, lh));
    }
}

/// 命令块的颜色：成功绿、失败红、还在运行灰；还没运行（在敲命令、空回车）的不绘制。
fn band_color(p: &Palette, block: &Block) -> Option<Color> {
    block.output?;
    Some(match block.exit {
        _ if block.running() => p.text_dim,
        Some(0) => p.git_added.alpha(SUCCESS_BAND_ALPHA),
        Some(_) => p.error,
        None => p.text_dim,
    })
}

/// 网格左边这一行的色带。
///
/// 一块的第一行上面、最后一行下面各缩进 2 逻辑像素，相邻的两块不连成一条。
fn draw_band(app: &App, frame: &mut Frame<'_>, tab: &TermTab, row: ViewRow, at: Rect, card: Rect) {
    let index = match row {
        ViewRow::Fold(block, _) => Some(block),
        ViewRow::Line(line) => tab.block_at(line),
    };
    let Some(block) = index.map(|i| &tab.blocks[i]) else {
        return;
    };
    let Some(color) = band_color(&app.palette, block) else {
        return;
    };
    let line = row.line(tab);
    let last = match row {
        ViewRow::Fold(..) => true,
        ViewRow::Line(line) => line + 1 == tab.block_end(block),
    };
    let top = if line == block.prompt { 2.0 } else { 0.0 };
    let bottom = if last { 2.0 } else { 0.0 };
    let lit = index.is_some_and(|i| app.pointer.hover == Hover::TerminalBlock(BlockHit::Band(i)));
    let (w, color) = if lit {
        (MARK_W + 1.0, color.alpha(1.0))
    } else {
        (MARK_W, color)
    };
    let bar = Rect::new(card.x + BAND_X, at.y + top, w, at.h - top - bottom);
    frame.rect_clipped(bar, 0.0, color, card);
}

/// 折起来的输出：一行「⋯ 1 284 行」，鼠标悬停（点击可展开）时颜色更亮。
///
/// 界面字体的空格很窄，三段分开绘制、中间留固定空隙，避免挤在一起。
fn draw_fold(
    app: &App,
    frame: &mut Frame<'_>,
    row: Rect,
    (block, hidden): (usize, u64),
    clip: Rect,
) {
    let p = &*app.palette;
    let lit = app.pointer.hover == Hover::TerminalBlock(BlockHit::Band(block));
    let (fill, color) = if lit {
        (p.selected, p.text)
    } else {
        (p.hover, p.text_muted)
    };
    let count = group_digits(hidden);
    let unit = t!("terminal-folded-lines-unit", count = hidden);
    let parts = ["⋯", count.as_str(), unit.as_str()];
    // 三段之间的空隙（逻辑像素），最后一段后面不留。
    let gaps = [6.0, 3.0, 0.0];
    let widths = parts.map(|part| frame.measure(Font::ui(app.fonts.ui), part));
    let pad = 8.0;
    let w = pad * 2.0 + widths.iter().sum::<f32>() + gaps.iter().sum::<f32>();
    let pill = Rect::new(row.x, row.y + 2.0, w, row.h - 4.0);
    frame.rect_clipped(pill, RADIUS_ROW, fill, clip);
    let mut x = row.x + pad;
    for ((part, width), gap) in parts.iter().zip(widths).zip(gaps) {
        ui_text(frame, app, x, row, part, color, clip);
        x += width + gap;
    }
}

/// 数字按三位一组用空格分开：`1 284`。
fn group_digits(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(' ');
        }
        out.push(c);
    }
    out
}

/// 命令行右边淡淡的结果：`✓ 12.4 s`、`✗ 1  0.8 s`。
///
/// 成功又不到一秒的不写；右边放不下（提示符
/// 本身写到了右边）时也不写。
fn draw_outcome(
    app: &App,
    frame: &mut Frame<'_>,
    block: &Block,
    line: &Line,
    row: Rect,
    clip: Rect,
) {
    let p = &*app.palette;
    let Some(exit) = block.exit.filter(|_| block.output.is_some()) else {
        return;
    };
    let duration = (block.duration)
        .filter(|&ms| ms >= MIN_SHOWN_DURATION)
        .map(format_duration);
    if exit == 0 && block.duration.is_none_or(|d| d < 1000) {
        return;
    }
    let code = (exit != 0).then(|| exit.to_string());
    let measure = |frame: &mut Frame<'_>, s: &str| frame.measure(Font::ui(app.fonts.ui), s);
    let icon = 10.0;
    let code_w = code.as_deref().map_or(0.0, |c| measure(frame, c) + 4.0);
    let time_w = duration.as_deref().map_or(0.0, |d| measure(frame, d) + 8.0);
    let w = icon + code_w + time_w;
    let x = row.right() - w - 4.0;
    let used =
        cells(line.trimmed()).map(|(_, w)| w).sum::<usize>() as f32 * app.metrics.terminal_cell;
    if row.x + used + 2.0 * app.metrics.terminal_cell > x {
        return;
    }
    let center = (x + icon / 2.0, row.y + row.h / 2.0);
    let color = if exit == 0 { p.git_added } else { p.error };
    if exit == 0 {
        icons::check(frame, center, 8.0, color, clip);
    } else {
        icons::close(frame, center, 6.0, color, clip);
    }
    let mut tx = x + icon + 4.0;
    if let Some(code) = &code {
        ui_text(frame, app, tx, row, code, color, clip);
        tx += code_w;
    }
    if let Some(duration) = &duration {
        ui_text(frame, app, tx + 4.0, row, duration, p.text_dim, clip);
    }
}

/// 吸顶的命令行：网格第一行在一条命令的输出里时，把那条命令那一行盖在最上面，下面带阴影。
///
/// 那一行还没取回来时写 shell 报的命令行。
fn draw_sticky(
    app: &App,
    frame: &mut Frame<'_>,
    tab: &TermTab,
    colors: &Colors<'_>,
    index: usize,
    card: Rect,
) {
    let p = &*app.palette;
    let grid = app.terminal_grid();
    let lh = app.fonts.terminal_line_height;
    let block = &tab.blocks[index];
    // 紧贴标签栏；下一条命令的提示符上来时文字随底色的下沿一起往上走。
    let band = app.terminal_sticky_band();
    let covered = frame.covered(band, 0.0);
    // 阴影只落在内容上：扩散到标签栏会使标签下方的留白看起来比上方窄。
    let content = Rect::new(card.x, band.y, card.w, card.bottom() - band.y);
    frame.within(content, |frame| {
        frame.shadow(band, 0.0, 6.0, 0.0, p.shadow, Some(covered));
    });
    frame.surface_clipped(band, 0.0, colors.default_bg(), card);
    let row = Rect::new(grid.x, band.bottom() - lh, grid.w, lh);
    let clip = Rect::new(grid.x, band.y, grid.w, band.h);
    if app.pointer.hover == Hover::TerminalBlock(BlockHit::Sticky) {
        let hover = Rect::new(grid.x - 4.0, row.y, grid.w + 4.0, lh);
        frame.rect_clipped(hover, RADIUS_ROW, p.hover, band);
    }
    if let Some(color) = band_color(p, block) {
        let bar = Rect::new(card.x + BAND_X, row.y + 2.0, MARK_W, lh - 4.0);
        frame.rect_clipped(bar, 0.0, color, band);
    }
    let baseline = baseline_in(
        row,
        app.metrics.terminal.ascent,
        app.metrics.terminal.descent,
    );
    match tab.sticky_line(index) {
        Some(line) => {
            draw_line(app, frame, colors, line, row, baseline, &[], clip);
            draw_outcome(app, frame, block, line, row, clip);
        }
        None => {
            // 命令行还没取到时用块里记的命令，字体与取到后的一行相同，不在两者之间跳变。
            let text = format!("$ {}", block.text);
            let font = Font::new(crate::theme::TERMINAL_FONT, app.fonts.terminal);
            frame.text(font, (grid.x, baseline), &text, p.text_muted, clip);
        }
    }
}

/// 终端工具栏分发：横向普通终端/运行走 Forge 工具窗标题栏（标题、标签、新建/选 shell/拆分/查找，右侧移到页签和收起）；
/// 辅助标签、竖向列表和分栏的其他栏走上游统一辅助面板标题栏（单行齐平，左侧标签/会话胶囊/按需辅助页，右侧「视图高频动作 │ 容器固定键」）。
fn draw_header(app: &mut App, frame: &mut Frame<'_>, card: Rect) {
    let aux = app.aux_tab_shown_in_group(app.terminal.group_at);
    // 竖向模式即使因窄栏折叠了列表（顶栏只剩会话选择器），仍走统一标题栏，
    // 保留「更多」菜单；只有横向普通终端/运行走 Forge 工具窗标题栏。
    let vertical = !aux && app.terminal_vertical_mode();
    let forge = !aux && !vertical && app.terminal_panel_actions_here();
    if forge {
        draw_forge_header(app, frame, card, false, false);
    } else {
        draw_legacy_header(app, frame, card);
    }
}

/// 按工具窗标题栏样式绘制终端标题栏：左边「终端」标题和标签，`+` `⌄` 拆分 查找，
/// 右边只有「作为页签显示」（移到编辑器）和收起。
///
/// `in_editor` 为真时画在编辑器页签里：标题栏与底部终端面板共用，右侧第一个按钮改为
/// 「移至面板」（还原停靠），收起按钮仍在，把当前终端移回面板并收起。
fn draw_forge_header(
    app: &mut App,
    frame: &mut Frame<'_>,
    card: Rect,
    in_editor: bool,
    run_pane_tab: bool,
) {
    app.note_stop_button();
    let palette = std::sync::Arc::clone(&app.palette);
    let p = &*palette;
    let height = if in_editor {
        HEADER
    } else {
        header_height(card)
    };
    let header = Rect::new(card.x, card.y, card.w, height);
    let y = card.y + (header.h - TAB_H) / 2.0;
    let overlaps_header = |rect: Rect| rect.y < header.bottom() && rect.bottom() > header.y;

    // 左边留 12，顶栏的侧栏开关压过来时让开。
    let mut left = card.x + 12.0;
    let toggle = app.layout.sidebar_button;
    if overlaps_header(toggle) && toggle.right() > card.x {
        left = left.max(toggle.right() + TAB_GAP);
    }
    // 右边让开窗口按钮，留 6 的右边距。
    let controls = app.layout.controls;
    let end = if controls.w > 0.0 && overlaps_header(controls) && controls.x < header.right() {
        controls.x - 6.0
    } else {
        header.right()
    };

    // 右侧两个按钮与 Git 面板一致：作为编辑器页签显示（页签模式下是移回面板）、收起；按钮 24、
    // 间距 4、右边距 8。
    let side = 24.0;
    let side_gap = 4.0;
    let side_y = card.y + (header.h - side) / 2.0;
    let hide = Rect::new(end - 8.0 - side, side_y, side, side);
    let first = Rect::new(hide.x - side_gap - side, side_y, side, side);
    let right_left = first.x;

    // 标题：运行输出显示「运行」，其他终端显示「终端」；11px、次要文字色，与标签间隔 2。
    let at = app.terminal.group_at;
    let run_window = run_pane_tab
        || (!in_editor
            && app.run.pane_open
            && app.terminal.editor_at(at).is_none()
            && app.terminal.group_dock(at) == Dock::Primary);
    let is_run = run_window || app.terminal.tab().is_some_and(|tab| tab.run.is_some());
    let title = if is_run {
        t!("run-pane-title")
    } else {
        t!("terminal-tab-default-name")
    };
    let title_size = 11.0;
    let title_w = frame.measure(Font::ui(title_size), title).ceil();
    if left + title_w <= right_left {
        label(
            frame,
            app,
            title_size,
            (left, header),
            title,
            p.text_muted,
            header,
        );
    }
    let tabs_left = (left + title_w + 2.0).min(right_left);

    // 标签后面依次：新建、选 shell、拆分、查找，22×22、间距 2。
    // 运行窗口只显示运行会话和运行相关动作，不提供新建 shell。
    let act = 22.0;
    let act_gap = 2.0;
    let act_y = card.y + (header.h - act) / 2.0;
    let show_new = !run_window;
    let shell_menu = show_new && app.terminal_shell_list().len() > 1;
    // 运行窗口的标题行只有标题、运行会话页签和右侧的展开/收起按钮，
    // 拆分/查找/更多等操作放在下面第二行动作条里。
    let count = if run_window {
        0.0
    } else {
        (if show_new { 1.0 } else { 0.0 }) + (if shell_menu { 1.0 } else { 0.0 }) + 2.0
    };
    let actions_w = if count > 0.0 {
        count * act + (count - 1.0) * act_gap
    } else {
        0.0
    };
    let max_right = right_left - 2.0;
    let room =
        (max_right - actions_w - if actions_w > 0.0 { TAB_GAP } else { 0.0 } - tabs_left).max(0.0);
    let area = Rect::new(tabs_left, header.y, room, header.h).intersect(header);
    let (new_x, mut hits) = tabs::draw_header_tabs(app, frame, header, area, y);
    let mut bx = new_x.min((max_right - actions_w).max(tabs_left));
    let has_tab =
        app.terminal.tab().is_some() && app.tab_visible_in_window(at, app.terminal.active);

    let secondary = forge_secondary(p);
    let disabled_ink = secondary.alpha(secondary.a * 0.4);

    if show_new {
        // 新建标签 `+`（lucide `Plus` 14）。
        let new = Rect::new(bx, act_y, act, act);
        let new_hover = app.pointer.hover == Hover::TerminalHeader(HeaderHit::New);
        if new_hover {
            frame.rect_clipped(new, RADIUS_ROW, p.hover, header);
        }
        icons::forge::plus(
            frame,
            center(new),
            14.0,
            if new_hover { p.text } else { secondary },
            header,
        );
        hits.push((new, HeaderHit::New));
        bx += act + act_gap;

        // 选 shell 的 `⌄`（lucide `ChevronDown` 14）。
        if shell_menu {
            use crate::app::MenuButton;
            let menu = Rect::new(bx, act_y, act, act);
            let open = app.overlays.menu_button == Some(MenuButton::TerminalShells);
            let on = app.pointer.hover == Hover::TerminalHeader(HeaderHit::ShellMenu);
            if on || open {
                frame.rect_clipped(menu, RADIUS_ROW, p.hover, header);
            }
            icons::forge::chevron_down(
                frame,
                center(menu),
                14.0,
                if on || open { p.text } else { secondary },
                header,
            );
            hits.push((menu, HeaderHit::ShellMenu));
            bx += act + act_gap;
        }
    }

    if !run_window {
        // 拆分终端（lucide `Columns2` 13）。
        let split = Rect::new(bx, act_y, act, act);
        let split_hover = has_tab && app.pointer.hover == Hover::TerminalHeader(HeaderHit::Split);
        if has_tab && split_hover {
            frame.rect_clipped(split, RADIUS_ROW, p.hover, header);
        }
        let split_color = if !has_tab {
            disabled_ink
        } else if split_hover {
            p.text
        } else {
            secondary
        };
        if app.terminal_group_right() {
            icons::single_column(frame, center(split), split_color, header);
        } else {
            icons::forge::columns_2(frame, center(split), 13.0, split_color, header);
        }
        if has_tab {
            hits.push((split, HeaderHit::Split));
        }
        bx += act + act_gap;

        // 查找终端输出（lucide `Search` 13）。
        let find = Rect::new(bx, act_y, act, act);
        let find_hover = has_tab && app.pointer.hover == Hover::TerminalHeader(HeaderHit::FindOpen);
        if has_tab && find_hover {
            frame.rect_clipped(find, RADIUS_ROW, p.hover, header);
        }
        let find_color = if !has_tab {
            disabled_ink
        } else if find_hover {
            p.text
        } else {
            secondary
        };
        icons::forge::search_lucide(frame, center(find), 13.0, find_color, header);
        if has_tab {
            hits.push((find, HeaderHit::FindOpen));
        }
    }

    // 右侧第一个按钮：底部面板里是「作为页签显示」（lucide `Maximize2` 15），编辑器页签里是
    // 「移至面板」（lucide `PanelBottom` 15）；收起是 `Minus` 15。
    if in_editor {
        let panel_hit = HeaderHit::Panel;
        let on = app.pointer.hover == Hover::TerminalHeader(panel_hit);
        if on {
            frame.rect_clipped(first, RADIUS_ROW, p.hover, header);
        }
        icons::forge::panel_bottom(
            frame,
            center(first),
            15.0,
            if on { p.text } else { secondary },
            header,
        );
        hits.push((first, panel_hit));
    } else {
        let ed_hover = has_tab && app.pointer.hover == Hover::TerminalHeader(HeaderHit::Editor);
        if has_tab && ed_hover {
            frame.rect_clipped(first, RADIUS_ROW, p.hover, header);
        }
        let ed_color = if !has_tab {
            disabled_ink
        } else if ed_hover {
            p.text
        } else {
            secondary
        };
        icons::forge::maximize_2(frame, center(first), 15.0, ed_color, header);
        if has_tab {
            hits.push((first, HeaderHit::Editor));
        }
    }

    let hide_hover = app.pointer.hover == Hover::TerminalHeader(HeaderHit::Hide);
    if hide_hover {
        frame.rect_clipped(hide, RADIUS_ROW, p.hover, header);
    }
    icons::forge::minus(
        frame,
        center(hide),
        15.0,
        if hide_hover { p.text } else { secondary },
        header,
    );
    hits.push((hide, HeaderHit::Hide));
    if in_editor {
        frame.rect(
            Rect::new(header.x, header.bottom() - 1.0, header.w, 1.0),
            p.separator,
        );
    }
    if run_window {
        draw_run_toolbar(app, frame, card, header, &mut hits);
    }

    app.hits.terminal = hits;
}

/// 运行窗口第二行的动作条：重跑、停止、分隔线、滚动到底、查找、更多。
fn draw_run_toolbar(
    app: &App,
    frame: &mut Frame<'_>,
    card: Rect,
    header: Rect,
    hits: &mut Vec<(Rect, HeaderHit)>,
) {
    use crate::app::terminal::run::RunButton;
    let p = &*app.palette;
    let bar = Rect::new(card.x, header.bottom(), card.w, RUN_TOOLBAR_H).intersect(card);
    if bar.h <= 0.0 {
        return;
    }
    // 工具条底边细分隔线。
    frame.rect(
        Rect::new(bar.x, bar.bottom() - 1.0, bar.w, 1.0),
        p.separator,
    );
    let act = 24.0;
    let y = bar.y + ((bar.h - act) / 2.0).round();
    let mut x = bar.x + 6.0;
    let active_run = app.terminal.tab().is_some_and(|tab| tab.run.is_some());
    let running = app.run_config_running();
    let hovered = |hit: HeaderHit| app.pointer.hover == Hover::TerminalHeader(hit);
    // 运行窗口动作条尺寸：
    // - 普通按钮（滚动到底/查找/更多）是 `.icon-button`：基础 `--text-secondary`，悬停 `--bg-hover`
    //   加 `--text-primary`，禁用整颗 40% 不透明。
    // - 重跑是双色 expui 图标：外圈 `--text-tertiary`、箭头 `--run-icon`；禁用时箭头变 `--text-muted`
    //   并整体 40%（外圈仍是 tertiary）。
    // - 停止是 lucide `Square` 12 号描边、`--stop-solid`；禁用时 `fill: currentColor`、
    //   `--text-muted`，整体 40%。
    let secondary = forge_secondary(p);
    let tertiary = forge_tertiary(p);
    let muted = forge_muted(p);
    let dim = |color: Color| color.alpha(color.a * 0.4);
    let mut draw_button = |frame: &mut Frame<'_>,
                           rect: Rect,
                           hit: HeaderHit,
                           enabled: bool,
                           draw: &dyn Fn(&mut Frame<'_>, Rect)| {
        if enabled && app.pointer.hover == Hover::TerminalHeader(hit) {
            frame.rect_clipped(rect, RADIUS_ROW, p.hover, bar);
        }
        draw(frame, rect);
        if enabled {
            hits.push((rect, hit));
        }
    };

    // 重跑（`RerunIcon` 14）。
    let rerun = Rect::new(x, y, act, act);
    let rerun_hit = HeaderHit::Run(RunButton::Start);
    let rerun_arrow = if active_run {
        forge_run_color(p)
    } else {
        dim(muted)
    };
    let rerun_arc = if active_run { tertiary } else { dim(tertiary) };
    draw_button(frame, rerun, rerun_hit, active_run, &|frame, rect| {
        icons::forge::rerun_two(frame, center(rect), 14.0, rerun_arrow, rerun_arc, bar);
    });
    x = rerun.right() + 2.0;

    // 停止（lucide `Square` 12）。
    let stop = Rect::new(x, y, act, act);
    let stop_hit = HeaderHit::Run(RunButton::Stop);
    draw_button(frame, stop, stop_hit, running, &|frame, rect| {
        if running {
            icons::forge::stop_outline(frame, center(rect), 12.0, forge_stop_color(p), bar);
        } else {
            icons::forge::stop_filled(frame, center(rect), 12.0, dim(muted), bar);
        }
    });
    x = stop.right() + 2.0;

    // 分隔线：1×14，左右各留 3。
    let sep = Rect::new(x + 3.0, bar.y + (bar.h - 14.0) / 2.0, 1.0, 14.0);
    frame.rect(sep, p.border);
    x += 8.0;

    // 普通按钮颜色：启用时悬停变正文色，否则 `--text-secondary`；禁用时 secondary 40%。
    let plain = |hit: HeaderHit, enabled: bool| -> Color {
        if !enabled {
            dim(secondary)
        } else if hovered(hit) {
            p.text
        } else {
            secondary
        }
    };

    // 滚动到底部图标（14 号）。
    let scroll = Rect::new(x, y, act, act);
    let scroll_color = plain(HeaderHit::RunScrollEnd, active_run);
    draw_button(
        frame,
        scroll,
        HeaderHit::RunScrollEnd,
        active_run,
        &|frame, rect| {
            icons::forge::scroll_to_end(frame, center(rect), 14.0, scroll_color, bar);
        },
    );
    x = scroll.right() + 2.0;

    // 查找（lucide `Search` 14）。
    let find = Rect::new(x, y, act, act);
    let find_color = plain(HeaderHit::FindOpen, active_run);
    draw_button(
        frame,
        find,
        HeaderHit::FindOpen,
        active_run,
        &|frame, rect| {
            icons::forge::search_lucide(frame, center(rect), 14.0, find_color, bar);
        },
    );
    x = find.right() + 2.0;

    // 更多（lucide `MoreVertical` 14）。
    let more = Rect::new(x, y, act, act);
    let more_color = plain(HeaderHit::RunMore, active_run);
    draw_button(
        frame,
        more,
        HeaderHit::RunMore,
        active_run,
        &|frame, rect| {
            icons::forge::more_vertical(frame, center(rect), 14.0, more_color, bar);
        },
    );
}

/// 终端标题栏：横向模式左侧为标签，竖向模式左侧为运行配置；面板操作固定在右侧。
fn draw_legacy_header(app: &mut App, frame: &mut Frame<'_>, card: Rect) {
    app.note_stop_button();
    let palette = std::sync::Arc::clone(&app.palette);
    let p = &*palette;
    let header = Rect::new(card.x, card.y, card.w, header_height(card));
    if p.terminal_bg != p.editor_bg {
        frame.surface(header.intersect(card), p.editor_bg);
    }
    let y = card.y + (header.h - TAB_H) / 2.0;
    // 标签栏与窗口顶栏控件在纵向重叠时才让位：右侧让给窗口按钮，左侧让给侧栏开关。
    let overlaps_header = |rect: Rect| rect.y < header.bottom() && rect.bottom() > header.y;
    let toggle = app.layout.sidebar_button;
    let tab_start = card.x + tab_inset(card);
    let left = if overlaps_header(toggle) && toggle.right() > card.x {
        tab_start.max(toggle.right() + TAB_GAP)
    } else {
        tab_start
    };
    let controls = app.layout.controls;
    let end = if controls.w > 0.0 && overlaps_header(controls) && controls.x < header.right() {
        controls.x - TAB_GAP
    } else {
        header.right()
    };
    let button_y = card.y + (header.h - BUTTON) / 2.0;
    let dock = app.terminal.group_dock(app.terminal.group_at);
    let aux = app.aux_tab_shown_in_group(app.terminal.group_at);
    let shown_aux = app.shown_aux_tab_in(dock).filter(|_| aux);
    let actions = aux || app.terminal_panel_actions_here();
    let vertical_mode = app.terminal_vertical_mode();
    let list_collapsed = app.terminal_list_collapsed(card);
    let slot = BUTTON + TAB_GAP;
    // 视图动作区与容器控制区之间单一 1px 竖线所占的横向间距（逻辑像素）。
    const ZONE_SEP: f32 = 11.0;

    let hide = Rect::new(end - BUTTONS_END - BUTTON, button_y, BUTTON, BUTTON);
    let more = actions.then(|| Rect::new(hide.x - slot, button_y, BUTTON, BUTTON));
    let more_left = more.map_or(hide.x, |r| r.x);

    let reopen_shown = shown_aux == Some(crate::app::AuxTab::Result(None));
    let fold_shown =
        shown_aux == Some(crate::app::AuxTab::Outline) && !app.panels.outline.items.is_empty();
    let has_aux_tabs = app.aux_tab_group(app.terminal.group_at);
    let min_left = match (vertical_mode, has_aux_tabs, list_collapsed) {
        (true, _, true) => 84.0 + TAB_GAP + BUTTON,
        (true, true, false) => TAB_STANDARD,
        (true, false, false) => 64.0,
        (false, _, _) => 96.0 + TAB_GAP + BUTTON,
    };

    // 窄栏优先保留高频拆分按钮；右侧栏较窄（<380px）时先把全屏/最大化收进「⋯」以留足呼吸感。
    const MAXIMIZE_RIGHT_MIN: f32 = 380.0;
    let want_split = actions && !aux;
    let split_need = if want_split { ZONE_SEP + BUTTON } else { 0.0 };
    let wide_enough_for_max = !app.terminal_group_right()
        || app.terminal.dock(dock).maximized
        || card.w >= MAXIMIZE_RIGHT_MIN;
    let maximize = (actions
        && wide_enough_for_max
        && more_left - TAB_GAP - left >= min_left + split_need + slot)
        .then(|| Rect::new(more_left - slot, button_y, BUTTON, BUTTON));
    let container_left = maximize.map_or(more_left, |r| r.x);

    // 视图高频动作区：始终固定在容器分隔线左侧，不再随竖向/横向模式左右跳动。
    let mut vx = if actions {
        container_left - ZONE_SEP
    } else {
        hide.right()
    };
    let mut take_right = |shown: bool, width: f32| {
        (shown && vx - width - TAB_GAP - left >= min_left).then(|| {
            let rect = Rect::new(vx - width, button_y, width, BUTTON);
            vx = rect.x - TAB_GAP;
            rect
        })
    };

    let split = if actions {
        take_right(!aux, BUTTON)
    } else {
        Some(hide)
    };
    // 宽栏竖向模式下将「+」放在顶栏右侧（紧邻右侧竖向列表）；横向与窄栏折叠模式紧跟左侧标签/下拉胶囊。
    let right_new = actions && !aux && vertical_mode && !list_collapsed;
    let inline_new = !aux && (!vertical_mode || list_collapsed);
    let vert_new = if right_new {
        take_right(true, BUTTON)
    } else {
        None
    };
    let reopen = if actions {
        take_right(reopen_shown || fold_shown, BUTTON)
    } else {
        None
    };

    // 横向模式下先计算运行按钮位置以留出标签栏空间；竖向模式下先绘左侧区域再排运行按钮，保证永不重叠。
    let run = match actions && !aux && !vertical_mode {
        true => run_buttons(app, frame, left, vx, button_y, RUN_TABS_MIN),
        false => None,
    };
    let rest = if vertical_mode {
        vx
    } else {
        run.map_or(vx, |[menu, ..]| menu.x - TAB_GAP)
    };
    let inline_new_reserve = if inline_new { TAB_GAP + BUTTON } else { 0.0 };
    let room = (rest - left - inline_new_reserve).max(0.0);
    let area = Rect::new(left, header.y, room, header.h).intersect(header);
    let (left_end, mut hits) = tabs::draw_header_tabs(app, frame, card, area, y);

    let left_after_new = if inline_new {
        let new_rect = Rect::new(left_end, button_y, BUTTON, BUTTON);
        draw_new_button(app, frame, p, header, new_rect, &mut hits);
        new_rect.right()
    } else {
        left_end
    };

    let run = run.or_else(|| {
        (actions && !aux && vertical_mode)
            .then(|| run_buttons(app, frame, left_after_new + TAB_GAP, vx, button_y, 0.0))?
    });

    // 宽栏竖向模式：在右侧高频区绘制「+」。
    if let Some(new_rect) = vert_new {
        draw_new_button(app, frame, p, header, new_rect, &mut hits);
    }

    if let Some(reopen) = reopen.filter(|_| reopen_shown) {
        let on = app.pointer.hover == Hover::TerminalHeader(HeaderHit::SearchDialog);
        draw_button(frame, p, reopen, header, on, false);
        icons::external(frame, center(reopen), p.text_muted, header);
        hits.push((reopen, HeaderHit::SearchDialog));
    }
    if let Some(fold) = reopen.filter(|_| fold_shown) {
        let on = app.pointer.hover == Hover::TerminalHeader(HeaderHit::OutlineFold);
        draw_button(frame, p, fold, header, on, false);
        workspace::outline::draw_fold_icon(app, frame, fold, header);
        hits.push((fold, HeaderHit::OutlineFold));
    }

    if let Some(split) = split {
        let on = app.pointer.hover == Hover::TerminalHeader(HeaderHit::Split);
        draw_button(frame, p, split, header, on, false);
        draw_split_icon(
            frame,
            center(split),
            app.terminal_group_right(),
            p.text_muted,
            header,
        );
        hits.push((split, HeaderHit::Split));
    }
    if let Some(run) = run {
        draw_run_buttons(app, frame, run, header, &mut hits);
    }
    if !actions {
        app.hits.terminal = hits;
        return;
    }

    // 视图动作区与容器区之间画一根克制的 1px 竖线。
    let has_view_actions =
        split.is_some() || vert_new.is_some() || reopen.is_some() || run.is_some();
    if has_view_actions {
        draw_header_separator(frame, p, container_left - ZONE_SEP / 2.0, header);
    }

    if let Some(maximize) = maximize {
        let on = app.pointer.hover == Hover::TerminalHeader(HeaderHit::Maximize);
        draw_button(frame, p, maximize, header, on, false);
        if app.terminal.dock(dock).maximized {
            icons::shrink(frame, center(maximize), p.text_muted, header);
        } else {
            icons::expand(frame, center(maximize), p.text_muted, header);
        }
        hits.push((maximize, HeaderHit::Maximize));
    }

    if let Some(more) = more {
        use crate::app::MenuButton;
        let on = app.pointer.hover == Hover::TerminalHeader(HeaderHit::More);
        let open = app.overlays.menu_button == Some(MenuButton::TerminalMore);
        draw_button(frame, p, more, header, on, open);
        icons::more(frame, center(more), p.text_muted, header);
        hits.push((more, HeaderHit::More));
    }

    let on = app.pointer.hover == Hover::TerminalHeader(HeaderHit::Hide);
    draw_button(frame, p, hide, header, on, false);
    let toward = if app.terminal_group_right() {
        icons::Direction::Right
    } else {
        icons::Direction::Down
    };
    icons::collapse(frame, center(hide), toward, p.text_muted, header);
    hits.push((hide, HeaderHit::Hide));
    app.hits.terminal = hits;
}

/// 在标签栏或工具栏 `bar` 内 `x` 处画一根 1×14 的克制分隔竖线。
pub(super) fn draw_header_separator(frame: &mut Frame<'_>, p: &Palette, x: f32, bar: Rect) {
    let rule_h = 14.0;
    let rule_y = bar.y + (bar.h - rule_h) / 2.0;
    frame.rect_clipped(
        Rect::new(x.round(), rule_y, 1.0, rule_h),
        0.0,
        p.separator,
        bar,
    );
}

/// 根据停靠方向绘制拆分图标：底部停靠为左右拆分，右侧停靠为上下拆分。
pub(super) fn draw_split_icon(
    frame: &mut Frame<'_>,
    at: (f32, f32),
    right_dock: bool,
    color: Color,
    clip: Rect,
) {
    if right_dock {
        icons::single_column(frame, at, color, clip);
    } else {
        icons::split(frame, at, color, clip);
    }
}

/// 绘制单个「+」新建终端按钮（左键直接新建，右键弹出 Shell 菜单）。
fn draw_new_button(
    app: &App,
    frame: &mut Frame<'_>,
    p: &Palette,
    header: Rect,
    new: Rect,
    hits: &mut Vec<(Rect, HeaderHit)>,
) {
    let on = app.pointer.hover == Hover::TerminalHeader(HeaderHit::New);
    draw_button(frame, p, new, header, on, false);
    icons::plus(
        frame,
        center(new),
        9.0,
        if on { p.text } else { p.text_muted },
        header,
    );
    hits.push((new, HeaderHit::New));
}

/// 绘制拆分状态指示器：2–4 个分屏用对应数量的迷你焦点条（高亮当前窗格），5 个及以上用无边框 2×2 迷你瓦片网格按比例提示焦点范围。
pub(super) fn draw_split_indicator(
    app: &App,
    frame: &mut Frame<'_>,
    tab: &TermTab,
    center_pt: (f32, f32),
    active: bool,
    clip: Rect,
) {
    let p = &*app.palette;
    let accent = if active { p.accent } else { p.text_muted };
    let muted = p.text_dim;
    let count = tab.pane_count().max(2);
    if count > 4 {
        // 5+ 分屏：无边框 2×2 迷你瓦片网格，按当前窗格比例点亮对应范围。
        let tile = 3.5;
        let gap = 2.0;
        let size = tile * 2.0 + gap;
        let x0 = (center_pt.0 - size / 2.0).round();
        let y0 = (center_pt.1 - size / 2.0).round();
        let lit = (tab.pane_at() * 3) / (count - 1);
        for idx in 0..4 {
            let (col, row) = (idx % 2, idx / 2);
            let color = if idx == lit { accent } else { muted };
            let rect = Rect::new(
                x0 + col as f32 * (tile + gap),
                y0 + row as f32 * (tile + gap),
                tile,
                tile,
            );
            frame.rect_clipped(rect, 1.0, color, clip);
        }
        return;
    }
    let lit = tab.pane_at().min(count - 1);
    if app.terminal_group_right() {
        let (h, gap) = match count {
            2 => (2.5, 1.5),
            3 => (2.0, 1.5),
            _ => (1.75, 1.25),
        };
        let w = 10.0;
        let total_h = count as f32 * h + (count - 1) as f32 * gap;
        let x = (center_pt.0 - w / 2.0).round();
        let y0 = (center_pt.1 - total_h / 2.0).round();
        for i in 0..count {
            let color = if i == lit { accent } else { muted };
            let rect = Rect::new(x, y0 + i as f32 * (h + gap), w, h);
            frame.rect_clipped(rect, 0.75, color, clip);
        }
    } else {
        let (w, gap) = match count {
            2 | 3 => (2.5, 1.5),
            _ => (2.0, 1.5),
        };
        let h = 10.0;
        let total_w = count as f32 * w + (count - 1) as f32 * gap;
        let x0 = (center_pt.0 - total_w / 2.0).round();
        let y = (center_pt.1 - h / 2.0).round();
        for i in 0..count {
            let color = if i == lit { accent } else { muted };
            let rect = Rect::new(x0 + i as f32 * (w + gap), y, w, h);
            frame.rect_clipped(rect, 0.75, color, clip);
        }
    }
}

/// 终端标签的展示文字：未拆分时零分配借用原名，2 分屏且异名显示「A · B」，同名或 3+ 分屏显示「名称 (N)」。
pub(super) fn split_tab_label(tab: &TermTab) -> std::borrow::Cow<'_, str> {
    let count = tab.pane_count();
    if count <= 1 {
        return std::borrow::Cow::Borrowed(tab.label());
    }
    if count == 2 {
        let order = tab.split_order();
        if order.len() == 2 && order[0].label() != order[1].label() {
            return std::borrow::Cow::Owned(format!("{} · {}", order[0].label(), order[1].label()));
        }
    }
    std::borrow::Cow::Owned(format!("{} ({count})", tab.label()))
}

/// 配置名按钮最宽多少（逻辑像素），约容纳 8 个汉字；更长的名字截短。
const RUN_NAME_MAX: f32 = 104.0;

/// 配置名按钮中文字之外的宽度（逻辑像素）：左边距 8、下拉箭头及其边距 20。
pub(super) const RUN_NAME_CHROME: f32 = 28.0;

/// 横向标签时留给标签和「+」的最小宽度（逻辑像素），约容纳两个标签；放不下配置名时只保留下拉箭头。
const RUN_TABS_MIN: f32 = 240.0;

fn run_menu_space(name: f32, room: f32, title: f32) -> Option<f32> {
    let buttons = (BUTTON + TAB_GAP) * 2.0;
    // 向上取整：绘制时从按钮宽度减回文字宽度，浮点误差不能让放得下的名字被截短。
    let full = name.min(RUN_NAME_MAX).ceil() + RUN_NAME_CHROME;
    [full, BUTTON]
        .into_iter()
        .find(|menu| room - menu - buttons >= title)
}

/// 运行配置的按钮在标签栏上的位置（配置名，运行，停止），无论横向还是竖向模式均稳定靠右。
///
/// 还没有配置时只有运行按钮，点击后生成配置文件。没有打开目录或太窄时没有按钮。
/// 停止按钮只在运行时出现，出现时运行按钮和配置名平滑向左让位。
fn run_buttons(
    app: &App,
    frame: &mut Frame<'_>,
    left: f32,
    end: f32,
    y: f32,
    reserve: f32,
) -> Option<[Rect; 3]> {
    app.editor.root()?;
    let last = Rect::new(end - BUTTON, y, BUTTON, BUTTON);
    let Some(config) = app.run.current() else {
        return (end - left - BUTTON >= reserve).then_some([last; 3]);
    };
    let name = frame.measure(Font::ui(app.fonts.ui), &app.run.label(config));
    let share = app.terminal.strip.stop_share(app.run_config_running());
    let start = Rect::new(last.x - share * (TAB_GAP + BUTTON), y, BUTTON, BUTTON);
    let spare = (1.0 - share) * (BUTTON + TAB_GAP);
    let menu = run_menu_space(name, end - left + spare, reserve)?;
    let menu = Rect::new(start.x - TAB_GAP - menu, y, menu, BUTTON);
    Some([menu, start, last])
}

/// 绘制运行配置的按钮：配置名和下拉箭头，运行（运行中是重新运行），停止（运行中才有）。
fn draw_run_buttons(
    app: &App,
    frame: &mut Frame<'_>,
    [menu, start, stop]: [Rect; 3],
    header: Rect,
    hits: &mut Vec<(Rect, HeaderHit)>,
) {
    use crate::app::MenuButton;
    use crate::app::terminal::run::RunButton;
    let p = &*app.palette;
    let hovered = |button| app.pointer.hover == Hover::TerminalHeader(HeaderHit::Run(button));
    let center = |rect: Rect| (rect.x + BUTTON / 2.0, rect.y + BUTTON / 2.0);
    let Some(config) = app.run.current() else {
        let on = hovered(RunButton::Start);
        draw_button(frame, p, start, header, on, false);
        let color = if on { p.text } else { p.text_muted };
        icons::play(frame, center(start), color, header);
        hits.push((start, HeaderHit::Run(RunButton::Start)));
        return;
    };
    let running = app.run_config_running();
    let open = app.overlays.menu_button == Some(MenuButton::RunConfigs);

    draw_button(frame, p, menu, header, hovered(RunButton::Menu), open);
    let color = if open || hovered(RunButton::Menu) {
        p.text
    } else {
        p.text_muted
    };
    let arrow = if menu.w > BUTTON {
        let room = menu.w - RUN_NAME_CHROME;
        let label = app.run.label(config);
        let name = ellipsize(frame, &label, app.fonts.ui, room);
        ui_text(frame, app, menu.x + 8.0, menu, &name, color, menu);
        (menu.right() - 12.0, menu.y + menu.h / 2.0)
    } else {
        center(menu)
    };
    icons::chevron(frame, arrow, 8.0, icons::Direction::Down, color, menu);
    hits.push((menu, HeaderHit::Run(RunButton::Menu)));

    draw_button(frame, p, start, header, hovered(RunButton::Start), false);
    if running {
        icons::refresh(frame, center(start), p.git_added, header);
    } else {
        icons::play(frame, center(start), p.git_added, header);
    }
    hits.push((start, HeaderHit::Run(RunButton::Start)));

    // 淡出期间不再响应点击。
    let share = app.terminal.strip.stop_share(running);
    frame.with_opacity(share, |frame| {
        let on = running && hovered(RunButton::Stop);
        draw_button(frame, p, stop, header, on, false);
        icons::stop(frame, center(stop), p.error, header);
    });
    if running {
        hits.push((stop, HeaderHit::Run(RunButton::Stop)));
    }
}

/// 第 `i` 个终端标签：底色、名字、未查看的命令结束小点、关闭按钮，记录各处的命中区域。
///
/// 正在改这个标签的名字（`rename`）时名字换成输入框，返回输入框的光标。
/// 终端面板和编辑器标签共用的改名输入框，返回可见的光标范围。
pub(super) fn draw_tab_rename(
    app: &App,
    frame: &mut Frame<'_>,
    rect: Rect,
    clip: Rect,
    field: &mut TextField,
) -> Option<Rect> {
    let p = &*app.palette;
    workspace::top_bar::draw_tab_fill(frame, p, rect, true, false, clip);
    let focused = app.focus == Focus::TerminalRename;
    let field_rect = rect.inset(3.0, 3.0);
    let area = field_rect.inset(6.0, 0.0);
    let caret = frame.within(clip, |frame| {
        field_box(app, frame, field_rect, p.tab_fill, focused, false);
        draw_bar_field(app, frame, area, field, "", focused)
    });
    caret
        .map(|caret| caret.intersect(clip))
        .filter(|caret| caret.w > 0.0 && caret.h > 0.0)
}

fn draw_terminal_tab(
    app: &App,
    frame: &mut Frame<'_>,
    i: usize,
    rect: Rect,
    clip: Rect,
    hits: &mut Vec<(Rect, HeaderHit)>,
    rename: Option<&mut (u16, TextField)>,
) -> Option<Rect> {
    let p = &*app.palette;
    let tab = &app.terminal.tabs[i];
    if let Some((_, field)) = rename.filter(|(id, _)| *id == tab.id) {
        draw_terminal_tab_fill(frame, p, rect, true, false, clip);
        let focused = app.focus == Focus::TerminalRename;
        let field_rect = rect.inset(3.0, 3.0);
        let area = field_rect.inset(6.0, 0.0);
        hits.push((rect.intersect(clip), HeaderHit::Tab(i)));
        let caret = frame.within(clip, |frame| {
            field_box(app, frame, field_rect, p.tab_fill, focused, false);
            draw_bar_field(app, frame, area, field, "", focused)
        });
        return caret
            .map(|caret| caret.intersect(clip))
            .filter(|caret| caret.w > 0.0 && caret.h > 0.0);
    }
    let active = i == app.terminal.active && !app.aux_tab_shown_in_group(app.terminal.group_at);
    let hovered = matches!(app.pointer.hover, Hover::TerminalHeader(HeaderHit::Tab(j) | HeaderHit::Close(j)) if j == i);
    let is_split = tab.pane_count() > 1;
    let display = split_tab_label(tab);
    // Forge 动态偏移：运行图标/状态点/拆分指示各占其位（见 tab_text_x），不再用上游固定预留。
    let text_x = tab_text_x(tab);
    // 字色和编辑区的标签一样：正在看的用正文色，不管焦点在不在面板上。
    let color = match (active, tab.ended.is_some()) {
        (_, true) => p.text_dim,
        (true, _) => p.text,
        _ => p.text_muted,
    };
    // 不在用的一栏正在看的标签：底色一半深、字色淡一些，与编辑区不在前台的窗格相同，看得出
    // 正在用的是哪一栏。
    if active && app.terminal.borrowed() {
        draw_terminal_tab_fill(frame, p, rect, true, false, clip);
        let color = if tab.ended.is_some() {
            p.text_dim
        } else {
            p.text_muted
        };
        draw_tab_label(app, frame, rect, clip, &display, (text_x, true), color);
    } else {
        draw_tab(
            app,
            frame,
            rect,
            clip,
            (&display, text_x),
            (active, hovered),
            color,
        );
    }
    // 标签左侧图标：运行会话用 Forge 配置类型图标（运行/失败时带状态点）；普通终端拆分时画上游迷你焦点指示（2-4 分屏焦点条、5+ 瓦片网格），未拆分保留状态圆点。
    if let Some(entry) = &tab.run {
        super::draw_run_config_icon(
            app,
            frame,
            entry,
            (rect.x + 8.0 + 6.5, rect.y + rect.h / 2.0),
            13.0,
            clip,
        );
        if run_tab_has_dot(tab) {
            let color = match tab.group_mark() {
                Some(crate::app::terminal::TabMark::Failed) => forge_run_dot(p, true),
                _ => forge_run_dot(p, false),
            };
            let size = 7.0;
            let at = Rect::new(
                rect.x + 8.0 + 13.0 + 6.0,
                rect.y + (rect.h - size) / 2.0,
                size,
                size,
            );
            frame.rect_clipped(at, size / 2.0, color, clip);
        }
    } else if is_split {
        draw_split_indicator(
            app,
            frame,
            tab,
            (rect.x + TAB_PAD_X + 4.0, rect.y + rect.h / 2.0),
            active,
            clip,
        );
    } else if let Some(dot) = tab.group_mark().map(|mark| mark_color(p, mark)) {
        let at = Rect::new(
            rect.x + 10.0,
            rect.y + (rect.h - TAB_DOT) / 2.0,
            TAB_DOT,
            TAB_DOT,
        );
        frame.rect_clipped(at, TAB_DOT / 2.0, dot, clip);
    }
    let close = workspace::top_bar::tab_close(rect);
    if active || hovered {
        let on = app.pointer.hover == Hover::TerminalHeader(HeaderHit::Close(i));
        if on {
            frame.rect_clipped(close, close.h / 2.0, p.hover, clip);
        }
        icons::forge::x(
            frame,
            center(close),
            11.0,
            if on { p.text } else { p.text_muted },
            clip,
        );
    }
    // 移出标签栏、被裁掉的部分无法点击。
    hits.push((close.intersect(clip), HeaderHit::Close(i)));
    hits.push((rect.intersect(clip), HeaderHit::Tab(i)));
    None
}

/// 标签上状态点的颜色：等用户处理为警示色，失败、出错为红色，完成了还没看为强调色，有程序在
/// 运行为灰色。
pub(super) fn mark_color(p: &Palette, mark: crate::app::terminal::TabMark) -> Color {
    use crate::app::terminal::TabMark;
    match mark {
        TabMark::Blocked => p.warning,
        TabMark::Failed => p.error,
        TabMark::Finished => p.accent,
        TabMark::Busy => p.text_dim,
    }
}

/// 一个标签的底（与编辑区的标签相同）和名字，名字放不下时省略。
///
/// 参数 `(active, hovered)` 为真时分别是正在看的标签、鼠标悬停的标签。
fn draw_tab(
    app: &App,
    frame: &mut Frame<'_>,
    rect: Rect,
    clip: Rect,
    (label, text_x): (&str, f32),
    (active, hovered): (bool, bool),
    color: Color,
) {
    draw_terminal_tab_fill(frame, &app.palette, rect, active, hovered, clip);
    draw_tab_label(
        app,
        frame,
        rect,
        clip,
        label,
        (text_x, active || hovered),
        color,
    );
}

/// 把 `fg` 按 `t` 叠在不透明的 `bg` 上。
fn tab_mix(fg: Color, bg: Color, t: f32) -> Color {
    Color {
        r: bg.r + (fg.r - bg.r) * t,
        g: bg.g + (fg.g - bg.g) * t,
        b: bg.b + (fg.b - bg.b) * t,
        a: 1.0,
    }
}

/// 终端标签底：激活时是强调色 14% 的浅蓝底 + 40% 的淡蓝边框，悬停时浅灰底。
fn draw_terminal_tab_fill(
    frame: &mut Frame<'_>,
    p: &Palette,
    rect: Rect,
    active: bool,
    hovered: bool,
    clip: Rect,
) {
    if active {
        let border = tab_mix(p.accent, p.editor_bg, 0.40);
        let fill = tab_mix(p.accent, p.editor_bg, 0.14);
        frame.rect_clipped(rect, RADIUS_ROW, border, clip);
        if rect.w > 2.0 && rect.h > 2.0 {
            frame.rect_clipped(
                rect.inset(1.0, 1.0),
                (RADIUS_ROW - 1.0).max(0.0),
                fill,
                clip,
            );
        }
    } else if hovered {
        frame.rect_clipped(rect, RADIUS_ROW, p.hover, clip);
    }
}

/// 标签 `rect` 上的名字 `label`：路径截掉中间，其余截掉末尾；未显示关闭按钮时不预留右侧关闭区，给窄栏留出更多文字。
fn draw_tab_label(
    app: &App,
    frame: &mut Frame<'_>,
    rect: Rect,
    clip: Rect,
    label: &str,
    (text_x, has_close): (f32, bool),
    color: Color,
) {
    let tail = if has_close {
        workspace::top_bar::TAB_TAIL
    } else {
        TAB_PAD_X
    };
    let text_w = rect.w - text_x - tail;
    let text = Rect::new(rect.x + text_x, rect.y, text_w.max(0.0), TAB_H);
    // 路径的两端都有用；命令和进程名从头读，开头足以辨认。
    let label = if label.contains(['/', '\\']) {
        ellipsize(frame, label, app.fonts.ui, text.w)
    } else {
        truncate_end(frame, label, app.fonts.ui, text.w)
    };
    let clip = text.intersect(clip);
    ui_text(frame, app, text.x, text, &label, color, clip);
}

/// 终端结束时的说明和颜色：shell 退出了、伪终端断开了、或者辅助进程退出了；还能用时为 `None`。
fn end_note(app: &App) -> Option<(String, Color)> {
    let p = &*app.palette;
    if app.terminal.crashed {
        return Some((t!("terminal-helper-exited").to_string(), p.error));
    }
    let tab = app.terminal.tab()?;
    Some(match tab.ended? {
        TabEnd::Exited(_) if tab.run.is_some() && tab.stopped => {
            (t!("terminal-run-stopped").to_string(), p.text_dim)
        }
        TabEnd::Exited(0) if tab.run.is_some() => {
            (t!("terminal-run-finished").to_string(), p.text_dim)
        }
        TabEnd::Exited(code) => (t!("terminal-process-exited", code = code), p.text_dim),
        TabEnd::Disconnected => (t!("terminal-disconnected").to_string(), p.error),
    })
}

/// 终端结束后写在最后一行下面的一行：说明和「重新启动」按钮（↩ 也行）。
fn draw_end_notice(app: &mut App, frame: &mut Frame<'_>, row: Rect, clip: Rect) {
    let p = &*app.palette;
    let Some((note, color)) = end_note(app) else {
        return;
    };
    // 屏幕写满时写在最后一行上，遮住那一行。
    frame.surface_clipped(row, 0.0, p.terminal_bg, clip);
    ui_text(frame, app, row.x, row, &note, color, clip);
    // 运行配置的标签再次运行的是配置，不是打开 shell。代码插件打开的程序没有按钮。
    let label = match app.terminal.tab() {
        Some(tab) if tab.run.as_ref().is_some_and(|run| run.code) && !app.terminal.crashed => {
            return;
        }
        Some(tab) if tab.run.is_some() && !app.terminal.crashed => t!("terminal-run-again"),
        _ => t!("terminal-restart"),
    };
    let note_w = frame.measure(Font::ui(app.fonts.ui), &note);
    let label_w = frame.measure(Font::ui(app.fonts.ui), label);
    let button = Rect::new(
        row.x + note_w + 10.0,
        row.y,
        label_w + RESTART_ICON + 12.0,
        row.h,
    );
    let hovered = app.pointer.hover == Hover::TerminalHeader(HeaderHit::Restart);
    let fill = if hovered { p.hover } else { p.tab_fill };
    frame.rect_clipped(button, RADIUS_ROW, fill, clip);
    let icon = (
        button.x + 6.0 + icons::RETURN_KEY_WIDTH / 2.0,
        button.y + button.h / 2.0,
    );
    icons::return_key(frame, icon, p.text, clip);
    let text = button.x + 6.0 + RESTART_ICON;
    ui_text(frame, app, text, row, label, p.text, clip);
    app.hits.terminal.push((button, HeaderHit::Restart));
}

/// 在滚动条轨道上标出匹配的位置，当前匹配用强调色。匹配超过上限时等间隔取样。
fn draw_find_marks(
    frame: &mut Frame<'_>,
    app: &App,
    tab: &TermTab,
    find: &crate::app::terminal::TermFind,
    card: Rect,
    view: Rect,
) {
    /// 绘制的标记数量上限（个）：轨道高度的物理像素数远小于该值，超出的标记会落在相同像素上。
    const MAX_MARKS: usize = 2000;
    /// 标记的宽和高（逻辑像素）：宽度小于滚动条滑块，高度保证 1× 屏幕上至少 2 个物理像素。
    const MARK_SIZE: (f32, f32) = (4.0, 2.0);
    let p = &*app.palette;
    let lh = app.fonts.terminal_line_height;
    let content = (tab.display_len() as f32 * lh).max(view.h).max(1.0);
    let x = card.right() - 2.0 - MARK_SIZE.0;
    let mark = |frame: &mut Frame<'_>, at: usize, color: Color| {
        let display = tab.display_of(find.matches[at].0.line) as f32;
        let y = view.y + display * lh / content * view.h;
        let rect = Rect::new(x, y, MARK_SIZE.0, MARK_SIZE.1);
        frame.rect_clipped(rect, 0.0, color, view_clip(card, view));
    };
    let step = (find.matches.len() / MAX_MARKS).max(1);
    for at in (0..find.matches.len()).step_by(step) {
        mark(frame, at, p.search_ruler);
    }
    if let Some(current) = find.current.filter(|&i| i < find.matches.len()) {
        mark(frame, current, p.accent);
    }
}

/// 标记的裁剪范围：纵向为内容区，横向为面板，标记位于内容区右侧的留白内。
fn view_clip(card: Rect, view: Rect) -> Rect {
    Rect::new(card.x, view.y, card.w, view.h)
}

/// 查找条：浮在内容区右上角，与编辑区的查找条样式相同。
///
/// 从左到右是输入框、第几处和共几处、三个选项、上一处、下一处、关闭；没有匹配时上一处、下一处置灰。
fn draw_find(app: &mut App, frame: &mut Frame<'_>) {
    let p = &*app.palette;
    let Some(bar) = app.terminal_find_bar() else {
        return;
    };
    let Some(mut find) = app.terminal.find.take() else {
        return;
    };
    let focused = app.focus == Focus::TerminalFind
        && !app.terminal.borrowed()
        && !app.panes.drawing_background;
    // 只绘制细边框：查找条紧邻标签栏，阴影会投到标签栏上。
    frame.rounded(bar, RADIUS_TAB, p.popup_bg);
    stroke_card_border(
        frame,
        p,
        bar.inset(-0.5, -0.5),
        RADIUS_TAB + 0.5,
        bar.inset(-2.0, -2.0),
    );
    let inset = (bar.h - BUTTON_SMALL) / 2.0;
    let button = |i: f32| {
        let x = bar.right() - inset - BUTTON_SMALL - i * (BUTTON_SMALL + BUTTON_GAP);
        Rect::new(x, bar.y + inset, BUTTON_SMALL, BUTTON_SMALL)
    };
    let (close, next, previous) = (button(0.0), button(1.0), button(2.0));
    let hovered = |part| app.pointer.hover == Hover::TerminalHeader(HeaderHit::Find(part));
    let can_step = !find.matches.is_empty();
    // Forge TermFindBar：lucide ArrowUp / ArrowDown / X（均 14 号），.icon-button
    // 基础色 text-secondary、悬停 text-primary、禁用 opacity 0.4。
    let step_base = forge_secondary(p);
    for (rect, part) in [(previous, FindPart::Previous), (next, FindPart::Next)] {
        draw_button(frame, p, rect, bar, can_step && hovered(part), false);
    }
    draw_button(frame, p, close, bar, hovered(FindPart::Close), false);
    let step_color = |part| {
        if can_step && hovered(part) {
            p.text
        } else {
            step_base
        }
    };
    if can_step {
        icons::forge::arrow_up(
            frame,
            center(previous),
            14.0,
            step_color(FindPart::Previous),
            bar,
        );
        icons::forge::arrow_down(frame, center(next), 14.0, step_color(FindPart::Next), bar);
    } else {
        frame.with_opacity(0.4, |frame| {
            icons::forge::arrow_up(frame, center(previous), 14.0, step_base, bar);
            icons::forge::arrow_down(frame, center(next), 14.0, step_base, bar);
        });
    }
    let close_color = if hovered(FindPart::Close) {
        p.text
    } else {
        step_base
    };
    icons::forge::x(frame, center(close), 14.0, close_color, bar);

    // 选项位于按钮左侧，查找条窄于 `FIND_OPTIONS_MIN` 时不显示。
    let option = |i: f32| {
        let x = previous.x - 6.0 - (3.0 - i) * (TOGGLE_W + BUTTON_GAP) + BUTTON_GAP;
        Rect::new(x, previous.y, TOGGLE_W, BUTTON_SMALL)
    };
    let options = [
        (option(0.0), find.options.case_sensitive, FindPart::Case),
        (option(1.0), find.options.whole_word, FindPart::Word),
        (option(2.0), find.options.regex, FindPart::Regex),
    ];
    let show_options = bar.w >= FIND_OPTIONS_MIN;
    if show_options {
        draw_search_options(
            app,
            frame,
            options.map(|(rect, on, part)| (rect, on, hovered(part))),
            bar,
        );
    }
    let count = match (
        find.field.text().is_empty(),
        find.matches.len(),
        find.current,
    ) {
        (true, ..) => String::new(),
        _ if find.invalid => t!("workspace-find-regex-invalid").into(),
        (false, 0, _) if !find.loaded => t!("terminal-find-searching").into(),
        (false, 0, _) => t!("terminal-find-no-results").into(),
        (false, n, Some(i)) => format!("{}/{n}", i + 1),
        (false, n, None) => format!("{n}"),
    };
    let failed = find.invalid || (!count.is_empty() && find.loaded && !can_step);
    let count_color = if failed { p.error } else { p.text_dim };
    // 计数靠选项（没有选项时是按钮）左边，输入框用剩下的宽度。
    let right = if show_options {
        options[0].0.x - 6.0
    } else {
        previous.x - 6.0
    };
    let count_x = right - frame.measure(Font::ui(app.fonts.ui_small), &count);
    ui_text_small(frame, app, count_x, bar, &count, count_color, bar);
    let text_right = if count.is_empty() {
        right
    } else {
        count_x - 10.0
    };
    let left = bar.x + 12.0;
    let field = Rect::new(left, bar.y, (text_right - left).max(0.0), bar.h);
    let caret = draw_bar_field(
        app,
        frame,
        field,
        &mut find.field,
        t!("terminal-find-placeholder"),
        focused,
    );
    if focused && caret.is_some() {
        app.ime.cursor = caret;
    }
    app.terminal.find = Some(find);
    // 排在命中列表最前：查找条覆盖下方内容，优先响应点击。
    let shown = options.into_iter().filter(|_| show_options);
    let hits = shown
        .map(|(rect, _, part)| (rect, HeaderHit::Find(part)))
        .chain([
            (previous, HeaderHit::Find(FindPart::Previous)),
            (next, HeaderHit::Find(FindPart::Next)),
            (close, HeaderHit::Find(FindPart::Close)),
            (bar, HeaderHit::Find(FindPart::Bar)),
        ]);
    let hits: Vec<_> = hits.collect();
    app.hits.terminal.splice(0..0, hits);
}
