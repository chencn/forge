//! 辅助栏：编辑区下方和右侧的两个停靠面板。除终端外，大纲（移到辅助栏时）、调试面板、问题面板、
//! 放进面板的结果（查找结果、书签、用法、定义）和插件的停靠页面也以标签的形式放在这里，统称辅助标签。
//! 停靠页面总在终端所在的面板中，移到另一侧时终端所在的面板一起移过去。
//!
//! 每个辅助标签各自在下方或右侧的辅助栏中，排在所在面板第一栏的标签栏最左边，可以单独移到
//! 另一个辅助栏（菜单、标签栏上的移动按钮或拖动）。大纲的位置写在配置中
//! （`editor.outlinePosition`）；结果标签的位置只在本次运行中记住，新放进的结果标签与最近
//! 移动过的结果标签在同一侧，没有移动过时在默认面板。
//!
//! 一个面板同一时刻只显示一个辅助标签或终端；结果标签共用一份列表，同一时刻只显示其中一个。

mod session;

use winc_config::OutlinePosition;

use super::search_dialog::ResultTab;
use super::*;
use cpui_render::Rect;

use crate::app::terminal::{DEFAULT_HEIGHT, Dock};

/// 拖动的辅助标签松开后放到哪里。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AuxDrop {
    /// 右侧（`true`）或下方的辅助栏。
    Panel(bool),
    /// 文件树下方（只有大纲）。
    Sidebar,
}

/// 编辑区边上接住拖动的辅助标签的一条的宽度（逻辑像素）：那一侧的辅助栏收着时拖到这里打开它。
const DROP_EDGE: f32 = 96.0;

/// 面板标签栏上的一个辅助标签。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AuxTab {
    /// 大纲。
    Outline,
    /// 调试面板。
    Debug,
    /// 问题面板。
    Problems,
    /// 结果标签，见 [`ResultTab`]。
    Result(ResultTab),
    /// 插件的停靠页面。
    Page(winc_editor::DocumentId),
}

impl App {
    /// 大纲作为辅助标签显示在辅助栏中（`editor.outlinePosition` 为 `bottom` 或 `right`），而不是
    /// 在文件树下方。
    pub(crate) fn outline_docked(&self) -> bool {
        self.config.outline != Some(false)
            && (self.config.outline_position).is_some_and(|p| p != OutlinePosition::Sidebar)
    }

    /// 结果标签 `tab` 是否在右侧的辅助栏（见本模块的说明）。
    pub(crate) fn result_tab_right(&self, tab: ResultTab) -> bool {
        let sides = &self.search_dialog.sides;
        let side = sides.iter().find(|(t, _)| *t == tab).or(sides.last());
        side.map(|&(_, right)| right)
            .or(self.state.search_panel_right)
            .unwrap_or_else(|| self.terminal_right())
    }

    /// 辅助标签 `tab` 是否在右侧的辅助栏。
    pub(crate) fn aux_tab_right(&self, tab: AuxTab) -> bool {
        match tab {
            AuxTab::Outline => self.config.outline_position == Some(OutlinePosition::Right),
            AuxTab::Debug => (self.debug.panel.right).unwrap_or_else(|| self.terminal_right()),
            AuxTab::Problems => (self.lsp.panel.right).unwrap_or_else(|| self.terminal_right()),
            AuxTab::Result(tab) => self.result_tab_right(tab),
            AuxTab::Page(_) => self.terminal_right(),
        }
    }

    /// 辅助标签 `tab` 所在的停靠面板。
    pub(crate) fn aux_tab_dock(&self, tab: AuxTab) -> Dock {
        if self.aux_tab_right(tab) == self.terminal_right() {
            Dock::Primary
        } else {
            Dock::Other
        }
    }

    /// 面板 `dock` 中的辅助标签，按标签栏上的顺序：大纲、调试面板、问题面板，其后是结果标签和停靠页面。
    pub(crate) fn aux_tabs_in(&self, dock: Dock) -> Vec<AuxTab> {
        let outline = self.outline_docked().then_some(AuxTab::Outline);
        let results = self.result_tabs().into_iter().map(AuxTab::Result);
        let debug = self.debug_tab_open().then_some(AuxTab::Debug);
        let problems = self.problems_tab_open().then_some(AuxTab::Problems);
        let pages = self.dock_page_tabs().map(AuxTab::Page);
        (outline
            .into_iter()
            .chain(debug)
            .chain(problems)
            .chain(results)
            .chain(pages))
        .filter(|&tab| self.aux_tab_dock(tab) == dock)
        .collect()
    }

    /// 面板 `dock` 中有没有辅助标签。
    pub(crate) fn has_aux_tabs_in(&self, dock: Dock) -> bool {
        !self.aux_tabs_in(dock).is_empty()
    }

    /// 大纲的标签正在显示。
    pub(crate) fn outline_tab_shown(&self) -> bool {
        self.panels.outline.in_panel
            && self.outline_docked()
            && self
                .terminal
                .dock_visible(self.aux_tab_dock(AuxTab::Outline))
    }

    /// 面板 `dock` 正在显示的辅助标签；显示的是终端时为 `None`。
    pub(crate) fn shown_aux_tab_in(&self, dock: Dock) -> Option<AuxTab> {
        let outline = AuxTab::Outline;
        let result = AuxTab::Result(self.search_dialog.pinned);
        if self.outline_tab_shown() && self.aux_tab_dock(outline) == dock {
            Some(outline)
        } else if self.docked_search_shown() && self.aux_tab_dock(result) == dock {
            Some(result)
        } else if self.debug_tab_shown() && self.aux_tab_dock(AuxTab::Debug) == dock {
            Some(AuxTab::Debug)
        } else if self.problems_tab_shown() && self.aux_tab_dock(AuxTab::Problems) == dock {
            Some(AuxTab::Problems)
        } else {
            (dock == Dock::Primary)
                .then(|| self.shown_dock_page())
                .flatten()
                .map(AuxTab::Page)
        }
    }

    /// 第 `group` 栏放着辅助标签：它是面板的第一栏，面板中有辅助标签。
    pub(crate) fn aux_tab_group(&self, group: usize) -> bool {
        let dock = self.terminal.group_dock(group);
        self.terminal.dock_groups(dock).next() == Some(group) && self.has_aux_tabs_in(dock)
    }

    /// 第 `group` 栏正在显示辅助标签（而不是终端）。
    pub(crate) fn aux_tab_shown_in_group(&self, group: usize) -> bool {
        let dock = self.terminal.group_dock(group);
        self.aux_tab_group(group) && self.shown_aux_tab_in(dock).is_some()
    }

    /// 面板 `dock` 改为显示终端：其中的辅助标签不再显示。面板收着时同样换下，否则面板打开后
    /// 仍显示原来的标签，按键却交给终端。
    pub(in crate::app) fn hide_aux_tab(&mut self, dock: Dock) {
        self.clear_aux_panel(dock);
    }

    /// 打开面板 `dock`，换到放辅助标签的第一栏（没有栏时建一个空栏），其中选中的停靠页面换下。
    pub(in crate::app) fn reveal_aux_panel(&mut self, dock: Dock) {
        if dock == Dock::Primary {
            self.hide_dock_page();
        }
        self.reveal_terminal_dock(dock);
        let group = self.ensure_terminal_dock_group(dock);
        self.focus_terminal_group(group);
        if !self.terminal.dock(dock).open {
            self.set_dock_open(dock, true);
        }
        if self.terminal.height <= 0.0 {
            self.terminal.height = DEFAULT_HEIGHT;
        }
    }

    /// 在辅助栏中显示大纲的标签，焦点交给大纲。
    pub(in crate::app) fn show_outline_tab(&mut self) {
        if !self.outline_docked() {
            return;
        }
        let dock = self.aux_tab_dock(AuxTab::Outline);
        self.clear_aux_panel(dock);
        self.panels.outline.in_panel = true;
        self.reveal_aux_panel(dock);
        self.set_focus(Focus::Outline);
        self.panels.outline.selected = None;
        self.relayout();
        self.sync_outline(std::time::Instant::now());
        self.request_redraw();
    }

    /// 显示辅助标签 `tab`。
    pub(in crate::app) fn show_aux_tab(&mut self, tab: AuxTab) {
        match tab {
            AuxTab::Outline => self.show_outline_tab(),
            AuxTab::Debug => self.show_debug_tab(),
            AuxTab::Problems => self.show_problems_tab(),
            AuxTab::Result(result) => {
                // 同一面板里的其他标签换下来，别的面板里的保持显示。
                self.yield_aux_panel(self.aux_tab_dock(tab));
                self.show_result_tab(result);
            }
            AuxTab::Page(doc) => {
                self.clear_aux_panel(self.aux_tab_dock(tab));
                self.show_dock_tab(doc);
            }
        }
    }

    /// 在辅助栏中显示不接受键盘焦点的标签 `tab`（调试面板或问题面板），焦点不进入面板。
    pub(in crate::app) fn show_passive_tab(&mut self, tab: AuxTab) {
        let dock = self.aux_tab_dock(tab);
        let focus = if self.terminal.dock(dock).maximized {
            Focus::Debug
        } else {
            match self.focus {
                Focus::Terminal | Focus::Debug => Focus::Editor,
                focus => focus,
            }
        };
        self.clear_aux_panel(dock);
        if tab == AuxTab::Problems {
            self.lsp.panel.in_panel = true;
        } else {
            self.debug.panel.in_panel = true;
        }
        self.reveal_aux_panel(dock);
        self.set_focus(focus);
        self.relayout();
        self.request_redraw();
    }

    /// 面板 `dock` 中的大纲、调试面板、问题面板和停靠页面换下来，让给结果标签。
    pub(in crate::app) fn yield_aux_panel(&mut self, dock: Dock) {
        if self.aux_tab_dock(AuxTab::Outline) == dock {
            self.panels.outline.in_panel = false;
        }
        if self.aux_tab_dock(AuxTab::Debug) == dock {
            self.debug.panel.in_panel = false;
        }
        if self.aux_tab_dock(AuxTab::Problems) == dock {
            self.lsp.panel.in_panel = false;
        }
        if dock == Dock::Primary {
            self.hide_dock_page();
        }
    }

    /// 面板 `dock` 中的辅助标签都换下来，让给大纲、调试面板或问题面板。
    ///
    /// 面板收着时也换下来，否则再打开面板时，原来的标签与新的标签会同时显示。
    fn clear_aux_panel(&mut self, dock: Dock) {
        self.yield_aux_panel(dock);
        if self.aux_tab_dock(AuxTab::Result(self.search_dialog.pinned)) == dock {
            self.search_dialog.in_panel = false;
        }
    }

    /// 面板的位置改变之后调用：同一面板中选中的辅助标签多于一个时，只留下标签栏上最后的一个。
    pub(in crate::app) fn keep_one_aux_tab(&mut self) {
        let result = AuxTab::Result(self.search_dialog.pinned);
        for dock in Dock::ALL {
            let mut kept = false;
            for tab in self.aux_tabs_in(dock).into_iter().rev() {
                match tab {
                    AuxTab::Page(doc) => {
                        if self.selected_dock_page() == Some(doc) {
                            if kept {
                                self.hide_dock_page();
                            } else {
                                kept = true;
                            }
                        }
                    }
                    AuxTab::Outline => {
                        self.panels.outline.in_panel &= !kept;
                        kept |= self.panels.outline.in_panel;
                    }
                    AuxTab::Debug => {
                        self.debug.panel.in_panel &= !kept;
                        kept |= self.debug.panel.in_panel;
                    }
                    AuxTab::Problems => {
                        self.lsp.panel.in_panel &= !kept;
                        kept |= self.lsp.panel.in_panel;
                    }
                    AuxTab::Result(_) if tab == result => {
                        self.search_dialog.in_panel &= !kept;
                        kept |= self.search_dialog.in_panel;
                    }
                    AuxTab::Result(_) => {}
                }
            }
        }
        self.leave_hidden_aux_tab();
    }

    /// 焦点所在的辅助标签已不再显示时交还编辑区。
    fn leave_hidden_aux_tab(&mut self) {
        let left = match self.focus {
            Focus::Outline => self.outline_docked() && !self.outline_tab_shown(),
            Focus::Debug => !self.debug_tab_shown() && !self.problems_tab_shown(),
            Focus::DockPage => self.shown_dock_page().is_none(),
            _ => self.focus_in_docked_search() && !self.docked_search_shown(),
        };
        if left {
            self.set_focus(Focus::Editor);
        }
    }

    /// 关闭辅助标签 `tab`：大纲放回文件树下方，结果标签关掉，停靠页面关闭并告诉插件。
    pub(in crate::app) fn close_aux_tab(&mut self, tab: AuxTab) {
        match tab {
            AuxTab::Outline => self.set_outline_position(OutlinePosition::Sidebar),
            AuxTab::Debug => self.close_debug_tab(),
            AuxTab::Problems => self.close_problems_tab(),
            AuxTab::Result(tab) => self.close_result_tab(tab),
            AuxTab::Page(doc) => {
                let dock = self.aux_tab_dock(tab);
                let shown = self.shown_aux_tab_in(dock) == Some(tab);
                if shown {
                    self.hide_dock_page();
                }
                self.forget_plugin_page(doc);
                if shown {
                    return self.after_aux_tab_closed(dock);
                }
                self.leave_dock(dock);
                self.relayout();
                self.request_redraw();
            }
        }
    }

    /// 把大纲放到 `position`：文件树下方，或下方、右侧的辅助栏（成为辅助标签），写回配置。移进
    /// 辅助栏时显示它的标签。
    pub(in crate::app) fn set_outline_position(&mut self, position: OutlinePosition) {
        let old = self
            .outline_docked()
            .then(|| self.aux_tab_dock(AuxTab::Outline));
        let was_shown = self.outline_tab_shown();
        self.config.outline_position = Some(position);
        self.panels.outline.motion = None;
        self.save_config();
        self.panels.outline.in_panel = false;
        if position == OutlinePosition::Sidebar {
            if self.focus == Focus::Outline {
                self.set_focus(Focus::Editor);
            }
            if let Some(old) = old.filter(|_| was_shown) {
                self.after_aux_tab_closed(old);
            }
        } else {
            if let Some(old) = old {
                self.leave_dock(old);
            }
            self.show_outline_tab();
        }
        self.relayout();
        self.request_redraw();
    }

    /// 把辅助标签 `tab` 移到右侧（`right` 为真）或下方的辅助栏；移的是正在显示的标签时，在新的
    /// 面板里显示它，原来的面板改为显示余下的辅助标签或终端。停靠页面随终端所在的面板移过去。
    pub(in crate::app) fn move_aux_tab(&mut self, tab: AuxTab, right: bool) {
        if right == self.aux_tab_right(tab) {
            return;
        }
        let old = self.aux_tab_dock(tab);
        let shown = self.shown_aux_tab_in(old) == Some(tab);
        match tab {
            AuxTab::Outline => {
                let position = if right {
                    OutlinePosition::Right
                } else {
                    OutlinePosition::Bottom
                };
                self.config.outline_position = Some(position);
                self.save_config();
            }
            AuxTab::Debug => self.debug.panel.right = Some(right),
            AuxTab::Problems => self.lsp.panel.right = Some(right),
            AuxTab::Result(result) => {
                let sides = &mut self.search_dialog.sides;
                sides.retain(|(t, _)| *t != result);
                sides.push((result, right));
                self.update_state(move |state| state.search_panel_right = Some(right));
            }
            AuxTab::Page(doc) => {
                self.toggle_terminal_position();
                if shown {
                    self.show_aux_tab(AuxTab::Page(doc));
                }
                self.relayout();
                self.request_redraw();
                return;
            }
        }
        if shown {
            self.show_aux_tab(tab);
            self.after_aux_tab_closed(old);
        } else {
            self.leave_dock(old);
            self.relayout();
        }
        self.request_redraw();
    }

    /// 辅助标签离开了面板 `dock`：面板里没有终端、也没有别的辅助标签时收起。
    fn leave_dock(&mut self, dock: Dock) {
        if !self.terminal.dock_has_tabs(dock) && !self.has_aux_tabs_in(dock) {
            self.set_dock_open(dock, false);
        }
    }

    /// 面板 `dock` 中显示的辅助标签关掉或移走了：面板里还有辅助标签时显示最后一个，否则显示
    /// 终端；面板里也没有终端时收起。
    pub(in crate::app) fn after_aux_tab_closed(&mut self, dock: Dock) {
        if self.shown_aux_tab_in(dock).is_some() {
            return;
        }
        if let Some(&next) = self.aux_tabs_in(dock).last() {
            return self.show_aux_tab(next);
        }
        self.leave_hidden_aux_tab();
        self.leave_dock(dock);
        self.relayout();
        self.request_redraw();
    }

    /// 正在拖动的辅助标签 `tab` 在 (`x`, `y`) 松开时放到哪里，以及标出落点的区域；不能放或放回
    /// 原处时返回 `None`。辅助栏开着时落点是整个面板，收着时是编辑区靠那一侧的一条；大纲还可以
    /// 拖回侧栏，放回文件树下方。
    pub(crate) fn aux_drop_at(&self, tab: AuxTab, x: f32, y: f32) -> Option<(AuxDrop, Rect)> {
        let here = match tab {
            AuxTab::Outline if !self.outline_docked() => None,
            _ => Some(self.aux_tab_right(tab)),
        };
        let sidebar = self.layout.sidebar;
        if sidebar.contains(x, y) {
            return (tab == AuxTab::Outline && here.is_some())
                .then_some((AuxDrop::Sidebar, sidebar));
        }
        let editor = self.layout.editor;
        let found = Dock::ALL.into_iter().find_map(|dock| {
            let card = self.terminal_dock_card(dock);
            (card.w > 0.0 && card.h > 0.0 && card.contains(x, y))
                .then(|| (self.dock_right(dock), card))
        });
        let (right, area) = found.or_else(|| {
            if !editor.contains(x, y) {
                return None;
            }
            if x > editor.right() - DROP_EDGE {
                let strip = Rect::new(editor.right() - DROP_EDGE, editor.y, DROP_EDGE, editor.h);
                Some((true, strip))
            } else if y > editor.bottom() - DROP_EDGE {
                let strip = Rect::new(editor.x, editor.bottom() - DROP_EDGE, editor.w, DROP_EDGE);
                Some((false, strip))
            } else {
                None
            }
        })?;
        (here != Some(right)).then_some((AuxDrop::Panel(right), area))
    }

    /// 把拖动的辅助标签 `tab` 放到 `drop`。
    pub(in crate::app) fn drop_aux_tab(&mut self, tab: AuxTab, drop: AuxDrop) {
        match (tab, drop) {
            (AuxTab::Outline, AuxDrop::Sidebar) => {
                self.set_outline_position(OutlinePosition::Sidebar);
            }
            (AuxTab::Outline, AuxDrop::Panel(right)) if !self.outline_docked() => {
                let position = if right {
                    OutlinePosition::Right
                } else {
                    OutlinePosition::Bottom
                };
                self.set_outline_position(position);
            }
            (_, AuxDrop::Panel(right)) => self.move_aux_tab(tab, right),
            (_, AuxDrop::Sidebar) => {}
        }
    }

    /// 正在拖出的辅助标签：拖出了一段距离时返回它。
    pub(crate) fn dragged_aux_tab(&self) -> Option<AuxTab> {
        match self.pointer.drag {
            crate::app::Drag::AuxTab {
                tab, moving: true, ..
            } => Some(tab),
            _ => None,
        }
    }
}
