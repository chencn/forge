//! 终端标签的拆分：一个标签里可以左右、上下拆分终端。
//!
//! 前台的终端占的那一块就是终端的内容区域（`App::terminal_content_card`），其余终端绘制、
//! 滚动时临时换到前台（[`App::with_terminal_pane`]）。

use super::split_layout::{PaneDivider, PaneGeometry, PaneLayout};
use super::*;
use crate::app::Hover;
use crate::app::workspace::panes::DIVIDER;

/// 拆分的终端最小的宽度（上下排时为终端区的高度，逻辑像素）：拖动分隔线时不再缩小。
///
/// 取自调参：约容纳十个字符或四行，窄到这里已无法正常使用。
const PANE_MIN: f32 = 80.0;

impl TermTab {
    /// 把排列中的第 `at` 个终端换到前台，布局仍属于整个标签。
    pub(in crate::app) fn rotate_pane(&mut self, at: usize) {
        let Some(mut split) = self.split.take() else {
            return;
        };
        let at = at.min(split.others.len());
        if at != split.at {
            let other = at - usize::from(at > split.at);
            let next = split.others.remove(other);
            let parked = split.at - usize::from(at < split.at);
            split.others.insert(parked, std::mem::replace(self, next));
            split.at = at;
        }
        self.split = Some(split);
    }

    /// 当前终端的后面插入一个新 shell，新的 shell 成为前台。
    pub(in crate::app) fn insert_pane(&mut self, tab: TermTab, axis: Option<Axis>) {
        let mut old = std::mem::replace(self, tab);
        let mut split = old.split.take().unwrap_or_else(|| {
            Box::new(TermSplit {
                others: Vec::new(),
                at: 0,
                layout: PaneLayout::Pane(old.id),
            })
        });
        split.layout.insert(old.id, self.id, axis);
        split.others.insert(split.at, old);
        split.at += 1;
        self.split = Some(split);
    }

    /// 前台终端所在的一行或一列恢复平分，`dock_column` 为默认拆分当前是否上下排列。
    pub(super) fn even_panes(&mut self, dock_column: bool) {
        if let Some(split) = &mut self.split {
            split.layout.even(self.id, dock_column);
        }
    }

    pub(super) fn remove_pane(&mut self, id: u16) {
        if self.id == id {
            let at = self.pane_at();
            self.rotate_pane(if at + 1 < self.pane_count() {
                at + 1
            } else {
                at - 1
            });
        }
        let split = self.split.as_mut().expect("拆分过的终端");
        let at = split
            .others
            .iter()
            .position(|pane| pane.id == id)
            .expect("按编号找到的终端");
        split.others.remove(at);
        split.at -= usize::from(at < split.at);
        split.layout.remove(id);
        if split.others.is_empty() {
            self.split = None;
        }
    }
}

impl App {
    pub(super) fn terminal_pane_geometry(&self) -> PaneGeometry {
        self.terminal
            .tab()
            .and_then(|tab| tab.split.as_ref())
            .map_or_else(PaneGeometry::default, |split| {
                split
                    .layout
                    .geometry(self.terminal_whole_card(), self.terminal_group_right())
            })
    }

    pub(crate) fn terminal_pane_dividers(&self) -> Vec<PaneDivider> {
        self.terminal_pane_geometry().dividers
    }

    pub(in crate::app) fn terminal_split_at(&self, x: f32, y: f32) -> Option<usize> {
        if !self.terminal_shown_at(x, y) {
            return None;
        }
        self.terminal_pane_dividers()
            .iter()
            .position(|d| d.hit(x, y))
    }

    /// 正被悬停或拖动的分隔线（见 [`Self::terminal_split_at`]）。
    pub(crate) fn active_terminal_split(&self) -> Option<usize> {
        match (self.pointer.hover, &self.pointer.drag) {
            (_, crate::app::Drag::TerminalSplit { index }) => Some(*index),
            (Hover::TerminalSplit(index), _) => Some(index),
            _ => None,
        }
    }

    /// 把第 `index` 条分隔线拖到 `(x, y)`：两侧的终端重新分配它们合起来的大小，各自不小于
    /// [`PANE_MIN`]，其余终端不变。
    pub(in crate::app) fn drag_terminal_split(&mut self, index: usize, (x, y): (f32, f32)) {
        let dividers = self.terminal_pane_dividers();
        let Some(d) = dividers.get(index) else { return };
        let size = d.end - d.start - DIVIDER;
        if size >= PANE_MIN * 2.0 {
            let at = if d.column { y } else { x };
            let first = (at - d.start).clamp(PANE_MIN, size - PANE_MIN);
            self.set_terminal_split(index, first / size);
        }
    }

    pub(in crate::app) fn reset_terminal_split(&mut self, index: usize) {
        self.set_terminal_split(index, 0.5);
    }

    fn set_terminal_split(&mut self, mut index: usize, fraction: f32) {
        let dock_column = self.terminal_group_right();
        if let Some(split) = self.terminal.tab_mut().and_then(|tab| tab.split.as_mut())
            && split.layout.resize(&mut index, fraction, dock_column)
        {
            self.relayout();
            self.request_redraw();
        }
    }

    /// 当前标签中 `(x, y)` 所在的、不在前台的终端的位置；被浮层遮住或该处未显示当前终端时为
    /// `None`。
    pub(in crate::app) fn terminal_pane_at(&self, x: f32, y: f32) -> Option<usize> {
        if !self.terminal_shown_at(x, y) {
            return None;
        }
        let tab = self.terminal.tab().filter(|t| t.pane_count() > 1)?;
        let at = self
            .terminal_pane_geometry()
            .bodies
            .iter()
            .position(|body| body.contains(x, y))?;
        (at != tab.pane_at()).then_some(at)
    }

    /// 临时把当前标签中第 `at` 个终端换到前台，运行 `f`，再换回原来的。
    pub(crate) fn with_terminal_pane<T>(&mut self, at: usize, f: impl FnOnce(&mut App) -> T) -> T {
        let index = self.terminal.active;
        let Some(back) = self.terminal.tab().map(TermTab::pane_at) else {
            return f(self);
        };
        if at == back || index >= self.terminal.tabs.len() {
            return f(self);
        }
        self.rotate_terminal_pane(index, at);
        let result = f(self);
        self.rotate_terminal_pane(index, back);
        result
    }

    /// 把第 `index` 个标签中第 `at` 个终端换到前台，滚动条的显示状态跟着换。
    fn rotate_terminal_pane(&mut self, index: usize, at: usize) {
        let area = [crate::app::ScrollArea::Terminal];
        if let Some(tab) = self.terminal.tabs.get_mut(index) {
            self.scroll.bars.exchange(&mut tab.scrollbars, &area);
        }
        self.terminal.tabs[index].rotate_pane(at);
        if let Some(tab) = self.terminal.tabs.get_mut(index) {
            self.scroll.bars.exchange(&mut tab.scrollbars, &area);
        }
    }

    /// 把当前标签中第 `at` 个终端换到前台。
    pub(in crate::app) fn focus_terminal_pane(&mut self, at: usize) {
        let index = self.terminal.active;
        let Some(tab) = self.terminal.tab() else {
            return;
        };
        if at == tab.pane_at() || at >= tab.pane_count() {
            return;
        }
        self.blur_terminal_tab();
        self.rotate_terminal_pane(index, at);
        self.terminal.focus_sent = false;
        self.set_focus(Focus::Terminal);
        self.relayout();
        self.request_redraw();
    }

    /// 竖向列表里点了第 `index` 个标签中排在第 `at` 个的终端：切到这个标签，再把它换到前台。
    pub(in crate::app) fn select_terminal_pane(&mut self, index: usize, at: usize) {
        if index >= self.terminal.tabs.len() {
            return;
        }
        if index != self.terminal.active {
            self.activate_terminal_tab(index);
        }
        self.focus_terminal_pane(at);
        self.set_focus(Focus::Terminal);
        self.request_redraw();
    }

    /// 切到正在用的一栏中编号是 `id` 的终端，可以是拆分出的，返回它所在标签的序号。
    pub(in crate::app) fn select_terminal_id(&mut self, id: u16) -> Option<usize> {
        let index = self
            .terminal
            .tabs
            .iter()
            .position(|tab| tab.panes().any(|pane| pane.id == id))?;
        let tab = &self.terminal.tabs[index];
        let offset = tab.panes().position(|pane| pane.id == id)?;
        let pane = match offset {
            0 => tab.pane_at(),
            n => n - 1 + usize::from(n > tab.pane_at()),
        };
        self.select_terminal_pane(index, pane);
        Some(index)
    }

    /// 关掉第 `index` 个标签中排在第 `at` 个的终端（竖向列表里那一行的关闭按钮、中键），其余的
    /// 终端留在标签里；还在运行程序时按设置先确认。
    pub(in crate::app) fn close_terminal_pane_at(&mut self, index: usize, at: usize) {
        let Some(tab) = self.terminal.tabs.get(index) else {
            return;
        };
        let Some(pane) = tab.split_order().get(at).copied() else {
            return;
        };
        let busy = pane.busy().map(str::to_owned);
        self.confirm_terminal_close(pane.id, busy, false);
    }

    /// 点在当前标签里不在前台的终端上时那个终端的位置；按在分隔线上是调整大小，不换。
    pub(in crate::app) fn terminal_pane_to_focus(&self, x: f32, y: f32) -> Option<usize> {
        if self.terminal_split_at(x, y).is_some() {
            return None;
        }
        self.terminal_pane_at(x, y)
    }

    /// 点在当前标签里不在前台的终端上：把它换到前台。
    pub(in crate::app) fn focus_terminal_pane_at(&mut self, x: f32, y: f32) {
        if let Some(at) = self.terminal_pane_to_focus(x, y) {
            self.focus_terminal_pane(at);
        }
    }

    /// 前台换成当前标签里的下一个（`forward`）或上一个终端；到了一端时分栏的进相邻一栏，没有分栏
    /// 的回到另一端。
    pub(in crate::app) fn cycle_terminal_pane(&mut self, forward: bool) {
        let Some(tab) = self.terminal.tab() else {
            return;
        };
        let (n, at) = (tab.pane_count(), tab.pane_at());
        let inside = if forward { at + 1 < n } else { at > 0 };
        let groups = self.terminal.group_count();
        if !inside && groups > 1 {
            let now = self.terminal.group_at;
            for step in 1..groups {
                let next = if forward {
                    (now + step) % groups
                } else {
                    (now + groups - step) % groups
                };
                if !self.terminal.group_shown(next) || self.terminal.group_tabs(next).is_empty() {
                    continue;
                }
                self.focus_terminal_group(next);
                let n = self.terminal.tab().map_or(1, TermTab::pane_count);
                self.focus_terminal_pane(if forward { 0 } else { n - 1 });
                return;
            }
        }
        if n < 2 {
            return;
        }
        self.focus_terminal_pane(if forward {
            (at + 1) % n
        } else {
            (at + n - 1) % n
        });
    }

    /// 编号为 `id` 的标签能不能拆分：它前台的终端还在运行。
    pub(in crate::app) fn terminal_splittable(&self, id: u16) -> bool {
        let tab = self
            .terminal
            .tabs
            .iter()
            .flat_map(TermTab::panes)
            .find(|t| t.id == id);
        !self.terminal.crashed && tab.is_some_and(|t| t.ended.is_none())
    }

    /// 拆分当前的终端标签：新终端在当前终端的目录里启动，排在它后面；没有终端时新建一个。
    pub(in crate::app) fn split_terminal(&mut self, axis: Option<Axis>) {
        let Some(tab) = self.terminal.tab().filter(|t| t.ended.is_none()) else {
            return self.new_terminal_tab();
        };
        let (id, cwd) = (tab.id, tab.cwd.clone());
        self.terminal.split_into = Some((id, axis));
        self.new_terminal_tab_in(cwd);
    }
}
