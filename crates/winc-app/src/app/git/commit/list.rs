//! 改动列表：行、勾选、选中、滚动、固定在顶部的行和键盘。

use super::*;
use crate::app::ScrollTarget;
use crate::app::git::DiffKind;
use winc_layout::drawn_scroll;

/// 改动列表中鼠标停着的那一行写全名时的溢出信息。
///
/// 名字放不下时写全名，隐藏行尾的按钮、状态字母和增删行数；超出侧栏的部分绘制在编辑区之上。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct CommitOverflow {
    /// 列表里的第几行（[`App::commit_rows`] 的下标）。
    pub row: usize,
    /// 计算溢出时的仓库状态和列表布局版本。
    pub version: (u64, u64),
    /// 这一行的上沿（逻辑像素；固定在顶部的行用固定的位置）。
    pub y: f32,
    /// 伸出侧栏的那一段；全名在侧栏里写得下（只是要让开状态字母）时为 `None`。
    pub spill: Option<Rect>,
}

impl CommitRows {
    /// 可见文件的行号和它在仓库状态中的下标，按显示顺序。
    fn visible_files(&self) -> impl Iterator<Item = (usize, usize)> + '_ {
        self.iter()
            .enumerate()
            .filter_map(|(row, item)| match item {
                CommitRow::File { index, .. } => Some((row, *index)),
                _ => None,
            })
    }

    /// 返回文件在首选组中的可见行，该组不可见时取第一行。
    fn file_row(&self, index: usize, preferred: Option<CommitGroup>) -> Option<usize> {
        let rows = self.file_rows.get(index)?;
        preferred
            .and_then(|group| rows.iter().find(|&&(g, _)| g == group).map(|&(_, r)| r))
            .or_else(|| rows.iter().map(|&(_, r)| r).min())
    }
}

impl App {
    /// 提交视图列表现在的各行（见 [`CommitRows`]）。
    ///
    /// 按状态的版本（`GitState::generation`，换仓库时也变）和收起、平铺的样子缓存：每帧绘制、
    /// 滚动、悬停都要用，不再每次从头排。
    pub(crate) fn commit_rows(&self) -> Rc<CommitRows> {
        rows_of(
            &self.git.commit,
            self.git.status.as_ref(),
            self.git.root.as_deref(),
            self.git.generation,
        )
    }

    /// 返回改动列表第 `row` 行的目录或文件相对仓库根目录的路径；组标题返回 `None`。
    pub(crate) fn commit_row_path(&self, row: usize) -> Option<String> {
        let root = self.git.root.as_deref()?;
        let path = match self.commit_rows().get(row)? {
            CommitRow::Dir { dir, .. } => return Some(dir.to_string_lossy().into_owned()),
            CommitRow::File { index, .. } => &self.git.status.as_ref()?.entries.get(*index)?.path,
            CommitRow::Group(_) => return None,
        };
        winc_backend::relative_lossy(path, root)
            .or_else(|| Some(path.to_string_lossy().into_owned()))
    }

    /// 返回改动列表缓存所用的仓库状态和布局版本。
    pub(crate) fn commit_rows_version(&self) -> (u64, u64) {
        (self.git.generation, self.git.commit.layout)
    }

    /// 返回当前列表的溢出区域，列表重新排列后须重新计算。
    pub(crate) fn active_commit_overflow(&self) -> Option<CommitOverflow> {
        self.git
            .commit
            .overflow
            .filter(|o| o.version == self.commit_rows_version())
    }

    /// 状态里第 `i` 个文件；状态里没有这一项时为 `None`。
    pub(super) fn commit_entry(&self, i: usize) -> Option<&Entry> {
        self.git.status.as_ref()?.entries.get(i)
    }

    /// 暂存或取消暂存第 `i` 个文件；该文件在多选的选区里时，选中的各个文件一起操作。
    ///
    /// 只暂存了一部分的文件按未暂存处理：点击后暂存其余的改动。
    pub(super) fn toggle_commit_check(&mut self, i: usize) {
        let Some(entry) = self.commit_entry(i).cloned() else {
            return;
        };
        // 勾选式下只提交一部分的文件算勾上，再点取消；暂存区视图中再点是暂存其余的改动。
        let on = if self.git.commit.staging() {
            self.git.commit.file_state(&entry) != Some(true)
        } else {
            !self.git.commit.checked(&entry)
        };
        if self.commit_multi_selected() && self.commit_is_selected(&entry.path) {
            let paths = self.commit_selection();
            self.set_commit_checked(&paths, on);
        } else {
            self.set_commit_checked(&[entry.path], on);
        }
    }

    /// 只选中 `path`（清掉多选），在预览标签里打开它的差异，列表滚到让它露出来。未跟踪的文件
    /// 打开文件本身。
    pub(in crate::app::git) fn select_commit_file(&mut self, path: PathBuf) {
        self.select_commit_file_in(path, None, false);
    }

    /// 同 [`Self::select_commit_file`]，选中 `group` 里的那一行；只暂存了一部分的文件有两行，
    /// 打开的是这一行对应的差异。`group` 为 `None` 时沿用选区里记下的组。`compare` 为 `true` 时
    /// 未跟踪的文件也打开差异。
    pub(in crate::app::git) fn select_commit_file_in(
        &mut self,
        path: PathBuf,
        group: Option<CommitGroup>,
        compare: bool,
    ) {
        // 换了文件，之前用按钮切换到的记录不再适用。
        self.git.stepped = None;
        self.git.commit.selection_root = None;
        let group = group.or_else(|| self.commit_preferred_group(&path));
        self.git.commit.cursor = group.map(|g| (path.clone(), g));
        self.git.commit.marked.clear();
        self.git.commit.anchor = Some(path.clone());
        self.git.commit.selected = Some(path.clone());
        self.reveal_commit_selection();
        // 合并差异视图列出全部文件，未跟踪的文件同样滚到它那一段。
        let compare = compare || self.config.git_combined_diff == Some(true);
        if compare || !self.preview_untracked(&path) {
            self.git_preview_changes(&path);
        }
    }

    /// 返回窗口纵坐标 `y` 处与状态下标 `index` 对应的文件行。
    pub(crate) fn commit_file_row_at(&self, y: f32, index: usize) -> Option<usize> {
        let list = self.commit_parts().list;
        if y < list.y || y >= list.bottom() || self.current_section_folded() {
            return None;
        }
        let offset = y - list.y + drawn_scroll(self.commit_block_scroll());
        let row = (offset >= 0.0).then(|| (offset / COMMIT_ROW) as usize)?;
        matches!(self.commit_rows().get(row), Some(CommitRow::File { index: i, .. }) if *i == index)
            .then_some(row)
    }

    /// 记录文件选中的组，列表重新排列后仍按组查找。
    pub(in crate::app) fn set_commit_cursor(&mut self, path: &Path, row: Option<usize>) {
        self.git.commit.cursor = row
            .and_then(|row| self.commit_rows().group_of(row))
            .map(|group| (path.to_path_buf(), group));
    }

    /// 文件 `path` 显示为选中时所在的组：当前行是它时取当前行的组，否则取选区里记下的组。
    pub(super) fn commit_preferred_group(&self, path: &Path) -> Option<CommitGroup> {
        let commit = &self.git.commit;
        commit
            .cursor
            .as_ref()
            .filter(|(p, _)| p == path)
            .map(|&(_, group)| group)
            .or_else(|| commit.marked.get(path).copied().flatten())
    }

    /// 判断文件是否在这一行显示为选中。
    pub(crate) fn commit_file_row_selected(
        &self,
        rows: &CommitRows,
        row: usize,
        index: usize,
        entry: &Entry,
    ) -> bool {
        self.commit_is_selected(&entry.path)
            && rows.file_row(index, self.commit_preferred_group(&entry.path)) == Some(row)
    }

    /// 判断多选中的文件是否属于这一目录的选区，收起的文件也计入。
    pub(crate) fn commit_dir_member_selected(
        &self,
        rows: &CommitRows,
        group: CommitGroup,
        index: usize,
        entry: &Entry,
    ) -> bool {
        if !self.commit_is_selected(&entry.path) {
            return false;
        }
        let preferred = self.commit_preferred_group(&entry.path);
        let root = self.git.root.as_deref();
        let selected = rows
            .file_row(index, preferred)
            .and_then(|r| rows.group_of(r))
            .or_else(|| preferred.filter(|&g| self.git.commit.group_holds(root, g, entry)))
            .or_else(|| {
                self.git
                    .commit
                    .groups_for(root)
                    .into_iter()
                    .find(|&g| self.git.commit.group_holds(root, g, entry))
            });
        selected == Some(group)
    }

    /// 预览文件 `path` 时比较哪两份内容。
    ///
    /// 暂存区视图中按选中的一行所在的组：「暂存的更改」比较上次提交与暂存区，「更改」比较暂存区
    /// 与工作区。同一个文件有两行时优先使用选中的组，其次取第一行。两行都收起时按文件的状态
    /// 判断。勾选式和有冲突的文件比较上次提交与工作区。
    pub(in crate::app::git) fn commit_diff_kind(&self, path: &Path) -> DiffKind {
        let Some(status) = self
            .git
            .status
            .as_ref()
            .filter(|_| self.git.commit.staging())
        else {
            return DiffKind::Whole;
        };
        let Some((index, entry)) = status
            .entries
            .iter()
            .enumerate()
            .find(|(_, e)| e.path == path)
        else {
            return DiffKind::Whole;
        };
        let rows = self.commit_rows();
        let group = rows
            .file_row(index, self.commit_preferred_group(path))
            .and_then(|r| rows.group_of(r));
        let group = group.unwrap_or(match entry.unstaged {
            None if entry.staged.is_some() => CommitGroup::Staged,
            _ => CommitGroup::Changes,
        });
        match group {
            _ if entry.conflicted() => DiffKind::Whole,
            CommitGroup::Staged => DiffKind::Staged,
            CommitGroup::Changes => DiffKind::Unstaged,
            CommitGroup::Conflicts | CommitGroup::Custom(_) | CommitGroup::Untracked => {
                DiffKind::Whole
            }
        }
    }

    /// 列表里看得见的文件，按显示顺序。
    pub(crate) fn commit_files(&self) -> Vec<PathBuf> {
        let Some(status) = self.git.status.as_ref() else {
            return Vec::new();
        };
        self.commit_rows()
            .visible_files()
            .map(|(_, index)| status.entries[index].path.clone())
            .collect()
    }

    /// 列表里看得见的文件和各自所在的组，按显示顺序；暂存区视图中只暂存了一部分的文件在两组各
    /// 有一行。
    pub(crate) fn commit_file_rows(&self) -> Vec<(PathBuf, Option<CommitGroup>)> {
        let Some(status) = self.git.status.as_ref() else {
            return Vec::new();
        };
        let rows = self.commit_rows();
        rows.visible_files()
            .map(|(row, index)| (status.entries[index].path.clone(), rows.group_of(row)))
            .collect()
    }

    /// 选中的各个文件，按显示顺序；没有选中时为空。
    pub(crate) fn commit_selection(&self) -> Vec<PathBuf> {
        let Some(root) = self.commit_selection_root() else {
            return Vec::new();
        };
        let files = if self.git.commit.selection_root.is_some() {
            let Some(repo) = self.git.repositories.iter().position(|r| r == root) else {
                return Vec::new();
            };
            self.other_file_rows(repo)
                .into_iter()
                .map(|(path, _)| path)
                .collect()
        } else {
            self.commit_files()
        };
        // 同一文件可能同时有暂存和未暂存两行，批量命令只处理一次。
        let mut seen = HashSet::new();
        let mut selection: Vec<_> = files
            .into_iter()
            .filter(|path| self.commit_is_selected(path) && seen.insert(path.clone()))
            .collect();
        // 折叠目录后仍保留已选文件，按仓库状态中的顺序补到末尾。
        let marked = &self.git.commit.marked;
        if selection.len() < marked.len() {
            self.status_in(root, |status| {
                selection.extend(
                    status
                        .entries
                        .iter()
                        .filter(|e| marked.contains_key(&e.path) && !seen.contains(&e.path))
                        .map(|e| e.path.clone()),
                );
            });
        }
        selection
    }

    /// 第 `row` 行（目录）下面的各个文件，收起的子目录里的也算；不是目录时为空。
    pub(crate) fn commit_dir_files(&self, row: usize) -> Vec<PathBuf> {
        let rows = self.commit_rows();
        let (Some(CommitRow::Dir { group, dir, .. }), Some(status)) =
            (rows.get(row), self.git.status.as_ref())
        else {
            return Vec::new();
        };
        rows.dir(*group, dir)
            .iter()
            .map(|&i| status.entries[i].path.clone())
            .collect()
    }

    /// 只选中 `files`（不打开预览），第一个成为当前行和扩展选区的起点。
    pub(crate) fn select_commit_files(&mut self, files: Vec<PathBuf>) {
        self.git.commit.selection_root = None;
        let first = files.first().cloned();
        self.git.commit.marked = files.into_iter().map(|path| (path, None)).collect();
        self.git.commit.cursor = None;
        self.git.commit.selected = first.clone();
        self.git.commit.anchor = first;
    }

    /// ⌘ 单击第 `row` 行（目录）：它下面的文件都已选中时一起移出选区，否则一起加入，第一个
    /// 成为当前行和扩展选区的起点。
    pub(super) fn toggle_commit_dir_selected(&mut self, row: usize) {
        let files = self.commit_dir_files(row);
        let Some(first) = files.first().cloned() else {
            return;
        };
        let group = self.commit_rows().group_of(row);
        self.scope_commit_selection(None);
        self.begin_commit_multi_selection();
        let commit = &mut self.git.commit;
        if files.iter().all(|f| commit.marked.contains_key(f)) {
            for file in &files {
                commit.marked.remove(file);
            }
            self.git.commit.selected = self.commit_selection().first().cloned();
            self.git.commit.anchor = self.git.commit.selected.clone();
        } else {
            commit
                .marked
                .extend(files.into_iter().map(|path| (path, group)));
            commit.selected = Some(first.clone());
            commit.anchor = Some(first);
        }
        self.git.commit.cursor = None;
    }

    /// 多选时选中了几个文件；没有多选时为 0。
    pub(crate) fn commit_marked_count(&self) -> usize {
        self.git.commit.marked.len()
    }

    /// 文件 `path` 是否选中。
    pub(crate) fn commit_is_selected(&self, path: &Path) -> bool {
        if self.git.commit.marked.is_empty() {
            return self.git.commit.selected.as_deref() == Some(path);
        }
        self.git.commit.marked.contains_key(path)
    }

    /// 是否选中了不止一个文件（还在改动里的，收起的目录里的也算）。
    ///
    /// 和 `commit_selection().len() > 1` 一样，但不排序、不克隆路径：绘制时每帧都要问。
    pub(crate) fn commit_multi_selected(&self) -> bool {
        let commit = &self.git.commit;
        commit.marked.len() > 1
            && self.commit_selection_root().is_some_and(|root| {
                self.status_in(root, |status| {
                    status
                        .entries
                        .iter()
                        .filter(|e| commit.marked.contains_key(&e.path))
                        .nth(1)
                        .is_some()
                })
                .unwrap_or(false)
            })
    }

    /// 文件 `path` 显示为选中的那一行；不在选区里或看不见时为 `None`。
    fn commit_selected_row(&self, path: &Path) -> Option<usize> {
        if !self.commit_is_selected(path) {
            return None;
        }
        let index = (self.git.status.as_ref()?.entries.iter()).position(|e| e.path == path)?;
        self.commit_rows()
            .file_row(index, self.commit_preferred_group(path))
    }

    /// 开始多选：原来只选中一个文件时，先把它连同所在的组放进选区。
    fn begin_commit_multi_selection(&mut self) {
        if self.git.commit.marked.is_empty()
            && let Some(current) = self.git.commit.selected.clone()
        {
            let group = self.commit_preferred_group(&current);
            self.git.commit.marked.insert(current, group);
        }
    }

    /// 把 `path` 加入或移出选区（⌘ 单击），记下点击的文件所在的组。
    ///
    /// 部分暂存的文件有两行：点的不是显示为选中的那一行时，选中移到点的这一行，不移出选区。
    pub(super) fn toggle_commit_selected(&mut self, path: PathBuf, row: Option<usize>) {
        self.scope_commit_selection(None);
        let shown = self.commit_selected_row(&path);
        let moved = row.is_some() && shown.is_some() && shown != row;
        let group = row.and_then(|i| self.commit_rows().group_of(i));
        self.toggle_commit_path(path, group, moved);
    }

    pub(super) fn toggle_commit_path(
        &mut self,
        path: PathBuf,
        group: Option<CommitGroup>,
        moved: bool,
    ) {
        self.begin_commit_multi_selection();
        let commit = &mut self.git.commit;
        commit.cursor = group.map(|g| (path.clone(), g));
        if moved || commit.marked.remove(&path).is_none() {
            commit.marked.insert(path.clone(), group);
        }
        commit.anchor = Some(path.clone());
        commit.selected = if commit.marked.contains_key(&path) {
            Some(path)
        } else {
            commit.marked.keys().min().cloned()
        };
    }

    /// 选中从扩展选区的起点到文件 `path` 的第一条可见行之间的各行。
    pub(super) fn select_commit_range(&mut self, path: &Path) {
        let index = self
            .git
            .status
            .as_ref()
            .and_then(|s| s.entries.iter().position(|e| e.path == path));
        if let Some(row) = index.and_then(|i| self.commit_rows().file_row(i, None)) {
            self.select_commit_rows(row);
        }
    }

    /// 选中从扩展选区的起点到第 `to` 行之间的各行：文件行是它自己，目录行是它下面的所有文件
    /// （收起的也算）。
    ///
    /// 第 `to` 行的文件（目录时是它下面的第一个）成为当前行。
    pub(super) fn select_commit_rows(&mut self, to: usize) {
        self.scope_commit_selection(None);
        let rows = self.commit_rows();
        let Some(status) = self.git.status.as_ref() else {
            return;
        };
        let file_at = |r: usize| match rows.get(r) {
            Some(CommitRow::File { index, .. }) => Some(status.entries[*index].path.clone()),
            _ => None,
        };
        let from = [&self.git.commit.anchor, &self.git.commit.selected]
            .into_iter()
            .flatten()
            .find_map(|path| {
                let index = status.entries.iter().position(|e| &e.path == path)?;
                rows.file_row(index, self.commit_preferred_group(path))
            })
            .unwrap_or(to);
        let mut marked = HashMap::new();
        for r in from.min(to)..=from.max(to) {
            let group = rows.group_of(r);
            match file_at(r) {
                Some(path) => {
                    marked.entry(path).or_insert(group);
                }
                None => {
                    for path in self.commit_dir_files(r) {
                        marked.entry(path).or_insert(group);
                    }
                }
            }
        }
        let current = file_at(to).or_else(|| self.commit_dir_files(to).into_iter().next());
        let Some(current) = current else {
            return;
        };
        self.git.commit.selection_root = None;
        marked.insert(current.clone(), rows.group_of(to));
        self.git.commit.anchor = file_at(from).or(Some(current.clone()));
        self.git.commit.marked = marked;
        self.set_commit_cursor(&current, Some(to));
        self.git.commit.selected = Some(current);
        self.reveal_commit_selection();
    }

    /// 让选中的文件露在列表里：盖在固定的组、目录下面、或者已滚出列表时，滚到它正好露出来。
    pub(in crate::app) fn reveal_commit_selection(&mut self) {
        // 当前仓库一节收起着：选中的文件不在列表里，不滚动（键盘移动选中时先展开，见
        // `App::unfold_current_section`）。
        if self.git.commit.selection_root.is_some() || self.current_section_folded() {
            return;
        }
        let Some(status) = self.git.status.as_ref() else {
            return;
        };
        let rows = self.commit_rows();
        let Some(i) = self.git.commit.selected.as_deref().and_then(|path| {
            let index = status.entries.iter().position(|e| e.path == path)?;
            rows.file_row(index, self.commit_preferred_group(path))
        }) else {
            return;
        };
        let list = self.commit_parts().list;
        // 多仓库时改动列表排在其他仓库的各行和当前仓库的标题行下面。
        let before = self.commit_rows_before() as f32 * COMMIT_ROW;
        let (top, bottom) = (
            before + i as f32 * COMMIT_ROW,
            before + (i + 1) as f32 * COMMIT_ROW,
        );
        // 只在固定行遮住该行时才滚：滚到该行正好露在它所在的组、目录（层数对应的行数，不超过
        // 能固定的层数）下面。已经露出的不动，单击列表不会跳、顶上固定的行也不会变。
        let covered = self
            .commit_sticky(&rows)
            .iter()
            .map(|s| s.rect.bottom() - list.y)
            .fold(0.0, f32::max);
        let before = self.git.commit.scroll;
        if top - self.git.commit.scroll < covered {
            let pinned = rows[i].level().min(self.commit_sticky_max()) as f32 * COMMIT_ROW;
            self.git.commit.scroll = (top - pinned).max(0.0);
        } else if top < self.git.commit.scroll {
            self.git.commit.scroll = top;
        } else if bottom > self.git.commit.scroll + list.h {
            self.git.commit.scroll = bottom - list.h;
        }
        self.glide_pane(ScrollTarget::Commit, before);
    }

    /// 第 `parent` 行的组或目录刚收起或展开时，开始展开或收起的动画。
    ///
    /// `before` 是变化之前的各行。子行从第 `parent` 行下方逐渐显示（或收回），其后的各行随之移动。
    ///
    /// 动态效果关闭时直接到位。
    pub(super) fn start_commit_motion(&mut self, before: Rc<CommitRows>, parent: usize) {
        let after = self.commit_rows();
        let expanding = after.len() > before.len();
        let count = after.len().abs_diff(before.len());
        if count == 0 {
            self.git.commit.motion = None;
            return;
        }
        // 动画期间按行数较多的状态画：展开时画展开后的行，收起时画收起前的行（收回的行还在）。
        self.git.commit.fold_motion = None;
        let rows = if expanding { after } else { before };
        let version = self.commit_rows_version();
        self.git.commit.motion = self
            .clock(crate::app::animation::TREE_ANIMATION)
            .map(|clock| CommitMotion {
                rows,
                version,
                parent,
                count,
                expanding,
                clock,
            });
    }

    /// 仓库状态或列表排列换过之后丢弃展开、收起的动画：它记录的行不能再按新的状态绘制。
    pub(crate) fn drop_outdated_commit_motion(&mut self) {
        let version = self.commit_rows_version();
        let motion = &mut self.git.commit.motion;
        if motion.as_ref().is_some_and(|m| m.version != version) {
            *motion = None;
        }
    }

    /// 最多固定几层：[`STICKY_MAX`]，也不超过列表高度的四成。
    fn commit_sticky_max(&self) -> usize {
        let list = self.commit_parts().list;
        ((list.h * 0.4 / COMMIT_ROW).floor() as usize).min(STICKY_MAX)
    }

    /// 固定在列表顶部的组、目录，外层在前（规则与 `tree_sticky` 相同）。
    ///
    /// 逐层往下找：已经固定了 n 层时，看紧挨着这些层下面露出的那一行。它在第 n 层的上级（组或
    /// 目录）是下一个固定的；它自己就是第 n 层的组、目录、而且上沿已经滚到固定的位置之上时，
    /// 固定它自己。这一层最后一行的下沿滚到固定的位置之下时，它被往上推，下面不再固定别的。
    pub(crate) fn commit_sticky(&self, rows: &[CommitRow]) -> Vec<CommitSticky> {
        let list = self.commit_parts().list;
        let scroll = self.commit_block_scroll();
        let max = self.commit_sticky_max();
        let mut stack: Vec<CommitSticky> = Vec::new();
        while stack.len() < max {
            let level = stack.len();
            let top = list.y + level as f32 * COMMIT_ROW;
            let first = ((scroll + level as f32 * COMMIT_ROW) / COMMIT_ROW).floor() as usize;
            let Some(row) = rows.get(first) else {
                break;
            };
            let row_top = list.y + first as f32 * COMMIT_ROW - scroll;
            let index = if row.level() > level {
                match rows[..first].iter().rposition(|r| r.level() <= level) {
                    Some(i) if rows[i].level() == level && rows[i].is_container() => i,
                    _ => break,
                }
            } else if row.level() == level && row.is_container() && row_top < top - 0.5 {
                first
            } else {
                break;
            };
            let count = rows[index + 1..]
                .iter()
                .take_while(|r| r.level() > level)
                .count();
            if count == 0 {
                break;
            }
            let bottom = list.y + (index + count + 1) as f32 * COMMIT_ROW - scroll;
            let y = top.min(bottom - COMMIT_ROW);
            stack.push(CommitSticky {
                row: index,
                level,
                rect: Rect::new(list.x, y, list.w, COMMIT_ROW),
            });
            if y < top {
                break;
            }
        }
        stack
    }

    /// 返回选中文件在 `rows` 中的行号。
    ///
    /// 选中文件位于收起的目录（或组）中而不可见时，返回包含该文件的最内层收起目录（或组）的行号。
    /// 没有选中文件时为 `None`。
    fn commit_anchor(&self, rows: &CommitRows) -> Option<usize> {
        let (status, root) = (self.git.status.as_ref()?, self.git.root.as_deref()?);
        let selected = self.git.commit.selected.as_deref()?;
        let index = status.entries.iter().position(|e| e.path == selected)?;
        let entry = &status.entries[index];
        // 目录排在其子目录之前，因此最后一个包含该文件的行即最内层。
        rows.iter().rposition(|row| match row {
            CommitRow::File { index: i, .. } => *i == index,
            CommitRow::Group(group) => self.git.commit.group_holds(Some(root), *group, entry),
            CommitRow::Dir { group, dir, .. } => {
                self.git.commit.group_holds(Some(root), *group, entry)
                    && entry.path.starts_with(root.join(dir))
            }
        })
    }

    /// 以动画收起或展开第 `row` 行（组或目录），滚动位置不超过新的末尾。
    /// 递归收起或展开第 `row` 行的目录（`⌥` 单击）：展开的目录连同各级子目录一起收起，收起的
    /// 目录展开到底。只改内存中的记录，不访问磁盘。
    pub(super) fn toggle_commit_dir_recursively(&mut self, row: usize) {
        let before = self.commit_rows();
        let (Some(CommitRow::Dir { group, dir, .. }), Some(status), Some(root)) = (
            before.get(row),
            self.git.status.as_ref(),
            self.git.root.as_deref(),
        ) else {
            return;
        };
        let collapse = !self.git.commit.dir_collapsed(*group, dir);
        self.git
            .commit
            .set_dir_tree_collapsed(status, root, (*group, dir), collapse);
        self.start_commit_motion(Rc::clone(&before), row);
        self.git.commit.scroll = self.git.commit.scroll.min(self.commit_max_scroll());
    }

    pub(super) fn toggle_commit_row(&mut self, row: usize) {
        let before = self.commit_rows();
        match before.get(row) {
            Some(CommitRow::Group(group)) => self.git.commit.toggle_group(*group),
            Some(CommitRow::Dir { group, dir, .. }) => {
                self.git.commit.toggle_dir(*group, dir.clone());
            }
            _ => return,
        }
        self.start_commit_motion(before, row);
        self.git.commit.scroll = self.git.commit.scroll.min(self.commit_max_scroll());
    }

    /// 对更改列表中选中的文件执行 `action`（显示差异、打开源文件、回滚），返回是否已处理。
    ///
    /// 焦点不在更改列表上时不处理，按键继续交给其他绑定。
    pub(in crate::app) fn run_changes_action(&mut self, action: winc_keymap::Action) -> bool {
        use winc_keymap::Action;
        if self.focus != Focus::CommitList {
            return false;
        }
        let Some(current) = self.git.commit.selected.clone() else {
            return true;
        };
        let paths = self.commit_selection();
        match action {
            // 选中时差异已在预览标签中：焦点移过去；尚未打开时先打开。
            Action::ChangesShowDiff => {
                let shown = (self.editor.active())
                    .and_then(|doc| doc.diff.as_deref())
                    .is_some_and(|view| view.repo_path.as_deref() == Some(current.as_path()));
                if shown {
                    self.set_focus(Focus::Editor);
                } else {
                    self.preview_commit_selection(current, true);
                }
            }
            Action::ChangesOpenSource => {
                let files: Vec<&PathBuf> = (paths.iter())
                    .filter(|path| self.may_be_file(path))
                    .collect();
                for path in &files {
                    self.open_path(path);
                }
                if !files.is_empty() {
                    self.set_focus(Focus::Editor);
                }
            }
            _ => self.confirm_commit_rollback(paths),
        }
        self.request_redraw();
        true
    }

    /// 聚焦改动列表，沿用已有选区；没有选区时预览第一个可见文件。
    pub(in crate::app) fn focus_commit_list(&mut self) {
        self.show_commit_sidebar();
        self.ime.field_preedit.clear();
        self.set_focus(Focus::CommitList);
        self.request_redraw();
        if self.git.commit.selection_root.is_some() && !self.commit_selection().is_empty() {
            return;
        }
        self.unfold_current_section();
        let Some(status) = &self.git.status else {
            return;
        };
        let selected = self.git.commit.selected.as_deref();
        if selected.is_some_and(|path| status.entries.iter().any(|e| e.path == path)) {
            self.reveal_commit_selection();
        } else {
            let rows = self.commit_rows();
            if let Some((row, index)) = rows.visible_files().next() {
                let path = status.entries[index].path.clone();
                self.select_commit_file_in(path, rows.group_of(row), false);
            }
        }
    }

    /// 处理改动列表中的按键。
    ///
    /// `↑` `↓` 选择并预览，`Home` `End` 移到第一个、最后一个文件，`PageUp` `PageDown` 翻页，
    /// 以上按键配合 `⇧` 时扩展选区；`←` `→` 收起、展开选中文件所在的目录；空格切换勾选；
    /// `⌫` 回滚选中的文件；回车打开文件；`Tab` 移到提交信息；`Esc` 先缩小为单选，再回到编辑区。
    pub(in crate::app) fn on_key_commit_list(&mut self, event: &KeyEvent) {
        self.commit_list_key(&event.logical_key);
    }

    /// [`App::on_key_commit_list`] 按下的是 `key` 时做的事。
    pub(in crate::app) fn commit_list_key(&mut self, key: &Key) {
        // 选中的是其他仓库的文件：回车、`⌫`、空格作用于该文件，方向键回到当前仓库的列表。
        if self.git.commit.selection_root.is_some() && self.other_selection_key(key) {
            return;
        }
        let rows = self.commit_rows();
        let Some(status) = self.git.status.as_ref() else {
            return;
        };
        let files: Vec<_> = rows.visible_files().collect();
        let at = self.git.commit.selected.as_deref().and_then(|path| {
            let index = status.entries.iter().position(|e| e.path == path)?;
            let row = rows.file_row(index, self.commit_preferred_group(path))?;
            files.iter().position(|&(r, _)| r == row)
        });
        // 选中文件所在的行；文件被收起而不可见时为收起它的目录（或组）所在的行。
        let anchor = self.commit_anchor(&rows);
        // 要用到的那个文件的路径先取出来，下面改 `self` 时不再借着状态。
        let path = |i: usize| files.get(i).map(|&(_, f)| status.entries[f].path.clone());
        // 翻页距离为可见整行数减一，保留一行上下文；落在该行或其后第一个文件上，
        // 跳过组、目录行，到达两端时停在第一个、最后一个文件。
        let page = ((self.commit_parts().list.h / COMMIT_ROW).floor() as usize)
            .saturating_sub(1)
            .max(1);
        let last = files.len().checked_sub(1);
        let paged = |i: usize, down: bool| {
            let row = files[i].0;
            if down {
                let goal = row + page;
                files.iter().position(|&(r, _)| r >= goal).or(last)
            } else {
                let goal = row.saturating_sub(page);
                files.iter().rposition(|&(r, _)| r <= goal).or(Some(0))
            }
        };
        let moved = match (key, at) {
            // 选中文件已被收起：从收起它的行开始向下或向上查找。
            (Key::Named(NamedKey::ArrowDown), None) if anchor.is_some() => {
                files.iter().position(|&(r, _)| Some(r) > anchor)
            }
            (Key::Named(NamedKey::ArrowUp), None) if anchor.is_some() => {
                files.iter().rposition(|&(r, _)| Some(r) < anchor)
            }
            (Key::Named(NamedKey::ArrowUp | NamedKey::ArrowDown), None) => Some(0),
            (Key::Named(NamedKey::ArrowDown), Some(i)) => Some(i + 1),
            (Key::Named(NamedKey::ArrowUp), Some(i)) => i.checked_sub(1),
            (Key::Named(NamedKey::Home), _) => Some(0),
            (Key::Named(NamedKey::End), _) => last,
            (Key::Named(NamedKey::PageUp | NamedKey::PageDown), None) => Some(0),
            (Key::Named(NamedKey::PageDown), Some(i)) => paged(i, true),
            (Key::Named(NamedKey::PageUp), Some(i)) => paged(i, false),
            (Key::Named(NamedKey::Enter), Some(i)) => Some(i),
            _ => None,
        };
        let target = moved.and_then(path);
        let row = moved.and_then(|i| files.get(i)).map(|&(row, _)| row);
        if target.is_some() {
            self.unfold_current_section();
        }

        match key {
            Key::Named(
                NamedKey::ArrowUp
                | NamedKey::ArrowDown
                | NamedKey::Home
                | NamedKey::End
                | NamedKey::PageUp
                | NamedKey::PageDown,
            ) => {
                if let (Some(next), Some(row)) = (target, row) {
                    if self.pointer.modifiers.shift_key() {
                        self.select_commit_rows(row);
                    } else {
                        self.set_commit_cursor(&next, Some(row));
                        self.select_commit_file(next);
                    }
                }
            }
            // `←` 收起选中文件所在的目录，再次按下时收起上一级；`→` 逐级展开，直到文件重新可见。
            Key::Named(NamedKey::ArrowLeft) => {
                let parent = anchor.and_then(|a| {
                    let level = rows[a].level();
                    (0..a).rev().find(|&r| rows[r].level() < level)
                });
                if let Some(row) = parent {
                    self.toggle_commit_row(row);
                }
            }
            Key::Named(NamedKey::ArrowRight) => {
                if let Some(row) = anchor.filter(|_| at.is_none()) {
                    self.toggle_commit_row(row);
                    self.reveal_commit_selection();
                }
            }
            Key::Named(NamedKey::Space) => {
                if let Some(i) = at {
                    self.toggle_commit_check(files[i].1);
                }
            }
            // `⌫` 确认后回滚选中的文件。
            Key::Named(NamedKey::Backspace | NamedKey::Delete) => {
                let paths = self.commit_selection();
                if !paths.is_empty() {
                    self.confirm_commit_rollback(paths);
                }
            }
            Key::Named(NamedKey::Enter) => {
                if let Some(path) = target
                    && self.may_be_file(&path)
                {
                    self.open_path(&path);
                    self.set_focus(Focus::Editor);
                }
            }
            // 没有提交卡片（没有更改）时提交信息不在屏幕上，焦点留在列表里。
            Key::Named(NamedKey::Tab) if self.commit_compose_shown() => {
                self.set_focus(Focus::CommitMessage);
            }
            Key::Named(NamedKey::Escape) if self.commit_multi_selected() => {
                if let Some(path) = self.git.commit.selected.clone() {
                    self.select_commit_file(path);
                }
            }
            Key::Named(NamedKey::Escape) if self.editor.active.is_some() => {
                self.set_focus(Focus::Editor);
            }
            _ => {}
        }
        self.request_redraw();
    }
}

/// 按 `state` 的收起、平铺设置排出 `status` 的各行，按（`generation`，排列设置的版本）缓存在
/// `state` 中；没有状态或仓库时返回空的列表。
fn rows_of(
    state: &CommitState,
    status: Option<&Status>,
    root: Option<&Path>,
    generation: u64,
) -> Rc<CommitRows> {
    let (Some(status), Some(root)) = (status, root) else {
        return Rc::default();
    };
    let key = (generation, state.layout);
    let mut cache = state.rows.borrow_mut();
    if let Some((built, rows)) = cache.as_ref()
        && *built == key
    {
        return Rc::clone(rows);
    }
    let rows = Rc::new(state.build_rows(status, root));
    *cache = Some((key, Rc::clone(&rows)));
    rows
}
