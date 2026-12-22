//! Git 面板的绘制：卡片、标题行（各个日志的标签，「移至编辑区」和隐藏），以及其中的日志；
//! 编辑区模式下日志自己的标题栏也在这里绘制。

use crate::app::git::panel::{PANEL_HEADER, PanelHit};
use crate::view::*;

/// 标题行中按钮的边长（逻辑像素），与终端面板标题行的按钮相同。
const BUTTON: f32 = 24.0;
/// 标题行按钮之间、标签之间的间距（逻辑像素）。
const GAP: f32 = 4.0;
/// 标签中文字两侧的留白（逻辑像素）。
const TAB_PAD: f32 = 10.0;
/// 标签图标占用的宽度（逻辑像素）：图标约 12 宽，与文字相隔 5。
const TAB_ICON: f32 = 17.0;
/// 标签上关闭按钮的宽度（逻辑像素）：图标约 7 宽，左右各留约 4。
const TAB_CLOSE: f32 = 16.0;
/// 文字与关闭按钮之间、关闭按钮与标签右边之间的空隙（逻辑像素）。
const TAB_INNER: f32 = 4.0;
/// 一个标签最宽的宽度（逻辑像素）：文件历史的标题较长，放不下时截短。
const TAB_MAX: f32 = 220.0;

/// 绘制 Git 面板；面板模式下面板显示着或在显示、隐藏的过渡中时绘制。
pub(in crate::view) fn draw_git_panel(app: &mut App, frame: &mut Frame<'_>) {
    let panel = &app.git.panel;
    if !panel.docked || panel.docs.is_empty() || app.layout.git_panel.h <= 0.0 {
        return;
    }
    let card = app.layout.git_panel;
    let p = &*app.palette;
    frame.surface(card, p.editor_bg);
    let header = Rect::new(card.x, card.y, card.w, PANEL_HEADER);
    let mut hits = Vec::new();
    let buttons = draw_buttons(app, frame, header, &mut hits);
    draw_tabs(
        app,
        frame,
        Rect::new(header.x, header.y, buttons - header.x, header.h),
        &mut hits,
    );
    frame.rect(
        Rect::new(card.x, header.bottom() - 1.0, card.w, 1.0),
        p.separator,
    );
    // 正在隐藏时画出来的位置不记下：面板正在滑走，点击落到下面的部件上。
    let shown = app.git_panel_shown();
    if shown {
        app.hits.git_panel = hits;
    }
    let kept = (!shown).then(|| std::mem::take(&mut app.hits.log));
    if let Some(id) = app.log_doc().map(|d| d.id) {
        crate::view::git::log::draw_log(app, frame, id);
    }
    for (rect, _) in &mut app.hits.log {
        *rect = rect.intersect(card);
    }
    if let Some(kept) = kept {
        app.hits.log = kept;
    }
}

/// 编辑区模式下的 Git 日志工具窗口标题栏：左侧分支图标和当前日志标题，右侧「移至面板」「收起」，
/// 与底部 Git 面板的按钮布局一致。
pub(in crate::view) fn draw_editor_header(app: &mut App, frame: &mut Frame<'_>, title: &str) {
    let card = app.layout.editor;
    let header = Rect::new(card.x, card.y, card.w, PANEL_HEADER);
    let palette = std::sync::Arc::clone(&app.palette);
    let p = &*palette;
    let y = header.y + (header.h - BUTTON) / 2.0;
    let slot = |i: usize| {
        let x = header.right() - 8.0 - (i + 1) as f32 * BUTTON - i as f32 * GAP;
        Rect::new(x, y, BUTTON, BUTTON)
    };
    let mut hits = Vec::new();
    let items = [PanelHit::Hide, PanelHit::ToPanel];
    for (i, hit) in items.into_iter().enumerate() {
        let rect = slot(i);
        let on = app.pointer.hover == Hover::GitPanel(hit);
        draw_button(frame, p, rect, header, on, false);
        let color = if on { p.text } else { forge_secondary(p) };
        let c = center(rect);
        match hit {
            // 与终端/运行编辑区页签一致：收起 Minus、移至面板 PanelBottom。
            PanelHit::Hide => icons::forge::minus(frame, c, 15.0, color, header),
            _ => icons::forge::panel_bottom(frame, c, 15.0, color, header),
        }
        hits.push((rect, hit));
    }
    let buttons_left = slot(items.len() - 1).x;
    let x = header.x + 12.0;
    let icon_center = (x + 5.0, header.y + header.h / 2.0);
    icons::branch_small(frame, icon_center, p.accent, header);
    let text_x = x + TAB_ICON;
    let avail = (buttons_left - GAP - text_x - 8.0).max(0.0);
    let text = ellipsize(frame, title, app.fonts.ui_small, avail);
    if !text.is_empty() {
        ui_text_small(frame, app, text_x, header, &text, p.text, header);
    }
    frame.rect(
        Rect::new(header.x, header.bottom() - 1.0, header.w, 1.0),
        p.separator,
    );
    if !app.panes.drawing_background && app.log_active() {
        app.hits.git_panel = hits;
    }
}

/// 绘制标题行右端的按钮：「作为页签显示」（移到编辑器，即终端/运行的「最大化」语义）和
/// 隐藏；图标与终端/运行标题栏一致。没有面板全局铺满。返回最左一个按钮左边的横坐标。
fn draw_buttons(
    app: &App,
    frame: &mut Frame<'_>,
    header: Rect,
    hits: &mut Vec<(Rect, PanelHit)>,
) -> f32 {
    let p = &*app.palette;
    let y = header.y + (header.h - BUTTON) / 2.0;
    let slot = |i: usize| {
        let x = header.right() - 8.0 - (i + 1) as f32 * BUTTON - i as f32 * GAP;
        Rect::new(x, y, BUTTON, BUTTON)
    };
    let items = [PanelHit::Hide, PanelHit::ToEditor];
    for (i, hit) in items.into_iter().enumerate() {
        let rect = slot(i);
        let on = app.pointer.hover == Hover::GitPanel(hit);
        draw_button(frame, p, rect, header, on, false);
        let color = if on { p.text } else { forge_secondary(p) };
        let c = center(rect);
        match hit {
            // 与终端/运行标题行一致：收起 Minus、「最大化」=作为编辑区页签显示 Maximize2，
            // 不是面板全局铺满。
            PanelHit::Hide => icons::forge::minus(frame, c, 15.0, color, header),
            _ => icons::forge::maximize_2(frame, c, 15.0, color, header),
        }
        hits.push((rect, hit));
    }
    slot(items.len() - 1).x - GAP
}

/// 绘制标题行左侧各个日志的标签：仅有单个主日志时直接显示纯标题（无底色与关闭按钮）；多个
/// 标签或文件历史时显示标签胶囊，悬停或选中时右端出现关闭按钮。放不下全部标签时从显示的那个
/// 往前留出能放下的几个，显示的标签总在标题行中。
fn draw_tabs(app: &App, frame: &mut Frame<'_>, area: Rect, hits: &mut Vec<(Rect, PanelHit)>) {
    let p = &*app.palette;
    let size = app.fonts.ui_small;
    let y = area.y + (area.h - BUTTON) / 2.0;
    if let [doc] = app.git.panel.docs.as_slice()
        && !doc.log.as_deref().is_some_and(|v| v.query.path.is_some())
    {
        let title = doc.title.as_deref().unwrap_or_default();
        let x = area.x + 12.0;
        let icon_center = (x + 5.0, area.y + area.h / 2.0);
        icons::branch_small(frame, icon_center, p.accent, area);
        let avail = (area.right() - (x + TAB_ICON) - 8.0).max(0.0);
        let text = ellipsize(frame, title, size, avail);
        ui_text_small(frame, app, x + TAB_ICON, area, &text, p.text, area);
        return;
    }
    let chrome = TAB_PAD + TAB_ICON + 2.0 * TAB_INNER + TAB_CLOSE;
    let labels: Vec<(std::borrow::Cow<'_, str>, f32, bool)> = (app.git.panel.docs.iter())
        .map(|doc| {
            let title = doc.title.as_deref().unwrap_or_default();
            let text = ellipsize(frame, title, size, TAB_MAX - chrome);
            let w = frame.measure(Font::ui(size), &text) + chrome;
            let is_history = doc.log.as_deref().is_some_and(|v| v.query.path.is_some());
            (text, w, is_history)
        })
        .collect();
    let shown = app.git.panel.at;
    let room = area.w - 8.0;
    let mut start = shown.min(labels.len().saturating_sub(1));
    let mut used = labels.get(start).map_or(0.0, |(_, w, _)| *w);
    while start > 0 && used + GAP + labels[start - 1].1 <= room {
        start -= 1;
        used += GAP + labels[start].1;
    }
    let mut x = area.x + 8.0;
    for (i, (text, w, is_history)) in labels.iter().enumerate().skip(start) {
        if x + w > area.right() && i != shown {
            break;
        }
        let tab = Rect::new(x, y, *w, BUTTON);
        let close_x = tab.right() - TAB_INNER - TAB_CLOSE;
        let close = Rect::new(close_x, y + 4.0, TAB_CLOSE, BUTTON - 8.0);
        let hovered = matches!(
            app.pointer.hover,
            Hover::GitPanel(PanelHit::Tab(t) | PanelHit::Close(t)) if t == i
        );
        let fill = if i == shown {
            Some(p.selected_inactive)
        } else if hovered {
            Some(p.hover)
        } else {
            None
        };
        if let Some(fill) = fill {
            frame.rect_clipped(tab, RADIUS_ROW, fill, area);
        }
        let icon_center = (tab.x + TAB_PAD + 5.0, tab.y + tab.h / 2.0);
        let icon_color = if i == shown { p.accent } else { p.text_muted };
        if *is_history {
            icons::history(frame, icon_center, icon_color, area);
        } else {
            icons::branch_small(frame, icon_center, icon_color, area);
        }
        let color = if i == shown { p.text } else { p.text_muted };
        ui_text_small(
            frame,
            app,
            tab.x + TAB_PAD + TAB_ICON,
            tab,
            text,
            color,
            area,
        );
        if hovered || i == shown {
            let on = app.pointer.hover == Hover::GitPanel(PanelHit::Close(i));
            if on {
                frame.rect_clipped(close, RADIUS_ROW, p.hover, area);
            }
            let color = if on { p.text } else { p.text_dim };
            icons::close(frame, center(close), 6.0, color, area);
            hits.push((close.intersect(area), PanelHit::Close(i)));
        }
        hits.push((tab.intersect(area), PanelHit::Tab(i)));
        x = tab.right() + GAP;
    }
}
