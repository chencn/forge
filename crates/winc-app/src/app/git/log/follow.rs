//! 面板中的文件历史：选中提交时在预览标签里显示该文件的改动，差异里的上一个、下一个切换到相邻
//! 的提交。
//!
//! 只在面板模式且未最大化时：预览打开在可见的编辑区，不盖住提交列表。其余情形回车或双击打开。

use super::*;

impl App {
    /// 当前日志是否为可以随选中提交预览的文件历史。
    fn follows_history(&self) -> bool {
        self.git.panel.docked
            && !self.git.panel.full
            && self.log_view().is_some_and(|view| {
                view.query.path.is_some() && view.compare.is_none() && !view.multi_selected()
            })
    }

    /// 用户在提交列表中选中第 `row` 行（单击或方向键）：文件历史中随之打开所看文件的差异。
    ///
    /// 详情尚未取回时记下这个提交，取回后打开（`open_first`）。
    pub(in crate::app) fn browse_log_row(&mut self, row: usize) {
        self.select_log_row(row);
        if !self.follows_history() {
            return;
        }
        match self.log_first_file() {
            Some(first) => {
                // 跨提交切换时要停在第一处还是最后一处改动，不受这次打开影响。
                let land = self.diff.land;
                self.open_log_file(first);
                self.diff.land = land;
            }
            None => {
                self.git.log.open_first = (self.log_view())
                    .and_then(|view| view.selected_oid())
                    .map(str::to_owned);
            }
        }
    }

    /// 当前标签是文件历史预览的差异时，返回相邻提交所在的行；`forward` 取更早的一个。
    fn history_neighbor(&self, forward: bool) -> Option<usize> {
        let id = self.editor.active()?.id;
        if !self.steps_log_files(id) || !self.follows_history() {
            return None;
        }
        // 看的是同一提交里的其他文件时，仍按文件切换。
        let tree = (self.git.log.tree.as_ref()).filter(|tree| tree.selected == 0)?;
        let view = self.log_view()?;
        let at = view.commits.iter().position(|c| c.oid == tree.source.new)?;
        let next = if forward { at + 1 } else { at.checked_sub(1)? };
        (next < view.commits.len()).then_some(next)
    }

    /// 返回相邻提交的说明，供「再次执行」的提示使用。
    pub(in crate::app) fn next_history_commit(&self, forward: bool) -> Option<String> {
        let row = self.history_neighbor(forward)?;
        let commit = self.log_view()?.commits.get(row)?;
        Some(commit.subject.clone())
    }

    /// 在同一个差异标签里查看相邻提交对该文件的改动，返回是否已切换。
    pub(in crate::app) fn step_history_commit(&mut self, forward: bool) -> bool {
        let Some(row) = self.history_neighbor(forward) else {
            return false;
        };
        let Some(name) = self.next_history_commit(forward) else {
            return false;
        };
        self.browse_log_row(row);
        self.flash(match forward {
            true => t!("git-older-commit", name = name.as_str()),
            false => t!("git-newer-commit", name = name.as_str()),
        });
        true
    }
}
