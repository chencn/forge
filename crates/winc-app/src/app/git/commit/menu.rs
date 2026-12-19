//! 提交视图的菜单：「提交」按钮旁的菜单、「⋯」菜单和文件行的菜单，以及各项对应的命令。

use super::*;
use crate::app::PickerPart;
use crate::keymap::Action;

impl App {
    /// 提交视图标题行「⋯」的菜单，自上而下：进行中的操作的继续、跳过和中止；拉取、推送、获取；储藏
    /// 更改、远程仓库（见 [`branch_menu`]），提交、更改、分支、标签、工作树、仓库几个子菜单（更改一
    /// 项的内容随视图不同）；以树形显示（排成树时打勾）、显示暂存区、显示全部仓库（有多个仓库时
    /// 才有）、全部展开、全部折叠（已经是那样的灰显）；显示 Git 日志、显示 Git 输出。
    pub(in crate::app) fn commit_more_menu(
        &self,
    ) -> Vec<crate::app::input::context_menu::MenuEntry> {
        use crate::app::input::context_menu::MenuEntry;
        // 没有文件的组不显示，不算在内（存在自定义变更列表时默认列表和自定义列表始终显示）。
        let root = self.git.root.as_deref();
        let shown = || {
            let status = self.git.status.as_ref();
            let has_custom = !self.git.commit.staging()
                && root.is_some_and(|r| self.git.commit.has_custom_changelists(r));
            self.git
                .commit
                .groups_for(root)
                .into_iter()
                .filter(move |&group| {
                    (has_custom && matches!(group, CommitGroup::Changes | CommitGroup::Custom(_)))
                        || status.is_some_and(|s| {
                            s.entries
                                .iter()
                                .any(|e| self.git.commit.group_holds(root, group, e))
                        })
                })
        };
        let others_collapsed = !self.commit_shows_others()
            || self
                .git
                .repositories
                .iter()
                .all(|repo| self.git.commit.other_folds.contains(&(repo.clone(), None)));
        let all_collapsed =
            shown().all(|group| self.git.commit.group_collapsed(group)) && others_collapsed;
        let all_expanded = shown().all(|group| !self.git.commit.group_collapsed(group))
            && self
                .git
                .commit
                .collapsed_dirs
                .values()
                .all(HashSet::is_empty)
            && self.git.commit.other_folds.is_empty()
            && self.git.commit.other_collapsed_dirs.is_empty();
        let busy = self.git.branch.running.is_some();
        let mut entries = branch_menu(
            &self.git.remote_list,
            self.git.status.as_ref().and_then(|s| s.operation),
            busy,
        );
        // 与远程交换提交的各项排在最前（进行中的操作之后）：不用先展开分支选择面板。
        let sync = [
            MenuCommand::GitPull,
            MenuCommand::GitPush,
            MenuCommand::GitFetch,
        ];
        let at = (entries.iter())
            .position(|entry| *entry == MenuEntry::Item(MenuCommand::GitStash, !busy))
            .unwrap_or(0);
        let enabled = |command| match command {
            MenuCommand::GitPull => self.picker_action_enabled(PickerPart::Pull),
            MenuCommand::GitPush => self.picker_action_enabled(PickerPart::Push),
            _ => self.picker_action_enabled(PickerPart::Fetch),
        };
        let mut quick: Vec<MenuEntry> = (sync.into_iter())
            .map(|command| MenuEntry::Item(command, enabled(command)))
            .collect();
        // 按住 ⌥ 时拉取换成另一种方式，与分支选择器相同。
        let other = self.picker_action_command_with_alt(PickerPart::Pull);
        quick.insert(
            1,
            MenuEntry::Alternate(other, enabled(MenuCommand::GitPull)),
        );
        quick.push(MenuEntry::Separator);
        // 拉取自…、推送到…单独一组，在分支上、有远程时可用；不插在带说明的三项之间。
        if !self.git.remote_list.is_empty() {
            let transfer = self.picker_action_enabled(PickerPart::Push);
            let item = |action| MenuEntry::Item(MenuCommand::GitAction(action), transfer);
            quick.extend([
                item(Action::GitPullFrom),
                item(Action::GitPushTo),
                MenuEntry::Separator,
            ]);
        }
        entries.splice(at..at, quick);
        // 分支、工作树、仓库各一个子菜单，里面是命令面板中已有的命令。
        let item = |action: Action| MenuEntry::Item(MenuCommand::GitAction(action), true);
        let branches = vec![
            item(Action::GitSwitchBranch),
            item(Action::GitNewBranch),
            item(Action::GitGoToRevision),
        ];
        let mut worktrees = vec![item(Action::GitNewWorktree)];
        if self.git_has_worktrees() {
            worktrees.insert(0, item(Action::GitSwitchWorktree));
        }
        let mut repositories = vec![item(Action::GitAddRepository), item(Action::GitClone)];
        if self.git.repositories.len() >= 2 {
            repositories.insert(0, item(Action::GitSwitchRepository));
        }
        // 提交：提交和提交并推送，修改与撤销上次提交，签署和跳过钩子，两种视图都有。
        let status = self.git.status.as_ref();
        let ready = status.is_some_and(|s| self.commit_blocker(s).is_none());
        let mut commits = vec![MenuEntry::Item(MenuCommand::CommitRun, ready && !busy)];
        // 这里是完整的命令列表：卡片里有并排的推送按钮时也列出「提交并推送」。
        commits.extend(self.commit_menu_items(true));
        let amend = MenuEntry::Item(MenuCommand::CommitAmend, self.commit_amendable());
        if !commits
            .iter()
            .any(|e| matches!(e, MenuEntry::Item(MenuCommand::CommitAmend, _)))
        {
            commits.extend([MenuEntry::Separator, amend]);
        }
        let undo = MenuCommand::CommitUndo;
        commits.push(MenuEntry::Item(undo, self.commit_undoable().is_some()));
        // 更改：暂存视图中是全部暂存、全部取消暂存，变更列表中是全部勾选、全部取消勾选和放弃已勾选
        // 的更改；放弃所有更改两种视图都有。
        let changed = status.is_some_and(|s| !s.entries.is_empty());
        let tracked = status.is_some_and(|s| s.entries.iter().any(|e| !e.untracked()));
        let mut changes = if self.git.commit.staging() {
            vec![item(Action::GitStageAll), item(Action::GitUnstageAll)]
        } else {
            vec![
                MenuEntry::Item(MenuCommand::CommitCheckAll(true), changed),
                MenuEntry::Item(MenuCommand::CommitCheckAll(false), changed),
                MenuEntry::Separator,
                MenuEntry::Item(MenuCommand::CommitChangelistNew, self.git.root.is_some()),
            ]
        };
        changes.push(MenuEntry::Separator);
        if !self.git.commit.staging() {
            let checked = self.checked_rollback_entries().next().is_some();
            let idle = !busy && !self.git.commit.busy;
            changes.push(MenuEntry::Item(
                MenuCommand::CommitDiscardChecked,
                checked && idle,
            ));
        }
        changes.push(MenuEntry::Item(
            MenuCommand::CommitDiscardAll,
            tracked && !busy,
        ));
        let head = status.is_some_and(|s| s.oid.is_some());
        let tags = vec![MenuEntry::Item(MenuCommand::LogNewTag, head && !busy)];
        entries.extend([
            MenuEntry::Submenu(t!("menu-commit-commits").to_owned(), commits),
            MenuEntry::Submenu(t!("menu-commit-changes").to_owned(), changes),
            MenuEntry::Submenu(t!("menu-git-branches").to_owned(), branches),
            MenuEntry::Submenu(t!("menu-git-tags").to_owned(), tags),
            MenuEntry::Submenu(t!("menu-git-worktrees").to_owned(), worktrees),
            MenuEntry::Submenu(t!("menu-git-repositories").to_owned(), repositories),
        ]);
        // 显示与排序：三组单选（列表或树形、变更列表或暂存区、排序方式），下面是只在这种显示下
        // 有用的几项。
        let mut view = vec![
            MenuEntry::Item(MenuCommand::CommitList, true),
            MenuEntry::Item(MenuCommand::CommitTree, true),
            MenuEntry::Separator,
            MenuEntry::Item(MenuCommand::CommitChangeList, true),
            MenuEntry::Item(MenuCommand::CommitStagingArea, true),
            MenuEntry::Separator,
        ];
        let sorts = CommitSort::ALL.map(MenuCommand::CommitSortBy);
        view.extend(sorts.map(|command| MenuEntry::Item(command, true)));
        view.push(MenuEntry::Separator);
        // 打开的目录中有多个仓库时才有：只有一个仓库时没有可以列出的其他仓库。
        if self.git.repositories.len() >= 2 {
            let all = MenuCommand::CommitAllRepositories;
            view.push(MenuEntry::Item(all, true));
        }
        view.extend([
            MenuEntry::Item(MenuCommand::CommitExpandAll, !all_expanded),
            MenuEntry::Item(MenuCommand::CommitCollapseAll, !all_collapsed),
        ]);
        entries.extend([
            MenuEntry::Separator,
            MenuEntry::Submenu(t!("menu-commit-view").to_owned(), view),
            MenuEntry::Separator,
            item(Action::GitShowLog),
            MenuEntry::Item(MenuCommand::GitShowOutput, true),
        ]);
        entries
    }

    /// 「提交 ⌄」拆分按钮右边箭头的菜单：提交并推送（只在卡片里没有并排的「提交并推送…」按钮时
    /// 列出，不重复；合并、变基停着时没有推送这回事，没有要提交的更改时与主按钮一样不能提交，
    /// 都灰显）；随后是签署和本次跳过钩子两个开关。
    pub(in crate::app) fn commit_button_menu(
        &self,
    ) -> Vec<crate::app::input::context_menu::MenuEntry> {
        self.commit_menu_items(self.commit_parts().push.is_none())
    }

    /// 提交按钮菜单的各项；`push` 为假时不列「提交并推送」。
    fn commit_menu_items(&self, push: bool) -> Vec<crate::app::input::context_menu::MenuEntry> {
        use crate::app::input::context_menu::{MenuCommand, MenuEntry};
        let status = self.git.status.as_ref();
        let idle = !self.git.commit.busy && status.is_none_or(|s| s.operation.is_none());
        let clean = status.is_some_and(|s| s.entries.is_empty());
        let mut entries = Vec::new();
        let enabled = idle && (!clean || self.git.commit.amend);
        // 并入历史提交时提交以后要变基，不再推送、同步。
        let pushes = enabled && self.git.commit.into.is_none();
        if push {
            entries.push(MenuEntry::Item(MenuCommand::CommitPush, pushes));
        }
        entries.extend([
            MenuEntry::Item(MenuCommand::CommitSync, pushes),
            MenuEntry::Separator,
        ]);
        entries.extend([
            MenuEntry::Item(MenuCommand::CommitSignOff, true),
            MenuEntry::Item(MenuCommand::CommitNoVerify, idle),
        ]);
        entries.extend(self.compose_menu_entries());
        entries
    }

    /// 当前仓库提交时是否附加签署行（在提交按钮的菜单中打开，按仓库记在状态文件里）。
    pub(in crate::app) fn commit_signs_off(&self) -> bool {
        (self.git.root.as_ref()).is_some_and(|root| self.state.sign_off_repos.contains(root))
    }

    /// 打开或关闭当前仓库提交时的签署行。
    fn toggle_sign_off(&mut self) {
        let Some(root) = self.git.root.clone() else {
            return;
        };
        self.update_state(move |state| {
            let repos = &mut state.sign_off_repos;
            match repos.iter().position(|repo| *repo == root) {
                Some(at) => drop(repos.remove(at)),
                None => repos.push(root),
            }
        });
    }

    /// 「提交 ⌄」的菜单选了 `command`。
    pub(in crate::app) fn run_commit_button_command(&mut self, command: MenuCommand) {
        match command {
            MenuCommand::CommitPush => self.confirm_commit_and_push(),
            MenuCommand::CommitSync => self.confirm_commit_and_sync(),
            MenuCommand::CommitAmend => self.toggle_amend(),
            MenuCommand::CommitSignOff => self.toggle_sign_off(),
            MenuCommand::CommitCheckTodo => self.toggle_check_todo(),
            MenuCommand::CommitReformat => self.toggle_reformat(),
            MenuCommand::CommitFix => self.toggle_commit_fix(),
            MenuCommand::CommitMessage(i) => self.use_commit_message(i),
            MenuCommand::CommitCoAuthor(i) => self.add_co_author(i),
            MenuCommand::CommitNoVerify => self.git.commit.no_verify = !self.git.commit.no_verify,
            _ => {}
        }
        self.request_redraw();
    }

    /// 提交勾上的文件，成功以后继续推送。
    pub(in crate::app) fn git_commit_and_push(&mut self) {
        self.git_commit_then(false);
    }

    /// 提交勾上的文件，成功以后与上游同步（先拉取再推送）。
    pub(in crate::app) fn git_commit_and_sync(&mut self) {
        self.git_commit_then(true);
    }

    /// 提交，成功以后推送（`sync` 时同步）。
    pub(super) fn git_commit_then(&mut self, sync: bool) {
        // 并入历史提交时提交以后要变基，不推送。
        let push = self.git.commit.into.is_none();
        self.git.commit.push_after = push;
        self.git.commit.sync_after = sync && push;
        self.git_commit_resumed();
    }

    /// 提交视图是否按目录树显示更改列表：优先读配置 `git.commitTree`，未配置时 Git 模块打开
    /// 则按目录树显示，关闭时返回状态文件中的设置。
    pub(crate) fn git_commit_tree_on(&self) -> bool {
        self.config.git_commit_tree_on(self.state.commit_tree)
    }

    /// 在按目录排成树和平铺之间切换更改列表：与设置中「Git」一页的「树形显示更改」是同一项（`git.commitTree`）。
    pub(in crate::app) fn toggle_commit_layout(&mut self) {
        self.settings_toggle(crate::layout::Setting::GitTree);
    }

    /// 按设置使提交视图按目录树或平铺显示更改列表。
    pub(in crate::app) fn apply_commit_layout(&mut self) {
        let flat = !self.git_commit_tree_on();
        self.git.commit.set_flat(flat);
        // 展开、收起动画保存着上一次布局的行，切换后立即按当前布局绘制。
        self.git.commit.motion = None;
        self.git.commit.fold_motion = None;
        self.git.commit.shift = None;
        self.git.commit.overflow = None;
        self.git.commit.scroll = self.git.commit.scroll.min(self.commit_max_scroll());
        self.reveal_commit_selection();
        self.request_redraw();
    }

    /// 提交视图标题行「⋯」的菜单选了 `command`。
    pub(in crate::app) fn run_commit_more_command(&mut self, command: MenuCommand) {
        match command {
            MenuCommand::CommitTree | MenuCommand::CommitList => {
                if self.git.commit.flat() != (command == MenuCommand::CommitList) {
                    self.toggle_commit_layout();
                }
            }
            MenuCommand::CommitAllRepositories => self.toggle_all_repositories(),
            MenuCommand::CommitStagingArea | MenuCommand::CommitChangeList => {
                if self.git.commit.staging() != (command == MenuCommand::CommitStagingArea) {
                    self.toggle_staging_area();
                }
            }
            // 中止和跳过都会丢弃内容：从菜单里选也先确认，与说明条上的「中止」按钮相同。
            MenuCommand::GitAbort => self.confirm_abort(),
            MenuCommand::GitSkip => self.confirm_skip(),
            MenuCommand::CommitRun => self.git_commit(),
            MenuCommand::CommitPush
            | MenuCommand::CommitSync
            | MenuCommand::CommitAmend
            | MenuCommand::CommitSignOff
            | MenuCommand::CommitNoVerify => self.run_commit_button_command(command),
            MenuCommand::CommitUndo => self.run_last_commit_command(command),
            MenuCommand::CommitCheckAll(on) => {
                let entries = self.git.status.iter().flat_map(|s| &s.entries);
                let paths: Vec<PathBuf> = entries.map(|e| e.path.clone()).collect();
                self.set_commit_checked(&paths, on);
            }
            MenuCommand::CommitDiscardChecked => self.confirm_discard_checked(),
            MenuCommand::CommitChangelistNew => {
                if let Some(root) = self.git.root.clone() {
                    self.open_new_changelist_prompt(root, Vec::new());
                }
            }
            MenuCommand::CommitDiscardAll => {
                let entries = self.git.status.iter().flat_map(|s| &s.entries);
                let tracked = entries.filter(|e| !e.untracked() && !e.conflicted());
                let paths: Vec<PathBuf> = tracked.map(|e| e.path.clone()).collect();
                if !paths.is_empty() {
                    self.confirm_commit_rollback(paths);
                }
            }
            MenuCommand::LogNewTag => {
                let oid = self.git.status.as_ref().and_then(|s| s.oid.clone());
                if let Some(oid) = oid {
                    self.open_tag_prompt(oid);
                }
            }
            MenuCommand::CommitSortBy(sort) => {
                self.git.commit.set_sort(sort);
                self.update_state(move |state| state.commit_sort = sort.key().to_owned());
                self.reveal_commit_selection();
            }
            MenuCommand::GitShowOutput => self.show_git_output(),
            MenuCommand::GitAction(action) => {
                self.run_action(action);
            }
            MenuCommand::CommitExpandAll | MenuCommand::CommitCollapseAll => {
                // 「全部展开」连收起的目录与仓库一起展开，「全部折叠」折叠所有展开的仓库、
                // 分组和目录。
                self.set_all_commit_collapsed(command == MenuCommand::CommitCollapseAll);
            }
            _ => self.run_branch_command(command),
        }
        self.request_redraw();
    }

    /// 全部折叠或全部展开提交视图中的仓库、分组与目录。
    pub(super) fn set_all_commit_collapsed(&mut self, collapse: bool) {
        if !collapse {
            let root = self.git.root.clone();
            self.git.commit.collapse_all(root.as_deref(), false);
            self.git.commit.other_folds.clear();
            self.git.commit.motion = None;
            self.git.commit.fold_motion = None;
            self.git.commit.scroll = self.git.commit.scroll.min(self.commit_max_scroll());
            return;
        }
        // 先在展开状态下扫描当前仓库的所有目录，连同分组一并记为折叠。
        if let (Some(status), Some(root)) = (self.git.status.as_ref(), self.git.root.as_deref()) {
            let saved_groups = std::mem::take(&mut self.git.commit.collapsed);
            let saved_dirs = std::mem::take(&mut self.git.commit.collapsed_dirs);
            let all = self.git.commit.build_rows(status, root);
            self.git.commit.collapsed = saved_groups;
            self.git.commit.collapsed_dirs = saved_dirs;
            for row in all.iter() {
                if let CommitRow::Dir { group, dir, .. } = row {
                    self.git
                        .commit
                        .collapsed_dirs
                        .entry(*group)
                        .or_default()
                        .insert(dir.clone());
                }
            }
        }
        if self.commit_shows_others() {
            // 扫描其他仓库中的所有目录，以便之后单独展开仓库时其子目录仍保持折叠。
            let saved_folds = std::mem::take(&mut self.git.commit.other_folds);
            let saved_dirs = std::mem::take(&mut self.git.commit.other_collapsed_dirs);
            let all = self.build_other_rows();
            self.git.commit.other_folds = saved_folds;
            self.git.commit.other_collapsed_dirs = saved_dirs;
            for row in all {
                if let OtherRow::Dir(repo, group, dir, ..) = row
                    && let Some(root) = self.git.repositories.get(repo).cloned()
                {
                    self.git
                        .commit
                        .other_collapsed_dirs
                        .insert((root, group, dir));
                }
            }
            let repos: Vec<PathBuf> = self
                .git
                .repositories
                .iter()
                .cloned()
                .chain(self.git.root.clone())
                .collect();
            for repo in repos {
                self.git.commit.other_folds.insert((repo.clone(), None));
                for group in self.git.commit.other_groups_for(&repo) {
                    self.git
                        .commit
                        .other_folds
                        .insert((repo.clone(), Some(group)));
                }
            }
            self.git.commit.quiet_open = Some(false);
        }
        let root = self.git.root.clone();
        self.git.commit.collapse_all(root.as_deref(), true);
        self.git.commit.motion = None;
        self.git.commit.fold_motion = None;
        self.git.commit.scroll = self.git.commit.scroll.min(self.commit_max_scroll());
    }

    /// 提交视图里一个文件的右键菜单选了 `command`。
    pub(in crate::app) fn run_commit_file_command(
        &mut self,
        command: crate::app::input::context_menu::MenuCommand,
        path: PathBuf,
    ) {
        use crate::app::input::context_menu::MenuCommand;
        // 选中了多个文件时（菜单只有这几项）作用于选中的各个文件。
        if self.commit_multi_selected() {
            let paths = self.commit_selection();
            match command {
                MenuCommand::GitOpenFile => {
                    for path in &paths {
                        if self.may_be_file(path) {
                            self.open_path(path);
                        }
                    }
                    self.set_focus(Focus::Editor);
                }
                MenuCommand::GitRollbackFile => self.confirm_commit_rollback(paths),
                MenuCommand::GitStashFiles => self.ask_stash_files(paths),
                MenuCommand::CommitChangelistNew => {
                    if let Some(root) = self.git.root.clone() {
                        self.open_new_changelist_prompt(root, paths);
                    }
                }
                MenuCommand::CommitChangelistMove(target) => {
                    if let Some(root) = self.git.root.clone() {
                        self.move_paths_to_changelist(root, paths, target);
                    }
                }
                MenuCommand::CommitCheck(on) => self.set_commit_checked(&paths, on),
                MenuCommand::CopyPath => self.copy_paths(&paths, false),
                MenuCommand::CopyRelativePath => self.copy_paths(&paths, true),
                MenuCommand::CopyFileName => self.copy_file_names(&paths),
                _ => {}
            }
            return;
        }
        match command {
            MenuCommand::GitShowDiff => self.select_commit_file(path),
            MenuCommand::GitOpenFile => {
                if self.may_be_file(&path) {
                    self.open_path(&path);
                    self.set_focus(Focus::Editor);
                }
            }
            MenuCommand::GitRollbackFile => self.confirm_commit_rollback(vec![path]),
            MenuCommand::GitStashFiles => self.ask_stash_files(vec![path]),
            MenuCommand::CommitChangelistNew => {
                if let Some(root) = self.git.root.clone() {
                    self.open_new_changelist_prompt(root, vec![path]);
                }
            }
            MenuCommand::CommitChangelistMove(target) => {
                if let Some(root) = self.git.root.clone() {
                    self.move_paths_to_changelist(root, vec![path], target);
                }
            }
            MenuCommand::CommitCheck(on) => self.set_commit_checked(&[path], on),
            MenuCommand::GitIgnore(file, kind) => self.git_ignore(&path, file, kind),
            MenuCommand::CopyPath | MenuCommand::CopyRelativePath => {
                self.copy_path(&path, command == MenuCommand::CopyRelativePath);
            }
            MenuCommand::CopyFileName => self.copy_file_names(&[path]),
            MenuCommand::Reveal if self.local_entry_type(&path).is_some() => {
                self.reveal_in_file_manager(&path);
            }
            MenuCommand::RevealInTree => {
                self.show_files();
                self.reveal_path(&path);
            }
            _ => {}
        }
        self.request_redraw();
    }

    /// 构造「移动到变更列表 ▸」子菜单。
    pub(in crate::app) fn changelist_move_submenu(
        &self,
        root: &Path,
    ) -> crate::app::input::context_menu::MenuEntry {
        use crate::app::input::context_menu::{MenuCommand, MenuEntry};
        let mut items = Vec::new();
        if let Some(data) = self.git.commit.repo_changelists(root)
            && data.has_custom()
        {
            items.push(MenuEntry::Item(
                MenuCommand::CommitChangelistMove(None),
                true,
            ));
            for list in &data.lists {
                items.push(MenuEntry::Item(
                    MenuCommand::CommitChangelistMove(Some(list.id)),
                    true,
                ));
            }
            items.push(MenuEntry::Separator);
        }
        items.push(MenuEntry::Item(MenuCommand::CommitChangelistNew, true));
        MenuEntry::Submenu(t!("git-changelist-move-to").to_owned(), items)
    }

    /// 提交视图分组标题行右键菜单选了 `command`。
    pub(in crate::app) fn run_commit_group_command(
        &mut self,
        command: crate::app::input::context_menu::MenuCommand,
        root: PathBuf,
        group: CommitGroup,
    ) {
        use crate::app::input::context_menu::MenuCommand;
        match command {
            MenuCommand::CommitChangelistNew => self.open_new_changelist_prompt(root, Vec::new()),
            MenuCommand::CommitChangelistSetActive => {
                let id = match group {
                    CommitGroup::Custom(id) => Some(id),
                    _ => None,
                };
                self.set_active_changelist(root, id);
            }
            MenuCommand::CommitChangelistRename => {
                if let CommitGroup::Custom(id) = group {
                    self.open_rename_changelist_prompt(root, id);
                }
            }
            MenuCommand::CommitChangelistDelete => {
                if let CommitGroup::Custom(id) = group {
                    self.delete_changelist(root, id);
                }
            }
            MenuCommand::CommitCheck(on) => {
                if self.git.root.as_deref() == Some(root.as_path())
                    && let Some(status) = self.git.status.as_ref()
                {
                    let paths: Vec<PathBuf> = status
                        .entries
                        .iter()
                        .filter(|e| self.git.commit.group_holds(Some(&root), group, e))
                        .map(|e| e.path.clone())
                        .collect();
                    self.set_commit_checked(&paths, on);
                }
            }
            _ => {}
        }
        self.request_redraw();
    }
}
