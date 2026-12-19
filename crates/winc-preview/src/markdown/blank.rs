//! 块之间多出的空行：可编辑的预览中每一行显示为一个空段落，占一行高度，光标可以停在上面。

use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;

use super::{Block, Inline, Item, LeafRange, Markdown, block_hash};

impl Markdown {
    /// 在块之间（以及列表内部）多出的空行处各插入一个空段落，`source` 是解析所用的原文。
    ///
    /// 块之间的第一个空行只是分隔，不插入；其后连续的空行、文首的空行各插入一个。块的范围
    /// 末尾的空行（列表之后）不算在块里。空段落的范围是该行开头的空范围。
    pub fn with_blank_lines(self, source: &str) -> Self {
        self.with_blank_lines_inner(source, false)
    }

    /// [`Self::with_blank_lines`] 的内部实现：`has_next_block` 为真时表示 `source` 是文档中间的
    /// 局部切片（以分隔空行结尾，紧随其后还有下一块），忽略末尾换行符之后的虚空行。
    pub(super) fn with_blank_lines_inner(mut self, source: &str, has_next_block: bool) -> Self {
        self.blank_lines = true;
        let lines_index = SourceLines::new(source);
        let line_bounds = |range: &Range<usize>, trim_blank: bool| {
            let first = lines_index.line_of(range.start);
            let mut last = lines_index.line_of(range.end - 1).max(first);
            if trim_blank {
                while last > first && lines_index.is_blank(last) {
                    last -= 1;
                }
            }
            (first, last)
        };
        let mut leaf_covered = vec![false; lines_index.len()];
        for leaf in &self.leaves {
            if leaf.range.end > leaf.range.start {
                let (first, last) = line_bounds(&leaf.range, leaf.prose);
                leaf_covered[first..=last].fill(true);
            } else if leaf.range.start <= source.len() {
                leaf_covered[lines_index.line_of(leaf.range.start)] = true;
            }
        }
        // 顶层列表相邻两项之间有多余的空行（连续两个及以上）时，排版上分成几段，多余的空行由
        // 下面块之间空行的处理显示成顶层的空段落：在那里键入的文字不属于上一项，显示在行首。
        // 按 CommonMark 这仍是一个列表，下面一段有序列表的序号接着上一段。
        self.split_lists_on_blank_lines(&lines_index, &leaf_covered);
        let mut covered = vec![false; lines_index.len()];
        for range in self.ranges.iter().filter(|r| r.end > r.start) {
            let (first, last) = line_bounds(range, true);
            covered[first..=last].fill(true);
        }
        // 列表内部多出的空行（如单个列表项内或嵌套列表内）：第一个空行作为松散列表分隔，
        // 其后连续的空行各插入一个空段落，使光标可停在上面且不误归入下一项；代码块等非正文
        // 叶子块内的空行不处理。
        let mut inner_leaves = Vec::new();
        for i in 0..self.blocks.len() {
            if !matches!(self.blocks[i], Block::List(..)) {
                continue;
            }
            let range = &self.ranges[i];
            if range.end <= range.start {
                continue;
            }
            let (first, last) = line_bounds(range, true);
            let mut changed = false;
            for l in first + 1..=last {
                let start = lines_index.start(l);
                if !leaf_covered[l]
                    && !leaf_covered[l - 1]
                    && lines_index.is_blank(l)
                    && lines_index.is_blank(l - 1)
                    && start >= range.start
                    && insert_blank(&mut self.blocks[i], start - range.start)
                {
                    inner_leaves.push(LeafRange {
                        range: start..start,
                        prose: true,
                        table: false,
                    });
                    changed = true;
                }
            }
            if changed {
                self.hashes[i] = block_hash(&self.blocks[i], source.get(range.clone()));
            }
        }
        let limit = if has_next_block {
            lines_index.len().saturating_sub(1)
        } else {
            lines_index.len()
        };
        let slots: Vec<usize> = (0..limit)
            .filter(|&l| {
                !covered[l] && lines_index.is_blank(l) && (l == 0 || lines_index.is_blank(l - 1))
            })
            .collect();
        if slots.is_empty() && inner_leaves.is_empty() {
            return self;
        }
        if !slots.is_empty() {
            let hash = {
                let mut hasher = DefaultHasher::new();
                Block::Paragraph(Inline::default()).hash(&mut hasher);
                hasher.finish()
            };
            let count = self.blocks.len() + slots.len();
            let (mut blocks, mut hashes) = (Vec::with_capacity(count), Vec::with_capacity(count));
            let (mut lines, mut ranges) = (Vec::with_capacity(count), Vec::with_capacity(count));
            let old = (self.blocks.into_iter().zip(self.hashes))
                .zip(self.lines.into_iter().zip(self.ranges));
            let mut pending = slots.iter().peekable();
            for ((block, h), (line, range)) in old {
                while let Some(&&slot) = pending.peek().filter(|&&&s| s <= line) {
                    let start = lines_index.start(slot);
                    blocks.push(Block::Paragraph(Inline::default()));
                    hashes.push(hash);
                    lines.push(slot);
                    ranges.push(start..start);
                    pending.next();
                }
                blocks.push(block);
                hashes.push(h);
                lines.push(line);
                ranges.push(range);
            }
            for &slot in pending {
                let start = lines_index.start(slot);
                blocks.push(Block::Paragraph(Inline::default()));
                hashes.push(hash);
                lines.push(slot);
                ranges.push(start..start);
            }
            self.blocks = blocks;
            self.hashes = hashes;
            self.lines = lines;
            self.ranges = ranges;
        }
        let empty = slots.iter().map(|&l| {
            let start = lines_index.start(l);
            LeafRange {
                range: start..start,
                prose: true,
                table: false,
            }
        });
        self.leaves.extend(empty);
        self.leaves.extend(inner_leaves);
        self.leaves.sort_by_key(|l| l.range.start);
        self
    }

    /// 把顶层列表在多余空行处分成几个列表块（见 [`Self::with_blank_lines_inner`]）；有序列表
    /// 下面各段的起始序号接着上一段。
    fn split_lists_on_blank_lines(&mut self, lines_index: &SourceLines<'_>, leaf_covered: &[bool]) {
        let has_split = self.blocks.iter().zip(&self.ranges).any(|(b, r)| {
            matches!(b, Block::List(_, items) if items.len() >= 2) && r.end > r.start
        });
        if !has_split {
            return;
        }

        let source = lines_index.source;
        let old_len = self.blocks.len();
        let (mut blocks, mut hashes) = (Vec::with_capacity(old_len), Vec::with_capacity(old_len));
        let (mut lines, mut ranges) = (Vec::with_capacity(old_len), Vec::with_capacity(old_len));
        let old = (std::mem::take(&mut self.blocks)
            .into_iter()
            .zip(std::mem::take(&mut self.hashes)))
        .zip(
            std::mem::take(&mut self.lines)
                .into_iter()
                .zip(std::mem::take(&mut self.ranges)),
        );

        for ((block, hash), (line, range)) in old {
            let Block::List(start, mut items) = block else {
                blocks.push(block);
                hashes.push(hash);
                lines.push(line);
                ranges.push(range);
                continue;
            };
            if items.len() < 2 || range.end <= range.start {
                blocks.push(Block::List(start, items));
                hashes.push(hash);
                lines.push(line);
                ranges.push(range);
                continue;
            }
            let ordered = start.is_some();
            let mut prev_line = lines_index.line_of(range.start);
            let mut splits: Vec<ListSplit> = Vec::new();
            for (item_index, item) in items.iter().enumerate().skip(1) {
                let Some((first_rel, _)) = item_span(item) else {
                    continue;
                };
                let item_line = lines_index.line_of((range.start + first_rel).min(source.len()));
                let Some(marker_line) =
                    find_item_marker_line(lines_index, prev_line, item_line, ordered)
                else {
                    prev_line = item_line;
                    continue;
                };
                let mut gap_start = marker_line;
                while gap_start > prev_line
                    && !leaf_covered[gap_start - 1]
                    && lines_index.is_blank(gap_start - 1)
                {
                    gap_start -= 1;
                }
                if marker_line - gap_start >= 2 {
                    splits.push(ListSplit {
                        item_index,
                        gap_start,
                        marker_line,
                        start_number: start.map(|first| first + item_index as u64),
                    });
                }
                prev_line = marker_line;
            }

            if splits.is_empty() {
                blocks.push(Block::List(start, items));
                hashes.push(hash);
                lines.push(line);
                ranges.push(range);
                continue;
            }

            // 按切分点倒序拆出尾部片段，再正序写入结果，避免多次移动前半部分元素。
            let mut segments: Vec<(Block, usize, Range<usize>)> =
                Vec::with_capacity(splits.len() + 1);
            let mut tail_end = range.end;
            for split in splits.iter().rev() {
                let mut seg_items = items.split_off(split.item_index);
                let seg_start_byte = lines_index.start(split.marker_line);
                let delta = seg_start_byte - range.start;
                for item in &mut seg_items {
                    shift_item_base(item, delta);
                }
                segments.push((
                    Block::List(split.start_number, seg_items),
                    split.marker_line,
                    seg_start_byte..tail_end,
                ));
                // 保持与 pulldown-cmark 相同的尾部范围约定：包含列表后紧邻的一条分隔空行。
                tail_end = lines_index
                    .try_start(split.gap_start + 1)
                    .unwrap_or(source.len());
            }
            segments.push((Block::List(start, items), line, range.start..tail_end));
            for (seg_block, seg_line, seg_range) in segments.into_iter().rev() {
                let seg_hash = block_hash(&seg_block, source.get(seg_range.clone()));
                blocks.push(seg_block);
                hashes.push(seg_hash);
                lines.push(seg_line);
                ranges.push(seg_range);
            }
        }

        self.blocks = blocks;
        self.hashes = hashes;
        self.lines = lines;
        self.ranges = ranges;
    }
}

/// 原文按行建立的起点索引，供空行的扫描和列表的分段共用。
struct SourceLines<'a> {
    source: &'a str,
    starts: Vec<usize>,
}

impl<'a> SourceLines<'a> {
    fn new(source: &'a str) -> Self {
        let starts = std::iter::once(0)
            .chain(memchr::memchr_iter(b'\n', source.as_bytes()).map(|i| i + 1))
            .collect();
        Self { source, starts }
    }

    fn len(&self) -> usize {
        self.starts.len()
    }

    fn start(&self, line: usize) -> usize {
        self.starts[line]
    }

    fn try_start(&self, line: usize) -> Option<usize> {
        self.starts.get(line).copied()
    }

    fn line_of(&self, at: usize) -> usize {
        self.starts.partition_point(|&s| s <= at) - 1
    }

    fn text(&self, line: usize) -> &'a str {
        let end = self
            .starts
            .get(line + 1)
            .map_or(self.source.len(), |&e| e - 1);
        self.source[self.starts[line]..end].trim_end_matches('\r')
    }

    fn is_blank(&self, line: usize) -> bool {
        self.text(line).trim().is_empty()
    }
}

/// 顶层列表的一个拆分点。
struct ListSplit {
    /// 拆分后新列表首项在原 `items` 中的下标。
    item_index: usize,
    /// 相邻两项之间连续空行的第一行行号。
    gap_start: usize,
    /// 新列表首项记号所在的行号。
    marker_line: usize,
    /// 新列表的起始序号：接着上一段（无序列表为 `None`）。
    start_number: Option<u64>,
}

/// 从列表项的第一个内容行 `item_line` 向上找到这一项记号所在的行，不越过上一项所在的
/// `prev_line`。记号可以缩进 0 到 3 个空格；空记号行下面紧跟子列表时（`-` 换行后 `  - 子项`），
/// 退回外层记号所在的行。
fn find_item_marker_line(
    lines_index: &SourceLines<'_>,
    prev_line: usize,
    item_line: usize,
    ordered: bool,
) -> Option<usize> {
    let indent_at = |l: usize| super::enter::top_level_list_marker(lines_index.text(l), ordered);
    let mut marker_line = item_line;
    let mut indent = indent_at(marker_line);
    while marker_line > prev_line && indent.is_none() {
        marker_line -= 1;
        indent = indent_at(marker_line);
    }
    let mut indent = indent.filter(|_| marker_line > prev_line)?;
    while indent > 0 && marker_line > prev_line + 1 {
        let mut above = marker_line - 1;
        // 空记号行与子列表之间可以隔一个空行（`-`、空行、`  - 子项`）。
        if lines_index.is_blank(above) && above > prev_line + 1 {
            above -= 1;
        }
        match indent_at(above) {
            Some(outer) if outer < indent => (marker_line, indent) = (above, outer),
            _ => break,
        }
    }
    Some(marker_line)
}

/// 将已经按原顶层块起点换算过的列表项内所有相对原文位置整体前移 `delta` 字节。
fn shift_item_base(item: &mut Item, delta: usize) {
    item.task_source = item.task_source.saturating_sub(delta);
    for block in &mut item.blocks {
        shift_block_base(block, delta);
    }
}

fn shift_block_base(block: &mut Block, delta: usize) {
    let shift_inline = |inline: &mut Inline| {
        inline.source = inline.source.saturating_sub(delta);
    };
    match block {
        Block::Paragraph(inline) | Block::Heading(_, inline) => shift_inline(inline),
        Block::Code { map, .. } => map.rebase(delta),
        Block::Quote(_, blocks) | Block::Footnote(_, blocks) => {
            for b in blocks {
                shift_block_base(b, delta);
            }
        }
        Block::List(_, items) => {
            for item in items {
                shift_item_base(item, delta);
            }
        }
        Block::Table(_, rows, _) => {
            for cell in rows.iter_mut().flatten() {
                shift_inline(cell);
            }
        }
        Block::Details {
            summary, blocks, ..
        } => {
            shift_inline(summary);
            for b in blocks {
                shift_block_base(b, delta);
            }
        }
        Block::Math(_, source) | Block::Rule(Some(source)) => {
            *source = source.saturating_sub(delta);
        }
        Block::Rule(None) => {}
    }
}

/// 合并两段子块起点跨度（最早起点、最晚起点）。
fn merge_span(a: (usize, usize), b: (usize, usize)) -> (usize, usize) {
    (a.0.min(b.0), a.1.max(b.1))
}

/// 合并两段可选的子块起点跨度。
fn merge_opt_span(a: Option<(usize, usize)>, b: Option<(usize, usize)>) -> Option<(usize, usize)> {
    match (a, b) {
        (Some(a), Some(b)) => Some(merge_span(a, b)),
        (a, b) => a.or(b),
    }
}

/// 返回块中最早和最晚的子块原文起点（相对顶层块）；没有原文位置时为 `None`。
fn block_span(block: &Block) -> Option<(usize, usize)> {
    match block {
        Block::Paragraph(inline) | Block::Heading(_, inline) => (!inline.map.is_empty()
            || inline.text.is_empty())
        .then_some((inline.source, inline.source)),
        Block::Code { map, .. } => map.first().map(|s| (s, s)),
        Block::Math(_, source) => Some((*source, *source)),
        Block::Rule(source) => source.map(|s| (s, s)),
        Block::Table(_, rows, _) => rows
            .iter()
            .flatten()
            .filter(|cell| !cell.map.is_empty())
            .map(|cell| (cell.source, cell.source))
            .reduce(merge_span),
        Block::Quote(_, blocks) | Block::Footnote(_, blocks) => blocks_span(blocks),
        Block::List(_, items) => items.iter().filter_map(item_span).reduce(merge_span),
        Block::Details {
            summary, blocks, ..
        } => {
            let head = (!summary.map.is_empty()).then_some((summary.source, summary.source));
            merge_opt_span(head, blocks_span(blocks))
        }
    }
}

fn blocks_span(blocks: &[Block]) -> Option<(usize, usize)> {
    blocks.iter().filter_map(block_span).reduce(merge_span)
}

fn item_span(item: &Item) -> Option<(usize, usize)> {
    let task = item
        .task
        .is_some()
        .then_some((item.task_source, item.task_source));
    merge_opt_span(task, blocks_span(&item.blocks))
}

/// 返回按原文先后排列的切片中位于 `rel` 之前的一项下标；`rel` 在第一项之前或切片为空时为
/// `None`。
fn preceding_index<T>(
    slice: &[T],
    rel: usize,
    first_start: impl Fn(&T) -> Option<usize>,
) -> Option<usize> {
    let next = slice
        .iter()
        .position(|entry| first_start(entry).is_some_and(|start| start > rel));
    next.unwrap_or(slice.len()).checked_sub(1)
}

/// 在列表块中原文位置 `rel`（相对顶层块）处插入一个空段落；无法定位时返回 `false`。
fn insert_blank(block: &mut Block, rel: usize) -> bool {
    let Block::List(_, items) = block else {
        return false;
    };
    let Some(prev) = preceding_index(items, rel, |item| item_span(item).map(|(s, _)| s)) else {
        return false;
    };
    insert_in_blocks(&mut items[prev].blocks, rel)
}

fn insert_in_blocks(blocks: &mut Vec<Block>, rel: usize) -> bool {
    let Some(prev) = preceding_index(blocks, rel, |b| block_span(b).map(|(s, _)| s)) else {
        return false;
    };
    if block_span(&blocks[prev]).is_some_and(|(_, last_start)| last_start > rel)
        && insert_blank(&mut blocks[prev], rel)
    {
        return true;
    }
    let empty = Block::Paragraph(Inline {
        source: rel,
        ..Inline::default()
    });
    blocks.insert(prev + 1, empty);
    true
}
