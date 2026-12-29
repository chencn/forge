//! 终端面板（辅助栏）标题行上各按钮和标签的悬停提示。

use cpui_render::Rect;
use winc_i18n::t;

use crate::app::App;
use crate::app::terminal::HeaderHit;
use winc_keymap::Action;
use winc_layout::with_key;

/// 返回终端面板标题行上 `hit` 处的悬停提示（按钮矩形和提示文本）；没有提示时返回 `None`。
pub(super) fn header_tip(app: &App, hit: HeaderHit) -> Option<(Rect, String)> {
    match hit {
        hit @ HeaderHit::New => {
            let rect = app.terminal_hovered_hit(hit)?;
            Some((
                rect,
                with_key(t!("terminal-new"), Some(Action::NewTerminal)),
            ))
        }
        // 标签：程序报告了状态时是那句话；拆分的横向标签提示全部窗格；竖向列表里没有时是标签名。
        hit @ HeaderHit::Tab(i) => {
            let rect = app.terminal_hovered_hit(hit)?;
            let tab = app.terminal_hovered_tab(i)?;
            let text = tab.group_status_text().or_else(|| {
                if tab.pane_count() > 1 && app.terminal_tab_list().is_none() {
                    let at = tab.pane_at();
                    let names: Vec<String> = tab
                        .split_order()
                        .iter()
                        .enumerate()
                        .map(|(k, p)| {
                            if k == at {
                                format!("● {}", p.label())
                            } else {
                                p.label().to_owned()
                            }
                        })
                        .collect();
                    Some(names.join(" | "))
                } else {
                    app.terminal_tab_list().map(|_| tab.label().to_owned())
                }
            });
            Some((rect, text?))
        }
        hit @ HeaderHit::TerminalPicker => {
            let rect = app.terminal_hovered_hit(hit)?;
            Some((rect, t!("terminal-switch").to_owned()))
        }
        hit @ HeaderHit::Pane(i, at) => {
            let rect = app.terminal_hovered_hit(hit)?;
            let tab = app.terminal_hovered_tab(i)?;
            let pane = *tab.split_order().get(at)?;
            Some((rect, pane.status_text()?))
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
        HeaderHit::Panel => Some((
            app.layout.terminal_return,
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
        hit @ HeaderHit::More => {
            let rect = app.terminal_hovered_hit(hit)?;
            Some((rect, t!("terminal-more").to_owned()))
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
                    app.aux_panel_label(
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
