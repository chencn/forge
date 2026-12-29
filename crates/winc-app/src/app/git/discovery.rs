//! 发现工作区中的仓库，随当前文档切换仓库并更新仓库状态。

use super::*;

impl App {
    /// 在打开的目录下查找仓库的层数（`git.repositoryScanDepth`）。
    pub(crate) fn repository_scan_depth(&self) -> usize {
        let depth = self.config.repository_scan_depth;
        depth.unwrap_or(winc_config::Config::REPOSITORY_SCAN_DEPTH)
    }

    /// 设置的 `git` 程序（`git.path`）变化后重新查找 `git`，并刷新一次。
    pub(in crate::app) fn git_program_changed(&mut self) {
        self.git.cancel_refresh();
        self.git.authors_for = None;
        self.git.version_read.clear();
        self.git_refresh();
    }

    /// 在打开的目录或模块开关变化后重新确定仓库，并刷新一次。
    ///
    /// 目录本身不是仓库而第一层子目录中有仓库时使用第一个，其余仓库在位置选择器中切换；更深的
    /// 仓库由后台查找（[`App::git_scan_repositories`]）加入。
    pub(in crate::app) fn git_folder_changed(&mut self) {
        self.git.scan_again = None;
        self.git.summaries_due = None;
        self.git.repositories.clear();
        self.load_repository_edits();
        self.git.followed = None;
        // 切换到同一仓库的另一个工作树时，已读取的状态仍然有效，切换后可立即显示。
        let same_repository = (self.editor.root()).is_some_and(|r| self.git.shares_repository(r));
        if !same_repository {
            self.git
                .summaries
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clear();
            self.git.summaries_changed();
            self.git
                .summary_worktrees
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clear();
            self.git.kept.clear();
        }
        self.git_discover();
        let root = self.git.repositories.first().cloned();
        self.git_set_root(root);
        self.git_scan_repositories();
    }

    /// 在后台按配置的层数查找打开的目录下的仓库，结果由 [`App::git_take_scan`] 加入列表。
    pub(in crate::app) fn git_scan_repositories(&mut self) {
        self.git_start_scan(false);
    }

    /// 远端仓库先成批核对标记。仅核对时，确认有仓库消失才遍历目录。
    fn git_start_scan(&mut self, check_only: bool) {
        if let Some(cancel) = self.git.scan_running.take() {
            cancel.cancel();
        }
        // 各次查找单独接收结果，已取消的查找无法覆盖新结果。
        self.git.scanned = Arc::default();
        let Some(dir) = self
            .editor
            .root()
            .filter(|_| self.git_enabled())
            .map(Path::to_path_buf)
        else {
            return;
        };
        let depth = self.repository_scan_depth();
        let cancel = Cancel::default();
        self.git.scan_running = Some(cancel.clone());
        let slot = Arc::clone(&self.git.scanned);
        let extra = self.extra_folders();
        let added = self.git.edits.added.clone();
        let remote = winc_backend::is_remote(&dir);
        let mut known = Vec::new();
        if remote {
            known.clone_from(&self.git.repositories);
            if let Some(root) = &self.git.root
                && !known.contains(root)
            {
                known.push(root.clone());
            }
        }
        let has_window = self.window.handle.is_some();
        self.spawn_blocking_then(UserEvent::GitStatus, move || {
            let presence = git::repository_presence(&known);
            let missing: Vec<_> = known
                .into_iter()
                .zip(presence)
                .filter_map(|(repo, present)| (present == Some(false)).then_some(repo))
                .collect();
            if check_only && missing.is_empty() {
                if !cancel.is_cancelled() {
                    *slot.lock().unwrap_or_else(PoisonError::into_inner) =
                        Some(ScannedRepositories {
                            dir,
                            found: Vec::new(),
                            missing,
                        });
                }
                return;
            }
            // 窗口模式下，界面线程只查根目录本身（`git_discover`），子目录和手动添加的仓库统一在后台查。
            let mut found = Vec::new();
            if remote || (has_window && depth == 0) {
                found = git::find_repositories(&dir);
                for folder in &extra {
                    for repo in git::find_repositories(folder) {
                        if !found.contains(&repo) {
                            found.push(repo);
                        }
                    }
                }
            }
            if !added.is_empty() {
                let present = git::are_repositories(&added);
                let present = added.into_iter().zip(present).filter(|(_, ok)| *ok);
                found.extend(present.map(|(repo, _)| repo));
            }
            found.extend(git::scan_repositories(&dir, depth, &cancel));
            for folder in &extra {
                found.extend(git::scan_repositories(folder, depth, &cancel));
            }
            if !cancel.is_cancelled() {
                *slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(ScannedRepositories {
                    dir,
                    found,
                    missing,
                });
            }
        });
    }

    /// 是否正在查找目录里的仓库：从开始查找到 [`App::git_take_scan`] 收到这个目录的结果。
    pub(in crate::app) fn git_scanning(&self) -> bool {
        self.git.scan_running.is_some()
    }

    /// 按路径移除已消失的仓库，将新仓库追加到列表。当前仓库消失时改用列表中的第一个。
    pub(in crate::app) fn git_take_scan(&mut self) {
        let scanned = self
            .git
            .scanned
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let Some(ScannedRepositories {
            dir,
            found,
            mut missing,
        }) = scanned
        else {
            return;
        };
        if self.editor.root() != Some(dir.as_path()) || !self.git_enabled() {
            return;
        }
        // 这个目录的查找结束了：一个仓库都没找到时提交视图从「正在读取」换成不是仓库的说明。
        self.git.scan_running = None;
        self.request_redraw();
        let again = self.git.scan_again.take();
        missing.retain(|repo| {
            !found.contains(repo)
                && (self.git.repositories.contains(repo) || self.git.root.as_ref() == Some(repo))
        });
        let stale = self.git.root.as_ref().is_some_and(|r| missing.contains(r));
        if !missing.is_empty() {
            self.git.repositories.retain(|repo| !missing.contains(repo));
        }
        if self.git_adopt_repositories(found) || !missing.is_empty() {
            if self.git.root.is_none() || stale {
                let root = self.git.repositories.first().cloned();
                self.git_set_root(root);
            }
            if !missing.is_empty() {
                self.git_forget_repositories(&missing);
            }
            self.git_read_summaries();
            self.location_picker_refreshed();
        }
        if let Some(full) = again {
            if self.git.root.is_none() {
                self.git_find_first();
            } else if winc_backend::is_remote(&dir) {
                self.git_rediscover_with(full);
            }
        }
    }

    /// 没有当前仓库时重新查找。查找进行期间的通知合并为查找结束后的一次。
    pub(super) fn git_find_first(&mut self) {
        if self.git_scanning() {
            self.git.scan_again = Some(true);
            return;
        }
        self.git_rediscover();
        self.git_scan_repositories();
    }

    /// 关闭所有依赖当前仓库或仓库列表的 Git 右键菜单，避免仓库切换或移除后跨仓库误操作。
    fn close_git_context_menu(&mut self) {
        if self
            .overlays
            .context_menu
            .as_ref()
            .is_some_and(|menu| menu.target.is_git_repository_scoped())
        {
            self.overlays.context_menu = None;
            self.overlays.menu_button = None;
            self.refresh_pointer_hover();
            self.update_cursor_icon();
            self.request_redraw();
        }
    }

    /// 仓库切换后一并关闭打开着的分支选择器与依赖当前仓库的 Git 表单对话框。
    fn close_git_repository_overlays(&mut self) {
        self.close_git_context_menu();
        if self.overlays.picker.open && self.overlays.picker.branch_rows().is_some() {
            self.close_picker();
        }
        if self
            .overlays
            .form_dialog
            .as_ref()
            .is_some_and(|dialog| dialog.kind.is_git_repository_scoped())
        {
            self.close_form_dialog();
        }
    }

    /// 仓库确认移除或消失后：关闭旧菜单、清空命中缓存、取消在途摘要读取，并清理仓库及其附属工作树缓存。
    pub(super) fn git_forget_repositories(&mut self, missing: &[PathBuf]) {
        self.close_git_context_menu();
        self.hits.commit.clear();
        if let Some(cancel) = self.git.summaries_running.take() {
            cancel.cancel();
            self.git.summaries_stale = true;
        }
        let mut evicted: Vec<PathBuf> = missing.to_vec();
        {
            let mut worktrees = self
                .git
                .summary_worktrees
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            for repo in missing {
                if let Some(trees) = worktrees.remove(repo) {
                    for tree in trees {
                        if !self.git.repositories.contains(&tree.path)
                            && self.git.root.as_ref() != Some(&tree.path)
                            && !evicted.contains(&tree.path)
                        {
                            evicted.push(tree.path);
                        }
                    }
                }
            }
        }
        self.git.kept.retain(|path, _| !evicted.contains(path));
        {
            let mut summaries = self
                .git
                .summaries
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            summaries.retain(|path, _| !evicted.contains(path));
            // 避免从上次读取的外层仓库状态中重新加入已移除的嵌套仓库。
            for status in self.git.status.iter_mut().chain(summaries.values_mut()) {
                status.nested.retain(|repo| !evicted.contains(repo));
            }
        }
        self.git
            .summary_divergence
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|path, _| !evicted.contains(path));
        self.git.summaries_changed();
    }

    /// 重新查找打开的目录中的仓库，并读取各仓库的状态。
    pub(in crate::app) fn git_discover(&mut self) {
        if self.git_update_repositories().is_some() {
            self.git_read_summaries();
        }
    }

    /// 重新查找打开的目录中的仓库，返回被移除的已知仓库，以及列表中是否有新的仓库。
    ///
    /// Git 未启用或目录在远端时不查找，返回 `None`。
    fn git_update_repositories(&mut self) -> Option<(Vec<PathBuf>, bool)> {
        let Some(dir) = self.editor.root().filter(|_| self.git_enabled()) else {
            self.git.repositories.clear();
            return None;
        };
        // 远端的目录不在界面线程上查找：仓库由后台的查找加入（`git_scan_repositories`），
        // 已有的列表保留。
        if winc_backend::is_remote(dir) {
            return None;
        }
        // 有窗口时界面线程只查打开的目录本身（极少次 `stat`），第一层子目录和手动添加仓库交由
        // 后台 `git_scan_repositories` 异步扫描，避免大目录（或刚 clone 完的仓库）阻塞渲染线程。
        let has_window = self.window.handle.is_some();
        let mut found = Vec::new();
        for folder in std::iter::once(dir.to_path_buf()).chain(self.extra_folders()) {
            let repos: Vec<PathBuf> = if has_window {
                git::find_root(&folder).into_iter().collect()
            } else {
                git::find_repositories(&folder)
            };
            for repo in repos {
                if !found.contains(&repo) {
                    found.push(repo);
                }
            }
        }
        // 手动添加的仓库排在查找到的之后（窗口模式下交由后台扫描检查）；之前加入的仓库仍然存在时保留。
        let added = (!has_window)
            .then_some(self.git.edits.added.iter())
            .into_iter()
            .flatten();
        let earlier: Vec<PathBuf> = added
            .chain(self.git.repositories.iter())
            .filter(|repo| !found.contains(repo) && !self.git_repository_removed(repo))
            .cloned()
            .collect();
        if !earlier.is_empty() {
            let present = git::repository_presence(&earlier);
            for (repo, present) in earlier.into_iter().zip(present) {
                if present.unwrap_or_else(|| self.git.repositories.contains(&repo))
                    && !found.contains(&repo)
                {
                    found.push(repo);
                }
            }
        }
        found.retain(|repo| !self.git_repository_removed(repo));
        let mut removed = std::mem::replace(&mut self.git.repositories, found);
        let added = self.git.repositories.iter().any(|r| !removed.contains(r));
        removed.retain(|r| !self.git.repositories.contains(r));
        if !removed.is_empty() {
            self.git_forget_repositories(&removed);
            self.location_picker_refreshed();
        }
        Some((removed, added))
    }

    /// 重新查找仓库并校正当前仓库：没有当前仓库或当前仓库已删除时换到找到的第一个仓库，
    /// 一个都没有时不再位于仓库中。
    ///
    /// 其他程序在打开的目录中新建或删除仓库后，提交视图随之出现或消失，不需要重新打开目录。
    ///
    /// 返回是否已开始重读全部仓库的状态。
    pub(in crate::app) fn git_rediscover(&mut self) -> bool {
        self.git_rediscover_with(false)
    }

    /// 同 [`Self::git_rediscover`]；`full_remote_scan` 为真时远端不因已知仓库仍在而提前短路，
    /// 以便发现新建或移入的子仓库。
    pub(super) fn git_rediscover_with(&mut self, full_remote_scan: bool) -> bool {
        if self.editor.root().is_some_and(winc_backend::is_remote) {
            if self.git_scanning() {
                self.git.scan_again =
                    Some(self.git.scan_again.unwrap_or(false) || full_remote_scan);
            } else if full_remote_scan {
                self.git_start_scan(false);
            } else if self.git.root.is_some() {
                self.git_start_scan(true);
            } else if !self
                .disk
                .watcher
                .as_ref()
                .is_some_and(winc_editor::Watcher::reliable)
            {
                self.git_start_scan(false);
            }
            return false;
        }
        let old_root = self.git.root.clone();
        let stale = self.git_root_stale();
        let updated = self.git_update_repositories();
        // 仓库列表没有变化时不重读：受监视的仓库有变化时已经重读，其余的由获焦时补查。
        let read = (updated.as_ref()).is_some_and(|(removed, added)| {
            stale || *added || !removed.is_empty() || self.git.summaries_stale
        });
        if read {
            self.git_read_summaries();
        }
        let removed = updated.map_or_else(Vec::new, |(removed, _)| removed);
        if stale {
            let root = self.git.repositories.first().cloned();
            self.git_set_root(root);
            if let Some(old) = &old_root {
                // `git_set_root` 会把刚离开的旧仓库写回缓存，失效仓库需立即清除。
                self.git_forget_repositories(std::slice::from_ref(old));
            }
        }
        if (stale && old_root.is_some()) || !removed.is_empty() {
            self.git_scan_repositories();
        }
        // 清除失效仓库时会取消刚开始的读取。
        read && !self.git.summaries_stale
    }

    /// 是否需要重新核对仓库：变化涉及的本机仓库已消失，或变化涉及远端仓库（由后台核对）。
    pub(super) fn git_repositories_changed(
        &self,
        changes: &winc_editor::Changes,
        origin: Option<&Path>,
    ) -> bool {
        let in_scope =
            |repo: &Path| origin.is_none_or(|dir| repo.starts_with(dir) || dir.starts_with(repo));
        let affected = |repo: &Path| {
            in_scope(repo)
                && (changes.rescan
                    || changes.repository
                    || changes.paths.iter().any(|p| repo.starts_with(p)))
        };
        if let Some(root) = self.git.root.as_deref() {
            if winc_backend::is_remote(root) {
                return affected(root) || self.git.repositories.iter().any(|r| affected(r));
            }
            if ((changes.git && in_scope(root)) || affected(root)) && self.git_root_stale() {
                return true;
            }
        }
        let mut local_affected = Vec::new();
        for repo in &self.git.repositories {
            if Some(repo) == self.git.root.as_ref() || !affected(repo) {
                continue;
            }
            if winc_backend::is_remote(repo) {
                return true;
            }
            local_affected.push(repo.as_path());
        }
        !local_affected.is_empty()
            && git::repository_presence(&local_affected)
                .into_iter()
                .any(|present| present == Some(false))
    }

    /// 没有当前仓库或确认本机仓库已消失时另选仓库。远端仓库由后台核对。
    pub(super) fn git_root_stale(&self) -> bool {
        self.git.root.as_deref().is_none_or(|root| {
            !winc_backend::is_remote(root) && git::repository_presence(&[root]) == [Some(false)]
        })
    }

    /// 切换到第 `index` 个仓库。
    pub(in crate::app) fn git_switch_repository(&mut self, index: usize) {
        if let Some(root) = self.git.repositories.get(index).cloned() {
            self.git_set_root(Some(root));
        }
    }

    /// 当前标签切换到其他文件时，将文件所在的仓库加入列表并切换到该仓库。
    ///
    /// 提交视图可见时不切换，以免列表突然换成另一个仓库的改动而提交到错误的仓库；正在提交、
    /// 拉取或推送，或提交信息已有内容时同样不切换，以免丢失这些内容。以上情况只加入列表。
    pub(in crate::app) fn git_follow_active(&mut self) {
        self.flush_dirty_log();
        let Some(doc) = self.editor.active() else {
            return;
        };
        if self.git.followed == Some(doc.id) || !self.git_enabled() {
            return;
        }
        self.git.followed = Some(doc.id);
        if let Some(dir) = self.active_git_dir() {
            self.git_follow_dir(&dir);
        }
    }

    /// 当前标签据以选择仓库的目录：文件所在的目录，文件历史则是它所在的仓库。
    fn active_git_dir(&self) -> Option<PathBuf> {
        let doc = self.editor.active()?;
        let history = doc.log.as_deref().filter(|v| v.query.path.is_some());
        let dir = match history {
            Some(view) => view.root.as_deref(),
            None => doc.path.as_deref().and_then(Path::parent),
        };
        dir.map(Path::to_path_buf)
    }

    /// 文档所在的目录 `dir` 在打开的目录（或附加的目录）中的仓库里时，把当前仓库换成它；提交
    /// 视图开着、正在提交或有没写完的提交信息时不换，只把仓库加入列表。
    ///
    /// 远端的目录在后台查找所在的仓库，结果由 [`App::git_take_followed`] 处理。
    pub(in crate::app) fn git_follow_dir(&mut self, dir: &Path) {
        let Some(folder) = self.editor.root().filter(|_| self.git_enabled()) else {
            return;
        };
        // 打开的目录和附加的目录之外的文件不改变当前仓库。
        let inside = dir.starts_with(folder)
            || self
                .extra_folders()
                .iter()
                .any(|extra| dir.starts_with(extra));
        if !inside {
            return;
        }
        if winc_backend::is_remote(dir) {
            let (folder, dir) = (folder.to_path_buf(), dir.to_path_buf());
            // 各次查找单独接收结果，较早的查找无法覆盖新结果。
            let slot = Arc::default();
            self.git.follow_found = Arc::clone(&slot);
            self.spawn_blocking_then(UserEvent::GitStatus, move || {
                let root = git::find_root(&dir);
                *slot.lock().unwrap_or_else(PoisonError::into_inner) = Some((folder, dir, root));
            });
            return;
        }
        if let Some(root) = git::find_root(dir) {
            self.git_follow_root(root);
        }
    }

    /// 收下 [`App::git_follow_dir`] 在后台查找的结果。期间换了目录，或当前标签、面板中的文件
    /// 历史已不在查找的位置时丢弃。
    pub(super) fn git_take_followed(&mut self) {
        let taken = (self.git.follow_found.lock())
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let Some((folder, dir, Some(root))) = taken else {
            return;
        };
        let current = self.active_git_dir().as_ref() == Some(&dir)
            || self.panel_history_root().as_ref() == Some(&dir);
        if current && self.editor.root() == Some(folder.as_path()) {
            self.git_follow_root(root);
        }
    }

    /// 把 `root` 加入列表并换成当前仓库，规则见 [`App::git_follow_dir`]。
    fn git_follow_root(&mut self, root: PathBuf) {
        // 用户从列表中移除的仓库不因打开其中的文件而回来。
        if self.git_repository_removed(&root) {
            return;
        }
        if self.git_adopt_repositories([root.clone()]) {
            self.git_read_summaries();
        }
        let stay = self.panels.sidebar.view == SidebarView::Commit
            || self.git.commit.busy
            || self.git.branch.running.is_some()
            || !self.git.commit.message_unwritten();
        if !stay {
            self.git_set_root(Some(root));
        }
    }

    /// 返回文件 `path` 所在的已知仓库（[`GitState::repositories`] 和当前仓库）的根目录，以及
    /// 文件在仓库中的路径；不在任何已知仓库中时返回 `None`。
    ///
    /// 打开的目录里有几个仓库时不一定是当前仓库，取包含该文件的最里层那个。原路径不在已知仓库中时
    /// 换成文档路径的写法再找一次（见 [`winc_editor::Editor::document_path`]）。
    pub(in crate::app) fn repo_of(&self, path: &Path) -> Option<(PathBuf, PathBuf)> {
        if let Some(root) = self.known_owner(path) {
            return Some((root, path.to_path_buf()));
        }
        let path = self.editor.document_path(path);
        Some((self.known_owner(&path)?, path))
    }

    /// 同 [`App::repo_of`]，`path` 是已打开文档的路径：只比较路径，不访问文件系统，可以在绘制时
    /// 调用。
    pub(in crate::app) fn repo_of_document(&self, path: &Path) -> Option<(PathBuf, PathBuf)> {
        if let Some(root) = self.known_owner(path) {
            return Some((root, path.to_path_buf()));
        }
        // 文档打开之后才经符号链接加入其所在的文件夹时，文档的路径仍是真实路径。
        let path = self.editor.workspace.as_ref()?.links().logical(path)?;
        Some((self.known_owner(&path)?, path))
    }

    /// 返回包含 `path` 的最里层已知仓库的根目录，只比较路径。
    fn known_owner(&self, path: &Path) -> Option<PathBuf> {
        let mut owners: Vec<&PathBuf> = (self.git.repositories.iter().chain(&self.git.root))
            .filter(|repo| path.starts_with(repo))
            .collect();
        owners.sort_by_key(|repo| std::cmp::Reverse(repo.as_os_str().len()));
        let root = owners.first().copied()?;
        // 路径正好是一个仓库的根目录时，只有它在某个外层仓库的状态里是子模块，才归外层
        // 仓库；当前仓库、普通嵌套仓库和同级仓库都保持原来的归属。
        if root.as_path() != path || self.git.root.as_deref() == Some(path) {
            return Some(root.clone());
        }
        let parent = owners
            .iter()
            .copied()
            .filter(|repo| repo.as_path() != path)
            .find(|repo| {
                self.status_in(repo, |status| {
                    status
                        .entries
                        .iter()
                        .any(|entry| entry.path == path && entry.is_submodule)
                })
                .unwrap_or(false)
            });
        Some(parent.cloned().unwrap_or_else(|| root.clone()))
    }

    /// 如果 `path` 正好是已知仓库的根目录，返回仓库路径。
    pub(in crate::app) fn git_root_at(&self, path: &Path) -> Option<PathBuf> {
        let exact = |candidate: &Path| {
            self.git
                .repositories
                .iter()
                .chain(&self.git.root)
                .find(|repo| repo.as_path() == candidate)
                .cloned()
        };
        if let Some(root) = exact(path) {
            return Some(root);
        }
        let resolved = self.editor.document_path(path);
        exact(&resolved)
    }

    /// 将当前仓库切换为 `root`；没有变化时不做任何操作。
    pub(in crate::app) fn git_set_root(&mut self, root: Option<PathBuf>) {
        if root == self.git.root {
            return;
        }
        self.close_git_repository_overlays();
        // 未完成的提交信息按位置保存，切换回来时恢复。多仓库时列表里的各个仓库共用一条提交信息、
        // 各文件的勾选也仍然留着：在列表里点另一个仓库只换当前仓库，不换要提交的内容。
        let carried = self
            .commit_shows_others()
            .then(|| self.git.commit.draft_text());
        let carrying = carried.is_some() && self.git.root.is_some();
        self.carry_checks_out();
        if let Some(old) = self.git.root.clone().filter(|_| carried.is_none()) {
            self.git.commit.keep_draft(old);
        }
        // 保存即将离开的仓库的状态，切换回来时可立即显示。
        if let Some(old) = self.git.root.clone() {
            // 分支、标签和储藏随后清空，直接移走；工作树列表仍用于判断是否为同一仓库。
            let kept = location_picker::KeptRefs {
                branches: std::mem::take(&mut self.git.branches),
                tags: std::mem::take(&mut self.git.tags),
                stashes: std::mem::take(&mut self.git.stashes),
                worktrees: self.git.worktrees.clone(),
                last: self.git.commit.last.clone(),
            };
            self.git.kept.insert(old, kept);
        }
        if let (Some(old), Some(status)) = (self.git.root.clone(), self.git.status.take()) {
            self.git
                .summaries
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(old, status);
        }
        self.git.summaries_changed();
        // 仅更换仓库时 `git` 不变，无需重新查找，也无需重新检查已检查过的仓库配置。
        let tool = root.as_ref().and(self.git.tool.get());
        self.git.clear_for(root.as_deref());
        if let Some(tool) = tool {
            self.git.tool.keep(tool);
        }
        self.git.changes.forget();
        self.git.blame.clear();
        // 旧仓库中进行的分支操作与提交属于旧仓库：此处不再显示「正在拉取…」，不阻止新仓库的操作，
        // 也不沿用「修改上一次提交」。操作完成时只显示提示（见 `poll_branch_ops`、`poll_commit`）。
        self.git.branch.running = None;
        self.git.branch.finished = None;
        self.reset_commit_view();
        self.git.root = root;
        self.restore_kept_refs();
        // 换到的仓库的状态读到以后（下面已知的，或稍后刷新读到的），把它的勾选带回来。
        self.git.commit.carry_in = carrying;
        match carried {
            Some(text) => self.git.commit.message.set_text(&text),
            None => {
                if let Some(root) = self.git.root.clone() {
                    self.git.commit.restore_draft(&root);
                }
            }
        }
        if !carrying && let Some(root) = self.git.root.clone() {
            self.git.commit.restore_picks_for(&root);
        }
        // 先显示上次读取的状态，后台读取完成后再更新，避免提交视图短暂显示「正在读取」。
        let known = self.git.root.as_ref().and_then(|root| {
            self.git
                .summaries
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(root)
        });
        self.git.summaries_changed();
        if let (Some(status), Some(root)) = (known, self.git.root.as_deref()) {
            self.git.changes.head_is(status.oid.as_deref());
            self.git.commit.head_is(status.oid.as_deref());
            self.git.decorations = status.decorations(root);
            self.git.ignored_paths = status.ignored.iter().cloned().collect();
            self.git.status = Some(status);
            self.git.generation += 1;
            self.carry_checks_in();
        }
        self.retarget_logs();
        // 不再位于仓库中时提交视图不可用，切换回文件树；焦点位于提交视图时同样移出，
        // 否则键入的文字会进入不可见的输入框。
        if self.git.root.is_none() {
            if self.panels.sidebar.view == SidebarView::Commit {
                self.set_sidebar_view(SidebarView::Files);
            }
            if matches!(self.focus, Focus::CommitMessage | Focus::CommitList) {
                let focus = if self.editor.active.is_some() {
                    Focus::Editor
                } else {
                    Focus::Tree
                };
                self.set_focus(focus);
            }
        }
        self.git_refresh();
        self.request_redraw();
    }
}
