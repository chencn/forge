//! 临时编辑：期间的修改在结束时全部撤回，文本、撤销与重做记录都回到开始时的状态。
//!
//! 用于在文档中就地预览、确认之后再由其他途径应用的修改，例如就地重命名符号。

use ropey::Rope;
use winc_config::AutoPairs;
use winc_core::edit::Transaction;
use winc_core::{Lines, Selection};

use crate::editing::folding::Tracked;
use crate::{Command, Document};

impl Document {
    /// 开始临时编辑：此后的修改照常显示和撤销，由 [`Document::end_provisional`] 全部撤回，
    /// 不留下撤销或重做记录。已在临时编辑中时不做任何事。
    pub fn begin_provisional(&mut self) {
        self.history.begin_provisional();
    }

    /// 作为临时编辑自身的修改执行 `command`；参数同 [`Document::execute_with_auto_pairs`]。
    ///
    /// 临时编辑期间其他途径到来的修改按 [`Document::end_provisional`] 的说明处理。
    pub fn execute_provisional(
        &mut self,
        command: Command,
        page_lines: usize,
        tab_width: usize,
        auto_pairs: AutoPairs,
    ) {
        self.history.set_provisional_editing(true);
        self.execute_with_auto_pairs(command, page_lines, tab_width, auto_pairs);
        self.history.set_provisional_editing(false);
    }

    /// 是否处于临时编辑中。重新读取磁盘文件会清空撤销记录，临时编辑随之结束。
    pub fn in_provisional(&self) -> bool {
        self.history.in_provisional()
    }

    /// 临时编辑期间收到其他途径的修改 `transaction`（相对于当前文本）时结束临时编辑，返回结束后
    /// 应当应用的事务；不在临时编辑中或修改由临时编辑自身发起时原样返回。
    ///
    /// 修改不触及临时编辑改动过的区间时撤回临时修改，修改换算到撤回后的文本上；否则保留临时修改，
    /// 使其成为普通的撤销单元。两种情况下其他途径的修改都不会丢失。
    pub(crate) fn leave_provisional_for(&mut self, transaction: Transaction) -> Transaction {
        if !self.history.provisional_foreign() {
            return transaction;
        }
        match self.history.rebase_provisional(&transaction) {
            Some(rebased) => {
                self.end_provisional();
                rebased
            }
            None => {
                self.history.keep_provisional();
                transaction
            }
        }
    }

    /// 临时编辑期间在各个选区上执行其他途径的编辑命令之前，保留临时修改并结束临时编辑：命令依据的
    /// 是临时修改之后的文本和选区。
    pub(crate) fn keep_provisional_for_command(&mut self) {
        if self.history.provisional_foreign() {
            self.history.keep_provisional();
        }
    }

    /// 返回临时编辑开始前的文本：在当前文本的副本上撤回临时修改；不在临时编辑中时返回当前文本的
    /// 副本。大文件返回 `None`。
    ///
    /// 复制文本不复制内容本身，耗时与临时修改的处数成正比。
    pub fn rope_before_provisional(&self) -> Option<Rope> {
        let mut rope = self.text.rope()?.clone();
        self.history.revert_provisional_in(&mut rope);
        Some(rope)
    }

    /// 返回主选区在临时编辑开始前的文本中的对应位置，见 [`Document::rope_before_provisional`]。
    pub fn selection_before_provisional(&self) -> Selection {
        self.history.selection_before_provisional(self.selection)
    }

    /// 临时编辑开始前是否有未保存的修改；不在临时编辑中时同 [`Document::is_dirty`]。
    pub fn was_dirty(&self) -> bool {
        self.history.was_dirty()
    }

    /// 结束临时编辑：撤回期间的全部修改，文本回到开始时的内容，撤销与重做记录同样恢复。
    ///
    /// 选区夹取到文本范围内，其余选区随版本号变化失效；调用方随后设置需要的选区。
    pub fn end_provisional(&mut self) {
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
        let result = self.history.end_provisional(&mut text);
        drop(text);
        if let Some(first) = result {
            self.after_change(first);
            self.redetect_line_ending();
            self.selection = self.selection.clamped(self.text.end_pos());
        }
    }
}

#[cfg(test)]
mod tests;
