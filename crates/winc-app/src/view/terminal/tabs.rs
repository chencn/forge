//! 横向终端标签栏的排版与绘制。

use super::*;
use crate::app::AuxTab;
use crate::app::terminal::strip::{TAB_SQUEEZED, fit_named_tabs, tabs_narrowed};

pub(super) fn draw_header_tabs(
    app: &mut App,
    frame: &mut Frame<'_>,
    area: Rect,
    y: f32,
) -> (f32, Vec<(Rect, HeaderHit)>) {
    let (area, mut hits) = draw_search_tab(app, frame, area, y);
    let aux_shown = app.aux_tab_shown_in_group(app.terminal.group_at);
    if !aux_shown && app.terminal_tab_list().is_some() {
        return (area.x, hits);
    }
    let (x, more) = draw_horizontal(app, frame, area, y);
    hits.extend(more);
    (x, hits)
}

/// 面板里有辅助标签时，在最左边依次绘制：大纲，「搜索」标签列出查找结果，其余以放进来的
/// 条目种类为名（如「书签」）；返回终端标签可用的区域和可点的部位。
fn draw_search_tab(
    app: &App,
    frame: &mut Frame<'_>,
    area: Rect,
    y: f32,
) -> (Rect, Vec<(Rect, HeaderHit)>) {
    // 辅助标签放在辅助标签所在面板的第一栏。
    if !app.aux_tab_group(app.terminal.group_at) {
        return (area, Vec::new());
    }
    let dock = app.terminal.group_dock(app.terminal.group_at);
    let tabs = app.aux_tabs_in(dock);
    if tabs.is_empty() {
        return (area, Vec::new());
    }
    let p = &*app.palette;
    let shown = app.shown_aux_tab_in(dock);
    // 几个结果标签合起来最多占标签栏的四成，终端标签总有地方。
    let most =
        ((area.w * 0.4 - TAB_GAP * (tabs.len() - 1) as f32) / tabs.len() as f32).max(TAB_SQUEEZED);
    let mut hits = Vec::new();
    let mut x = area.x;
    for tab in tabs {
        let label = aux_label(tab);
        let w = tab_width(frame.measure(Font::ui(app.fonts.ui), label), TAB_PAD_X).min(most);
        let rect = Rect::new(x, y, w, TAB_H);
        let clip = rect.intersect(area);
        let active = shown == Some(tab);
        let hovered = matches!(
            app.pointer.hover,
            Hover::TerminalHeader(HeaderHit::AuxTab(t) | HeaderHit::AuxClose(t)) if t == tab
        );
        let color = if active { p.text } else { p.text_muted };
        draw_tab(
            app,
            frame,
            rect,
            clip,
            (label, TAB_PAD_X),
            (active, hovered),
            color,
        );
        let close = workspace::top_bar::tab_close(rect);
        if active || hovered {
            let on = app.pointer.hover == Hover::TerminalHeader(HeaderHit::AuxClose(tab));
            workspace::top_bar::draw_tab_close(frame, p, close, on, clip);
        }
        if clip.w > 0.0 {
            hits.push((close.intersect(clip), HeaderHit::AuxClose(tab)));
            hits.push((clip, HeaderHit::AuxTab(tab)));
        }
        x = rect.right() + TAB_GAP;
    }
    (
        Rect::new(x, area.y, (area.right() - x).max(0.0), area.h),
        hits,
    )
}

/// 辅助标签上的名字。
pub(super) fn aux_label(tab: AuxTab) -> &'static str {
    match tab {
        AuxTab::Outline => winc_i18n::t!("workspace-outline-title"),
        AuxTab::Debug => winc_i18n::t!("debug-title"),
        AuxTab::Problems => winc_i18n::t!("lsp-problems-title"),
        AuxTab::Result(None) => winc_i18n::t!("workspace-search-dock-tab"),
        AuxTab::Result(Some(kind)) => kind.title(),
    }
}

fn draw_horizontal(
    app: &mut App,
    frame: &mut Frame<'_>,
    area: Rect,
    y: f32,
) -> (f32, Vec<(Rect, HeaderHit)>) {
    let p = &*app.palette;
    let (left, room) = (area.x, area.w);
    let at = app.terminal.group_at;
    let visible: Vec<bool> = (0..app.terminal.tabs.len())
        .map(|index| app.tab_visible_in_window(at, index))
        .collect();
    // 按名字量出当前工具窗口里可见标签的宽度；另一个工具窗口的标签宽度记为 0，不占位置。
    let mut names = Vec::new();
    app.terminal.strip.wanted.clear();
    for (index, tab) in app.terminal.tabs.iter().enumerate() {
        if !visible[index] {
            app.terminal.strip.wanted.push(0.0);
            continue;
        }
        // 正在改名字的标签跟着输入的字变宽。
        let label = match &app.terminal.rename {
            Some((id, field)) if *id == tab.id => field.text(),
            _ => tab.label(),
        };
        let text = frame.measure(Font::ui(app.fonts.ui), label);
        let width = tab_width(text, tab_text_x(tab));
        names.push(width);
        app.terminal.strip.wanted.push(width);
    }
    let mut visible_widths = Vec::with_capacity(names.len());
    fit_named_tabs(&names, room, &mut visible_widths);
    let strip = &mut app.terminal.strip;
    strip.sizes.clear();
    let mut next_width = 0;
    for &shown in &visible {
        if shown {
            strip.sizes.push(visible_widths[next_width]);
            next_width += 1;
        } else {
            strip.sizes.push(0.0);
        }
    }
    let widths = &app.terminal.strip.sizes;
    // 最窄时仍放不下：标签栏可以横向滚动，切换标签或增减标签时滚到正在看的标签；超出的部分裁剪，
    // 「+」始终显示。还没有标签（刚打开、shell 尚未启动）时不滚动。
    let span = |n: usize| {
        let mut sum = 0.0;
        let mut count = 0;
        for &width in widths.iter().take(n) {
            if width > 0.0 {
                sum += width + TAB_GAP;
                count += 1;
            }
        }
        (sum - if count > 0 { TAB_GAP } else { 0.0 }).max(0.0)
    };
    let total = span(widths.len());
    let max_scroll = (total - room).max(0.0);
    let active = app.terminal.active;
    let current = app
        .terminal
        .tabs
        .get(active)
        .map(|tab| (tab.id, widths.len(), room));
    let mut scroll = app.terminal.strip.scroll;
    if app.terminal.strip.revealed != current {
        app.terminal.strip.revealed = current;
        let start = (span(active + 1) - widths.get(active).copied().unwrap_or(0.0)).max(0.0);
        scroll = scroll.min(start).max(span(active + 1) - room);
    }
    let scroll = scroll.clamp(0.0, max_scroll);
    app.terminal.strip.scroll = scroll;
    app.terminal.strip.max_scroll = max_scroll;
    app.terminal.strip.start = left - scroll;
    let dragged = app.dragged_terminal_tab();
    let mut rename = app.terminal.rename.take();
    let mut caret = None;
    let strip = &app.terminal.strip;
    let mut hits = Vec::new();
    let mut x = left - scroll;
    let mut lifted = None;
    // 每个位置先绘制在该处关闭的标签（内容淡出后宽度收起），再绘制该处的标签：新建的标签从零宽
    // 展开，内容随后淡入；拖动中的标签最后绘制，位于其他标签之上。
    for slot in 0..=widths.len() {
        let width = widths.get(slot).copied();
        if width != Some(0.0) {
            for ghost in strip.closing.iter().filter(|g| g.at == slot) {
                let t = ghost.clock.progress();
                let rect = Rect::new(x, y, ghost.size, TAB_H);
                let clip = rect.intersect(area);
                frame.with_opacity(ghost.fade.fade_out(), |frame| {
                    let color = if ghost.active { p.text } else { p.text_muted };
                    let state = (ghost.active, false);
                    draw_tab(
                        app,
                        frame,
                        rect,
                        clip,
                        (&ghost.label, TAB_TEXT_X),
                        state,
                        color,
                    );
                });
                x += (ghost.size + TAB_GAP) * (1.0 - t);
            }
        }
        let Some(w) = width else {
            break;
        };
        if w <= 0.0 || !visible[slot] {
            continue;
        }
        let tab = &app.terminal.tabs[slot];
        let grow = strip.grow(tab.id);
        match dragged {
            Some((id, at)) if id == tab.id => lifted = Some((slot, at)),
            _ => {
                let rect = Rect::new(x + strip.slide(tab.id), y, w, TAB_H);
                let clip = Rect::new(rect.x, y, w * grow, TAB_H).intersect(area);
                frame.with_opacity(reveal(grow), |frame| {
                    let field = rename.as_mut();
                    caret = caret.or(draw_terminal_tab(
                        app, frame, slot, rect, clip, &mut hits, field,
                    ));
                });
            }
        }
        x += (w + TAB_GAP) * grow;
    }
    if let Some((slot, at)) = lifted {
        let rect = Rect::new(at, y, widths[slot], TAB_H);
        let field = rename.as_mut();
        caret = caret.or(draw_terminal_tab(
            app, frame, slot, rect, area, &mut hits, field,
        ));
    }
    app.terminal.rename = rename;
    if caret.is_some() {
        app.ime.cursor = caret;
    }
    // 放不下时被裁掉的一端渐隐，强度随离两端的距离变化，与编辑区标签栏相同。
    let edge = workspace::top_bar::TAB_FADE;
    for (hidden, x, opaque_left) in [
        (scroll, area.x, true),
        (max_scroll - scroll, area.right() - edge, false),
    ] {
        if hidden > 0.0 {
            let rect = Rect::new(x, y, edge, TAB_H);
            frame.with_opacity((hidden / edge).min(1.0), |frame| {
                super::fade(app, frame, rect, p.editor_bg, opaque_left);
            });
        }
    }

    // 标签已经收窄时「+」固定在最右端：新建标签时其他标签立即收窄、新标签从零宽展开，按当前宽度
    // 计算会使「+」先左移，再随动画右移。
    let end = area.right() + TAB_GAP;
    let new_x = if tabs_narrowed(&app.terminal.strip.wanted, widths) {
        end
    } else {
        x.min(end)
    };
    (new_x, hits)
}
