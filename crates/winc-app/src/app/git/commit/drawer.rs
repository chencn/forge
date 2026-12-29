//! 提交视图底部可收起的一组行（提交历史、工作树、储藏）共用的状态：是否展开、拖动高度、滚动和
//! 高度过渡。
//!
//! 展开、收起的时长与文件树展开目录相同（`TREE_ANIMATION`）。

use super::*;
use crate::app::animation::Clock;

/// 一组的标题行离一组上沿的距离（逻辑像素）：上沿 1 像素的分隔线之下再留 [`STASH_GAP`]。
pub(crate) const DRAWER_TOP: f32 = 1.0 + STASH_GAP;
/// 一组收起时的高度（逻辑像素）：分隔线和标题一行，标题上下各留 [`STASH_GAP`]。
pub(crate) const DRAWER_CLOSED: f32 = DRAWER_TOP + COMMIT_ROW + STASH_GAP;
/// 一组展开时可拖动到的最小高度（逻辑像素）：标题行加上至少一行内容。
pub(crate) const DRAWER_MIN_OPEN: f32 = DRAWER_CLOSED + COMMIT_ROW;

/// 提交视图中支持拖动调整高度的区域。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CommitDrawer {
    /// 提交历史一组。
    History,
    /// 工作树一组。
    Worktrees,
    /// 储藏一组。
    Stashes,
}

/// 一组的展开状态、用户拖动高度、滚动偏移和高度的过渡。
#[derive(Debug, Clone, Copy)]
pub(crate) struct Drawer {
    /// 是否展开。
    pub(crate) open: bool,
    /// 高度的过渡：起始高度（逻辑像素）和时钟；不在过渡中时为 `None`。
    pub(crate) motion: Option<(f32, Clock)>,
    /// 上一帧的终点高度（逻辑像素），见 [`Drawer::track`]。
    pub(crate) settled: f32,
    /// 用户拖动设定的总高度（逻辑像素，含标题行和上下留白）；未手动调整时为 `None`。
    pub(crate) custom_height: Option<f32>,
    /// 组内列表的竖直滚动偏移（逻辑像素）。
    pub(crate) scroll: f32,
}

impl Drawer {
    pub(crate) fn new(open: bool) -> Drawer {
        Drawer {
            open,
            motion: None,
            settled: 0.0,
            custom_height: None,
            scroll: 0.0,
        }
    }

    /// 返回终点高度为 `settled` 时当前的高度（逻辑像素），过渡中按时钟插值。
    pub(crate) fn height(&self, settled: f32) -> f32 {
        (self.motion).map_or(settled, |(from, clock)| clock.between(from, settled))
    }

    /// 返回标题上箭头的角度比例：0 朝右（收起），1 朝下（展开），随当前高度变化。
    ///
    /// `span` 是展开时标题下面各行的总高度（逻辑像素）。
    pub(crate) fn chevron(&self, settled: f32, span: f32) -> f32 {
        if span <= 0.0 {
            return 0.0;
        }
        ((self.height(settled) - DRAWER_CLOSED) / span).clamp(0.0, 1.0)
    }

    /// 终点高度变为 `settled` 时从当前高度开始过渡；`clock` 为 `None` 时直接到位。
    pub(crate) fn track(&mut self, settled: f32, clock: Option<Clock>) {
        let old = std::mem::replace(&mut self.settled, settled);
        if (settled - old).abs() < 0.5 {
            return;
        }
        if let Some(clock) = clock {
            let from = (self.motion).map_or(old, |(from, clock)| clock.between(from, old));
            self.motion = Some((from, clock));
        }
    }

    /// 收起或展开，从高度 `from` 开始过渡。调用后须把 `settled` 设为新的终点高度。
    pub(crate) fn toggle(&mut self, from: f32, clock: Option<Clock>) {
        self.open = !self.open;
        self.motion = clock.map(|clock| (from, clock));
    }
}

/// 返回区域 `area` 中标题行下方可用于绘制列表行的范围；空间不足时为 `None`。
pub(crate) fn drawer_rows_area(area: Rect) -> Option<Rect> {
    let top = area.y + DRAWER_TOP + COMMIT_ROW;
    let h = (area.bottom() - STASH_GAP - top).max(0.0);
    (h > 0.0).then(|| Rect::new(area.x, top, area.w, h))
}

impl App {
    /// 返回指定区域上沿的拖动命中条（上下各 3 逻辑像素）；该区域未显示、收起或正在过渡时为空。
    pub(crate) fn commit_drawer_divider(&self, drawer: CommitDrawer) -> Rect {
        if !self.commit_shown() {
            return Rect::default();
        }
        let parts = self.commit_parts();
        let (area, state) = match drawer {
            CommitDrawer::History => (parts.history, &self.git.commit.history.drawer),
            CommitDrawer::Worktrees => (parts.worktrees, &self.git.commit.worktrees),
            CommitDrawer::Stashes => (parts.stashes, &self.git.commit.stashes),
        };
        let Some(area) = area else {
            return Rect::default();
        };
        if !state.open || state.motion.is_some() || area.w <= 0.0 || area.h <= 0.0 {
            return Rect::default();
        }
        Rect::new(area.x, area.y - 3.0, area.w, 6.0)
    }

    /// 返回指定区域的上沿分隔线当前是否处于悬停或拖动状态。
    pub(crate) fn commit_drawer_divider_active(&self, drawer: CommitDrawer) -> bool {
        matches!(
            self.pointer.drag,
            crate::app::Drag::CommitDrawerDivider { drawer: active, .. } if active == drawer
        ) || self.pointer.hover == crate::app::Hover::CommitDrawerDivider(drawer)
    }

    /// 返回窗口坐标 (`x`, `y`) 处命中的可拖动区域分隔线。
    pub(crate) fn commit_drawer_divider_at(&self, x: f32, y: f32) -> Option<CommitDrawer> {
        [
            CommitDrawer::Stashes,
            CommitDrawer::Worktrees,
            CommitDrawer::History,
        ]
        .into_iter()
        .find(|&drawer| self.commit_drawer_divider(drawer).contains(x, y))
    }

    fn commit_drawer_mut(&mut self, drawer: CommitDrawer) -> &mut Drawer {
        match drawer {
            CommitDrawer::History => &mut self.git.commit.history.drawer,
            CommitDrawer::Worktrees => &mut self.git.commit.worktrees,
            CommitDrawer::Stashes => &mut self.git.commit.stashes,
        }
    }

    /// 拖动指定区域的上沿分隔线：向上拖动增大高度，并确保相邻区域与改动列表保留可用空间。
    pub(in crate::app) fn drag_commit_drawer(
        &mut self,
        drawer: CommitDrawer,
        start: f32,
        size: f32,
        y: f32,
    ) {
        let max = self.commit_drawer_max_height(drawer);
        let height = (size - (y - start)).clamp(DRAWER_MIN_OPEN, max);
        let state = self.commit_drawer_mut(drawer);
        state.custom_height = Some(height);
        state.motion = None;
        state.settled = height;
        let max_scroll = match drawer {
            CommitDrawer::History => self.history_max_scroll(),
            CommitDrawer::Worktrees => self.worktree_max_scroll(),
            CommitDrawer::Stashes => self.stash_max_scroll(),
        };
        let state = self.commit_drawer_mut(drawer);
        state.scroll = state.scroll.clamp(0.0, max_scroll);
        self.git.commit.scroll = self.git.commit.scroll.min(self.commit_max_scroll());
        self.request_redraw();
    }

    /// 双击指定区域的上沿分隔线：恢复自动高度。
    pub(in crate::app) fn reset_commit_drawer_height(&mut self, drawer: CommitDrawer) {
        let clock = self.clock(crate::app::animation::TREE_ANIMATION);
        let from = match drawer {
            CommitDrawer::History => self.history_section_height(),
            CommitDrawer::Worktrees => self.worktree_section_height(),
            CommitDrawer::Stashes => self.stash_section_height(),
        };
        let state = self.commit_drawer_mut(drawer);
        state.custom_height = None;
        state.scroll = 0.0;
        let settled = match drawer {
            CommitDrawer::History => self.history_settled_height(),
            CommitDrawer::Worktrees => self.worktree_settled_height(),
            CommitDrawer::Stashes => self.stash_settled_height(),
        };
        let state = self.commit_drawer_mut(drawer);
        state.settled = settled;
        state.motion = clock.map(|c| (from, c));
        self.git.commit.scroll = self.git.commit.scroll.min(self.commit_max_scroll());
        self.request_redraw();
    }

    /// 计算指定区域在当前侧栏高度下允许拖动到的最大高度（逻辑像素）。
    fn commit_drawer_max_height(&self, drawer: CommitDrawer) -> f32 {
        let parts = self.commit_parts();
        let bottom = (parts.stashes.or(parts.worktrees).or(parts.history))
            .map_or(parts.list.bottom(), |r| r.bottom());
        let total_room = (bottom - parts.list.y - HISTORY_LIST_KEEP).max(DRAWER_CLOSED);
        let height = |area: Option<Rect>| area.map_or(0.0, |r| r.h);
        // 提交历史随另外两组增高而让出高度，展开时至少保留一行内容。
        let history_reserve = height(parts.history).min(DRAWER_MIN_OPEN);
        let others = match drawer {
            CommitDrawer::History => height(parts.worktrees) + height(parts.stashes),
            CommitDrawer::Worktrees => height(parts.stashes) + history_reserve,
            CommitDrawer::Stashes => height(parts.worktrees) + history_reserve,
        };
        // 侧栏容不下一行内容时仍记为该高度，绘制时另按剩余空间收束，侧栏变高后各行重新露出。
        (total_room - others).max(DRAWER_MIN_OPEN)
    }
}
