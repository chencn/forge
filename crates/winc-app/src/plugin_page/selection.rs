//! 沿已排好的行定位文本。按下时记录容器路径，拖动时只访问该路径和指针附近的文字。

use super::*;
use crate::app::plugins::pages::PluginPage;
use crate::app::preview::markdown::laid::line_box;
use cpui_render::{Direction, FontSystem};
use std::ops::Range;
use winc_typeset::Item;

impl PageRow {
    /// 当前行所属节点的选区，位置为原文字节偏移。
    pub(crate) fn selected(&self, page: &PluginPage) -> Option<Range<usize>> {
        let selection = page.view.selection.as_ref()?;
        (selection.target == *self.target.as_ref()?).then(|| selection.range())
    }

    fn offset(&self, pick: &mut Pick<'_>, x: f32, y: f32) -> Option<usize> {
        let size = pick.size;
        let index = |top: f32, line: f32, len: usize| {
            Some((((y - top) / line).floor().max(0.0) as usize).min(len.checked_sub(1)?))
        };
        let caret = |font, text: &str, left| {
            if pick.strict && (x < left || x > left + pick.fonts.measure(font, text)) {
                return None;
            }
            if pick.hover {
                return (!text.is_empty()).then_some(0);
            }
            Some(
                pick.fonts
                    .index_at(font, text, Direction::of(text), x - left),
            )
        };
        match &self.kind {
            RowKind::Text(lines) | RowKind::Muted(lines) => {
                let i = index(0.0, text_line(size), lines.len())?;
                let (start, text) = lines.iter().nth(i)?;
                Some(start + caret(Font::ui(size), text, 0.0)?)
            }
            RowKind::Rich(lines) => {
                let pad = if lines.tone.is_some() { TONE_PAD } else { 0.0 };
                if pick.strict && (y < pad || y >= self.h - pad) {
                    return None;
                }
                let i = index(pad, rich_line(size, lines.mono), lines.len())?;
                let mut runs = lines.runs(i);
                let mut run = runs.next()?;
                for next in runs {
                    if pad + next.x > x {
                        break;
                    }
                    run = next;
                }
                if run.text.is_empty() {
                    return (!pick.strict).then_some(run.start);
                }
                let font = rich_font(size, lines.mono, lines.style(run.span)?);
                Some(run.start + caret(font, run.text, pad + run.x)?)
            }
            RowKind::Code(lines, _) => {
                if pick.strict && (y < CODE_PAD_Y || y >= self.h - CODE_PAD_Y) {
                    return None;
                }
                let i = index(CODE_PAD_Y, code_line(size), lines.len())?;
                let runs = lines.row(i);
                if runs.is_empty() {
                    return (!pick.strict).then(|| lines.start(i));
                }
                let k = runs
                    .partition_point(|run| CODE_PAD_X + run.x <= x)
                    .saturating_sub(1);
                let run = runs.get(k)?;
                Some(run.start + caret(Font::mono(code_size(size)), &run.text, CODE_PAD_X + run.x)?)
            }
            RowKind::Typeset(row) => pick.typeset(row, x, y),
            _ => None,
        }
    }
}

struct Pick<'a> {
    hover: bool,
    activate: Option<Arc<str>>,
    page: &'a PluginPage,
    fonts: &'a FontSystem,
    size: f32,
    shown: &'a mut Vec<u32>,
    left: f32,
    scale: f32,
    mouse: (f32, f32),
    clip: Rect,
    strict: bool,
}

impl Pick<'_> {
    fn typeset(&mut self, row: &TypesetRow, x: f32, y: f32) -> Option<usize> {
        let block = &row.laid;
        let mut best = None;
        let mut distance = (f32::INFINITY, f32::INFINITY);
        let margin = 2.0 * self.size;
        block.visible(y - margin, y + margin, self.shown);
        let scroll = |at| {
            block.scroller_of(at).map_or(0.0, |s| {
                self.page
                    .view
                    .hscroll
                    .get(&(row.key, s as u16))
                    .copied()
                    .unwrap_or_default()
                    .clamp(0.0, block.scrolls[s].max())
            })
        };
        // 只在指针所在列内寻找最近的文字，避免换行较多的相邻单元格截获拖动。
        let column = self.shown.iter().find_map(|&item| {
            let at = item as usize;
            let Item::Table { rect, cols, .. } = &block.items[at] else {
                return None;
            };
            let point = x + scroll(at);
            if !rect.contains(point, y) {
                return None;
            }
            let mut left = rect.x;
            for width in cols.iter() {
                let right = left + width;
                if point < right {
                    return Some(left..right);
                }
                left = right;
            }
            None
        });
        for &item in self.shown.iter() {
            let at = item as usize;
            let Item::Text {
                x: left,
                baseline,
                text,
                font,
                span: Some(span),
                ..
            } = &block.items[at]
            else {
                continue;
            };
            if span.source.is_none() {
                continue;
            }
            if column.as_ref().is_some_and(|col| !col.contains(left)) {
                continue;
            }
            let off = scroll(at);
            let (top, h) = line_box(*baseline, font.size);
            let local = x + off - left;
            let width: f32 = span.advances.iter().sum();
            let d = (
                (top - y).max(y - top - h).max(0.0),
                (-local).max(local - width).max(0.0),
            );
            if d >= distance || self.strict && d != (0.0, 0.0) {
                continue;
            }
            if self.hover {
                return Some(0);
            }
            let mut pen = 0.0;
            let n = span
                .advances
                .iter()
                .take_while(|&&w| {
                    let before = pen;
                    pen += w;
                    local >= before + w * 0.5
                })
                .count();
            best = span.source_of(text, n).map(|byte| row.base + byte);
            distance = d;
        }
        best
    }

    fn row(
        &mut self,
        laid: &Laid,
        mut top: f32,
        mut route: Option<&mut Vec<usize>>,
        depth: usize,
    ) -> Option<(Arc<TextTarget>, usize, Rect)> {
        let (x, y) = self.mouse;
        let saved = route.as_ref().and_then(|r| r.get(depth)).copied();
        let dragging = saved.is_some();
        let index = if let Some(i) = saved {
            i
        } else {
            let mut hit = None;
            laid.visit(1, y - top, y - top + 0.01, &mut |i, row| {
                if (self.left + row.x..self.left + row.x + row.w).contains(&x) {
                    // 外层范围先于内层范围，后命中的节点更接近指针。
                    if let RowKind::Activation(id) = &row.kind {
                        if !self.hover {
                            self.activate = Some(id.clone());
                        }
                    } else {
                        hit = Some(i);
                    }
                }
            });
            let i = hit?;
            if let Some(r) = &mut route {
                r.push(i);
            }
            i
        };
        let row = laid.rows.get(index)?;
        let left = self.left + row.x;
        if let RowKind::Container {
            key,
            content,
            pad,
            end,
            ..
        } = &row.kind
        {
            let track = Rect::new(left, top + row.y, row.w, row.h).inset(0.0, *pad);
            self.clip = self.clip.intersect(track);
            if self.clip.h <= 0.0 || !dragging && !self.clip.contains(x, y) {
                return None;
            }
            let max = (content.h - track.h).max(0.0);
            let offset = key
                .as_ref()
                .map_or(0.0, |key| self.page.view.offset(key, max, *end));
            top = track.y - (offset * self.scale).round() / self.scale;
            return self.row(content, top, route, depth + 1);
        }
        let target = row.target.clone()?;
        let rows = match &row.kind {
            RowKind::Typeset(t) => {
                let first = index.checked_sub(t.index)?;
                laid.rows.get(first..first + t.count)?
            }
            _ => std::slice::from_ref(row),
        };
        let first = rows.first()?;
        let last = rows.last()?;
        let bounds = Rect::new(left, top + first.y, first.w, last.y + last.h - first.y);
        let y = if y < self.clip.y && bounds.y < self.clip.y {
            self.clip.y
        } else if y >= self.clip.bottom() && bounds.bottom() > self.clip.bottom() {
            (self.clip.bottom() - 0.01).max(self.clip.y)
        } else {
            y
        };
        let i = rows
            .partition_point(|r| top + r.y + r.h < y)
            .min(rows.len() - 1);
        let row = &rows[i];
        let byte = if dragging && y < bounds.y {
            0
        } else if dragging && y >= bounds.bottom() {
            usize::MAX
        } else {
            let local = (y - top - row.y).clamp(0.0, row.h);
            row.offset(self, x - left, local).or(match &row.kind {
                RowKind::Typeset(t) if dragging => Some(t.base),
                _ => None,
            })?
        };
        Some((target, byte, bounds))
    }
}

/// 节点留白可以激活，只有文字参与选区定位。
pub(crate) struct PagePoint {
    /// 节点、原文字节位置、节点范围和各级视口的交集。
    pub text: Option<(Arc<TextTarget>, usize, Rect, Rect)>,
    /// 指针下最内层的可激活节点。
    pub activate: Option<Arc<str>>,
}

impl PageLayout {
    /// 悬停时不记录路径，只检查文字范围。
    pub(crate) fn text_at(
        &mut self,
        page: &PluginPage,
        fonts: &FontSystem,
        area: Rect,
        mouse: (f32, f32),
        mut route: Option<&mut Vec<usize>>,
        strict: bool,
    ) -> Option<PagePoint> {
        let (left, origin, scale) = self.placement;
        let top = origin - (page.scroll.clamp(0.0, self.max_scroll) * scale).round() / scale;
        let index = if let Some(&i) = route.as_ref().and_then(|r| r.first()) {
            i
        } else {
            let i = self
                .blocks
                .partition_point(|b| top + b.y + b.laid.h <= mouse.1);
            if let Some(r) = &mut route {
                r.push(i);
            }
            i
        };
        let block = self.blocks.get(index)?;
        let mut pick = Pick {
            hover: route.is_none(),
            activate: None,
            page,
            fonts,
            size: self.key.font[0],
            shown: &mut self.shown,
            left,
            scale,
            mouse,
            clip: area,
            strict,
        };
        let text = pick
            .row(&block.laid, top + block.y, route, 1)
            .map(|(target, byte, bounds)| (target, byte, bounds, pick.clip));
        (text.is_some() || pick.activate.is_some()).then_some(PagePoint {
            text,
            activate: pick.activate,
        })
    }
}
