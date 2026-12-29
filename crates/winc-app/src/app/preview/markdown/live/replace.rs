//! 可编辑预览中把一段原文换成新文字：只替换不同的部分，以一次事务提交，撤销一步即可恢复。

use super::*;

/// 返回删除 `rope` 中位于 `leaf`（字节范围）的表格 `text` 后留在原处的文字。
///
/// 表格前有引用标记、列表标记或缩进，且下一行不是空白行时保留末行的换行，避免下一行接到这些
/// 标记之后。其余情况连同末行的空格和换行全部删除，避免留下空行。
pub(super) fn after_table_removal<'a>(
    rope: &ropey::Rope,
    leaf: &std::ops::Range<usize>,
    text: &'a str,
) -> &'a str {
    let line_start = rope.line_to_byte(rope.byte_to_line(leaf.start));
    let next = crate::app::preview::line_text(rope, rope.byte_to_line(leaf.end));
    if line_start == leaf.start || next.trim().is_empty() {
        return "";
    }
    &text[text.trim_end_matches(['\r', '\n']).len()..]
}

impl App {
    /// 将文档中从 `start` 起的原文 `old` 替换为 `new`。
    ///
    /// 只替换不同的部分，光标移到替换之后整个文档中的 `caret` 处（字节偏移）；以一次事务提交，
    /// 撤销时文字和光标一并恢复。随后的重排中各块滑动到新位置。文档不能编辑时返回 `false`，因
    /// 只读等原因不能改时提示原因。
    pub(in crate::app::preview::markdown) fn replace_live_text(
        &mut self,
        start: usize,
        old: &str,
        new: &str,
        caret: usize,
    ) -> bool {
        let Some(doc) = self.editor.active() else {
            return false;
        };
        if !doc.edits_text() {
            return false;
        }
        // 只读等原因不能改时提示原因；不移动光标，也不开始滑动。
        if let Some(reason) = doc.edit_blocked(&winc_editor::Command::Paste(String::new())) {
            self.flash(reason);
            return false;
        }
        let Some(rope) = doc.text().rope() else {
            return false;
        };
        let prefix = old
            .char_indices()
            .zip(new.chars())
            .find(|((_, a), b)| a != b)
            .map_or(old.len().min(new.len()), |((i, _), _)| i);
        let suffix = old[prefix..]
            .chars()
            .rev()
            .zip(new[prefix..].chars().rev())
            .take_while(|(a, b)| a == b)
            .map(|(a, _)| a.len_utf8())
            .sum::<usize>();
        let inserted = new[prefix..new.len() - suffix].to_owned();
        let (from, to) = (start + prefix, start + old.len() - suffix);
        if from == to && inserted.is_empty() {
            return true;
        }
        let lines_before = rope.len_lines();
        let revision = doc.revision;
        let (a, b) = (rope.byte_to_char(from), rope.byte_to_char(to));
        let removed = rope.slice(a..b).to_string();
        let before = doc.selection;
        let mut transaction = winc_core::Transaction::new(
            vec![winc_core::Change {
                start: a,
                removed,
                inserted,
            }],
            before,
            before,
            winc_core::EditKind::Other,
        );
        // 撤销、重做时的选区：光标回到 `caret` 处。
        let mut after_text = rope.clone();
        transaction.apply(&mut after_text);
        let after = after_text.byte_to_char(caret.min(after_text.len_bytes()));
        transaction.after = winc_core::Selection::point(after);
        transaction.extra_before = doc.extra_selections().to_vec();
        transaction.extra_after = Vec::new();
        self.preview.markdown.slide = true;
        let Some(doc) = self.editor.active_mut() else {
            return false;
        };
        doc.collapse_selections();
        doc.apply(transaction);
        doc.goal_cell = None;
        let lines_after = doc
            .text()
            .rope()
            .map_or(lines_before, ropey::Rope::len_lines);
        self.end_stale_text_drag();
        if lines_after != lines_before {
            self.relayout();
            self.renumber_markdown_lists(revision);
        }
        self.preview.markdown.goal = None;
        self.start_live_editing();
        self.ensure_caret_visible();
        self.reset_blink();
        self.request_redraw();
        true
    }
}
