//! 重命名期间的按键、鼠标与编辑命令：编辑限制在名称之内，并同步到各处出现。
//!
//! 回车确认，`Esc` 取消；换行与制表符不属于任何名称，含二者的输入被忽略，`Tab` 不起作用。
//! 使光标离开名称的移动、点击和其他命令确认重命名；确认之后、服务器应答之前拒绝该文档的编辑（包括
//! 触发确认的编辑命令本身），移动光标照常进行，`Esc` 取消。

use winc_core::{Selection, movement};
use winc_editor::Command;
use winit::event::MouseButton;
use winit::keyboard::{Key, NamedKey};

use super::*;

impl App {
    /// 处理重命名期间编辑区中的按键 `key`，返回是否已处理：`Esc` 取消，回车确认（等待应答时不起
    /// 作用），`Tab` 忽略。
    ///
    /// 其余按键照常交给编辑区，编辑命令再由 [`App::lsp_rename_command`] 处理。
    pub(in crate::app) fn lsp_rename_key(&mut self, key: &Key) -> bool {
        if !self.lsp_renaming() || self.focus != Focus::Editor {
            return false;
        }
        match key {
            Key::Named(NamedKey::Escape) => self.cancel_lsp_rename(),
            Key::Named(NamedKey::Enter) => self.commit_lsp_rename(),
            Key::Named(NamedKey::Tab) => {}
            _ => return false,
        }
        true
    }

    /// 重命名期间按下鼠标：不带修饰键的左键按在名称上时照常移动光标，其余按下先确认重命名。
    pub(in crate::app) fn lsp_rename_mouse_down(
        &mut self,
        button: MouseButton,
        (x, y): (f32, f32),
    ) {
        self.check_lsp_rename();
        let Some(span) = self.lsp.rename.as_ref().map(Renaming::span) else {
            return;
        };
        let plain = (self.pointer.modifiers).is_empty();
        let inside = button == MouseButton::Left
            && plain
            && self.layout.text.contains(x, y)
            && self
                .pos_at(x, y)
                .is_some_and(|pos| span.contains(&pos) || pos == span.end);
        if !inside {
            self.commit_lsp_rename();
        }
    }

    /// 在重命名期间执行编辑命令 `command`，返回是否已处理。
    ///
    /// 名称内的输入、删除、移动、撤销在各处同步执行；换行和其他编辑命令只确认，不执行；离开名称的
    /// 移动在移动后确认。返回假时调用方照常执行 `command`。
    pub(in crate::app) fn lsp_rename_command(&mut self, command: &Command) -> bool {
        self.check_lsp_rename();
        let Some(state) = &self.lsp.rename else {
            return false;
        };
        let Some(doc) = self.editor.active() else {
            return false;
        };
        // 等待应答期间拒绝该文档的编辑：应答到达时撤回临时修改，此时的修改依据的是临时文本。
        if state.committed {
            return doc.id == state.doc && command.is_edit();
        }
        let span = state.span();
        let (text, selection) = (doc.text(), doc.selection);
        let (from, to, empty) = (selection.from(), selection.to(), selection.is_empty());
        let (start, end) = (span.start, span.end);
        let edit = match command {
            Command::Insert(typed) | Command::Paste(typed) => {
                if typed.contains(['\n', '\r', '\t']) {
                    return true;
                }
                (from, to, typed.as_str())
            }
            &Command::Backspace { word } if empty => {
                let back = match word {
                    true => movement::prev_word(text, to),
                    false => movement::prev_grapheme(text, to),
                };
                (back.max(start), to, "")
            }
            &Command::Delete { word } if empty => {
                let next = match word {
                    true => movement::next_word(text, from),
                    false => movement::next_grapheme(text, from),
                };
                (from, next.min(end), "")
            }
            Command::Backspace { .. } | Command::Delete { .. } => (from, to, ""),
            Command::DeleteToLineStart => (if empty { start } else { from }, to, ""),
            Command::DeleteToLineEnd => (from, if empty { end } else { to }, ""),
            Command::Newline | Command::LineBreakInsert | Command::OpenLine { .. } => {
                self.commit_lsp_rename();
                return true;
            }
            Command::Indent | Command::Outdent | Command::InsertLinesAbove(_) => return true,
            Command::Undo | Command::Redo => {
                self.lsp_rename_execute(command.clone());
                return true;
            }
            Command::SelectAll => {
                if let Some(doc) = self.editor.active_mut() {
                    doc.set_selections(vec![Selection::new(start, end)], 0);
                }
                self.mirror_lsp_rename();
                self.request_redraw();
                return true;
            }
            command if !command.is_edit() => {
                if let Some(doc) = self.editor.active_mut() {
                    doc.set_selections(vec![selection], 0);
                }
                self.lsp_rename_execute(command.clone());
                return true;
            }
            _ => {
                self.commit_lsp_rename();
                return true;
            }
        };
        let (a, b, typed) = edit;
        if a == b && typed.is_empty() {
            return true;
        }
        let selections = (self.lsp.rename.as_ref().into_iter())
            .flat_map(|state| &state.marks.ranges)
            .map(|r| Selection::new(r.start + (a - start), r.start + (b - start)))
            .collect();
        let primary = self.lsp.rename.as_ref().map_or(0, |s| s.marks.primary);
        if let Some(doc) = self.editor.active_mut() {
            doc.set_selections(selections, primary);
        }
        self.lsp_rename_execute(Command::Paste(typed.to_owned()));
        true
    }

    /// 重命名期间复制（`cut` 为真时剪切）主选区：选区为空时复制名称、剪切不起作用；剪切选中的文字
    /// 在各处同步删除，等待应答期间只复制。
    pub(in crate::app) fn copy_lsp_rename(&mut self, cut: bool) {
        let Some(state) = &self.lsp.rename else {
            return;
        };
        let committed = state.committed;
        let span = state.span();
        let Some(doc) = self.editor.document(state.doc) else {
            return;
        };
        let selection = doc.selection;
        let range = match selection.is_empty() {
            true if !committed => span,
            _ => selection.range(),
        };
        if let Some(text) = doc
            .text_range(range.start, range.end)
            .filter(|t| !t.is_empty())
            && self.try_copy_text(text)
            && cut
            && !committed
            && !selection.is_empty()
        {
            self.run(Command::Insert(String::new()));
        }
    }

    /// 在当前文档上执行 `command`，更新各处出现的位置；之后再核对光标是否仍在名称内。
    fn lsp_rename_execute(&mut self, command: Command) {
        let page = self.page_lines();
        let tab_width = self.editor.active_tab_width();
        let auto_pairs = self.config.auto_pairs;
        let Some(doc) = self.editor.active_mut() else {
            return;
        };
        doc.execute_provisional(command, page, tab_width, auto_pairs);
        if let Some(state) = &mut self.lsp.rename
            && let Some(doc) = self.editor.active()
            && doc.id == state.doc
        {
            state.refresh(doc);
        }
        self.check_lsp_rename();
        self.ensure_caret_visible();
        self.reset_blink();
        self.request_redraw();
    }
}
