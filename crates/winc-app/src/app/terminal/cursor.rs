//! 终端光标的形状和闪烁：程序指定的优先，未指定时取终端设置。
//!
//! 辅助进程只报告程序的指定，默认值在主程序绘制时取用，修改设置后已打开的终端立即生效。

use winc_config::CursorStyle;
use winc_pty::protocol::{Cursor, CursorShape};

use crate::app::App;

impl App {
    /// 程序未指定时终端光标的形状（`terminal.cursorStyle`），未设置时为方块。
    pub(crate) fn terminal_cursor_style(&self) -> CursorStyle {
        self.config
            .terminal_cursor_style
            .unwrap_or(CursorStyle::Block)
    }

    /// 程序未指定时终端光标是否闪烁（`terminal.cursorBlinking`），未设置时闪烁。
    pub(crate) fn terminal_cursor_blinks(&self) -> bool {
        self.config.terminal_cursor_blinking.unwrap_or(true)
    }

    /// 返回 `cursor` 实际使用的形状和是否闪烁，各项分别取程序的指定或终端设置。
    pub(crate) fn terminal_cursor(&self, cursor: Cursor) -> (CursorShape, bool) {
        let shape = cursor.shape.unwrap_or(match self.terminal_cursor_style() {
            CursorStyle::Line => CursorShape::Bar,
            CursorStyle::Block => CursorShape::Block,
            CursorStyle::Underline => CursorShape::Underline,
        });
        let blink = cursor
            .blink
            .unwrap_or_else(|| self.terminal_cursor_blinks());
        (shape, blink)
    }
}
