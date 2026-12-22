//! 日志标签接收后台返回的结果：一批提交、详情、所在分支、比较的文件、差异和补丁。

use super::*;
use crate::app::NoticeKind;

/// 点击尚未读取到的父提交或提交图连线时，最多再读取的提交数（个）。
///
/// 有约束：每批取已读取的条数（见 [`winc_editor::git::log::BATCH`]），从第一批起再读约五批即达到
/// 上限；更远的提交用「转到修订版」直接定位。
pub(super) const LOG_SEEK_LIMIT: usize = 10_000;

/// 自动读取更多历史以定位提交的目标。
#[derive(Debug, Clone)]
pub(super) enum SeekTarget {
    /// 转到指定提交。刷新跟随 HEAD 的日志时只恢复到原来读过的深度。
    Commit { key: CommitKey, limit: usize },
    /// 点击父提交或提交图连线后定位，读取到 `limit` 个提交时放弃。
    Bounded { goal: SeekGoal, limit: usize },
}

/// 点击父提交或提交图连线后要定位的提交。
#[derive(Debug, Clone)]
pub(in crate::app) enum SeekGoal {
    /// 父提交（完整提交号）。
    Parent(CommitKey),
    /// 第 `row` 行的提交图连线 `line` 向下走到的提交。
    Line { row: usize, line: u32 },
}

impl SeekGoal {
    /// 目标在 `view` 中的行号；尚未读取到时为 `None`。
    fn row_in(&self, view: &winc_editor::git::log::LogView) -> Option<usize> {
        match self {
            SeekGoal::Parent(key) => view.commits.iter().position(|c| key.matches(c)),
            SeekGoal::Line { row, line } => details::log_line_target_in(view, *row, *line),
        }
    }

    /// 读取完或达到上限仍未找到目标时的说明。
    fn missing(&self) -> &'static str {
        match self {
            SeekGoal::Parent(_) => t!("git-log-parent-not-loaded"),
            SeekGoal::Line { .. } => t!("git-log-target-not-loaded"),
        }
    }
}

impl App {
    /// 当前日志标签是否正在为父提交或提交图连线读取更多历史；进度显示在标题栏。
    pub(crate) fn log_seeking(&self) -> bool {
        let Some(id) = self.log_doc().map(|d| d.id) else {
            return false;
        };
        matches!(self.git.log.seek, Some((doc, SeekTarget::Bounded { .. })) if doc == id)
    }

    /// 取消当前日志标签中为父提交或提交图连线读取更多历史。
    pub(super) fn cancel_log_seek(&mut self) {
        if self.log_seeking() {
            self.git.log.seek = None;
        }
    }

    /// 读取更多历史，直到找到 `goal` 后跳转过去，或再读取 `max_extra` 个提交仍未找到时放弃。
    pub(in crate::app) fn seek_log(&mut self, goal: SeekGoal, max_extra: usize) {
        let Some((id, count, complete)) = self.log_doc().and_then(|d| {
            let v = d.log.as_deref()?;
            Some((d.id, v.commits.len(), v.complete))
        }) else {
            return;
        };
        if complete {
            self.flash(goal.missing());
            return;
        }
        let limit = count.saturating_add(max_extra);
        self.git.log.seek = Some((id, SeekTarget::Bounded { goal, limit }));
        self.load_log(id);
        self.request_redraw();
    }

    /// 接收后台返回的结果。
    pub(in crate::app) fn poll_log(&mut self) {
        while let Ok(loaded) = self.git.log.results.1.try_recv() {
            match loaded {
                Loaded::Choices { cancel, result } => {
                    if !cancel.is_cancelled() {
                        self.log_choices_arrived(result);
                    }
                }
                Loaded::GoTo {
                    doc,
                    generation,
                    root,
                    revision,
                    result,
                } => {
                    if self.log_doc().is_none_or(|d| d.id != doc)
                        || self.log_view().is_none_or(|v| {
                            v.generation() != generation || v.selected_root() != Some(&root)
                        })
                    {
                        continue;
                    }
                    match result {
                        Ok((oid, listed)) => self.show_log_commit(root, &oid, !listed),
                        Err(error) => {
                            self.notify(
                                NoticeKind::Error,
                                t!("git-go-to-failed", revision = revision, error = error),
                            );
                        }
                    }
                }
                Loaded::Commits {
                    doc,
                    generation,
                    result,
                    stream,
                } => self.log_commits_arrived(doc, generation, result, stream),
                Loaded::Pinned {
                    doc,
                    generation,
                    commit,
                } => {
                    let view = self.git.panel.doc_mut(&mut self.editor, doc);
                    let Some(view) = view.and_then(|d| d.log.as_deref_mut()) else {
                        continue;
                    };
                    // 重取之前选中的是另一个提交时，等其余提交到达后再选中：它可能在其中。
                    let other = view.details.as_ref().is_some_and(|d| d.oid != commit.oid);
                    if let Arrival::Applied { first } = view.finish_pinned(generation, *commit) {
                        self.log_batch_applied(doc, first && !other);
                    }
                }
                Loaded::Details {
                    doc,
                    generation,
                    key,
                    message,
                    files,
                    base,
                } => {
                    self.git
                        .log
                        .fetching
                        .remove(&(doc, generation, key.clone()));
                    let oid = key.oid.clone();
                    let Some(view) = self
                        .log_document_mut(doc)
                        .and_then(|d| d.log.as_deref_mut())
                        .filter(|v| v.generation() == generation)
                    else {
                        continue;
                    };
                    let error = message.as_ref().err().or(files.as_ref().err()).cloned();
                    let mut files = files.unwrap_or_default();
                    // 文件历史中查看的文件排在最前，回车即打开该文件；重命名过的文件按文件名匹配。
                    if let Some(path) = &view.query.path {
                        let name = path.file_name();
                        let at = files
                            .iter()
                            .position(|f| &f.path == path)
                            .or_else(|| files.iter().position(|f| f.path.file_name() == name));
                        if let Some(at) = at {
                            let file = files.remove(at);
                            files.insert(0, file);
                        }
                    }
                    // 包含它的分支可能先查到了，记在占位的详情上：换上取回的详情时留着。
                    let prior = (view.details.iter().chain(view.cached(&key)))
                        .find(|d| d.oid == oid && d.repository == key.repository);
                    let details = Details {
                        oid: oid.clone(),
                        repository: key.repository.clone(),
                        branches_failed: prior.is_some_and(|d| d.branches_failed),
                        message: message.ok(),
                        files: Some(files),
                        error,
                        branches: prior.and_then(|d| d.branches.clone()),
                        base,
                    };
                    // 出错的详情不缓存，下次选中时重新读取。
                    if details.error.is_none() {
                        view.remember(details.clone());
                    }
                    // 合并查看的几个提交里有它：记下它改动的文件，取齐了就合并。
                    let merged = self.add_merged_part(doc, &details);
                    // 预取的详情（不属于选中的提交）只写入缓存。
                    let shown = (self.log_document_mut(doc))
                        .and_then(|d| d.log.as_deref_mut())
                        .and_then(|view| view.details.as_mut())
                        .filter(|d| d.oid == oid && d.repository == key.repository);
                    let Some(shown) = shown else {
                        if merged {
                            self.git.log.waiting = None;
                        }
                        continue;
                    };
                    *shown = details;
                    self.git.log.waiting = None;
                    if self.git.log.open_first.as_ref() == Some(&key)
                        && self.log_doc().is_some_and(|d| d.id == doc)
                    {
                        self.git.log.open_first = None;
                        if let Some(first) = self.log_first_file() {
                            self.open_log_file(first);
                        }
                    }
                }
                Loaded::LocalDiff { title, view } => match view {
                    Ok(mut view) => {
                        let editable = self.bind_diff_worktree_path(&mut view);
                        let index = self.editor.show_diff(&title, *view);
                        if editable {
                            self.sync_diff_source(index);
                        }
                        self.set_focus(Focus::Editor);
                        self.relayout();
                    }
                    Err(e) => self.notify(NoticeKind::Error, e),
                },
                Loaded::Patch { oid, result } => match result {
                    Ok(patch) => {
                        self.set_clipboard(patch, false);
                        self.flash(t!("git-log-copied-patch", commit = short(&oid)));
                    }
                    Err(e) => self.notify(NoticeKind::Error, t!("git-log-patch-failed", error = e)),
                },
                Loaded::Restored {
                    root,
                    path,
                    rev,
                    result,
                } => match result {
                    Ok(()) => {
                        self.files_created(vec![path.clone()]);
                        self.sync_documents(|p| p == path.as_path());
                        if self.git.root.as_deref() == Some(root.as_path()) {
                            self.git_refresh_status();
                        } else {
                            self.git_read_summaries();
                        }
                        let name = winc_editor::display_name(&path).into_owned();
                        self.flash(t!(
                            "git-log-file-restored",
                            name = name.as_str(),
                            rev = short(&rev)
                        ));
                    }
                    Err(e) => self.notify(
                        NoticeKind::Error,
                        t!("git-log-file-restore-failed", error = e),
                    ),
                },
                Loaded::Branches {
                    doc,
                    generation,
                    key,
                    result,
                } => {
                    self.git
                        .log
                        .branches_fetching
                        .remove(&(doc, generation, key.clone()));
                    let view = self
                        .log_document_mut(doc)
                        .and_then(|d| d.log.as_deref_mut());
                    if let Some(view) = view.filter(|v| v.generation() == generation) {
                        view.set_branches(&key, result.as_deref().map_err(|_| ()));
                    }
                }
                Loaded::Compare {
                    doc,
                    request,
                    files,
                } => {
                    let Some(compare) = self
                        .git
                        .panel
                        .doc_mut(&mut self.editor, doc)
                        .and_then(|d| d.log.as_deref_mut())
                        .filter(|v| v.compare_request == request)
                        .and_then(|v| v.compare.as_mut())
                    else {
                        continue;
                    };
                    self.git.log.waiting = None;
                    match files {
                        Ok(files) => compare.files = Some(files),
                        Err(e) => {
                            compare.files = Some(Vec::new());
                            compare.error = Some(e);
                        }
                    }
                }
                Loaded::MergedLines {
                    doc,
                    request,
                    result,
                } => self.apply_merged_lines(doc, request, result),
                Loaded::CompareRevision {
                    doc,
                    request,
                    revision,
                    result,
                } => {
                    let Some(view) = self
                        .log_document_mut(doc)
                        .and_then(|d| d.log.as_deref_mut())
                        .filter(|view| view.compare_request == request)
                    else {
                        continue;
                    };
                    // 无法解析或读取失败时只提示原因，日志保持原样。
                    match result {
                        Ok(compare) => {
                            view.compare_request += 1;
                            view.compare = Some(*compare);
                            view.details_scroll = 0.0;
                            self.git.log.file = None;
                            self.git.log.waiting = None;
                        }
                        Err(error) => self.notify(
                            NoticeKind::Error,
                            t!("git-compare-failed", revision = revision, error = error),
                        ),
                    }
                }
                Loaded::Diff { request, .. } if request != self.git.log.diff_request => {}
                // 等待结果期间关掉了那个仓库的日志：不在此处打开标签。
                Loaded::Diff { source, .. } if !self.log_open_in(&source.root) => {}
                Loaded::Diff {
                    source,
                    file,
                    title,
                    view,
                    ..
                } => match view {
                    Ok(prepared) => {
                        let (mut view, review) = match prepared {
                            Prepared::Diff(view) => (view, None),
                            Prepared::Review(view, review) => (view, Some(review)),
                        };
                        // 标题栏上方写明是哪个提交；侧栏仍是工作区的改动，不换成这个提交的文件。
                        view.banner = Some(winc_editor::diff_view::DiffBanner {
                            version: source.version(file),
                            subject: source.subject.clone(),
                            detail: source.detail.clone(),
                        });
                        let editable = self.bind_diff_worktree_path(&mut view);
                        // 上一个文件的三栏审阅先交还差异，标签才能按差异标签复用。
                        self.end_merge_review();
                        let index =
                            self.editor
                                .show_diff_in(self.git.log.preview, &title, *view, None);
                        if editable {
                            self.sync_diff_source(index);
                        }
                        let id = self.editor.documents[index].id;
                        self.git.log.preview = Some(id);
                        // 合并提交里两个父提交都改过的文件：放得下时改为三栏审阅。
                        if let Some(review) = review {
                            self.open_merge_review(*review, id);
                        }
                        self.select_log_diff(source, file);
                        self.sync_log_files_panel();
                        self.reveal_log_files_selected();
                        self.relayout();
                        self.clamp_scroll();
                        self.land_diff_file();
                    }
                    Err(e) => {
                        self.diff.land = None;
                        self.flash(e);
                    }
                },
            }
        }
        self.request_redraw();
    }

    /// 若差异右侧指向工作区文件，规范化其路径并返回 `true`（可编辑）。
    fn bind_diff_worktree_path(&self, view: &mut DiffView) -> bool {
        if let Some(path) = view.new.path.as_deref() {
            view.new.path = Some(self.editor.document_path(path));
            true
        } else {
            false
        }
    }

    fn log_commits_arrived(
        &mut self,
        doc: DocumentId,
        generation: u64,
        result: Result<Vec<Commit>, String>,
        stream: Option<RepositoryLog>,
    ) {
        let Some(view) = self
            .git
            .panel
            .doc_mut(&mut self.editor, doc)
            .and_then(|d| d.log.as_deref_mut())
        else {
            return;
        };
        let arrival = view.finish(generation, result);
        // 结果已应用且尚未读取完毕时保留流，用于读取下一批；其余情况（作废、读取完毕、出错）移除。
        if let (Arrival::Applied { .. }, false, Some(stream)) = (arrival, view.complete, stream) {
            self.git.log.streams.insert(doc, (generation, stream));
        }
        match arrival {
            Arrival::Applied { first } => self.log_batch_applied(doc, first),
            Arrival::Dropped => {}
            Arrival::Refetch => self.load_log(doc),
        }
    }

    /// 文档 `doc` 的日志接上了一批提交（`first` 为重取之后的第一批）：处理等待定位的目标，
    /// 第一批到达时选中提交。
    fn log_batch_applied(&mut self, doc: DocumentId, first: bool) {
        let Some(view) = self
            .git
            .panel
            .doc_mut(&mut self.editor, doc)
            .and_then(|d| d.log.as_deref_mut())
        else {
            return;
        };
        // 处理等待定位的目标：逐行追溯按提交号查找，父提交与提交图连线在上限内继续读取。
        let seek = self
            .git
            .log
            .seek
            .take_if(|(id, _)| *id == doc)
            .map(|(_, target)| target);
        let found = match seek {
            Some(SeekTarget::Commit { key, limit }) => {
                let row = view.commits.iter().position(|c| key.matches(c));
                if row.is_none() && !view.complete && view.commits.len() < limit {
                    self.git.log.seek = Some((doc, SeekTarget::Commit { key, limit }));
                    self.load_log(doc);
                    return;
                }
                row
            }
            Some(SeekTarget::Bounded { goal, limit }) => {
                if let Some(row) = goal.row_in(view) {
                    if self.log_doc().is_some_and(|d| d.id == doc) {
                        // 沿连线跳转与直接点击连线一样，先退出比较。
                        if matches!(goal, SeekGoal::Line { .. }) {
                            self.clear_log_compare();
                        }
                        self.jump_log_row(row);
                    }
                    return;
                }
                if view.complete || view.commits.len() >= limit {
                    self.flash(goal.missing());
                    return;
                }
                self.git.log.seek = Some((doc, SeekTarget::Bounded { goal, limit }));
                self.load_log(doc);
                return;
            }
            None if !first || view.selected.is_some() => return,
            None => None,
        };
        // 优先选中定位目标，再尝试保留原来的详情，最后回到 HEAD 或第一行。
        let row = found
            .or_else(|| {
                let key = view.details.as_ref()?.key();
                view.commits.iter().position(|c| key.matches(c))
            })
            .or_else(|| view.head_row())
            .or((!view.commits.is_empty()).then_some(0));
        // 保留详情：仍是同一提交时（刷新、`HEAD` 变化）无需重新读取，详情一栏不闪烁。
        let failed = view.error.is_some();
        let active = self.log_doc().is_some_and(|d| d.id == doc);
        if let Some(row) = row
            && active
        {
            self.select_log_row(row);
        }
        if self.git.log.refreshing == Some(doc) {
            self.git.log.refreshing = None;
            if !failed {
                self.flash(t!("git-log-refreshed"));
            }
        }
    }
}
