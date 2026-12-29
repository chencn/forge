//! Markdown 行内文字与原文字节位置的对照。

use super::{Anchor, SourceMap};
use std::ops::Range;

/// 把原文的字节偏移转成 [`Anchor`] 中记录的 `u32`；超过 4 GB 时返回 `None`。
///
/// 超过 4 GB 的文件按大文件打开，不生成预览，因此不记录文字与原文的对照。
fn offset(at: usize) -> Option<u32> {
    u32::try_from(at).ok()
}

impl SourceMap {
    /// 文字中第 `at` 个字节对应原文中的字节偏移；`at` 在第一段之前或没有对照时为 `None`。
    pub fn source(&self, at: usize) -> Option<usize> {
        let i = self
            .0
            .partition_point(|a| a.text as usize <= at)
            .checked_sub(1)?;
        let a = self.0[i];
        Some(a.source as usize + (at - a.text as usize).min(a.len as usize))
    }

    /// 返回文字中第 `at` 个字节对应的原文位置；不在任何一段里、也不在对应点之后时为 `None`。
    ///
    /// 排版时据此记下每个字的原文位置：没有对应点的生成文字（脚注末尾的 ` ↩`）不计入正文。
    pub fn char_source(&self, at: usize) -> Option<usize> {
        let i = self
            .0
            .partition_point(|a| a.text as usize <= at)
            .checked_sub(1)?;
        let a = self.0[i];
        let off = at - a.text as usize;
        if a.len == 0 {
            Some(a.source as usize)
        } else {
            (off < a.len as usize).then_some(a.source as usize + off)
        }
    }

    /// 占用的堆内存（字节，按容量计算），用于内存测量。
    pub fn heap_bytes(&self) -> usize {
        self.0.capacity() * std::mem::size_of::<Anchor>()
    }

    /// 对照的段数。
    pub fn anchors(&self) -> usize {
        self.0.len()
    }

    /// 是否没有任何对照。
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// 记下文字从 `text` 起的 `len` 个字节与原文从 `source` 起的字节相同；与前一段首尾相接时
    /// 合并。`len` 为 0 时是一个对应点，不并入前一段：其后的生成文字据此对应原文位置。
    pub(super) fn push(&mut self, text: usize, source: usize, len: usize) {
        let (Some(text), Some(source), Some(len)) = (offset(text), offset(source), offset(len))
        else {
            return;
        };
        if let Some(last) = self.0.last_mut() {
            if len > 0
                && last.len > 0
                && last.text + last.len == text
                && last.source + last.len == source
            {
                last.len += len;
                return;
            }
            // 同一处的对应点只留最后一个。
            if last.len == 0 && last.text == text {
                *last = Anchor { text, source, len };
                return;
            }
        }
        self.0.push(Anchor { text, source, len });
    }

    /// 文字中 `range` 内的字节换成了 `len` 个字节的新文字。
    ///
    /// 新文字对应原范围的起点，其后各段的文字偏移按长度差平移。
    pub(super) fn replace(&mut self, range: Range<usize>, len: usize) {
        let Some(start) = self.source(range.start) else {
            return;
        };
        let (from, to) = (range.start as i64, range.end as i64);
        let delta = len as i64 - (to - from);
        let mut out = Vec::with_capacity(self.0.len() + 1);
        for a in &self.0 {
            let (text, end) = (a.text as i64, a.text as i64 + a.len as i64);
            if text < from {
                let len = (end.min(from) - text) as u32;
                out.push(Anchor { len, ..*a });
            }
        }
        out.push(Anchor {
            text: range.start as u32,
            source: start as u32,
            len: 0,
        });
        for a in &self.0 {
            let (text, end) = (a.text as i64, a.text as i64 + a.len as i64);
            if text >= to {
                out.push(Anchor {
                    text: (text + delta) as u32,
                    ..*a
                });
            } else if end > to {
                let cut = (to - text) as u32;
                out.push(Anchor {
                    text: (to + delta) as u32,
                    source: a.source + cut,
                    len: a.len - cut,
                });
            }
        }
        self.0 = out;
    }

    /// 文字截短到前 `len` 个字节：去掉其后的各段，跨过终点的一段截短。
    pub(super) fn truncate(&mut self, len: usize) {
        self.0.retain(|a| a.text as usize <= len);
        if let Some(last) = self.0.last_mut() {
            last.len = last.len.min((len as u32).saturating_sub(last.text));
        }
    }

    /// 最靠前的原文位置。
    pub(super) fn first(&self) -> Option<usize> {
        self.0.iter().map(|a| a.source as usize).min()
    }

    /// 记录的各段原文位置都减去 `by`，改为相对于原文第 `by` 个字节。
    pub(super) fn rebase(&mut self, by: usize) {
        let by = offset(by).unwrap_or(u32::MAX);
        for a in &mut self.0 {
            a.source = a.source.saturating_sub(by);
        }
    }
}

/// 在原文 `source` 的 `*cursor..end` 中找刚放进文字第 `at` 个字节起的 `text`，记到 `map`，
/// `*cursor` 移到找到处之后。
///
/// 通常 `text` 原样出现在原文中（行内代码、公式在定界符里面）；含转义、实体时逐字往后找，
/// 找不到的字对应当前位置。查找限于 `REACH` 以内，HTML 块很长时耗时也不随长度增长。
pub(super) fn locate(
    map: &mut SourceMap,
    at: usize,
    text: &str,
    source: &str,
    cursor: &mut usize,
    end: usize,
) {
    let window = |from: usize, reach: usize| {
        let mut to = end.min(from.saturating_add(reach)).max(from);
        while !source.is_char_boundary(to) {
            to -= 1;
        }
        source.get(from..to).unwrap_or_default()
    };
    if text.is_empty() {
        return;
    }
    if let Some(p) = window(*cursor, text.len() + REACH).find(text) {
        map.push(at, *cursor + p, text.len());
        *cursor += p + text.len();
        return;
    }
    for (i, c) in text.char_indices() {
        match window(*cursor, REACH).find(c) {
            Some(p) => {
                map.push(at + i, *cursor + p, c.len_utf8());
                *cursor += p + c.len_utf8();
            }
            None => map.push(at + i, *cursor, 0),
        }
    }
}

/// 在原文中查找下一个字时往后找的最远距离（字节，取自调参）。
///
/// 该值明显超过常见 HTML 标签（带长网址的 `<img>`、`<a>`）的长度，并避免在长 HTML 块中
/// 每次查找都扫到块尾。
const REACH: usize = 4096;
