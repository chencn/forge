//! 任务勾选状态的批量切换；根据当前原文跳过围栏和缩进代码块。

use std::ops::Range;

use pulldown_cmark::{Event, Tag};

use super::{Line, parse};

/// 切换 `text` 中 `lines` 范围内各行的任务状态，行号从零开始、末端不包含。
///
/// 普通行变成未勾选任务，已有任务在勾选和未勾选之间切换。空行和代码块中的行不变；返回的行
/// 不含换行符。解析整份当前原文，因而选区从代码块内部开始时也不会改到代码。
pub fn toggle_tasks(text: &str, lines: Range<usize>) -> Vec<Line> {
    let mut code = super::super::syntax::parse(text)
        .filter_map(|(event, range)| {
            matches!(event, Event::Start(Tag::CodeBlock(_))).then_some(range)
        })
        .peekable();
    let mut at = 0;
    memchr::memchr2_iter(b'\r', b'\n', text.as_bytes())
        .filter(|&end| !text.as_bytes()[end..].starts_with(b"\r\n"))
        .chain(std::iter::once(text.len()))
        .enumerate()
        .take(lines.end)
        .filter_map(|(index, end)| {
            let start = at;
            at = end + 1;
            if index < lines.start {
                return None;
            }
            while code.peek().is_some_and(|range| range.end <= start) {
                code.next();
            }
            let line = text[start..end].trim_end_matches('\r');
            let protected = code
                .peek()
                .is_some_and(|range| range.start < start + line.len());
            Some(if protected || line.trim().is_empty() {
                Line {
                    text: line.to_owned(),
                    old_start: 0,
                    new_start: 0,
                }
            } else {
                toggle(line)
            })
        })
        .collect()
}

/// 切换一行的任务状态：没有勾选框时加上未勾选的（没有列表记号时另加 `- `），有时在勾选与
/// 未勾选之间切换，其余前缀和空白不变。
fn toggle(line: &str) -> Line {
    let prefix = parse(line);
    let body = prefix.rest.trim_start_matches([' ', '\t']);
    let old_start = line.len() - body.len();
    let Some(marker) = prefix.marker else {
        return Line {
            text: format!("{}- [ ] {body}", &line[..old_start]),
            old_start,
            new_start: old_start + 6,
        };
    };
    let at = prefix.quote.len() + prefix.indent.len() + marker.bullet.len() + marker.gap.len();
    let rest = &line[at..];
    let task = ["[ ]", "[x]", "[X]"]
        .iter()
        .any(|mark| rest.starts_with(mark));
    let task = task && (rest.len() == 3 || rest[3..].starts_with([' ', '\t']));
    if task {
        let mut text = line.to_owned();
        let checked = rest.as_bytes()[1].eq_ignore_ascii_case(&b'x');
        text.replace_range(at + 1..at + 2, if checked { " " } else { "x" });
        let body = rest[3..].trim_start_matches([' ', '\t']);
        let start = line.len() - body.len();
        Line {
            text,
            old_start: start,
            new_start: start,
        }
    } else {
        Line {
            text: format!("{}[ ] {rest}", &line[..at]),
            old_start,
            new_start: old_start + 4,
        }
    }
}

#[cfg(test)]
mod tests;
