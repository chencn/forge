//! 按段落移动：从一行出发越过若干个段落，停在段落的边界行上。
//!
//! 哪些行算正文、哪些行是边界、哪些行整体越过由调用方决定。编辑区以空白行为边界并越过所有
//! 不显示的行，Vim 的 `{` `}` 以空行为边界，只越过出发行所在的折叠。

use crate::text::Lines;

/// 判断一行是否只含空白时，先读取的行首字节数（字节）。
///
/// 行首这一段已含非空白字符时不再读取整行，按需读取的大文件因此不必读出很长的行。
const BLANK_PREFIX: usize = 256;

/// 从第 `from` 行出发，向下（`forward` 为真）或向上越过 `count` 个段落，返回停下的行。
///
/// `last` 是最后一行的行号。每越过一个段落时先离开出发行，经过正文之后停在下一个边界行上，
/// 到达最后一行（向上时为第 0 行）仍没有边界时停在那一行。`classify(line)` 返回该行是否算作正文、
/// 是否为边界。`fold(line, first)` 返回需要整体越过的、包含该行的区域的首行与末行，越过时不在
/// 其中查找边界，`first` 表示该行是否为这一次的出发行。次数未用完就到达首尾时返回 `None`。
pub fn paragraph_line(
    last: usize,
    from: usize,
    forward: bool,
    count: usize,
    mut classify: impl FnMut(usize) -> (bool, bool),
    mut fold: impl FnMut(usize, bool) -> Option<(usize, usize)>,
) -> Option<usize> {
    let mut line = from;
    for remaining in (0..count).rev() {
        let mut seen_text = false;
        let mut first = true;
        loop {
            let (text, boundary) = classify(line);
            seen_text |= text;
            if let Some((start, end)) = fold(line, first) {
                line = if forward { end } else { start };
            } else if !first && seen_text && boundary {
                break;
            }
            first = false;
            let next = if forward {
                (line < last).then(|| line + 1)
            } else {
                line.checked_sub(1)
            };
            match next {
                Some(next) => line = next,
                None if remaining > 0 => return None,
                None => break,
            }
        }
    }
    Some(line)
}

/// 第 `line` 行是否为空行或只含空白字符。
pub fn is_blank_line(text: &impl Lines, line: usize) -> bool {
    let prefix = text.line_prefix(line, BLANK_PREFIX);
    let head = prefix.slice();
    if !head.chars().all(char::is_whitespace) {
        return false;
    }
    // 行首这一段全是空白但不是整行时，再检查整行。
    head.len_chars() >= text.line_len(line)
        || (text.line_content(line).slice().chars()).all(char::is_whitespace)
}

/// 返回从 `pos` 向下（`forward` 为真）或向上移到相邻段落边界后的位置。
///
/// 段落以空行或只含空白的行分隔：先离开 `pos` 所在的行，经过有文字的行之后停在下一个空白行的
/// 行首，其间没有空白行时移到文本的开头或末尾。`hidden(line)` 返回包含该行的不显示的行（例如
/// 折叠起来的区域）的首行与末行，这些行整体越过，不停在其中。
pub fn paragraph_edge(
    text: &impl Lines,
    pos: usize,
    forward: bool,
    mut hidden: impl FnMut(usize) -> Option<(usize, usize)>,
) -> usize {
    let last = text.line_count().saturating_sub(1);
    let from = text.line_of(pos).min(last);
    let classify = |line| {
        let blank = is_blank_line(text, line);
        (!blank, blank)
    };
    let line =
        paragraph_line(last, from, forward, 1, classify, |line, _| hidden(line)).unwrap_or(from);
    if forward && line == last && !is_blank_line(text, line) {
        return text.end_pos();
    }
    text.line_start(line)
}
