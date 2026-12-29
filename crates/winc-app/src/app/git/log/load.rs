//! 打开 Git 日志，分批加载提交与选中提交的详情。

use super::*;

impl App {
    /// 打开日志（命令「Git：显示日志」）：在 Git 面板或编辑区的标签中，见
    /// [`App::open_log_document`]；已打开时切换到它。
    pub(in crate::app) fn git_show_log(&mut self) {
        if self.git.root.is_none() {
            self.flash(t!("git-not-a-repository"));
            return;
        }
        let (id, new) = self.open_log_document(log_title());
        if new {
            // 默认显示全部分支并自动定位到当前分支 HEAD；关闭「日志默认显示全部分支」时只显示当前分支。
            // 不再等待 `git status` 完成，与状态查询并行启动日志流。
            let (root, branches) = (self.git.root.clone(), self.default_log_branches());
            if let Some(view) = self.log_document_mut(id).and_then(|d| d.log.as_deref_mut()) {
                view.restart(root, branches);
            }
            self.seek_log_head(id);
            self.load_log(id);
        } else {
            self.flush_dirty_log();
        }
        self.sync_log_filter();
        self.set_focus(self.log_focus());
        self.relayout();
        self.leave_unshown_panel();
        self.request_redraw();
    }

    /// 从文件树打开指定仓库的日志。
    pub(in crate::app) fn git_show_log_for(&mut self, root: PathBuf) {
        self.git_set_root(Some(root.clone()));
        self.git_show_log();
        if self.log_view().is_some_and(|v| !v.repositories.is_empty()) {
            self.set_log_repositories(vec![root]);
        }
    }

    /// 打开日志标签并选中提交 `oid`（由逐行追溯的点击触发）。
    ///
    /// 该提交尚未读取时（被筛选掉或位于后续批次），清除筛选并从头读取，逐批读取直至读到该提交
    /// 后选中（见 `LogState::seek`）。
    pub(in crate::app) fn git_show_log_at(&mut self, oid: &str) {
        if let Some(root) = self.git.root.clone() {
            self.show_log_commit(root, oid, false);
        }
    }

    /// 打开日志标签并选中提交 `oid`（完整的提交号）：已列出时直接选中，否则清除筛选条件从头
    /// 读取，读取到后选中。
    ///
    /// `pin` 为真时把该提交固定在列表最前面（见 `LogQuery::pin`），用于任何分支都走不到、
    /// 因而不在日志中的提交。
    pub(super) fn show_log_commit(&mut self, root: PathBuf, oid: &str, pin: bool) {
        let (id, new) = self.open_log_document(log_title());
        self.set_focus(self.log_focus());
        self.clear_log_compare();
        let row = (self.log_document(id))
            .and_then(|d| d.log.as_deref())
            .filter(|view| !view.stale && !self.git.log.dirty.contains(&id))
            .and_then(|v| {
                v.commits.iter().position(|c| {
                    c.oid == oid && c.repository.as_deref().or(v.root.as_ref()) == Some(&root)
                })
            });
        match row {
            Some(row) if !new => self.select_log_row(row),
            _ => {
                self.git.log.restarted(id);
                if let Some(view) = self.log_document_mut(id).and_then(|d| d.log.as_deref_mut()) {
                    view.restart(Some(root), Vec::new());
                    view.query.pin = pin.then(|| oid.to_owned());
                    view.details = Some(Details {
                        oid: oid.to_owned(),
                        ..Details::default()
                    });
                }
                self.git.log.filter.set_text("");
                self.git.log.seek = Some((
                    id,
                    arrive::SeekTarget::Commit {
                        limit: usize::MAX,
                        key: CommitKey {
                            repository: None,
                            oid: oid.to_owned(),
                        },
                    },
                ));
                if let Some(doc) = self.log_document_mut(id) {
                    set_scroll_line(doc, 0.0);
                }
                self.load_log(id);
            }
        }
        self.relayout();
        self.request_redraw();
    }

    /// 在当前日志中一键定位并选中当前 `HEAD` 提交；不在已加载列表中时自动解析并查找。
    pub(in crate::app::git) fn locate_log_head(&mut self) {
        if let Some(row) = self.log_view().and_then(|v| {
            if v.repositories.is_empty() {
                return v.head_row();
            }
            let root = v.selected_root()?;
            v.commits
                .iter()
                .position(|c| c.repository.as_deref().is_some_and(|r| r == root) && c.is_head())
        }) {
            self.select_log_row(row);
        } else {
            self.go_to_log_revision("HEAD".to_owned());
        }
    }

    /// 打开「转到提交号、分支或标签」对话框。
    pub(in crate::app) fn open_go_to_revision(&mut self) {
        if self.active_log_root().is_none() && self.git.root.is_none() {
            self.flash(t!("git-not-a-repository"));
            return;
        }
        use crate::app::git::form::FormKind;
        self.show_form_dialog(
            FormKind::GoToRevision,
            TextField::default(),
            winc_layout::DialogPart::Branch,
        );
    }

    /// 在日志中转到 `revision`（提交号、分支名或标签名）：在后台解析成提交，之后选中它（见
    /// [`Self::show_log_commit`]）；任何分支都走不到的提交固定在最前面。无法解析时提示原因。
    pub(in crate::app) fn go_to_log_revision(&mut self, revision: String) {
        let Some(root) = self.active_log_root().map(Path::to_path_buf) else {
            return;
        };
        let Some((doc, generation)) = self
            .log_doc()
            .and_then(|d| Some((d.id, d.log.as_ref()?.generation())))
        else {
            return;
        };
        let sender = self.git.log.results.0.clone();
        self.spawn_git(UserEvent::GitLog, move |tool| {
            let result = tool.map_err(|e| unusable(&e)).and_then(|git| {
                let cancel = Cancel::default();
                let oid = git.resolve_revision(&root, &revision, &cancel)?;
                let listed = git.in_log(&root, &oid, &cancel).unwrap_or(false);
                Ok((oid, listed))
            });
            let _ = sender.send(Loaded::GoTo {
                doc,
                generation,
                root,
                revision,
                result,
            });
        });
    }

    /// 是否显示着日志：面板模式下 Git 面板显示着，编辑区模式下当前标签是日志。
    pub(crate) fn log_active(&self) -> bool {
        match self.git.panel.docked {
            true => self.git_panel_shown(),
            false => self.log_doc().is_some(),
        }
    }

    /// 在后台读取文档 `id` 的下一批提交。
    ///
    /// 正在读取或已全部读取时不做任何操作。
    pub(crate) fn load_log(&mut self, id: DocumentId) {
        let Some(view) = self
            .git
            .panel
            .doc_mut(&mut self.editor, id)
            .and_then(|d| d.log.as_deref_mut())
        else {
            return;
        };
        if view.complete || view.is_loading() {
            return;
        }
        let Some(root) = view.root.clone() else {
            return;
        };
        // 从头读取（刚打开、刷新、修改筛选）时，`LOADING_DELAY` 内不显示「正在读取」「正在刷新」。
        if view.stale || view.commits.is_empty() {
            self.git.log.list_waiting = Some(Instant::now() + LOADING_DELAY);
        }
        // 后台仍有重新读取之前发出的请求在运行时暂不发出，待其返回后再读取（同一时刻只运行一个）。
        // 该请求已经作废，取消它使其尽快返回。
        let Some(request) = view.begin() else {
            if let Some(cancel) = self.git.log.reading.get(&id) {
                cancel.cancel();
            }
            return;
        };
        let query = view.query.clone();
        let repositories = view.repositories.clone();
        let current_branch = self
            .git
            .status
            .as_ref()
            .filter(|_| self.git.root.as_deref() == Some(root.as_path()))
            .and_then(|s| match s.head.as_ref()? {
                winc_editor::git::Head::Branch(name) => Some(name.as_str()),
                _ => None,
            });
        let check_unmerged = request.skip == 0
            && repositories.is_empty()
            && !query.branches.is_empty()
            && query
                .branches
                .iter()
                .any(|b| b != "HEAD" && Some(b.as_str()) != current_branch);
        let sender = self.git.log.results.0.clone();
        // 从上一批的流继续读取；从头读取（`skip` 为 0）或已重新读取时新建流，旧的流随之结束。
        let held = self
            .git
            .log
            .streams
            .remove(&id)
            .filter(|(generation, _)| request.skip > 0 && *generation == request.generation)
            .map(|(_, stream)| stream);
        // 继续读取的流沿用它的取消句柄，新建的流换用新的。
        let cancel = match (&held, self.git.log.reading.get(&id)) {
            (Some(_), Some(cancel)) => cancel.clone(),
            _ => {
                let cancel = Cancel::default();
                self.git.log.reading.insert(id, cancel.clone());
                cancel
            }
        };
        self.spawn_git(UserEvent::GitLog, move |tool| {
            let started = Instant::now();
            let read = |git: Git| {
                let unmerged = if check_unmerged {
                    git.unmerged_commits(&root, &query.branches, &cancel).ok()
                } else {
                    None
                };
                let mut stream = match held {
                    Some(stream) => stream,
                    None => {
                        let mut stream =
                            RepositoryLog::open(&git, &root, &repositories, &query, &cancel)?;
                        let pinned = stream.take_pinned();
                        match (request.skip, pinned) {
                            // 按提交号找到的提交先交回：按说明筛选的 `git log` 可能要走完整段历史
                            // 才凑满第一批。
                            (0, Some(commit)) => {
                                let _ = sender.send(Loaded::Pinned {
                                    doc: id,
                                    generation: request.generation,
                                    commit: Box::new(commit),
                                });
                            }
                            (0, None) => {}
                            // 继续读取的流通常总会保留，缺失时新建流并跳过已读取的部分，其中
                            // 第一个是按提交号找到的提交。
                            (skip, pinned) => {
                                stream.next(skip - usize::from(pinned.is_some()))?;
                            }
                        }
                        stream
                    }
                };
                Ok((stream.next(request.max)?, stream, unmerged))
            };
            let (result, stream, unmerged) = match tool.map_err(|e| unusable(&e)).and_then(read) {
                Ok((commits, stream, unmerged)) => (Ok(commits), Some(stream), unmerged),
                Err(e) => (Err(e), None, None),
            };
            let elapsed = (request.skip == 0).then(|| started.elapsed());
            let _ = sender.send(Loaded::Commits {
                doc: id,
                generation: request.generation,
                result,
                stream,
                unmerged,
                elapsed,
            });
        });
    }

    /// 从头重新读取文档 `id` 的日志（`HEAD` 变化或点击「刷新」时）。
    pub(crate) fn reload_log(&mut self, id: DocumentId) {
        self.git.log.dirty.remove(&id);
        self.git.log.seek.take_if(|(doc, _)| *doc == id);
        let active = self.log_doc().is_some_and(|doc| doc.id == id);
        if let Some(view) = self.log_document_mut(id).and_then(|d| d.log.as_deref_mut()) {
            let selected = view.selected_key();
            let loaded = view.commits.len();
            view.reset();
            if active && let Some(key) = selected {
                // HEAD 切换、修改或变基后旧提交可能不可达：恢复选择时只在原有深度基础上多读
                // 至多一批（`BATCH`），避免切换分支后为了不可达的旧提交盲目拉满 10,000 条。
                let limit = if view.query.branches.iter().any(|b| b == "HEAD") {
                    loaded.max(winc_editor::git::log::BATCH)
                } else {
                    loaded
                        .saturating_add(winc_editor::git::log::BATCH)
                        .min(arrive::LOG_SEEK_LIMIT)
                };
                self.git.log.seek = Some((id, arrive::SeekTarget::Commit { key, limit }));
            } else if active && loaded == 0 {
                self.seek_log_head(id);
            }
            self.load_log(id);
        }
    }

    /// 刷新当前日志标签并重读仓库状态（提交、分支、工作树与未提交的更改），不访问远程仓库。
    pub(in crate::app) fn refresh_log(&mut self) {
        if let Some(root) = self.active_log_root().map(Path::to_path_buf) {
            self.git.log.invalidate_repo_cache(&root);
        }
        if let Some(id) = self.log_doc().map(|d| d.id) {
            self.git.log.refreshing = Some(id);
            self.reload_log(id);
        }
        // 列表上方的未提交更改、分支筛选与侧栏工作树来自仓库状态，因此同时刷新仓库状态。
        self.git_refresh();
    }

    /// 在后台为本地仓库 `root` 建立 Git `commit-graph` 索引。
    pub(in crate::app) fn build_git_commit_graph(&mut self, root: PathBuf) {
        if self.git.log.commit_graph_building.is_some() {
            return;
        }
        let cancel = Cancel::default();
        self.git.log.commit_graph_building = Some((root.clone(), cancel.clone()));
        let name = self.log_repository_name(&root);
        self.pin_notice(
            crate::app::NoticeKey::GitCommitGraph,
            t!("git-commit-graph-building", name = name.as_str()),
            crate::app::NoticeAction::CancelCommitGraph,
        );
        let sender = self.git.log.results.0.clone();
        self.spawn_git(UserEvent::GitLog, move |tool| {
            let result = tool
                .map_err(|e| unusable(&e))
                .and_then(|git| git.write_commit_graph(&root, &cancel));
            let _ = sender.send(Loaded::CommitGraph {
                root,
                cancel,
                result,
            });
        });
    }

    /// 取消正在后台进行的 `commit-graph` 索引建立。
    pub(in crate::app) fn cancel_git_commit_graph(&mut self) {
        if let Some((_, cancel)) = self.git.log.commit_graph_building.take() {
            cancel.cancel();
            self.dismiss_notice(crate::app::NoticeKey::GitCommitGraph);
        }
    }

    /// 当前正显示在界面的日志文档（面板收起或编辑区未切到日志标签时为 `None`）。
    pub(super) fn log_visible_doc(&self) -> Option<DocumentId> {
        (!self.git.panel.docked || self.git.panel.open)
            .then(|| self.log_doc().map(|d| d.id))
            .flatten()
    }

    /// 若当前可见的日志此前在隐藏期间被标脏，此时立即按需重拉。
    pub(in crate::app) fn flush_dirty_log(&mut self) {
        if self.git.log.dirty.is_empty() {
            return;
        }
        if let Some(id) = self.log_visible_doc()
            && self.git.log.dirty.remove(&id)
        {
            self.reload_log(id);
        }
    }

    /// 在当前仓库的 `HEAD` 或分支变化后重新读取它已打开的日志标签。
    ///
    /// 当前不可见的日志（面板收起或非当前标签）仅记为待刷新，待用户重新查看时再拉取，
    /// 避免大型仓库每次后台签出都在不可见状态下重扫日志。
    pub(in crate::app::git) fn reload_logs(&mut self) {
        let Some(root) = self.git.root.clone() else {
            return;
        };
        self.git.log.invalidate_repo_cache(&root);
        let ids: Vec<DocumentId> = self
            .log_documents()
            .filter(|d| d.log.as_deref().is_some_and(|v| v.roots().contains(&root)))
            .map(|d| d.id)
            .collect();
        let visible = self.log_visible_doc();
        for id in ids {
            if Some(id) == visible {
                self.reload_log(id);
            } else {
                self.git.log.dirty.insert(id);
            }
        }
    }

    /// 绘制时可见区域接近已读取的最后一个提交时，继续读取下一批。
    pub(crate) fn log_near_end(&mut self, id: DocumentId, last_visible: usize) {
        let near = self
            .log_document(id)
            .and_then(|d| d.log.as_deref())
            .is_some_and(|v| !v.complete && !v.stale && last_visible + PREFETCH >= v.commits.len());
        if near {
            self.load_log(id);
        }
    }

    /// 返回日志列表最上方「未提交的更改」一行显示的改动数；不显示该行时为 0。
    ///
    /// 工作区有改动时在 `HEAD` 上方增加一行，使未提交的改动在历史中有明确的位置；
    /// 筛选或查看文件历史时不显示。
    pub(crate) fn log_uncommitted(&self, view: &winc_editor::git::log::LogView) -> usize {
        if !view.repositories.is_empty() || view.query.filtered() || view.query.path.is_some() {
            return 0;
        }
        self.git.status.as_ref().map_or(0, |s| s.entries.len())
    }

    /// 返回当前日志标签中第一个提交的上沿到列表顶部的距离（不含滚动）。
    ///
    /// 距离为 [`LOG_LIST_PAD`]，显示「未提交的更改」一行时再加一行的高度。
    pub(crate) fn log_list_top(&self) -> f32 {
        let extra = self
            .log_doc()
            .and_then(|d| d.log.as_deref())
            .is_some_and(|v| self.log_uncommitted(v) > 0);
        LOG_LIST_PAD + if extra { self.fonts.line_height } else { 0.0 }
    }

    /// 选中当前日志标签中的第 `row` 个提交，使其在列表中可见，并在后台读取其详情。
    pub(crate) fn select_log_row(&mut self, row: usize) {
        let visible = ((self.log_parts().list.h - self.log_list_top()) / self.fonts.line_height)
            .floor()
            .max(1.0) as f64;
        let Some(doc) = self.git.panel.shown_mut(&mut self.editor) else {
            return;
        };
        let id = doc.id;
        let Some(view) = doc.log.as_deref_mut() else {
            return;
        };
        let Some(commit) = view.commits.get(row) else {
            return;
        };
        let (key, parent) = (commit.key(), commit.parents.first().cloned());
        if view
            .details
            .as_ref()
            .is_some_and(|old| old.repository != key.repository)
        {
            view.compare = None;
            view.compare_request += 1;
            view.previous = None;
        }
        self.git.log.file = None;
        self.git.log.open_first = None;
        view.selected = Some(row);
        view.anchor = None;
        view.marked.clear();
        // 已选中的文字属于上一个提交的详情，因此清除。
        self.git.log.text_sel = None;
        let same = view.details.as_ref().is_some_and(|d| d.matches(commit));
        if !same {
            view.details_scroll = 0.0;
        }
        if !same || view.details.as_ref().is_none_or(|d| d.files.is_none()) {
            match view.cached(&key) {
                Some(cached) => view.details = Some(cached.clone()),
                None => {
                    view.previous = view
                        .details
                        .take()
                        .filter(|d| d.files.is_some() && d.repository == key.repository);
                    view.details = Some(Details {
                        oid: key.oid.clone(),
                        repository: key.repository.clone(),
                        ..Details::default()
                    });
                    self.git.log.waiting = Some(Instant::now() + LOADING_DELAY);
                    self.fetch_log_details(id, key, parent);
                }
            }
        }
        self.prefetch_log_neighbours(id, row);
        self.schedule_log_branches(id);
        // 使选中行可见：位于屏幕外时滚动到距顶部三行处，紧邻边缘时滚动一行。
        let row = row as f64;
        if let Some(doc) = self.log_doc_mut() {
            if row < doc.scroll_line {
                set_scroll_line(doc, row);
            } else if row + 1.0 > doc.scroll_line + visible {
                set_scroll_line(doc, row + 1.0 - visible);
            }
        }
        self.clamp_log_scroll();
        self.request_redraw();
    }

    /// 预取第 `row` 个提交前后各一个提交的详情（缓存中没有且未在读取的）。
    ///
    /// 键盘上下移动到这些提交时详情即可立即显示，不会先出现空白。
    fn prefetch_log_neighbours(&mut self, id: DocumentId, row: usize) {
        let Some(view) = self.log_document(id).and_then(|d| d.log.as_deref()) else {
            return;
        };
        let wanted: Vec<(CommitKey, Option<String>)> = [row.checked_sub(1), Some(row + 1)]
            .into_iter()
            .flatten()
            .filter_map(|i| view.commits.get(i))
            .map(|c| (c.key(), c.parents.first().cloned()))
            .filter(|(key, _)| view.cached(key).is_none())
            .collect();
        for (key, parent) in wanted {
            self.fetch_log_details(id, key, parent);
        }
    }

    pub(super) fn fetch_log_details(
        &mut self,
        id: DocumentId,
        key: CommitKey,
        parent: Option<String>,
    ) {
        let Some(view) = self.log_document(id).and_then(|d| d.log.as_deref()) else {
            return;
        };
        let Some(root) = key
            .repository
            .as_deref()
            .cloned()
            .or_else(|| view.root.clone())
        else {
            return;
        };
        let generation = view.generation();
        let rewritten = view.query.rewrites_parents();
        if !self.git.log.fetching.insert((id, generation, key.clone())) {
            return;
        }
        let oid = key.oid.clone();
        let sender = self.git.log.results.0.clone();
        self.spawn_git(UserEvent::GitLog, move |tool| {
            let cancel = Cancel::default();
            let (message, files, base) = match tool {
                Ok(git) => {
                    let base = match rewritten {
                        true => git
                            .resolve_revision(&root, &format!("{oid}^1"), &cancel)
                            .ok(),
                        false => parent,
                    };
                    (
                        git.commit_message(&root, &oid, &cancel),
                        git.commit_files(&root, base.as_deref(), &oid, &cancel),
                        base,
                    )
                }
                Err(e) => (Err(unusable(&e)), Err(String::new()), None),
            };
            let _ = sender.send(Loaded::Details {
                doc: id,
                generation,
                key,
                message,
                files,
                base,
            });
        });
    }
}
