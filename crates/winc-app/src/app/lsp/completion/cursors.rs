//! 多个光标时补全的位置换算：请求之后的连续输入、各光标在请求时的位置和接受候选后的位置。

use std::ops::Range;

use winc_core::Change;

use super::*;

/// 本地筛选只接受原光标处的连续插入。返回新插入的字符数。
pub(super) fn growth(doc: &Document, list: &List, cursor: Cursor) -> Option<usize> {
    growth_from(doc, list.cursor, &list.text, cursor)
}

/// 相对 `old` 处、当时全文为 `text` 的光标，`cursor` 是否只是在原处连续插入。返回新插入的字符数。
///
/// 有多个光标时，每个光标处都插入了同样多的字符才算连续插入。
pub(super) fn growth_from(
    doc: &Document,
    old: Cursor,
    text: &Rope,
    cursor: Cursor,
) -> Option<usize> {
    if (cursor.doc, cursor.extras, cursor.before) != (old.doc, old.extras, old.before) {
        return None;
    }
    if cursor.revision == old.revision {
        return ((cursor.start, cursor.head) == (old.start, old.head)).then_some(0);
    }
    let now = doc.text().rope()?;
    if cursor.extras == 0 {
        if cursor.start != old.start {
            return None;
        }
        let edit = doc.byte_edit_since(old.revision)?;
        let start = text.char_to_byte(old.head);
        let head = now.char_to_byte(cursor.head);
        return (edit.old == (start..start) && edit.new == (start..head))
            .then(|| cursor.head - old.head);
    }
    let typed = old.head - old.start;
    let grown = (cursor.head - cursor.start)
        .checked_sub(typed)
        .filter(|&grown| grown > 0)?;
    let same = cursor.start == old.start + old.before * grown
        && now.len_chars() == text.len_chars() + (old.extras + 1) * grown
        && now.get_slice(cursor.start..cursor.start + typed) == text.get_slice(old.start..old.head);
    same.then_some(grown)
}

/// 返回各光标连续插入 `grown` 个字符之前的位置，升序。
pub(super) fn heads_before(doc: &Document, grown: usize) -> Vec<usize> {
    let (all, _) = doc.selections();
    (all.iter().enumerate())
        .map(|(i, selection)| selection.head.saturating_sub((i + 1) * grown))
        .collect()
}

/// 把升序的各范围 `spans` 替换为同一段长 `len` 个字符的文字后，返回各光标的位置，光标在文字中
/// 的偏移为 `caret`。`other` 是同一事务中的其他修改。
pub(super) fn carets(
    spans: &[Range<usize>],
    other: &[Change],
    len: usize,
    caret: usize,
) -> Vec<Selection> {
    let mut grown = 0;
    (spans.iter())
        .map(|at| {
            let shift: isize = (other.iter())
                .filter(|change| change.start <= at.start)
                .map(|change| {
                    let removed = change.removed.chars().count();
                    change.inserted.chars().count() as isize - removed as isize
                })
                .sum();
            let target = (at.start + caret).saturating_add_signed(shift + grown);
            grown += len as isize - at.len() as isize;
            Selection::point(target)
        })
        .collect()
}
