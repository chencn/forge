//! 日志左侧的分支面板：各行和分支选择器的相同（最近、本地、远程、标签各一组，分支名按 `/`
//! 分出目录，收起、展开的状态也共用）。点一个分支或标签只看它的提交，再点一次看全部；双击签出，
//! 右键是分支的各项操作。

use super::*;
pub(crate) use crate::app::git::branch::picker::BranchRow;
use crate::app::git::branch::picker::{BranchList, branch_rows, without_recent};

/// 分支面板行缓存：（`GitState::refs_version`，查询词，共享的排好各行）。
pub(super) type BranchRowsCache = Option<(u64, Vec<char>, Rc<[BranchRow]>)>;

/// 日志里一个列表（分支面板、改动的文件）展开、收起一行时的一帧（与提交视图里组、目录的动画
/// 相同）。
#[derive(Debug, Clone)]
pub(crate) struct PanelFold<R = Rc<[BranchRow]>> {
    /// 动画期间画的各行：展开时是展开以后的，收起时是收起之前的。
    pub rows: R,
    /// 展开、收起的那一行在 `rows` 里的下标。
    pub parent: usize,
    /// 露出或收回的行数。
    pub count: usize,
    /// 是展开；`false` 是收起。
    pub expanding: bool,
    /// 这一段动画的时钟。
    pub(in crate::app) clock: crate::app::Clock,
}

impl<R> PanelFold<R> {
    /// 已露出的比例：0 是完全收起，1 是完全展开。
    pub fn reveal(&self) -> f32 {
        let eased = self.clock.progress();
        if self.expanding { eased } else { 1.0 - eased }
    }

    /// 还没露出来的高度（逻辑像素）。
    pub fn hidden(&self) -> f32 {
        (1.0 - self.reveal()) * self.count as f32 * BRANCH_ROW
    }
}

/// 选中一个提交以后过多久才去查所在分支。
///
/// 长于按住方向键时连续移动的间隔（系统默认的重复间隔不到 100 ms），连续移动时不查，停下
/// 以后很快就查。
pub(super) const BRANCHES_DELAY: Duration = Duration::from_millis(150);
/// 分支面板一行的高度（逻辑像素），与详情里文件行相同。
pub(crate) const BRANCH_ROW: f32 = LOG_FILE_ROW;

impl App {
    /// 在后台查找包含日志标签 `id` 选中的提交的分支（已经查到或正在查时不再查）；只查选中的，
    /// 不随详情预取：分支多、历史长时较慢，键盘连续移动时只查停下的那个。
    pub(super) fn fetch_log_branches(&mut self, id: DocumentId) {
        let Some(view) = self.log_document(id).and_then(|d| d.log.as_deref()) else {
            return;
        };
        let (Some(details), Some(root)) = (view.details.as_ref(), view.selected_root()) else {
            return;
        };
        let Some(commit) = view.selected.and_then(|i| view.commits.get(i)) else {
            return;
        };
        if !details.matches(commit) {
            return;
        }
        let root = root.to_owned();
        let key = details.key();
        let generation = view.generation();
        if details.branches.is_some()
            || !self
                .git
                .log
                .branches_fetching
                .insert((id, generation, key.clone()))
        {
            return;
        }
        let sender = self.git.log.results.0.clone();
        self.spawn_git(UserEvent::GitLog, move |tool| {
            let cancel = Cancel::default();
            let result = match tool {
                Ok(git) => git.containing_branches(&root, &key.oid, &cancel),
                Err(e) => Err(unusable(&e)),
            };
            let _ = sender.send(Loaded::Branches {
                doc: id,
                generation,
                key,
                result,
            });
        });
    }

    /// 选中了日志标签 `id` 里的一个提交：停下 [`BRANCHES_DELAY`] 以后再查包含它的分支（见
    /// [`App::log_tick`]）。上次没查出来的这次重新查。
    pub(super) fn schedule_log_branches(&mut self, id: DocumentId) {
        if let Some(details) = self
            .log_document_mut(id)
            .and_then(|d| d.log.as_deref_mut()?.details.as_mut())
        {
            details.branches_failed = false;
        }
        self.git.log.branches_due = Some((id, Instant::now() + BRANCHES_DELAY));
    }

    /// 分支面板里的各行：最上面是「全部分支」，其余与分支选择器相同，只是没有「最近」一组
    /// （见 [`without_recent`]）。搜索时用选择器同一套匹配（`needle` / `rate`），并隐去没有
    /// 命中项的组和「全部分支」等范围行。
    ///
    /// 每帧都要用，分支很多（几千个远程分支）时分组、排序不便宜：按引用版本号和搜索词缓存，
    /// 命中时仅递增 `Rc` 引用计数，不比较整表也不复制各行。
    pub(crate) fn log_branch_rows(&self) -> Rc<[BranchRow]> {
        let git = &self.git;
        let text = git.log.branch_filter.text();
        let query = crate::app::input::palette::needle(text);
        let mut cache = self.git.log.branch_rows.borrow_mut();
        if let Some((version, q, rows)) = cache.as_ref()
            && *version == git.refs_version
            && *q == query
        {
            return Rc::clone(rows);
        }
        let list = BranchList {
            branches: &git.branches,
            recent: &git.recent_branches,
            favorites: self.favorite_branches_for_current(),
            query: &query,
            text,
            toggled: &git.branch_folders,
            tags: &git.tags,
        };
        let rows: Rc<[BranchRow]> = without_recent(branch_rows(&list)).into();
        *cache = Some((git.refs_version, query, Rc::clone(&rows)));
        rows
    }

    /// 分支面板第 `i` 行的分支在 `GitState::branches` 中的下标；不是分支的行为 `None`。
    pub(crate) fn log_branch_index(&self, i: usize) -> Option<usize> {
        match self.log_branch_rows().get(i)? {
            BranchRow::Branch { index, .. } => Some(*index),
            _ => None,
        }
    }

    /// 双击了分支面板的第 `i` 行：是分支（不是当前分支）时签出，远程分支签出成同名的本地分支
    /// 并跟踪它，与分支选择器的「签出」相同。
    pub(in crate::app) fn checkout_log_branch_row(&mut self, i: usize) {
        let index = self.log_branch_index(i);
        let branch = index
            .and_then(|index| self.git.branches.get(index))
            .cloned();
        if let Some(branch) = branch.filter(|b| !b.current) {
            self.run_branch_op(crate::app::git::branch::BranchOp::Checkout, branch);
        }
    }

    /// 右键点在分支面板的一个分支上：返回它在分支列表（`GitState::branches`）里的下标，菜单
    /// 是分支选择器里同样的操作。
    pub(in crate::app) fn log_branch_context_target(&self, x: f32, y: f32) -> Option<usize> {
        if !self.log_active() {
            return None;
        }
        let (LogTarget::BranchRow(i) | LogTarget::StarBranch(i)) =
            winc_layout::hit(&self.hits.log, x, y)?
        else {
            return None;
        };
        match self.log_branch_rows().get(i)? {
            BranchRow::Branch { index, .. } => Some(*index),
            _ => None,
        }
    }

    /// 分支面板露出的比例：关着为 0，开着为 1，打开、关闭途中在两者之间。
    pub(crate) fn log_branches_shown(&self) -> f32 {
        let open = f32::from(u8::from(self.state.log_branches.unwrap_or(true)));
        let motion = self.git.log.branches_motion;
        motion.map_or(open, |(from, clock)| clock.between(from, open))
    }

    /// 显示或隐藏分支面板，面板从左边滑进、滑出，与侧栏开合的节奏相同；所有窗口共用，下次
    /// 启动沿用。
    pub(super) fn toggle_log_branches(&mut self) {
        let from = self.log_branches_shown();
        let shown = !self.state.log_branches.unwrap_or(true);
        self.update_state(move |state| state.log_branches = Some(shown));
        let clock = self.clock(crate::app::animation::SIDEBAR_ANIMATION);
        self.git.log.branches_motion = clock.map(|clock| (from, clock));
        if !shown && self.focus == Focus::LogBranchSearch {
            self.set_focus(self.log_focus());
        }
        self.relayout();
    }

    /// 分支、标签搜索输入框里的文字变了：分支面板回到顶部显示新的结果，不改提交列表的筛选。
    pub(in crate::app) fn log_branch_search_changed(&mut self) {
        self.git.log.branches_scroll = 0.0;
        self.request_redraw();
    }

    /// 提交详情栏露出的比例：收起时为 0，展开时为 1，开合动画途中在两者之间。
    pub(crate) fn log_details_shown(&self) -> f32 {
        let open = f32::from(u8::from(self.state.log_details.unwrap_or(true)));
        let motion = self.git.log.details_motion;
        motion.map_or(open, |(from, clock)| clock.between(from, open))
    }

    /// 显示或隐藏提交详情栏，与分支面板采用相同的状态记忆和开合动画。
    pub(super) fn toggle_log_details(&mut self) {
        let from = self.log_details_shown();
        let shown = !self.state.log_details.unwrap_or(true);
        self.update_state(move |state| state.log_details = Some(shown));
        let clock = self.clock(crate::app::animation::SIDEBAR_ANIMATION);
        self.git.log.details_motion = clock.map(|clock| (from, clock));
        if !shown {
            self.git.log.file = None;
            self.git.log.text_sel = None;
        }
        self.relayout();
    }

    /// 分支选择器和侧栏都用完整引用名写入筛选，避免同名标签被当成分支。
    pub(in crate::app) fn log_reference(&self, row: &BranchRow) -> Option<String> {
        match row {
            BranchRow::Head => Some("HEAD".to_owned()),
            BranchRow::Branch { index, .. } => Some(self.git.branches.get(*index)?.full_ref()),
            BranchRow::Tag(index) => Some(format!("refs/tags/{}", self.git.tags.get(*index)?)),
            _ => None,
        }
    }

    /// 渲染和定位时直接比较切片，不为每一行构造引用名。
    pub(crate) fn log_reference_matches(&self, row: &BranchRow, name: &str) -> bool {
        match row {
            BranchRow::Head => name == "HEAD",
            BranchRow::Branch { index, .. } => self.git.branches.get(*index).is_some_and(|b| {
                let prefix = if b.remote {
                    "refs/remotes/"
                } else {
                    "refs/heads/"
                };
                name.strip_prefix(prefix) == Some(b.name.as_str())
            }),
            BranchRow::Tag(index) => self
                .git
                .tags
                .get(*index)
                .is_some_and(|tag| name.strip_prefix("refs/tags/") == Some(tag.as_str())),
            _ => false,
        }
    }

    /// 点击分支面板的第 `i` 行：分支、标签只看它的提交，已经在看它时改回全部，按住 `⌘` 点时加上或
    /// 去掉它；组、目录收起或展开（和分支选择器共用）。
    pub(super) fn press_log_branch_row(&mut self, i: usize) {
        let Some(row) = self.log_branch_rows().get(i).cloned() else {
            return;
        };
        let name = self.log_reference(&row);
        if let Some((key, _)) = row.fold_key() {
            self.toggle_log_branch_fold(i, key);
        } else if let Some(name) = name {
            match self.command_held() && !self.log_line_history() {
                // 按住 `⌘` 点：在已选的分支里加上或去掉它，同时看几个分支。
                true => self.change_log_query(|q| {
                    q.branch_scope = BranchScope::All;
                    select::toggle_value(&mut q.branches, &name);
                }),
                false => {
                    let same = self.log_branch_filter() == Some(name.as_str());
                    let chosen = (!same).then_some(name).into_iter().collect();
                    self.change_log_query(|q| {
                        q.branch_scope = BranchScope::All;
                        q.branches = chosen;
                    });
                }
            }
        }
        self.request_redraw();
    }

    /// 收起或展开分支面板第 `parent` 行的组、目录（记法见 [`BranchList::toggled`]），子行从这一行
    /// 下方逐渐露出（或收回），下面的行随之移动；动态效果关闭时直接到位。
    fn toggle_log_branch_fold(&mut self, parent: usize, key: (bool, String)) {
        let before = self.log_branch_rows();
        if !self.git.branch_folders.remove(&key) {
            self.git.branch_folders.insert(key);
        }
        self.git.refs_version += 1;
        self.animate_branch_fold(parent, before);
    }

    /// 展开（`open = true`）或折叠（`open = false`）分支面板里的全部分组与目录，复用树折叠动画。
    pub(super) fn fold_all_log_branches(&mut self, open: bool) {
        let before = self.log_branch_rows();
        let mut changed = false;
        // 嵌套目录展开后才会露出下一层目录，逐层展开/折叠直至没有变化。
        for _ in 0..8 {
            let rows = self.log_branch_rows();
            let keys: Vec<(bool, String)> = rows
                .iter()
                .filter_map(BranchRow::fold_key)
                .filter(|(_, is_open)| *is_open != open)
                .map(|(key, _)| key)
                .collect();
            if keys.is_empty() {
                break;
            }
            for key in keys {
                if !self.git.branch_folders.remove(&key) {
                    self.git.branch_folders.insert(key);
                }
            }
            self.git.refs_version += 1;
            changed = true;
        }
        if changed {
            self.animate_branch_fold(0, before);
            self.request_redraw();
        }
    }

    /// 按折叠前后的行数变化启动分支面板的展开/收起过渡动画。
    fn animate_branch_fold(&mut self, parent: usize, before: Rc<[BranchRow]>) {
        let after = self.log_branch_rows();
        let expanding = after.len() > before.len();
        let count = after.len().abs_diff(before.len());
        // 连续切换同一组时从当前展开程度反向播放，避免子行先跳到终点。
        if let Some(fold) = &mut self.git.log.branch_fold
            && fold.parent == parent
            && fold.count == count
            && fold.expanding != expanding
        {
            fold.expanding = expanding;
            fold.clock = fold.clock.reversed();
            return;
        }
        let rows = if expanding { after } else { before };
        self.git.log.branch_fold = (count > 0)
            .then(|| self.clock(crate::app::animation::TREE_ANIMATION))
            .flatten()
            .map(|clock| PanelFold {
                rows,
                parent,
                count,
                expanding,
                clock,
            });
    }
}

/// 返回分支搜索 `query` 在名字的一部分 `part`（目录名、分支或标签名）中匹配的字符下标。
///
/// 查询带 `/` 时各段分别匹配：分支名按 `/` 分成目录和名称显示，`feature/lo` 在目录 `feature`
/// 和分支 `login` 上各标出一段。
pub(crate) fn name_matches(query: &str, part: &str) -> Vec<usize> {
    use crate::app::input::palette::{matched, needle};
    (query.split('/'))
        .map(|segment| matched(&needle(segment), part))
        .find(|found| !found.is_empty())
        .unwrap_or_default()
}
