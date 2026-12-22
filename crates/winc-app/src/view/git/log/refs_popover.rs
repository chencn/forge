//! 提交完整引用弹窗：点击提交行「+N」徽章后展示该提交的全部本地分支、远程分支与标签，
//! 支持完整名称查看、一键复制、双击直接签出和右键弹出分支/标签专属菜单。

use cpui_render::{Font, Frame, Rect, StrokeStyle};
use winc_editor::git::Ref;
use winc_i18n::t;

use super::*;
use crate::app::git::log::RefPopoverHit;
use crate::icons::RefMark;

const MIN_W: f32 = 260.0;
const MAX_W: f32 = 440.0;
const MAX_BODY_H: f32 = 280.0;
const HEADER_H: f32 = 28.0;
const FOOTER_H: f32 = 24.0;
const SECTION_H: f32 = 18.0;
const SECTION_GAP: f32 = 6.0;
const ROW_H: f32 = 24.0;
const ROW_GAP: f32 = 2.0;
const BODY_PAD: f32 = 5.0;
const PAD_X: f32 = 10.0;
const ROW_INSET: f32 = 6.0;
const COPY_BTN: f32 = 20.0;
const MARGIN: f32 = 12.0;

struct RefItem {
    label_index: usize,
    prefix: Option<String>,
    text: String,
    ink: Color,
    prefix_ink: Color,
    mark: RefMark,
    is_head: bool,
}

/// 绘制已打开的提交完整引用弹窗（未打开或已离开日志时自动收起）。
pub(in crate::view) fn draw_refs_popover(app: &mut App, frame: &mut Frame<'_>) {
    let Some(popover) = app.git.log.refs_popover.clone() else {
        return;
    };
    if !app.log_active() {
        app.git.log.refs_popover = None;
        return;
    }
    let Some((row_idx, commit)) = app.log_view().and_then(|v| {
        v.commits
            .iter()
            .enumerate()
            .find(|(_, c)| popover.key.matches(c))
            .map(|(i, c)| (i, c.clone()))
    }) else {
        app.git.log.refs_popover = None;
        return;
    };
    // 跟随列表滚动动态更新锚点；当对应提交行滚出可视区域时自动收起弹窗。
    let Some(anchor) = app.log_refs_anchor(row_idx) else {
        app.git.log.refs_popover = None;
        return;
    };

    let p = &*app.palette;
    let size = app.fonts.ui_small;
    let mut local = Vec::new();
    let mut remote = Vec::new();
    let mut tags = Vec::new();
    let labels = commit.labels();
    let total = labels.len();
    for (idx, (r, merged_remote)) in labels.into_iter().enumerate() {
        let (prefix, text, ink, prefix_ink, mark, is_head) = match r {
            Ref::Detached => (
                None,
                r.label(merged_remote),
                p.accent,
                p.accent,
                RefMark::Commit,
                true,
            ),
            Ref::Head(_) => (
                None,
                r.label(merged_remote),
                p.accent,
                p.accent,
                RefMark::Branch,
                true,
            ),
            Ref::Branch(_) => (
                None,
                r.label(merged_remote),
                p.text,
                p.text,
                RefMark::Branch,
                false,
            ),
            Ref::Remote(name) => {
                let (pfx, branch) = split_remote(name);
                (
                    pfx,
                    branch,
                    p.text_muted,
                    p.text_dim,
                    RefMark::Remote,
                    false,
                )
            }
            Ref::Tag(_) => (
                None,
                r.label(merged_remote),
                p.warning,
                p.warning,
                RefMark::Tag,
                false,
            ),
        };
        let item = RefItem {
            label_index: idx,
            prefix,
            text,
            ink,
            prefix_ink,
            mark,
            is_head,
        };
        match r {
            Ref::Head(_) | Ref::Branch(_) | Ref::Detached => local.push(item),
            Ref::Remote(_) => remote.push(item),
            Ref::Tag(_) => tags.push(item),
        }
    }

    let sections: [(&str, Vec<RefItem>); 3] = [
        (t!("git-log-refs-local"), local),
        (t!("git-log-refs-remote"), remote),
        (t!("git-log-refs-tags"), tags),
    ];
    let active_sections: Vec<(&str, Vec<RefItem>)> = sections
        .into_iter()
        .filter(|(_, items)| !items.is_empty())
        .collect();
    if active_sections.is_empty() {
        app.git.log.refs_popover = None;
        return;
    }

    // 计算弹窗宽度（自适应最长名称）与内容高度。
    let mut widest = frame.measure(Font::ui(size), t!("git-log-refs-hint")) + 2.0 * PAD_X;
    let mut content_h = BODY_PAD;
    for (i, (_, items)) in active_sections.iter().enumerate() {
        if i > 0 {
            content_h += SECTION_GAP;
        }
        let gaps = items.len().saturating_sub(1) as f32 * ROW_GAP;
        content_h += SECTION_H + items.len() as f32 * ROW_H + gaps;
        for item in items {
            let pfx_w = item
                .prefix
                .as_deref()
                .map_or(0.0, |s| frame.measure(Font::ui(size), s));
            let text_w = frame.measure(Font::ui(size), &item.text);
            // 左留白 + 图标 16 + 文字 + 右侧复制按钮 + 间距
            let row_w = ROW_INSET * 2.0 + 24.0 + pfx_w + text_w + COPY_BTN + 14.0;
            widest = widest.max(row_w);
        }
    }
    content_h += BODY_PAD;

    let win = app.layout.window;
    let max_w = MAX_W.min((win.w - 2.0 * MARGIN).max(MIN_W));
    let w = widest.clamp(MIN_W, max_w).ceil();
    let body_h = content_h.min(MAX_BODY_H);
    let total_h = (HEADER_H + body_h + FOOTER_H).ceil();

    // 优先贴在锚点右对齐的下方，空间不够时翻到上方，并限制在窗口内。
    let mut x = anchor.right() - w;
    x = x.clamp(MARGIN, (win.w - w - MARGIN).max(MARGIN));
    let below = anchor.bottom() + 6.0;
    let y = if below + total_h <= win.h - MARGIN {
        below
    } else {
        (anchor.y - total_h - 6.0).clamp(MARGIN, (win.h - total_h - MARGIN).max(MARGIN))
    };
    let panel = Rect::new(x.round(), y.round(), w, total_h);
    let max_scroll = (content_h - body_h).max(0.0);
    let scroll = popover.scroll.clamp(0.0, max_scroll);

    // 浮窗底板与阴影。
    frame.shadow(panel, 10.0, 20.0, 6.0, p.shadow.alpha(0.22), None);
    frame.rounded(panel, 10.0, p.popup_bg);
    frame.stroke_rounded(panel, 10.0, StrokeStyle::new(1.0), p.popup_border, panel);

    // 标题栏：左「引用 (N)」，右短提交号。
    let header = Rect::new(panel.x, panel.y, panel.w, HEADER_H);
    let title = t!("git-log-refs-title", count = total);
    ui_text_small(frame, app, panel.x + PAD_X, header, &title, p.text, header);
    let oid = short(&commit.oid);
    let oid_w = frame.measure(Font::mono(size), oid);
    mono(
        app,
        frame,
        (panel.right() - PAD_X - oid_w, header),
        oid,
        p.text_dim,
        header,
    );
    frame.rect(
        Rect::new(panel.x + 1.0, header.bottom() - 1.0, panel.w - 2.0, 1.0),
        p.separator,
    );

    // 主体列表（支持滚动）。
    let body = Rect::new(panel.x + 1.0, header.bottom(), panel.w - 2.0, body_h);
    let (mx, my) = app.mouse();
    let mut hits = Vec::new();
    let mut cy = body.y + BODY_PAD - scroll;

    for (sec_idx, (sec_title, items)) in active_sections.iter().enumerate() {
        if sec_idx > 0 {
            cy += SECTION_GAP;
        }
        let sec_rect = Rect::new(body.x + PAD_X, cy, body.w - 2.0 * PAD_X, SECTION_H);
        if sec_rect.bottom() > body.y && sec_rect.y < body.bottom() {
            ui_text_small(
                frame, app, sec_rect.x, sec_rect, sec_title, p.text_dim, body,
            );
        }
        cy += SECTION_H;

        for (item_idx, item) in items.iter().enumerate() {
            if item_idx > 0 {
                cy += ROW_GAP;
            }
            let row = Rect::new(body.x + ROW_INSET, cy, body.w - 2.0 * ROW_INSET, ROW_H);
            if row.bottom() > body.y && row.y < body.bottom() {
                let row_hit = row.intersect(body);
                let row_hovered = row_hit.contains(mx, my);
                if row_hovered {
                    frame.rect_clipped(row, RADIUS_ROW, p.hover, body);
                } else if item.is_head {
                    frame.rect_clipped(row, RADIUS_ROW, p.accent.alpha(p.accent.a * 0.10), body);
                }

                // 左侧图标。
                let icon_center = (row.x + 12.0, row.y + row.h / 2.0);
                icons::ref_mark(frame, item.mark, icon_center, item.ink, body);

                // 右侧复制按钮（悬停时显示）。
                let copy_rect = Rect::new(
                    row.right() - COPY_BTN - 4.0,
                    row.y + (row.h - COPY_BTN) / 2.0,
                    COPY_BTN,
                    COPY_BTN,
                );
                let text_right = if row_hovered {
                    copy_rect.x - 6.0
                } else {
                    row.right() - 8.0
                };
                let text_x = row.x + 24.0;
                let avail = (text_right - text_x).max(0.0);

                let (pfx, text, _) =
                    fit_prefixed(frame, item.prefix.as_deref(), &item.text, size, avail);
                let mut tx = text_x;
                if let Some(pfx) = &pfx {
                    tx = ui_text_small(frame, app, tx, row, pfx, item.prefix_ink, body);
                }
                ui_text_small(frame, app, tx, row, &text, item.ink, body);

                if row_hovered {
                    let copy_hit = copy_rect.intersect(body);
                    let copy_hovered = copy_hit.contains(mx, my);
                    if copy_hovered {
                        frame.rect_clipped(copy_rect, 4.0, p.selected_inactive, body);
                    }
                    let copy_ink = if copy_hovered { p.text } else { p.text_muted };
                    icons::copy(frame, center(copy_rect), copy_ink, body);
                    if copy_hit.w > 0.0 && copy_hit.h > 0.0 {
                        hits.push((copy_hit, RefPopoverHit::Copy(item.label_index)));
                    }
                } else if item.is_head {
                    // 非悬停时在当前签出分支右侧显示勾选标记，一眼辨认当前 HEAD。
                    icons::check(frame, center(copy_rect), 9.0, p.accent, body);
                }
                if row_hit.w > 0.0 && row_hit.h > 0.0 {
                    hits.push((row_hit, RefPopoverHit::Row(item.label_index)));
                }
            }
            cy += ROW_H;
        }
    }

    // 内容超出可见高度时绘制细滚动条指示器。
    if max_scroll > 0.0 {
        let track_h = (body.h - 8.0).max(12.0);
        let thumb_h = (track_h * (body_h / content_h)).max(24.0).min(track_h);
        let thumb_y = body.y + 4.0 + (track_h - thumb_h) * (scroll / max_scroll);
        let thumb = Rect::new(body.right() - 5.0, thumb_y, 3.0, thumb_h);
        frame.rect_clipped(thumb, 1.5, p.text_dim.alpha(0.35), body);
    }

    // 底部提示栏。
    let footer = Rect::new(panel.x, body.bottom(), panel.w, FOOTER_H);
    frame.rect(
        Rect::new(panel.x + 1.0, footer.y, panel.w - 2.0, 1.0),
        p.separator,
    );
    ui_text_small(
        frame,
        app,
        panel.x + PAD_X,
        footer,
        t!("git-log-refs-hint"),
        p.text_dim,
        footer,
    );

    if let Some(state) = &mut app.git.log.refs_popover {
        state.anchor = anchor;
        state.rect = panel;
        state.hits = hits;
        state.scroll = scroll;
        state.max_scroll = max_scroll;
    }
}
