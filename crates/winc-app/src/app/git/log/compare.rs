//! 比较两个提交，或者一个分支和当前分支。

use super::*;
use winc_editor::git::log::BranchSides;

impl App {
    /// 比较当前日志里第 `a`、`b` 两行的提交：旧的（下面那行）在左，新的在右。
    ///
    /// 固定在最前面的提交（见 `LogQuery::pin`）不在按时间排列的位置上，总是作为旧的一侧：
    /// 它通常是转到的、已不在任何分支上的较早版本。
    fn compare_log_rows(&mut self, a: usize, b: usize) {
        let Some(view) = self.log_view() else {
            return;
        };
        if !view.same_repository(&[a, b]) {
            return;
        }
        let pinned = |row: usize| {
            let oid = view.commits.get(row).map(|c| c.oid.as_str());
            oid.is_some() && oid == view.query.pin.as_deref()
        };
        let (newer, older) = match (pinned(a), pinned(b)) {
            (true, false) => (b, a),
            (false, true) => (a, b),
            _ => (a.min(b), a.max(b)),
        };
        let (Some(to), Some(from)) = (view.commits.get(newer), view.commits.get(older)) else {
            return;
        };
        let (from, to) = (from.oid.clone(), to.oid.clone());
        self.start_log_compare(from, to);
    }

    /// 比较选中的两个提交 `oids`（右键菜单「比较这两个提交」）：较旧的在左；不是两个提交，或
    /// 不在日志里时不做事。
    pub(in crate::app) fn compare_log_commits(&mut self, oids: &[String]) {
        let Some(view) = self.log_view() else {
            return;
        };
        let rows: Vec<usize> = (oids.iter())
            .filter_map(|oid| view.commit_row(oid))
            .collect();
        if let [a, b] = rows[..] {
            self.compare_log_rows(a, b);
        }
    }

    /// 在当前日志标签里比较 `from`（旧）和 `to`（新），在后台取两者之间改了的文件。
    pub(super) fn start_log_compare(&mut self, from: String, to: String) {
        self.start_compare(from, Some(to));
    }

    /// 在当前日志标签里比较提交 `oid` 与当前本地工作区，在后台取两者之间改了的文件。
    pub(super) fn compare_log_with_worktree(&mut self, oid: String) {
        self.start_compare(oid, None);
    }

    /// 在当前日志标签里开始一次比较：`to` 为 `Some` 时比两个提交，为 `None` 时比 `from` 与本地工作区。
    fn start_compare(&mut self, from: String, to: Option<String>) {
        self.git.log.file = None;
        // 比较两个版本时不再选中一段或几个提交。
        if let Some(view) = self.log_doc_mut().and_then(|d| d.log.as_deref_mut()) {
            view.anchor = None;
            view.marked.clear();
        }
        let Some(root) = self.active_log_root().map(Path::to_path_buf) else {
            return;
        };
        let Some(doc) = self.log_doc_mut() else {
            return;
        };
        let id = doc.id;
        let Some(view) = doc.log.as_deref_mut() else {
            return;
        };
        let worktree = to.is_none();
        let to = to.unwrap_or_default();
        view.compare_request += 1;
        let request = view.compare_request;
        view.compare = Some(Compare {
            from: from.clone(),
            to: to.clone(),
            to_name: worktree.then(|| t!("git-diff-side-worktree").to_owned()),
            worktree,
            ..Compare::default()
        });
        view.details_scroll = 0.0;
        self.git.log.waiting = Some(Instant::now() + LOADING_DELAY);
        let sender = self.git.log.results.0.clone();
        self.spawn_git(UserEvent::GitLog, move |tool| {
            let files = match tool {
                Ok(git) if worktree => git.worktree_diff_files(&root, &from, &Cancel::default()),
                Ok(git) => git.commit_files(&root, Some(&from), &to, &Cancel::default()),
                Err(e) => Err(unusable(&e)),
            };
            let _ = sender.send(Loaded::Compare {
                doc: id,
                request,
                files,
            });
        });
        self.request_redraw();
    }

    /// 选中一段提交时，详情改为整个区间的改动。
    ///
    /// 首尾相连的父子链比较最早提交的父版本与最新提交。跨分支的区间逐个合并所选提交，避免把
    /// 未选中的提交算入差异。按路径筛选时列出的父提交经过改写，不做区间比较。
    pub(super) fn compare_selected_range(&mut self) {
        let Some(view) = self.log_view().filter(|view| view.query.path.is_none()) else {
            return;
        };
        let Some((top, bottom)) = view.selected_range() else {
            return;
        };
        let rows = view.selected_rows();
        if !view.same_repository(&rows) {
            return;
        }
        let commits = &view.commits;
        let chain = !view.query.rewrites_parents()
            && rows
                .windows(2)
                .all(|pair| commits[pair[0]].parents.first() == Some(&commits[pair[1]].oid));
        if chain && let Some(base) = commits[bottom].parents.first() {
            let (from, to, anchor) = (base.clone(), commits[top].oid.clone(), view.anchor);
            let count = rows.len();
            self.start_log_compare(from, to);
            if let Some(view) = self.log_doc_mut().and_then(|d| d.log.as_deref_mut()) {
                view.anchor = anchor;
                if let Some(compare) = &mut view.compare {
                    compare.commits = Some(count);
                }
            }
        } else {
            self.merge_log_rows(rows);
        }
    }

    /// 打开「与指定版本比较」对话框：输入要与提交 `oid` 比较的提交号、分支名或标签名。
    pub(super) fn open_compare_revision(&mut self, oid: String) {
        use crate::app::git::form::FormKind;
        self.show_form_dialog(
            FormKind::CompareRevision { commit: oid },
            TextField::default(),
            winc_layout::DialogPart::Branch,
        );
    }

    /// 在当前日志标签里比较提交 `commit` 与输入的 `revision`（提交号、分支名或标签名）。
    ///
    /// 在后台把 `revision` 解析成提交号并取回改了的文件，成功后才进入比较，文件列表和之后打开
    /// 的差异因此指同一个提交；无法解析时提示原因，日志保持原样。`revision` 是 `commit` 的祖先
    /// 时放在旧的一侧，否则 `commit` 在旧的一侧。
    pub(in crate::app::git) fn compare_log_with_revision(
        &mut self,
        commit: String,
        revision: String,
    ) {
        let Some(root) = self.active_log_root().map(Path::to_path_buf) else {
            return;
        };
        let Some((id, request)) = self.log_doc_mut().and_then(|doc| {
            let view = doc.log.as_deref_mut()?;
            view.compare_request += 1;
            Some((doc.id, view.compare_request))
        }) else {
            return;
        };
        let sender = self.git.log.results.0.clone();
        self.spawn_git(UserEvent::GitLog, move |tool| {
            let result = tool.map_err(|e| unusable(&e)).and_then(|git| {
                let cancel = Cancel::default();
                let oid = git.resolve_revision(&root, &revision, &cancel)?;
                // 输入的不是提交号（或其缩写）时为分支名或标签名，显示时保留。
                let typed = revision.to_ascii_lowercase();
                let name = (!oid.starts_with(&typed)).then(|| revision.clone());
                let older = oid != commit && git.is_ancestor(&root, &oid, &commit, &cancel);
                let (from, to, from_name, to_name) = match older {
                    true => (oid, commit, name, None),
                    false => (commit, oid, None, name),
                };
                let files = git.commit_files(&root, Some(&from), &to, &cancel)?;
                Ok(Compare {
                    from,
                    to,
                    from_name,
                    to_name,
                    files: Some(files),
                    ..Compare::default()
                })
            });
            let _ = sender.send(Loaded::CompareRevision {
                doc: id,
                request,
                revision,
                result: result.map(Box::new),
            });
        });
    }

    /// 退出比较，详情一栏回到选着的提交。
    pub(in crate::app) fn clear_log_compare(&mut self) {
        self.git.log.file = None;
        if let Some(view) = self.log_view_mut() {
            // 尚未返回的「与指定版本比较」随之作废；合并查看的几个提交退出后不再选中。
            view.compare_request += 1;
            view.marked.clear();
            if view.compare.take().is_none() {
                return;
            }
            view.details_scroll = 0.0;
            self.request_redraw();
        }
    }

    /// 比较当前分支与 `other`（完整的引用名，显示为 `label`）：打开日志，详情一栏列出一方自与
    /// 另一方分叉以来改了的文件，默认是当前分支的改动，`reversed` 为真时是 `other` 的。
    pub(in crate::app) fn git_compare_branch(
        &mut self,
        other: String,
        label: String,
        reversed: bool,
    ) {
        let sides = BranchSides {
            current: self.current_branch_label(),
            other,
            label,
            reversed,
        };
        self.git_show_log();
        if !self.log_active() {
            return;
        }
        let Some(root) = self.git.root.clone() else {
            return;
        };
        if self.active_log_root() != Some(&root) {
            self.set_log_repositories(vec![root.clone()]);
        }
        // 尚未返回的比较作废：连续换对象或交换两方时以最后一次为准。
        let Some((id, request)) = self.log_doc_mut().and_then(|doc| {
            let view = doc.log.as_deref_mut()?;
            view.compare_request += 1;
            Some((doc.id, view.compare_request))
        }) else {
            return;
        };
        let sender = self.git.log.results.0.clone();
        self.spawn_git(UserEvent::GitLog, move |tool| {
            let revision = sides.label.clone();
            let result = tool.map_err(|e| unusable(&e)).and_then(|git| {
                let cancel = Cancel::default();
                let head = git.resolve_revision(&root, "HEAD", &cancel)?;
                let other = git.resolve_revision(&root, &sides.other, &cancel)?;
                let from = git.merge_base(&root, &other, &head, &cancel)?;
                let to = if sides.reversed { other } else { head };
                let files = git.commit_files(&root, Some(&from), &to, &cancel)?;
                Ok(Compare {
                    from,
                    to,
                    branches: Some(sides),
                    files: Some(files),
                    ..Compare::default()
                })
            });
            let _ = sender.send(Loaded::CompareRevision {
                doc: id,
                request,
                revision,
                result: result.map(Box::new),
            });
        });
    }

    /// 返回日志中正在进行的分支比较的两方。
    fn compared_branches(&self) -> Option<&BranchSides> {
        self.log_view()?.compare.as_ref()?.branches.as_ref()
    }

    /// 交换分支比较的两方：改看另一方自分叉以来的改动。
    pub(super) fn swap_compared_branches(&mut self) {
        if let Some(sides) = self.compared_branches().cloned() {
            self.git_compare_branch(sides.other, sides.label, !sides.reversed);
        }
    }

    /// 打开分支选择器，更换分支比较的另一方。
    pub(super) fn open_compare_target_picker(&mut self) {
        self.overlays.picker.compare_file = None;
        self.open_branch_picker(crate::app::GitAnchor::Compare);
    }

    /// 分支比较的另一方换成选中的 `other`，看哪一方的改动不变。
    pub(in crate::app) fn change_compare_target(&mut self, other: String, label: String) {
        let reversed = self.compared_branches().is_some_and(|s| s.reversed);
        self.git_compare_branch(other, label, reversed);
    }
}
