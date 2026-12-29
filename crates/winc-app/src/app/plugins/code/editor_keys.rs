//! 发给获准读取按键的进程的 `winc/editorKey`。
//!
//! 没有获准插件的进程时，按键路径只检查 [`CodeProcesses`] 中缓存的一个布尔值。

use winit::keyboard::{Key, ModifiersState, PhysicalKey};

use super::editor::text_document;
use super::*;
use crate::app::input::keyboard::is_modifier;

/// 插件 `plugin` 是否获准读取按键。
fn granted(active: &Contributions, plugin: &str) -> bool {
    (active.code.get(plugin)).is_some_and(|code| code.grants.contains(&Permission::Keys))
}

/// 逻辑键的名称：键入的文字，或 winit 中具名键的名称。
pub(super) fn key_name(key: &Key) -> String {
    match key {
        Key::Character(text) => text.to_string(),
        Key::Named(named) => format!("{named:?}"),
        Key::Dead(_) => "Dead".to_owned(),
        Key::Unidentified(_) => "Unidentified".to_owned(),
    }
}

/// 按住的修饰键的名称。
pub(super) fn modifier_names(m: ModifiersState) -> Json {
    let held = [
        (m.control_key(), "ctrl"),
        (m.alt_key(), "alt"),
        (m.shift_key(), "shift"),
        (m.super_key(), "meta"),
    ];
    let names = (held.into_iter()).filter(|&(on, _)| on);
    Json::Array(
        names
            .map(|(_, name)| Json::String(name.to_owned()))
            .collect(),
    )
}

/// 物理键的名称，取 winit 中键码的名称。
fn code_name(code: PhysicalKey) -> String {
    match code {
        PhysicalKey::Code(code) => format!("{code:?}"),
        PhysicalKey::Unidentified(_) => "Unidentified".to_owned(),
    }
}

impl Plugins {
    /// 重新判断是否有获准读取按键的插件的进程。
    pub(super) fn watch_keys(&mut self) {
        let code = &mut self.code;
        code.keys = (code.running.keys()).any(|id| granted(&self.active, id));
    }
}

impl App {
    /// 焦点在文本编辑区且输入法没有在组字时，把按下的键 `key`（物理键 `code`）发给获准读取
    /// 按键的运行中的进程。单独的修饰键不发送。
    pub(in crate::app) fn code_editor_key(&mut self, key: &Key, code: PhysicalKey, altgr: bool) {
        if !self.plugins.as_ref().is_some_and(|p| p.code.keys)
            || self.focus != Focus::Editor
            || self.preview_has_focus()
            || !self.ime.preedit.is_empty()
            || is_modifier(key)
        {
            return;
        }
        let Some(doc) = self.editor.active().filter(|doc| text_document(doc)) else {
            return;
        };
        let mut modifiers = self.pointer.modifiers;
        if altgr {
            modifiers -= ModifiersState::CONTROL | ModifiersState::ALT;
        }
        let params = Json::object([
            ("document", Json::Number(doc.id.0 as f64)),
            ("key", Json::String(key_name(key))),
            ("code", Json::String(code_name(code))),
            ("modifiers", modifier_names(modifiers)),
        ]);
        let Some(plugins) = self.plugins.as_mut() else {
            return;
        };
        let body = messages::notification("winc/editorKey", params);
        let now = Instant::now();
        for (id, process) in &mut plugins.code.running {
            if process.running() && granted(&plugins.active, id) {
                process.send(body.clone(), now);
            }
        }
    }
}
