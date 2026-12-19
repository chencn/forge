//! 基于 `winc_preview::markdown::Markdown` 的插件详情内联渲染器（带单槽位预排版缓存）。
//!
//! 文档在后台线程解析为 [`Markdown`]，主线程仅在文档指针、可用宽度或字号变化时执行一次
//! 折行与表格列宽测量，结果存入单槽位 [`CachedMdLayout`]；后续滚轮、悬停与过渡帧直接按视口
//! 裁剪绘制图元，避免每帧重复测字与分配。

use std::sync::Arc;

use cpui_render::{Font, Frame, Rect};
use winc_preview::markdown::{Block, IMAGE_MARK, Inline, Markdown};

use super::super::label;
use crate::app::App;
use crate::theme::*;
use crate::view::{ui_text, ui_text_small};

/// 单个正在展示的 Markdown 文档的预排版缓存（只保留当前一份，切换即替换，不堆积内存）。
#[derive(Debug)]
pub(crate) struct CachedMdLayout {
    doc_key: usize,
    room: u32,
    font_bits: u32,
    /// 排版总高度（逻辑像素）。
    pub(crate) height: f32,
    items: Vec<MdItem>,
}

#[derive(Debug, Clone, Copy)]
enum MdTone {
    Primary,
    Muted,
    Dim,
}

#[derive(Debug, Clone, Copy)]
enum MdFill {
    GroupBg,
    Hover,
    Separator,
    AccentBar,
}

#[derive(Debug)]
enum MdItem {
    Text {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        size: f32,
        small: bool,
        mono: bool,
        tone: MdTone,
        text: String,
    },
    Rect {
        rect: Rect,
        radius: [f32; 4],
        fill: MdFill,
    },
}

/// 在 `(x, y)` 处以宽度 `room` 绘制已解析的 Markdown 文档，命中缓存时零测字、零分配，
/// 返回绘制完成后的底部 `y` 坐标。
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_markdown_cached(
    app: &mut App,
    frame: &mut Frame<'_>,
    x: f32,
    y: f32,
    room: f32,
    doc: &Arc<Markdown>,
    clip: Rect,
) -> f32 {
    if room < 24.0 {
        return y;
    }
    let doc_key = Arc::as_ptr(doc) as usize;
    let room_key = room.round().max(0.0) as u32;
    let font_bits = app.fonts.ui.to_bits();

    let hit =
        app.settings.plugin_md_layout.as_ref().is_some_and(|c| {
            c.doc_key == doc_key && c.room == room_key && c.font_bits == font_bits
        });
    if !hit {
        let built = build_layout(app, frame, room, doc, doc_key, room_key, font_bits);
        app.settings.plugin_md_layout = Some(built);
    }

    let Some(cached) = app.settings.plugin_md_layout.as_ref() else {
        return y;
    };
    let p = &*app.palette;
    for item in &cached.items {
        match item {
            MdItem::Rect { rect, radius, fill } => {
                let shifted = Rect::new(x + rect.x, y + rect.y, rect.w, rect.h);
                if shifted.bottom() < clip.y || shifted.y > clip.bottom() {
                    continue;
                }
                let color = match fill {
                    MdFill::GroupBg => p.group_bg,
                    MdFill::Hover => p.hover,
                    MdFill::Separator => p.separator,
                    MdFill::AccentBar => p.accent.alpha(0.45),
                };
                frame.rect_clipped(shifted, *radius, color, clip);
            }
            MdItem::Text {
                x: ix,
                y: iy,
                w,
                h,
                size,
                small,
                mono,
                tone,
                text,
            } => {
                let at = Rect::new(x + *ix, y + *iy, *w, *h);
                if at.bottom() < clip.y || at.y > clip.bottom() {
                    continue;
                }
                let color = match tone {
                    MdTone::Primary => p.text,
                    MdTone::Muted => p.text_muted,
                    MdTone::Dim => p.text_dim,
                };
                if *mono {
                    let baseline = at.y + (at.h + *size * 0.72) / 2.0;
                    frame.text(
                        Font::mono(*size),
                        (at.x, baseline),
                        text,
                        color,
                        at.intersect(clip),
                    );
                } else if *small {
                    ui_text_small(frame, app, at.x, at, text, color, at.intersect(clip));
                } else if (*size - app.fonts.ui).abs() > 0.1 {
                    label(frame, app, *size, (at.x, at), text, color, clip);
                } else {
                    ui_text(frame, app, at.x, at, text, color, clip);
                }
            }
        }
    }
    y + cached.height
}

fn build_layout(
    app: &App,
    frame: &mut Frame<'_>,
    room: f32,
    doc: &Markdown,
    doc_key: usize,
    room_key: u32,
    font_bits: u32,
) -> CachedMdLayout {
    let mut items = Vec::new();
    let height = layout_blocks(app, frame, 0.0, 0.0, room, &doc.blocks, true, &mut items);
    CachedMdLayout {
        doc_key,
        room: room_key,
        font_bits,
        height,
        items,
    }
}

#[allow(clippy::too_many_arguments)]
fn layout_blocks(
    app: &App,
    frame: &mut Frame<'_>,
    x: f32,
    mut y: f32,
    room: f32,
    blocks: &[Block],
    top_level: bool,
    out: &mut Vec<MdItem>,
) -> f32 {
    let mut first = true;
    for block in blocks {
        match block {
            Block::Heading(level, inline) => {
                let text = plain_inline(inline);
                if text.is_empty() {
                    continue;
                }
                if !first {
                    y += if *level <= 2 { 14.0 } else { 9.0 };
                }
                let size = match *level {
                    1 => app.fonts.ui + 3.5,
                    2 => app.fonts.ui + 2.0,
                    _ => app.fonts.ui + 0.5,
                };
                let line_h = (size + 8.0).round();
                for line in
                    crate::layout::wrap_text(&text, room, |s| frame.measure(Font::ui(size), s))
                {
                    out.push(MdItem::Text {
                        x,
                        y,
                        w: room,
                        h: line_h,
                        size,
                        small: false,
                        mono: false,
                        tone: MdTone::Primary,
                        text: line.to_owned(),
                    });
                    y += line_h;
                }
                if *level <= 2 {
                    y += 3.0;
                    out.push(MdItem::Rect {
                        rect: Rect::new(x, y, room, 1.0),
                        radius: [0.0; 4],
                        fill: MdFill::Separator,
                    });
                    y += 8.0;
                } else {
                    y += 4.0;
                }
                first = false;
            }
            Block::Paragraph(inline) => {
                let text = plain_inline(inline);
                if text.is_empty() {
                    continue;
                }
                for line in crate::layout::wrap_text(&text, room, |s| {
                    frame.measure(Font::ui(app.fonts.ui), s)
                }) {
                    out.push(MdItem::Text {
                        x,
                        y,
                        w: room,
                        h: 20.0,
                        size: app.fonts.ui,
                        small: false,
                        mono: false,
                        tone: MdTone::Primary,
                        text: line.to_owned(),
                    });
                    y += 20.0;
                }
                y += if top_level { 8.0 } else { 4.0 };
                first = false;
            }
            Block::Code { text, .. } => {
                y = layout_code_block(app, x, y, room, text, out);
                first = false;
            }
            Block::Quote(_, inner) => {
                let start_y = y;
                let qx = x + 12.0;
                let qroom = (room - 12.0).max(0.0);
                y = layout_blocks(app, frame, qx, y, qroom, inner, false, out);
                let bar_h = (y - start_y - 6.0).max(0.0);
                if bar_h > 0.0 {
                    out.push(MdItem::Rect {
                        rect: Rect::new(x + 2.0, start_y + 2.0, 2.5, bar_h),
                        radius: [1.0; 4],
                        fill: MdFill::AccentBar,
                    });
                }
                y += 4.0;
                first = false;
            }
            Block::List(start, items) => {
                let indent = 18.0;
                let lroom = (room - indent).max(0.0);
                for (i, item) in items.iter().enumerate() {
                    let marker = match (item.task, start) {
                        (Some(true), _) => "☑".to_owned(),
                        (Some(false), _) => "☐".to_owned(),
                        (None, Some(n)) => format!("{}.", n + i as u64),
                        (None, None) => "•".to_owned(),
                    };
                    out.push(MdItem::Text {
                        x: x + 2.0,
                        y,
                        w: indent,
                        h: 20.0,
                        size: app.fonts.ui,
                        small: false,
                        mono: false,
                        tone: MdTone::Dim,
                        text: marker,
                    });
                    y = layout_blocks(app, frame, x + indent, y, lroom, &item.blocks, false, out);
                }
                y += 4.0;
                first = false;
            }
            Block::Table(_, rows, has_header) => {
                if !rows.is_empty() {
                    y = layout_table(app, frame, x, y, room, rows, *has_header, out);
                    first = false;
                }
            }
            Block::Rule(_) => {
                y += 6.0;
                out.push(MdItem::Rect {
                    rect: Rect::new(x, y, room, 1.0),
                    radius: [0.0; 4],
                    fill: MdFill::Separator,
                });
                y += 10.0;
                first = false;
            }
            Block::Details {
                summary, blocks, ..
            } => {
                let title = plain_inline(summary);
                if !title.is_empty() {
                    out.push(MdItem::Text {
                        x,
                        y,
                        w: room,
                        h: 20.0,
                        size: app.fonts.ui,
                        small: false,
                        mono: false,
                        tone: MdTone::Muted,
                        text: title,
                    });
                    y += 22.0;
                }
                y = layout_blocks(
                    app,
                    frame,
                    x + 10.0,
                    y,
                    (room - 10.0).max(0.0),
                    blocks,
                    false,
                    out,
                );
                first = false;
            }
            Block::Footnote(_, inner) => {
                y = layout_blocks(app, frame, x, y, room, inner, false, out);
                first = false;
            }
            Block::Math(expr, _) => {
                y = layout_code_block(app, x, y, room, expr, out);
                first = false;
            }
        }
    }
    y
}

fn layout_code_block(
    app: &App,
    x: f32,
    y: f32,
    room: f32,
    text: &str,
    out: &mut Vec<MdItem>,
) -> f32 {
    let lines: Vec<&str> = text.lines().collect();
    if lines.is_empty() {
        return y;
    }
    let pad = 10.0;
    let line_h = 17.0;
    let box_h = pad * 2.0 + lines.len() as f32 * line_h;
    let rect = Rect::new(x, y + 2.0, room, box_h);
    out.push(MdItem::Rect {
        rect,
        radius: [RADIUS_ROW; 4],
        fill: MdFill::GroupBg,
    });
    let size = app.fonts.ui_small.max(11.0);
    let inner_w = (room - pad * 2.0).max(0.0);
    for (i, line) in lines.iter().enumerate() {
        out.push(MdItem::Text {
            x: rect.x + pad,
            y: rect.y + pad + i as f32 * line_h,
            w: inner_w,
            h: line_h,
            size,
            small: false,
            mono: true,
            tone: MdTone::Primary,
            text: (*line).to_owned(),
        });
    }
    rect.bottom() + 10.0
}

#[allow(clippy::too_many_arguments)]
fn layout_table(
    app: &App,
    frame: &mut Frame<'_>,
    x: f32,
    y: f32,
    room: f32,
    rows: &[Vec<Inline>],
    has_header: bool,
    out: &mut Vec<MdItem>,
) -> f32 {
    let cols = rows.iter().map(Vec::len).max().unwrap_or(0);
    if cols == 0 {
        return y;
    }
    let cell_pad_x = 10.0;
    let cell_pad_y = 6.0;
    let line_h = 17.0;
    let small = Font::ui(app.fonts.ui_small);

    let plain_rows: Vec<Vec<String>> = rows
        .iter()
        .map(|row| row.iter().map(plain_inline).collect())
        .collect();
    let mut natural = vec![56.0_f32; cols];
    let mut header_min = vec![52.0_f32; cols];
    for (r, row) in plain_rows.iter().enumerate() {
        for (c, cell) in row.iter().enumerate() {
            let w = frame.measure(small, cell) + cell_pad_x * 2.0;
            natural[c] = natural[c].max(w.min(room * 0.55));
            if has_header && r == 0 {
                // 尽量保证表头单个单词不被硬截断（例如 `Program` 不会断成 `Progra\nm`）。
                let max_word = cell
                    .split_whitespace()
                    .map(|word| frame.measure(small, word) + cell_pad_x * 2.0 + 4.0)
                    .fold(52.0_f32, f32::max);
                header_min[c] = max_word.min(room / cols as f32);
            }
        }
    }
    let total_nat: f32 = natural.iter().sum();
    let mut col_w: Vec<f32> = if total_nat > 0.0 {
        natural
            .iter()
            .enumerate()
            .map(|(c, &w)| ((w / total_nat) * room).max(header_min[c]))
            .collect()
    } else {
        vec![room / cols as f32; cols]
    };
    // 若满足表头最小宽后总宽略超出 `room`，仅从最宽的列按比例扣回。
    let sum_w: f32 = col_w.iter().sum();
    if sum_w > room + 0.5 {
        let excess = sum_w - room;
        let slack: f32 = col_w
            .iter()
            .enumerate()
            .map(|(c, &w)| (w - header_min[c]).max(0.0))
            .sum();
        if slack > 0.5 {
            for (c, w) in col_w.iter_mut().enumerate() {
                let s = (*w - header_min[c]).max(0.0);
                *w -= excess * (s / slack);
            }
        }
    }

    // 一次折行同时得出每行高度与每格文本，不再二次折行。
    let mut wrapped_rows: Vec<(f32, Vec<Vec<String>>)> = Vec::with_capacity(plain_rows.len());
    let mut table_h = 0.0_f32;
    for row in &plain_rows {
        let mut max_lines = 1usize;
        let mut cells = Vec::with_capacity(row.len());
        for (c, cell) in row.iter().enumerate() {
            let avail = (col_w[c] - cell_pad_x * 2.0).max(16.0);
            let lines: Vec<String> =
                crate::layout::wrap_text(cell, avail, |s| frame.measure(small, s))
                    .into_iter()
                    .map(str::to_owned)
                    .collect();
            max_lines = max_lines.max(lines.len().max(1));
            cells.push(lines);
        }
        let rh = max_lines as f32 * line_h + cell_pad_y * 2.0;
        table_h += rh;
        wrapped_rows.push((rh, cells));
    }

    let table_rect = Rect::new(x, y + 2.0, room, table_h);
    out.push(MdItem::Rect {
        rect: table_rect,
        radius: [RADIUS_ROW; 4],
        fill: MdFill::GroupBg,
    });

    let mut ry = table_rect.y;
    for (r, (rh, cells)) in wrapped_rows.into_iter().enumerate() {
        let is_hdr = has_header && r == 0;
        if is_hdr {
            out.push(MdItem::Rect {
                rect: Rect::new(table_rect.x, ry, room, rh),
                radius: [RADIUS_ROW, RADIUS_ROW, 0.0, 0.0],
                fill: MdFill::Hover,
            });
        } else if r > 0 {
            out.push(MdItem::Rect {
                rect: Rect::new(table_rect.x, ry, room, 1.0),
                radius: [0.0; 4],
                fill: MdFill::Separator,
            });
        }
        let mut cx = table_rect.x;
        for (c, lines) in cells.into_iter().enumerate() {
            let w = col_w[c];
            let avail = (w - cell_pad_x * 2.0).max(16.0);
            let tone = if is_hdr || c == 0 {
                MdTone::Primary
            } else {
                MdTone::Muted
            };
            for (li, line) in lines.into_iter().enumerate() {
                out.push(MdItem::Text {
                    x: cx + cell_pad_x,
                    y: ry + cell_pad_y + li as f32 * line_h,
                    w: avail,
                    h: line_h,
                    size: app.fonts.ui_small,
                    small: true,
                    mono: false,
                    tone,
                    text: line,
                });
            }
            cx += w;
        }
        ry += rh;
    }
    table_rect.bottom() + 10.0
}

/// 从 [`Inline`] 提取干净的可读文本（过滤行内图片占位符并折叠多余空白）。
fn plain_inline(inline: &Inline) -> String {
    inline
        .text
        .chars()
        .filter(|&c| c != IMAGE_MARK)
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}
