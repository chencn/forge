//! 超过 [`EDIT_LIMIT`] 的编辑：不把删去的文字读进撤销记录，改为保存编辑前整个文本的快照。
//!
//! 大文件的文本是对磁盘原文和新增文字的片段表，快照只复制这张表，不读出文字；普通文档的
//! `Rope` 共用未改动的部分，复制也很便宜。撤销历史中记一个整体替换（[`EditKind::Replaced`]），
//! 撤销、重做到它时把快照与当前文本互换：撤销能回到编辑之前，未保存的标记照常。
//!
//! 只有替换成的文字与选中的内容无关的命令这样执行：键入、粘贴、删除和换行。其余命令要读出
//! 选中的文字，仍受上限限制。

use std::ops::Range;

use winc_core::edit::{Change, Transaction};
use winc_core::text::EditBuffer;

use super::*;
use crate::Command;
use crate::editing::folding::Tracked;

impl Document {
    /// 替换一段文字并记入独立的撤销单元，完成后将主选区定位到 `after`。
    ///
    /// 文档只读或无法为大文件保留撤销快照时返回 `false`。
    pub fn replace_text_range(
        &mut self,
        range: Range<usize>,
        inserted: String,
        after: Selection,
    ) -> bool {
        if self.readonly_reason().is_some()
            || self.in_provisional()
            || range.start > range.end
            || range.end > self.text.end_pos()
        {
            return false;
        }
        let before = self.selection;
        let size = self.text.byte_len(range.start, range.end);
        let extra = self.all_selections().skip(1).collect();
        if size <= EDIT_LIMIT {
            let removed = self.text.substring(range.start, range.end);
            if removed == inserted {
                self.selection = after.clamped(self.text.end_pos());
                return true;
            }
            let change = Change {
                start: range.start,
                removed,
                inserted,
            };
            let mut transaction = Transaction::new(vec![change], before, after, EditKind::Other);
            transaction.extra_before = extra;
            self.history.seal();
            self.apply(transaction);
            self.history.seal();
            return true;
        }
        let Some(saved) = snapshot(&self.text) else {
            return false;
        };
        Tracked {
            text: &mut self.text,
            folds: &mut self.folds,
            bookmarks: &mut self.bookmarks,
            whole: &mut self.whole,
            marks: &mut self.marks,
            parked: &mut self.parked,
            lsp: &mut self.lsp,
            run: &mut self.run,
            inlays: &mut self.inlays,
            snippet: &mut self.snippet_edits,
            hold: false,
        }
        .replace(range.start, range.len(), &inserted);

        let held = match &saved {
            Content::Large(large) => large.held_bytes(),
            Content::Rope(_) => size as usize,
        };
        let mut transaction = Transaction::replaced(before, after, held);
        transaction.extra_before = extra;
        self.history.push(transaction);
        self.history.seal();
        self.replaced.push((self.history.version(), saved));
        self.forget_replaced();
        self.after_change(range.start);
        self.selection = after.clamped(self.text.end_pos());
        true
    }

    /// 选区合计超过 [`EDIT_LIMIT`] 时不能执行 `command` 的原因；可以按整体替换执行，或没有
    /// 超过上限时返回 `None`。
    pub(super) fn oversized_blocked(&self, command: &Command) -> Option<&'static str> {
        // 多光标时每个选区都会被改写，按全部选区的总和计算；光标（空选区）不占字节。
        let mut total = 0;
        for selection in self.all_selections().filter(|s| !s.is_empty()) {
            total += self.text.byte_len(selection.from(), selection.to());
            if total > EDIT_LIMIT {
                return match self.replacement(command) {
                    Some(_) if !self.history.in_provisional() => None,
                    _ => Some(t!("editor-selection-too-large-to-edit")),
                };
            }
        }
        None
    }

    /// 选区超过 [`EDIT_LIMIT`] 时按整体替换执行 `command`（见本模块的说明）；返回是否这样
    /// 执行了。没有超过上限或命令不能这样执行时什么也不做，返回 `false`。
    pub(crate) fn replace_oversized(&mut self, command: &Command) -> bool {
        let selections: Vec<Selection> = self.all_selections().collect();
        let size: u64 = (selections.iter())
            .map(|s| self.text.byte_len(s.from(), s.to()))
            .sum();
        let Some(inserted) = self.replacement(command).filter(|_| size > EDIT_LIMIT) else {
            return false;
        };
        let Some(snapshot) = snapshot(&self.text) else {
            return false;
        };
        self.keep_provisional_for_command();
        // 各选区从后往前替换，前面的位置不受影响；替换后的位置按前面各处长度的变化推算。
        let mut ranges: Vec<(usize, usize)> =
            selections.iter().map(|s| (s.from(), s.to())).collect();
        ranges.sort_unstable();
        let mut text = Tracked {
            text: &mut self.text,
            folds: &mut self.folds,
            bookmarks: &mut self.bookmarks,
            whole: &mut self.whole,
            marks: &mut self.marks,
            parked: &mut self.parked,
            lsp: &mut self.lsp,
            inlays: &mut self.inlays,
            run: &mut self.run,
            snippet: &mut self.snippet_edits,
            hold: false,
        };
        for &(from, to) in ranges.iter().rev() {
            text.replace(from, to - from, &inserted);
        }
        drop(text);
        let added = inserted.chars().count();
        let moved = |from: usize| {
            let shift: isize = (ranges.iter())
                .take_while(|&&(start, _)| start < from)
                .map(|&(start, end)| added as isize - (end - start) as isize)
                .sum();
            Selection::point(from.saturating_add_signed(shift) + added)
        };
        let after = moved(self.selection.from());
        let extra_after: Vec<Selection> = selections[1..].iter().map(|s| moved(s.from())).collect();
        // 快照占用的内存：大文件是新增缓冲和片段表；普通文档与当前文本共用未改动的部分，多占的是
        // 被替换掉的内容。
        let held = match &snapshot {
            Content::Large(large) => large.held_bytes(),
            Content::Rope(_) => size as usize,
        };
        let mut transaction = Transaction::replaced(selections[0], after, held);
        transaction.extra_before = selections[1..].to_vec();
        transaction.extra_after = extra_after.clone();
        self.history.push(transaction);
        self.replaced.push((self.history.version(), snapshot));
        self.forget_replaced();
        self.after_change(ranges[0].0);
        self.redetect_line_ending();
        self.selection = after;
        self.restore_extra(extra_after);
        true
    }

    /// 撤销或重做到版本 `version` 的整体替换：把为它保存的文本与当前文本互换，与重新读入文件
    /// 一样重置随文本记录的状态。
    pub(crate) fn swap_replaced(&mut self, version: u64) {
        let Some((_, saved)) = self.replaced.iter_mut().find(|(v, _)| *v == version) else {
            return;
        };
        self.parked.replace_text(&self.text, saved);
        std::mem::swap(&mut self.text, saved);
        self.reset_run_text();
        self.reset_lsp_text();
        self.whole.forget();
        self.clear_folds();
    }

    /// 丢掉撤销历史中已经没有的整体替换保存的文本：被丢弃、清空或因新的修改不能再重做的。
    pub(crate) fn forget_replaced(&mut self) {
        let history = &self.history;
        self.replaced.retain(|(version, _)| history.holds(*version));
    }

    /// 命令 `command` 把各选区替换成的文字：与选中的内容无关时才有。
    fn replacement(&self, command: &Command) -> Option<String> {
        let line_ending = self.line_ending.as_str();
        Some(match command {
            Command::Insert(s) | Command::Paste(s) => {
                crate::editing::command::normalize_newlines(s, line_ending).into_owned()
            }
            Command::Backspace { .. } | Command::Delete { .. } => String::new(),
            Command::Newline => line_ending.to_owned(),
            _ => return None,
        })
    }
}

/// 复制文本 `text`：大文件只复制片段表，复制文件句柄失败（打开的文件太多）时返回 `None`。
pub(super) fn snapshot(text: &Content) -> Option<Content> {
    Some(match text {
        Content::Rope(rope) => Content::Rope(rope.clone()),
        Content::Large(large) => Content::Large(Box::new(large.try_clone().ok()?)),
    })
}
