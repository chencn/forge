//! 标签条和折叠面板标题的绘制。标题记入命中范围，点击时切换打开的子节点。

use std::f32::consts::FRAC_PI_2;
use std::time::Instant;

use super::*;
use crate::plugin_page::{TAB_H, TAB_PAD, TabTitle};

/// 标签条上打开的标题下方强调线的粗细（逻辑像素）。
const UNDERLINE: f32 = 2.0;
/// 折叠面板标题中展开记号所占的宽度（逻辑像素）。
const MARK_W: f32 = 24.0;
/// 轻量披露行箭头旋转时长（秒）。
const DISCLOSURE_ANIM_SECS: f32 = 0.15;

/// 在 `rect` 中绘制标签组 `key` 的标签条：各标题 `titles`，打开的标题 `open` 下方有强调线。
pub(super) fn draw_strip(
    app: &mut App,
    frame: &mut Frame<'_>,
    paint: &mut RowPaint,
    (key, titles, open, bleed, loading, closable): (
        &Arc<str>,
        &[TabTitle],
        Option<u16>,
        bool,
        bool,
        bool,
    ),
    rect: Rect,
) {
    let (size, area) = (app.fonts.ui, paint.area);
    let (rule_x, rule_w) = if bleed && !paint.in_card {
        (area.x, area.w)
    } else {
        (rect.x, rect.w)
    };
    let rule = Rect::new(rule_x, rect.bottom() - 1.0, rule_w, 1.0);
    frame.rect(rule.intersect(area), app.palette.separator);
    if loading {
        let band = Rect::new(rule_x, rect.bottom() - 2.0, rule_w, 2.0);
        super::draw_indeterminate_bar(app, frame, band, 1.0, app.palette.accent, area);
    }
    for (at, title) in titles.iter().enumerate() {
        let tab = Rect::new(rect.x + title.x, rect.y + title.y, title.w, TAB_H);
        let chosen = open == Some(at as u16);
        let can_close = closable && tab.w >= 28.0;
        let base_hit = app.hits.plugin_page.len();
        let (close_hovered, tab_hovered) = if can_close {
            (
                app.pointer.hover == Hover::PluginPage(base_hit),
                app.pointer.hover == Hover::PluginPage(base_hit + 1),
            )
        } else {
            (false, app.pointer.hover == Hover::PluginPage(base_hit))
        };
        let hovered = tab_hovered || close_hovered;
        if hovered && !chosen {
            frame.rect_clipped(tab.inset(0.0, 3.0), RADIUS_ROW, app.palette.hover, area);
        }
        let p = &app.palette;
        let color = if chosen || hovered {
            p.text
        } else {
            p.text_muted
        };
        let right_pad = if can_close { 24.0 } else { TAB_PAD };
        let room = (tab.w - TAB_PAD - right_pad).max(0.0);
        let label = clipped(&mut paint.labels, frame, &title.text, size, room);
        ui_text(frame, app, tab.x + TAB_PAD, tab, label, color, area);
        if can_close {
            let close_rect = Rect::new(
                tab.right() - 21.0,
                tab.y + ((tab.h - 18.0) / 2.0).round(),
                18.0,
                18.0,
            );
            let show_close = chosen || hovered;
            if show_close {
                if close_hovered {
                    frame.rect_clipped(close_rect, RADIUS_ROW, p.hover, area);
                }
                let close_ink = if close_hovered { p.text } else { p.text_dim };
                icons::close(frame, center(close_rect), 7.0, close_ink, area);
            }
            push_hit(
                app,
                (close_rect, area),
                paint.doc,
                Arc::clone(key),
                HitKind::TabClose(at as u16, title.mark),
            );
        }
        if chosen {
            let line = Rect::new(tab.x, tab.bottom() - UNDERLINE, tab.w, UNDERLINE);
            frame.rect(line.intersect(area), app.palette.accent);
            if paint.focused(key) {
                let ring = tab.inset(-1.0, 1.0);
                let accent = app.palette.accent;
                super::super::dialog::focus_outline(
                    frame,
                    ring,
                    RADIUS_ROW + 2.0,
                    accent,
                    paint.ring,
                );
            }
        }
        push_hit(
            app,
            (tab, area),
            paint.doc,
            Arc::clone(key),
            HitKind::Tab(at as u16, title.mark),
        );
    }
}

/// 绘制按 `angle`（弧度，0 朝右，π/2 朝下）旋转的纤细折叠小箭头。
fn draw_rotating_chevron(
    frame: &mut Frame<'_>,
    (cx, cy): (f32, f32),
    angle: f32,
    color: Color,
    area: Rect,
) {
    let (sin, cos) = angle.sin_cos();
    let rot = |dx: f32, dy: f32| (cx + dx * cos - dy * sin, cy + dx * sin + dy * cos);
    let p0 = rot(-2.2, -3.8);
    let p1 = rot(2.0, 0.0);
    let p2 = rot(-2.2, 3.8);
    let strokes = [
        cpui_render::Stroke::Line(p0.0, p0.1, p1.0, p1.1),
        cpui_render::Stroke::Line(p1.0, p1.1, p2.0, p2.1),
    ];
    frame.stroke(&strokes, 1.4, color, area);
}

/// 计算轻量披露行当前的箭头旋转角度（0 朝右，π/2 朝下），动画期间请求持续重绘。
fn disclosure_angle(app: &mut App, doc: DocumentId, key: &Arc<str>, index: u16, open: bool) -> f32 {
    let target = if open { FRAC_PI_2 } else { 0.0 };
    let Some(page) = app.plugin_page_mut(doc) else {
        return target;
    };
    let entry_key = (Arc::clone(key), index);
    let now = Instant::now();
    let settled = now
        .checked_sub(std::time::Duration::from_secs(1))
        .unwrap_or(now);
    let anim_start = match page.view.disclosures.get_mut(&entry_key) {
        Some((prev, started)) if *prev != open => {
            *prev = open;
            *started = now;
            Some(*started)
        }
        Some((_, started)) => Some(*started),
        None => {
            if page.view.disclosures.len() >= 128 {
                page.view.disclosures.clear();
            }
            page.view.disclosures.insert(entry_key, (open, settled));
            None
        }
    };
    let Some(started) = anim_start else {
        return target;
    };
    let raw = (now.saturating_duration_since(started).as_secs_f32() / DISCLOSURE_ANIM_SECS)
        .clamp(0.0, 1.0);
    if raw >= 1.0 {
        return target;
    }
    app.request_redraw();
    let eased = 1.0 - (1.0 - raw).powi(3);
    if open {
        eased * FRAC_PI_2
    } else {
        (1.0 - eased) * FRAC_PI_2
    }
}

/// 在 `rect` 中绘制折叠面板 `key` 第 `index` 个子节点的标题 `title`，`id` 是标题的标识。
/// `open` 为真时记号朝下，`cursor` 为真且焦点在折叠面板上时显示焦点，`subtle` 为真时用
/// 轻量无底色披露行样式。
pub(super) fn draw_head(
    app: &mut App,
    frame: &mut Frame<'_>,
    paint: &mut RowPaint,
    (key, (index, id), title, open, cursor, subtle): (
        &Arc<str>,
        (u16, u64),
        &str,
        bool,
        bool,
        bool,
    ),
    rect: Rect,
) {
    let (size, area) = (app.fonts.ui, paint.area);
    let hovered = app.pointer.hover == Hover::PluginPage(app.hits.plugin_page.len());
    if subtle {
        let angle = disclosure_angle(app, paint.doc, key, index, open);
        let p = &app.palette;
        if hovered {
            frame.rect_clipped(rect, RADIUS_ROW, p.hover, area);
        }
        let ink = if hovered { p.text } else { p.text_muted };
        draw_rotating_chevron(
            frame,
            (rect.x + 16.0, rect.y + rect.h / 2.0),
            angle,
            ink,
            area,
        );
        let text_x = rect.x + 30.0;
        let room = (rect.w - 38.0).max(0.0);
        let label = clipped(&mut paint.labels, frame, title, size, room);
        ui_text(frame, app, text_x, rect, label, ink, area);
    } else {
        let p = &app.palette;
        let fill = match hovered {
            true => p.hover,
            false => p.text.alpha(if p.dark { 0.05 } else { 0.04 }),
        };
        frame.rect_clipped(rect, RADIUS_ROW, fill, area);
        let (cx, cy) = (rect.x + MARK_W / 2.0, rect.y + rect.h / 2.0);
        let mark = match open {
            true => [(cx - 4.0, cy - 2.0), (cx + 4.0, cy - 2.0), (cx, cy + 3.0)],
            false => [(cx - 2.0, cy - 4.0), (cx - 2.0, cy + 4.0), (cx + 3.0, cy)],
        };
        frame.polygon(&mark, p.text_muted, area);
        let room = (rect.w - MARK_W - TAB_PAD).max(0.0);
        let label = clipped(&mut paint.labels, frame, title, size, room);
        ui_text(frame, app, rect.x + MARK_W, rect, label, p.text, area);
    }
    if cursor && paint.focused(key) {
        let ring = rect.inset(-2.0, -2.0);
        let accent = app.palette.accent;
        super::super::dialog::focus_outline(frame, ring, RADIUS_ROW + 2.0, accent, paint.ring);
    }
    push_hit(
        app,
        (rect, area),
        paint.doc,
        Arc::clone(key),
        HitKind::Tab(index, id),
    );
}
