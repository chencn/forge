//! 设置浮层的按键处理。

use super::*;
use crate::layout::Setting;

impl App {
    /// 处理设置浮层的按键，包括搜索、文本编辑和控件导航。
    pub(super) fn on_key_settings(&mut self, event: &KeyEvent, base: &str, cmd: bool) {
        // 修改快捷键时，按键都记作新键。
        if self.settings.key_edit.is_some() {
            let location = event.location;
            if let Some(stroke) =
                self.stroke_of(&event.logical_key, base, event.physical_key, location)
            {
                self.key_edit_stroke(stroke);
            }
            return;
        }

        if self.focus == Focus::KeySearch {
            self.on_key_search_keys(event, base, cmd);
            return;
        }
        if self.focus == Focus::SettingsSearch {
            self.on_key_settings_search(event, base, cmd);
            return;
        }

        if cmd && matches!(base, "," | "w") {
            self.close_settings();
            return;
        }

        if self.focus == Focus::PluginSearch {
            match &event.logical_key {
                Key::Named(
                    key @ (NamedKey::ArrowUp
                    | NamedKey::ArrowDown
                    | NamedKey::Tab
                    | NamedKey::Enter
                    | NamedKey::Escape),
                ) => {
                    self.settings_named_key(*key);
                }
                _ if cmd && base == "f" => self.focus_settings_search(),
                _ if cmd && base == "v" => self.paste(),
                _ => self.on_key_field(event, base, cmd),
            }
            return;
        }

        if self.focus == Focus::Setting {
            match &event.logical_key {
                Key::Named(NamedKey::Enter)
                    if !cmd
                        && matches!(&self.settings.editing, Some((_, field)) if field.is_multiline()) =>
                {
                    self.edit_field(|field| field.insert("\n"));
                }
                Key::Named(NamedKey::Enter) => self.settings_commit_field(),
                Key::Named(NamedKey::Escape) => self.settings_cancel_field(),
                Key::Named(NamedKey::Tab) => {
                    self.settings_move(!self.pointer.modifiers.shift_key())
                }
                // 粘贴通过 `paste` 处理，其他文本操作交给输入框。
                _ if cmd && base == "v" => self.paste(),
                _ => self.on_key_field(event, base, cmd),
            }
            return;
        }

        // 「快捷键」页没有设置行：按键交给页内的搜索框。
        if self.settings.selected.page() == crate::layout::SettingsPage::Keys
            && !self.settings_searching()
        {
            self.set_focus(Focus::KeySearch);
            self.on_key_search_keys(event, base, cmd);
            return;
        }

        match &event.logical_key {
            Key::Named(key) if self.settings_named_key(*key) => {}
            Key::Character(text) if text == " " && !cmd && self.toggle_focused_plugin() => {}
            _ if cmd && base == "f" => self.focus_settings_search(),
            // 直接打字即开始搜索：焦点移到搜索框，这个字写进去。
            Key::Character(_) if !cmd && !self.pointer.modifiers.control_key() => {
                self.set_focus(Focus::SettingsSearch);
                self.on_key_field(event, base, cmd);
            }
            _ => {}
        }
    }

    /// 处理设置搜索框中的按键。
    fn on_key_settings_search(&mut self, event: &KeyEvent, base: &str, cmd: bool) {
        match &event.logical_key {
            Key::Named(NamedKey::ArrowDown | NamedKey::Enter | NamedKey::Tab) => {
                self.settings_enter_results();
            }
            Key::Named(NamedKey::Escape) if self.settings.search.text().is_empty() => {
                self.escape_settings();
            }
            Key::Named(NamedKey::Escape) => self.edit_field(|f| {
                f.set_text("");
                true
            }),
            _ if cmd && matches!(base, "," | "w") => self.close_settings(),
            _ if cmd && base == "v" => self.paste(),
            _ => self.on_key_field(event, base, cmd),
        }
    }

    /// 在设置控件之间移动焦点或激活当前控件。
    pub(in crate::app) fn settings_named_key(&mut self, key: NamedKey) -> bool {
        match key {
            NamedKey::Escape => self.escape_settings(),
            NamedKey::ArrowDown => self.settings_move(true),
            NamedKey::ArrowUp => self.settings_move(false),
            NamedKey::Tab => self.settings_move(!self.pointer.modifiers.shift_key()),
            NamedKey::ArrowLeft => self.settings_step(false),
            NamedKey::ArrowRight => self.settings_step(true),
            NamedKey::Enter if self.focus == Focus::PluginSearch => self.settings_move(true),
            NamedKey::Space if self.toggle_focused_plugin() => {}
            NamedKey::Enter | NamedKey::Space => self.settings_activate(),
            _ => return false,
        }
        true
    }

    fn toggle_focused_plugin(&mut self) -> bool {
        let Setting::Plugin(index) = self.settings.selected else {
            return false;
        };
        if self.settings_searching() {
            return false;
        }
        if self.plugin_has_switch(index) {
            self.settings_toggle(Setting::Plugin(index));
        }
        true
    }

    fn escape_settings(&mut self) {
        if !self.settings_searching() {
            if self.close_plugin_settings() {
                return;
            }
            if self.settings.selected.page() == crate::layout::SettingsPage::Plugins
                && !self.settings.plugin_query.text().is_empty()
            {
                self.settings.plugin_query.set_text("");
                self.set_focus(Focus::PluginSearch);
                self.plugin_search_changed();
                self.reset_blink();
                return;
            }
        }
        self.close_settings();
    }
}
