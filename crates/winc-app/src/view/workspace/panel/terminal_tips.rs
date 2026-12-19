//! 终端面板（辅助栏）标题行上各按钮和标签的悬停提示。

use cpui_render::Rect;
use winc_i18n::t;

use crate::app::App;
use crate::app::terminal::HeaderHit;
use crate::keymap::Action;
use crate::layout::with_key;

/// 返回终端面板标题行上 `hit` 处的悬停提示（按钮矩形和提示文本）；没有提示时返回 `None`。
pub(super) fn header_tip(app: &App, hit: HeaderHit) -> Option<(Rect, String)> {
    match hit {
        hit @ HeaderHit::New => {
            let rect = app.terminal_hovered_hit(hit)?;
            Some((rect, t!("terminal-new").to_owned()))
        }
        // 标签：程序报告了状态时是那句话，竖向列表里没有时是标签名（可能被截短）。
        hit @ HeaderHit::Tab(i) => {
            let rect = app.terminal_hovered_hit(hit)?;
            let tab = app.terminal_hovered_tab(i)?;
            let text = tab.group_status_text();
            let text = text.or_else(|| app.terminal_tab_list().map(|_| tab.label().to_owned()));
            Some((rect, text?))
        }
        hit @ HeaderHit::Pane(i, at) => {
            let rect = app.terminal_hovered_hit(hit)?;
            let tab = app.terminal_hovered_tab(i)?;
            let pane = *tab.split_order().get(at)?;
            Some((rect, pane.status_text()?))
        }
        hit @ HeaderHit::ShellMenu => {
            let rect = app.terminal_hovered_hit(hit)?;
            Some((rect, t!("terminal-shell-select").to_owned()))
        }
        hit @ HeaderHit::Find(part) => {
            use crate::app::terminal::FindPart;
            let label = match part {
                FindPart::Bar => return None,
                FindPart::Previous => t!("cmd-find-previous"),
                FindPart::Next => t!("cmd-find-next"),
                FindPart::Close => t!("workspace-find-close"),
                FindPart::Case => t!("workspace-find-match-case"),
                FindPart::Word => t!("workspace-find-whole-word"),
                FindPart::Regex => t!("workspace-find-use-regex"),
            };
            let rect = app.terminal_hovered_hit(hit)?;
            Some((rect, label.to_owned()))
        }
        hit @ HeaderHit::Editor => {
            let rect = app.terminal_hovered_hit(hit)?;
            Some((
                rect,
                with_key(
                    t!("terminal-move-to-editor"),
                    Some(Action::MoveTerminalToEditor),
                ),
            ))
        }
        HeaderHit::Panel => Some((
            app.terminal_hovered_hit(HeaderHit::Panel)
                .unwrap_or(app.layout.terminal_return),
            with_key(
                t!("terminal-move-to-panel"),
                Some(Action::MoveTerminalToPanel),
            ),
        )),
        hit @ HeaderHit::Maximize => {
            let rect = app.terminal_hovered_hit(hit)?;
            let label = if app
                .terminal
                .dock(app.terminal.group_dock(app.terminal_group_under_pointer()?))
                .maximized
            {
                t!("terminal-restore-panel")
            } else {
                t!("terminal-maximize-panel")
            };
            Some((rect, with_key(label, Some(Action::MaximizeTerminal))))
        }
        hit @ HeaderHit::Split => {
            let rect = app.terminal_hovered_hit(hit)?;
            let label = t!("cmd-split-terminal");
            Some((rect, with_key(label, Some(Action::SplitTerminal))))
        }
        hit @ HeaderHit::FindOpen => {
            let rect = app.terminal_hovered_hit(hit)?;
            Some((
                rect,
                with_key(
                    t!("terminal-find-placeholder"),
                    Some(Action::FindInTerminal),
                ),
            ))
        }
        hit @ HeaderHit::Position => {
            let rect = app.terminal_hovered_hit(hit)?;
            let group = app.terminal_group_under_pointer()?;
            // 显示辅助标签时按钮移动的是辅助标签。
            let dock = app.terminal.group_dock(group);
            let shown = app
                .shown_aux_tab_in(dock)
                .filter(|_| app.aux_tab_group(group));
            let label = if let Some(tab) = shown {
                if app.aux_tab_right(tab) {
                    t!("workspace-aux-move-bottom")
                } else {
                    t!("workspace-aux-move-right")
                }
            } else if app.dock_right(app.terminal.group_dock(group)) {
                t!("terminal-dock-bottom")
            } else {
                t!("terminal-dock-right")
            };
            Some((rect, label.to_owned()))
        }
        hit @ HeaderHit::OutlineFold => {
            let rect = app.terminal_hovered_hit(hit)?;
            let label = if app.outline_any_expanded() {
                t!("workspace-outline-tool-collapse-all")
            } else {
                t!("workspace-outline-tool-expand-all")
            };
            Some((rect, label.to_owned()))
        }
        hit @ HeaderHit::AuxClose(crate::app::AuxTab::Outline) => {
            let rect = app.terminal_hovered_hit(hit)?;
            Some((rect, t!("workspace-outline-move-sidebar").to_owned()))
        }
        hit @ HeaderHit::SearchDialog => {
            let rect = app.terminal_hovered_hit(hit)?;
            let name = t!("workspace-search-tool-open-dialog");
            Some((rect, with_key(name, Some(Action::OpenSearchDialog))))
        }
        hit @ HeaderHit::Hide => {
            let rect = app.terminal_hovered_hit(hit)?;
            Some((
                rect,
                with_key(
                    aux_panel_label(
                        app,
                        app.terminal.group_dock(app.terminal_group_under_pointer()?),
                        true,
                    ),
                    (app.terminal.group_dock(app.terminal_group_under_pointer()?)
                        == crate::app::terminal::Dock::Primary)
                        .then_some(Action::ToggleTerminalPanel),
                ),
            ))
        }
        hit @ HeaderHit::Run(button) => {
            use crate::app::terminal::run::RunButton;
            let rect = app.terminal_hovered_hit(hit)?;
            let label = match button {
                RunButton::Menu => t!("terminal-run-select").to_owned(),
                RunButton::Start if app.run.list.is_empty() => t!("terminal-run-add").to_owned(),
                RunButton::Start if app.run_config_running() => {
                    with_key(t!("terminal-run-again"), Some(Action::RunConfiguration))
                }
                RunButton::Start => {
                    with_key(t!("cmd-run-configuration"), Some(Action::RunConfiguration))
                }
                RunButton::Stop => with_key(
                    t!("cmd-stop-configuration"),
                    Some(Action::StopConfiguration),
                ),
            };
            Some((rect, label))
        }
        _ => None,
    }
}

/// 显示或隐藏辅助栏 `dock` 的按钮的名称：按它在编辑区下方还是右侧说「隐藏下方辅助栏」等，
/// `open` 为面板现在是否展开（展开时说隐藏）。
pub(super) fn aux_panel_label(
    app: &App,
    dock: crate::app::terminal::Dock,
    open: bool,
) -> &'static str {
    match (app.dock_right(dock), open) {
        (false, true) => t!("workspace-aux-hide-bottom"),
        (false, false) => t!("workspace-aux-show-bottom"),
        (true, true) => t!("workspace-aux-hide-right"),
        (true, false) => t!("workspace-aux-show-right"),
    }
}
