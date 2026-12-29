//! 绑定到快捷键的鼠标键：中键和两个侧键（见 `Stroke::from_mouse`），可以带修饰键。

use winc_keymap::{Context, Lookup, Stroke};

use super::*;

impl App {
    /// 在 (`x`, `y`) 处按下鼠标键 `button`，先于切换窗格和终端：执行没有限定区域的绑定（全局
    /// 生效）并返回 `true`，不移动光标，不改变焦点。按下处有限定区域的绑定，或没有绑定时返回
    /// `false`，交给 [`Self::mouse_shortcut`] 在切换之后处理。修改快捷键时记作新键。
    pub(super) fn global_mouse_shortcut(&mut self, button: MouseButton, x: f32, y: f32) -> bool {
        self.run_mouse_shortcut(button, x, y, true)
    }

    /// 在 (`x`, `y`) 处按下鼠标键 `button`：快捷键中绑定了它（连同按住的修饰键）时执行命令，
    /// 返回 `true`；没有绑定时返回 `false`，按下照常处理。修改快捷键时记作新键。
    ///
    /// 编辑区的文字和各种差异上按编辑区的键位查找，终端里按终端的键位，其余位置只有全局的
    /// 绑定。限定区域的绑定先把光标放到按下处（「未提交的更改」中是那一段），全局的不移动。
    pub(super) fn mouse_shortcut(&mut self, button: MouseButton, x: f32, y: f32) -> bool {
        self.run_mouse_shortcut(button, x, y, false)
    }

    /// [`Self::global_mouse_shortcut`]（`global` 为 `true`）与 [`Self::mouse_shortcut`] 的实现。
    fn run_mouse_shortcut(&mut self, button: MouseButton, x: f32, y: f32, global: bool) -> bool {
        let Some(stroke) = Stroke::from_mouse(button, self.pointer.modifiers) else {
            return false;
        };
        if self.settings.open {
            if self.settings.key_edit.is_some() {
                self.key_edit_stroke(stroke);
                return true;
            }
            if self.settings.recording {
                self.record_stroke(stroke);
                return true;
            }
            return false;
        }
        if self.overlays.has_dialog() {
            return false;
        }
        let text = self.layout.text.contains(x, y) && self.active_shows_text();
        let diff = !text && self.over_diff_view(x, y);
        let mut context = if text || diff {
            Context::Editor
        } else if self.terminal_view().contains(x, y) {
            Context::Terminal
        } else {
            Context::Other
        };
        // 切换之后才知道按下处的区域：编辑区和终端里限定区域的绑定都留给切换之后。
        let switch = global.then(|| self.press_switch_context(x, y)).flatten();
        let table = winc_keymap::current();
        let has_scoped = |context| {
            let area = |b: &winc_keymap::Binding| !b.when.covers(Context::Other);
            matches!(
                winc_keymap::lookup_allowed(&table, stroke, None, context, area),
                Lookup::Run(_)
            )
        };
        let scoped = match switch {
            Some(guess) => {
                context = guess;
                has_scoped(Context::Editor) || has_scoped(Context::Terminal)
            }
            None => has_scoped(context),
        };
        if scoped && global {
            return false;
        }
        let Lookup::Run(actions) = winc_keymap::lookup(&table, stroke, None, context) else {
            return false;
        };
        if scoped
            && text
            && let Some(pos) = self.pos_at(x, y)
        {
            self.set_focus(Focus::Editor);
            self.select(pos, pos);
        } else if scoped && diff {
            self.set_focus(Focus::Editor);
            self.select_combined_section_at(x, y);
        }
        actions
            .iter()
            .any(|&action| self.run_action(self.keyboard_action(action)))
    }

    /// 在 (`x`, `y`) 处按下时 [`Self::on_mouse_down`] 是否先切换前台：换到终端的另一栏或另一个
    /// 终端时返回 [`Context::Terminal`]，换到前台以外的窗格时返回 [`Context::Editor`]。
    fn press_switch_context(&self, x: f32, y: f32) -> Option<Context> {
        if self.panel_covers(x, y) {
            return None;
        }
        if self.terminal_group_to_focus(x, y).is_some()
            || self.terminal_pane_to_focus(x, y).is_some()
        {
            return Some(Context::Terminal);
        }
        self.pane_to_press(x, y).map(|_| Context::Editor)
    }

    /// 鼠标是否在差异标签或「未提交的更改」的差异上，上面没有面板、对话框、查找栏等。
    fn over_diff_view(&self, x: f32, y: f32) -> bool {
        (self.diff_active() || self.combined_active())
            && matches!(
                self.target_at(x, y),
                Target::Editor | Target::Diff(_) | Target::CombinedBody
            )
    }
}
