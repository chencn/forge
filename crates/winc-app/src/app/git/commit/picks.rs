//! 勾选式的选择：勾选记在界面中，提交时才把勾上的内容写入暂存区。
//!
//! 已跟踪的文件默认勾上，取消勾选的文件、差异中取消勾选的各处改动和各行记在这里。暂存区视图
//! （[`CommitState::staging`]）不使用这些记录，各项的状态直接取自暂存区。

use std::sync::PoisonError;

use winc_core::diff::{LineSet, Pick};
use winc_editor::diff_view::LEFT;
use winc_editor::format::Cancel;
use winc_editor::git::{Change, CommitOptions};

use super::*;
use crate::app::git::diffs::strip_bom;

mod checks;
pub(crate) use checks::Checks;

/// 只勾上一部分改动的文件。
#[derive(Debug, Clone)]
pub(super) struct PartialFile {
    pub path: PathBuf,
    /// 取消勾选的各处改动。
    pub skipped: FileSkips,
}

/// 一个文件里取消勾选的各处改动。
#[derive(Debug, Clone, Default)]
pub(super) struct FileSkips {
    /// 记录时文件改名前的路径。各处改动的行按该路径在 `HEAD` 中的版本计算，之后暂存区变化、
    /// 改名不再成对时仍按它读取。
    from: Option<PathBuf>,
    changes: Vec<Skip>,
}

impl FileSkips {
    pub(super) fn is_empty(&self) -> bool {
        self.changes.is_empty()
    }
}

/// 勾选式下一次提交要写入暂存区的内容。
#[derive(Debug, Default)]
struct PickedCommit {
    /// 整个提交的文件，连同改名文件原来的路径。
    whole: StagePaths,
    /// 只提交一部分改动的文件。
    partial: Vec<PartialFile>,
    /// 其中未跟踪的文件：提交失败时移出暂存区，恢复为未跟踪。
    added: Vec<PathBuf>,
    /// 暂存区中已有内容而没有勾上的文件：提交前移出暂存区。
    dropped: Vec<PathBuf>,
    /// 其中有冲突的文件：写入暂存区之前检查，见 [`refuse_unresolved`]。
    conflicted: Vec<PathBuf>,
    /// 是否勾上了已暂存的删除（见 [`Entry::staged_deletion`]）：不必再暂存，提交时一并写入。
    already_staged: bool,
}

impl PickedCommit {
    /// 记录一个整个提交的勾上文件；已暂存的删除不交给 `git add`（见 [`Entry::staged_deletion`]）。
    fn push_whole(&mut self, entry: &Entry) {
        if entry.staged_deletion() {
            self.already_staged = true;
            return;
        }
        self.whole.push(entry);
    }

    /// 记录一个只提交一部分改动的文件。改名还没有暂存时，原来的路径一并提交。
    fn push_partial(&mut self, entry: &Entry, skipped: &FileSkips) {
        self.partial.push(PartialFile {
            path: entry.path.clone(),
            skipped: skipped.clone(),
        });
        self.whole.deleted.extend(entry.unstaged_from().cloned());
    }

    /// 是否没有任何要提交的勾上文件。
    fn is_empty(&self) -> bool {
        self.whole.is_empty() && self.partial.is_empty() && !self.already_staged
    }
}

impl App {
    /// 当前仓库中勾上的文件；在其中嵌套的仓库里的不算。
    pub(super) fn checked_rollback_entries(&self) -> impl Iterator<Item = &Entry> {
        self.git
            .status
            .iter()
            .flat_map(|status| self.git.commit.picked_entries(status))
            .filter(|entry| {
                self.repo_of(&entry.path)
                    .is_some_and(|(root, _)| self.git.root.as_ref() == Some(&root))
            })
    }

    /// 勾上或取消勾选 `paths` 中的文件：勾选式下记在界面中，暂存区视图中暂存或取消暂存。
    pub(in crate::app) fn set_commit_checked(&mut self, paths: &[PathBuf], on: bool) {
        if self.git.commit.staging {
            return self.stage_paths(paths, on);
        }
        let entries = self.git.status.iter().flat_map(|s| &s.entries);
        let wanted: HashSet<&PathBuf> = paths.iter().collect();
        let entries: Vec<Entry> = entries
            .filter(|e| wanted.contains(&e.path))
            .cloned()
            .collect();
        let root = self.git.root.clone();
        for entry in &entries {
            self.git.commit.set_checked(entry, on);
        }
        if let Some(root) = root.as_deref() {
            self.git.commit.record_picks(root, &entries, on);
            self.persist_changelists(root);
        }
        self.request_redraw();
    }

    /// 要提交的文件中有 `git` 没有写入冲突标记的冲突文件（见 [`Status::unmarked_conflicts`]）时，
    /// 先询问是否按工作区里的版本提交，返回是否已接手这次提交。
    ///
    /// 提交时把这些文件加入暂存区，`git` 随即视为已解决，另一侧的更改不再保留。
    pub(super) fn ask_unmarked(&mut self) -> bool {
        const SHOWN: usize = 8;
        let commit = &self.git.commit;
        let (Some(status), Some(root)) = (&self.git.status, &self.git.root) else {
            return false;
        };
        // 没写提交信息时不会提交，由提交的入口说明。
        if commit.message_unwritten() && status.operation != Some(Operation::Rebase) {
            return false;
        }
        let paths: Vec<PathBuf> = (status.unmarked_conflicts())
            .filter(|e| commit.staging() || commit.picked(e))
            .filter(|e| !commit.unmarked_agreed.contains(&e.path))
            .map(|e| e.path.clone())
            .collect();
        if paths.is_empty() {
            return false;
        }
        let names: Vec<String> = (paths.iter().take(SHOWN))
            .filter_map(|path| winc_backend::relative_lossy(path, root))
            .collect();
        let mut names = names.join(t!("common-list-separator"));
        if paths.len() > SHOWN {
            names.push('…');
        }
        let message = t!("git-commit-unmarked-confirm", count = paths.len());
        let detail = t!("git-commit-unmarked-confirm-detail", names = names);
        let button = t!("git-commit-unmarked-confirm-button");
        let shown = self.show_confirm(&message, &detail, button, move |ok| {
            Some(UserEvent::GitCommitUnmarked(ok.then(|| paths.clone())))
        });
        self.git.commit.unmarked_asking = shown;
        true
    }

    /// 没有冲突标记的冲突文件的确认框同意提交 `agreed` 中的文件，或取消（`None`）。
    pub(in crate::app) fn unmarked_confirmed(&mut self, agreed: Option<Vec<PathBuf>>) {
        self.git.commit.unmarked_asking = false;
        let Some(agreed) = agreed else {
            self.git.commit.drop_push_intent();
            return;
        };
        self.git.commit.unmarked_agreed.extend(agreed);
        self.git_commit_resumed();
    }

    /// 勾选式下提交勾上的文件：把勾上的内容写入暂存区，再提交暂存区。
    ///
    /// 提交按磁盘上的内容：勾上的文件在编辑器中未保存的修改先保存。没写提交信息、一个都没勾时在
    /// 状态栏说明，不提交。
    pub(super) fn git_commit_picked(&mut self) {
        let message = self.git.commit.commit_message();
        let Some(status) = self.git.status.as_ref() else {
            return;
        };
        let rebasing = status.operation == Some(Operation::Rebase);
        if self.git.commit.message_unwritten() && !rebasing {
            self.flash(t!("git-commit-message-required"));
            self.set_focus(Focus::CommitMessage);
            return;
        }
        let checked: Vec<PathBuf> = (self.git.commit.picked_entries(status))
            .map(|e| e.path.clone())
            .collect();
        let unsaved: Vec<PathBuf> = (self.git.commit.picked_entries(status))
            .filter(|e| commits_disk_content(e))
            .map(|e| e.path.clone())
            .collect();
        // 修改上次提交、合并或变基暂停时只动当前仓库。
        let alone = self.git.commit.amend || status.operation.is_some();
        if !self.save_dirty_documents(&unsaved) {
            return;
        }
        if !alone {
            let taken = |status: &Status| -> Vec<PathBuf> {
                (status.entries.iter())
                    .filter(|e| self.other_checked(&e.path) && !e.conflicted())
                    .filter(|e| commits_disk_content(e))
                    .map(|e| e.path.clone())
                    .collect()
            };
            let others: Vec<PathBuf> = (self.other_plans().iter())
                .flat_map(|(root, ..)| self.status_in(root, taken).unwrap_or_default())
                .collect();
            if !self.save_dirty_documents(&others) {
                return;
            }
        }
        let Some(status) = self.git.status.as_ref() else {
            return;
        };
        // 勾上的冲突文件中仍有冲突标记时不提交，否则标记和两侧的内容会一并进入提交；这里读取刚
        // 保存的本机磁盘内容。远端仓库的冲突标记改在后台线程检查（见 `refuse_unresolved`）。
        let unresolved = (self.git.commit.picked_entries(status))
            .filter(|e| {
                e.conflicted()
                    && !winc_backend::is_remote(&e.path)
                    && winc_editor::git::merge::file_has_conflicts(&e.path)
            })
            .count();
        if unresolved > 0 {
            self.flash(t!("git-commit-unresolved-conflicts", count = unresolved));
            return;
        }
        let state = &self.git.commit;
        let mut plan = PickedCommit::default();
        for entry in state.picked_entries(status) {
            match state.picks.file_skips(&entry.path) {
                Some(skipped) => plan.push_partial(entry, skipped),
                None => plan.push_whole(entry),
            }
            if entry.untracked() {
                plan.added.push(entry.path.clone());
            }
            if entry.conflicted() {
                plan.conflicted.push(entry.path.clone());
            }
        }
        let left = (status.entries.iter())
            .filter(|e| e.staged.is_some() && !e.conflicted() && !state.picked(e));
        plan.dropped = left
            .flat_map(|e| std::iter::once(e.path.clone()).chain(e.from.clone()))
            .collect();
        let amend = state.amend;
        let others = if alone {
            Vec::new()
        } else {
            self.other_plans()
        };
        let own = !plan.is_empty();
        if !own && others.is_empty() && !amend && !rebasing {
            self.flash(t!("git-commit-nothing-checked"));
            return;
        }
        // 变基停下来时：勾上的文件标记为已解决，继续变基（git 用原来的提交信息）。
        if rebasing {
            let paths = plan.whole;
            let conflicted = plan.conflicted;
            self.git_operate(t!("git-op-continue-rebase").to_owned(), move |git, root| {
                refuse_unresolved(root, &conflicted)?;
                paths.stage(git, root)?;
                git.continue_operation(root, Operation::Rebase)
            });
            return;
        }
        let merging = status.operation.is_some();
        let committed: Vec<PathBuf> = others.iter().map(|(root, ..)| root.clone()).collect();
        self.git.commit.others_left = self.others_left(&committed);
        self.git.commit.committed_with = committed;
        // 只提交一部分改动的文件仍有更改，留在原来的变更列表中。
        let partial: HashSet<&PathBuf> = plan.partial.iter().map(|file| &file.path).collect();
        self.git.commit.committed_paths = (checked.into_iter())
            .filter(|path| !partial.contains(path))
            .collect();
        self.git.commit.committed_partial = partial.into_iter().cloned().collect();
        let state = &self.git.commit;
        let options = CommitOptions {
            amend,
            sign_off: self.commit_signs_off(),
            no_verify: state.no_verify,
        };
        let sender = state.results.0.clone();
        let indent_heuristic = self.editor.diff_indent_heuristic;
        self.git.commit.busy = true;
        self.git.commit.unmarked_agreed.clear();
        let pushes = self.git.commit.push_after;
        self.run_git_job(move |git, root| {
            // 先提交当前仓库，再依次提交其他仓库勾上的文件；其中一个失败就停下，已经提交的保留。
            let work = |git: &Git| {
                let mut done = super::others::CommittedIn::default();
                if own || amend {
                    let oid = write_picked(
                        git,
                        root,
                        (&message, options),
                        &plan,
                        merging,
                        indent_heuristic,
                    )?;
                    done.add(root, oid);
                }
                for (other, plan, sign_off) in &others {
                    let options = CommitOptions {
                        amend: false,
                        sign_off: *sign_off,
                        ..options
                    };
                    let oid = write_picked(
                        git,
                        other,
                        (&message, options),
                        plan,
                        false,
                        indent_heuristic,
                    );
                    done.add(other, oid.map_err(|error| done.failed(other, &error))?);
                }
                Ok(done.first.unwrap_or_default())
            };
            let result = git.and_then(work);
            let root = root.to_path_buf();
            let _ = sender.send(Outcome::Committed(result, message, root, pushes));
        });
    }
}

impl App {
    /// 其他仓库中勾上的文件各自的提交内容：仓库的根目录、要写入暂存区的内容、是否附加签署行。
    ///
    /// 换仓库时带过来的、只勾了一部分改动的文件只提交勾上的改动；有合并、变基等操作进行中的
    /// 仓库不在这里提交。
    fn other_plans(&self) -> Vec<(PathBuf, PickedCommit, bool)> {
        if self.other_checked_count() == 0 {
            return Vec::new();
        }
        let root = self.git.root.as_deref();
        let summaries = (self.git.summaries.lock()).unwrap_or_else(PoisonError::into_inner);
        let mut plans = Vec::new();
        for repo in &self.git.repositories {
            let Some(status) = summaries.get(repo).filter(|_| Some(repo.as_path()) != root) else {
                continue;
            };
            if status.operation.is_some() {
                continue;
            }
            let mut plan = PickedCommit::default();
            let skipped = &self.git.commit.other_skipped;
            for entry in &status.entries {
                let checked = self.other_checked(&entry.path) && !entry.conflicted();
                let partial = skipped.get(&entry.path).filter(|s| !s.is_empty());
                if let Some(partial) = partial.filter(|_| checked) {
                    plan.push_partial(entry, partial);
                } else if checked {
                    plan.push_whole(entry);
                    if entry.untracked() {
                        plan.added.push(entry.path.clone());
                    }
                } else if entry.staged.is_some() && !entry.conflicted() {
                    plan.dropped.push(entry.path.clone());
                    plan.dropped.extend(entry.from.clone());
                }
            }
            if !plan.is_empty() {
                let sign_off = self.state.sign_off_repos.contains(repo);
                plans.push((repo.clone(), plan, sign_off));
            }
        }
        plans
    }
}

/// 提交勾上的文件 `entry` 时是否读取它在磁盘上的内容。已删除的文件不读取：保存其文档会重新建立
/// 文件。
fn commits_disk_content(entry: &Entry) -> bool {
    entry.unstaged != Some(Change::Deleted) && !entry.staged_deletion()
}

/// 暂存 `root` 中有冲突的文件 `conflicted`，即标记为已解决，没有时不做处理。
///
/// # Errors
///
/// 仍有冲突标记（见 [`refuse_unresolved`]）或 `git` 报错时返回原因。
pub(super) fn stage_resolved(git: &Git, root: &Path, conflicted: &[PathBuf]) -> Result<(), String> {
    if conflicted.is_empty() {
        return Ok(());
    }
    refuse_unresolved(root, conflicted)?;
    git.stage(root, conflicted).map(drop)
}

/// 远端仓库 `root` 中的 `conflicted` 仍有冲突标记时返回说明，在后台线程上调用。
///
/// 界面线程不能等待远端的内容，提交前在那里的检查只对本机的仓库有效。
fn refuse_unresolved(root: &Path, conflicted: &[PathBuf]) -> Result<(), String> {
    if !winc_backend::is_remote(root) {
        return Ok(());
    }
    match winc_editor::git::merge::unresolved_files(root, conflicted.to_vec()).len() {
        0 => Ok(()),
        count => Err(t!("git-commit-unresolved-conflicts", count = count)),
    }
}

/// 把 `plan` 写入暂存区并提交，返回新提交号的前 7 位。
///
/// `merging` 为真（合并、拣选、还原进行中）时暂存区里已有自动合并的结果，只加入勾上的文件，不把
/// 其他内容移出。提交失败时把刚加入的未跟踪文件移出暂存区。
fn write_picked(
    git: &Git,
    root: &Path,
    (message, options): (&str, CommitOptions),
    plan: &PickedCommit,
    merging: bool,
    indent_heuristic: bool,
) -> Result<String, String> {
    refuse_unresolved(root, &plan.conflicted)?;
    // 先得出各文件的内容再写暂存区：其中一个失败时暂存区保持原样。
    let mut partial = Vec::with_capacity(plan.partial.len());
    for file in &plan.partial {
        partial.push((
            file.path.as_path(),
            partial_content(git, root, file, indent_heuristic)?,
        ));
    }
    if !merging && !plan.dropped.is_empty() {
        git.unstage(root, &plan.dropped)?;
    }
    plan.whole.stage(git, root)?;
    if !partial.is_empty() {
        git.stage_contents(root, partial)?;
    }
    let result = git.commit_with(root, message, options);
    if result.is_err() && !plan.added.is_empty() {
        let _ = git.unstage(root, &plan.added);
    }
    result
}

/// 返回 `file` 只提交勾上的改动时提交成的内容：`HEAD` 中的版本应用磁盘上勾上的改动。
fn partial_content(
    git: &Git,
    root: &Path,
    file: &PartialFile,
    indent_heuristic: bool,
) -> Result<Vec<u8>, String> {
    let not_utf8 = |name: &str| t!("git-commit-partial-not-utf8", name = name);
    rebuild_picked(
        git,
        root,
        file,
        indent_heuristic,
        not_utf8,
        |head, disk, pick| winc_core::diff::pick_changes(head, disk, indent_heuristic, pick),
    )
}

/// 返回 `file` 放弃勾上的改动之后的内容：`HEAD` 中的版本加上勾掉的改动，没有改动的行保持
/// 磁盘上的写法。
pub(super) fn discarded_content(
    git: &Git,
    root: &Path,
    file: &PartialFile,
    indent_heuristic: bool,
) -> Result<Vec<u8>, String> {
    let not_utf8 = |name: &str| t!("git-discard-partial-not-utf8", name = name);
    rebuild_picked(
        git,
        root,
        file,
        indent_heuristic,
        not_utf8,
        |head, disk, pick| winc_core::diff::drop_changes(head, disk, indent_heuristic, pick),
    )
}

/// 文件 `path`（显示为 `name`）是符号链接时返回说明：读写它得到的是所指文件的内容，只取一部分
/// 改动会把链接换成普通文件。
pub(super) fn refuse_link(path: &Path, name: &str) -> Result<(), String> {
    match winc_backend::fs::is_symlink(path) {
        true => Err(t!("git-partial-link", name = name)),
        false => Ok(()),
    }
}

/// 读出 `file` 在 `HEAD` 中的版本和磁盘上的内容，交给 `build` 按各段改动的提交方式（由勾掉的
/// 记录得出）组成新内容，不是 UTF-8 文本时返回 `not_utf8` 按文件名给出的原因。磁盘文件有
/// BOM 时，两份文本都去掉 BOM 再比较（同差异视图中的文字），新内容再加上。
fn rebuild_picked(
    git: &Git,
    root: &Path,
    file: &PartialFile,
    indent_heuristic: bool,
    not_utf8: impl FnOnce(&str) -> String,
    build: impl FnOnce(&str, &str, &dyn Fn(u64, Range<usize>) -> Pick) -> String,
) -> Result<Vec<u8>, String> {
    use winc_core::diff::{hunk_key, line_hunks_with, lines};
    let path = &file.path;
    let name = winc_editor::display_name(path).into_owned();
    refuse_link(path, &name)?;
    let old_path = file.skipped.from.as_ref().unwrap_or(path);
    let head = git.head_content(root, old_path, &Cancel::default())?;
    let disk = winc_backend::fs::read(path)
        .map_err(|e| t!("git-read-file-failed", name = &name, error = e.to_string()))?;
    let texts = (
        String::from_utf8(head.unwrap_or_default()),
        String::from_utf8(disk),
    );
    let (Ok(mut head), Ok(mut disk)) = texts else {
        return Err(not_utf8(&name));
    };
    let bom = strip_bom(&mut disk);
    if bom {
        strip_bom(&mut head);
    }
    // 各处改动和取消勾选的记录一一对应（见 `assign`），内容相同的几处各按各的勾选处理。
    let (a, b) = (lines(&head), lines(&disk));
    let all: Vec<(u64, Range<usize>)> = (line_hunks_with(&head, &disk, indent_heuristic)
        .into_iter())
    .map(|h| {
        let key = hunk_key(a[h.old.clone()].iter().copied(), b[h.new].iter().copied());
        (key, h.old)
    })
    .collect();
    let picks = picks(&file.skipped.changes, &all);
    let pick = |key, old| exact_hunk(&all, key, &old).map_or(Pick::Apply, |h| picks[h].clone());
    let mut text = build(&head, &disk, &pick);
    if bom {
        text.insert(0, '\u{feff}');
    }
    Ok(text.into_bytes())
}

impl CommitState {
    /// 文件 `entry` 是否勾上：已跟踪的文件默认勾上，未跟踪的文件勾上后才算。
    pub(super) fn picked(&self, entry: &Entry) -> bool {
        self.picks.picked(entry)
    }

    /// 文件的勾选框：`Some(true)` 整个提交，`Some(false)` 只提交一部分改动，`None` 不提交。
    ///
    /// 提交的是工作区里的内容，与暂存区无关：在终端里暂存过的文件与其他文件的处理相同。
    pub(super) fn pick_state(&self, entry: &Entry) -> Option<bool> {
        if !self.picked(entry) {
            None
        } else if self.skips_hunks(entry) {
            Some(false)
        } else {
            Some(true)
        }
    }

    /// 文件 `entry` 是否在差异里勾掉了其中几处改动。
    pub(super) fn skips_hunks(&self, entry: &Entry) -> bool {
        !self.picks.skips(&entry.path).is_empty()
    }

    /// 返回文件 `entry` 现在各段改动的提交方式，下标同 `all`（各段改动的键和在 `HEAD` 中的行
    /// 区间）。
    pub(in crate::app) fn pick_inclusions(
        &self,
        entry: &Entry,
        all: &[(u64, Range<usize>)],
    ) -> Vec<Pick> {
        if !self.picked(entry) {
            return vec![Pick::Skip; all.len()];
        }
        picks(self.picks.skips(&entry.path), all)
    }

    /// 勾上或勾掉文件 `entry` 的第 `hunk` 处改动；`all` 是该文件现在所有改动的键和在 `HEAD` 中的
    /// 行区间。
    ///
    /// 文件没勾时勾上一处：文件勾上，只提交这一处；一处都不剩时文件也勾掉。
    pub(in crate::app) fn toggle_hunk(
        &mut self,
        entry: &Entry,
        hunk: usize,
        all: &[(u64, Range<usize>)],
    ) {
        if hunk >= all.len() {
            return;
        }
        if !self.picked(entry) {
            self.set_checked(entry, true);
            let others = (all.iter().enumerate())
                .filter(|(h, _)| *h != hunk)
                .map(|(_, change)| Skip::whole(change))
                .collect();
            self.picks.set_skips(entry, others);
            return;
        }
        let mut fresh = self.refreshed_skips(entry, all);
        fresh[hunk] = match fresh[hunk] {
            Some(_) => None,
            None => Some(Skip::whole(&all[hunk])),
        };
        self.store_skips(entry, fresh);
    }

    /// 勾上或勾掉文件 `entry` 的第 `hunk` 处改动中的一行。
    ///
    /// `new_len` 是这处改动的新行数，`line` 是（侧，相对这处改动开头的行号），`all` 同
    /// [`CommitState::toggle_hunk`]。文件没勾时勾上一行：文件勾上，只提交这一行。
    pub(in crate::app) fn toggle_line(
        &mut self,
        entry: &Entry,
        (hunk, new_len): (usize, usize),
        (side, line): (usize, usize),
        all: &[(u64, Range<usize>)],
    ) {
        let Some((key, old)) = all.get(hunk).cloned() else {
            return;
        };
        let total = old.len() + new_len;
        let except = || {
            let mut set = full_set(old.len(), new_len);
            toggle_in(&mut set, side, line);
            set
        };
        if !self.picked(entry) {
            self.set_checked(entry, true);
            let mut fresh: Vec<Skip> = (all.iter().enumerate())
                .filter(|(h, _)| *h != hunk)
                .map(|(_, change)| Skip::whole(change))
                .collect();
            fresh.push(Skip::with_lines(key, &old, except(), total));
            fresh.retain(|s| !s.is_empty());
            self.picks.set_skips(entry, fresh);
            return;
        }
        let mut fresh = self.refreshed_skips(entry, all);
        let lines = match fresh[hunk].take() {
            Some(Skip {
                lines: Some(mut set),
                ..
            }) => {
                toggle_in(&mut set, side, line);
                set
            }
            Some(_) => except(),
            None => {
                let mut set = LineSet::default();
                toggle_in(&mut set, side, line);
                set
            }
        };
        fresh[hunk] = Some(Skip::with_lines(key, &old, lines, total)).filter(|s| !s.is_empty());
        self.store_skips(entry, fresh);
    }

    /// 返回文件 `entry` 已勾掉的改动在现在的 `all` 上的记录，下标同 `all`（见 [`assign`]）。
    ///
    /// 内容相同的改动沿用原来的记录；内容变了的改动行号不再对应，按整处勾掉记录，不会被算回要
    /// 提交的改动；认不出的记录被丢弃。
    fn refreshed_skips(&self, entry: &Entry, all: &[(u64, Range<usize>)]) -> Vec<Option<Skip>> {
        let skips = self.picks.skips(&entry.path);
        (assign(skips, all).into_iter().zip(all))
            .map(|(found, (key, old))| {
                found.map(|found| {
                    if found.key == *key {
                        Skip {
                            old: old.clone(),
                            ..found.clone()
                        }
                    } else {
                        Skip::whole(&(*key, old.clone()))
                    }
                })
            })
            .collect()
    }

    /// 记下文件 `entry` 勾掉的改动（下标同各段改动）；所有改动都整处勾掉时文件也勾掉。
    fn store_skips(&mut self, entry: &Entry, skips: Vec<Option<Skip>>) {
        let none_left = skips
            .iter()
            .all(|s| s.as_ref().is_some_and(|s| s.lines.is_none()));
        let skips = skips.into_iter().flatten().collect();
        self.picks.set_skips(entry, skips);
        if none_left {
            self.set_checked(entry, false);
        }
    }

    /// `HEAD` 现在是 `oid`：变了时按块的勾选全部作废。
    ///
    /// 变为刚在这里提交的提交时保留：没有提交的文件在 `HEAD` 中的内容不变。提交进行中时尚不知道
    /// 新的 `HEAD` 是否来自这次提交，留到提交结束后的刷新处理。
    pub(in crate::app) fn head_is(&mut self, oid: Option<&str>) {
        if self.head.as_deref() == oid || self.busy {
            return;
        }
        self.head = oid.map(str::to_owned);
        let own = self.own_head.take();
        if !(own.zip(oid)).is_some_and(|(own, oid)| oid.starts_with(&own)) {
            self.picks.clear_skips();
        }
    }

    /// 勾上或勾掉文件 `entry`：`on` 为 `false` 时勾掉；之前按块勾掉的一处改动随之作废。
    pub(super) fn set_checked(&mut self, entry: &Entry, on: bool) {
        self.picks.set(&entry.path, on);
    }

    /// 状态里当前勾上的各个文件。
    pub(super) fn picked_entries<'a>(
        &'a self,
        status: &'a Status,
    ) -> impl Iterator<Item = &'a Entry> {
        status.entries.iter().filter(|e| self.picked(e))
    }
}

/// 勾掉的一处改动：按内容（[`winc_core::diff::hunk_key`]）认，内容改过了再按它在 `HEAD` 里的
/// 行认。
///
/// `HEAD` 一侧不会因为编辑工作区而变，改动的内容变了也还认得出来，不会因为内容又改动就被
/// 重新算回要提交的改动。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skip {
    key: u64,
    /// 在 `HEAD` 里的行；纯新增时是插入位置上的空区间。
    old: Range<usize>,
    /// 只勾掉其中几行时的这些行；`None` 表示整处勾掉。行号只在内容等于 `key` 时有效。
    lines: Option<LineSet>,
}

/// 把 `side` 侧第 `line` 行（相对改动开头）加入或移出 `set`。
fn toggle_in(set: &mut LineSet, side: usize, line: usize) {
    let lines = if side == LEFT {
        &mut set.old
    } else {
        &mut set.new
    };
    if !lines.remove(&line) {
        lines.insert(line);
    }
}

/// 返回包含一处改动全部行的集合。
fn full_set(old: usize, new: usize) -> LineSet {
    LineSet {
        old: (0..old).collect(),
        new: (0..new).collect(),
    }
}

impl Skip {
    /// 创建整处勾掉的记录。
    fn whole((key, old): &(u64, Range<usize>)) -> Skip {
        Skip {
            key: *key,
            old: old.clone(),
            lines: None,
        }
    }

    /// 创建勾掉 `lines` 的记录：`total` 是这处改动的总行数，全部勾掉时按整处记录。
    fn with_lines(key: u64, old: &Range<usize>, lines: LineSet, total: usize) -> Skip {
        let whole = lines.old.len() + lines.new.len() == total;
        Skip {
            key,
            old: old.clone(),
            lines: (!whole).then_some(lines),
        }
    }

    /// 是否没有勾掉任何行。
    fn is_empty(&self) -> bool {
        self.lines
            .as_ref()
            .is_some_and(|set| set.old.is_empty() && set.new.is_empty())
    }

    /// 返回内容为 `key` 的改动在这条记录下的提交方式。
    pub(super) fn pick(&self, key: u64) -> Pick {
        match &self.lines {
            Some(lines) if self.key == key => Pick::Lines(lines.clone()),
            _ => Pick::Skip,
        }
    }

    /// 内容变了的一处改动（在 `HEAD` 里的行 `old`）和这条记录的位置是否重叠：重叠时视为同一处。
    fn overlaps(&self, old: &Range<usize>) -> bool {
        if self.old.is_empty() || old.is_empty() {
            // 纯新增：插入位置挨着或落在另一段里。
            self.old.start <= old.end && old.start <= self.old.end
        } else {
            self.old.start < old.end && old.start < self.old.end
        }
    }
}

/// 返回 `all`（按位置排列）中键和行区间与 `key`、`old` 都相同的改动的下标，没有时返回 `None`。
fn exact_hunk(all: &[(u64, Range<usize>)], key: u64, old: &Range<usize>) -> Option<usize> {
    let h = all.partition_point(|(_, range)| range.start < old.start);
    let (k, range) = all.get(h)?;
    (*k == key && range == old).then_some(h)
}

/// 把勾掉的记录 `skips` 对应到现在的各段改动 `all`（键、在 `HEAD` 中的行区间）上，返回每段改动对应
/// 的记录，下标同 `all`；一条记录最多对应一段改动。
///
/// 内容相同的改动可能有几处，键相同，只按键对应会把一条记录同时算到这几处上，勾掉一处时几处一起
/// 显示为勾掉。因此依次按三种条件对应，每次只用还没对应上的记录：键和位置都相同；键相同、位置最近；
/// 内容变了、位置重叠（见 [`Skip::overlaps`]）。
pub(super) fn assign<'a>(skips: &'a [Skip], all: &[(u64, Range<usize>)]) -> Vec<Option<&'a Skip>> {
    // 勾选后各段改动的位置和内容未变时，按原顺序一次匹配完。
    let mut remaining = skips.iter().peekable();
    let mut found: Vec<_> = all
        .iter()
        .map(|(key, old)| remaining.next_if(|s| s.key == *key && s.old == *old))
        .collect();
    let mut skips = Vec::new();
    for skip in remaining {
        if let Some(h) = exact_hunk(all, skip.key, &skip.old)
            && found[h].is_none()
        {
            found[h] = Some(skip);
        } else {
            skips.push(skip);
        }
    }
    if skips.is_empty() {
        return found;
    }
    let mut taken = vec![false; skips.len()];
    for round in 1..3 {
        for (h, (key, old)) in all.iter().enumerate() {
            if found[h].is_some() {
                continue;
            }
            let mut free = (0..skips.len()).filter(|&i| !taken[i]);
            let pick = match round {
                1 => free
                    .filter(|&i| skips[i].key == *key)
                    .min_by_key(|&i| skips[i].old.start.abs_diff(old.start)),
                _ => free.find(|&i| skips[i].key != *key && skips[i].overlaps(old)),
            };
            if let Some(i) = pick {
                taken[i] = true;
                found[h] = Some(skips[i]);
            }
        }
    }
    found
}

/// 按勾掉的记录 `skips` 返回各段改动 `all` 的提交方式，下标同 `all`（见 [`assign`]）。
pub(super) fn picks(skips: &[Skip], all: &[(u64, Range<usize>)]) -> Vec<Pick> {
    (assign(skips, all).into_iter().zip(all))
        .map(|(skip, (key, _))| skip.map_or(Pick::Apply, |skip| skip.pick(*key)))
        .collect()
}
