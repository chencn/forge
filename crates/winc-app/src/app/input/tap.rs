//! 连按两次同一个修饰键（如 Shift）：单按修饰键后松开记作一次，两次构成键位表中的组合键。

use std::time::{Duration, Instant};

use winit::event::ElementState;
use winit::keyboard::{Key, NamedKey};

use super::*;
use winc_keymap::{KeyCode, Lookup, Mods, RowId, Stroke};

/// 连按两下修饰键的最长间隔，取常见的系统双击间隔。
const DOUBLE_TAP: Duration = Duration::from_millis(500);

/// 单按修饰键的状态。
#[derive(Debug, Default)]
pub(crate) struct Taps {
    /// 正按着、此后还没有按过别的键和鼠标键的修饰键。
    down: Option<Mods>,
    /// 上一次单按的修饰键、松开的时刻及当时正在录入快捷键的命令。
    last: Option<(Mods, Instant, Option<RowId>)>,
}

impl App {
    /// 记录单按的修饰键；连按两下时录入快捷键或执行对应的命令。
    pub(in crate::app) fn track_tap(&mut self, key: &Key, state: ElementState, repeat: bool) {
        let bit = match key {
            Key::Named(NamedKey::Shift) => Mods::SHIFT,
            Key::Named(NamedKey::Control) => Mods::CTRL,
            Key::Named(NamedKey::Alt) => Mods::ALT,
            Key::Named(NamedKey::Super) => Mods::META,
            _ => {
                if state == ElementState::Pressed {
                    self.input.taps = Taps::default();
                }
                return;
            }
        };
        match state {
            ElementState::Pressed if !repeat => {
                // 修饰键状态的更新可能在按键事件之前或之后到达，两种都算单按。
                let held = Mods::from_winit(self.pointer.modifiers);
                let alone = held == bit || held == Mods::NONE;
                self.input.taps.down = alone.then_some(bit);
            }
            ElementState::Pressed => {}
            ElementState::Released if self.input.taps.down.take() == Some(bit) => self.tap(bit),
            ElementState::Released => self.input.taps.last = None,
        }
    }

    /// 单按了一次修饰键 `bit`：同一处连按两次且间隔不超过 [`DOUBLE_TAP`] 时才构成快捷键。
    fn tap(&mut self, bit: Mods) {
        let editing = self.settings.key_edit.as_ref().map(|edit| edit.row);
        if self.overlays.alert.is_some()
            || self.overlays.context_menu.is_some()
            || self.overlays.has_dialog()
            || (self.settings.open && editing.is_none() && !self.settings.recording)
        {
            self.input.taps.last = None;
            return;
        }
        let now = Instant::now();
        let stroke = Stroke {
            key: KeyCode::Tap,
            mods: bit,
        };
        match self.input.taps.last.take() {
            Some((last, at, target))
                if last == bit && target == editing && now.duration_since(at) <= DOUBLE_TAP =>
            {
                if let Some(edit) = &mut self.settings.key_edit {
                    edit.recorded = Some((stroke, Some(stroke)));
                    self.request_redraw();
                } else if self.settings.recording {
                    self.record_stroke(stroke);
                    self.record_stroke(stroke);
                } else if let Lookup::Run(actions) = self.lookup_shortcut(stroke, Some(stroke)) {
                    let _ = (actions.into_iter()).any(|a| self.run_action(self.keyboard_action(a)));
                }
            }
            _ => self.input.taps.last = Some((bit, now, editing)),
        }
    }
}
