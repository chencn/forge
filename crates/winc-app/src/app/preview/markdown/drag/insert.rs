//! 点击拖动把手上方或下方的插入按钮：在顶层块或列表项之前、之后插入新块，并把光标放到
//! 新块中准备输入。
//!
//! 顶层块（含单项列表）插入由空行分隔的空段落，保证随后输入的任意内容都独立成块；多于一项的
//! 顶层列表按项提供把手，在同级插入带有相同记号的新项，有序列表顺延后续项的编号。改动通过
//! 一次文档事务应用，撤销一次即可恢复。

use std::ops::Range;

use winc_core::{Change, EditKind, Lines, Selection, Transaction};
use winc_preview::markdown::ListItems;

use super::rewrite::{Source, body_end, line_start, missing_breaks, next_block_start};
use super::{Element, can_insert};
use crate::app::{App, Focus, Hover};

/// 拖动把手上方或下方的插入按钮。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InsertSide {
    /// 在单元上方插入新块。
    Above,
    /// 在单元下方插入新块。
    Below,
}

/// 一次插入块的原文改动和改动后的光标位置（字节偏移）。
#[derive(Debug, PartialEq, Eq)]
pub(super) struct TextInsert {
    /// 旧原文中被替换的字节范围。
    pub(super) range: Range<usize>,
    /// 替换后的文字。
    pub(super) text: String,
    /// 改动后光标应落到的字节偏移。
    pub(super) caret: usize,
}

impl App {
    /// 在 `element` 的上方或下方（`side`）插入新块并把光标放入其中；返回是否改动了原文。
    pub(in crate::app) fn insert_markdown_block(
        &mut self,
        element: Element,
        side: InsertSide,
    ) -> bool {
        if !can_insert(self, element, side) || !self.check_markdown_editable() {
            return false;
        }
        let Some(planned) = self.plan_insert(element, side) else {
            return false;
        };
        let Some(doc) = self.editor.active() else {
            return false;
        };
        let Some(rope) = doc.text().rope() else {
            return false;
        };
        let lines = rope.line_count();
        let len = rope.len_bytes();
        let start = rope.byte_to_char(planned.range.start.min(len));
        let end = rope.byte_to_char(planned.range.end.min(len));
        let change = Change {
            start,
            removed: rope.slice(start..end).to_string(),
            inserted: planned.text,
        };
        let mut transaction =
            Transaction::new(vec![change], doc.selection, doc.selection, EditKind::Other);
        let mut after = rope.clone();
        transaction.apply(&mut after);
        let caret = after.byte_to_char(planned.caret.min(after.len_bytes()));
        transaction.extra_before = doc.extra_selections().to_vec();
        transaction.after = Selection::point(caret);
        transaction.extra_after = Vec::new();

        let Some(doc) = self.editor.active_mut() else {
            return false;
        };
        doc.apply(transaction);
        doc.goal_cell = None;
        if doc.text().line_count() != lines {
            self.relayout();
        }
        let mouse = self.mouse();
        let md = &mut self.preview.markdown;
        md.drag.clear_hover();
        md.drag.dismissed_at = Some(mouse);
        md.selection = None;
        md.goal = None;
        md.line_end = None;
        md.slide = true;
        self.set_focus(Focus::Editor);
        self.set_hover(Hover::None);
        if self.markdown_live() {
            self.preview.markdown.focused = true;
            self.start_live_editing();
        } else {
            self.preview.markdown.focused = false;
        }
        self.ensure_caret_visible();
        self.reset_blink();
        self.request_redraw();
        true
    }

    /// 计算在 `element` 上方或下方插入新块的原文改动；排版与当前文档不一致时返回 `None`。
    fn plan_insert(&self, element: Element, side: InsertSide) -> Option<TextInsert> {
        let md = &self.preview.markdown;
        let doc = self.editor.active()?;
        let (laid, rope) = (md.layout.as_ref()?, doc.text().rope()?);
        if laid.source != md.parse_serial || md.checked != Some(doc.revision) {
            return None;
        }
        let eol = doc.line_ending.as_str();
        let live = self.markdown_live();
        match element {
            Element::Block(block) => plan_block_insert(rope, &laid.ranges, block, side, eol, live),
            Element::Item { block, item } => {
                let range = laid.ranges.get(block)?;
                let len = rope.len_bytes();
                let start = range.start.min(len);
                let end = range.end.min(len).max(start);
                let text = rope.get_byte_slice(start..end)?.to_string();
                let list = md.drag.list_items(self, block)?;
                plan_list_item_insert(&text, start, &list, item, side, eol)
            }
        }
    }
}

/// 计算在第 `block` 个顶层块上方或下方插入空段落的原文改动。
///
/// 可编辑预览（`live` 为真）只插入一个空段落行：输入文字时由 [`App::insert_typed_text`]
/// 自动补齐与下一块之间的分隔空行，立即退格或向前删除时不会残留空块；分栏模式（`live` 为假）
/// 直接在原文中留出两侧分隔空行，在左侧源码编辑区输入时不会与相邻块合并。文末最后一块下方不留
/// 多余的尾随空行。
pub(super) fn plan_block_insert<S: Source + ?Sized>(
    source: &S,
    ranges: &[Range<usize>],
    block: usize,
    side: InsertSide,
    eol: &str,
    live: bool,
) -> Option<TextInsert> {
    let len = source.len_bytes();
    let range = ranges.get(block).filter(|range| !range.is_empty())?;
    let start = line_start(source, range.start.min(len));
    let tail_breaks = if live { 1 } else { 2 };
    match side {
        InsertSide::Above => {
            let lead = eol.repeat(missing_breaks(source, start));
            let text = format!("{lead}{}", eol.repeat(tail_breaks));
            let caret = start + lead.len();
            Some(TextInsert {
                range: start..start,
                text,
                caret,
            })
        }
        InsertSide::Below => {
            let end = next_block_start(source, ranges, range.start);
            let chunk = source.get(start..end)?;
            let body_len = body_end(&chunk);
            if body_len == 0 {
                return None;
            }
            let body_end_at = start + body_len;
            let mut breaks = 0usize;
            let mut has_following = false;
            for byte in source.bytes_from(body_end_at) {
                match byte {
                    b'\n' => breaks += 1,
                    b' ' | b'\t' | b'\r' => {}
                    _ => {
                        has_following = true;
                        break;
                    }
                }
            }
            if has_following || breaks >= 2 {
                let extra = 2usize.saturating_sub(breaks);
                let text = eol.repeat(tail_breaks + extra);
                let caret = body_end_at + eol.len() * 2;
                Some(TextInsert {
                    range: body_end_at..body_end_at,
                    text,
                    caret,
                })
            } else {
                let count = 2 - breaks;
                let text = eol.repeat(count);
                let caret = len + eol.len() * count;
                Some(TextInsert {
                    range: len..len,
                    text,
                    caret,
                })
            }
        }
    }
}

/// 计算在列表第 `item` 项上方或下方插入同级新列表项的原文改动。
///
/// 新项前缀由 [`ListItems::new_item_prefix`] 生成，松散列表保留项间空行；有序列表按插入位置
/// 编号，并将后续各项重新编号。
pub(super) fn plan_list_item_insert(
    source: &str,
    base: usize,
    list: &ListItems,
    item: usize,
    side: InsertSide,
    eol: &str,
) -> Option<TextInsert> {
    let count = list.ranges.len();
    if item >= count {
        return None;
    }
    let slot = match side {
        InsertSide::Above => item,
        InsertSide::Below => item + 1,
    };
    let new_line = list.new_item_prefix(source, item, slot)?;
    // 任意相邻两项之间隔着空行时视为松散列表，插入的新项同样隔空行。
    let loose = (0..count.saturating_sub(1)).any(|i| {
        let Some(chunk) = source.get(list.ranges[i].clone()) else {
            return false;
        };
        let sep = &chunk[body_end(chunk)..];
        sep.bytes().filter(|&b| b == b'\n').count() >= 2
    });
    let sep = if loose { eol.repeat(2) } else { eol.to_owned() };
    if slot < count {
        let edit_start = list.ranges[slot].start;
        if let Some(ordered) = &list.ordered {
            let edit_end = list.ranges[count - 1].end;
            let mut text =
                String::with_capacity(edit_end - edit_start + new_line.len() + sep.len());
            text.push_str(&new_line);
            text.push_str(&sep);
            for i in slot..count {
                let chunk = source.get(list.ranges[i].clone())?;
                let b = body_end(chunk);
                let renumbered = ordered.renumber(&chunk[..b], i + 1)?;
                text.push_str(&renumbered);
                text.push_str(&chunk[b..]);
            }
            let caret = base + edit_start + new_line.len();
            Some(TextInsert {
                range: base + edit_start..base + edit_end,
                text,
                caret,
            })
        } else {
            let text = format!("{new_line}{sep}");
            let caret = base + edit_start + new_line.len();
            Some(TextInsert {
                range: base + edit_start..base + edit_start,
                text,
                caret,
            })
        }
    } else {
        let last = list.ranges[count - 1].clone();
        let chunk = source.get(last.clone())?;
        let at = last.start + body_end(chunk);
        let text = format!("{sep}{new_line}");
        let caret = base + at + sep.len() + new_line.len();
        Some(TextInsert {
            range: base + at..base + at,
            text,
            caret,
        })
    }
}

#[cfg(test)]
mod tests;
