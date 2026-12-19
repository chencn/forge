//! 左侧活动栏（Forge 风格）：竖排图标按钮，切换文件、提交、终端、运行和 Git 日志。

use super::*;
use winc_i18n::t;

impl App {
    /// 左侧活动栏上各按钮的位置：顶部是文件、提交，底部是终端、运行、Git 日志。
    pub(crate) fn rail_buttons(&self) -> Vec<(Rect, RailButton)> {
        let rail = self.layout.rail;
        if rail.w <= 0.0 || rail.h <= 0.0 {
            return Vec::new();
        }
        let x = rail.x + (rail.w - RAIL_BUTTON) / 2.0;
        let step = RAIL_BUTTON + RAIL_GAP;
        let mut out = Vec::new();
        let mut y = rail.y + RAIL_PAD;

        out.push((Rect::new(x, y, RAIL_BUTTON, RAIL_BUTTON), RailButton::Files));
        y += step;
        if self.git.root.is_some() || self.view_tab_share(SidebarView::Commit) > 0.0 {
            out.push((
                Rect::new(x, y, RAIL_BUTTON, RAIL_BUTTON),
                RailButton::Commit,
            ));
        }

        // 终端模块关闭时，左下角的终端和运行入口都不显示。
        let mut bottom = Vec::new();
        if self.terminal_enabled() {
            bottom.push(RailButton::Terminal);
            bottom.push(RailButton::Run);
        }
        if self.git.root.is_some() {
            bottom.push(RailButton::GitLog);
        }
        let total =
            bottom.len() as f32 * RAIL_BUTTON + bottom.len().saturating_sub(1) as f32 * RAIL_GAP;
        let mut by = rail.bottom() - RAIL_PAD - total;
        for button in bottom {
            out.push((Rect::new(x, by, RAIL_BUTTON, RAIL_BUTTON), button));
            by += step;
        }
        out
    }

    /// 活动栏按钮是否处于选中状态：当前视图、终端面板是否展开等。
    pub(crate) fn rail_active(&self, button: RailButton) -> bool {
        match button {
            RailButton::Files => {
                self.panels.sidebar.visible && self.panels.sidebar.view == SidebarView::Files
            }
            RailButton::Commit => {
                self.panels.sidebar.visible && self.panels.sidebar.view == SidebarView::Commit
            }
            RailButton::Terminal => {
                (self.terminal.primary.open
                    && self.terminal.dock_visible(terminal::Dock::Primary)
                    && !self.run.pane_open)
                    || self.editor_terminal_tab().is_some()
            }
            // 与 Forge places 一致：底栏停靠或移进编辑区成为页签都算激活，点击页签时切到它。
            RailButton::Run => self.run_pane_shown() || self.run_pane_tab_document().is_some(),
            RailButton::GitLog => self.git_panel_shown() || self.editor_log_tab().is_some(),
        }
    }

    /// 编辑器里的 Git 日志页签；优先返回当前正在看的那个。
    fn editor_log_tab(&self) -> Option<winc_editor::DocumentId> {
        let active = (self.editor.active())
            .filter(|doc| doc.log.is_some())
            .map(|doc| doc.id);
        active.or_else(|| {
            (self.editor.documents.iter())
                .find(|doc| doc.log.is_some())
                .map(|doc| doc.id)
        })
    }

    /// 把已存在于编辑区页签里的 Git 日志切到前台；不关闭日志、不动其他底部工具窗口。
    fn focus_editor_log_tab(&mut self) -> bool {
        let Some(document) = self.editor_log_tab() else {
            return false;
        };
        let Some(index) = self.editor.index_of(document) else {
            return false;
        };
        self.activate_tab(index);
        true
    }

    /// 活动栏按钮上角标：只有「提交」带改动文件数。
    pub(crate) fn rail_badge(&self, button: RailButton) -> Option<String> {
        match button {
            RailButton::Commit => self.commit_count_text(),
            _ => None,
        }
    }

    /// 活动栏按钮的提示文字。
    pub(crate) fn rail_tip(&self, button: RailButton) -> String {
        match button {
            RailButton::Files => t!("cmd-show-files").to_string(),
            RailButton::Commit => match self.commit_count_text() {
                Some(count) => t!("workspace-tip-commit-changes", count = count).to_string(),
                None => t!("workspace-sidebar-commit").to_string(),
            },
            RailButton::Terminal => t!("cmd-toggle-terminal-panel").to_string(),
            RailButton::Run => t!("cmd-run-configuration").to_string(),
            RailButton::GitLog => t!("cmd-git-show-log").to_string(),
        }
    }

    /// 点击活动栏按钮。
    pub(crate) fn press_rail_button(&mut self, button: RailButton) {
        match button {
            RailButton::Files => {
                if self.panels.sidebar.visible && self.panels.sidebar.view == SidebarView::Files {
                    self.toggle_sidebar();
                } else {
                    self.show_files();
                }
            }
            RailButton::Commit => {
                if self.panels.sidebar.visible && self.panels.sidebar.view == SidebarView::Commit {
                    self.toggle_sidebar();
                } else {
                    self.show_commit();
                }
            }
            RailButton::Terminal => {
                // 终端已移进编辑区页签：点击活动栏只切回该页签（对齐 Forge tabbed 分支）。
                if self.focus_editor_terminal_tab() {
                    return;
                }
                self.dismiss_git_panel_for_bottom();
                if self.run.pane_open {
                    // 从运行窗口切回终端：不收起面板，恢复显示普通终端标签（没有就补一个）。
                    self.run.pane_open = false;
                    self.hide_aux_tab(terminal::Dock::Primary);
                    self.ensure_open_terminal_tab();
                    self.focus_terminal_dock(terminal::Dock::Primary);
                    self.relayout();
                    self.remember_session();
                    self.request_redraw();
                } else {
                    self.toggle_terminal();
                }
            }
            RailButton::Run => {
                self.toggle_run_pane();
            }
            RailButton::GitLog => {
                // 面板里的日志已经显示着时再点活动栏按钮就收起面板（和终端/运行按钮一致）；
                // 日志在编辑区页签里时切到该页签，不关闭日志（对齐 Forge tabbed 分支）。
                if self.git.panel.docked && self.git.panel.open && !self.git.panel.docs.is_empty() {
                    self.hide_git_panel();
                } else if !self.focus_editor_log_tab() {
                    self.git_toggle_log();
                }
            }
        }
    }
}
