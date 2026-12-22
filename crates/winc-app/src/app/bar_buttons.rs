//! 标签栏和插件工具栏上的内置按钮。
//!
//! 内置按钮在 [`PLACED`] 中各声明一项，以执行的命令标识。内置按钮与插件按钮共用
//! 同一套命中、悬停、提示和点击（[`BarButtonId`]），绘制见 `view::bar_buttons`。
//! 状态栏和侧栏的按钮仍由各自的绘制代码处理，不在此列。

use std::borrow::Cow;

use cpui_render::{Color, Frame, Rect};
use winc_config::plugin::ButtonLocation;
use winc_i18n::t;
use winc_keymap::Action;
use winc_layout::{BAR_BUTTONS, with_key};

use super::animation::{ModuleFx, Presence};
use super::plugins::MORE_BUTTON;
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
}

impl ButtonLook {
    /// 图标为 `icon` 的普通按钮。
    fn plain(icon: DrawIcon) -> Self {
        Self {
            icon,
            color: None,
            pressed: false,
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
    PLACED.iter().find(|button| button.action == action)
}

impl App {
    /// 工具栏上是否有内置按钮显示。
    pub(in crate::app) fn toolbar_has_builtin(&self) -> bool {
        (PLACED.iter()).any(|b| b.bar == ButtonLocation::Toolbar && b.present(self))
    }

    /// 依次返回标签栏和工具栏上响应点击的内置按钮及其区域。
    fn placed_builtins(&self) -> impl Iterator<Item = (Rect, BarButtonId)> {
        (self.layout.bar_buttons.iter().zip(&PLACED))
            .filter(|(rect, button)| rect.w > 0.0 && button.present(self))
            .map(|(&rect, button)| (rect, BarButtonId::Builtin(button.action)))
    }

    /// 返回标签栏上的按钮和工具栏上的内置按钮的区域。
    pub(in crate::app) fn bar_button_rects(&self) -> impl Iterator<Item = Rect> {
        let plugins = self.plugin_button_rects(ButtonLocation::TabBar).iter();
        (self.placed_builtins().map(|(rect, _)| rect)).chain(plugins.map(|&(rect, _)| rect))
    }

    /// 返回 (`x`, `y`) 处的按钮。
    pub(in crate::app) fn bar_button_at(&self, x: f32, y: f32) -> Option<BarButtonId> {
        (self.placed_builtins())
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
        (self.placed_builtins()).find_map(|(rect, at)| (at == id).then_some(rect))
    }

    /// 按钮 `id` 是否处于按下状态，等待松开后执行。
    pub(crate) fn bar_button_pressed(&self, id: BarButtonId) -> bool {
        let press = self.pointer.deferred_press;
        press.is_some_and(|(x, y)| self.bar_button_at(x, y) == Some(id))
    }

    /// 按钮 `id` 是否在松开时才执行。打开菜单的按钮按下时执行。
    pub(in crate::app) fn bar_button_waits(id: BarButtonId) -> bool {
        !matches!(id, BarButtonId::Plugin(_, MORE_BUTTON))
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
            BarButtonId::Plugin(bar, index) => self.plugin_button_tooltip(bar, index)?.1,
            BarButtonId::Builtin(action) => with_key(&(builtin(action)?.tip)(self), Some(action)),
        };
        Some((rect, tip))
    }
}
