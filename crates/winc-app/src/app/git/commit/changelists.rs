//! 自定义本地变更列表（Changelists）：按仓库管理自定义分组、活动列表、文件归属与持久化勾选。

use winc_config::{ChangelistNameError, RepoChangelists};

use super::*;

/// 判定为拖动的鼠标移动距离（逻辑像素），与文件树 `TreeDrag` 一致。
const COMMIT_DRAG_THRESHOLD: f32 = 4.0;

/// 提交视图中正在拖动的文件。
#[derive(Debug, Clone)]
pub(crate) struct CommitDrag {
    /// 拖动的文件列表（按在多选的文件上时为整个选区，否则仅该文件）。
    pub paths: Vec<PathBuf>,
    /// 单文件拖动时显示的短文件名。
    pub name: String,
    /// 按下时的窗口坐标（逻辑像素）。
    origin: (f32, f32),
    /// 是否超过拖动阈值。
    pub active: bool,
    /// 当前悬停的目标分组（`Changes` 或 `Custom(id)`）；放回原组或不在有效组上时为 `None`。
    pub target: Option<CommitGroup>,
    /// 光标是否已离开窗口。离开期间松开时不放下，光标回到窗口后继续拖动。
    outside: bool,
    /// 未拖动时按原目标处理单击。刷新后下标可能指向别的文件，松开时核对路径。
    source: CommitTarget,
    path: PathBuf,
    /// 只有当前仓库的勾选式列表允许在变更列表之间移动文件。
    changelist_root: Option<PathBuf>,
}

/// 将绝对路径 `path` 转为相对仓库根目录 `root` 的路径。
pub(in crate::app::git) fn relative_path(root: &Path, path: &Path) -> PathBuf {
    path.strip_prefix(root).unwrap_or(path).to_path_buf()
}

impl CommitState {
    /// 返回仓库 `root` 的变更列表记录。
    pub(crate) fn repo_changelists(&self, root: &Path) -> Option<&RepoChangelists> {
        self.changelists.get(root)
    }

    /// 仓库 `root` 是否创建了至少一个自定义变更列表。
    pub(crate) fn has_custom_changelists(&self, root: &Path) -> bool {
        self.changelists
            .get(root)
            .is_some_and(RepoChangelists::has_custom)
    }

    /// 仓库 `root` 的活动变更列表编号；`None` 表示默认列表（「更改」）。
    pub(crate) fn active_changelist(&self, root: &Path) -> Option<u32> {
        self.changelists.get(root).and_then(|c| c.active)
    }

    /// 组 `group` 是否为仓库 `root` 当前的活动列表（仅在勾选式且存在自定义列表时为真）。
    pub(crate) fn is_active_group(&self, root: &Path, group: CommitGroup) -> bool {
        if self.staging || !self.has_custom_changelists(root) {
            return false;
        }
        let active = self.active_changelist(root);
        match group {
            CommitGroup::Changes => active.is_none(),
            CommitGroup::Custom(id) => active == Some(id),
            _ => false,
        }
    }

    /// 返回仓库 `root` 在当前视图模式下各组自上而下的顺序。
    pub(crate) fn groups_for(&self, root: Option<&Path>) -> Vec<CommitGroup> {
        if self.staging {
            return vec![
                CommitGroup::Conflicts,
                CommitGroup::Staged,
                CommitGroup::Changes,
            ];
        }
        let mut groups = vec![CommitGroup::Conflicts, CommitGroup::Changes];
        if let Some(changelists) = root.and_then(|r| self.changelists.get(r)) {
            groups.extend(changelists.lists.iter().map(|l| CommitGroup::Custom(l.id)));
        }
        groups.push(CommitGroup::Untracked);
        groups
    }

    /// 返回文件 `path` 在仓库 `root` 中所属的自定义列表编号；归属默认列表时返回 `None`。
    pub(crate) fn file_changelist(&self, root: &Path, path: &Path) -> Option<u32> {
        let changelists = self.changelists.get(root)?;
        changelists.owner(path.strip_prefix(root).unwrap_or(path))
    }

    /// 文件 `entry` 在仓库 `root` 下是否属于组 `group`。
    pub(crate) fn group_holds(
        &self,
        root: Option<&Path>,
        group: CommitGroup,
        entry: &Entry,
    ) -> bool {
        let plain = !entry.conflicted();
        if self.staging {
            return match group {
                CommitGroup::Conflicts => entry.conflicted(),
                CommitGroup::Staged => plain && entry.staged.is_some(),
                CommitGroup::Changes => plain && entry.unstaged.is_some(),
                CommitGroup::Custom(_) | CommitGroup::Untracked => false,
            };
        }
        let owner = root.and_then(|r| self.file_changelist(r, &entry.path));
        match group {
            CommitGroup::Conflicts => entry.conflicted(),
            CommitGroup::Staged => false,
            CommitGroup::Custom(id) => plain && owner == Some(id),
            CommitGroup::Changes => plain && !entry.untracked() && owner.is_none(),
            CommitGroup::Untracked => plain && entry.untracked() && owner.is_none(),
        }
    }

    /// 组 `group` 显示的标题。
    pub(crate) fn group_title(&self, root: Option<&Path>, group: CommitGroup) -> String {
        if let CommitGroup::Custom(id) = group
            && let Some(name) = root
                .and_then(|r| self.changelists.get(r))
                .and_then(|c| c.list(id))
                .map(|l| l.name.clone())
        {
            return name;
        }
        group.title().to_owned()
    }

    /// 从持久化数据恢复仓库 `root` 的勾选记录到当前 `picks`。
    pub(in crate::app::git) fn restore_picks_for(&mut self, root: &Path) {
        self.restore_other_checks();
        if let Some(data) = self.changelists.get(root) {
            self.picks
                .load_persisted(root, &data.unchecked, &data.checked_untracked);
        } else {
            self.picks.reset();
        }
    }

    /// 将仓库 `root` 中 `entries` 各文件的勾选状态写入内存中的 `changelists` 映射。
    pub(in crate::app::git) fn record_picks(
        &mut self,
        root: &Path,
        entries: &[Entry],
        checked: bool,
    ) {
        let files: Vec<(PathBuf, bool)> = (entries.iter())
            .map(|e| (relative_path(root, &e.path), e.untracked()))
            .collect();
        let data = self.changelists.entry(root.to_path_buf()).or_default();
        data.set_checked_all(&files, checked);
        if data.is_empty() {
            self.changelists.remove(root);
        }
    }

    /// 将仓库 `root` 的最新状态同步到活动变更列表：仅把新出现的已跟踪改动自动归入活动自定义列表。
    /// 返回 `true` 表示 `changelists` 发生了变化需要持久化。
    pub(in crate::app::git) fn sync_status_to_active(
        &mut self,
        root: &Path,
        status: &Status,
    ) -> bool {
        let current: HashSet<PathBuf> = status
            .entries
            .iter()
            .filter(|e| !e.conflicted() && !e.untracked())
            .map(|e| relative_path(root, &e.path))
            .collect();
        let mut changed = false;
        if let Some(previous) = self.seen_tracked.get(root)
            && let Some(active_id) = self.active_changelist(root)
        {
            let new_files: Vec<PathBuf> = current
                .iter()
                .filter(|rel| !previous.contains(*rel))
                .filter(|rel| {
                    self.changelists
                        .get(root)
                        .and_then(|c| c.owner(rel))
                        .is_none()
                })
                .cloned()
                .collect();
            if !new_files.is_empty()
                && let Some(data) = self.changelists.get_mut(root)
            {
                data.move_files(&new_files, Some(active_id));
                changed = true;
            }
        }
        self.seen_tracked.insert(root.to_path_buf(), current);
        if changed {
            self.layout += 1;
        }
        changed
    }

    /// 提交或回滚成功后，从仓库 `root` 的自定义列表和勾选状态中清理已恢复干净的文件。
    pub(in crate::app::git) fn prune_changelist_paths(
        &mut self,
        root: &Path,
        paths: &[PathBuf],
    ) -> bool {
        if paths.is_empty() {
            return false;
        }
        let rels: Vec<PathBuf> = paths.iter().map(|p| relative_path(root, p)).collect();
        let mut changed = false;
        if let Some(data) = self.changelists.get_mut(root) {
            let before = data.clone();
            data.prune_paths(&rels);
            changed = *data != before;
            if data.is_empty() {
                self.changelists.remove(root);
            }
        }
        if changed {
            self.layout += 1;
        }
        changed
    }
}

impl App {
    /// 新窗口读出状态之后，从 `self.state.changelists` 载入各仓库的自定义变更列表。
    pub(crate) fn load_changelists_from_state(&mut self) {
        self.sync_changelists();
        if let Some(root) = self.git.root.clone() {
            self.git.commit.restore_picks_for(&root);
        }
    }

    /// 各仓库的变更列表换成 `self.state.changelists` 中的（其他窗口可能改过），当前的勾选不变。
    pub(in crate::app) fn sync_changelists(&mut self) {
        self.git.commit.changelists = self
            .state
            .changelists
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        self.git.commit.layout += 1;
    }

    /// 将仓库 `root` 的变更列表与勾选状态写回 `state.json`。
    pub(in crate::app::git) fn persist_changelists(&mut self, root: &Path) {
        let key = root.to_path_buf();
        let value = self
            .git
            .commit
            .changelists
            .get(root)
            .filter(|c| !c.is_empty())
            .cloned();
        self.update_state(move |state| match value {
            Some(data) => {
                state.changelists.insert(key, data);
            }
            None => {
                state.changelists.remove(&key);
            }
        });
    }

    /// 仓库 `root` 中的文件回滚成功：整个回滚到 `HEAD` 的 `whole` 移出变更列表，勾选回到默认。
    /// 只放弃了勾上的改动的 `partial` 留下的都是勾掉的改动，取消勾选。
    pub(super) fn forget_rolled_back(
        &mut self,
        root: &Path,
        whole: &[PathBuf],
        partial: &[PathBuf],
    ) {
        if self.git.commit.prune_changelist_paths(root, whole) {
            self.persist_changelists(root);
        }
        if self.git.root.as_deref() == Some(root) {
            self.git.commit.picks.forget(whole);
            for path in partial {
                self.git.commit.picks.set(path, false);
            }
        }
    }

    /// 打开新建变更列表的输入条；`move_paths` 非空时创建后立即将这些文件移入新列表。
    pub(in crate::app) fn open_new_changelist_prompt(
        &mut self,
        root: PathBuf,
        move_paths: Vec<PathBuf>,
    ) {
        let field = crate::field::TextField::default();
        self.open_prompt(
            crate::app::PromptKind::NewChangelist { root, move_paths },
            field,
        );
    }

    /// 打开重命名变更列表的输入条。
    pub(in crate::app) fn open_rename_changelist_prompt(&mut self, root: PathBuf, id: u32) {
        let Some(name) = self
            .git
            .commit
            .changelists
            .get(&root)
            .and_then(|c| c.list(id))
            .map(|l| l.name.clone())
        else {
            return;
        };
        let mut field = crate::field::TextField::default();
        field.set_text(&name);
        field.select_all();
        self.open_prompt(crate::app::PromptKind::RenameChangelist { root, id }, field);
    }

    /// 创建自定义变更列表；若 `move_paths` 非空则将其移入新列表。
    pub(in crate::app) fn create_changelist(
        &mut self,
        root: PathBuf,
        name: &str,
        move_paths: Vec<PathBuf>,
        set_active: bool,
    ) -> bool {
        let result = self
            .git
            .commit
            .changelists
            .entry(root.clone())
            .or_default()
            .create(name, set_active);
        let id = match result {
            Ok(id) => id,
            Err(ChangelistNameError::Empty) => {
                self.flash(t!("git-changelist-name-empty"));
                return false;
            }
            Err(ChangelistNameError::Duplicate) => {
                self.flash(t!("git-changelist-name-duplicate"));
                return false;
            }
        };
        if !move_paths.is_empty() {
            let rels: Vec<PathBuf> = move_paths.iter().map(|p| relative_path(&root, p)).collect();
            if let Some(data) = self.git.commit.changelists.get_mut(&root) {
                data.move_files(&rels, Some(id));
            }
        }
        self.git.commit.layout += 1;
        self.persist_changelists(&root);
        self.request_redraw();
        true
    }

    /// 重命名自定义变更列表。
    pub(in crate::app) fn rename_changelist(&mut self, root: PathBuf, id: u32, name: &str) -> bool {
        let Some(data) = self.git.commit.changelists.get_mut(&root) else {
            return false;
        };
        match data.rename(id, name) {
            Ok(()) => {
                self.git.commit.layout += 1;
                self.persist_changelists(&root);
                self.request_redraw();
                true
            }
            Err(ChangelistNameError::Empty) => {
                self.flash(t!("git-changelist-name-empty"));
                false
            }
            Err(ChangelistNameError::Duplicate) => {
                self.flash(t!("git-changelist-name-duplicate"));
                false
            }
        }
    }

    /// 删除自定义变更列表：不丢弃磁盘修改，将其下文件移回默认列表。
    pub(in crate::app) fn delete_changelist(&mut self, root: PathBuf, id: u32) {
        let deleted = self
            .git
            .commit
            .changelists
            .get_mut(&root)
            .is_some_and(|data| data.delete(id));
        if !deleted {
            return;
        }
        if self
            .git
            .commit
            .changelists
            .get(&root)
            .is_some_and(RepoChangelists::is_empty)
        {
            self.git.commit.changelists.remove(&root);
        }
        self.git.commit.collapsed.remove(&CommitGroup::Custom(id));
        self.git
            .commit
            .collapsed_dirs
            .remove(&CommitGroup::Custom(id));
        self.git
            .commit
            .other_folds
            .remove(&(root.clone(), Some(OtherGroup::Custom(id))));
        self.git
            .commit
            .other_collapsed_dirs
            .retain(|(r, g, _)| !(r == &root && *g == OtherGroup::Custom(id)));
        self.git.commit.layout += 1;
        self.persist_changelists(&root);
        self.request_redraw();
    }

    /// 设定仓库 `root` 的活动变更列表（`None` 为默认列表）。
    pub(in crate::app) fn set_active_changelist(&mut self, root: PathBuf, id: Option<u32>) {
        let Some(data) = self.git.commit.changelists.get_mut(&root) else {
            return;
        };
        if data.active == id {
            return;
        }
        data.set_active(id);
        self.git.commit.layout += 1;
        self.persist_changelists(&root);
        self.request_redraw();
    }

    /// 将仓库 `root` 中的 `paths`（跳过冲突文件）移动到目标变更列表 `target`（`None` 为默认列表）。
    pub(in crate::app) fn move_paths_to_changelist(
        &mut self,
        root: PathBuf,
        paths: Vec<PathBuf>,
        target: Option<u32>,
    ) {
        let conflicted = |status: &Status| -> HashSet<PathBuf> {
            let entries = status.entries.iter().filter(|e| e.conflicted());
            entries.map(|e| e.path.clone()).collect()
        };
        let conflicted = self.status_in(&root, conflicted).unwrap_or_default();
        let rels: Vec<PathBuf> = paths
            .iter()
            .filter(|p| !conflicted.contains(*p))
            .map(|p| relative_path(&root, p))
            .collect();
        if rels.is_empty() {
            return;
        }
        let Some(data) = self.git.commit.changelists.get_mut(&root) else {
            return;
        };
        data.move_files(&rels, target);
        if data.is_empty() {
            self.git.commit.changelists.remove(&root);
        }
        self.git.commit.layout += 1;
        self.persist_changelists(&root);
        self.request_redraw();
    }

    /// 正在进行的变更列表文件拖动（未超过阈值时为 `None`）。
    pub(crate) fn commit_dragging(&self) -> Option<&CommitDrag> {
        self.git.commit.drag.as_ref().filter(|d| d.active)
    }

    /// 拖动中当前悬停的有效目标分组。
    pub(crate) fn commit_drag_target(&self) -> Option<CommitGroup> {
        self.commit_dragging().and_then(|d| d.target)
    }

    fn commit_drag_file(&self, target: CommitTarget) -> Option<PathBuf> {
        match target {
            CommitTarget::File(i) if self.git.commit.hits_generation == self.git.generation => {
                Some(self.commit_entry(i)?.path.clone())
            }
            CommitTarget::OtherFile(repo, i) | CommitTarget::OtherStagedFile(repo, i) => {
                self.other_status(repo, |_, status| Some(status.entries.get(i)?.path.clone()))?
            }
            _ => None,
        }
    }

    /// 松开时再处理单击，以免拖动打开差异预览或缩窄多选范围。
    pub(in crate::app) fn begin_commit_drag(&mut self, source: CommitTarget) -> bool {
        if self.command_held() || self.pointer.modifiers.shift_key() {
            return false;
        }
        let Some(path) = self.commit_drag_file(source) else {
            return false;
        };
        let changelist_root = match source {
            CommitTarget::File(i)
                if !self.git.commit.staging()
                    && self.commit_entry(i).is_some_and(|e| !e.conflicted()) =>
            {
                self.git
                    .root
                    .as_ref()
                    .filter(|root| self.git.commit.has_custom_changelists(root))
                    .cloned()
            }
            _ => None,
        };
        if changelist_root.is_none() && self.terminal.tab_count() == 0 {
            return false;
        }
        let paths = if self.commit_is_selected(&path) && self.commit_multi_selected() {
            self.commit_selection()
        } else {
            vec![path.clone()]
        };
        let name = winc_editor::display_name(&path).into_owned();
        self.git.commit.drag = Some(CommitDrag {
            paths,
            name,
            origin: self.pointer.mouse,
            active: false,
            target: None,
            outside: false,
            source,
            path,
            changelist_root,
        });
        true
    }

    /// 鼠标移动时更新变更列表拖动状态与目标分组。
    pub(in crate::app) fn drag_commit_item(&mut self, x: f32, y: f32) {
        let Some(drag) = self.git.commit.drag.as_mut() else {
            return;
        };
        if !drag.active {
            if (x - drag.origin.0).hypot(y - drag.origin.1) < COMMIT_DRAG_THRESHOLD {
                return;
            }
            drag.active = true;
            self.pointer.last_click = None;
            self.git.preview_seq += 1;
        }
        let target = self.commit_drag_group_at(x, y);
        if let Some(drag) = self.git.commit.drag.as_mut() {
            drag.target = target;
            drag.outside = false;
        }
        self.request_redraw();
    }

    /// 光标离开窗口时清除目标分组，保留拖动。
    pub(in crate::app) fn leave_commit_drag(&mut self) {
        if let Some(drag) = self.git.commit.drag.as_mut() {
            drag.target = None;
            drag.outside = true;
            self.request_redraw();
        }
    }

    /// 计算窗口坐标 `(x, y)` 处可投放的有效变更列表分组；所有被拖文件已在该组时返回 `None`。
    fn commit_drag_group_at(&self, x: f32, y: f32) -> Option<CommitGroup> {
        let root = self.git.root.as_deref()?;
        let drag = self.git.commit.drag.as_ref()?;
        if drag.changelist_root.as_deref() != Some(root) {
            return None;
        }
        let hit = winc_layout::hit(&self.hits.commit, x, y)?;
        let group = match hit {
            CommitTarget::Group(g) | CommitTarget::GroupCheck(g) => Some(g),
            CommitTarget::Dir(row) | CommitTarget::DirCheck(row) => {
                self.commit_rows().group_of(row)
            }
            CommitTarget::File(i) | CommitTarget::Check(i) => {
                let entry = self.commit_entry(i)?;
                if entry.conflicted() {
                    None
                } else {
                    match self.git.commit.file_changelist(root, &entry.path) {
                        Some(id) => Some(CommitGroup::Custom(id)),
                        None if entry.untracked() => None,
                        None => Some(CommitGroup::Changes),
                    }
                }
            }
            _ => None,
        }?;
        let target_id = match group {
            CommitGroup::Changes => None,
            CommitGroup::Custom(id) => Some(id),
            _ => return None,
        };
        let moves_any = drag
            .paths
            .iter()
            .any(|p| self.git.commit.file_changelist(root, p) != target_id);
        moves_any.then_some(group)
    }

    /// 松开鼠标左键时完成变更列表拖动；未超过阈值且有暂缓单击时，补执行单击选中。
    pub(in crate::app) fn release_commit_item(&mut self) {
        let Some(drag) = self.git.commit.drag.take() else {
            return;
        };
        if drag.active {
            let (x, y) = self.pointer.mouse;
            if drag.outside {
                // 记录的光标位置仍在窗口内，不能作为落点。
            } else if let Some(group) = self.terminal_drop_group(x, y) {
                self.drop_paths_on_terminal(group, x, y, &drag.paths);
            } else if let Some(group) = drag.target
                && let Some(root) = drag.changelist_root
            {
                let target = match group {
                    CommitGroup::Custom(id) => Some(id),
                    _ => None,
                };
                self.move_paths_to_changelist(root, drag.paths, target);
            }
        } else if self.commit_drag_file(drag.source).as_ref() == Some(&drag.path) {
            self.press_commit(drag.source);
        }
        self.request_redraw();
    }

    /// 取消正在进行的变更列表拖动。
    pub(in crate::app) fn cancel_commit_drag(&mut self) {
        if self.git.commit.drag.take().is_some() {
            self.request_redraw();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use winc_editor::git::{Change, Entry, Status};

    fn entry(root: &Path, rel: &str, change: Change) -> Entry {
        let (staged, unstaged) = match change {
            Change::Untracked => (None, Some(Change::Untracked)),
            Change::Conflicted => (Some(Change::Conflicted), Some(Change::Conflicted)),
            other => (None, Some(other)),
        };
        Entry {
            path: root.join(rel),
            staged,
            unstaged,
            from: None,
            is_dir: false,
            is_submodule: false,
        }
    }

    fn status_with(entries: Vec<Entry>) -> Status {
        Status {
            entries,
            ..Status::default()
        }
    }

    #[test]
    fn changelists_group_routing_independent_checks_and_commit_preservation() {
        let root = PathBuf::from("/repo");
        let mut commit = CommitState::default();
        let biz = entry(&root, "src/feature.rs", Change::Modified);
        let cfg = entry(&root, "src/local_config.rs", Change::Modified);
        let conflict = entry(&root, "src/conflict.rs", Change::Conflicted);
        let status = status_with(vec![biz.clone(), cfg.clone(), conflict.clone()]);

        // 无自定义列表时行为与原本完全一致：只有 Conflicts 和 Changes，无 Custom。
        let rows = commit.build_rows(&status, &root);
        assert!(rows.contains(&CommitRow::Group(CommitGroup::Conflicts)));
        assert!(rows.contains(&CommitRow::Group(CommitGroup::Changes)));
        assert!(
            !rows
                .iter()
                .any(|r| matches!(r, CommitRow::Group(CommitGroup::Custom(_))))
        );

        // 先记录当前已有变更，再新建「本地环境」并移入 cfg、取消勾选。
        assert!(!commit.sync_status_to_active(&root, &status));
        let local_id = commit
            .changelists
            .entry(root.clone())
            .or_default()
            .create("本地环境", false)
            .unwrap();
        commit
            .changelists
            .get_mut(&root)
            .unwrap()
            .move_files(&[PathBuf::from("src/local_config.rs")], Some(local_id));
        commit.set_checked(&cfg, false);
        commit.record_picks(&root, std::slice::from_ref(&cfg), false);

        // 冲突文件始终留在 Conflicts；各组勾选状态互不影响。
        assert!(commit.group_holds(Some(&root), CommitGroup::Conflicts, &conflict));
        assert!(!commit.group_holds(Some(&root), CommitGroup::Custom(local_id), &conflict));
        assert_eq!(
            commit.group_state_in(Some(&root), &status, CommitGroup::Changes),
            Some(true)
        );
        assert_eq!(
            commit.group_state_in(Some(&root), &status, CommitGroup::Custom(local_id)),
            None
        );

        // 设为活动列表后，仅新出现的已跟踪变更自动归入活动列表，已有默认列表文件不动。
        commit
            .changelists
            .get_mut(&root)
            .unwrap()
            .set_active(Some(local_id));
        let added = entry(&root, "src/debug.rs", Change::Modified);
        let next_status = status_with(vec![biz.clone(), cfg.clone(), added.clone()]);
        assert!(commit.sync_status_to_active(&root, &next_status));
        assert_eq!(commit.file_changelist(&root, &biz.path), None);
        assert_eq!(commit.file_changelist(&root, &added.path), Some(local_id));

        // 提交默认列表的 biz 后，本地环境列表中的 cfg 仍留在原组且保持未勾选。
        commit.prune_changelist_paths(&root, std::slice::from_ref(&biz.path));
        commit.restore_picks_for(&root);
        assert!(!commit.checked(&cfg));
        assert_eq!(commit.file_changelist(&root, &cfg.path), Some(local_id));

        // 切到暂存区模式时隐藏自定义列表，切回勾选式后保留。
        commit.set_staging(true);
        assert!(!commit.group_holds(Some(&root), CommitGroup::Custom(local_id), &cfg));
        commit.set_staging(false);
        commit.restore_picks_for(&root);
        assert!(commit.group_holds(Some(&root), CommitGroup::Custom(local_id), &cfg));
        assert!(!commit.checked(&cfg));
    }
}
