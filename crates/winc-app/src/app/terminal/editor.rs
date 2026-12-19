//! 编辑器到终端：在终端中打开一个目录、把文件拖进终端插入路径、把选中的代码发到终端执行
//! （⌃⇧↩）。

use std::path::Path;
use std::time::{Duration, Instant};

use winc_core::Lines;
use winc_pty::input;
use winc_pty::protocol::Modes;

use super::{App, Focus, HeldInput, os_bytes};

/// 向终端写入括号粘贴的代码后，延后写入回车的间隔（30 ms，取自调参；见
/// [`statement::PythonInput`]）。
///
/// Python 3.14 交互式解释器在同一轮输入读取中会将紧接粘贴结束序列到达的回车并入粘贴内容；
/// 该间隔足以让解释器先读完粘贴序列，同时不产生可察觉的执行延迟。
const PASTE_SETTLE: Duration = Duration::from_millis(30);

/// 返回拖到终端上的 `path` 插入的文字：见 [`path_text`]，后跟一个空格。
fn dropped_path_text(path: &Path) -> String {
    format!("{} ", path_text(path))
}

/// 返回拖到或粘贴到终端中的文件 `path` 的文字：该文件在所在主机上的路径，按需加引号。
///
/// Windows 本机的路径按 Windows 命令行的规则加双引号（[`windows_quote`]），其余按 shell 的规则
/// 加单引号（[`shell_quote`]）。
pub(super) fn path_text(path: &Path) -> String {
    let native = winc_backend::native_lossy(path);
    if cfg!(windows) && !winc_backend::is_remote(path) {
        windows_quote(&native)
    } else {
        shell_quote(Path::new(&*native))
    }
}

/// 给 Windows 命令行用的路径：只有字母、数字和 `\ / : . _ -` 时原样，否则用双引号包起来。
///
/// Windows 的文件名中不能有 `"`，引号内不需要转义。
fn windows_quote(path: &str) -> String {
    let safe = |c: char| c.is_alphanumeric() || matches!(c, '\\' | '/' | ':' | '.' | '_' | '-');
    if !path.is_empty() && path.chars().all(safe) {
        path.to_owned()
    } else {
        format!("\"{path}\"")
    }
}

/// 字符 `c` 在 shell 中是否不需要引号。
pub(crate) fn shell_safe(c: char) -> bool {
    c.is_alphanumeric()
        || matches!(
            c,
            '/' | '.' | '_' | '-' | '+' | ',' | ':' | '@' | '%' | '=' | '~'
        )
}

/// 给 shell 用的路径：只有安全的字符（[`shell_safe`]）时原样，否则用单引号包起来（里面的
/// 单引号写成 `'\''`）。
pub(crate) fn shell_quote(path: &Path) -> String {
    let text = path.to_string_lossy();
    if !text.is_empty() && text.chars().all(shell_safe) {
        return text.into_owned();
    }
    let mut out = String::with_capacity(text.len() + 2);
    out.push('\'');
    for c in text.chars() {
        if c == '\'' {
            out.push_str(r"'\''");
        } else {
            out.push(c);
        }
    }
    out.push('\'');
    out
}

impl App {
    /// 模块开着时「在终端中打开」用内置的终端：在 `dir` 新建一个标签。
    ///
    /// 返回是否处理了。
    pub(crate) fn open_in_builtin_terminal(&mut self, dir: &Path) -> bool {
        if !self.terminal_enabled() {
            return false;
        }
        self.new_terminal_tab_in(os_bytes(dir.as_os_str()));
        true
    }

    /// 拖进窗口的文件在 `(x, y)` 松手时所落入的终端栏。落在面板里且该栏有终端标签时返回栏序号。
    pub(in crate::app) fn terminal_drop_group(&self, x: f32, y: f32) -> Option<usize> {
        self.terminal_dock_at(x, y)?;
        self.terminal_group_at(x, y)
            .filter(|&at| !self.terminal.group_tabs(at).is_empty())
    }

    /// 文件拖到了第 `group` 个终端栏（见 [`Self::terminal_drop_group`]）：在光标处插入加好引号的
    /// 路径，后面跟一个空格。远端的文件插入在远端主机上的路径。松在不在用的一栏上时先改用那一栏。
    pub(in crate::app) fn drop_path_on_terminal(&mut self, group: usize, path: &Path) {
        self.focus_terminal_group(group);
        let text = dropped_path_text(path);
        self.terminal_input(text.into_bytes());
        self.set_focus(Focus::Terminal);
        self.request_redraw();
    }

    /// ⌃⇧↩：把编辑区选中的代码发到正在看的终端执行，见 [`Self::run_in_terminal`]。
    ///
    /// 没有选中文字时发送光标所在的一条语句（括号闭合为止，Python 还包括缩进的块），发送后
    /// 光标移到下一条语句，可以接着逐条运行。
    pub(in crate::app) fn send_to_terminal(&mut self) {
        let Some(doc) = self.editor.active() else {
            return;
        };
        let python = doc.highlighter.language().id == "python";
        let content = doc.text();
        let count = content.line_count();
        let line_text = |n: usize| {
            let span = (n < count).then(|| content.line_span(n))?;
            let text = doc.text_range(span.start, span.end)?;
            Some(text.trim_end_matches(['\n', '\r']).to_owned())
        };
        let selection = doc.selection;
        let (range, next) = if selection.is_empty() {
            // 没有选中文字：发送光标所在的一条语句，光标移到下一条语句。
            let lines = statement::statement(line_text, content.line_of(selection.head), python);
            let next = statement::next_code_line(line_text, lines.end);
            let start = content.line_span(lines.start).start;
            let end = content.line_span(lines.end.max(lines.start + 1) - 1).end;
            (start..end, next)
        } else {
            (selection.range(), None)
        };
        let Some(code) = doc.text_range(range.start, range.end) else {
            return;
        };
        if let Some(next) = next {
            let start = content.line_span(next).start;
            let indent =
                line_text(next).map_or(0, |l| l.chars().take_while(|c| c.is_whitespace()).count());
            if let Some(doc) = self.editor.active_mut() {
                doc.collapse_selections();
                doc.selection = winc_core::Selection::point(start + indent);
            }
            self.ensure_caret_visible();
        }
        self.run_in_terminal(&code, python);
    }

    /// 把代码 `text` 发到正在看的终端执行：⌃⇧↩，以及 Markdown 预览中代码块的运行按钮。
    /// `python` 为真时按 Python 交互式解释器的规则输入（见 [`statement::python_bytes`]）。
    ///
    /// 多行的在 shell 开着括号粘贴时整段粘进去再回车，不会一行一行地执行到一半。还没有终端时
    /// 新建一个。焦点留在原处。
    pub(in crate::app) fn run_in_terminal(&mut self, text: &str, python: bool) {
        if !self.terminal_enabled() {
            self.flash(winc_i18n::t!("terminal-module-disabled"));
            return;
        }
        // 前一次发送的代码若有尚未写入的回车，先一并写出，避免本次输入插在其前。
        self.flush_held_terminal_input();
        let text = text.trim_end_matches(['\n', '\r']);
        if text.trim().is_empty() {
            return;
        }
        let dead =
            self.terminal.crashed || self.terminal.tab().is_some_and(|tab| tab.ended.is_some());
        let modes = match dead {
            true => Modes::default(),
            false => self.terminal.tab().map_or_else(Modes::default, |t| t.modes),
        };
        let mut bytes = Vec::new();
        let mut later = Vec::new();
        if python {
            let input = statement::python_bytes(text, modes);
            (bytes, later) = (input.now, input.later);
        } else if text.contains('\n') {
            input::paste(text, modes, &mut bytes);
            bytes.push(b'\r');
        } else {
            bytes.extend_from_slice(text.as_bytes());
            bytes.push(b'\r');
        }

        let focus = self.focus;
        // shell 已退出、伪终端已断开或辅助进程已中止：重启终端，代码留待辅助进程就绪后写入。
        if self.terminal.tabs.is_empty() {
            self.terminal.pending_input = Some(bytes);
            self.new_terminal_tab();
        } else {
            let dock = self.terminal.group_dock(self.terminal.group_at);
            self.reveal_terminal_dock(dock);
            self.set_dock_open(dock, true);
            self.relayout();
            if self.terminal_restart_needs_confirm() {
                // 不替用户结束还可能在运行的程序：说明原因，由用户自己重新启动。
                self.flash(winc_i18n::t!("terminal-disconnected"));
            } else if dead {
                self.terminal.pending_input = Some(bytes);
                self.restart_terminal_tab();
            } else {
                self.terminal_input(bytes);
                self.hold_terminal_input(later);
            }
        }
        self.set_focus(focus);
        self.request_redraw();
    }

    /// 将 `bytes` 登记为当前活动终端的延后输入。
    fn hold_terminal_input(&mut self, bytes: Vec<u8>) {
        let t = &mut self.terminal;
        if let (false, Some(tab)) = (bytes.is_empty(), t.tabs.get(t.active)) {
            let due = Instant::now() + PASTE_SETTLE;
            t.held_input = Some(HeldInput {
                tab: tab.id,
                due,
                bytes,
            });
        }
    }

    /// 立即写出已登记的延后终端输入。
    pub(super) fn flush_held_terminal_input(&mut self) {
        if let Some(held) = self.terminal.held_input.take() {
            self.terminal.write_input(held.tab, &held.bytes);
        }
    }

    /// 在到达预定时刻时写出延后的终端输入；尚未到期时返回唤醒时刻。
    pub(in crate::app) fn terminal_held_input_tick(&mut self, now: Instant) -> Option<Instant> {
        let due = self.terminal.held_input.as_ref()?.due;
        if now < due {
            return Some(due);
        }
        self.flush_held_terminal_input();
        None
    }
}

mod statement;

#[cfg(test)]
mod tests;
