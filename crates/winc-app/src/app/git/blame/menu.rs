//! 逐行追溯一栏的右键菜单：编辑区、差异的两侧和三栏审阅共用。

use winc_editor::git::BlameFile;
use winc_layout::hit;

use super::*;
use crate::app::DiffTarget;
use crate::app::input::context_menu::{MenuCommand, MenuEntry};

/// 逐行追溯一栏中的一行：最后修改它的提交，以及它在该提交中的位置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlamedLine {
    /// 仓库的根目录。
    pub root: PathBuf,
    /// 最后修改这一行的提交。
    pub commit: BlameCommit,
    /// 提交时的文件。
    pub file: BlameFile,
    /// 提交时的行号（从 1 起）。
    pub line: u32,
}

impl App {
    /// 窗口坐标 (`x`, `y`) 处逐行追溯一栏中的一行，不在该栏上、尚无结果或该行尚未提交时为
    /// `None`。
    pub(in crate::app) fn blamed_line_at(&self, x: f32, y: f32) -> Option<BlamedLine> {
        let id = self.editor.active()?.id;
        let (key, line) = if let Some(line) = self.blame_at(x, y) {
            (BlameKey::Doc(id), line)
        } else if let Some(DiffTarget::Blame(side, line)) = hit(&self.hits.diff, x, y) {
            (self.diff_blame_key(id, side), line)
        } else if let Some(MergeTarget::BlameCell(part, line)) = hit(&self.hits.merge, x, y) {
            (Self::merge_blame_key(id, part), line)
        } else {
            return None;
        };
        let entry = self.git.blame.data.get(&key)?;
        let index = *entry.blame.lines.get(line)?;
        let commit = entry.blame.commits.get(index as usize)?;
        let (file, line) = entry.blame.origin(line)?;
        (!commit.uncommitted).then(|| BlamedLine {
            root: entry.source.root.clone(),
            commit: commit.clone(),
            file: file.clone(),
            line,
        })
    }

    /// 逐行追溯一栏中一行的菜单：查看提交的改动、在日志中查看提交，以及该栏的开关。
    pub(in crate::app) fn blamed_line_menu(&self) -> Vec<MenuEntry> {
        let toggle = match self.git.merge.menu_part {
            Some(part) => MenuCommand::MergeBlame(part),
            None => MenuCommand::ToggleBlame,
        };
        vec![
            MenuEntry::Item(MenuCommand::GitShowDiff, true),
            MenuEntry::Item(MenuCommand::BlameShowCommit, true),
            MenuEntry::Separator,
            MenuEntry::Item(toggle, true),
        ]
    }

    /// 执行逐行追溯中 `blamed` 一行的菜单命令。
    pub(in crate::app) fn run_blamed_line_command(
        &mut self,
        command: MenuCommand,
        blamed: BlamedLine,
    ) {
        match command {
            MenuCommand::GitShowDiff => self.open_blamed_diff(blamed),
            MenuCommand::BlameShowCommit => {
                self.show_blamed_commit(&blamed.commit, Some(blamed.root));
            }
            MenuCommand::MergeBlame(part) => self.toggle_merge_blame(part),
            MenuCommand::ToggleBlame => self.toggle_blame(),
            _ => {}
        }
    }
}
