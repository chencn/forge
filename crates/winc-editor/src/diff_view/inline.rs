//! 行内差异的逐词标记与连续跨行改动。

use ropey::Rope;
use std::ops::Range;
use winc_core::diff::{self, LineHunk};

/// 一段改动任一侧超过该行数（行，200）时不再按词比较。
///
/// 改动段较长时通常整段都已改动，逐词标记不再有区分度，只标记整行即可。数值取自调参：逐词比较的
/// 耗时随改动段的行数增长，行数越多，每次重新比较所需的时间越长。
const INLINE_LIMIT: usize = 200;

/// 改动 `marks`（按位置排列）是否覆盖行 `chars` 中的全部非空白字符。
///
/// 整行都已改动时逐词标记不再有区分度，只绘制行底色即可。没有非空白字符时返回 `false`。
pub fn marks_cover_line(chars: &[char], marks: &[Range<usize>]) -> bool {
    let first = chars.iter().position(|c| !c.is_whitespace());
    let last = chars.iter().rposition(|c| !c.is_whitespace());
    let (Some(first), Some(last)) = (first, last) else {
        return false;
    };
    // 标记按位置排列，单次遍历即可完成：一行最多 `MAX_LINE_CHARS` 个字符，每次绘制都要判断。
    let mut marks = marks.iter();
    let mut mark = marks.next();
    for (i, c) in chars.iter().enumerate().take(last + 1).skip(first) {
        if c.is_whitespace() {
            continue;
        }
        while mark.is_some_and(|m| m.end <= i) {
            mark = marks.next();
        }
        if !mark.is_some_and(|m| m.contains(&i)) {
            return false;
        }
    }
    true
}

/// 返回改动 `mark` 在行 `chars` 中实际绘制的字符区间；没有可绘制的部分时返回 `None`。
///
/// 改动含非空白字符时去掉首尾的空白，底色只衬在文字下面，不拖着相邻的空白；只含空白的改动
/// （新增、删除了空格或缩进）原样绘制，否则这类改动没有任何标记。区间超出行尾的部分截去。
pub fn mark_span(chars: &[char], mark: &Range<usize>) -> Option<Range<usize>> {
    let end = mark.end.min(chars.len());
    let text = chars.get(mark.start..end)?;
    let first = text.iter().position(|c| !c.is_whitespace());
    let last = text.iter().rposition(|c| !c.is_whitespace());
    match first.zip(last) {
        Some((first, last)) => Some(mark.start + first..mark.start + last + 1),
        None => (!text.is_empty()).then_some(mark.start..end),
    }
}

/// 一段改动中两侧逐行的逐词标记：`old[i]` 是该段改动左侧第 `i` 行中改动的字符区间。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InlineMarks {
    /// 左侧每一行中改动的字符区间（字符偏移，从行首起）。
    pub old: Vec<Vec<Range<usize>>>,
    /// 右侧每一行中改动的字符区间。
    pub new: Vec<Vec<Range<usize>>>,
    /// 同一连续改动中，首尾局部修改行之间的各行；单栏也保留这些行的逐词高亮。
    pub continuous: [Vec<bool>; 2],
}

/// 计算一段改动中两侧逐行的逐词标记；纯新增、纯删除或超过 `INLINE_LIMIT` 行时返回 `None`。
pub fn inline_marks(old: &Rope, new: &Rope, hunk: &LineHunk) -> Option<InlineMarks> {
    if hunk.old.is_empty()
        || hunk.new.is_empty()
        || hunk.old.len() > INLINE_LIMIT
        || hunk.new.len() > INLINE_LIMIT
    {
        return None;
    }
    // 两侧各拼接为一段，换行符同样参与比较，使跨行的改动也能对应。
    let joined = |text: &Rope, lines: &Range<usize>| -> (String, Vec<usize>) {
        let mut out = String::new();
        let mut starts = Vec::with_capacity(lines.len());
        let mut chars = 0;
        for line in lines.clone() {
            starts.push(chars);
            let content = text.line(line);
            chars += content.len_chars();
            out.extend(content.chunks());
        }
        (out, starts)
    };
    let (a, a_starts) = joined(old, &hunk.old);
    let (b, b_starts) = joined(new, &hunk.new);
    let (left, right) = diff::inline_changes(&a, &b);

    // 把整段中的字符区间拆分回各行，去掉落在换行符上的部分。
    let split = |ranges: &[Range<usize>], starts: &[usize], text: &Rope, lines: &Range<usize>| {
        let mut per_line = vec![Vec::new(); starts.len()];
        for (i, line) in lines.clone().enumerate() {
            let start = starts[i];
            let width = content_len(text.line(line));
            for r in ranges {
                let from = r.start.max(start);
                let to = r.end.min(start + width);
                if from < to {
                    per_line[i].push(from - start..to - start);
                }
            }
        }
        per_line
    };
    let continuous =
        |ranges: &[Range<usize>], starts: &[usize], text: &Rope, lines: &Range<usize>| {
            let mut keep = vec![false; starts.len()];
            for range in ranges {
                let first = starts
                    .partition_point(|&s| s <= range.start)
                    .saturating_sub(1);
                let last = starts.partition_point(|&s| s < range.end).saturating_sub(1);
                if last <= first + 1 {
                    continue;
                }
                let before = text.line(lines.start + first);
                let after = text.line(lines.start + last);
                let partial_start = before
                    .chars()
                    .take(range.start - starts[first])
                    .any(|c| !c.is_whitespace());
                let partial_end = after
                    .chars()
                    .skip(range.end - starts[last])
                    .any(|c| !c.is_whitespace());
                if partial_start && partial_end {
                    keep[first + 1..last].fill(true);
                }
            }
            keep
        };
    Some(InlineMarks {
        old: split(&left, &a_starts, old, &hunk.old),
        new: split(&right, &b_starts, new, &hunk.new),
        continuous: [
            continuous(&left, &a_starts, old, &hunk.old),
            continuous(&right, &b_starts, new, &hunk.new),
        ],
    })
}

/// 返回一行去掉换行符后的字符数。
fn content_len(line: ropey::RopeSlice<'_>) -> usize {
    let mut len = line.len_chars();
    if len > 0 && line.char(len - 1) == '\n' {
        len -= 1;
    }
    if len > 0 && line.char(len - 1) == '\r' {
        len -= 1;
    }
    len
}
