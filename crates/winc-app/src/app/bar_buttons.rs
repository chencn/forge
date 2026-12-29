//! 标签栏、工具栏、状态栏和文件树标题行上的按钮。
//!
//! 内置按钮在 [`PLACED`] 和 [`STATUS`] 中各声明一项，以执行的命令标识。内置按钮与插件按钮共用
//! 同一套命中、悬停、提示和点击（[`BarButtonId`]），绘制见 `view::bar_buttons`。

use std::borrow::Cow;

use cpui_render::{Color, Frame, Rect};
use winc_config::plugin::ButtonLocation;
use winc_i18n::t;
use winc_keymap::Action;
use winc_layout::{BAR_BUTTONS, with_key};

use super::animation::{ModuleFx, Presence};
use super::plugins::MORE_BUTTON;
use super::terminal::{Dock, TabMark};
use super::*;
use crate::icons;

/// 栏上的一个按钮。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BarButtonId {
    /// 内置按钮，以执行的命令标识。
    Builtin(Action),
    /// 插件按钮：所在的栏与在该栏中的序号，工具栏的「更多」按钮为 [`MORE_BUTTON`]。
    Plugin(ButtonLocation, usize),
}

/// 按中心、缩放比例、颜色和裁剪范围绘制图标的函数。
type DrawIcon = fn(&mut Frame<'_>, (f32, f32), f32, Color, Rect);

/// 内置按钮当前的外观。
pub(crate) struct ButtonLook {
    /// 绘制图标的函数。
    pub icon: DrawIcon,
    /// 图标颜色，为 `None` 时悬停用正文色，其余时候用淡色。
    pub color: Option<Color>,
    /// 是否显示按下的底色。
    pub pressed: bool,
    /// 右上角圆点表示的终端状态，没有圆点时为 `None`。
    pub mark: Option<TabMark>,
}

impl ButtonLook {
    /// 图标为 `icon` 的普通按钮。
    fn plain(icon: DrawIcon) -> Self {
        Self {
            icon,
            color: None,
            pressed: false,
            mark: None,
        }
    }

    /// 图标为 `icon` 的开关，`on` 为真时图标使用正文色。
    fn toggle(app: &App, icon: DrawIcon, on: bool) -> Self {
        Self {
            color: on.then_some(app.palette.text),
            ..Self::plain(icon)
        }
    }
}

/// 内置按钮的声明。
pub(crate) struct BuiltinButton {
    /// 按钮对应的命令，提示中显示它的快捷键。
    pub action: Action,
    /// 所在的栏。
    pub bar: ButtonLocation,
    /// 当前是否显示。
    present: fn(&App) -> bool,
    /// 出现与消失的动画，为 `None` 时立即出现和消失。
    presence: Option<fn(&ModuleFx) -> &Presence>,
    /// 当前的外观。
    pub look: fn(&App) -> ButtonLook,
    /// 悬停提示，不含快捷键。
    tip: fn(&App) -> Cow<'static, str>,
    /// 点击时执行的操作，为 `None` 时执行 `action`。
    press: Option<fn(&mut App)>,
}

/// 标签栏和工具栏上的内置按钮，同一栏中从右向左排列。下标与 `Layout::bar_buttons` 一致。
pub(crate) static PLACED: [BuiltinButton; BAR_BUTTONS] = [
    BuiltinButton {
        action: Action::ShowDebugPanel,
        bar: ButtonLocation::Toolbar,
        present: App::debugs_active_file,
        presence: None,
        look: |app| ButtonLook {
            color: Some(app.palette.git_added),
            pressed: app.debug_tab_shown(),
            ..ButtonLook::plain(icons::bug_scaled)
        },
        tip: |_| t!("debug-title").into(),
        press: Some(App::click_debug_button),
    },
    BuiltinButton {
        action: Action::OpenInBrowser,
        bar: ButtonLocation::TabBar,
        present: |app| app.browser_page().is_some(),
        presence: Some(|fx| &fx.browser),
        look: |_| ButtonLook::plain(icons::globe),
        tip: |_| t!("cmd-open-in-browser").into(),
        press: None,
    },
    BuiltinButton {
        action: Action::RunCurrentFile,
        bar: ButtonLocation::TabBar,
        present: App::may_run_active_file,
        presence: Some(|fx| &fx.run_file),
        look: |app| ButtonLook {
            color: Some(app.palette.git_added),
            ..ButtonLook::plain(icons::play_scaled)
        },
        tip: |_| t!("cmd-run-current-file").into(),
        press: None,
    },
];

/// 状态栏上的内置按钮，从右向左排列。
pub(crate) static STATUS: [BuiltinButton; 7] = [
    BuiltinButton {
        action: Action::Settings,
        bar: ButtonLocation::StatusBar,
        present: |_| true,
        presence: None,
        look: |_| ButtonLook::plain(|f, at, _, color, clip| icons::gear(f, at, color, clip)),
        tip: |_| t!("cmd-settings").into(),
        press: None,
    },
    BuiltinButton {
        action: Action::ToggleTerminalPanel,
        bar: ButtonLocation::StatusBar,
        present: App::terminal_enabled,
        presence: Some(|fx| &fx.terminal),
        look: |app| {
            let icon: DrawIcon = |f, at, _, color, clip| icons::terminal(f, at, color, clip);
            ButtonLook {
                mark: app.unseen_terminal_mark(),
                ..ButtonLook::toggle(app, icon, app.terminal.primary.open)
            }
        },
        tip: |app| (app.aux_panel_label(Dock::Primary, app.terminal.primary.open)).into(),
        press: Some(App::click_terminal_button),
    },
    BuiltinButton {
        action: Action::ToggleOtherTerminalPanel,
        bar: ButtonLocation::StatusBar,
        present: App::other_terminal_button,
        presence: Some(|fx| &fx.other_terminal),
        look: |app| {
            let icon: DrawIcon = match app.dock_right(Dock::Other) {
                true => |f, at, _, color, clip| icons::panel(f, at, true, color, clip),
                false => |f, at, _, color, clip| icons::panel(f, at, false, color, clip),
            };
            ButtonLook::toggle(app, icon, app.terminal.other.open)
        },
        tip: |app| (app.aux_panel_label(Dock::Other, app.terminal.other.open)).into(),
        press: Some(App::toggle_other_terminal_dock),
    },
    BuiltinButton {
        action: Action::GitShowLog,
        bar: ButtonLocation::StatusBar,
        present: App::git_panel_button,
        presence: Some(|fx| &fx.git_panel),
        look: |app| {
            let icon: DrawIcon = |f, at, _, color, clip| icons::history(f, at, color, clip);
            ButtonLook::toggle(app, icon, app.git_panel_shown())
        },
        tip: |app| match app.git_panel_shown() {
            true => t!("git-panel-hide").into(),
            false => t!("git-panel-show").into(),
        },
        press: Some(App::click_git_panel_button),
    },
    BuiltinButton {
        action: Action::ToggleProblems,
        bar: ButtonLocation::StatusBar,
        present: App::lsp_problems_enabled,
        presence: Some(|fx| &fx.lsp),
        look: |app| {
            let icon: DrawIcon = |f, at, _, color, clip| icons::warning(f, at, color, clip);
            ButtonLook::toggle(app, icon, app.problems_tab_shown())
        },
        tip: |_| t!("lsp-problems-title").into(),
        press: None,
    },
    BuiltinButton {
        action: Action::RemoteConnect,
        bar: ButtonLocation::StatusBar,
        present: App::remote_enabled,
        presence: Some(|fx| &fx.remote),
        look: App::remote_look,
        tip: App::remote_tip,
        press: Some(App::open_remote_status),
    },
    BuiltinButton {
        action: Action::RecentNotices,
        bar: ButtonLocation::StatusBar,
        present: |_| true,
        presence: None,
        look: App::notices_look,
        tip: |app| match app.notices.missed() {
            Some(_) => t!("workspace-tip-missed-notices").into(),
            None => t!("workspace-tip-notices").into(),
        },
        press: None,
    },
];

impl BuiltinButton {
    /// 返回宽度的显示比例和内容的不透明度，各为 0 到 1。
    pub(crate) fn reveal(&self, app: &App) -> (f32, f32) {
        let present = (self.present)(app);
        match self.presence {
            Some(presence) => {
                let presence = presence(&app.motion.module_fx);
                (presence.share(present), presence.opacity(present))
            }
            None => {
                let share = f32::from(u8::from(present));
                (share, share)
            }
        }
    }

    /// 当前是否显示并响应点击。消失的动画途中为否。
    pub(crate) fn present(&self, app: &App) -> bool {
        (self.present)(app)
    }
}

/// 返回命令 `action` 对应的内置按钮。
fn builtin(action: Action) -> Option<&'static BuiltinButton> {
    (PLACED.iter().chain(&STATUS)).find(|button| button.action == action)
}

impl App {
    /// 依次返回标签栏和工具栏上响应点击的内置按钮及其区域。
    fn placed_builtins(&self) -> impl Iterator<Item = (Rect, BarButtonId)> {
        (self.layout.bar_buttons.iter().zip(&PLACED))
            .filter(|(rect, button)| rect.w > 0.0 && button.present(self))
            .map(|(&rect, button)| (rect, BarButtonId::Builtin(button.action)))
    }

    /// 依次返回状态栏上的内置按钮及其区域，状态栏隐藏时为空。
    fn status_builtins(&self) -> impl Iterator<Item = (Rect, BarButtonId)> {
        let shown = self.status_bar_shown() && !self.vim_prompt_open();
        (self.hits.status_buttons.iter())
            .filter(move |_| shown)
            .map(|&(rect, action)| (rect, BarButtonId::Builtin(action)))
    }

    /// 返回标签栏上的按钮区域（工具栏胶囊由 `Layout::plugin_toolbar` 整块覆盖）。
    pub(in crate::app) fn bar_button_rects(&self) -> impl Iterator<Item = Rect> {
        let builtins = (self.layout.bar_buttons.iter().zip(&PLACED))
            .filter(|(rect, button)| {
                button.bar == ButtonLocation::TabBar && rect.w > 0.0 && button.present(self)
            })
            .map(|(&rect, _)| rect);
        let plugins = self.plugin_button_rects(ButtonLocation::TabBar).iter();
        builtins.chain(plugins.map(|&(rect, _)| rect))
    }

    /// 返回 (`x`, `y`) 处的按钮。
    pub(in crate::app) fn bar_button_at(&self, x: f32, y: f32) -> Option<BarButtonId> {
        (self.placed_builtins().chain(self.status_builtins()))
            .find_map(|(rect, id)| rect.contains(x, y).then_some(id))
            .or_else(|| {
                (self.plugin_button_at(x, y)).map(|(bar, index)| BarButtonId::Plugin(bar, index))
            })
    }

    /// 返回按钮 `id` 的区域，没有显示时为 `None`。
    pub(crate) fn bar_button_rect(&self, id: BarButtonId) -> Option<Rect> {
        if let BarButtonId::Plugin(bar, index) = id {
            let rects = self.plugin_button_rects(bar);
            return rects.iter().find(|(_, i)| *i == index).map(|(r, _)| *r);
        }
        (self.placed_builtins().chain(self.status_builtins()))
            .find_map(|(rect, at)| (at == id).then_some(rect))
    }

    /// 按钮 `id` 是否处于按下状态，等待松开后执行。
    pub(crate) fn bar_button_pressed(&self, id: BarButtonId) -> bool {
        let press = &self.pointer.deferred_press;
        press
            .as_ref()
            .is_some_and(|p| self.bar_button_at(p.at.0, p.at.1) == Some(id))
    }

    /// 按钮 `id` 是否在松开时才执行。打开菜单的按钮按下时执行。
    pub(in crate::app) fn bar_button_waits(id: BarButtonId) -> bool {
        !matches!(
            id,
            BarButtonId::Plugin(_, MORE_BUTTON) | BarButtonId::Builtin(Action::RemoteConnect)
        )
    }

    /// 执行按钮 `id`。
    pub(in crate::app) fn click_bar_button(&mut self, id: BarButtonId) {
        match id {
            BarButtonId::Plugin(_, MORE_BUTTON) => self.open_plugin_overflow_menu(),
            BarButtonId::Plugin(bar, index) => self.run_plugin_button(bar, index),
            BarButtonId::Builtin(action) => match builtin(action).and_then(|button| button.press) {
                Some(press) => press(self),
                None => {
                    self.run_action(action);
                }
            },
        }
    }

    /// 返回按钮 `id` 的区域和悬停提示。
    pub(crate) fn bar_button_tooltip(&self, id: BarButtonId) -> Option<(Rect, String)> {
        let rect = self.bar_button_rect(id)?;
        let tip = match id {
            BarButtonId::Plugin(bar, index) => self.plugin_button_tip(bar, index)?,
            BarButtonId::Builtin(action) => with_key(&(builtin(action)?.tip)(self), Some(action)),
        };
        Some((rect, tip))
    }

    /// 返回收起的终端中最要紧的状态，运行中的不计。
    fn unseen_terminal_mark(&self) -> Option<TabMark> {
        let t = &self.terminal;
        (0..t.group_count())
            .filter(|&at| {
                if t.editor_at(at).is_none() && t.group_dock(at) == Dock::Other {
                    !t.group_shown(at)
                } else {
                    !t.primary.open
                }
            })
            .flat_map(|at| t.group_tabs(at))
            .filter_map(|tab| tab.group_mark())
            .filter(|&mark| mark != TabMark::Busy)
            .min()
    }

    /// 返回显示或隐藏辅助栏 `dock` 的按钮的名称，`open` 为面板当前是否展开。
    pub(crate) fn aux_panel_label(&self, dock: Dock, open: bool) -> &'static str {
        match (self.dock_right(dock), open) {
            (false, true) => t!("workspace-aux-hide-bottom"),
            (false, false) => t!("workspace-aux-show-bottom"),
            (true, true) => t!("workspace-aux-hide-right"),
            (true, false) => t!("workspace-aux-show-right"),
        }
    }

    /// 返回远程按钮的外观：连接着远端目录或文件时图标使用正文色，连接断开或没有响应时使用提醒色。
    fn remote_look(&self) -> ButtonLook {
        let p = &self.palette;
        let id = BarButtonId::Builtin(Action::RemoteConnect);
        ButtonLook {
            color: self.active_remote_target().map(|target| {
                if Self::remote_troubled(&target) {
                    p.warning
                } else {
                    p.text
                }
            }),
            pressed: self.overlays.menu_button == Some(MenuButton::Bar(id)),
            ..ButtonLook::plain(|f, at, _, color, clip| icons::remote(f, at, color, clip))
        }
    }

    fn remote_troubled(target: &winc_backend::Target) -> bool {
        !winc_backend::remote::is_connected(target) || winc_backend::remote::is_stalled(target)
    }

    /// 当前窗口连接的远端目标（优先打开的远端目录，其次当前活动远端文件）。
    fn active_remote_target(&self) -> Option<winc_backend::Target> {
        self.editor
            .root()
            .and_then(winc_backend::locate)
            .or_else(|| {
                self.editor
                    .active()
                    .and_then(|doc| doc.path.as_deref())
                    .and_then(winc_backend::locate)
            })
            .map(|at| at.target)
    }

    /// 返回状态栏左侧远程主机胶囊的完整标记和异常状态（断开或无响应）。
    pub(crate) fn remote_status_badge(&self) -> Option<(String, bool)> {
        let target = self.active_remote_target()?;
        Some((target.badge(), Self::remote_troubled(&target)))
    }

    /// 返回远程按钮的提示：打开着远端目录或文件时说明所在的主机和连接状态。
    pub(crate) fn remote_tip(&self) -> Cow<'static, str> {
        let Some(host) = self.active_remote_target() else {
            return t!("workspace-start-remote").into();
        };
        let disconnected = !winc_backend::remote::is_connected(&host);
        let stalled = !disconnected && winc_backend::remote::is_stalled(&host);
        if let Some(distro) = host.distro() {
            return match (disconnected, stalled) {
                (true, _) => t!("workspace-remote-wsl-lost", distro = distro),
                (_, true) => t!("workspace-remote-wsl-stalled", distro = distro),
                _ => t!("workspace-remote-wsl-connected", distro = distro),
            }
            .into();
        }
        let Some((container, ssh_host)) = host.container() else {
            let host = host.as_str();
            return match (disconnected, stalled) {
                (true, _) => t!("workspace-remote-status-lost", host = host),
                (_, true) => t!("workspace-remote-status-stalled", host = host),
                _ => t!("workspace-remote-status-connected", host = host),
            }
            .into();
        };
        let shown = match ssh_host {
            Some(ssh_host) => format!("{container} @ {}", ssh_host.as_str()),
            None => container.to_owned(),
        };
        let shown = shown.as_str();
        match (disconnected, stalled) {
            (true, _) => t!("workspace-remote-container-lost", host = shown),
            (_, true) => t!("workspace-remote-container-stalled", host = shown),
            _ => t!("workspace-remote-container-connected", host = shown),
        }
        .into()
    }

    /// 返回提示历史按钮的外观：有错过的警告或出错时使用其中最严重一种的图标和颜色。
    fn notices_look(&self) -> ButtonLook {
        let p = &self.palette;
        let (icon, color): (DrawIcon, _) = match self.notices.missed() {
            None => (
                |f, at, _, color, clip| icons::bell(f, at, color, clip),
                None,
            ),
            Some(NoticeKind::Info) => (
                |f, at, _, color, clip| icons::info(f, at, color, clip),
                Some(p.accent),
            ),
            Some(NoticeKind::Done) => (
                |f, at, _, color, clip| icons::done(f, at, color, clip),
                Some(p.git_added),
            ),
            Some(NoticeKind::Warning) => (
                |f, at, _, color, clip| icons::warning(f, at, color, clip),
                Some(p.warning),
            ),
            Some(NoticeKind::Error) => (
                |f, at, _, color, clip| icons::error(f, at, color, clip),
                Some(p.error),
            ),
        };
        ButtonLook {
            color,
            ..ButtonLook::plain(icon)
        }
    }
}
