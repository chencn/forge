//! 辅助栏在现场中的保存和恢复：结果标签及其所在的一侧、各面板正在显示的辅助标签，以及面板的
//! 展开、最大化和大小（面板里只有辅助标签时也记）。大纲的位置仍以配置为准。

use winc_config::{AuxKind, AuxPanel, AuxSession};

use super::*;

impl App {
    /// 右侧（`right` 为真）或下方的辅助栏是哪个停靠面板。
    pub(crate) fn side_dock(&self, right: bool) -> Dock {
        if right == self.terminal_right() {
            Dock::Primary
        } else {
            Dock::Other
        }
    }

    /// 面板 `dock` 选中的辅助标签：面板收着时也算；选中的是终端时为 `None`。
    fn active_aux_tab_in(&self, dock: Dock) -> Option<AuxTab> {
        let d = &self.search_dialog;
        let outline = AuxTab::Outline;
        let result = AuxTab::Result(d.pinned);
        if self.panels.outline.in_panel
            && self.outline_docked()
            && self.aux_tab_dock(outline) == dock
        {
            Some(outline)
        } else if (d.docked || d.pinned.is_some())
            && d.in_panel
            && self.aux_tab_dock(result) == dock
        {
            Some(result)
        } else {
            None
        }
    }

    /// 辅助栏的现场；两侧都没有辅助标签时为 `None`。
    pub(in crate::app) fn aux_session(&self) -> Option<AuxSession> {
        let tabs: Vec<(AuxKind, bool)> = (self.result_tabs().into_iter())
            .filter_map(|tab| Some((self.saved_result_kind(tab)?, self.result_tab_right(tab))))
            .collect();
        if tabs.is_empty() && !self.outline_docked() {
            return None;
        }
        let panel = |right: bool| {
            let dock = self.side_dock(right);
            let state = self.terminal.dock(dock);
            let shown = self.active_aux_tab_in(dock).and_then(|tab| match tab {
                AuxTab::Outline => Some(AuxKind::Outline),
                AuxTab::Debug | AuxTab::Problems => None,
                AuxTab::Result(tab) => self.saved_result_kind(tab),
            });
            AuxPanel {
                open: state.open,
                maximized: state.maximized,
                shown,
            }
        };
        let bookmarks = tabs.iter().any(|(kind, _)| *kind == AuxKind::Bookmarks);
        Some(AuxSession {
            search: self.search_session(),
            bookmarks: bookmarks.then(|| self.pinned_bookmarks_file()).flatten(),
            bottom: panel(false),
            right: panel(true),
            height: self.terminal.height,
            width: self.terminal.width,
            tabs,
        })
    }

    /// 窗口建好时按现场恢复辅助栏，在恢复终端之后：启动时恢复的目录在窗口创建之前打开。没有记录
    /// 时只收起空的面板；测量启动时间时不恢复，后台还在读取目录的标签时随标签一起恢复。
    pub(in crate::app) fn restore_aux_for_window(&mut self) {
        if self.frame.bench.silent() || self.restoring_tabs() {
            return;
        }
        match self.current_session().and_then(|s| s.aux.clone()) {
            Some(aux) => self.restore_aux_session(Some(&aux)),
            // 现场里记成开着的空面板不打开。
            None => {
                self.collapse_empty_docks(false);
                self.relayout();
            }
        }
    }

    /// 按现场 `session` 恢复辅助栏，在恢复终端之后调用；没有记录时关掉全部结果标签。
    ///
    /// 面板里没有终端时显示一个辅助标签；面板直接到位，没有打开动画，焦点不动。
    pub(in crate::app) fn restore_aux_session(&mut self, session: Option<&AuxSession>) {
        self.restore_result_tabs(session);
        if session.is_some() {
            self.panels.outline.in_panel = false;
        }
        let panels = session.map(|s| [(false, s.bottom), (true, s.right)]);
        // 结果标签同一时刻只显示一个：记下显示着的结果标签时，另一侧不拿结果标签来补。
        let result_shown = (panels.iter().flatten())
            .any(|(_, panel)| panel.shown.is_some_and(|kind| kind != AuxKind::Outline));
        for (right, panel) in panels.into_iter().flatten() {
            let dock = self.side_dock(right);
            let tabs = self.aux_tabs_in(dock);
            if tabs.is_empty() {
                continue;
            }
            let spare = (tabs.iter().rev().copied())
                .find(|&tab| tab == AuxTab::Outline || !result_shown)
                .filter(|_| !self.terminal.dock_has_tabs(dock));
            let saved = tabs.iter().copied().find(|&tab| {
                let kind = match tab {
                    AuxTab::Outline => Some(AuxKind::Outline),
                    AuxTab::Debug | AuxTab::Problems => None,
                    AuxTab::Result(tab) => self.saved_result_kind(tab),
                };
                kind.is_some() && kind == panel.shown
            });
            let shown = saved.or(spare);
            match shown {
                Some(AuxTab::Outline) => self.panels.outline.in_panel = true,
                Some(AuxTab::Debug) => self.debug.panel.in_panel = true,
                Some(AuxTab::Problems) => self.lsp.panel.in_panel = true,
                Some(AuxTab::Result(tab)) => self.show_restored_result(tab),
                None => {}
            }
            self.ensure_terminal_dock_group(dock);
            self.terminal.dock_mut(dock).maximized = panel.maximized;
            self.set_dock_open(dock, panel.open);
            self.terminal.dock_mut(dock).motion = None;
        }
        if let Some(session) = session {
            if session.height > 0.0 {
                self.terminal.height = session.height;
            }
            if session.width > 0.0 {
                self.terminal.width = session.width;
            }
        }
        // 现场里记成开着的空面板不打开；上一个目录的辅助标签关掉后空了的面板收起。
        self.collapse_empty_docks(false);
        if self.focus_in_docked_search() && !self.docked_search_shown() {
            self.set_focus(Focus::Editor);
        }
        self.relayout();
        self.request_redraw();
    }
}
