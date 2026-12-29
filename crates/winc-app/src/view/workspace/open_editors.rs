//! 侧栏文件视图顶部的「已打开的编辑器」面板绘制。

use std::collections::HashMap;
use std::f32::consts::FRAC_PI_2;

use super::*;
use crate::app::{OUTLINE_GAP, OUTLINE_TOP, OpenEditorTarget};

/// 折叠箭头中心距标题行左边的距离（逻辑像素），与文件树一级目录箭头对齐。
const ARROW: f32 = 18.0;
/// 标题文字距标题行左边的距离（逻辑像素），与文件树一级目录图标对齐。
const TITLE: f32 = 28.0;

/// 绘制侧栏文件视图顶部的「已打开的编辑器」面板。
pub(in crate::view) fn draw_open_editors(app: &mut App, frame: &mut Frame<'_>) {
    let area = app.layout.open_editors;
    if area.w <= 0.0 || area.h <= 0.0 {
        app.hits.open_editors.clear();
        return;
    }
    let p = &*app.palette;
    let mut hits = Vec::new();
    draw_header(app, frame, area, &mut hits);
    let list = app.open_editors_list();
    if list.h > 0.0 {
        draw_rows(app, frame, list, &mut hits);
    }
    // 面板底部分隔线，将「已打开的编辑器」与下方文件树隔开。
    frame.rect_clipped(
        Rect::new(
            area.x + 8.0,
            area.bottom() - 1.0,
            (area.w - 16.0).max(0.0),
            1.0,
        ),
        0.0,
        p.separator,
        area,
    );
    app.hits.open_editors = hits;
}

/// 绘制标题行：折叠箭头、标题与打开数量。
fn draw_header(
    app: &App,
    frame: &mut Frame<'_>,
    clip: Rect,
    hits: &mut Vec<(Rect, OpenEditorTarget)>,
) {
    let p = &*app.palette;
    let header = app.open_editors_header();
    let band = Rect::new(
        header.x + 8.0,
        header.y + OUTLINE_TOP,
        (header.w - 16.0).max(0.0),
        (header.h - OUTLINE_TOP - OUTLINE_GAP).max(0.0),
    );
    let hovered = app.pointer.hover == Hover::OpenEditor(OpenEditorTarget::Header);
    if hovered {
        let shade = Rect::new(band.x, band.y + 1.0, band.w, band.h - 2.0);
        frame.rect_clipped(shade, RADIUS_ROW, p.hover, clip);
    }
    let cy = band.y + band.h / 2.0;
    let turned = if app.panels.open_editors.collapsed {
        0.0
    } else {
        FRAC_PI_2
    };
    icons::chevron_turned(frame, (header.x + ARROW, cy), 6.0, turned, p.text_dim, clip);
    let title = t!("workspace-open-editors");
    let size = app.fonts.ui_small;
    let end = label(
        frame,
        app,
        size,
        (header.x + TITLE, band),
        title,
        if hovered { p.text } else { p.text_muted },
        clip,
    );
    let count = app.editor.tabs().len().to_string();
    label(
        frame,
        app,
        size,
        (end + 6.0, band),
        &count,
        p.text_dim,
        clip,
    );
    hits.push((band, OpenEditorTarget::Header));
}

/// 绘制已打开标签页列表：文件图标、文件名、同名消歧目录、未保存圆点与悬停关闭按钮。
fn draw_rows(
    app: &App,
    frame: &mut Frame<'_>,
    list: Rect,
    hits: &mut Vec<(Rect, OpenEditorTarget)>,
) {
    let p = &*app.palette;
    let tabs = app.editor.tabs();
    let active_id = app.editor.active().map(|doc| doc.id);
    let root = app.editor.root();

    // 统计同名文件，只有出现重名时才追加相对目录用于区分。
    let mut counts: HashMap<String, usize> = HashMap::new();
    for doc in tabs {
        *counts.entry(doc.name().into_owned()).or_insert(0) += 1;
    }

    let scroll = app.panels.open_editors.scroll;
    for (i, doc) in tabs.iter().enumerate() {
        let y = list.y + i as f32 * TREE_ROW - scroll;
        if y + TREE_ROW <= list.y || y >= list.bottom() {
            continue;
        }
        let row = Rect::new(list.x + 8.0, y, (list.w - 16.0).max(0.0), TREE_ROW);
        let clip = row.intersect(list);
        if clip.h <= 0.0 {
            continue;
        }
        let id = doc.id;
        let is_active = active_id == Some(id);
        let row_hovered = matches!(
            app.pointer.hover,
            Hover::OpenEditor(OpenEditorTarget::Row(h) | OpenEditorTarget::Close(h)) if h == id
        );
        let close_hovered = app.pointer.hover == Hover::OpenEditor(OpenEditorTarget::Close(id));

        if is_active {
            frame.rect_clipped(row, RADIUS_ROW, p.selected, list);
        } else if row_hovered {
            frame.rect_clipped(row, RADIUS_ROW, p.hover, list);
        }

        // 在「已打开的编辑器」折叠箭头正下方绘制缩进参考线，与文件树一致。
        if app.config.tree_show_indent_guides != Some(false) {
            let guide_x = (list.x + ARROW).round();
            frame.rect_clipped(
                Rect::new(guide_x, row.y, 1.0, row.h),
                0.0,
                p.indent_guide,
                clip,
            );
        }

        let cy = icon_center_y(app, row, app.fonts.ui);
        let name = doc.name().into_owned();
        let icon_x = list.x + TITLE + 1.5;
        let x = draw_file_icon(frame, app, (icon_x, cy), &name, clip) + 6.0;

        // 右端区域：悬停显示关闭按钮，未悬停且有未保存修改时显示圆点。
        let close_rect = Rect::new(
            row.right() - BUTTON_SMALL - 2.0,
            row.y + (row.h - BUTTON_SMALL) / 2.0,
            BUTTON_SMALL,
            BUTTON_SMALL,
        );
        let right_end = if row_hovered {
            if close_hovered {
                frame.rect_clipped(close_rect, RADIUS_ROW, p.hover, clip);
            }
            let color = if close_hovered { p.text } else { p.text_muted };
            icons::close(frame, center(close_rect), 8.0, color, clip);
            hits.push((close_rect.intersect(list), OpenEditorTarget::Close(id)));
            close_rect.x - 4.0
        } else if doc.is_dirty() {
            let (cx, cy) = center(close_rect);
            frame.rect_clipped(Rect::new(cx - 3.0, cy - 3.0, 6.0, 6.0), 3.0, p.accent, clip);
            close_rect.x - 4.0
        } else {
            row.right() - 6.0
        };

        let text_clip = Rect::new(x, row.y, (right_end - x).max(0.0), row.h).intersect(clip);
        let color = if is_active || row_hovered {
            p.text
        } else {
            p.text_muted
        };
        let end = ui_text(frame, app, x, row, &name, color, text_clip);

        if counts.get(&name).copied().unwrap_or(0) > 1
            && let Some(dir) = doc.path.as_deref().and_then(std::path::Path::parent)
        {
            let rel = root
                .and_then(|r| dir.strip_prefix(r).ok())
                .unwrap_or(dir)
                .display()
                .to_string();
            if !rel.is_empty() {
                let dx = end + 6.0;
                let avail = (text_clip.right() - dx).max(0.0);
                if avail > 12.0 {
                    let short = ellipsize(frame, &rel, app.fonts.ui_small, avail);
                    ui_text_small(frame, app, dx, row, &short, p.text_dim, text_clip);
                }
            }
        }

        hits.push((row.intersect(list), OpenEditorTarget::Row(id)));
    }
}
