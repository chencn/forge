//! 删除重复行与删除空行：按行筛选，保留的行连同各自的换行符原样留在原处。

use std::collections::HashSet;

use ropey::RopeSlice;

use super::lines_to_sort;
use crate::editing::edit::{Change, EditKind, Transaction, shift_selection};
use crate::editing::selection::Selection;
use crate::text::Lines;

/// 没有重复行时返回 `None`，否则返回删除重复行的事务。
///
/// 选区覆盖多行时处理这些行，否则处理整个文件。每组相同的行保留第一次出现的，逐字比较，不含
/// 换行符。
pub fn remove_duplicate_lines(text: &impl Lines, selection: Selection) -> Option<Transaction> {
    let mut seen = HashSet::new();
    remove_lines(text, selection, |line| !seen.insert(line.to_string()))
}

/// 没有空行时返回 `None`，否则返回删除空行的事务。
///
/// 选区覆盖多行时处理这些行，否则处理整个文件。空行指没有内容或只含空白的行。文件末尾的换行符
/// 不算一个空行。
pub fn remove_blank_lines(text: &impl Lines, selection: Selection) -> Option<Transaction> {
    remove_lines(text, selection, |line| {
        line.chars().all(char::is_whitespace)
    })
}

/// 删除 `should_drop` 返回真的行（含各自的换行符），相邻的行合成一处修改。
///
/// 范围的末行是文件的最后一行且没有换行符时，若它被删除，前一行的换行符一并删除，文件末尾
/// 仍没有换行符。
fn remove_lines(
    text: &impl Lines,
    selection: Selection,
    mut should_drop: impl FnMut(RopeSlice<'_>) -> bool,
) -> Option<Transaction> {
    let (first, mut last) = lines_to_sort(text, selection);
    // 文件以换行符结尾时，末尾的空行不是一个真实的行。
    if last > first && last + 1 == text.line_count() && text.line_len(last) == 0 {
        last -= 1;
    }

    let mut changes = Vec::new();
    // 已排入的修改删掉的字符数：后面的修改位置按应用前面的修改之后计。
    let mut deleted = 0;
    let mut run_start = None;
    for line in first..=last + 1 {
        let dropped = line <= last && should_drop(text.line_content(line).slice());
        match (dropped, run_start) {
            (true, None) => run_start = Some(line),
            (false, Some(start)) => {
                run_start = None;
                push_removal(text, start, line - 1, &mut changes, &mut deleted);
            }
            _ => {}
        }
    }
    if changes.is_empty() {
        return None;
    }

    let after = shift_selection(selection, &changes);
    Some(Transaction::new(changes, selection, after, EditKind::Other))
}

/// 把删除第 `from` 到 `to` 行（含两端）排入 `changes`，`deleted` 是此前已删的字符数。
fn push_removal(
    text: &impl Lines,
    from: usize,
    to: usize,
    changes: &mut Vec<Change>,
    deleted: &mut usize,
) {
    let mut start = text.line_start(from);
    let end = if to + 1 < text.line_count() {
        text.line_start(to + 1)
    } else {
        // 最后一行之后没有换行符：连同前一行的换行符一起删。
        if from > 0 {
            start = text.line_end(from - 1);
        }
        text.line_end(to)
    };
    if start == end {
        return;
    }
    let removed = text.substring(start, end);
    let len = removed.chars().count();
    changes.push(Change {
        start: start - *deleted,
        removed,
        inserted: String::new(),
    });
    *deleted += len;
}
