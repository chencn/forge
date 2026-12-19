//! 可编辑预览中的分隔线：光标所在的一行是分隔线时按回车，在其下另起一段。
//!
//! 光标停在分隔线那一行上时，这一行只显示原文（见 `winc_typeset` 的 `Cx::raw_rule`）；回车后光标
//! 离开这一行，与 `/` 菜单插入的分隔线一致。

use super::*;
use winc_preview::markdown::Block;

impl App {
    /// 光标在分隔线那一行的行尾时按回车：在其下另起一段，光标落到新的一段。这一行是不是分隔线
    /// 交给解析器按 `CommonMark` 判断；光标不在行尾、这一行按解析结果不是分隔线（Setext 标题、
    /// 代码块里的 `---`、表格的分隔行等）或解析结果不可用时返回 `false`，交给普通的回车处理。
    pub(super) fn live_append_after_rule(&mut self) -> bool {
        if !self.markdown_live() {
            return false;
        }
        let Some(doc) = self.editor.active() else {
            return false;
        };
        if !doc.selection.is_empty() || !doc.extra_selections().is_empty() {
            return false;
        }
        let Some(rope) = doc.text().rope() else {
            return false;
        };
        let head = doc.selection.head.min(rope.len_chars());
        if head != line_end(rope, rope.char_to_line(head)) {
            return false;
        }
        if !self.parse_markdown_inline() {
            return false;
        }
        let Some(leaf) = self.live_leaf() else {
            return false;
        };
        let Some(parsed) = self.preview.markdown.parsed.as_ref() else {
            return false;
        };
        // 只有解析出的分隔线才算：HTML 的 `<hr>` 和脚注前的自动分隔线没有原文位置。
        if !matches!(parsed.blocks.get(leaf.block), Some(Block::Rule(Some(_)))) {
            return false;
        }
        // 在行尾插入一个空行，另起一段；已输入的文字原样保留。插入记录的是光标处的选区，撤销后
        // 文字回来、光标仍在行尾。
        self.live_insert_paragraph_break();
        self.ensure_caret_visible();
        true
    }
}
