//! 解析时限制块数，在展开目录之前核算重复内容。

use super::*;

impl SourceMap {
    /// 截取一段文字的对照，文字位置从零起算，原文位置仍相对原块。
    pub fn section(&self, range: Range<usize>) -> Self {
        let mut map = Self::default();
        let start = self
            .0
            .partition_point(|a| (a.text as usize) <= range.start)
            .saturating_sub(1);
        for a in &self.0[start..] {
            let at = a.text as usize;
            if at > range.end {
                break;
            }
            let left = at.max(range.start);
            let end = (at + a.len as usize).min(range.end);
            let source = a.source as usize + (left - at).min(a.len as usize);
            map.push(left - range.start, source, end.saturating_sub(left));
        }
        map
    }
}

pub(super) fn build(text: &str, options: Options, limit: usize) -> Option<Builder<'_>> {
    let mut builder = Builder {
        source: text,
        options,
        ..Builder::default()
    };
    let input = emphasis::Input::new(text);
    for (event, range) in input.events() {
        let block_start =
            if matches!(event, Event::Start(Tag::Paragraph)) && builder.stack.is_empty() {
                let line_start = text[..range.start].rfind('\n').map_or(0, |n| n + 1);
                if line_start < range.start
                    && text[line_start..range.start]
                        .bytes()
                        .all(|b| matches!(b, b' ' | b'\t'))
                {
                    line_start
                } else {
                    range.start
                }
            } else {
                range.start
            };
        if matches!(event, Event::Start(_) | Event::Rule)
            && builder.stack.is_empty()
            && builder.inline.is_none()
            && builder.code.is_none()
            && builder.html.is_none()
        {
            builder.start_at = block_start;
        }
        let is_start = matches!(event, Event::Start(_));
        let is_task_marker = matches!(event, Event::TaskListMarker(_));
        (builder.start, builder.cursor, builder.end) = (block_start, range.start, range.end);
        builder.event(event);
        if builder.placed > limit {
            return None;
        }
        if builder.inline.is_none() {
            // 紧凑列表项开头的强调先于文字压入样式，不是 HTML 留下的。
            if !is_start {
                builder.link_open_html(range);
            }
        } else if !is_task_marker {
            let leaf = builder.leaf.get_or_insert(block_start..range.end);
            *leaf = leaf.start.min(block_start)..leaf.end.max(range.end);
        }
    }
    Some(builder)
}

/// 按配额解析正文，并按顺序记录各顶层块在原文中的起始字节。
pub fn parse_bounded_at(
    text: &str,
    limit: usize,
    bytes: usize,
    chars: usize,
    mut record: impl FnMut(usize),
) -> Option<(Vec<Block>, usize)> {
    let mut total = text.chars().count();
    let left = chars.checked_sub(total)?;
    if limit == 0 || bytes < size_of::<Block>() {
        return None;
    }
    let mut builder = build(text, SoftBreaks::Joined.into(), limit)?;
    let main = builder.finish_blocks(text);
    let mut blocks = builder.root;
    shrink::shrink(&mut blocks);
    let (count, used) = storage(&blocks);
    if count > limit || used > bytes {
        return None;
    }
    let headings = blocks[..main]
        .iter()
        .filter_map(toc::listed)
        .map(|(_, heading)| heading.text.chars().count())
        .sum::<usize>();
    toc::contents(&mut blocks[..main], |list, copies| {
        if headings > left / copies {
            return false;
        }
        total += headings * copies;
        let (n, cost) = storage(std::slice::from_ref(list));
        n.saturating_sub(1) <= (limit - count) / copies
            && cost.saturating_sub(size_of::<Block>()) <= (bytes - used) / copies
    })?;
    for (block, range) in blocks.iter_mut().zip(builder.ranges) {
        record(range.start);
        rebase(block, range.start);
    }
    Some((blocks, total))
}

fn space<T>(v: &Vec<T>) -> usize {
    v.capacity() * size_of::<T>()
}

fn inline(i: &Inline) -> usize {
    i.text.capacity()
        + space(&i.runs)
        + space(&i.map.0)
        + space(&i.links)
        + space(&i.link_titles)
        + space(&i.ids)
        + i.links
            .iter()
            .chain(&i.ids)
            .chain(i.link_titles.iter().flatten())
            .map(String::capacity)
            .sum::<usize>()
        + space(&i.images)
        + i.images
            .iter()
            .map(|image| {
                image.url.capacity()
                    + image.alt.capacity()
                    + image.title.as_ref().map_or(0, String::capacity)
                    + image.dark.as_ref().map_or(0, String::capacity)
            })
            .sum::<usize>()
}

/// 返回嵌套块总数和存储字节数，包含链接地址、标题和原文位置。
pub fn storage(blocks: &[Block]) -> (usize, usize) {
    let mut count = blocks.len();
    let mut bytes = size_of_val(blocks);
    for block in blocks {
        let mut nested = |inner: &Vec<Block>| {
            let (n, cost) = storage(inner);
            count += n;
            cost + space(inner) - size_of_val(inner.as_slice())
        };
        bytes += match block {
            Block::Heading(_, i) | Block::Paragraph(i) => inline(i),
            Block::Code { lang, text, map } => lang.capacity() + text.capacity() + space(&map.0),
            Block::Quote(_, inner) => nested(inner),
            Block::Footnote(label, inner) => label.capacity() + nested(inner),
            Block::Details {
                summary, blocks, ..
            } => inline(summary) + nested(blocks),
            Block::List(_, items) => {
                space(items) + items.iter().map(|i| nested(&i.blocks)).sum::<usize>()
            }
            Block::Table(align, rows, _) => {
                space(align)
                    + space(rows)
                    + rows
                        .iter()
                        .map(|row| space(row) + row.iter().map(inline).sum::<usize>())
                        .sum::<usize>()
            }
            Block::Math(tex, _) => tex.capacity(),
            Block::Rule(_) => 0,
        };
    }
    (count, bytes)
}
