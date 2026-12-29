//! 命令「Git：合并分支…」的分支选择器：列出当前分支以外的分支，确认后合并到当前分支。

use super::*;

impl App {
    /// 打开选择要合并到当前分支的分支的选择器。
    pub(in crate::app) fn open_merge_branch_picker(&mut self) {
        self.open_branch_picker(GitAnchor::Merge);
    }

    /// 是否为合并用的选择器：选中的分支合并到当前分支，不切换分支。
    pub(crate) fn picker_merges_branch(&self) -> bool {
        self.branch_picker_from(GitAnchor::Merge)
    }

    /// 关闭选择器，把第 `index` 个分支合并到当前分支。
    pub(super) fn merge_picked_branch(&mut self, index: usize) {
        let name = self.git.branches.get(index).map(|b| b.name.clone());
        self.close_picker();
        if let Some(name) = name {
            self.git_merge_branch(name);
        }
    }
}

/// 排出可以合并到当前分支的各个分支：不含当前分支、标签和「新建分支」。
pub(super) fn merge_rows(list: &BranchList<'_>) -> Vec<BranchRow> {
    let mut others = list.branches.to_vec();
    let current = others.iter().position(|b| b.current);
    if let Some(current) = current {
        others.remove(current);
    }
    let mut rows = branch_rows(&BranchList {
        branches: &others,
        tags: &[],
        ..*list
    });
    rows.retain(|row| !matches!(row, BranchRow::Create(_)));
    // 各行的下标换算回含当前分支的列表。
    for row in &mut rows {
        if let BranchRow::Branch { index, .. } = row
            && current.is_some_and(|current| *index >= current)
        {
            *index += 1;
        }
    }
    rows
}
