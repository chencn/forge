//! 提示框：确认操作、选择怎么处理（保存修改、在哪里打开目录……）。
//!
//! 调用方用 [`App::show_alert`]、[`App::show_confirm`] 给出文字和按钮，以及选中按钮以后要
//! 处理的事件。macOS 上弹出系统的提示框（sheet），选中后把事件送回事件循环；其他平台在窗口
//! 里画一张卡片，由应用自己处理点击和按键，选中后直接处理事件。打开期间是
//! 模态的：悬停、点击、按键只给提示框。

use winc_i18n::t;
use winit::keyboard::{Key, NamedKey};

use super::*;

/// 按钮的快捷键（↩ 以外的）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AlertKey {
    /// Esc：「取消」。
    Escape,
    /// ⌘ 加此字母（其他平台是 Ctrl），例如「不保存」的 ⌘D。
    Command(char),
}

/// 提示框上的一个按钮。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AlertButton {
    /// 按钮上的文字。
    pub title: String,
    /// 快捷键；`None` 时第一个按钮按 ↩ 触发（默认按钮），其余没有快捷键。
    pub key: Option<AlertKey>,
    /// Windows 上的 Alt 字母助记键，可以和默认的 ↩ 或 `key` 共存。
    pub mnemonic: Option<char>,
    /// 是否为危险操作：文字用错误色（macOS 11 起系统画成红字）。
    pub destructive: bool,
}

impl AlertButton {
    /// 普通按钮。
    pub(crate) fn new(title: &str) -> AlertButton {
        AlertButton {
            title: title.to_owned(),
            key: None,
            mnemonic: None,
            destructive: false,
        }
    }

    /// 「取消」按钮，按 Esc 触发。
    pub(crate) fn cancel(title: &str) -> AlertButton {
        AlertButton {
            key: Some(AlertKey::Escape),
            ..AlertButton::new(title)
        }
    }

    /// Windows 上给按钮加 Alt 助记键 `key`，按系统对话框的习惯写在名称后；其他系统不变。
    pub(crate) fn mnemonic(mut self, key: char) -> AlertButton {
        if cfg!(windows) {
            let letter = key.to_ascii_uppercase().to_string();
            self.title = t!(
                "common-button-mnemonic",
                title = self.title.as_str(),
                key = letter.as_str()
            );
            self.mnemonic = Some(key);
        }
        self
    }

    /// 危险操作的按钮。
    pub(crate) fn destructive(title: &str) -> AlertButton {
        AlertButton {
            destructive: true,
            ..AlertButton::new(title)
        }
    }
}

/// 选中按钮以后要处理的事件：参数是按钮的序号和「不再询问」勾选框是否勾上，返回 `None` 时
/// 不做任何事。
type AlertDone = Box<dyn Fn(usize, bool) -> Option<UserEvent>>;

/// 窗口里画出来的提示框（没有系统提示框时）。
pub(crate) struct InAppAlert {
    /// 粗体的主句。
    pub message: String,
    /// 下方的说明，可以为空。
    pub detail: String,
    /// 按钮，顺序同 [`App::show_alert`] 的参数：第一个在最右边。
    pub buttons: Vec<AlertButton>,
    /// 勾选框的文字（例如「不再询问」）；没有勾选框时为 `None`。
    pub suppression: Option<String>,
    /// 勾选框是否勾上。
    pub checked: bool,
    /// 为真时勾选框勾上后才允许点击或按 ↩ 触发第一个按钮。
    pub require_checked: bool,
    /// 鼠标停在的部分。
    pub hover: Option<AlertPart>,
    /// 键盘焦点所在的部分：Tab、方向键移动，↩ 和空格触发。
    pub focus: AlertPart,
    /// 当前是否由键盘导航触发焦点；仅在键盘导航时绘制焦点环，避免鼠标打开时出现突兀外框。
    pub keyboard: bool,
    /// 正文区域的纵向滚动偏移（逻辑像素）。
    pub scroll: f32,
    /// 鼠标在其上按下、松开时才触发的按钮。
    pub(in crate::app) armed: Option<usize>,
    /// 绘制时记下的几何。
    pub parts: AlertParts,
    done: AlertDone,
}

impl std::fmt::Debug for InAppAlert {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InAppAlert")
            .field("message", &self.message)
            .field("buttons", &self.buttons)
            .finish_non_exhaustive()
    }
}

/// 提示框上能点的部分。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AlertPart {
    /// 第几个按钮（序号同 `buttons`）。
    Button(usize),
    /// 勾选框（连同它的文字）。
    Checkbox,
}

/// 提示框绘制时记下的几何。
#[derive(Debug, Clone, Default)]
pub(crate) struct AlertParts {
    /// 各按钮，序号同 `buttons`。
    pub buttons: Vec<Rect>,
    /// 勾选框连同文字；没有勾选框时为 `None`。
    pub checkbox: Option<Rect>,
    /// 可滚动正文视口。
    pub body: Rect,
    /// 正文最大纵向滚动偏移（逻辑像素）；内容未溢出时为 0。
    pub max_scroll: f32,
}

impl InAppAlert {
    /// 第 `index` 个按钮当前是否可用。
    pub(crate) fn button_enabled(&self, index: usize) -> bool {
        index < self.buttons.len() && !(self.require_checked && index == 0 && !self.checked)
    }

    /// 点 `(x, y)` 落在哪个部分上。
    fn part_at(&self, x: f32, y: f32) -> Option<AlertPart> {
        if let Some(i) = self.parts.buttons.iter().position(|r| r.contains(x, y)) {
            return Some(AlertPart::Button(i));
        }
        self.parts
            .checkbox
            .filter(|r| r.contains(x, y))
            .map(|_| AlertPart::Checkbox)
    }

    /// 焦点向后（`step` 为 1）或向前（-1）移到下一个可用的部分，按画面从左到右的顺序循环：
    /// 勾选框，然后是按钮（最后一个在最左边）。
    fn move_focus(&mut self, step: isize) {
        let checkbox = self.suppression.is_some().then_some(AlertPart::Checkbox);
        let buttons = (0..self.buttons.len())
            .rev()
            .filter(|&i| self.button_enabled(i))
            .map(AlertPart::Button);
        let order: Vec<AlertPart> = checkbox.into_iter().chain(buttons).collect();
        let len = order.len() as isize;
        if let Some(at) = order.iter().position(|&part| part == self.focus) {
            self.focus = order[(at as isize + step).rem_euclid(len) as usize];
        } else if let Some(&first) = order.first() {
            self.focus = first;
        }
    }

    /// 返回按键 `key` 对应的按钮。`command` 是 ⌘（其他平台是 Ctrl），`mnemonic` 表示允许触发助记键。
    fn button_for(&self, key: &Key, command: bool, mnemonic: bool) -> Option<usize> {
        match key {
            Key::Named(NamedKey::Enter | NamedKey::Space)
                if let AlertPart::Button(i) = self.focus =>
            {
                Some(i)
            }
            Key::Named(NamedKey::Enter) => {
                self.buttons.first().filter(|b| b.key.is_none()).map(|_| 0)
            }
            Key::Named(NamedKey::Escape) => self
                .buttons
                .iter()
                .position(|b| b.key == Some(AlertKey::Escape)),
            Key::Character(c) if mnemonic => {
                let c = c.chars().next()?.to_ascii_lowercase();
                self.buttons.iter().position(|b| b.mnemonic == Some(c))
            }
            Key::Character(c) if command => {
                let c = c.chars().next()?.to_ascii_lowercase();
                self.buttons
                    .iter()
                    .position(|b| b.key == Some(AlertKey::Command(c)))
            }
            _ => None,
        }
    }
}

impl App {
    /// 展示表单错误。提示框不滚动，长输出只预览开头，复制保留收到的原文和换行。
    pub(in crate::app) fn show_error_details<'a>(
        &mut self,
        title: &str,
        error: &str,
        lines: impl Iterator<Item = &'a str>,
    ) {
        // 按最小窗口也能容纳的行数预留按钮位置，长路径折行后仍能关闭提示框。
        let font = cpui_render::Font::ui(self.fonts.ui_small);
        let width = (self.layout.window.w - 2.0 * winc_theme::SETTINGS_MARGIN)
            .min(winc_theme::DIALOG_W)
            - 2.0 * winc_theme::SETTINGS_PAD;
        let mut rows: Vec<_> = lines
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .flat_map(|line| {
                winc_layout::wrap_text(line, width, |s| self.frame.fonts.measure(font, s))
            })
            .take(9)
            .collect();
        if let Some(last) = rows.get_mut(8) {
            *last = "…";
        }
        let detail = rows.join("\n");
        let buttons = vec![
            AlertButton::cancel(t!("common-close")),
            AlertButton {
                key: Some(AlertKey::Command('c')),
                ..AlertButton::new(t!("common-dialog-copy-error"))
            },
        ];
        let error = error.to_owned();
        self.show_alert(title, &detail, buttons, None, move |i, _| {
            (i == 1).then(|| UserEvent::CopyError(error.clone()))
        });
    }

    /// 弹出提示框，返回是否弹出；已经有一个提示框或面板时不弹出，并提示用户先关掉它。
    ///
    /// `message` 是粗体的主句，`detail` 是下方的说明（空串不显示）。`buttons` 的第一个是默认
    /// 按钮，排在最右边，其余向左排。`suppression` 是勾选框的文字和一开始是否勾上；选中按钮后
    /// 以按钮的序号和勾选框状态调用 `done`。
    pub(in crate::app) fn show_alert(
        &mut self,
        message: &str,
        detail: &str,
        buttons: Vec<AlertButton>,
        suppression: Option<(&str, bool)>,
        done: impl Fn(usize, bool) -> Option<UserEvent> + 'static,
    ) -> bool {
        let shown = self.present_alert(message, detail, buttons, suppression, done);
        self.dialog_shown(shown)
    }

    /// 同 [`App::show_alert`]，没有弹出时不提示：调用方自己处理（下次再问、说明另外的原因）。
    pub(in crate::app) fn present_alert(
        &mut self,
        message: &str,
        detail: &str,
        buttons: Vec<AlertButton>,
        suppression: Option<(&str, bool)>,
        done: impl Fn(usize, bool) -> Option<UserEvent> + 'static,
    ) -> bool {
        #[cfg(target_os = "macos")]
        if let (Some(window), Some(proxy)) = (self.window.handle.clone(), self.link.proxy.clone()) {
            use crate::macos::{MOD_COMMAND, alert};
            let keys: Vec<Option<String>> = buttons
                .iter()
                .map(|b| match b.key {
                    Some(AlertKey::Escape) => Some("\u{1b}".to_owned()),
                    Some(AlertKey::Command(c)) => Some(c.to_string()),
                    None => None,
                })
                .collect();
            let native: Vec<crate::macos::AlertButton<'_>> = buttons
                .iter()
                .zip(&keys)
                .map(|(b, key)| crate::macos::AlertButton {
                    title: &b.title,
                    key: key.as_deref().map(|k| {
                        let modifiers = if b.key == Some(AlertKey::Escape) {
                            0
                        } else {
                            MOD_COMMAND
                        };
                        (k, modifiers)
                    }),
                    destructive: b.destructive,
                })
                .collect();
            return alert(
                &window,
                message,
                detail,
                &native,
                suppression,
                move |i, c| {
                    if let Some(event) = done(i, c) {
                        let _ = proxy.send_event(event);
                    }
                },
            );
        }

        self.present_in_app_alert(message, detail, buttons, suppression, false, done)
    }

    /// 在所有平台上均使用应用内提示框，可要求先勾选勾选框才启用第一个按钮。
    pub(in crate::app) fn show_in_app_alert(
        &mut self,
        message: &str,
        detail: &str,
        buttons: Vec<AlertButton>,
        suppression: Option<(&str, bool)>,
        require_checked: bool,
        done: impl Fn(usize, bool) -> Option<UserEvent> + 'static,
    ) -> bool {
        let shown =
            self.present_in_app_alert(message, detail, buttons, suppression, require_checked, done);
        self.dialog_shown(shown)
    }

    /// 直接打开应用内提示框而不调用系统提示框。
    fn present_in_app_alert(
        &mut self,
        message: &str,
        detail: &str,
        buttons: Vec<AlertButton>,
        suppression: Option<(&str, bool)>,
        require_checked: bool,
        done: impl Fn(usize, bool) -> Option<UserEvent> + 'static,
    ) -> bool {
        if self.overlays.alert.is_some() {
            return false;
        }
        self.overlays.alert = Some(InAppAlert {
            message: message.to_owned(),
            detail: detail.to_owned(),
            buttons,
            suppression: suppression.map(|(text, _)| text.to_owned()),
            checked: suppression.is_some_and(|(_, checked)| checked),
            require_checked,
            hover: None,
            // 勾选后才能触发默认按钮时，焦点先落在勾选框上。
            focus: match require_checked && suppression.is_some() {
                true => AlertPart::Checkbox,
                false => AlertPart::Button(0),
            },
            keyboard: false,
            scroll: 0.0,
            armed: None,
            parts: AlertParts::default(),
            done: Box::new(done),
        });
        self.update_ime_area();
        self.set_hover(Hover::None);
        self.update_cursor_icon();
        self.request_redraw();
        true
    }

    /// 弹出确认危险操作的提示框。
    ///
    /// `action` 是红字的确认按钮（默认按钮），另一个是「取消」（Esc）；选择后以「是否确认」
    /// 调用 `done`。返回值同 [`App::show_alert`]。
    pub(in crate::app) fn show_confirm(
        &mut self,
        message: &str,
        detail: &str,
        action: &str,
        done: impl Fn(bool) -> Option<UserEvent> + 'static,
    ) -> bool {
        let buttons = vec![
            AlertButton::destructive(action),
            AlertButton::cancel(t!("common-cancel")),
        ];
        self.show_alert(message, detail, buttons, None, move |i, _| done(i == 0))
    }

    /// 选中第 `index` 个按钮：关掉提示框，处理它的事件。
    fn press_alert(&mut self, index: usize) {
        let Some(alert) = self
            .overlays
            .alert
            .take_if(|alert| alert.button_enabled(index))
        else {
            return;
        };
        // 提示框打开期间指针一律是箭头：关掉后按鼠标下方的部件恢复，鼠标不动也一样。
        self.refresh_pointer_hover();
        self.update_cursor_icon();
        self.request_redraw();
        let event = (alert.done)(index, alert.checked);
        drop(alert);
        if let Some(event) = event {
            self.handle_event(event);
        }
        self.resume_page_close();
        self.update_ime_area();
    }

    /// 鼠标滚轮滚动窗口内提示框的正文区域。
    pub(in crate::app) fn alert_wheel(&mut self, dy: f32) {
        let Some(alert) = &mut self.overlays.alert else {
            return;
        };
        if alert.parts.max_scroll <= 0.0 {
            return;
        }
        let next = (alert.scroll - dy).clamp(0.0, alert.parts.max_scroll);
        if (next - alert.scroll).abs() > f32::EPSILON {
            alert.scroll = next;
            self.request_redraw();
        }
    }

    /// 鼠标移到 `(x, y)`：窗口内的提示框打开时返回 `true`，并只更新提示框的悬停状态。
    pub(in crate::app) fn alert_mouse_move(&mut self, x: f32, y: f32) -> bool {
        let Some(alert) = &mut self.overlays.alert else {
            return false;
        };
        let part = alert.part_at(x, y);
        if part != alert.hover {
            alert.hover = part;
            self.request_redraw();
        }
        true
    }

    /// 鼠标按下：窗口内的提示框打开时返回 `true`。
    ///
    /// 点在按钮上先记下它，松开时仍在它上面才选中（见 [`App::alert_mouse_up`]），点在勾选框上
    /// 切换，点在空白处不做什么（提示框要用按钮关掉）。
    pub(in crate::app) fn alert_mouse_down(&mut self) -> bool {
        let (x, y) = self.pointer.mouse;
        let Some(alert) = &mut self.overlays.alert else {
            return false;
        };
        alert.armed = None;
        alert.keyboard = false;
        match alert.part_at(x, y) {
            Some(AlertPart::Button(i)) if alert.button_enabled(i) => {
                alert.armed = Some(i);
                alert.focus = AlertPart::Button(i);
                self.request_redraw();
            }
            Some(AlertPart::Button(_)) => {}
            Some(AlertPart::Checkbox) => {
                alert.checked = !alert.checked;
                alert.focus = AlertPart::Checkbox;
                self.request_redraw();
            }
            None => {}
        }
        true
    }

    /// 鼠标松开：松开时仍在按下时的按钮上才选中它。按下时没有记下按钮时返回 `false`。
    pub(in crate::app) fn alert_mouse_up(&mut self) -> bool {
        let (x, y) = self.pointer.mouse;
        let Some(alert) = &mut self.overlays.alert else {
            return false;
        };
        let Some(armed) = alert.armed.take() else {
            return false;
        };
        if alert.part_at(x, y) == Some(AlertPart::Button(armed)) {
            self.press_alert(armed);
        }
        true
    }

    /// 按键：窗口内的提示框打开时返回 `true`，其他快捷键都不处理。
    ///
    /// Tab、Shift+Tab 和左右方向键移动焦点。↩ 选中焦点所在的按钮，焦点不在按钮上时选中默认
    /// 按钮，空格选中焦点所在的按钮或切换焦点所在的勾选框，Esc 选中「取消」，⌘ 加字母（其他
    /// 平台是 Ctrl）选中绑了该字母的按钮，Windows 上单按字母或 Alt 加字母选中有对应助记键的按钮。
    pub(in crate::app) fn alert_key(&mut self, key: &Key, command: bool) -> bool {
        let Some(alert) = &mut self.overlays.alert else {
            return false;
        };
        let mods = self.pointer.modifiers;
        let mnemonic = cfg!(windows) && !mods.control_key() && !mods.super_key();
        let step = match key {
            Key::Named(NamedKey::Tab) if mods.shift_key() => Some(-1),
            Key::Named(NamedKey::Tab | NamedKey::ArrowRight) => Some(1),
            Key::Named(NamedKey::ArrowLeft) => Some(-1),
            _ => None,
        };
        if let Some(step) = step {
            alert.keyboard = true;
            alert.move_focus(step);
            self.request_redraw();
        } else if alert.parts.max_scroll > 0.0
            && let Some(next) = match key {
                Key::Named(NamedKey::ArrowUp) => Some(alert.scroll - 36.0),
                Key::Named(NamedKey::ArrowDown) => Some(alert.scroll + 36.0),
                Key::Named(NamedKey::PageUp) => {
                    Some(alert.scroll - (alert.parts.body.h - 20.0).max(36.0))
                }
                Key::Named(NamedKey::PageDown) => {
                    Some(alert.scroll + (alert.parts.body.h - 20.0).max(36.0))
                }
                Key::Named(NamedKey::Home) => Some(0.0),
                Key::Named(NamedKey::End) => Some(alert.parts.max_scroll),
                _ => None,
            }
        {
            let next = next.clamp(0.0, alert.parts.max_scroll);
            if (next - alert.scroll).abs() > f32::EPSILON {
                alert.scroll = next;
                self.request_redraw();
            }
        } else if let Some(i) = alert.button_for(key, command, mnemonic) {
            self.press_alert(i);
        } else if *key == Key::Named(NamedKey::Space) && alert.focus == AlertPart::Checkbox {
            alert.keyboard = true;
            alert.checked = !alert.checked;
            self.request_redraw();
        }
        true
    }
}

/// 助记键在允许触发时按字母（大小写均可）选中对应按钮，被禁用时不触发。
#[cfg(test)]
#[test]
fn mnemonic_letter_presses_its_button_when_allowed() {
    let mut app = App::for_test(winc_editor::Editor::default(), Default::default());
    let save = AlertButton {
        mnemonic: Some('s'),
        ..AlertButton::new("Save")
    };
    let discard = AlertButton {
        mnemonic: Some('n'),
        ..AlertButton::new("Don't Save")
    };
    app.show_alert("Save?", "", vec![save, discard], None, |_, _| None);
    let alert = app.overlays.alert.as_ref().unwrap();
    assert_eq!(
        alert.button_for(&Key::Character("s".into()), false, true),
        Some(0)
    );
    assert_eq!(
        alert.button_for(&Key::Character("N".into()), false, true),
        Some(1)
    );
    assert_eq!(
        alert.button_for(&Key::Character("N".into()), false, false),
        None
    );
}
