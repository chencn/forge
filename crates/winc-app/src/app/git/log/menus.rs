//! 提交和改动文件的菜单（含复制补丁、与本地版本比较），以及执行前要确认的操作。

use winc_editor::git::recent::Side;
use winc_editor::git::{Change, Entry, STATUS_LIMIT, TagTarget};
use winc_i18n::t;

use super::*;
use crate::app::NoticeKind;
use crate::app::input::context_menu::CommitActions;

/// 返回引用 `reference` 的标签名；不是标签时返回 `None`。
pub(in crate::app) fn tag_name(reference: &Ref) -> Option<&str> {
    match reference {
        Ref::Tag(name) => Some(name),
        _ => None,
    }
}

impl App {
    /// 返回当前日志详情中文件 `path` 所对应的提交/版本：与工作区比较时为旧的一侧，比较两个版本时为
    /// 新的一侧，合并查看不相连的几个提交时为最晚改动该文件的那一个。
    pub(in crate::app) fn log_file_revision(&self, path: &Path) -> Option<String> {
        self.log_view().and_then(|v| match &v.compare {
            Some(c) if c.worktree => Some(c.from.clone()),
            Some(c) if c.spans.is_empty() => Some(c.to.clone()),
            Some(c) => {
                let at = c.files.as_ref()?.iter().position(|f| f.path == path)?;
                c.spans.get(at).map(|(_, new)| new.clone())
            }
            None => v.selected_oid().map(str::to_owned),
        })
    }

    /// 把文件 `path` 在详情里的版本（选中的提交；比较两个版本时是新的一边）和工作区里的版本
    /// 并排比较，在后台读取，打开为新标签（见 [`Loaded::LocalDiff`]）。
    pub(super) fn compare_log_file_with_local(&mut self, path: PathBuf) {
        let Some(root) = self.active_log_root().map(Path::to_path_buf) else {
            return;
        };
        let Some(rev) = self.log_file_revision(&path) else {
            return;
        };
        let name = winc_editor::display_name(&path).into_owned();
        let title = t!(
            "git-log-local-diff-title",
            name = name.as_str(),
            rev = short(&rev)
        );
        let sender = self.git.log.results.0.clone();
        let indent_heuristic = self.editor.diff_indent_heuristic;
        self.spawn_git(UserEvent::GitLog, move |tool| {
            let view = tool
                .map_err(|e| unusable(&e))
                .and_then(|git| local_diff(&git, &root, &rev, &path, &path, indent_heuristic))
                .map(Box::new);
            let _ = sender.send(Loaded::LocalDiff { title, view });
        });
    }

    /// 把文件 `path` 恢复为当前日志详情所选版本的内容到工作区，会覆盖未提交的更改时先请用户确认。
    pub(super) fn restore_log_file(&mut self, path: PathBuf) {
        let Some(root) = self.active_log_root().map(Path::to_path_buf) else {
            return;
        };
        let Some(rev) = self.log_file_revision(&path) else {
            return;
        };
        if self.window.handle.is_some() && self.restore_overwrites(&root, &path) {
            let name = winc_editor::display_name(&path).into_owned();
            let message = t!(
                "git-log-file-restore-confirm",
                name = name.as_str(),
                rev = short(&rev)
            );
            let detail = t!("git-log-file-restore-confirm-detail");
            let button = t!("git-log-file-restore-confirm-button");
            self.show_confirm(&message, detail, button, move |ok| {
                ok.then(|| UserEvent::GitRestoreFile(root.clone(), rev.clone(), path.clone()))
            });
            return;
        }
        self.restore_file_from(root, rev, path);
    }

    /// 恢复仓库 `root` 中的文件 `path` 是否可能覆盖未提交的内容：文件有更改、未跟踪、被忽略或有
    /// 未保存的修改，以及仓库的状态未读到或不完整时为真。工作区中已删除的文件没有可覆盖的内容。
    fn restore_overwrites(&self, root: &Path, path: &Path) -> bool {
        let overlaps = |other: &Path| path.starts_with(other) || other.starts_with(path);
        let changed = self.status_in(root, |status| {
            let entry = |e: &Entry| overlaps(&e.path) && e.unstaged != Some(Change::Deleted);
            status.truncated
                || status.ignored.len() >= STATUS_LIMIT
                || status.entries.iter().any(entry)
                || status.ignored.iter().any(|ignored| overlaps(ignored))
        });
        let document = self.editor.document_path(path);
        changed.unwrap_or(true)
            || (self.editor.documents.iter())
                .any(|d| d.path.as_ref().is_some_and(|p| p.starts_with(&document)) && d.is_dirty())
    }

    /// 把仓库 `root` 中的文件 `path` 恢复为版本 `rev` 的内容到工作区（见 [`Loaded::Restored`]）。
    pub(in crate::app) fn restore_file_from(&mut self, root: PathBuf, rev: String, path: PathBuf) {
        // 正在进行的后台保存先完成，避免它在恢复之后又写回旧的内容。远端的保存在按顺序改动远端
        // 文件的线程上，恢复经过这个线程之后才开始。
        if winc_backend::is_remote(&root) {
            let then = move |app: &mut App, ()| app.restore_in_git(root, rev, path);
            self.file_work_in_background(Some(Vec::new()), || (), then);
        } else {
            self.wait_for_saves();
            self.restore_in_git(root, rev, path);
        }
    }

    /// 在后台用 `git` 完成 [`App::restore_file_from`] 的恢复。
    fn restore_in_git(&mut self, root: PathBuf, rev: String, path: PathBuf) {
        let sender = self.git.log.results.0.clone();
        self.spawn_git(UserEvent::GitLog, move |tool| {
            let result = tool
                .map_err(|e| unusable(&e))
                .and_then(|git| git.restore_from(&root, &rev, std::slice::from_ref(&path)));
            let _ = sender.send(Loaded::Restored {
                root,
                path,
                rev,
                result,
            });
        });
    }

    /// 在后台取仓库 `root` 中提交 `oid` 的补丁，取到后复制到剪贴板（见 [`Loaded::Patch`]）。
    pub(super) fn copy_log_patch(&mut self, root: PathBuf, oid: String) {
        let sender = self.git.log.results.0.clone();
        self.spawn_git(UserEvent::GitLog, move |tool| {
            let result = match tool {
                Ok(git) => git.commit_patch(&root, &oid, &Cancel::default()),
                Err(e) => Err(unusable(&e)),
            };
            let _ = sender.send(Loaded::Patch { oid, result });
        });
    }

    /// 根据引用本身解析对应的右键菜单目标（分支操作或标签操作）；不属于当前仓库的分支/标签或分离
    /// `HEAD` 时返回 `None`。
    pub(in crate::app) fn menu_target_for_ref(&self, reference: &Ref) -> Option<MenuTarget> {
        if self.active_log_root() != self.git.root.as_deref() {
            return None;
        }
        match reference {
            Ref::Head(name) | Ref::Branch(name) => self
                .git
                .branches
                .iter()
                .position(|b| !b.remote && b.name == *name)
                .map(MenuTarget::BranchOps),
            Ref::Remote(name) => self
                .git
                .branches
                .iter()
                .position(|b| b.remote && b.name == *name)
                .map(MenuTarget::BranchOps),
            Ref::Tag(name) => self
                .git
                .tags
                .iter()
                .position(|t| t == name)
                .map(MenuTarget::TagOps),
            Ref::Detached => None,
        }
    }

    /// 右键点在日志提交行的分支/标签徽章，或完整引用弹窗的某一行上：返回该分支/标签专属菜单目标。
    pub(in crate::app) fn log_ref_context_target(&mut self, x: f32, y: f32) -> Option<MenuTarget> {
        if !self.log_active() {
            return None;
        }
        if let Some(popover) = self.git.log.refs_popover.clone()
            && popover.rect.contains(x, y)
        {
            let hit = popover
                .hits
                .iter()
                .find(|(rect, _)| rect.contains(x, y))
                .map(|(_, t)| *t)?;
            let idx = match hit {
                RefPopoverHit::Row(i) | RefPopoverHit::Copy(i) => i,
            };
            let reference = self
                .log_view()?
                .commits
                .get(self.log_view()?.selected?)
                .filter(|c| popover.key.matches(c))?
                .labels()
                .get(idx)
                .map(|(r, _)| (*r).clone())?;
            return self.menu_target_for_ref(&reference);
        }
        let reference = match winc_layout::hit(&self.hits.log, x, y)? {
            LogTarget::RefBadge(row, idx) => {
                self.set_focus(self.log_focus());
                self.select_log_row(row);
                self.log_view()?
                    .commits
                    .get(row)?
                    .labels()
                    .get(idx)
                    .map(|(r, _)| (*r).clone())?
            }
            LogTarget::CopyRef(idx) => {
                self.set_focus(self.log_focus());
                let view = self.log_view()?;
                view.commits
                    .get(view.selected?)?
                    .labels()
                    .get(idx)
                    .map(|(r, _)| (*r).clone())?
            }
            _ => return None,
        };
        self.menu_target_for_ref(&reference)
    }

    /// 右键点在日志的一个提交上：选中它，返回它的提交号。
    pub(in crate::app) fn log_context_target(&mut self, x: f32, y: f32) -> Option<String> {
        if !self.log_active() {
            return None;
        }
        let (LogTarget::Row(row)
        | LogTarget::Dot(row)
        | LogTarget::Avatar(row)
        | LogTarget::RefBadge(row, _)
        | LogTarget::RefsMore(row)) = winc_layout::hit(&self.hits.log, x, y)?
        else {
            return None;
        };
        self.set_focus(self.log_focus());
        self.select_log_row(row);
        let view = self.log_view()?;
        Some(view.commits.get(row)?.oid.clone())
    }

    /// 右键点在日志里选中的一段或几个提交上：返回它们的提交号，新的在前；点在选中的提交以外
    /// 时返回 `None`（由 [`Self::log_context_target`] 改选被点击的提交）。
    pub(in crate::app) fn log_range_context_target(
        &mut self,
        x: f32,
        y: f32,
    ) -> Option<Vec<String>> {
        if !self.log_active() {
            return None;
        }
        let (LogTarget::Row(row)
        | LogTarget::Dot(row)
        | LogTarget::Avatar(row)
        | LogTarget::RefBadge(row, _)
        | LogTarget::RefsMore(row)) = winc_layout::hit(&self.hits.log, x, y)?
        else {
            return None;
        };
        let view = self.log_view()?;
        let rows = view.selected_rows();
        if rows.len() < 2 || !rows.contains(&row) || !view.same_repository(&rows) {
            return None;
        }
        let oids = rows.iter().map(|&i| view.commits[i].oid.clone()).collect();
        self.set_focus(self.log_focus());
        Some(oids)
    }

    /// 选中的提交 `oids` 能否改写（压缩或批量删除）：没有别的 Git 操作在进行，日志与提交视图是
    /// 同一个仓库，而且都在当前分支上（支持 `Shift` 连续多选和 `⌘` 间隔多选）。
    pub(in crate::app) fn log_commits_rewritable(&self, oids: &[String]) -> bool {
        let Some(view) = self.log_view() else {
            return false;
        };
        let actions = self.log_commit_actions(oids.first().map_or("", String::as_str), true);
        let same = self.active_log_root() == self.git.root.as_deref();
        let on_head = oids
            .iter()
            .all(|oid| view.commit_row(oid).is_some() && view.on_head(oid) != Some(false));
        actions.enabled && same && on_head
    }

    /// 选中的提交 `oids` 能否一起拣选到当前分支：没有别的 Git 操作在进行，日志与提交视图是同一个
    /// 仓库，都不在当前分支上，也都不是合并提交（合并提交要指定按哪个父提交算，须单个拣选）。
    pub(in crate::app) fn log_commits_pickable(&self, oids: &[String]) -> bool {
        let Some(view) = self.log_view() else {
            return false;
        };
        let actions = self.log_commit_actions(oids.first().map_or("", String::as_str), true);
        let same = self.active_log_root() == self.git.root.as_deref();
        let plain = oids.iter().all(|oid| {
            let commit = view.commit_row(oid).map(|row| &view.commits[row]);
            commit.is_some_and(|c| c.parents.len() < 2) && view.on_head(oid) != Some(true)
        });
        actions.enabled && same && plain
    }

    /// 把选中的提交 `oids` 一起拣选到当前分支，按从旧到新的顺序应用；冲突时沿用单个提交拣选的
    /// 继续、中止、跳过。
    pub(in crate::app) fn cherry_pick_commits(&mut self, oids: Vec<String>) {
        let Some(view) = self.log_view() else { return };
        let Some(mut picked) = oids
            .into_iter()
            .map(|oid| Some((view.commit_row(&oid)?, oid)))
            .collect::<Option<Vec<_>>>()
        else {
            return;
        };
        // 日志里新的提交在前：行号大的更旧，先应用。
        picked.sort_by_key(|a| std::cmp::Reverse(a.0));
        let oids: Vec<String> = picked.into_iter().map(|(_, oid)| oid).collect();
        if oids.is_empty() {
            return;
        }
        self.follow_log_root();
        let what = t!("git-op-cherry-pick-commits", count = oids.len());
        self.git_operate(what, move |git, root| {
            let mut args = vec!["cherry-pick", "--end-of-options"];
            args.extend(oids.iter().map(String::as_str));
            git.operate(root, &args)
        });
    }

    /// 提交号是 `oid` 的提交：`in_log` 时在显示着的日志里找，否则在提交视图的提交历史里找。
    pub(in crate::app) fn log_commit(&self, oid: &str, in_log: bool) -> Option<Commit> {
        if !in_log {
            return self.history_commit(oid).map(|(commit, _)| commit);
        }
        let view = self.log_view()?;
        view.commits.get(view.commit_row(oid)?).cloned()
    }

    /// 当前分支名；分离的 `HEAD` 时是「HEAD」。
    pub(crate) fn current_branch_label(&self) -> String {
        self.git
            .branches
            .iter()
            .find(|b| b.current)
            .map_or_else(|| "HEAD".to_owned(), |b| b.name.clone())
    }

    /// 签出提交 `oid` 时签出的本地分支（菜单里写「签出「dev」」用）；`in_log` 见
    /// [`Self::log_commit`]。
    pub(in crate::app) fn log_checkout_branch(&self, oid: &str, in_log: bool) -> Option<String> {
        local_branch(&self.log_commit(oid, in_log)?)
    }

    /// 日志（`in_log`）或提交历史里提交 `oid` 的菜单里哪些操作可用。
    ///
    /// 另一个 Git 操作还在运行，或者正停在合并、变基中间时，会修改仓库的操作都不可用；撤销、推送、
    /// 修正和压缩只在日志与提交视图是同一个仓库时可用。提交历史属于提交视图所在的仓库，其中只有
    /// 尚未拉取的提交不在当前分支上。
    pub(in crate::app) fn log_commit_actions(&self, oid: &str, in_log: bool) -> CommitActions {
        let status = self.git.status.as_ref();
        let busy =
            self.git.branch.running.is_some() || status.is_some_and(|s| s.operation.is_some());
        let same = !in_log || self.active_log_root() == self.git.root.as_deref();
        let on_branch = self.git.branches.iter().any(|b| b.current && !b.remote);
        let view = (self.log_view()).filter(|_| in_log);
        let commit = view.and_then(|v| v.commits.get(v.commit_row(oid)?));
        let on_head = match view {
            Some(view) => view.on_head(oid),
            None => (self.history_commit(oid)).map(|(_, side)| side != Side::Incoming),
        };
        CommitActions {
            enabled: !busy,
            undo: same && self.commit_undoable().is_some_and(|l| l.oid == oid),
            push: same && on_branch && !self.git.remotes.is_empty(),
            on_head,
            child: view
                .zip(commit)
                .is_some_and(|(v, c)| !self.log_child_oids(v, c).is_empty()),
            parent: commit.is_some_and(|c| !c.parents.is_empty()),
            changes: same && status.is_some_and(|s| !s.entries.is_empty()),
            in_log,
            // 网页按提交视图所在仓库的远程拼出：日志属于别的仓库时没有。
            web: same && self.web_repo(None).is_some(),
        }
    }

    /// 编辑日志里选中的提交的说明（快捷键）；不能编辑时说明原因。
    pub(in crate::app) fn reword_selected_commit(&mut self) {
        let view = self.log_view();
        let Some(oid) = view.and_then(|v| v.selected_oid()).map(str::to_owned) else {
            return;
        };
        let actions = self.log_commit_actions(&oid, true);
        if actions.on_head == Some(false) {
            self.notify(NoticeKind::Warning, t!("git-rebase-not-on-branch"));
        } else if actions.enabled {
            self.run_log_commit_command(MenuCommand::LogReword, &oid, true);
        }
    }

    /// 日志（`in_log`）或提交历史里提交 `oid` 的右键菜单选了 `command`。
    ///
    /// 会改仓库的事走分支操作同一套：后台运行、同一时刻只做一件、状态栏说结论、失败右上角说
    /// 原因；做完仓库状态一刷新，日志和提交历史自己重取。
    pub(in crate::app) fn run_log_commit_command(
        &mut self,
        command: MenuCommand,
        oid: &str,
        in_log: bool,
    ) {
        let Some(commit) = self.log_commit(oid, in_log) else {
            return;
        };
        let reads = matches!(
            command,
            MenuCommand::LogCopyOid
                | MenuCommand::LogCopyShortOid
                | MenuCommand::LogCopyMessage
                | MenuCommand::LogCopyPatch
                | MenuCommand::LogOpenInBrowser
                | MenuCommand::LogCopyWebLink
                | MenuCommand::LogGoTo
                | MenuCommand::LogGoToChild
                | MenuCommand::LogGoToParent
                | MenuCommand::LogCompareWorktree
                | MenuCommand::LogCompareRevision
                | MenuCommand::LogShowRefs
        );
        if !reads && in_log {
            self.follow_log_root();
        }
        let oid = oid.to_owned();
        let tag = short(&oid).to_owned();
        // 合并提交拣选、撤销时按第一个父提交算（`-m 1`）。
        let merge = commit.parents.len() > 1;
        match command {
            MenuCommand::LogCheckout => match local_branch(&commit) {
                Some(branch) => self.git_operate(
                    t!("git-op-checkout", name = branch.as_str()),
                    move |git, root| git.operate(root, &["switch", "--end-of-options", &branch]),
                ),
                None => self.confirm_log(LogConfirmed::Detach(oid)),
            },
            // 从完整的提交号建：仓库大了，前 7 位可能认不出是哪个提交。
            MenuCommand::LogNewBranch => self.open_branch_dialog(None, Some(oid)),
            MenuCommand::LogNewWorktree => self.new_worktree_at(oid, local_branch(&commit)),
            MenuCommand::LogNewTag => self.open_tag_dialog(oid),
            MenuCommand::LogInteractiveRebase => self.start_interactive_rebase(oid),
            MenuCommand::LogReword => self.start_reword(oid),
            MenuCommand::LogFixup => self.start_commit_into(oid, false),
            MenuCommand::LogSquashInto => self.start_commit_into(oid, true),
            MenuCommand::LogDropCommit => self.start_drop_commit(oid),
            MenuCommand::LogPushUpTo => self.start_push_up_to(oid),
            MenuCommand::LogUndoCommit => {
                if let Some(last) = self.commit_undoable().filter(|l| l.oid == oid).cloned() {
                    self.confirm_undo_commit(&last);
                }
            }
            MenuCommand::LogTag(op, i) => {
                let tag = commit.refs.iter().filter_map(tag_name).nth(i);
                if let Some(name) = tag {
                    self.run_tag_op(op, name.to_owned());
                }
            }
            MenuCommand::LogCherryPick => {
                self.confirm_log(LogConfirmed::CherryPick { oid, merge });
            }
            MenuCommand::LogRevert => self.git_operate(
                t!("git-op-revert", commit = tag.as_str()),
                move |git, root| {
                    let mut args = vec!["revert", "--no-edit"];
                    if merge {
                        args.extend(["-m", "1"]);
                    }
                    args.extend(["--end-of-options", &oid]);
                    git.operate(root, &args)
                },
            ),
            MenuCommand::LogResetSoft | MenuCommand::LogResetMixed => {
                let mode = if command == MenuCommand::LogResetSoft {
                    "--soft"
                } else {
                    "--mixed"
                };
                let branch = self.current_branch_label();
                self.git_operate(
                    t!("git-op-reset", branch = branch, commit = tag.as_str()),
                    // 提交号在 `--` 之前、不会被当成选项（完整的十六进制提交号不以 `-` 开头）；
                    // 较旧的 git 2.39 的 `reset` 不支持 `--end-of-options`。
                    move |git, root| git.operate(root, &["reset", mode, &oid, "--"]),
                );
            }
            MenuCommand::LogResetHard => self.confirm_log(LogConfirmed::ResetHard(oid)),
            MenuCommand::LogCopyOid => {
                self.flash(t!("git-log-copied-oid", commit = tag.as_str()));
                self.set_clipboard(oid, false);
            }
            MenuCommand::LogCopyShortOid => {
                self.flash(t!("git-log-copied-short-oid", commit = tag.as_str()));
                self.set_clipboard(tag, false);
            }
            MenuCommand::LogOpenInBrowser | MenuCommand::LogCopyWebLink => {
                if let Some(repo) = self.web_repo(None) {
                    let copy = command == MenuCommand::LogCopyWebLink;
                    self.open_web_link(repo.commit(&oid), copy);
                }
            }
            MenuCommand::LogGoTo => self.open_go_to_revision(),
            MenuCommand::LogGoToChild | MenuCommand::LogGoToParent => {
                let row = (self.log_view()).and_then(|v| v.commit_row(&oid));
                if let Some(row) = row {
                    self.select_log_row(row);
                    self.go_to_log_relative(command == MenuCommand::LogGoToParent);
                }
            }
            MenuCommand::LogCompareWorktree => self.compare_log_with_worktree(oid),
            MenuCommand::LogCompareRevision => self.open_compare_revision(oid),
            MenuCommand::LogShowRefs => self.open_log_refs_popover_for_oid(&oid),
            MenuCommand::LogCopyPatch => {
                let root = match in_log {
                    true => self.active_log_root().map(Path::to_path_buf),
                    false => self.git.root.clone(),
                };
                if let Some(root) = root {
                    self.copy_log_patch(root, oid);
                }
            }
            MenuCommand::LogShowInLog => self.git_show_log_at(&oid),
            // 提交历史中没有读取过完整的说明：在后台读取后复制。
            MenuCommand::LogCopyMessage if !in_log => self.copy_history_message(oid),
            MenuCommand::LogCopyMessage => {
                let message = self
                    .log_doc()
                    .and_then(|d| d.log.as_deref()?.details.clone())
                    .filter(|d| d.matches(&commit))
                    .and_then(|d| d.message)
                    .unwrap_or(commit.subject);
                self.flash(t!("git-log-copied-message"));
                self.set_clipboard(message, false);
            }
            _ => {}
        }
        self.request_redraw();
    }

    /// 先请用户确认（[`App::show_confirm`]），确认后执行 `op`；没有窗口时（测试中）直接执行。
    pub(in crate::app) fn confirm_log(&mut self, op: LogConfirmed) {
        let branch = self.current_branch_label();
        let (message, detail, action) = match &op {
            LogConfirmed::Detach(oid) => (
                t!("git-log-detach-confirm", commit = short(oid)),
                t!("git-log-detach-confirm-detail").to_owned(),
                t!("git-log-detach-confirm-button"),
            ),
            LogConfirmed::CherryPick { oid, .. } => (
                t!(
                    "git-log-cherry-pick-confirm",
                    commit = short(oid),
                    branch = branch.as_str()
                ),
                t!(
                    "git-log-cherry-pick-confirm-detail",
                    branch = branch.as_str()
                ),
                t!("git-log-cherry-pick-confirm-button"),
            ),
            LogConfirmed::CheckoutTag(name) => (
                t!("git-tag-checkout-confirm", name = name.as_str()),
                t!("git-log-detach-confirm-detail").to_owned(),
                t!("git-log-detach-confirm-button"),
            ),
            LogConfirmed::ResetHard(oid) => {
                let (b, c) = (branch.as_str(), short(oid));
                (
                    t!("git-log-reset-hard-confirm", branch = b, commit = c),
                    t!("git-log-reset-hard-confirm-detail", branch = b),
                    t!("git-log-reset-hard-confirm-button"),
                )
            }
            LogConfirmed::DeleteTag(name, target) => {
                let name = name.as_str();
                match target {
                    TagTarget::Local => (
                        t!("git-tag-delete-confirm", name = name),
                        t!("git-tag-delete-confirm-detail").to_owned(),
                        t!("git-tag-delete-confirm-button"),
                    ),
                    TagTarget::Remote => (
                        t!("git-tag-delete-remote-confirm", name = name),
                        t!("git-tag-delete-remote-confirm-detail").to_owned(),
                        t!("git-tag-delete-confirm-button"),
                    ),
                }
            }
            LogConfirmed::RemoveRemote(name) => (
                t!("git-remote-remove-confirm", name = name.as_str()),
                t!("git-remote-remove-confirm-detail").to_owned(),
                t!("git-remote-remove-confirm-button"),
            ),
            LogConfirmed::DropCommit(plan, oids) => super::super::rewrite::drop_prompt(plan, oids),
            // 删除储藏、分支的确认在分支菜单中进行，不经过这里。
            LogConfirmed::DropStash(_)
            | LogConfirmed::DropStashes(_)
            | LogConfirmed::DeleteBranch(..)
            | LogConfirmed::DeleteRemoteBranch(..) => {
                return self.run_log_confirmed(op);
            }
        };
        if self.window.handle.is_some() {
            let Some(root) = self.git.root.clone() else {
                return;
            };
            self.show_confirm(&message, &detail, action, move |ok| {
                ok.then(|| UserEvent::GitLogConfirmed(root.clone(), op.clone()))
            });
            return;
        }
        self.run_log_confirmed(op);
    }

    /// 确认框上确认了 `op`。
    pub(in crate::app) fn run_log_confirmed(&mut self, op: LogConfirmed) {
        match op {
            LogConfirmed::CheckoutTag(name) => {
                // 写全引用：标签与分支同名时不会签出成分支。
                let target = format!("refs/tags/{name}");
                self.git_operate(
                    t!("git-op-checkout", name = name.as_str()),
                    move |git, root| {
                        git.operate(root, &["switch", "--detach", "--end-of-options", &target])
                    },
                );
            }
            LogConfirmed::Detach(oid) => {
                let tag = short(&oid).to_owned();
                self.git_operate(
                    t!("git-op-checkout-commit", commit = tag.as_str()),
                    move |git, root| {
                        git.operate(root, &["switch", "--detach", "--end-of-options", &oid])
                    },
                );
            }
            LogConfirmed::CherryPick { oid, merge } => {
                let tag = short(&oid).to_owned();
                self.git_operate(
                    t!("git-op-cherry-pick", commit = tag.as_str()),
                    move |git, root| {
                        let mut args = vec!["cherry-pick"];
                        if merge {
                            args.extend(["-m", "1"]);
                        }
                        args.extend(["--end-of-options", &oid]);
                        git.operate(root, &args)
                    },
                );
            }
            LogConfirmed::ResetHard(oid) => {
                let (tag, branch) = (short(&oid).to_owned(), self.current_branch_label());
                self.git_operate(
                    t!("git-op-reset-hard", branch = branch, commit = tag.as_str()),
                    move |git, root| {
                        // 提交号同样放在 `--` 之前，理由见软重置、混合重置的注释。
                        git.operate(root, &["reset", "--hard", &oid, "--"])
                    },
                );
            }
            LogConfirmed::DropStash(stash) => {
                self.git_operate(
                    t!("git-op-stash-drop", name = stash.name.as_str()),
                    move |git, root| git.stash(root, "drop", &stash.oid),
                );
            }
            LogConfirmed::DropStashes(oids) => {
                self.git_operate(t!("git-op-stash-drop-all").into(), move |git, root| {
                    git.drop_stashes(root, &oids)
                });
            }
            LogConfirmed::DeleteBranch(name, force, also_remote) => {
                self.run_delete_branch(name, force, also_remote)
            }
            LogConfirmed::DeleteRemoteBranch(name, local) => {
                self.run_delete_remote_branch(name, local)
            }
            LogConfirmed::DeleteTag(name, target) => self.delete_tag(name, target),
            LogConfirmed::RemoveRemote(name) => self.remove_remote(name),
            LogConfirmed::DropCommit(plan, oids) => self.drop_commit(*plan, oids),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 恢复会覆盖磁盘上未提交的内容时都要确认，状态未知时同样如此。
    #[test]
    fn restoring_asks_before_overwriting_uncommitted_content() {
        let mut app = App::for_test(
            winc_editor::Editor::default(),
            winc_config::Config::default(),
        );
        let root = PathBuf::from("/ws");
        let entry = |name: &str, unstaged| Entry {
            path: root.join(name),
            from: None,
            staged: None,
            unstaged: Some(unstaged),
            is_dir: false,
            is_submodule: false,
        };
        app.git.root = Some(root.clone());
        assert!(app.restore_overwrites(&root, &root.join("clean")));
        app.git.status = Some(winc_editor::git::Status {
            entries: vec![
                entry("modified", Change::Modified),
                entry("folder/notes", Change::Modified),
                entry("untracked", Change::Untracked),
                entry("deleted", Change::Deleted),
            ],
            ignored: vec![root.join("ignored")],
            ..Default::default()
        });
        for name in ["modified", "folder", "untracked/file", "ignored/file"] {
            assert!(app.restore_overwrites(&root, &root.join(name)), "{name}");
        }
        for name in ["clean", "deleted"] {
            assert!(!app.restore_overwrites(&root, &root.join(name)), "{name}");
        }
    }
}
