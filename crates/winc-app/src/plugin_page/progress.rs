//! 分帧排版时复用已完成的行，仅保留一个尚未折完的段落或列表。

use super::*;
use crate::app::plugins::pages::{NodeKind, PageNode};
use std::collections::VecDeque;
use std::ops::Range;

/// 各行只保存原文中的字节范围。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Lines {
    node: Arc<PageNode>,
    item: usize,
    ranges: Vec<Range<u32>>,
}

impl Lines {
    pub(super) fn len(&self) -> usize {
        self.ranges.len()
    }

    /// 按排版顺序返回每行的原文起点和文字。
    pub(crate) fn iter(&self) -> impl ExactSizeIterator<Item = (usize, &str)> {
        let text = match &self.node.kind {
            NodeKind::Text(s)
            | NodeKind::Muted(s)
            | NodeKind::Heading(s)
            | NodeKind::Progress { text: s, .. }
            | NodeKind::Link { text: s, .. } => s.as_str(),
            NodeKind::List { items, .. } => &items[self.item],
            _ => "",
        };
        self.ranges.iter().map(move |r| {
            let start = r.start as usize;
            (start, &text[start..r.end as usize])
        })
    }

    pub(super) fn is_empty(&self) -> bool {
        self.ranges.is_empty()
    }

    pub(super) fn bytes(&self) -> usize {
        self.ranges.capacity() * size_of::<Range<u32>>()
    }
}

#[derive(Debug, Default)]
pub(super) struct Progress {
    completed: VecDeque<PageRow>,
    pub(super) rich: Option<rich::Wrapping>,
    markers: usize,
    widest: f32,
    ranges: Vec<Range<u32>>,
    at: usize,
    items: Vec<ListItem>,
    list: Option<Arc<PageNode>>,
}

impl Progress {
    /// 未完成的顶层块不在整块缓存中，移出其已完成的子行供下一轮使用。
    pub(super) fn recover(&mut self, laid: Laid) {
        for row in laid.rows {
            match row.kind {
                RowKind::Container { content, .. } => {
                    if let Some(inner) = Arc::into_inner(content) {
                        self.recover(inner);
                    }
                }
                RowKind::Activation(_)
                | RowKind::TabStrip { .. }
                | RowKind::AccordionHead { .. }
                | RowKind::Typeset(_) => {}
                _ => self.completed.push_back(row),
            }
        }
    }

    pub(super) fn button(&self) -> Option<f32> {
        self.completed.front().map(|row| row.w)
    }

    pub(super) fn next(&mut self) -> Option<PageRow> {
        self.completed.pop_front()
    }

    pub(super) fn bytes(&self) -> usize {
        self.completed.capacity() * size_of::<PageRow>()
            + self
                .completed
                .iter()
                .map(PageRow::extra_bytes)
                .sum::<usize>()
            + self.rich.as_ref().map_or(0, rich::Wrapping::bytes)
            + self.ranges.capacity() * 8
            + self
                .items
                .iter()
                .map(|item| item.lines.bytes() + size_of::<ListItem>() + 32)
                .sum::<usize>()
    }
}

impl Flow<'_> {
    /// 每份配额至多处理一小段连续文字或若干短行，未确定的末行留到下一段。
    pub(super) fn lines(
        &mut self,
        node: &PageNode,
        text: &str,
        width: f32,
        font: Font,
    ) -> Option<Lines> {
        let state = &mut self.progress;
        while state.at <= text.len() {
            if self.remaining == 0 {
                self.pending = true;
                return None;
            }
            self.remaining -= 1;
            let mut limit = (state.at + 1024).min(text.len());
            while !text.is_char_boundary(limit) {
                limit += 1;
            }
            let start = state.at;
            for _ in 0..32 {
                let base = state.at;
                if base > text.len() || base >= limit && base < text.len() {
                    break;
                }
                let chunk = &text[base..limit];
                let end = chunk.find('\n').unwrap_or(chunk.len());
                let part = chunk[..end].trim_end_matches('\r');
                let more = end == chunk.len() && limit < text.len();
                let mut lines = winc_layout::wrap_ranges(
                    part,
                    width,
                    |r| self.m.text(font, &part[r]),
                    |r| (base + r.start) as u32..(base + r.end) as u32,
                );
                if more {
                    // 只占一行的末段从行首留到下一段。
                    if lines.len() == 1 && base > start {
                        break;
                    }
                    if lines.len() > 1
                        && let Some(tail) = lines.pop()
                    {
                        state.at = tail.start as usize;
                    } else {
                        state.at = limit;
                    }
                    state.ranges.extend(lines);
                    break;
                }
                state.ranges.extend(lines);
                state.at = base + end + 1;
            }
        }
        if text.is_empty() && matches!(node.kind, NodeKind::Progress { .. }) {
            state.ranges.clear();
        }
        state.at = 0;
        Some(Lines {
            node: state.list.clone().unwrap_or_else(|| Arc::new(node.clone())),
            item: state.items.len(),
            ranges: std::mem::take(&mut state.ranges),
        })
    }

    pub(super) fn list(
        &mut self,
        node: &PageNode,
        items: &[String],
        ordered: bool,
        width: f32,
    ) -> Option<(RowKind, f32, f32)> {
        let font = Font::ui(self.size);
        self.progress
            .list
            .get_or_insert_with(|| Arc::new(node.clone()));
        let marker = |i: usize| {
            if ordered {
                format!("{}.", i + 1)
            } else {
                "•".to_owned()
            }
        };
        let count = if ordered { items.len() } else { 1 };
        while self.progress.markers < count {
            if self.remaining == 0 {
                self.pending = true;
                return None;
            }
            self.remaining -= 1;
            let w = self.m.text(font, &marker(self.progress.markers));
            self.progress.widest = self.progress.widest.max(w);
            self.progress.markers += 1;
        }
        let indent = (self.progress.widest + LIST_MARKER_GAP)
            .ceil()
            .min(width / 2.0);
        while self.progress.items.len() < items.len() {
            let i = self.progress.items.len();
            let lines = self.lines(node, &items[i], width - indent, font)?;
            self.progress.items.push(ListItem {
                marker: marker(i),
                lines,
            });
        }
        self.progress.markers = 0;
        self.progress.widest = 0.0;
        self.progress.list = None;
        let items = std::mem::take(&mut self.progress.items);
        let lines: usize = items.iter().map(|item| item.lines.len()).sum();
        let h =
            lines as f32 * text_line(self.size) + items.len().saturating_sub(1) as f32 * LIST_GAP;
        Some((RowKind::List { items, indent }, h, width))
    }
}
