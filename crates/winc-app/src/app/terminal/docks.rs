//! 停靠面板的可见性、动画和焦点。

use super::*;

/// 终端面板相对于 `terminal.position` 所指定默认位置的归属。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Dock {
    /// 停靠在默认位置的面板。
    #[default]
    Primary,
    /// 停靠在默认位置另一侧的面板。
    Other,
}

impl Dock {
    /// 两个停靠面板，按默认面板在前的顺序排列。
    pub(crate) const ALL: [Self; 2] = [Self::Primary, Self::Other];

    /// 返回另一侧的停靠面板。
    pub(crate) fn opposite(self) -> Self {
        match self {
            Self::Primary => Self::Other,
            Self::Other => Self::Primary,
        }
    }
}

/// 一个停靠面板的展开状态、最大化状态及其动画。
#[derive(Default)]
pub(crate) struct DockState {
    /// 面板开着。
    pub open: bool,
    /// 最大化（⌘⇧↩）：面板铺满编辑区一栏，编辑区和另一侧面板不占地方。随现场保存。
    pub maximized: bool,
    /// 出现、收起、换位置的动画。
    pub motion: Option<PanelMotion>,
    /// 最大化、还原的过渡：面板在平常的大小和整栏之间伸缩。
    pub grow: Option<Clock>,
    /// 上一帧该面板卡片的目标底色；变化时启动 [`Self::theme_fade`] 过渡。
    pub last_bg: Option<cpui_render::Color>,
    /// 终端独立配色与窗口主题切换时的底色过渡：`（起始色, 目标色, 时钟）`。
    pub theme_fade: Option<(cpui_render::Color, cpui_render::Color, Clock)>,
}

impl DockState {
    /// 终端面板铺满编辑区一栏的程度：0 是平常的大小，1 是铺满。最大化、还原时随时钟过渡。
    pub(in crate::app) fn fill(&self) -> f32 {
        match self.grow {
            Some(clock) if self.maximized => clock.progress(),
            Some(clock) => 1.0 - clock.progress(),
            None if self.maximized => 1.0,
            None => 0.0,
        }
    }

    /// 返回当前帧卡片应使用的底色；正在过渡时按进度插值。
    pub(crate) fn current_bg(&self, target: cpui_render::Color) -> cpui_render::Color {
        let Some((from, to, clock)) = self.theme_fade else {
            return target;
        };
        let t = clock.progress();
        cpui_render::Color {
            r: from.r + (to.r - from.r) * t,
            g: from.g + (to.g - from.g) * t,
            b: from.b + (to.b - from.b) * t,
            a: from.a + (to.a - from.a) * t,
        }
    }
}

impl App {
    /// 更新停靠面板 `dock` 的卡片目标底色并返回当前帧用于绘制的插值底色；`target` 为 `None`
    /// 表示面板不可见，清除状态。目标底色变化时启动 160 ms 的平滑过渡。
    pub(crate) fn terminal_dock_bg(
        &mut self,
        dock: Dock,
        target: Option<cpui_render::Color>,
    ) -> Option<cpui_render::Color> {
        let Some(target) = target else {
            let state = self.terminal.dock_mut(dock);
            state.last_bg = None;
            state.theme_fade = None;
            return None;
        };
        if let Some(prev) = self
            .terminal
            .dock(dock)
            .last_bg
            .filter(|&prev| prev != target)
        {
            let from = self.terminal.dock(dock).current_bg(prev);
            let clock = self.clock(crate::app::animation::TREE_ANIMATION);
            self.terminal.dock_mut(dock).theme_fade = clock.map(|clock| (from, target, clock));
        }
        let state = self.terminal.dock_mut(dock);
        state.last_bg = Some(target);
        Some(state.current_bg(target))
    }
}

impl TerminalPanel {
    /// 读取指定面板的展开、最大化和动画状态。
    pub(crate) fn dock(&self, dock: Dock) -> &DockState {
        match dock {
            Dock::Primary => &self.primary,
            Dock::Other => &self.other,
        }
    }

    /// 返回指定面板状态的可变引用。
    pub(in crate::app) fn dock_mut(&mut self, dock: Dock) -> &mut DockState {
        match dock {
            Dock::Primary => &mut self.primary,
            Dock::Other => &mut self.other,
        }
    }

    /// 正在最大化、还原或以最大尺寸滑出的面板暂时独占编辑区一栏。
    pub(in crate::app) fn fullscreen_dock(&self) -> Option<Dock> {
        Dock::ALL.into_iter().find(|&dock| {
            let state = self.dock(dock);
            (state.open || state.motion.is_some()) && (state.maximized || state.grow.is_some())
        })
    }

    /// 面板是否展开且未被占满编辑区一栏的另一侧面板隐藏。
    pub(in crate::app) fn dock_visible(&self, dock: Dock) -> bool {
        self.dock(dock).open && self.fullscreen_dock().is_none_or(|full| full == dock)
    }

    /// 另一侧面板是否在用：有标签、开着或正在动画中。
    pub(crate) fn other_dock_in_use(&self) -> bool {
        self.dock_has_tabs(Dock::Other) || self.other.open || self.other.motion.is_some()
    }

    /// 交换两个面板的归属：原来另一侧的面板成为默认面板，各栏和展开、最大化状态随之对调。
    ///
    /// 默认位置改变时调用，两侧的终端都留在原来的位置。
    pub(super) fn swap_docks(&mut self) {
        std::mem::swap(&mut self.primary, &mut self.other);
        for group in self
            .groups
            .iter_mut()
            .filter(|group| group.editor.is_none())
        {
            group.dock = group.dock.opposite();
        }
        self.primary.motion = None;
        self.other.motion = None;
    }
}

impl App {
    /// 状态栏是否有另一侧面板的开关：该面板中有终端（终端模块开着时），或者放着辅助标签。面板
    /// 收起后从这里展开，不必先打开默认面板。
    pub(crate) fn other_terminal_button(&self) -> bool {
        (self.terminal_enabled() && self.terminal.dock_has_tabs(Dock::Other))
            || self.has_aux_tabs_in(Dock::Other)
    }

    /// 是否把默认面板放在编辑区右边（`terminal.position` 为 `"right"`）。
    pub(crate) fn terminal_right(&self) -> bool {
        self.config.terminal_right == Some(true)
    }

    /// 指定面板的停靠位置是否在编辑区右边。
    pub(crate) fn dock_right(&self, dock: Dock) -> bool {
        self.terminal_right() ^ (dock == Dock::Other)
    }

    /// 当前停靠栏是否属于右侧面板。编辑器终端沿用默认面板的拆分方向。
    pub(crate) fn terminal_group_right(&self) -> bool {
        self.dock_right(self.terminal.group_dock(self.terminal.group_at))
    }

    /// 返回指定停靠面板的卡片，包含标签栏。未排入布局时为空矩形。
    pub(crate) fn terminal_dock_card(&self, dock: Dock) -> Rect {
        match dock {
            Dock::Primary => self.layout.terminal,
            Dock::Other => self.layout.other_terminal,
        }
    }

    /// 返回正在用的一栏所对应的停靠面板卡片。
    pub(crate) fn active_terminal_dock_card(&self) -> Rect {
        self.terminal_dock_card(self.terminal.group_dock(self.terminal.group_at))
    }

    /// 返回卡片包含逻辑坐标 `(x, y)` 的停靠面板，未命中时为 `None`。
    pub(in crate::app) fn terminal_dock_at(&self, x: f32, y: f32) -> Option<Dock> {
        Dock::ALL
            .into_iter()
            .find(|&dock| self.terminal_dock_card(dock).contains(x, y))
    }

    /// 网格放得下几列几行，以及像素尺寸（物理像素，程序查询时回答它）。
    pub(in crate::app) fn terminal_size(&self) -> Size {
        self.grid_size(self.terminal_content_card())
    }

    /// 内容范围为 `card` 的终端网格放得下几列几行，以及像素尺寸（见 [`Self::terminal_size`]）。
    pub(in crate::app) fn grid_size(&self, card: Rect) -> Size {
        let grid = grid_rect(card, self.fonts.terminal_line_height);
        let cols = (grid.w / self.metrics.terminal_cell).floor().max(2.0);
        let rows = (grid.h / self.fonts.terminal_line_height).floor().max(1.0);
        let scale = self
            .frame
            .renderer
            .as_ref()
            .map_or(1.0, |renderer| renderer.scale());
        Size {
            cols: cols.min(f32::from(u16::MAX)) as u16,
            rows: rows.min(f32::from(u16::MAX)) as u16,
            width: (cols * self.metrics.terminal_cell * scale) as u16,
            height: (rows * self.fonts.terminal_line_height * scale) as u16,
        }
    }

    /// 正在用的一栏的网格放不下一整行的零头（见 [`grid_slack`]）。
    pub(super) fn terminal_slack(&self) -> f32 {
        grid_slack(
            self.terminal_content_card(),
            self.fonts.terminal_line_height,
        )
    }

    /// 按各可见栏的网格尺寸启动终端，避免用另一侧面板的尺寸绘制第一屏。
    pub(super) fn terminal_spawn_geometry(&mut self) -> Vec<Option<(Size, f32)>> {
        (0..self.terminal.group_count())
            .map(|at| {
                self.terminal.group_shown(at).then(|| {
                    self.with_terminal_group(at, |app| (app.terminal_size(), app.terminal_slack()))
                })
            })
            .collect()
    }

    fn panel_clock(&mut self, duration: Duration) -> Option<Clock> {
        #[cfg(test)]
        if let Some(at) = self.terminal.frozen {
            return Some(Clock::frozen(at, duration));
        }
        self.clock(duration)
    }

    /// 显示或收起默认面板，带动画。收起时，面板内的焦点回到编辑区。
    ///
    /// 只改面板，不新建、不关标签。
    pub(in crate::app) fn set_terminal_open(&mut self, open: bool) {
        self.set_dock_open(Dock::Primary, open);
    }

    /// 显示或收起指定面板，带动画。收起时，面板内的焦点回到编辑区。
    ///
    /// 只改面板，不新建、不关标签。
    pub(in crate::app) fn set_dock_open(&mut self, dock: Dock, open: bool) {
        // 底部工具窗口互斥：终端、运行、Git 日志同一时刻只显示一个。展开默认停靠栏
        // （终端/运行）时先收起 Git 面板，即使面板本来就开着也要收起，避免两者叠在底部。
        if open && dock == Dock::Primary {
            self.dismiss_git_panel_for_bottom();
        }
        if open == self.terminal.dock(dock).open {
            return;
        }
        // 换位置动画的前半段仍在原处收起默认面板，该处也是另一侧面板的目标位置。
        // 展开另一侧面板前结束换位置动画，使两个面板在各自的位置上显示。
        if open
            && dock == Dock::Other
            && self
                .terminal
                .primary
                .motion
                .is_some_and(|motion| motion.moved)
        {
            self.terminal.primary.motion = None;
        }
        if !open && dock == Dock::Primary {
            // 面板收起后不再处于运行工具窗口模式，下次普通打开显示终端标签。
            self.run.pane_open = false;
        }
        let from = self.dock_shown(dock).0;
        let selected =
            !self.terminal_in_editor() && self.terminal.group_dock(self.terminal.group_at) == dock;
        let aux_focus = match self.shown_aux_tab_in(dock) {
            Some(crate::app::AuxTab::Result(_)) => self.focus_in_docked_search(),
            Some(crate::app::AuxTab::Outline) => {
                self.focus == Focus::Outline && self.outline_docked()
            }
            Some(crate::app::AuxTab::Debug | crate::app::AuxTab::Problems) => {
                self.focus == Focus::Debug
            }
            Some(crate::app::AuxTab::Page(_)) | None => false,
        };
        if !open && aux_focus {
            self.set_focus(Focus::Editor);
        }
        if !open && dock == Dock::Primary {
            self.blur_dock_page();
        }
        self.terminal.dock_mut(dock).open = open;
        if open {
            // 打开时各栏正在看的标签就在眼前，它们的未读点不需要保留。
            let t = &mut self.terminal;
            if t.dock_visible(dock) {
                if selected && let Some(tab) = t.tab_mut() {
                    tab.mark_seen();
                }
                for (at, group) in t.groups.iter_mut().enumerate() {
                    if at != t.group_at
                        && group.dock == dock
                        && group.editor.is_none()
                        && let Some(tab) = group.tabs.get_mut(group.active)
                    {
                        tab.mark_seen();
                    }
                }
            }
            if selected {
                self.drop_other_tab_state();
            }
        } else if selected {
            self.finish_terminal_rename(true);
            if self.focus.in_terminal() {
                self.blur_terminal_tab();
                self.set_focus(Focus::Editor);
            }
        }
        self.terminal.dock_mut(dock).motion =
            self.panel_clock(SIDEBAR_ANIMATION)
                .map(|clock| PanelMotion {
                    from,
                    moved: false,
                    clock,
                });
    }

    /// 状态栏上的终端按钮和 ⌘J：默认面板正显示终端时收起，收起或正显示辅助标签（问题、调试等）
    /// 时切换到终端（没有标签时开一个）。
    ///
    /// 与焦点位置无关，收起时焦点在面板外的留在原处。
    pub(in crate::app) fn click_terminal_button(&mut self) {
        if self.terminal.primary.open && self.shown_aux_tab_in(Dock::Primary).is_none() {
            self.set_terminal_open(false);
        } else {
            self.open_terminal_panel();
        }
        self.reset_blink();
        self.relayout();
        self.request_redraw();
    }

    /// 切换另一侧面板并在展开后恢复该处的焦点。
    pub(in crate::app) fn toggle_other_terminal_dock(&mut self) {
        if self.terminal.other.open {
            self.set_dock_open(Dock::Other, false);
        } else if self.terminal_enabled() && self.terminal.dock_has_tabs(Dock::Other) {
            self.reveal_terminal_dock(Dock::Other);
            self.set_dock_open(Dock::Other, true);
            self.focus_terminal_dock(Dock::Other);
            self.start_terminal();
        } else if self.has_aux_tabs_in(Dock::Other) {
            // 只放着辅助标签：显示最后一个辅助标签。
            if let Some(&tab) = self.aux_tabs_in(Dock::Other).last() {
                self.show_aux_tab(tab);
            }
        }
        self.reset_blink();
        self.relayout();
        self.request_redraw();
    }

    /// 面板 `dock` 里有东西可显示：终端（含等着建的和排队的运行）、辅助标签，或者是拖动时临时
    /// 展开的默认面板。空的面板不应开着，见 [`Self::collapse_empty_docks`]。
    pub(in crate::app) fn dock_in_use(&self, dock: Dock) -> bool {
        let t = &self.terminal;
        t.dock_has_tabs(dock)
            || self.has_aux_tabs_in(dock)
            || (dock == Dock::Primary && (t.drag_opened || self.run.pane_open))
    }

    /// 收起空了的面板（见 [`Self::dock_in_use`]），清掉开着和最大化的记录，存下来也是收着；
    /// `animate` 为假时直接收好，不播动画。最后一个标签离开面板时和恢复现场之后调用。
    pub(in crate::app) fn collapse_empty_docks(&mut self, animate: bool) {
        for dock in Dock::ALL {
            if self.dock_in_use(dock) {
                continue;
            }
            self.set_dock_open(dock, false);
            let state = self.terminal.dock_mut(dock);
            state.maximized = false;
            state.grow = None;
            if !animate {
                state.motion = None;
            }
        }
    }

    /// 收起当前停靠栏所在的面板。
    pub(in crate::app) fn collapse_terminal_dock(&mut self) {
        let dock = self.terminal.group_dock(self.terminal.group_at);
        self.set_dock_open(dock, false);
        self.reset_blink();
        self.relayout();
        self.request_redraw();
    }

    /// 打开面板时让出被另一面板占用的编辑区一栏。
    pub(in crate::app) fn reveal_terminal_dock(&mut self, dock: Dock) {
        if self.terminal.fullscreen_dock() == Some(dock.opposite()) {
            let other = self.terminal.dock_mut(dock.opposite());
            other.maximized = false;
            other.grow = None;
        }
    }

    /// 将焦点放进指定面板。上一次使用的栏属于该面板时优先使用该栏，否则使用第一栏。
    pub(in crate::app) fn focus_terminal_dock(&mut self, dock: Dock) {
        self.hide_aux_tab(dock);
        if let Some(at) = self.terminal.last_dock_group(dock) {
            self.focus_terminal_group(at);
        }
        self.set_focus(Focus::Terminal);
        self.terminal_activated();
    }

    /// 把焦点放回打开着的终端面板，优先默认位置的一个；都没打开时不动。
    pub(in crate::app) fn focus_shown_terminal(&mut self) {
        let mut docks = [Dock::Primary, Dock::Other].into_iter();
        if let Some(dock) = docks.find(|&dock| self.terminal.dock(dock).open) {
            self.focus_terminal_dock(dock);
        }
    }

    /// 面板露出的比例（0 到 1）和动画中所在的一侧（在右边为真）。
    pub(in crate::app) fn dock_shown(&self, dock: Dock) -> (f32, bool) {
        let right = self.dock_right(dock);
        let state = self.terminal.dock(dock);
        let target = if state.open { 1.0 } else { 0.0 };
        let Some(motion) = state.motion else {
            return (target, right);
        };
        if !motion.moved {
            return (motion.clock.between(motion.from, target), right);
        }
        let ease = |t: f32| 1.0 - (1.0 - t.min(1.0)).powi(3);
        let t = motion.clock.linear() * 2.0;
        if t < 1.0 {
            (1.0 - ease(t), !right)
        } else {
            (ease(t - 1.0), right)
        }
    }

    /// 返回面板命令的目标：焦点所在的停靠面板、占满编辑区一栏的面板或默认面板。
    pub(crate) fn terminal_action_dock(&self) -> Dock {
        if self.focus.in_terminal() && !self.terminal_in_editor() {
            self.terminal.group_dock(self.terminal.group_at)
        } else {
            self.terminal.fullscreen_dock().unwrap_or(Dock::Primary)
        }
    }

    /// 最大化或还原焦点所在的面板（⌘⇧↩）。
    ///
    /// 大小逐渐变化，shell 随尺寸更新重排，与拖动分隔条时相同。默认面板收起时打开并直接最大化。
    /// 最大化后编辑区和另一侧面板不可见，焦点放进目标面板。
    pub(in crate::app) fn toggle_terminal_maximized(&mut self) {
        self.toggle_terminal_maximized_dock(self.terminal_action_dock());
    }

    /// 最大化或还原指定面板 `dock`。
    pub(in crate::app) fn toggle_terminal_maximized_dock(&mut self, dock: Dock) {
        if !self.terminal.dock(dock).open {
            if dock == Dock::Primary {
                self.terminal.primary.maximized = true;
                self.open_terminal_panel();
            } else {
                self.set_terminal_maximized(dock, true);
                self.focus_maximized_dock(dock);
            }
        } else {
            let maximized = !self.terminal.dock(dock).maximized;
            self.set_terminal_maximized(dock, maximized);
            if maximized
                && (self.shown_aux_tab_in(dock).is_some()
                    || !self.focus.in_terminal()
                    || self.terminal_in_editor()
                    || self.terminal.group_dock(self.terminal.group_at) != dock)
            {
                self.focus_maximized_dock(dock);
            }
        }
        self.reset_blink();
        self.relayout();
        self.request_redraw();
    }

    /// 最大化面板 `dock` 后焦点放进其中：正显示辅助标签时放进它（结果列表、大纲等），标签不换成
    /// 终端。调试面板和问题面板最大化时以 [`Focus::Debug`] 占位，避免按键和输入法写入被遮挡的
    /// 编辑区。
    pub(in crate::app) fn focus_maximized_dock(&mut self, dock: Dock) {
        match self.shown_aux_tab_in(dock) {
            Some(crate::app::AuxTab::Result(_)) => self.set_focus(Focus::SearchDock),
            Some(crate::app::AuxTab::Outline) => self.set_focus(Focus::Outline),
            Some(crate::app::AuxTab::Page(_)) => self.set_focus(Focus::DockPage),
            Some(crate::app::AuxTab::Debug | crate::app::AuxTab::Problems) => {
                self.set_focus(Focus::Debug);
            }
            None => self.focus_terminal_dock(dock),
        }
    }

    /// 设置最大化状态并开始过渡：面板在平常大小和整栏之间伸缩，方向由 `maximized` 决定。
    ///
    /// 上一段过渡还没走完时（例如拖动时吸附又松开）从当前的位置往回走。
    pub(in crate::app) fn set_terminal_maximized(&mut self, dock: Dock, maximized: bool) {
        if maximized {
            self.reveal_terminal_dock(dock);
        } else if self.focus == Focus::Debug {
            self.set_focus(Focus::Editor);
        }
        if self.terminal.dock(dock).maximized != maximized {
            let grow = match self.terminal.dock(dock).grow.filter(|clock| !clock.done()) {
                Some(clock) => Some(clock.reversed()),
                None => self.panel_clock(SIDEBAR_ANIMATION),
            };
            let state = self.terminal.dock_mut(dock);
            state.maximized = maximized;
            state.grow = grow;
            self.remember_session();
        }
    }

    /// 要在编辑区里打开或切换文件：面板最大化着时先还原，让出编辑区。
    pub(in crate::app) fn make_room_for_editor(&mut self) {
        if let Some(dock) = self.terminal.fullscreen_dock() {
            self.set_terminal_maximized(dock, false);
        }
    }

    /// 切换默认面板的位置（编辑区右边或下面），写回配置文件并重新排版（见
    /// [`Self::terminal_position_changed`]）。
    pub(in crate::app) fn toggle_terminal_position(&mut self) {
        self.config.terminal_right = Some(!self.terminal_right());
        self.save_config();
        self.terminal_position_changed();
        self.keep_one_aux_tab();
        self.relayout();
        self.remember_session();
        self.request_redraw();
    }

    /// `terminal.position` 已经改变：只用默认面板时，面板换到新位置，开着时先在原处收起再从新
    /// 位置出来；另一侧面板也在用时，两侧的终端都留在原处，只有默认面板换成新位置的那一个。
    pub(in crate::app) fn terminal_position_changed(&mut self) {
        if self.terminal.other_dock_in_use() {
            self.terminal.swap_docks();
        } else if self.terminal.primary.open {
            self.terminal.primary.motion =
                self.panel_clock(MOVE_ANIMATION).map(|clock| PanelMotion {
                    from: 1.0,
                    moved: true,
                    clock,
                });
        }
        self.collapse_empty_docks(true);
    }
}
