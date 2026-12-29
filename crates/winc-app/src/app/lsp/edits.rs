//! 协议文本编辑的范围校验与从后向前的修改换算。

use ropey::Rope;
use winc_core::{Change, LineEnding};
use winc_editor::normalize_newlines;
use winc_lsp::{PositionEncoding, TextEdit};

/// 把同一快照上的编辑换算为从后向前应用的修改，插入文字的换行统一为 `line_ending`。遇到无效或
/// 重叠的范围时拒绝整组修改。
pub(in crate::app) fn changes(
    rope: &Rope,
    encoding: PositionEncoding,
    line_ending: LineEnding,
    edits: Vec<TextEdit>,
) -> Option<Vec<Change>> {
    let mut spans: Vec<_> = edits
        .into_iter()
        .enumerate()
        .map(|(order, edit)| Some((encoding.char_range(rope, edit.range)?, order, edit.new_text)))
        .collect::<Option<_>>()?;
    spans.sort_unstable_by_key(|(span, order, _)| (span.start, *order));
    let mut end = rope.len_chars();
    let mut out = Vec::with_capacity(spans.len());
    for (span, _, inserted) in spans.into_iter().rev() {
        if span.end > end {
            return None;
        }
        end = span.start;
        let removed = rope.slice(span).to_string();
        let inserted = normalize_newlines(&inserted, line_ending.as_str()).into_owned();
        if removed != inserted {
            out.push(Change {
                start: end,
                removed,
                inserted,
            });
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests;
