//! 插件输入对话框中的键盘导航：切换焦点、勾选与确认。

use winc_config::plugin::InputType;
use winit::keyboard::{Key, NamedKey};

use super::*;
use crate::layout::{PluginInputPart, plugin_input_option_at};

impl App {
    /// 处理插件输入对话框中的导航与确认按键，已处理时返回 `true`。
    pub(in crate::app) fn plugin_input_key(&mut self, key: &Key) -> bool {
        let shift = self.pointer.modifiers.shift_key();
        match key {
            Key::Named(NamedKey::Escape) => {
                self.close_plugin_input();
                return true;
            }
            Key::Named(NamedKey::Tab) => {
                self.cycle_plugin_input_focus(shift);
                return true;
            }
            Key::Named(NamedKey::ArrowUp) if self.move_plugin_choice_focus(true) => return true,
            Key::Named(NamedKey::ArrowDown) if self.move_plugin_choice_focus(false) => return true,
            Key::Named(NamedKey::ArrowUp) if self.move_plugin_flag_focus(true) => return true,
            Key::Named(NamedKey::ArrowDown) if self.move_plugin_flag_focus(false) => return true,
            Key::Named(NamedKey::Enter) => {
                let focus = self.overlays.plugin_input.as_ref().map(|d| d.focus);
                let is_row_button = match focus {
                    Some(PluginInputPart::Field(index)) => self
                        .overlays
                        .plugin_input
                        .as_ref()
                        .and_then(|d| d.fields.get(index))
                        .is_some_and(|f| matches!(f.kind, PluginFieldKind::Button { .. })),
                    _ => false,
                };
                match focus {
                    Some(PluginInputPart::Cancel) => self.close_plugin_input(),
                    Some(PluginInputPart::Browse(index)) => self.browse_plugin_input(index),
                    Some(PluginInputPart::Field(index)) if is_row_button => {
                        self.trigger_plugin_dialog_row_button(index);
                    }
                    Some(PluginInputPart::FooterButton(index)) => {
                        self.trigger_plugin_dialog_footer(index);
                    }
                    _ => self.submit_plugin_input(),
                }
                return true;
            }
            _ => {}
        }

        let focus = self.overlays.plugin_input.as_ref().map(|d| d.focus);
        let in_text = match focus {
            Some(PluginInputPart::Field(index)) => self
                .overlays
                .plugin_input
                .as_ref()
                .and_then(|d| d.fields.get(index))
                .is_some_and(PluginInputField::is_text_input),
            _ => false,
        };
        if in_text {
            return false;
        }

        if matches!(key, Key::Named(NamedKey::Space)) {
            match focus {
                Some(PluginInputPart::Field(index)) => {
                    let action = self
                        .overlays
                        .plugin_input
                        .as_ref()
                        .and_then(|d| d.fields.get(index))
                        .map(|f| {
                            (
                                matches!(f.kind, PluginFieldKind::Button { .. }),
                                f.spec.kind,
                            )
                        });
                    match action {
                        Some((true, _)) => self.trigger_plugin_dialog_row_button(index),
                        Some((false, InputType::Boolean)) => self.toggle_plugin_input_bool(index),
                        Some((false, InputType::Flags)) => self.toggle_plugin_flag(index, None),
                        Some((false, InputType::Choice)) => {
                            self.open_plugin_input_choice_menu(index)
                        }
                        _ => {}
                    }
                }
                Some(PluginInputPart::Browse(index)) => self.browse_plugin_input(index),
                Some(PluginInputPart::Remember) => {
                    if let Some(dialog) = self.overlays.plugin_input.as_mut() {
                        dialog.toggle_remember();
                        self.request_redraw();
                    }
                }
                Some(PluginInputPart::Cancel) => self.close_plugin_input(),
                Some(PluginInputPart::Confirm) => self.submit_plugin_input(),
                Some(PluginInputPart::FooterButton(index)) => {
                    self.trigger_plugin_dialog_footer(index);
                }
                _ => {}
            }
            return true;
        }
        false
    }

    /// 选择插件时焦点在某一行上：移到上一个或下一个可以勾选的行，已处理时返回 `true`。
    fn move_plugin_choice_focus(&mut self, up: bool) -> bool {
        let Some(dialog) = self.overlays.plugin_input.as_mut() else {
            return false;
        };
        let (PluginInputMode::Choose(_), PluginInputPart::Field(index)) =
            (&dialog.mode, dialog.focus)
        else {
            return false;
        };
        let fields = &dialog.fields;
        let enabled = |i: &usize| fields.get(*i).is_some_and(|f| !f.disabled && !f.hidden);
        let next = match up {
            true => (0..index).rev().find(enabled),
            false => (index + 1..fields.len()).find(enabled),
        };
        if let Some(next) = next {
            dialog.set_focus(PluginInputPart::Field(next));
            self.ensure_plugin_input_focus_visible();
            self.request_redraw();
        }
        true
    }

    /// 焦点在多选字段上时把键盘焦点移到上一个或下一个选项，已处理时返回 `true`。
    fn move_plugin_flag_focus(&mut self, up: bool) -> bool {
        let Some(dialog) = self.overlays.plugin_input.as_mut() else {
            return false;
        };
        let PluginInputPart::Field(index) = dialog.focus else {
            return false;
        };
        let Some(field) = (dialog.fields.get_mut(index)).filter(|field| {
            field.spec.kind == InputType::Flags
                && !matches!(field.kind, PluginFieldKind::Button { .. })
        }) else {
            return false;
        };
        let last = field.spec.options.len().saturating_sub(1);
        field.option = match up {
            true => field.option.saturating_sub(1),
            false => (field.option + 1).min(last),
        };
        self.request_redraw();
        true
    }

    /// 勾选或取消多选字段中的一项。`y` 为点击位置的纵坐标，为 `None` 时取键盘焦点所在的选项。
    pub(super) fn toggle_plugin_flag(&mut self, index: usize, y: Option<f32>) {
        let clicked =
            y.and_then(|y| Some((self.plugin_input_layout().rows.get(index)?.control, y)));
        let Some(dialog) = self.overlays.plugin_input.as_mut() else {
            return;
        };
        let base_dir = dialog.base_dir.clone();
        if let Some(field) = dialog.fields.get_mut(index) {
            if let Some((control, y)) = clicked {
                field.option = plugin_input_option_at(control, y, field.spec.options.len());
            }
            field.toggle_option(field.option);
            field.show_error = true;
            validate_field(field, base_dir.as_deref());
        }
        dialog.refresh_rows();
        self.request_redraw();
    }

    pub(super) fn toggle_plugin_input_bool(&mut self, index: usize) {
        let Some(dialog) = self.overlays.plugin_input.as_mut() else {
            return;
        };
        let base_dir = dialog.base_dir.clone();
        if let Some(field) = dialog.fields.get_mut(index) {
            field.checked = !field.checked;
            field.show_error = true;
            validate_field(field, base_dir.as_deref());
        }
        dialog.refresh_rows();
        self.request_redraw();
    }

    fn cycle_plugin_input_focus(&mut self, backwards: bool) {
        let Some(dialog) = self.overlays.plugin_input.as_ref() else {
            return;
        };
        let order = dialog.focus_order();
        if order.is_empty() {
            return;
        }
        let next = match order.iter().position(|&part| part == dialog.focus) {
            Some(pos) if backwards => order[(pos + order.len() - 1) % order.len()],
            Some(pos) => order[(pos + 1) % order.len()],
            None => order[0],
        };
        if let Some(dialog) = self.overlays.plugin_input.as_mut() {
            dialog.set_focus(next);
        }
        self.ensure_plugin_input_focus_visible();
        self.ime.field_preedit.clear();
        self.reset_blink();
        self.request_redraw();
    }

    fn ensure_plugin_input_focus_visible(&mut self) {
        let focus = self.overlays.plugin_input.as_ref().map(|d| d.focus);
        let index = match focus {
            Some(PluginInputPart::Field(i) | PluginInputPart::Browse(i)) => i,
            _ => return,
        };
        let layout = self.plugin_input_layout();
        let Some(row) = layout.rows.get(index) else {
            return;
        };
        let Some(dialog) = self.overlays.plugin_input.as_mut() else {
            return;
        };
        if row.bounds.y < layout.viewport.y {
            dialog.scroll = (dialog.scroll - (layout.viewport.y - row.bounds.y)).max(0.0);
        } else if row.bounds.bottom() > layout.viewport.bottom() {
            dialog.scroll = (dialog.scroll + (row.bounds.bottom() - layout.viewport.bottom()))
                .min(layout.max_scroll);
        }
    }
}
