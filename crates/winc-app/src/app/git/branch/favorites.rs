//! 收藏的分支：查询、切换、重命名与清理。

use winc_editor::git::Branch;

use crate::app::App;

impl App {
    /// 返回当前仓库收藏的分支列表 `(是否远程, 分支名)`。
    pub(crate) fn favorite_branches_for_current(&self) -> &[(bool, String)] {
        self.git
            .root
            .as_ref()
            .and_then(|root| self.state.favorite_branches.get(root))
            .map_or(&[], Vec::as_slice)
    }

    /// 分支 `branch` 是否在当前仓库的收藏列表中。
    pub(crate) fn is_favorite_branch(&self, branch: &Branch) -> bool {
        self.favorite_branches_for_current()
            .iter()
            .any(|(remote, name)| *remote == branch.remote && name == &branch.name)
    }

    /// 切换 `self.git.branches[index]` 的收藏状态。
    pub(in crate::app) fn toggle_favorite_branch(&mut self, index: usize) {
        let Some(branch) = self.git.branches.get(index) else {
            return;
        };
        self.toggle_favorite_branch_key(branch.remote, branch.name.clone());
    }

    /// 切换当前仓库下 `(remote, name)` 的收藏状态并持久化保存。
    pub(super) fn toggle_favorite_branch_key(&mut self, remote: bool, name: String) {
        let Some(root) = self.git.root.clone() else {
            return;
        };
        let key = (remote, name);
        self.update_state(move |state| {
            let list = state.favorite_branches.entry(root.clone()).or_default();
            if let Some(pos) = list.iter().position(|item| *item == key) {
                list.remove(pos);
                if list.is_empty() {
                    state.favorite_branches.remove(&root);
                }
            } else {
                list.push(key);
            }
        });
        self.git.refs_version += 1;
        if self.picker_lists_branches() {
            self.branch_picker_refresh();
        }
        self.request_redraw();
    }

    /// 清理当前仓库中已被删除的失效收藏分支（仅在分支列表已成功加载非空时调用）。
    pub(in crate::app::git) fn prune_favorite_branches(&mut self) {
        let Some(root) = self.git.root.clone() else {
            return;
        };
        if self.git.branches.is_empty() {
            return;
        }
        let Some(existing) = self.state.favorite_branches.get(&root) else {
            return;
        };
        let keep: Vec<(bool, String)> = existing
            .iter()
            .filter(|(remote, name)| {
                self.git
                    .branches
                    .iter()
                    .any(|b| b.remote == *remote && b.name == *name)
            })
            .cloned()
            .collect();
        if keep.len() == existing.len() {
            return;
        }
        self.update_state(move |state| {
            if keep.is_empty() {
                state.favorite_branches.remove(&root);
            } else {
                state.favorite_branches.insert(root, keep);
            }
        });
    }

    /// 重命名本地分支后，把对应的收藏记录同步迁移到新名字。
    pub(super) fn rename_favorite_branch(&mut self, old: &str, new: &str) {
        let Some(root) = self.git.root.clone() else {
            return;
        };
        let has_old = self
            .state
            .favorite_branches
            .get(&root)
            .is_some_and(|list| list.iter().any(|(r, n)| !*r && n == old));
        if !has_old {
            return;
        }
        let (old, new) = (old.to_owned(), new.to_owned());
        self.update_state(move |state| {
            if let Some(list) = state.favorite_branches.get_mut(&root) {
                for (remote, name) in list.iter_mut() {
                    if !*remote && *name == old {
                        *name = new.clone();
                    }
                }
                let mut seen = std::collections::HashSet::new();
                list.retain(|item| seen.insert(item.clone()));
            }
        });
        self.git.refs_version += 1;
    }
}
