//! 在工作区文件的差异标签中依次查看提交视图列出的各个文件。

use super::commit::CommitGroup;
use super::*;

/// 最近一次用按钮、快捷键切换到的文件。
///
/// 切换到的文件无法打开时标签保留原内容，下一次切换要从这个文件继续才能跳过它。标签换成了
/// 别的文件（切换成功，或者手动打开了别的文件）后记录即作废，不必逐处清除。
pub(super) struct Stepped {
    /// 差异标签。
    doc: DocumentId,
    /// 切换时标签显示的文件。
    from: PathBuf,
    /// 切换到的文件，以及它所在的组。
    file: PathBuf,
    group: Option<CommitGroup>,
}

/// 下一个要打开的文件：路径、所在的组（暂存区视图中只暂存了一部分的文件有两行）、在列表中
/// 的序号（从 0 起）和文件总数。
pub(in crate::app) struct Step {
    pub(in crate::app) path: PathBuf,
    group: Option<CommitGroup>,
    index: usize,
    total: usize,
}

/// 差异标签显示的比较对应列表中的哪一组；整个文件的比较不区分组。
fn shown_group(kind: DiffKind) -> Option<CommitGroup> {
    match kind {
        DiffKind::Staged => Some(CommitGroup::Staged),
        DiffKind::Unstaged => Some(CommitGroup::Changes),
        DiffKind::Whole => None,
    }
}

impl App {
    /// 标签 `id` 是否为工作区文件的 Git 差异。
    pub(in crate::app) fn steps_changed_files(&self, id: DocumentId) -> bool {
        self.git.diff_tabs.contains_key(&id)
    }

    /// 返回提交视图列出的下一个（`forward`）或上一个文件。
    ///
    /// 当前标签不是工作区文件的差异，或没有更多文件时返回 `None`。从标签显示的文件起算；
    /// 切换到的文件打不开时从它起算，才能跳过它（[`Stepped`]）。只暂存了一部分的文件有两行，
    /// 按行切换，从标签显示的那一组所在的行起算。
    pub(in crate::app) fn next_changed_file(&self, forward: bool) -> Option<Step> {
        let id = self.editor.active()?.id;
        let tab = self.git.diff_tabs.get(&id)?;
        let (current, group) = match &self.git.stepped {
            Some(stepped) if stepped.doc == id && stepped.from == tab.path => {
                (&stepped.file, stepped.group)
            }
            _ => (&tab.path, shown_group(tab.kind)),
        };
        // 列表中已折叠目录内的文件不在 `commit_file_rows` 中，此时按状态中的顺序。
        let mut files = self.commit_file_rows();
        if !files.iter().any(|(path, _)| path == current) {
            let entries = &self.git.status.as_ref()?.entries;
            files = entries.iter().map(|e| (e.path.clone(), None)).collect();
        }
        // 列表重新排列后那一组可能已没有这个文件：退而按路径找。
        let on_row = |(path, row): &(PathBuf, Option<CommitGroup>)| {
            path == current && (group.is_none() || *row == group)
        };
        let at = (files.iter().position(on_row))
            .or_else(|| files.iter().position(|(path, _)| path == current))?;
        let index = if forward { at + 1 } else { at.checked_sub(1)? };
        let (path, group) = files.get(index)?.clone();
        Some(Step {
            path,
            group,
            index,
            total: files.len(),
        })
    }

    /// 在工作区文件的差异标签中打开提交视图列出的下一个（`forward`）或上一个文件，返回是否已打开。
    ///
    /// 新文件在当前标签中打开，连续查看时只占用一个标签。
    pub(in crate::app) fn step_changed_file(&mut self, forward: bool) -> bool {
        let Some(id) = self.editor.active().map(|d| d.id) else {
            return false;
        };
        let Some(step) = self.next_changed_file(forward) else {
            return false;
        };
        let Some(from) = self.git.diff_tabs.get(&id).map(|tab| tab.path.clone()) else {
            return false;
        };
        let name = winc_editor::display_name(&step.path).into_owned();
        self.git.commit.preview = Some(id);
        self.select_commit_file_in(step.path.clone(), step.group, true);
        // 选中文件会清掉上一次的记录，要在这之后写入。
        self.git.stepped = Some(Stepped {
            doc: id,
            from,
            file: step.path,
            group: step.group,
        });
        let (index, total) = (step.index + 1, step.total);
        let name = name.as_str();
        self.flash(if forward {
            t!("git-next-file", name = name, index = index, total = total)
        } else {
            t!(
                "git-previous-file",
                name = name,
                index = index,
                total = total
            )
        });
        true
    }
}
