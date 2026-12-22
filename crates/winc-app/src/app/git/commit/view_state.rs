//! Git 提交侧栏的视图状态、可见性、布局目标与过渡动画辅助方法。

use super::*;

impl App {
    /// 当前能用的侧栏视图：文件、搜索，Git 模块开着且目录在仓库里时再加提交。
    pub(crate) fn sidebar_views(&self) -> Vec<winc_layout::SidebarView> {
        let mut views = winc_layout::BASE_VIEWS.to_vec();
        if self.git.root.is_some() {
            views.push(winc_layout::SidebarView::Commit);
        }
        views
    }

    /// 顶栏里各视图切换图标的位置。
    ///
    /// 「提交」一段出现、消失途中按比例变窄，消失途中也还在。
    pub(crate) fn sidebar_tabs(&self) -> Vec<(Rect, winc_layout::SidebarView)> {
        use winc_layout::SidebarView;
        let mut views = self.sidebar_views();
        if !views.contains(&SidebarView::Commit) && self.view_tab_share(SidebarView::Commit) > 0.0 {
            views.push(SidebarView::Commit);
        }
        let views: Vec<_> = views
            .into_iter()
            .map(|v| (v, self.view_tab_share(v)))
            .collect();
        winc_layout::view_tabs(self.layout.sidebar_button, self.layout.sidebar, &views)
    }

    /// 视图 `view` 那一段的显示比例：「提交」一段出现、消失途中小于 1。
    pub(crate) fn view_tab_share(&self, view: winc_layout::SidebarView) -> f32 {
        match view {
            winc_layout::SidebarView::Commit => self
                .motion
                .module_fx
                .commit_tab
                .share(self.git.root.is_some()),
            _ => 1.0,
        }
    }

    /// 侧栏视图切换中 `view` 一段图标的不透明度，0 到 1；只有「提交」一段会出现、消失。
    pub(crate) fn view_tab_opacity(&self, view: winc_layout::SidebarView) -> f32 {
        match view {
            winc_layout::SidebarView::Commit => self
                .motion
                .module_fx
                .commit_tab
                .opacity(self.git.root.is_some()),
            _ => 1.0,
        }
    }

    /// 「提交」视图图标角上的改动文件数；没有改动、还没读到状态时为 `None`。
    pub(crate) fn commit_count_text(&self) -> Option<String> {
        let n = self.git.status.as_ref()?.entries.len();
        match n {
            0 => None,
            1..=99 => Some(n.to_string()),
            _ => Some("99+".to_owned()),
        }
    }

    /// 提交视图是否正在显示。
    pub(crate) fn commit_shown(&self) -> bool {
        self.panels.sidebar.view == winc_layout::SidebarView::Commit
            && self.layout.sidebar.right() > 0.0
    }

    /// 是否显示提交卡片：有改动、有进行中的合并或变基、开着「修改上一次提交」或正在提交时显示。
    ///
    /// 没有可提交的东西时不显示：卡片里只会是一个灰掉的按钮，空状态下面改为写下一步（推送、
    /// 拉取或发布）。
    pub(crate) fn commit_compose_shown(&self) -> bool {
        let Some(status) = self.git.status.as_ref() else {
            return false;
        };
        // 多仓库时其他仓库有更改即显示：其中勾选的文件随当前仓库一并提交。
        !status.entries.is_empty()
            || status.operation.is_some()
            || self.git.commit.amend
            || self.git.commit.busy
            || (self.commit_shows_others() && self.others_changed())
    }

    /// 提交按钮现在是不是「提交并推送」：按住 ⌥ 时是（和项目菜单里 ⌥ 换出备选项一样），合并、变基
    /// 停着时、修改上一次提交时、正在提交时不是：前两种推送没有意义或要强制推送。旁边已经并排
    /// 放着「提交并推送…」时也不是：两个按钮不写同一件事。
    pub(crate) fn commit_pushes(&self) -> bool {
        self.pointer.modifiers.alt_key()
            && self.commit_parts().push.is_none()
            && !self.git.commit.busy
            && !self.git.commit.amend
            && self.git.commit.into.is_none()
            && (self.git.status.as_ref()).is_some_and(|s| s.operation.is_none())
    }

    /// 提交卡片露出的比例：0 表示完全收在视图底部下面，1 表示完全露出；滑进、滑出途中跟着时钟。
    pub(crate) fn commit_card_share(&self) -> f32 {
        self.git.commit.card.share(self.commit_compose_shown())
    }

    /// 栏里写的上一次提交：能撤销时是它，收起途中是最近一帧画的那个。
    pub(crate) fn commit_undo_shown(&self) -> Option<&LastCommit> {
        (self.commit_undoable()).or(self.git.commit.undo_drawn.as_ref())
    }

    /// 每帧绘制前调用：与上一帧比较是否显示提交卡片（见 [`App::commit_compose_shown`]）和
    /// 「上一次提交」（见 [`App::commit_undoable`]）。
    ///
    /// 卡片出现时从视图底部滑上来，消失时（提交完、改动都没了）滑下去；上一次提交在提交以后拉开，
    /// 推送、撤销以后收起。上面的改动列表和储藏跟着移动。刚读到仓库状态（启动、换仓库）时和提交
    /// 视图不在屏幕上时直接到终态：它们原本就在那里，切到提交视图时也不补放动画。
    pub(in crate::app) fn track_commit_bars(&mut self) {
        let known = self.git.status.is_some();
        let card = known.then(|| self.commit_compose_shown());
        let undoable = self.commit_undoable();
        let undo = known.then_some(undoable.is_some());
        if let Some(last) = undoable
            && self.git.commit.undo_drawn.as_ref() != Some(last)
        {
            self.git.commit.undo_drawn = Some(last.clone());
        }
        let changing = self.git.commit.card.changes(card) || self.git.commit.undo.changes(undo);
        let clock = if changing && self.commit_shown() {
            self.clock(crate::app::animation::TREE_ANIMATION)
        } else {
            None
        };
        self.git.commit.card.track(card, clock);
        self.git.commit.undo.track(undo, clock);
    }

    /// 能不能修改上一次提交：已经有提交，没有进行中的合并、变基。
    pub(crate) fn commit_amendable(&self) -> bool {
        self.git
            .status
            .as_ref()
            .is_some_and(|s| s.operation.is_none() && s.oid.is_some())
    }

    /// 打开提交视图时焦点落在哪：显示提交卡片时在提交信息里，否则在改动列表上。
    pub(crate) fn commit_view_focus(&self) -> Focus {
        if self.commit_compose_shown() {
            Focus::CommitMessage
        } else {
            Focus::CommitList
        }
    }

    /// 提交卡片收起以后（提交完、改动都没了）把焦点从提交信息移到改动列表上，否则键入的字会
    /// 进到看不见的输入框。
    pub(in crate::app) fn settle_commit_focus(&mut self) {
        if self.focus == Focus::CommitMessage && !self.commit_compose_shown() {
            self.set_focus(Focus::CommitList);
        }
    }

    /// 标题行的「刷新」是否在转：读取还没结束，或者点下去以后还没转满一圈。
    ///
    /// 读取通常几十毫秒就结束，只按读取的时长转，图标还没动就停了，看不出点过。
    pub(crate) fn commit_refreshing(&self) -> bool {
        self.git.commit.refreshed.is_some_and(|at| {
            self.git.running.is_some() || at.elapsed().as_secs_f32() < 1.0 / winc_theme::SPIN_SPEED
        })
    }

    /// 提交按钮要写明的范围；分支就写在上方的分支行里。
    ///
    /// 修改提交、合并或变基暂停时按钮另有说法，没有可以提交的内容时也不写范围，都返回 `None`。
    pub(crate) fn commit_scope(&self) -> Option<CommitScope> {
        let status = self.git.status.as_ref()?;
        if self.git.commit.amend || status.operation.is_some() {
            return None;
        }
        if !self.git.commit.staging {
            let count =
                self.git.commit.picked_entries(status).count() + self.other_committed_count();
            return (count > 0).then_some(CommitScope::Staged(count));
        }
        // 其他仓库暂存的内容一并提交；此时当前仓库只提交已暂存的部分。
        let others = self.other_staged_count();
        match CommitScope::of(status) {
            CommitScope::Staged(count) => Some(CommitScope::Staged(count + others)),
            _ if others > 0 => Some(CommitScope::Staged(others)),
            scope => Some(scope).filter(|scope| *scope != CommitScope::Nothing),
        }
    }

    /// 可以撤销的上一次提交：`HEAD` 在分支上，指向的提交还没推送到上游（没有上游，或者本地
    /// 领先上游），没有进行中的合并、变基，也没在提交或修改上一次提交。
    pub(crate) fn commit_undoable(&self) -> Option<&LastCommit> {
        let status = self.git.status.as_ref()?;
        let last = self.git.commit.last.as_ref()?;
        if self.git.commit.busy || self.git.commit.amend || status.operation.is_some() {
            return None;
        }
        if status.oid.as_deref() != Some(last.oid.as_str()) {
            return None;
        }
        let Some(Head::Branch(_)) = &status.head else {
            return None;
        };
        let branch = self.git.branches.iter().find(|b| b.current && !b.remote)?;
        // 上游已不存在的分支推送过，分不清这个提交发布了没有，按发布过算。
        ((branch.upstream.is_none() && !branch.gone) || status.ahead > 0).then_some(last)
    }

    /// 返回说明条及其上方间隔的总高度；没有暂停的合并、变基等操作时为 0。
    pub(super) fn commit_banner_height(&self) -> f32 {
        let operation = self.git.status.as_ref().and_then(|s| s.operation);
        if operation.is_some() {
            BANNER_H + SIDEBAR_GAP
        } else {
            0.0
        }
    }

    /// 返回提交信息框按行数应有的高度（逻辑像素）：[`MESSAGE_MIN_LINES`] 行起，最多
    /// [`MESSAGE_MAX_LINES`] 行；窗口较矮时缩小，为列表留出 [`LIST_MIN`]，但不少于一行。
    pub(super) fn commit_message_target(&self, panel_h: f32) -> f32 {
        let lines = (self.git.commit.message_lines).clamp(MESSAGE_MIN_LINES, MESSAGE_MAX_LINES);
        let want = lines as f32 * MESSAGE_LINE + 2.0 * MESSAGE_PAD;
        let fixed = SIDEBAR_HEADER
            + CONTEXT_ROW
            + self.commit_banner_height()
            + 2.0 * SIDEBAR_LIST_GAP
            + FOOTER_GAP
            + FOOTER_H
            + CARD_INSET
            + MARGIN;
        let min = MESSAGE_LINE + 2.0 * MESSAGE_PAD;
        want.min(panel_h - fixed - LIST_MIN).max(min)
    }

    /// 记下提交信息折行后的行数 `lines`；行数变化时框高从当前高度过渡到新高度。
    pub(crate) fn set_commit_message_lines(&mut self, lines: usize) {
        if lines == self.git.commit.message_lines {
            return;
        }
        let from = self.commit_parts().message.h;
        self.git.commit.message_lines = lines;
        let clock = self.clock(crate::app::animation::TREE_ANIMATION);
        self.git.commit.message_motion = clock.map(|c| (from, c));
    }

    /// 记下绘制时量好的文字宽度（见 [`CommitLabels`]）。提交按钮因此变宽、变窄时宽度随之过渡。
    ///
    /// 第一次量出宽度时直接到位，不做过渡。
    pub(crate) fn set_commit_labels(&mut self, labels: CommitLabels) {
        if labels == self.git.commit.labels {
            return;
        }
        let first = self.git.commit.labels == CommitLabels::default();
        let before = self.commit_parts();
        self.git.commit.labels = labels;
        if first {
            return;
        }
        let after = self.commit_parts();
        let from = before.commit.w;
        if (from - after.commit.w).abs() >= 0.5 {
            let clock = self.clock(crate::app::animation::TREE_ANIMATION);
            self.git.commit.button_motion = clock.map(|c| (from, c));
        }
    }

    /// 鼠标没在拖东西、侧栏也没在开合：可以在悬停的行上展开写不下的名字。
    pub(crate) fn idle_pointer(&self) -> bool {
        self.panels.sidebar.motion.is_none() && matches!(self.pointer.drag, crate::app::Drag::None)
    }

    /// 后台统计完成前沿用上次的行数。仅在改动列表过渡动画中需要同时绘制新旧两份。
    pub(in crate::app) fn carry_commit_rows(
        &mut self,
        old: Option<Status>,
        rows: Option<Rc<CommitRows>>,
    ) {
        let (Some(mut old), Some(new)) = (old, self.git.status.as_mut()) else {
            return;
        };
        new.line_counts = std::mem::take(&mut old.line_counts);
        let Some(rows) = rows else { return };
        if self.git.commit.motion.is_some() || !entries_changed(&old, new) {
            return;
        }
        let scroll = self.git.commit.scroll;
        let clock = self.clock(crate::app::animation::TREE_ANIMATION);
        self.git.commit.shift = clock.map(|clock| {
            if let Some(new) = &self.git.status {
                old.line_counts = new.line_counts.clone();
            }
            CommitShift {
                status: old,
                rows,
                scroll,
                clock,
            }
        });
    }

    /// 窗口坐标的 `y` 是否落在写全名的那一改动行上：鼠标在这一行上时不唤出列表的滚动条，
    /// 和文件树相同。
    pub(crate) fn over_commit_overflow_row(&self, y: f32) -> bool {
        self.commit_shown()
            && self
                .active_commit_overflow()
                .is_some_and(|o| (o.y..o.y + COMMIT_ROW).contains(&y))
    }

    /// 窗口坐标 (`x`, `y`) 是否在改动行伸出侧栏的那一段名字上。
    pub(in crate::app) fn in_commit_overflow(&self, x: f32, y: f32) -> bool {
        self.commit_shown()
            && self
                .active_commit_overflow()
                .and_then(|o| o.spill)
                .is_some_and(|r| r.contains(x, y))
    }

    /// 返回提交列表的最大滚动距离；内容超出视口时末尾留出一行空白，表示已到列表末尾。
    pub(crate) fn commit_max_scroll(&self) -> f32 {
        let rows = (self.commit_block_len() + self.commit_other_rows().len()) as f32;
        let list = self.commit_parts().list.h;
        if rows * COMMIT_ROW <= list {
            return 0.0;
        }
        ((rows + 1.0) * COMMIT_ROW - list).max(0.0)
    }

    /// 显示提交侧栏，必要时展开侧栏。
    pub(super) fn show_commit_sidebar(&mut self) {
        self.set_sidebar(true);
        self.set_sidebar_view(winc_layout::SidebarView::Commit);
    }

    /// 打开提交视图，提交卡片可见时聚焦提交信息。
    pub(in crate::app) fn show_commit(&mut self) {
        self.show_commit_sidebar();
        // 没有仓库时仍显示初始化和克隆的入口。
        if self.git.root.is_some() {
            self.git_refresh();
            self.set_focus(self.commit_view_focus());
        }
        self.request_redraw();
    }
}

/// 上下文一行中仓库按钮和同步控件的宽度：切换仓库、分支或同步状态变化后从原来的宽度过渡到
/// 新的宽度，两者之间的分支按钮随之移动。
#[derive(Debug, Default)]
pub(crate) struct ContextRow {
    /// 上一次要求的宽度（仓库按钮，同步控件；逻辑像素）；还没有绘制过时为 `None`。
    target: Option<(f32, f32)>,
    /// 过渡的起始宽度和时钟；不在过渡中时为 `None`。
    pub(crate) motion: Option<((f32, f32), crate::app::animation::Clock)>,
}

impl ContextRow {
    /// 返回此刻显示的宽度：过渡中在起始宽度与 `target` 之间。
    fn shown(&self, target: (f32, f32)) -> (f32, f32) {
        match self.motion {
            Some((from, clock)) => (
                clock.between(from.0, target.0),
                clock.between(from.1, target.1),
            ),
            None => target,
        }
    }
}

impl App {
    /// 记下上下文一行这一帧要求的宽度 `target`（仓库按钮，同步控件），返回此刻显示的宽度。
    ///
    /// 与上一帧要求的不同时开始过渡；第一次绘制、提交视图不显示时不过渡。
    pub(crate) fn track_context_row(&mut self, target: (f32, f32)) -> (f32, f32) {
        let row = &self.git.context_row;
        let Some(before) = row.target.filter(|before| *before != target) else {
            self.git.context_row.target = Some(target);
            return self.git.context_row.shown(target);
        };
        let from = row.shown(before);
        let clock = self.clock(crate::app::animation::TREE_ANIMATION);
        self.git.context_row = ContextRow {
            target: Some(target),
            motion: clock.map(|clock| (from, clock)),
        };
        self.git.context_row.shown(target)
    }
}
