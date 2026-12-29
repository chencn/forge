//! 竖向终端列表的宽度：默认宽度、按所在一栏的宽度限制，以及拖动列表左边缘调整宽度。
//!
//! 各栏的列表共用一个宽度，按各自一栏的宽度限制后绘制。

use super::*;
use crate::app::Hover;
use crate::app::workspace::panes::GRIP;

/// 没有拖过时列表的最大宽度（逻辑像素）：约容纳 8 个汉字和关闭按钮。
const LIST_DEFAULT: f32 = 144.0;
/// 拖动时列表的最小宽度（逻辑像素）。
const LIST_MIN: f32 = 72.0;
/// 卡片宽度低于此值时折叠右侧竖向列表，改为顶栏单行下拉会话选择器，避免挤压终端列宽（逻辑像素）。
pub(crate) const NARROW_LIST_THRESHOLD: f32 = 480.0;

/// 一栏宽 `card_w` 时竖向列表的宽度，`wanted` 是拖出的宽度，0 表示没有拖过。
///
/// 没有拖过时取一栏的三分之一，至多 [`LIST_DEFAULT`]。拖过的宽度不小于 [`LIST_MIN`]，并给终端
/// 内容留出右侧面板的最小宽度 [`MIN_WIDTH`]。一栏太窄时上下限都不越过默认宽度，终端内容仍然可见。
pub(crate) fn list_width(card_w: f32, wanted: f32) -> f32 {
    let default = (card_w / 3.0).min(LIST_DEFAULT).floor();
    if wanted <= 0.0 {
        return default;
    }
    let most = (card_w - MIN_WIDTH).max(default);
    wanted.clamp(default.min(LIST_MIN), most).floor()
}

impl App {
    /// 当前是否处于竖向终端标签模式（不含编辑器终端）。
    pub(crate) fn terminal_vertical_mode(&self) -> bool {
        self.config.terminal_vertical_tabs == Some(true) && !self.terminal_in_editor()
    }

    /// 一栏在 `card` 时竖向列表是否因宽度不足折叠为顶栏下拉会话选择器。
    pub(crate) fn terminal_list_collapsed(&self, card: Rect) -> bool {
        self.terminal_vertical_mode() && card.w < NARROW_LIST_THRESHOLD
    }

    /// 一栏在 `card` 时竖向列表的区域，不看这一栏是否为编辑器终端。不显示列表时为 `None`。
    pub(super) fn vertical_list_in(&self, card: Rect) -> Option<Rect> {
        if card.w < NARROW_LIST_THRESHOLD {
            return None;
        }
        let shown = self
            .terminal
            .strip
            .position
            .share(self.config.terminal_vertical_tabs == Some(true));
        if shown <= 0.0 {
            return None;
        }
        let top = card.y + header_height(card);
        let width = list_width(card.w, self.terminal.list_width);
        (width > 0.0 && card.bottom() > top).then(|| {
            Rect::new(
                card.right() - width * shown,
                top,
                width,
                card.bottom() - top,
            )
        })
    }

    /// `(x, y)` 处是哪一栏竖向列表的左边缘。可拖动的范围从分隔线左侧 [`GRIP`] 到列表中条目的
    /// 左边，不盖住条目和终端的滚动条。未命中或被浮层遮住时返回 `None`。
    pub(in crate::app) fn terminal_list_edge_at(&self, x: f32, y: f32) -> Option<usize> {
        let at = self.terminal_group_at(x, y)?;
        if self.terminal.editor_at(at).is_some() {
            return None;
        }
        let card = *self.terminal_group_cards().get(at)?;
        let list = self.vertical_list_in(card)?;
        let grip = Rect::new(list.x - GRIP, list.y, GRIP + strip::TAB_GAP, list.h);
        grip.contains(x, y).then_some(at)
    }

    /// 正被悬停或拖动左边缘的竖向列表所在的一栏（见 [`Self::terminal_list_edge_at`]）。
    pub(crate) fn active_terminal_list_edge(&self) -> Option<usize> {
        match (self.pointer.hover, &self.pointer.drag) {
            (_, crate::app::Drag::TerminalListEdge { group, .. }) => Some(*group),
            (Hover::TerminalListEdge(group), _) => Some(group),
            _ => None,
        }
    }

    /// 按下第 `group` 栏竖向列表的左边缘：从看到的宽度开始拖。
    pub(in crate::app) fn press_terminal_list_edge(&mut self, group: usize, x: f32) {
        let card = self.terminal_group_cards().get(group).copied();
        let Some(list) = card.and_then(|card| self.vertical_list_in(card)) else {
            return;
        };
        self.pointer.drag = crate::app::Drag::TerminalListEdge {
            group,
            start: x,
            size: list.w,
        };
    }

    /// 把第 `group` 栏竖向列表的左边缘拖到横坐标 `x`：向左拖变宽。按这一栏的宽度限制后再记录，
    /// 使记录的宽度等于绘制的宽度。
    pub(in crate::app) fn drag_terminal_list_edge(
        &mut self,
        group: usize,
        (start, size): (f32, f32),
        x: f32,
    ) {
        let Some(card) = self.terminal_group_cards().get(group).copied() else {
            return;
        };
        let wanted = (size - (x - start)).max(1.0);
        self.terminal.list_width = list_width(card.w, wanted);
        self.relayout();
        self.request_redraw();
    }

    /// 双击竖向列表的左边缘：恢复默认宽度。
    pub(in crate::app) fn reset_terminal_list_width(&mut self) {
        self.terminal.list_width = 0.0;
        self.remember_terminal_list_width();
        self.relayout();
        self.request_redraw();
    }
}
