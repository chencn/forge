//! 暂存与取消暂存：勾选框读写暂存区。
//!
//! 界面先按操作的结果更新，命令在后台按顺序逐个执行；全部写完后重新读取状态。

use winc_core::diff::{LineHunk, StageLine, drop_hunk, line_hunks, stage, take_hunk, unstage};
use winc_editor::format::Cancel;
use winc_editor::git::Change;

use super::*;
use crate::app::NoticeKind;
use crate::app::git::DiffKind;
use crate::app::git::diffs::strip_bom;
use crate::app::input::context_menu::MenuEntry;

/// 要暂存的文件：磁盘上存在的文件，以及要移出暂存区的已删除文件和改名前的路径。
#[derive(Debug, Default)]
pub(super) struct StagePaths {
    pub(super) files: Vec<PathBuf>,
    pub(super) deleted: Vec<PathBuf>,
}

impl StagePaths {
    /// 记录暂存 `entry` 时涉及的路径。
    pub(super) fn push(&mut self, entry: &Entry) {
        if entry.unstaged == Some(Change::Deleted) {
            self.deleted.push(entry.path.clone());
        } else {
            self.files.push(entry.path.clone());
        }
        self.deleted.extend(entry.unstaged_from().cloned());
    }

    /// 是否没有任何路径。
    pub(super) fn is_empty(&self) -> bool {
        self.files.is_empty() && self.deleted.is_empty()
    }

    /// 写入仓库 `root` 的暂存区。
    pub(super) fn stage(&self, git: &Git, root: &Path) -> Result<(), String> {
        if !self.files.is_empty() {
            git.stage(root, &self.files)?;
        }
        git.stage_deletions(root, &self.deleted)
    }
}

/// 写入暂存区的一步操作。
pub(super) enum StageJob {
    /// 把这些文件的当前状态加入暂存区。
    Add(StagePaths),
    /// 把这些文件移出暂存区。
    Remove(Vec<PathBuf>),
    /// 暂存（`on` 为真）或取消暂存文件 `path` 的一段改动 `hunk`，或者其中的一行 `line`。
    Part {
        /// 文件的路径。
        path: PathBuf,
        /// 改名前的路径。
        from: Option<PathBuf>,
        /// 差异 `kind` 中的一段改动。
        hunk: LineHunk,
        /// 只操作其中这一行；整段时为 `None`。
        line: Option<StageLine>,
        /// 暂存还是取消暂存。
        on: bool,
        /// `hunk` 所在的差异：分开显示时它是「暂存区 ↔ 工作区」或「上次提交 ↔ 暂存区」的一段。
        kind: DiffKind,
        /// 计算 `hunk` 时使用的缩进启发式开关。
        indent_heuristic: bool,
    },
}

impl App {
    /// 提交时没有暂存任何内容（[`CommitScope::All`]）：先暂存全部更改，写入后继续提交；配置项
    /// `git.confirmCommitAll` 不为 `false` 时先询问。返回是否已接手这次提交。
    pub(super) fn stage_all_first(&mut self) -> bool {
        let state = self.git.commit.stage_all;
        let wanted = matches!(self.commit_scope(), Some(CommitScope::All(_)))
            && !self.git.commit.message_unwritten()
            && (self.git.status.as_ref()).is_some_and(|s| s.unresolved.is_empty());
        if !wanted || state == StageAll::Done {
            return false;
        }
        if state != StageAll::Agreed && self.config.git_confirm_commit_all != Some(false) {
            self.ask_stage_all();
            return true;
        }
        let entries = self.git.status.iter().flat_map(|s| &s.entries);
        let paths: Vec<PathBuf> = (entries.filter(|e| stages_disk_content(e)))
            .map(|e| e.path.clone())
            .collect();
        // 暂存的是磁盘上的内容：编辑器中未保存的修改先保存。
        if self.save_dirty_documents(&paths) {
            self.git.commit.stage_all = StageAll::Done;
            self.git.commit.commit_queued = true;
            self.stage_all(true);
        }
        true
    }

    /// 询问是否暂存全部更改并提交，写明文件数和其中未跟踪的文件数。
    fn ask_stage_all(&mut self) {
        let entries = self.git.status.iter().flat_map(|s| &s.entries);
        let (untracked, tracked): (Vec<&Entry>, Vec<&Entry>) =
            (entries.filter(|e| !e.conflicted())).partition(|e| e.untracked());
        let count = untracked.len() + tracked.len();
        let detail = match untracked.len() {
            0 => t!("git-commit-stage-all-detail", count = count),
            untracked => t!(
                "git-commit-stage-all-detail-untracked",
                count = count,
                untracked = untracked
            ),
        };
        let buttons = vec![
            AlertButton::new(t!("git-commit-stage-all-button")),
            AlertButton::cancel(t!("common-cancel")),
        ];
        let message = t!("git-commit-stage-all-confirm");
        let never = Some((t!("common-dont-ask"), false));
        if self.show_alert(message, &detail, buttons, never, |choice, never| {
            Some(UserEvent::GitCommitStageAll(choice == 0, never))
        }) {
            self.git.commit.stage_all = StageAll::Asking;
        }
    }

    /// 暂存全部的确认框选了 `ok`（暂存并提交）或取消；`never` 为勾选了「不再询问」。
    pub(in crate::app) fn stage_all_confirmed(&mut self, ok: bool, never: bool) {
        if !ok {
            self.git.commit.drop_push_intent();
            return;
        }
        if never {
            self.config.git_confirm_commit_all = Some(false);
            self.save_config();
        }
        self.git.commit.stage_all = StageAll::Agreed;
        self.git_commit_resumed();
    }

    /// 「提交并推送」「提交并同步」的确认框已经说明要暂存全部更改（`stated`）时，不再询问。
    pub(in crate::app) fn agree_stage_all(&mut self, stated: bool) {
        if stated {
            self.git.commit.stage_all = StageAll::Agreed;
        }
    }

    /// 暂存（`on` 为真）或取消暂存 `paths` 中的文件：勾选框立即变化，命令在后台执行。
    ///
    /// 已经处于该状态的文件跳过；仍有冲突标记的文件不暂存，否则 `git` 将其视为已解决。
    /// 暂存前先保存这些文件在编辑器中未保存的修改，有一个保存失败时都不暂存。
    pub(in crate::app) fn stage_paths(&mut self, paths: &[PathBuf], on: bool) {
        let Some(status) = self.git.status.as_ref() else {
            return;
        };
        // 暂存整个目录、全部暂存时路径成千上万：按集合查找，不逐条比较。
        let wanted: HashSet<&PathBuf> = paths.iter().collect();
        if on {
            let unsaved: Vec<PathBuf> = (status.entries.iter())
                .filter(|e| wanted.contains(&e.path) && stages_disk_content(e))
                .filter(|e| !(e.conflicted() && status.unresolved.contains(&e.path)))
                .map(|e| e.path.clone())
                .collect();
            if !self.save_dirty_documents(&unsaved) {
                return;
            }
        }
        let Some(status) = self.git.status.as_mut() else {
            return;
        };
        let mut touched = StagePaths::default();
        let mut unresolved = 0;
        for entry in (status.entries.iter_mut()).filter(|e| wanted.contains(&e.path)) {
            let pending = on && entry.unstaged.is_some();
            if pending && entry.conflicted() && status.unresolved.contains(&entry.path) {
                unresolved += 1;
                continue;
            }
            flip_staged(entry, on, &mut touched);
        }
        if unresolved > 0 {
            self.flash(t!("git-commit-unresolved-conflicts", count = unresolved));
        }
        if touched.is_empty() {
            return;
        }
        for path in touched.files.iter().chain(&touched.deleted) {
            self.git.commit.index.remove(path);
        }
        let job = if on {
            StageJob::Add(touched)
        } else {
            StageJob::Remove(touched.files)
        };
        self.push_staging(job);
    }

    /// 暂存（`on` 为真）或取消暂存文件 `entry` 的一段改动 `hunk`，或者其中的一行 `line`。
    ///
    /// `texts` 是上次提交、暂存区、工作区三份文本，界面据此先行更新；后台按磁盘上的内容重新计算。
    pub(in crate::app) fn stage_part(
        &mut self,
        entry: &Entry,
        texts: [&str; 3],
        (hunk, line): (LineHunk, Option<StageLine>),
        on: bool,
    ) {
        let [head, index, work] = texts;
        let indent_heuristic = self.editor.diff_indent_heuristic;
        let next = if on {
            stage(head, index, work, indent_heuristic, &hunk, line)
        } else {
            unstage(head, index, work, indent_heuristic, &hunk, line)
        };
        if next == index {
            return;
        }
        let Some(status) = self.git.status.as_mut() else {
            return;
        };
        let Some(shown) = status.entries.iter_mut().find(|e| e.path == entry.path) else {
            return;
        };
        // `HEAD` 中没有的文件：暂存区中有内容时是新增，全部取消暂存后恢复为未跟踪。
        let fresh = entry.untracked() || entry.staged == Some(Change::Added);
        let staged = !line_hunks(head, &next).is_empty();
        let unstaged = !line_hunks(&next, work).is_empty();
        shown.staged = match (staged, fresh) {
            (false, _) => None,
            (true, true) => Some(Change::Added),
            (true, false) => Some(Change::Modified),
        };
        shown.unstaged = match (unstaged, fresh && !staged) {
            (_, true) => Some(Change::Untracked),
            (true, false) => Some(Change::Modified),
            (false, false) => None,
        };
        self.git
            .commit
            .set_index_text(entry.path.clone(), Some(next));
        let (path, from) = (entry.path.clone(), entry.from.clone());
        self.push_staging(StageJob::Part {
            path,
            from,
            hunk,
            line,
            on,
            kind: DiffKind::Whole,
            indent_heuristic,
        });
    }

    /// 分开显示时，在「更改」中暂存、在「暂存的更改」中取消暂存当前差异的一处改动 `hunk`（`line`
    /// 不为 `None` 时只操作其中这一行）。
    ///
    /// 差异随即按新的暂存区重新比较，这一处移到另一种差异中；暂存区在后台写入。
    pub(in crate::app) fn toggle_split_part(
        &mut self,
        entry: &Entry,
        (hunk, line): (LineHunk, Option<StageLine>),
        kind: DiffKind,
    ) {
        let Some(index) = self.editor.active else {
            return;
        };
        let Some(view) = self.editor.documents[index].diff.as_deref_mut() else {
            return;
        };
        let (old, new) = (view.old.text.to_string(), view.new.text.to_string());
        let indent_heuristic = view.indent_heuristic();
        let staging = kind == DiffKind::Unstaged;
        let next = if staging {
            take_hunk(&old, &new, indent_heuristic, &hunk, line)
        } else {
            drop_hunk(&old, &new, indent_heuristic, &hunk, line)
        };
        // 暂存区是「更改」的左侧、「暂存的更改」的右侧。
        let current = if staging { &old } else { &new };
        if next == *current {
            return;
        }
        let rope = ropey::Rope::from_str(&next);
        if staging {
            view.set_old_text(rope);
        } else {
            view.set_new_text(rope);
        }
        self.stage_split_part(entry, [&old, &new], next, (hunk, line), kind);
        self.clamp_scroll();
        self.request_redraw();
    }

    /// 分开显示时暂存（`kind` 为「更改」）或取消暂存（「暂存的更改」）一段改动 `hunk` 或其中的
    /// 一行 `line`；`texts` 是差异左右两侧的文本，`next` 是之后暂存区的内容。
    ///
    /// 列表中文件所在的组先按结果更新，暂存区在后台按磁盘上的内容重新计算后写入。
    pub(in crate::app) fn stage_split_part(
        &mut self,
        entry: &Entry,
        [old, new]: [&str; 2],
        next: String,
        (hunk, line): (LineHunk, Option<StageLine>),
        kind: DiffKind,
    ) {
        let on = kind == DiffKind::Unstaged;
        let Some(status) = self.git.status.as_mut() else {
            return;
        };
        let Some(shown) = status.entries.iter_mut().find(|e| e.path == entry.path) else {
            return;
        };
        // 「更改」的右侧是工作区，「暂存的更改」的左侧是上次提交。
        let fresh = entry.untracked() || entry.staged == Some(Change::Added);
        let added = if fresh {
            Change::Added
        } else {
            Change::Modified
        };
        if on {
            shown.staged = Some(added);
            shown.unstaged = (!line_hunks(&next, new).is_empty()).then_some(Change::Modified);
        } else {
            let staged = !line_hunks(old, &next).is_empty();
            shown.staged = staged.then_some(added);
            let untracked = fresh && !staged;
            shown.unstaged = Some(if untracked {
                Change::Untracked
            } else {
                Change::Modified
            });
        }
        self.git
            .commit
            .set_index_text(entry.path.clone(), Some(next));
        let (path, from) = (entry.path.clone(), entry.from.clone());
        let indent_heuristic = self.editor.diff_indent_heuristic;
        self.push_staging(StageJob::Part {
            path,
            from,
            hunk,
            line,
            on,
            kind,
            indent_heuristic,
        });
    }

    /// 打开或关闭暂存区视图：与设置中「Git」一页的「显示暂存区」是同一项（`git.stagingArea`）。
    pub(in crate::app) fn toggle_staging_area(&mut self) {
        self.settings_toggle(winc_layout::Setting::GitStagingArea);
    }

    /// 按设置使提交视图成为暂存区视图或勾选式。
    ///
    /// 两种方式的记录互不相通：切换后勾选回到默认，暂存区中已有的内容不变。
    pub(in crate::app) fn apply_staging_view(&mut self) {
        let on = self.config.git_staging_area == Some(true);
        self.git.commit.set_staging(on);
        if !on && let Some(root) = self.git.root.clone() {
            self.git.commit.restore_picks_for(&root);
        }
        self.sync_index_texts();
        // 没有选过「显示全部仓库」时它随样式开关：换到列出其他仓库的样式后读它们的状态。
        if self.commit_shows_others() {
            self.git_read_summaries();
        }
        self.git.commit.scroll = self.git.commit.scroll.min(self.commit_max_scroll());
        self.request_redraw();
    }

    /// 暂存（`on` 为真）或取消暂存全部更改。
    ///
    /// 暂存时，暂存区视图中为「更改」的全部文件，勾选式下不含未跟踪的文件。
    pub(in crate::app) fn stage_all(&mut self, on: bool) {
        let staging = self.git.commit.staging();
        let entries = self.git.status.iter().flat_map(|s| &s.entries);
        let paths: Vec<PathBuf> = entries
            .filter(|e| match (on, staging) {
                (true, true) => CommitGroup::Changes.holds(e, true),
                (true, false) => !e.untracked(),
                (false, _) => e.staged.is_some(),
            })
            .map(|e| e.path.clone())
            .collect();
        self.stage_paths(&paths, on);
    }

    /// 暂存当前标签中的文件（差异标签取其对应的文件）；该文件没有更改时在状态栏说明。
    pub(in crate::app) fn stage_current_file(&mut self) {
        let path = self.editor.active().and_then(|doc| {
            let diff = doc.diff.as_deref().and_then(|view| view.repo_path.clone());
            diff.or_else(|| doc.path.clone())
        });
        let changed = |path: &PathBuf| {
            let mut entries = self.git.status.iter().flat_map(|s| &s.entries);
            entries.any(|e| e.path == *path && e.unstaged.is_some())
        };
        match path.filter(changed) {
            Some(path) => self.stage_paths(&[path], true),
            None => self.flash(t!("git-stage-nothing")),
        }
    }

    /// 返回文件树、标签的右键菜单中针对文件 `path` 的更改的几项：回滚，暂存区视图中另有暂存、
    /// 取消暂存。
    ///
    /// 该文件没有更改时为空；没有暂存内容的文件没有「取消暂存」，已全部暂存的文件没有「暂存」，
    /// 暂存区视图中也没有「回滚」（只放弃未暂存的更改）。
    pub(in crate::app) fn git_change_items(&self, path: &Path) -> Vec<MenuEntry> {
        let mut entries = self.git.status.iter().flat_map(|s| &s.entries);
        let Some(entry) = entries.find(|e| e.path == path) else {
            return Vec::new();
        };
        let mut items = Vec::new();
        // 变更列表模式沿用 IDEA 习惯：未跟踪文件提供「添加到 Git」，有更改文件提供「提交文件…」；
        // 暂存区视图沿用 VS Code 习惯：由 `change_items` 提供「暂存 / 取消暂存 / 回滚」。
        if !self.git.commit.staging() {
            if entry.untracked() {
                items.push(MenuEntry::Item(MenuCommand::GitAddFile, true));
            }
            items.push(MenuEntry::Item(MenuCommand::GitCommitFile, true));
        }
        items.extend(self.change_items(entry));
        items
    }

    /// 变更列表模式下从文件右键「提交文件…」触发：切到提交面板、在全部仓库中仅勾选该文件
    /// 并聚焦提交信息框。
    pub(in crate::app) fn commit_file(&mut self, path: &Path) {
        if let Some(status) = self.git.status.as_ref() {
            self.git.commit.picks.narrow(&status.entries, path);
        }
        let commit = &mut self.git.commit;
        let checked = std::mem::take(&mut commit.other_checked);
        let skipped = std::mem::take(&mut commit.other_skipped);
        commit.other_kept.get_or_insert((checked, skipped));
        self.show_commit_sidebar();
        self.set_focus(Focus::CommitMessage);
        self.request_redraw();
    }

    pub(in crate::app) fn change_items(&self, entry: &Entry) -> Vec<MenuEntry> {
        let mut items = Vec::new();
        // 暂存与取消暂存只在暂存区视图中提供：勾选式下界面上没有暂存区。
        let staging = self.git.commit.staging();
        if staging && entry.unstaged.is_some() {
            items.push(MenuEntry::Item(MenuCommand::CommitCheck(true), true));
        }
        if staging && self.git.commit.checked(entry) {
            items.push(MenuEntry::Item(MenuCommand::CommitCheck(false), true));
        }
        if !staging || entry.unstaged.is_some() {
            items.push(MenuEntry::Item(MenuCommand::GitRollbackFile, true));
        }
        items
    }

    /// 把 `job` 排到写入暂存区的队列末尾并开始执行；相邻的同类文件操作合并为一步。
    fn push_staging(&mut self, job: StageJob) {
        self.git.commit.index_changed();
        self.git.commit.status_outdated = self.git.running.is_some();
        // 文件所在的组可能变化（未跟踪的文件暂存后是新增的文件），各行需要重新排列。
        self.git.generation += 1;
        let queue = &mut self.git.commit.staging_queue;
        match (queue.back_mut(), job) {
            (Some(StageJob::Add(last)), StageJob::Add(more)) => {
                last.files.extend(more.files);
                last.deleted.extend(more.deleted);
            }
            (Some(StageJob::Remove(last)), StageJob::Remove(more)) => last.extend(more),
            (_, job) => queue.push_back(job),
        }
        self.pump_staging();
        self.request_redraw();
    }

    /// 队列中有等待的操作、且没有操作正在执行时，在后台执行下一步。
    fn pump_staging(&mut self) {
        if self.git.commit.staging_running || self.git.root.is_none() {
            return;
        }
        let Some(job) = self.git.commit.staging_queue.pop_front() else {
            return;
        };
        self.git.commit.staging_running = true;
        let sender = self.git.commit.results.0.clone();
        self.run_git_job(move |git, root| {
            let result = git.and_then(|git| match job {
                StageJob::Add(paths) => paths.stage(git, root),
                StageJob::Remove(paths) => git.unstage(root, &paths),
                StageJob::Part {
                    path,
                    from,
                    hunk,
                    line,
                    on,
                    kind,
                    indent_heuristic,
                } => write_part(
                    git,
                    root,
                    (&path, from.as_deref()),
                    (&hunk, line),
                    (on, kind),
                    indent_heuristic,
                ),
            });
            let _ = sender.send(Outcome::Staged(result, root.to_path_buf()));
        });
    }

    /// 写入暂存区的一步操作结束：继续下一步；全部完成后重新读取状态，并执行等待中的提交。
    pub(super) fn staging_finished(&mut self, result: Result<(), String>, root: &Path) {
        if self.git.root.as_deref() != Some(root) {
            return;
        }
        self.git.commit.staging_running = false;
        if let Err(e) = result {
            // 界面已按成功的结果显示：放弃其余的操作，按仓库的实际状态重新显示。
            self.git.commit.staging_queue.clear();
            self.git.commit.commit_queued = false;
            self.git.commit.drop_push_intent();
            self.git.commit.index.clear();
            let message = t!("git-stage-failed", error = e);
            match self.git_trust_action(Some(root)) {
                Some(action) => self.notify_with(NoticeKind::Error, message, action),
                None => self.notify(NoticeKind::Error, message),
            }
        }
        if !self.git.commit.staging_queue.is_empty() {
            self.pump_staging();
            return;
        }
        self.git_refresh_status();
        if std::mem::take(&mut self.git.commit.commit_queued) {
            self.git_commit_resumed();
        }
    }

    /// 读取打开着差异、且暂存区中有内容的文件在暂存区中的内容；其余文件的记录释放。
    ///
    /// 差异标签据此显示各段改动的暂存状态。暂存的操作尚未写完时不读取，写完后会再次调用。
    pub(in crate::app) fn sync_index_texts(&mut self) {
        if self.git.commit.staging_active() || !self.git.commit.staging() {
            return;
        }
        let staged = |path: &Path| {
            let mut entries = self.git.status.iter().flat_map(|s| &s.entries);
            entries.any(|e| e.path == path && e.staged.is_some() && stages_by_hunk(e))
        };
        // 差异左侧的文字不含 BOM 时，暂存区中的内容也去掉 BOM。
        let wanted: Vec<(PathBuf, bool)> = (self.editor.documents.iter())
            .filter_map(|d| {
                let view = d.diff.as_deref()?;
                let bare = view.old.text.chars().next() != Some('\u{feff}');
                Some((view.repo_path.clone()?, bare))
            })
            .filter(|(path, _)| staged(path))
            .collect();
        self.git
            .commit
            .index
            .retain(|path, _| wanted.iter().any(|(p, _)| p == path));
        if wanted.is_empty() {
            return;
        }
        let version = self.git.commit.index_version;
        let sender = self.git.commit.results.0.clone();
        self.run_git_job(move |git, root| {
            let Ok(git) = git else {
                return;
            };
            for (path, bare) in wanted {
                let content = git.index_content(root, &path, &Cancel::default());
                let text = (content.ok().flatten())
                    .and_then(|bytes| String::from_utf8(bytes).ok())
                    .map(|mut text| {
                        if bare {
                            strip_bom(&mut text);
                        }
                        text
                    });
                let _ = sender.send(Outcome::IndexText(root.to_path_buf(), path, version, text));
            }
        });
    }

    /// 收下后台读到的暂存区内容；读取之后界面又改动过暂存区时不采用。
    pub(super) fn index_text_arrived(
        &mut self,
        root: &Path,
        path: PathBuf,
        version: u64,
        text: Option<String>,
    ) {
        let current = self.git.root.as_deref() == Some(root)
            && version == self.git.commit.index_version
            && !self.git.commit.staging_active();
        if current {
            self.git.commit.set_index_text(path, text);
        }
    }
}

/// 暂存文件 `entry` 时是否读取它在磁盘上的内容。已删除的文件不读取：保存其文档会重新建立文件。
pub(super) fn stages_disk_content(entry: &Entry) -> bool {
    entry
        .unstaged
        .is_some_and(|change| change != Change::Deleted)
}

/// 把 `entry` 改写为暂存（`on` 为真）或取消暂存之后的状态，要写入暂存区的路径加到 `touched`。
///
/// 已经处于该状态的文件不动；冲突中的文件不能取消暂存。
pub(super) fn flip_staged(entry: &mut Entry, on: bool, touched: &mut StagePaths) {
    if on {
        if entry.unstaged.is_none() {
            return;
        }
        touched.push(entry);
        entry.staged = Some(match (entry.staged, entry.unstaged) {
            (Some(Change::Added), _) | (_, Some(Change::Untracked)) => Change::Added,
            (_, Some(Change::Deleted)) => Change::Deleted,
            _ if entry.from.is_some() => Change::Renamed,
            _ => Change::Modified,
        });
        entry.unstaged = None;
    } else {
        let Some(staged) = entry.staged.filter(|_| !entry.conflicted()) else {
            return;
        };
        entry.unstaged = Some(match (staged, entry.unstaged) {
            (Change::Added, _) => Change::Untracked,
            (Change::Deleted, _) | (_, Some(Change::Deleted)) => Change::Deleted,
            _ => Change::Modified,
        });
        entry.staged = None;
        touched.files.push(entry.path.clone());
        // 改名的文件，原来的路径一并移出暂存区。
        touched.files.extend(entry.from.clone());
    }
}

/// 按磁盘上的内容暂存或取消暂存文件 `path` 的一段改动（或其中一行），写入暂存区；`kind` 是这段
/// 改动所在的差异，决定它相对哪两份内容。
///
/// 新文件的内容全部取消暂存后移出暂存区，恢复为未跟踪。改名的文件在 `HEAD` 中的版本按改名前的
/// 路径 `from` 读取，新路径在暂存区中没有内容时，暂存区一侧同样取改名前的版本，暂存之后把改名前的
/// 路径移出暂存区。
///
/// 差异视图按右侧的编码解码两侧：右侧有 BOM 时两侧的文字都不含 BOM，这里同样去掉再计算，写入时沿用
/// 暂存区的 BOM，暂存区中没有内容时沿用磁盘文件的。
fn write_part(
    git: &Git,
    root: &Path,
    (path, from): (&Path, Option<&Path>),
    (hunk, line): (&LineHunk, Option<StageLine>),
    (on, kind): (bool, DiffKind),
    indent_heuristic: bool,
) -> Result<(), String> {
    let cancel = Cancel::default();
    let name = winc_editor::display_name(path).into_owned();
    super::picks::refuse_link(path, &name)?;
    let head = git.head_content(root, from.unwrap_or(path), &cancel)?;
    let mut index = git.index_content(root, path, &cancel)?;
    let mut unstaged_from = None;
    if index.as_ref().is_none_or(Vec::is_empty)
        && let Some(from) = from
    {
        index = git.index_content(root, from, &cancel)?;
        unstaged_from = index.is_some().then(|| from.to_path_buf());
    }
    let disk = winc_backend::fs::read(path)
        .map_err(|e| t!("git-read-file-failed", name = &name, error = e.to_string()))?;
    let fresh = head.is_none();
    let text = |bytes: Vec<u8>| {
        String::from_utf8(bytes).map_err(|_| t!("git-stage-partial-not-utf8", name = &name))
    };
    let (mut head, mut disk) = (text(head.unwrap_or_default())?, text(disk)?);
    let mut index = match index {
        Some(bytes) => text(bytes)?,
        None => String::new(),
    };
    let right = if kind == DiffKind::Staged {
        &index
    } else {
        &disk
    };
    let mut bom = false;
    if right.starts_with('\u{feff}') {
        bom = strip_bom(&mut index) || index.is_empty();
        strip_bom(&mut head);
        strip_bom(&mut disk);
    }
    let mut next = match (kind, on) {
        (DiffKind::Whole, true) => stage(&head, &index, &disk, indent_heuristic, hunk, line),
        (DiffKind::Whole, false) => unstage(&head, &index, &disk, indent_heuristic, hunk, line),
        (DiffKind::Unstaged, _) => take_hunk(&index, &disk, indent_heuristic, hunk, line),
        (DiffKind::Staged, _) => drop_hunk(&head, &index, indent_heuristic, hunk, line),
    };
    if fresh && next.is_empty() {
        return git.unstage(root, &[path.to_path_buf()]);
    }
    if next == index {
        return Ok(());
    }
    if bom {
        next.insert(0, '\u{feff}');
    }
    git.stage_content(root, path, next.into_bytes())?;
    match unstaged_from {
        Some(from) if on => git.stage_deletions(root, &[from]),
        _ => Ok(()),
    }
}
