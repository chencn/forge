//! 日志标签所在的仓库：日志跟着当前仓库换，文件历史留在打开时的仓库。

use super::*;

/// 多仓库切换时缓存的单仓库默认日志上限（个）。
const REPO_CACHE_LIMIT: usize = 3;

impl App {
    /// 应用仓库筛选；只选择一个时沿用现有单仓库日志。
    pub(in crate::app) fn set_log_repositories(&mut self, roots: Vec<PathBuf>) {
        let Some(root) = roots.first().cloned() else {
            return;
        };
        let Some(id) = self
            .log_doc()
            .filter(|d| d.log.as_ref().is_some_and(|v| v.query.path.is_none()))
            .map(|d| d.id)
        else {
            return;
        };
        if roots.len() == 1 && self.git.root.as_ref() != Some(&root) {
            let single = self.log_view().is_some_and(|v| v.repositories.is_empty());
            self.git_set_root(Some(root.clone()));
            if single {
                return;
            }
        }
        self.git.log.restarted(id);
        if let Some(doc) = self.log_document_mut(id) {
            set_scroll_line(doc, 0.0);
            let Some(view) = doc.log.as_deref_mut() else {
                return;
            };
            let query = std::mem::take(&mut view.query);
            view.restart(Some(root), Vec::new());
            view.query = query;
            view.query.pin = None;
            view.repositories = if roots.len() > 1 { roots } else { Vec::new() };
        }
        self.git.log.reset_navigation();
        self.load_log(id);
        self.relayout();
        self.request_redraw();
    }

    /// 使用工作区仓库的顺序，筛选子集时各仓库的颜色保持不变。
    pub(crate) fn log_repository_color(&self, root: &Path) -> u8 {
        let index = self
            .git
            .repositories
            .iter()
            .position(|r| r == root)
            .unwrap_or_default();
        // 错开提交图最常用的蓝、绿两条车道，使用完整的项目徽章调色板。
        ((index + 4) % winc_config::BADGE_COLORS) as u8
    }

    /// 与仓库菜单相同的名称，仓库已从工作区移除时保留原路径。
    pub(crate) fn log_repository_name(&self, root: &Path) -> String {
        self.git
            .repositories
            .iter()
            .position(|r| r == root)
            .map_or_else(
                || root.display().to_string(),
                |i| self.git_repository_name(i),
            )
    }

    /// 当前仓库筛选的简短说明。
    pub(crate) fn log_repository_label(&self) -> String {
        let Some(view) = self.log_view() else {
            return self.git_current_repository_name();
        };
        if !view.repositories.is_empty() {
            return t!(
                "git-log-repositories-count",
                count = view.repositories.len()
            );
        }
        view.root
            .as_deref()
            .map_or_else(String::new, |root| self.log_repository_name(root))
    }

    /// 当前日志标签所在仓库的根目录。
    pub(crate) fn active_log_root(&self) -> Option<&Path> {
        self.log_view()?.selected_root()
    }

    /// 是否有日志标签在仓库 `root` 里。
    pub(super) fn log_open_in(&self, root: &Path) -> bool {
        let mut views = self.log_documents().filter_map(|d| d.log.as_deref());
        views.any(|v| v.roots().iter().any(|r| r == root))
    }

    /// 切换仓库时仅重启跟随当前仓库的日志，保留文件历史和多仓库筛选。
    ///
    /// 离开前将可复用的单仓库默认日志暂存至近期缓存；若目标仓库命中缓存且已恢复离开时的状态
    /// 快照，则直接恢复已加载提交与滚动位置，后续状态刷新仅在分支或 `HEAD` 确实变化时重拉。
    pub(in crate::app) fn retarget_logs(&mut self) {
        let root = self.git.root.clone();
        let ids: Vec<DocumentId> = self
            .log_documents()
            .filter(|d| {
                (d.log.as_deref()).is_some_and(|v| {
                    v.query.path.is_none() && v.repositories.is_empty() && v.root != root
                })
            })
            .map(|d| d.id)
            .collect();
        if ids.is_empty() {
            return;
        }
        let branches = self.default_log_branches();
        let current_head = self
            .git
            .status
            .as_ref()
            .and_then(|s| s.oid.as_deref())
            .map(str::to_owned);
        let can_restore = self.git.status.is_some();
        let mut loading_any = false;
        for &id in &ids {
            // 隐藏期间已被标脏的日志不再写入缓存，避免切回时恢复旧提交。
            let allow_cache = !self.git.log.dirty.contains(&id);
            self.git.log.restarted(id);
            let stashed = {
                let Some(doc) = self.log_document_mut(id) else {
                    continue;
                };
                let scroll = doc.scroll_line;
                set_scroll_line(doc, 0.0);
                let Some(view) = doc.log.as_deref_mut() else {
                    continue;
                };
                view.switch_root(root.clone(), branches.clone(), allow_cache)
                    .map(|(old_root, old_view)| {
                        let head = self
                            .git
                            .summaries
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .get(&old_root)
                            .and_then(|s| s.oid.clone())
                            .or_else(|| {
                                old_view
                                    .head_row()
                                    .and_then(|i| old_view.commits.get(i))
                                    .map(|c| c.oid.clone())
                            });
                        CachedLogView {
                            root: old_root,
                            head,
                            view: old_view,
                            scroll,
                        }
                    })
            };
            if let Some(entry) = stashed {
                self.git.log.cache_repo_view(entry);
            }
            if root.is_none() {
                if let Some(view) = self.log_document_mut(id).and_then(|d| d.log.as_deref_mut()) {
                    view.complete = true;
                    view.error = Some(t!("git-not-a-repository").to_owned());
                }
            } else if can_restore
                && let Some(target) = root.as_deref()
                && let Some(cached) =
                    self.git
                        .log
                        .take_cached_repo_view(target, &branches, current_head.as_deref())
            {
                if let Some(doc) = self.log_document_mut(id) {
                    set_scroll_line(doc, cached.scroll);
                    if let Some(view) = doc.log.as_deref_mut() {
                        view.restore_from(cached.view);
                    }
                }
            } else if Some(id) == self.log_visible_doc() {
                loading_any = true;
                self.seek_log_head(id);
                self.load_log(id);
            } else {
                self.git.log.dirty.insert(id);
            }
        }
        self.git.log.reset_navigation();
        if loading_any {
            self.git.log.list_waiting = Some(Instant::now() + LOADING_DELAY);
        }
        if self.log_doc().is_some_and(|d| ids.contains(&d.id)) {
            self.git.log.filter.set_text("");
        }
        self.request_redraw();
    }

    /// 新打开的日志默认显示的分支：开启「日志默认显示全部分支」时为空（全部分支），否则只看当前分支。
    pub(super) fn default_log_branches(&self) -> Vec<String> {
        if self.config.git_log_all_branches != Some(false) {
            Vec::new()
        } else {
            vec!["HEAD".to_owned()]
        }
    }

    /// 全部分支模式下自动定位到当前仓库的 `HEAD` 提交（有上限，且不等待仓库状态返回）。
    pub(super) fn seek_log_head(&mut self, id: DocumentId) {
        if self.config.git_log_all_branches != Some(false) {
            self.git.log.seek = Some((
                id,
                arrive::SeekTarget::Head {
                    limit: arrive::LOG_HEAD_SEEK_LIMIT,
                },
            ));
        }
    }

    /// 要在当前日志标签的仓库里改动（签出、拣选、重置等）：它不是当前仓库时先换过去。
    ///
    /// 若该仓库已不在已知仓库列表中且无法确认其仍然存在，不再将其重新设为当前仓库。
    pub(in crate::app) fn follow_log_root(&mut self) {
        let Some(root) = self.active_log_root().map(Path::to_path_buf) else {
            return;
        };
        if Some(&root) == self.git.root.as_ref() {
            return;
        }
        let known_worktree = || {
            self.git.worktrees.iter().any(|w| w.path == root)
                || self
                    .git
                    .summary_worktrees
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .values()
                    .flatten()
                    .any(|w| w.path == root)
        };
        let known = self.git.repositories.contains(&root)
            || known_worktree()
            || (!winc_backend::is_remote(&root)
                && winc_editor::git::repository_presence(&[&root]) == [Some(true)]);
        if known {
            self.git_set_root(Some(root));
        }
    }
}

impl LogState {
    fn reset_navigation(&mut self) {
        self.back.clear();
        self.forward.clear();
        self.file = None;
        self.diff_request += 1;
        self.open_first = None;
        self.refs_popover = None;
        self.text_sel = None;
    }

    /// 日志标签 `id` 换了仓库：结束它打开的 `git log`，不再在其中查找提交、查所在分支。
    pub(super) fn restarted(&mut self, id: DocumentId) {
        self.streams.remove(&id);
        if let Some(cancel) = self.reading.remove(&id) {
            cancel.cancel();
        }
        self.dirty.remove(&id);
        self.seek.take_if(|(doc, _)| *doc == id);
        self.branches_due.take_if(|(doc, _)| *doc == id);
        self.refreshing.take_if(|doc| *doc == id);
    }

    /// 缓存单仓库默认日志视图，按最近使用顺序保留最多 [`REPO_CACHE_LIMIT`] 个仓库。
    pub(super) fn cache_repo_view(&mut self, entry: CachedLogView) {
        self.repo_cache.retain(|cached| cached.root != entry.root);
        self.repo_cache.push(entry);
        if self.repo_cache.len() > REPO_CACHE_LIMIT {
            self.repo_cache.remove(0);
        }
    }

    /// 取出与 `root`、默认分支配置 `branches` 及当前 `head` 匹配的缓存日志视图。
    pub(super) fn take_cached_repo_view(
        &mut self,
        root: &Path,
        branches: &[String],
        head: Option<&str>,
    ) -> Option<CachedLogView> {
        let index = self.repo_cache.iter().position(|cached| {
            cached.root == root
                && cached.view.query.branches == branches
                && cached.head.as_deref() == head
        })?;
        Some(self.repo_cache.remove(index))
    }

    /// 清除指定仓库的日志缓存（引用变动、刷新或重建索引时调用）。
    pub(super) fn invalidate_repo_cache(&mut self, root: &Path) {
        self.repo_cache.retain(|cached| cached.root != root);
    }

    /// 清空全部仓库日志缓存（关闭或切换目录时释放内存）。
    pub(in crate::app::git) fn clear_repo_cache(&mut self) {
        self.repo_cache.clear();
    }
}
