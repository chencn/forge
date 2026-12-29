//! 勾选和折叠的状态，以及按目录分层排好的改动列表。

use winc_core::diff::Pick;
use winc_editor::diff_view::DiffView;

use crate::app::git::DiffKind;

use super::*;

impl CommitState {
    /// 返回当前按下「提交」不会提交的原因；可以提交（或正在提交）时为 `None`。
    ///
    /// 检查项与 [`App::git_commit`] 相同。提交按钮据此置灰，悬停提示显示原因。冲突标记按状态中读取
    /// 的结果判断：编辑器中刚移除、尚未保存时按钮仍置灰，按下后先保存再重新检查。
    ///
    /// `others` 是其他仓库里随之提交的文件数：勾选式下勾上的（见 [`App::other_checked_count`]），
    /// 暂存区视图中暂存的（见 [`App::other_staged_count`]）；不为 0 时当前仓库没有内容也可以提交。
    pub fn blocker(&self, status: &Status, others: usize) -> Option<String> {
        if self.busy {
            return None;
        }
        let rebasing = status.operation == Some(Operation::Rebase);
        // 勾选式：至少勾上一个文件，勾上的冲突文件不能仍有冲突标记。
        if !self.staging {
            let mut checked = self.picked_entries(status).peekable();
            if checked.peek().is_none() && others == 0 && !self.amend && !rebasing {
                return Some(t!("git-commit-nothing-checked").to_owned());
            }
            let unresolved = checked
                .filter(|e| status.unresolved.contains(&e.path))
                .count();
            if unresolved > 0 {
                return Some(t!("git-commit-blocker-conflicts", count = unresolved));
            }
            if self.message_unwritten() && !rebasing {
                return Some(t!("git-commit-message-required").to_owned());
            }
            return None;
        }
        let unresolved = (status.entries.iter())
            .filter(|e| e.conflicted() && status.unresolved.contains(&e.path))
            .count();
        if unresolved > 0 {
            return Some(t!("git-commit-blocker-conflicts", count = unresolved));
        }
        let nothing = matches!(CommitScope::of(status), CommitScope::Nothing)
            && !status.entries.iter().any(Entry::conflicted)
            && others == 0;
        if nothing && !self.amend && status.operation.is_none() {
            return Some(t!("git-commit-nothing-staged").to_owned());
        }
        if self.message_unwritten() && !rebasing {
            return Some(t!("git-commit-message-required").to_owned());
        }
        None
    }

    /// 把正在写的提交信息记到位置 `root` 名下。什么都没写（只有没改过的模板）时清掉记录。
    pub(in crate::app) fn keep_draft(&mut self, root: PathBuf) {
        let text = self.draft_text();
        if self.unwritten_text(&text) {
            self.drafts.remove(&root);
        } else {
            self.drafts.insert(root, text);
        }
    }

    /// 位置 `root` 名下记着的提交信息就是已经提交的 `message` 时清掉。
    pub(in crate::app::git) fn forget_draft(&mut self, root: &Path, message: &str) {
        if (self.drafts.get(root)).is_some_and(|text| text.trim() == message) {
            self.drafts.remove(root);
        }
    }

    /// 提交信息框中是否仍是自动填入的合并（拣选、还原）信息，用户没有改动过。
    pub(in crate::app::git) fn prefill_untouched(&self) -> bool {
        self.prefilled.as_deref() == Some(self.message.text())
    }

    /// 用户自己写的提交信息：修改上一次提交、并入历史提交时是打开该模式之前写的那一段，自动填入的
    /// 信息不算。
    pub(in crate::app) fn draft_text(&self) -> String {
        if self.amend || self.into.is_some() {
            self.draft.clone().unwrap_or_default()
        } else if self.prefill_untouched() {
            String::new()
        } else {
            self.message.text().to_owned()
        }
    }

    /// 填回位置 `root` 名下记着的提交信息。
    pub(in crate::app) fn restore_draft(&mut self, root: &Path) {
        if let Some(text) = self.drafts.remove(root) {
            self.message.set_text(&text);
        }
    }

    /// 文件 `entry` 是否进入提交：勾选式下是它是否勾上，暂存区视图中是暂存区里是否有它的内容
    /// （全部或一部分改动已暂存）。
    pub fn checked(&self, entry: &Entry) -> bool {
        if self.staging {
            entry.staged.is_some() && !entry.conflicted()
        } else {
            self.picked(entry)
        }
    }

    /// 文件进入提交的程度：`Some(true)` 全部改动，`Some(false)` 只有一部分，`None` 不进入提交。
    ///
    /// 勾选式下取自界面中的勾选，与暂存区无关；暂存区视图中取自暂存区，在终端里暂存的文件同样
    /// 算在内。
    pub fn file_state(&self, entry: &Entry) -> Option<bool> {
        if self.staging {
            self.checked(entry).then_some(entry.unstaged.is_none())
        } else {
            self.pick_state(entry)
        }
    }

    /// 返回文件 `entry` 在差异 `view`（比较的两份内容为 `kind`）中各段改动的暂存状态，下标同
    /// `view.hunks`。
    ///
    /// [`Pick::Apply`] 为已暂存，[`Pick::Skip`] 为未暂存，[`Pick::Lines`] 列出未暂存的行。该文件
    /// 只能按文件暂存（见 [`stages_by_hunk`]）、暂存区中的内容不是文本时为空。分开显示时，「更改」
    /// 中的各段都未暂存，「暂存的更改」中的各段都已暂存。
    pub fn hunk_inclusions(&self, entry: &Entry, view: &DiffView, kind: DiffKind) -> Vec<Pick> {
        let count = view.hunks.len();
        match kind {
            DiffKind::Whole => {}
            _ if !self.staging || !stages_by_hunk(entry) => return Vec::new(),
            DiffKind::Unstaged => return vec![Pick::Skip; count],
            DiffKind::Staged => return vec![Pick::Apply; count],
        }
        if !self.staging {
            let all: HunkIds = (view.keys.iter().zip(&view.hunks))
                .map(|(&key, hunk)| (key, hunk.old.clone()))
                .collect();
            return self.pick_inclusions(entry, &all);
        }
        if !stages_by_hunk(entry) {
            return Vec::new();
        }
        if entry.staged.is_none() {
            return vec![Pick::Skip; count];
        }
        let Some(index) = self.index.get(&entry.path) else {
            // 暂存区中的内容尚未读到：全部暂存的文件各段都已暂存，其余先按未暂存显示。
            let all = entry.unstaged.is_none();
            return vec![if all { Pick::Apply } else { Pick::Skip }; count];
        };
        let Some(text) = &index.text else {
            return Vec::new();
        };
        let all: HunkIds = (view.keys.iter().zip(&view.hunks))
            .map(|(&key, hunk)| (key, hunk.old.clone()))
            .collect();
        let indent_heuristic = view.indent_heuristic();
        let mut cached = index.picks.borrow_mut();
        if let Some((_, _, picks)) = cached
            .as_ref()
            .filter(|(of, ih, _)| *of == all && *ih == indent_heuristic)
        {
            return picks.clone();
        }
        let (head, work) = (view.old.text.to_string(), view.new.text.to_string());
        let picks =
            winc_core::diff::staged_picks(&head, text, &work, indent_heuristic, &view.hunks);
        *cached = Some((all, indent_heuristic, picks.clone()));
        picks
    }

    /// 返回文件 `path` 在暂存区中的内容；尚未读到、不是文本时为 `None`。
    pub(in crate::app) fn index_text(&self, path: &Path) -> Option<&str> {
        self.index.get(path)?.text.as_deref()
    }

    /// 记下文件 `path` 在暂存区中的内容 `text`（不是文本时为 `None`）。
    pub(in crate::app) fn set_index_text(&mut self, path: PathBuf, text: Option<String>) {
        let picks = RefCell::new(None);
        self.index.insert(path, IndexText { text, picks });
    }

    /// 界面改动了暂存区：此前发出的读取结果不再采用，勾选框的缓存作废。
    pub(in crate::app) fn index_changed(&mut self) {
        self.index_version += 1;
        self.picks.touch();
    }

    /// 刚读到的状态是否已经过时：暂存的操作尚未写完，或者这次读取开始于某次暂存的操作之前。
    ///
    /// 后一种情况只对调用时到达的这一份状态成立，记录随调用清除。
    pub(in crate::app) fn outdates_status(&mut self) -> bool {
        std::mem::take(&mut self.status_outdated) || self.staging_active()
    }

    /// 是否有写入暂存区的操作尚未完成。
    pub(in crate::app) fn staging_active(&self) -> bool {
        self.staging_running || !self.staging_queue.is_empty()
    }

    /// 是否有写入其他仓库暂存区的操作尚未完成。
    pub(in crate::app) fn other_staging_active(&self) -> bool {
        self.other_stage_running || !self.other_stage_queue.is_empty()
    }

    /// 组 `group` 是否收起。
    pub fn group_collapsed(&self, group: CommitGroup) -> bool {
        self.collapsed.contains(&group)
    }

    /// 是否平铺显示（不按目录排成树）。
    pub fn flat(&self) -> bool {
        self.flat
    }

    /// 组 `group` 里的目录 `dir`（相对仓库根目录）是否收起。
    pub fn dir_collapsed(&self, group: CommitGroup, dir: &Path) -> bool {
        self.collapsed_dirs
            .get(&group)
            .is_some_and(|dirs| dirs.contains(dir))
    }

    /// 收起或展开组 `group`。
    pub(super) fn toggle_group(&mut self, group: CommitGroup) {
        if !self.collapsed.remove(&group) {
            self.collapsed.insert(group);
        }
        self.layout += 1;
    }

    /// 收起或展开组 `group` 里的目录 `dir`。
    pub(super) fn toggle_dir(&mut self, group: CommitGroup, dir: PathBuf) {
        let dirs = self.collapsed_dirs.entry(group).or_default();
        if !dirs.remove(&dir) {
            dirs.insert(dir);
        }
        self.layout += 1;
    }

    /// 收起（`collapse` 为真）或展开组 `group` 里的目录 `dir` 和它下面的各级目录。
    pub(super) fn set_dir_tree_collapsed(
        &mut self,
        status: &Status,
        root: &Path,
        (group, dir): (CommitGroup, &Path),
        collapse: bool,
    ) {
        // 收起的目录下面的行不会排出来：先全部展开排一遍，才看得到各级目录。
        let collapsed = self.collapsed_dirs.remove(&group).unwrap_or_default();
        let all = self.build_rows(status, root);
        self.collapsed_dirs.insert(group, collapsed);
        let under = all.iter().filter_map(|row| match row {
            CommitRow::Dir {
                group: g, dir: d, ..
            } if *g == group && d.starts_with(dir) => Some(d.clone()),
            _ => None,
        });
        let dirs = self.collapsed_dirs.entry(group).or_default();
        for path in under {
            if collapse {
                dirs.insert(path);
            } else {
                dirs.remove(&path);
            }
        }
        self.layout += 1;
    }

    /// 设定是否把只有一个子目录、没有文件的各级目录合成一行。
    pub(crate) fn set_compact(&mut self, compact: bool) {
        if self.compact != compact {
            self.compact = compact;
            self.layout += 1;
        }
    }

    /// 设定平铺（`true`）或按目录排成树。
    pub(crate) fn set_flat(&mut self, flat: bool) {
        if self.flat != flat {
            self.flat = flat;
            self.layout += 1;
        }
    }

    /// 各组里文件的排序方式。
    pub(crate) fn sort(&self) -> CommitSort {
        self.sort
    }

    /// 设定各组里文件的排序方式。
    pub(crate) fn set_sort(&mut self, sort: CommitSort) {
        if self.sort != sort {
            self.sort = sort;
            self.layout += 1;
        }
    }

    /// 按 [`CommitState::sort`] 排 `files`（各项在状态中的下标和相对仓库根的路径）。
    pub(super) fn sort_files(&self, status: &Status, files: &mut [(usize, &Path)]) {
        let letter = |index: usize| status.entries.get(index).map(|e| e.shown().letter());
        files.sort_by(|a, b| match self.sort {
            CommitSort::Path => natural_path_cmp(a.1, b.1),
            CommitSort::Name => {
                let name = |path: &Path| path.file_name().map(Path::new).unwrap_or(path).to_owned();
                natural_path_cmp(&name(a.1), &name(b.1)).then_with(|| natural_path_cmp(a.1, b.1))
            }
            CommitSort::Status => {
                (letter(a.0).cmp(&letter(b.0))).then_with(|| natural_path_cmp(a.1, b.1))
            }
        });
    }

    /// 全部收起，或者全部展开（连收起的目录一起展开）。
    pub(super) fn collapse_all(&mut self, root: Option<&Path>, collapse: bool) {
        if collapse {
            self.collapsed = self.groups_for(root).into_iter().collect();
        } else {
            self.collapsed.clear();
            self.forget_dirs();
            self.other_collapsed_dirs.clear();
        }
        self.layout += 1;
    }

    /// 清除收起的目录记录（换了目录，它们是旧仓库的）。
    pub(in crate::app) fn forget_dirs(&mut self) {
        self.collapsed_dirs.clear();
        self.layout += 1;
    }

    /// 一些文件的勾选状态：`None` 一个都没勾，`Some(true)` 全勾上，`Some(false)` 勾了一部分。
    fn tri_state<'a>(&self, entries: impl IntoIterator<Item = &'a Entry>) -> Option<bool> {
        let (mut on, mut off) = (false, false);
        for entry in entries {
            match self.file_state(entry) {
                Some(true) => on = true,
                Some(false) => return Some(false),
                None => off = true,
            }
            if on && off {
                return Some(false);
            }
        }
        on.then_some(true)
    }

    /// 仓库 `root` 中一组的勾选状态，含义同 [`CommitState::members_state`]。
    pub fn group_state_in(
        &self,
        root: Option<&Path>,
        status: &Status,
        group: CommitGroup,
    ) -> Option<bool> {
        self.tri_state(
            status
                .entries
                .iter()
                .filter(|e| self.group_holds(root, group, e)),
        )
    }

    /// `members`（`Status::entries` 的下标，见 [`CommitRows::group`]、[`CommitRows::dir`]）的
    /// 勾选状态：`None` 一个都没勾，`Some(true)` 全勾上，`Some(false)` 勾了一部分。
    pub fn members_state(&self, status: &Status, members: &[usize]) -> Option<bool> {
        self.tri_state(members.iter().filter_map(|&i| status.entries.get(i)))
    }

    /// 排列表：每组一行标题，没收起的组下面按目录排成树（或者平铺）。
    ///
    /// 无自定义列表时空的组不显示；存在自定义列表时，默认列表和各自定义列表即使为空也显示，
    /// 以便切换活动列表或移入文件。`root` 是仓库的根目录，文件的路径按它算相对路径。
    pub(in crate::app::git) fn build_rows(&self, status: &Status, root: &Path) -> CommitRows {
        let mut out = CommitRows::default();
        let has_custom = !self.staging && self.has_custom_changelists(root);
        for group in self.groups_for(Some(root)) {
            let files: Vec<(usize, &Path)> = status
                .entries
                .iter()
                .enumerate()
                .filter(|(_, e)| self.group_holds(Some(root), group, e))
                .map(|(i, e)| (i, e.path.strip_prefix(root).unwrap_or(&e.path)))
                .collect();
            let keep_empty =
                has_custom && matches!(group, CommitGroup::Changes | CommitGroup::Custom(_));
            if files.is_empty() && !keep_empty {
                continue;
            }
            out.push_group(group);
            let start = out.members.len();
            if self.collapsed.contains(&group) {
                out.members.extend(files.iter().map(|&(index, _)| index));
            } else if self.flat {
                // 平铺：每个文件一行，按选定的方式排。
                let mut files = files;
                self.sort_files(status, &mut files);
                out.push_files(&files, group, 0);
            } else {
                self.push_level(status, group, Path::new(""), files, 0, &mut out);
            }
            out.groups.push((group, start..out.members.len()));
        }
        out
    }

    /// 把 `dir` 下面的 `items`（下标、相对 `dir` 的路径）排成一层：先是子目录（未收起的继续
    /// 往下排），再是文件。
    fn push_level<'a>(
        &self,
        status: &Status,
        group: CommitGroup,
        dir: &Path,
        items: Vec<(usize, &'a Path)>,
        depth: usize,
        out: &mut CommitRows,
    ) {
        let mut files = Vec::new();
        let mut dirs: BTreeMap<NaturalName<'a>, Vec<(usize, &'a Path)>> = BTreeMap::new();
        for (index, path) in items {
            let mut parts = path.components();
            match (parts.next(), parts.as_path()) {
                (Some(first), rest) if !rest.as_os_str().is_empty() => {
                    dirs.entry(NaturalName(first.as_os_str()))
                        .or_default()
                        .push((index, rest));
                }
                _ => files.push((index, path)),
            }
        }
        for (NaturalName(name), mut sub) in dirs {
            // 只有一个子目录、没有文件：按设置和子目录合成一行。
            let mut label = PathBuf::from(name);
            while let Some(next) = only_subdir(&sub).filter(|_| self.compact) {
                label.push(next);
                for (_, p) in &mut sub {
                    let rest: &'a Path = p;
                    *p = rest.strip_prefix(next).unwrap_or(Path::new(""));
                }
            }
            let full = dir.join(&label);
            let start = out.members.len();
            out.rows.push(CommitRow::Dir {
                group,
                dir: full.clone(),
                label: label.to_string_lossy().into_owned(),
                depth,
            });
            if self.dir_collapsed(group, &full) {
                out.members.extend(sub.iter().map(|&(index, _)| index));
            } else {
                self.push_level(status, group, &full, sub, depth + 1, out);
            }
            out.dirs.insert((group, full), start..out.members.len());
        }
        self.sort_files(status, &mut files);
        out.push_files(&files, group, depth);
    }
}

/// 一个文件在暂存区中的内容，以及按它算出的各段改动的暂存状态。
pub(in crate::app::git) struct IndexText {
    /// 暂存区中的内容；不是 UTF-8 文本时为 `None`，该文件只能按文件暂存。
    text: Option<String>,
    /// 最近一次算出的暂存状态、各段改动与当时的缩进启发式开关。
    picks: RefCell<Option<(HunkIds, bool, Vec<Pick>)>>,
}

/// 一份差异中各段改动的键和在上次提交中的行区间：两者都相同时差异没有变化。
type HunkIds = Vec<(u64, Range<usize>)>;

/// 提交按钮按下时提交的范围。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CommitScope {
    /// 暂存区中 `n` 个文件的内容。
    Staged(usize),
    /// 没有暂存任何内容：先暂存全部更改（含未跟踪的文件）再提交，共 `n` 个文件。
    All(usize),
    /// 没有可以提交的内容。
    Nothing,
}

impl CommitScope {
    /// 返回状态 `status` 下的提交范围；冲突中的文件不计入，由提交的入口另行处理。
    pub(crate) fn of(status: &Status) -> CommitScope {
        let plain = || status.entries.iter().filter(|e| !e.conflicted());
        let staged = plain().filter(|e| e.staged.is_some()).count();
        match (staged, plain().count()) {
            (0, 0) => CommitScope::Nothing,
            (0, all) => CommitScope::All(all),
            (staged, _) => CommitScope::Staged(staged),
        }
    }
}

/// 一次提交中「暂存全部更改」进行到哪一步（见 [`CommitScope::All`]）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum StageAll {
    /// 尚未询问。
    #[default]
    Unasked,
    /// 确认框开着，等待回答。
    Asking,
    /// 已在确认框中同意。
    Agreed,
    /// 已经暂存过：写入后仍然没有可以提交的内容时不再重复。
    Done,
}

/// 文件 `entry` 是否可以按段、按行暂存：冲突中的文件、被删除的文件和目录只能整个暂存。
pub(crate) fn stages_by_hunk(entry: &Entry) -> bool {
    use winc_editor::git::Change::Deleted;
    !entry.conflicted()
        && !entry.is_dir
        && !entry.is_submodule
        && entry.staged != Some(Deleted)
        && entry.unstaged != Some(Deleted)
}

/// 两个相对路径按文件视图的自然顺序比（逐级比名字，`2.png` 在 `10.png` 前面）。
fn natural_path_cmp(a: &Path, b: &Path) -> std::cmp::Ordering {
    a.components()
        .zip(b.components())
        .map(|(x, y)| {
            let (x, y) = (
                x.as_os_str().to_string_lossy(),
                y.as_os_str().to_string_lossy(),
            );
            winc_editor::natural_cmp(&x, &y)
        })
        .find(|o| o.is_ne())
        .unwrap_or_else(|| a.components().count().cmp(&b.components().count()))
}

/// `items`（下标、相对路径）都在同一个子目录里、这一层没有文件时，返回那个子目录的名字。
pub(in crate::app::git) fn only_subdir<'a>(items: &[(usize, &'a Path)]) -> Option<&'a OsStr> {
    let first = |p: &'a Path| {
        let mut parts = p.components();
        let first = parts.next()?.as_os_str();
        (!parts.as_path().as_os_str().is_empty()).then_some(first)
    };
    let next = first(items.first()?.1)?;
    items
        .iter()
        .all(|&(_, p)| first(p) == Some(next))
        .then_some(next)
}

/// 按自然顺序排的目录名，用作 `BTreeMap` 的键。
#[derive(PartialEq, Eq)]
pub(in crate::app::git) struct NaturalName<'a>(pub &'a OsStr);

impl Ord for NaturalName<'_> {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        winc_editor::natural_cmp(&self.0.to_string_lossy(), &other.0.to_string_lossy())
            .then_with(|| self.0.cmp(other.0))
    }
}

impl PartialOrd for NaturalName<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
