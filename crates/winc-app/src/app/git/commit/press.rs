//! 提交视图中的鼠标按下：按命中的目标分发到勾选、展开、按钮和菜单。

use super::*;

impl App {
    /// 点击提交视图里的 `target`。
    pub(in crate::app) fn press_commit(&mut self, target: CommitTarget) {
        // 按下标找文件的目标，状态在绘制以后变过就不处理：下标可能已经指向别的文件。
        let indexed = matches!(
            target,
            CommitTarget::Check(_)
                | CommitTarget::File(_)
                | CommitTarget::OpenFile(_)
                | CommitTarget::RevertFile(_)
                | CommitTarget::StageFile(..)
                | CommitTarget::Dir(_)
                | CommitTarget::DirCheck(_)
                | CommitTarget::DirStage(..)
                | CommitTarget::DirRevert(_)
                | CommitTarget::StashDropAll
                | CommitTarget::Stash(_)
                | CommitTarget::StashFile(_)
                | CommitTarget::StashApply(_)
                | CommitTarget::StashMenu(_)
                | CommitTarget::History(HistoryTarget::Commit(_))
        );
        let history = matches!(target, CommitTarget::History(_));
        let stale = self.git.commit.hits_generation != self.git.generation
            || (history && !self.git.commit.history.hits_current());
        if indexed && stale {
            self.request_redraw();
            return;
        }
        match target {
            CommitTarget::History(target) => self.press_history(target),
            CommitTarget::Stashes
            | CommitTarget::StashDropAll
            | CommitTarget::Stash(_)
            | CommitTarget::StashFile(_)
            | CommitTarget::StashApply(_)
            | CommitTarget::StashMenu(_)
            | CommitTarget::StashMore => self.press_commit_stash(target),
            CommitTarget::Worktrees
            | CommitTarget::WorktreeNew
            | CommitTarget::WorktreeRow(_)
            | CommitTarget::WorktreeMenu(_)
            | CommitTarget::WorktreeMore => self.press_commit_worktree(target),
            CommitTarget::Group(_)
            | CommitTarget::GroupCheck(_)
            | CommitTarget::GroupRevert(_)
            | CommitTarget::Dir(_)
            | CommitTarget::DirCheck(_)
            | CommitTarget::Check(_)
            | CommitTarget::File(_)
            | CommitTarget::Sticky(..)
            | CommitTarget::OpenFile(_)
            | CommitTarget::RevertFile(_)
            | CommitTarget::StageFile(..)
            | CommitTarget::GroupStage(_)
            | CommitTarget::DirStage(..)
            | CommitTarget::DirRevert(_) => self.press_commit_row(target),
            CommitTarget::OtherRepository(_)
            | CommitTarget::OtherFile(..)
            | CommitTarget::OtherStagedFile(..) => self.press_other(target),
            CommitTarget::OtherGroup(repo, group) => {
                self.toggle_other_fold(Some(repo), Some(group))
            }
            CommitTarget::OtherDir(row) => self.toggle_other_dir(row),
            CommitTarget::OtherFold(repo) => self.toggle_other_fold(Some(repo), None),
            CommitTarget::CurrentFold => self.toggle_other_fold(None, None),
            CommitTarget::CurrentRepository => self.set_focus(Focus::CommitList),
            CommitTarget::QuietRepositories => self.toggle_quiet_repositories(),
            CommitTarget::CurrentCheck => {
                let entries = self.git.status.iter().flat_map(|s| &s.entries);
                let paths: Vec<PathBuf> = entries.map(|e| e.path.clone()).collect();
                let all =
                    self.git.status.as_ref().is_some_and(|s| {
                        self.git.commit.picked_entries(s).count() == s.entries.len()
                    });
                self.set_commit_checked(&paths, !all);
            }
            CommitTarget::OtherStage(..) | CommitTarget::OtherGroupStage(..) => {
                self.press_other_stage(target);
            }
            CommitTarget::OtherOpen(..)
            | CommitTarget::OtherRevert(..)
            | CommitTarget::OtherGroupRevert(..)
            | CommitTarget::OtherDirRevert(_)
            | CommitTarget::OtherDirStage(..) => self.press_other_action(target),
            CommitTarget::OtherBranch(repo) => {
                self.press_other(CommitTarget::OtherRepository(repo));
                self.paint_then(|app| app.open_branch_picker(GitAnchor::Branch));
            }
            CommitTarget::OtherGroupCheck(_)
            | CommitTarget::OtherGroupFiles(..)
            | CommitTarget::OtherCheck(..) => {
                self.press_other_check(target);
            }
            _ => self.press_commit_button(target),
        }
    }

    /// 处理提交视图中按钮类的目标：工具按钮、位置与分支、同步、提交和上一次提交。
    fn press_commit_button(&mut self, target: CommitTarget) {
        match target {
            CommitTarget::TabCommit => self.git.commit.tab = CommitTab::Commit,
            CommitTarget::TabStash => {
                self.git.commit.tab = CommitTab::Stash;
                self.git.commit.stashes.open = true;
            }
            CommitTarget::Log => self.git_toggle_log(),
            CommitTarget::Refresh => {
                self.git.commit.refreshed = Some(Instant::now());
                self.git_refresh();
            }
            CommitTarget::CollapseAll => self.set_all_commit_collapsed(true),
            CommitTarget::More => {
                let tools = self.commit_parts().tools;
                let more = tools.iter().find(|(_, t)| *t == CommitTarget::More);
                let rect = more.map_or(Rect::default(), |(rect, _)| *rect);
                self.open_button_menu(
                    MenuButton::CommitMore,
                    MenuTarget::CommitMore,
                    menu_below(rect),
                );
            }
            CommitTarget::Location => self.open_places(true),
            CommitTarget::Branch | CommitTarget::CurrentBranch => {
                self.open_branch_picker(GitAnchor::Branch);
            }
            CommitTarget::Sync => self.git_sync(),
            // 按住 ⌥ 时按钮写的是「提交并推送」（见 `App::commit_pushes`）。
            CommitTarget::Commit if self.commit_pushes() => self.confirm_commit_and_push(),
            CommitTarget::Commit => self.git_commit(),
            CommitTarget::Amend if self.git.commit.into.is_some() => self.cancel_commit_into(),
            CommitTarget::Amend => self.toggle_amend(),
            CommitTarget::NextStep => self.git_sync(),
            CommitTarget::InitRepository => self.git_init(),
            CommitTarget::CloneRepository => self.open_clone_dialog(),
            CommitTarget::Abort => self.confirm_abort(),
            CommitTarget::Undo => {
                if let Some(last) = self.commit_undoable().cloned() {
                    self.confirm_undo_commit(&last);
                }
            }
            CommitTarget::LastCommit => {
                let Some((_, _, button)) = self.commit_parts().undo else {
                    return;
                };
                self.open_button_menu(
                    MenuButton::LastCommit,
                    MenuTarget::LastCommit,
                    menu_below(button),
                );
            }
            CommitTarget::CommitPush => self.confirm_commit_and_push(),
            CommitTarget::Generate => self.generate_commit_message(),
            CommitTarget::CommitMenu => {
                // 菜单挂在「⌄」那一段下方，右端与按钮右端对齐、向左展开，不从整个按钮的左端弹出，
                // 避免菜单看起来与「⌄」无关。
                let rect = self.commit_parts().commit_menu;
                let (_, y) = menu_below(rect);
                self.open_button_menu(
                    MenuButton::CommitButton,
                    MenuTarget::CommitButton,
                    (rect.right(), y),
                );
            }
            // 其余目标由 [`Self::press_commit`] 交给别的函数。
            _ => {}
        }
        self.request_redraw();
    }

    /// 处理文件列表中的目标：分组、目录、文件行及其勾选、打开和回滚。
    fn press_commit_row(&mut self, target: CommitTarget) {
        match target {
            CommitTarget::Group(group) => {
                let rows = self.commit_rows();
                if let Some(row) = rows.iter().position(|r| *r == CommitRow::Group(group)) {
                    self.toggle_commit_row(row);
                }
            }
            CommitTarget::GroupCheck(group) => {
                let Some(status) = self.git.status.as_ref() else {
                    return;
                };
                let root = self.git.root.as_deref();
                let on = self.git.commit.group_state_in(root, status, group) != Some(true);
                let held = status
                    .entries
                    .iter()
                    .filter(|e| self.git.commit.group_holds(root, group, e));
                let paths: Vec<PathBuf> = held.map(|e| e.path.clone()).collect();
                self.set_commit_checked(&paths, on);
            }
            CommitTarget::GroupRevert(group) => self.ask_rollback(group),
            // ⌘ 单击目录把它下面的文件加入或移出选区，⇧ 单击选到它：只改选区，不收起展开。
            CommitTarget::Dir(row) if self.command_held() => {
                self.set_focus(Focus::CommitList);
                self.toggle_commit_dir_selected(row);
            }
            CommitTarget::Dir(row) if self.pointer.modifiers.shift_key() => {
                self.set_focus(Focus::CommitList);
                self.select_commit_rows(row);
            }
            // `⌥` 单击目录：递归收起或展开。
            CommitTarget::Dir(row) if self.pointer.modifiers.alt_key() => {
                self.toggle_commit_dir_recursively(row);
            }
            CommitTarget::Dir(row) => self.toggle_commit_row(row),
            CommitTarget::DirCheck(row) => {
                let rows = self.commit_rows();
                let (Some(CommitRow::Dir { group, dir, .. }), Some(status)) =
                    (rows.get(row), self.git.status.as_ref())
                else {
                    return;
                };
                let members = rows.dir(*group, dir);
                let on = self.git.commit.members_state(status, members) != Some(true);
                let paths: Vec<PathBuf> = (members.iter())
                    .map(|&i| status.entries[i].path.clone())
                    .collect();
                self.set_commit_checked(&paths, on);
            }
            CommitTarget::Check(i) => self.toggle_commit_check(i),
            CommitTarget::File(i) => {
                let Some(entry) = self.commit_entry(i) else {
                    return;
                };
                let (path, conflicted) = (entry.path.clone(), entry.conflicted());
                self.set_focus(Focus::CommitList);
                let (x, y) = self.pointer.mouse;
                let row = self.commit_file_row_at(y, i);
                // ⌘ 单击加选或取消，⇧ 单击选到这一行：只改选区，不换预览。
                if self.command_held() {
                    self.toggle_commit_selected(path, row);
                    self.request_redraw();
                    return;
                }
                if self.pointer.modifiers.shift_key() {
                    if let Some(row) = row {
                        self.select_commit_rows(row);
                    } else {
                        self.select_commit_range(&path);
                    }
                    self.request_redraw();
                    return;
                }
                // 双击打开文件本身，单击选中并预览差异。同一个文件在两组各有一行时，记下点的是
                // 哪一行：预览按它所在的组比较，之后用键盘也从这一行移动。
                let preview = conflicted && self.config.git_combined_diff != Some(true);
                if self.click_count(x, y) >= 2 && self.may_be_file(&path) {
                    if preview {
                        self.cancel_conflict_preview(&path);
                    }
                    self.open_path(&path);
                    self.set_focus(Focus::Editor);
                } else {
                    // 勾选式且存在自定义变更列表时，按住拖动可将文件移至其他列表；
                    // 按在多选中的某一行上时暂缓缩窄选区，松开未拖动再按单击选中。
                    let deferred = !conflicted && self.begin_commit_drag(i, row);
                    if !deferred {
                        self.set_commit_cursor(&path, row);
                        if preview {
                            self.remember_conflict_preview(path.clone());
                        }
                        self.select_commit_file(path);
                    }
                }
            }
            CommitTarget::Sticky(row, level) => {
                // 先滚到那一行正好停在固定的位置，画面不动；再当作点击了那一行。
                self.git.commit.scroll =
                    (row as f32 * COMMIT_ROW - level as f32 * COMMIT_ROW).max(0.0);
                let target = match self.commit_rows().get(row) {
                    Some(CommitRow::Group(group)) => CommitTarget::Group(*group),
                    Some(CommitRow::Dir { .. }) => CommitTarget::Dir(row),
                    _ => return,
                };
                return self.press_commit(target);
            }
            CommitTarget::OpenFile(i) => {
                let Some(path) = self.commit_entry(i).map(|e| e.path.clone()) else {
                    return;
                };
                if self.may_be_file(&path) {
                    self.open_path(&path);
                    self.set_focus(Focus::Editor);
                } else {
                    self.flash(t!("git-commit-open-deleted"));
                }
            }
            CommitTarget::RevertFile(i) => {
                if let Some(path) = self.commit_entry(i).map(|e| e.path.clone()) {
                    self.confirm_commit_rollback(vec![path]);
                }
            }
            CommitTarget::StageFile(i, on) => {
                if let Some(path) = self.commit_entry(i).map(|e| e.path.clone()) {
                    self.stage_paths(&[path], on);
                }
            }
            CommitTarget::DirRevert(row) => {
                let paths = self.commit_dir_files(row);
                if !paths.is_empty() {
                    self.confirm_commit_rollback(paths);
                }
            }
            CommitTarget::DirStage(row, on) => {
                let rows = self.commit_rows();
                let (Some(CommitRow::Dir { group, dir, .. }), Some(status)) =
                    (rows.get(row), self.git.status.as_ref())
                else {
                    return;
                };
                let members = rows.dir(*group, dir).iter();
                let paths: Vec<PathBuf> = (members.filter_map(|&m| status.entries.get(m)))
                    .map(|e| e.path.clone())
                    .collect();
                self.stage_paths(&paths, on);
            }
            CommitTarget::GroupStage(group) => {
                let Some(status) = self.git.status.as_ref() else {
                    return;
                };
                let held = status.entries.iter().filter(|e| group.holds(e, true));
                let paths: Vec<PathBuf> = held.map(|e| e.path.clone()).collect();
                self.stage_paths(&paths, group != CommitGroup::Staged);
            }
            // 其余目标由 [`Self::press_commit`] 交给别的函数。
            _ => {}
        }
        self.request_redraw();
    }

    /// 处理贮藏列表中的目标：展开、查看、应用、批量删除和菜单。
    fn press_commit_stash(&mut self, target: CommitTarget) {
        match target {
            CommitTarget::Stashes => self.toggle_stashes(),
            CommitTarget::StashDropAll => self.confirm_drop_all_stashes(),
            CommitTarget::Stash(i) => self.show_stash(i),
            CommitTarget::StashFile(at) => self.open_peek_file(at),
            CommitTarget::StashApply(i) => {
                if let Some(stash) = self.git.stashes.get(i).cloned() {
                    self.run_stash_op(super::super::branch::StashOp::Apply, stash);
                }
            }
            CommitTarget::StashMenu(i) => {
                let Some(&(rect, _)) =
                    (self.hits.commit.iter()).find(|(_, t)| *t == CommitTarget::StashMenu(i))
                else {
                    return;
                };
                self.open_context_menu(MenuTarget::StashRow(i), menu_below(rect));
            }
            CommitTarget::StashMore => {
                let Some(&(rect, _)) =
                    (self.hits.commit.iter()).find(|(_, t)| *t == CommitTarget::StashMore)
                else {
                    return;
                };
                self.open_context_menu(MenuTarget::StashList, (rect.x + 8.0, rect.bottom()));
            }
            // 其余目标由 [`Self::press_commit`] 交给别的函数。
            _ => {}
        }
        self.request_redraw();
    }
}
