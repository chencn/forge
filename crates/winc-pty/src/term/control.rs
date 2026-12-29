//! 光标与状态：移动光标、制表位、保存和恢复光标、备用屏幕、修改尺寸、复位。

use super::*;

impl Emulator {
    /// 返回光标上下移动的行号边界，光标在滚动区域内时以区域的上下边为界。
    fn vertical_bounds(&self) -> (usize, usize) {
        let row = self.cursor().row;
        if (self.top..self.bottom).contains(&row) {
            (self.top, self.bottom - 1)
        } else {
            (0, self.rows - 1)
        }
    }

    /// 把光标向上移动 `n` 行，不越过滚动区域顶边。
    pub(super) fn move_up(&mut self, n: usize) {
        let cursor = self.cursor();
        let (top, _) = self.vertical_bounds();
        let row = cursor.row.saturating_sub(n).max(top.min(cursor.row));
        self.set_cursor(row, cursor.col);
    }

    /// 把光标向下移动 `n` 行，不越过滚动区域底边。
    pub(super) fn move_down(&mut self, n: usize) {
        let cursor = self.cursor();
        let (_, bottom) = self.vertical_bounds();
        let row = (cursor.row + n).min(bottom.max(cursor.row));
        self.set_cursor(row, cursor.col);
    }

    /// 把光标移到第 `row` 行第 `col` 格（均从 0 起，CUP）。
    ///
    /// 原点模式下行号从滚动区域顶边算起。
    pub(super) fn goto(&mut self, row: usize, col: usize) {
        if self.origin {
            let row = (self.top + row).min(self.bottom - 1);
            self.set_cursor(row, col);
        } else {
            self.set_cursor(row, col);
        }
    }

    /// 把光标移到第 `row` 行（从 0 起），列不变。
    pub(super) fn goto_row(&mut self, row: usize) {
        let col = self.cursor().col;
        self.goto(row, col);
    }

    /// 把光标移到后面第 `n` 个制表位，没有更多制表位时移到最后一列。
    pub(super) fn tab(&mut self, n: usize) {
        let cursor = self.cursor();
        // 光标已在最后一列等待换行，制表符不移动它，也不取消等待。
        if cursor.pending_wrap {
            return;
        }
        let mut col = cursor.col;
        // `n` 来自程序的参数（最大 65535），光标到达最后一列后不再有制表位，提前结束循环。
        for _ in 0..n {
            if col + 1 >= self.cols {
                break;
            }
            col = (col + 1..self.cols)
                .find(|&c| self.tabs[c])
                .unwrap_or(self.cols - 1);
        }
        self.set_cursor(cursor.row, col);
    }

    /// 把光标移到前面第 `n` 个制表位，没有更多制表位时移到第 0 列。
    pub(super) fn back_tab(&mut self, n: usize) {
        let cursor = self.cursor();
        let mut col = cursor.col;
        // 同 [`Self::tab`]：到了第 0 列提前停下。
        for _ in 0..n {
            if col == 0 {
                break;
            }
            col = (0..col).rev().find(|&c| self.tabs[c]).unwrap_or(0);
        }
        self.set_cursor(cursor.row, col);
    }

    /// 保存光标、画笔、原点模式、字符集和 SO 状态（DECSC）。
    pub(super) fn save_cursor(&mut self) {
        let saved = Saved {
            pos: self.cursor(),
            pen: self.pen,
            origin: self.origin,
            charsets: self.charsets,
            shift_out: self.shift_out,
        };
        self.screen_mut().saved = Some(saved);
    }

    /// 恢复 DECSC 保存的状态，没有保存过时使用默认值（DECRC）。
    pub(super) fn restore_cursor(&mut self) {
        let saved = self.screen().saved.unwrap_or_default();
        self.pen = saved.pen;
        self.origin = saved.origin;
        self.charsets = saved.charsets;
        self.shift_out = saved.shift_out;
        let pos = Pos {
            row: saved.pos.row.min(self.rows - 1),
            col: saved.pos.col.min(self.cols - 1),
            pending_wrap: saved.pos.pending_wrap,
        };
        self.screen_mut().cursor = pos;
    }

    /// 切换到备用屏或切回主屏。
    ///
    /// `save` 为真时保存光标并在切回时恢复，`clear` 为真时清空备用屏：模式 1047 只清空，
    /// 模式 1049 两者都做。
    pub(super) fn set_alternate(&mut self, on: bool, save: bool, clear: bool) {
        if on == self.alt {
            // 已在备用屏上又收到切换请求（程序未切回主屏即退出，随后启动新程序）：
            // `clear` 为真时仍然清空备用屏。
            if on && clear {
                let cols = self.cols;
                for row in &mut self.alternate.rows {
                    row.reset(cols, Color::Default);
                }
                self.events
                    .push(Event::Graphics(crate::protocol::GraphicsEvent::Delete(
                        crate::protocol::ImageDelete::ClearScreen { alt: true },
                    )));
                self.damage.all();
            }
            return;
        }
        if on {
            if save {
                self.save_cursor();
            }
            self.alt = true;
            if clear {
                let cols = self.cols;
                for row in &mut self.alternate.rows {
                    row.reset(cols, Color::Default);
                }
                self.events
                    .push(Event::Graphics(crate::protocol::GraphicsEvent::Delete(
                        crate::protocol::ImageDelete::ClearScreen { alt: true },
                    )));
            }
            self.alternate.cursor = self.primary.cursor;
        } else {
            // 回滚缓冲留在原处改尺寸时，备用屏期间不动主屏（伪终端重画的是备用屏）：退出时再按
            // 当时的尺寸调整，期间来回改尺寸不影响主屏和回滚缓冲。其他情况下主屏早已调整好。
            if self.resize_primary(self.cols, self.rows, true) {
                self.damage.reset = true;
            }
            self.alt = false;
            if save {
                self.restore_cursor();
            }
        }
        self.damage.all();
    }

    /// 修改尺寸：主屏按新宽度重排，备用屏只截断或补齐，光标跟随所在的字符移动。
    pub(super) fn resize(&mut self, cols: usize, rows: usize, keep_history: bool) {
        if cols == self.cols && rows == self.rows {
            return;
        }
        let old_cols = self.cols;
        if !self.alt || !keep_history {
            self.resize_primary(cols, rows, keep_history);
        }

        // 备用屏不重排：程序收到 SIGWINCH 后自行重画。
        let alternate = &mut self.alternate;
        for row in &mut alternate.rows {
            row.resize(cols);
        }
        alternate
            .rows
            .resize_with(rows, || Row::new(cols, Color::Default));
        alternate.cursor.row = alternate.cursor.row.min(rows - 1);
        alternate.cursor.col = alternate.cursor.col.min(cols - 1);
        alternate.cursor.pending_wrap = false;

        self.cols = cols;
        self.rows = rows;
        self.top = 0;
        self.bottom = rows;
        let old_tabs = std::mem::take(&mut self.tabs);
        self.reset_tabs();
        for (c, &on) in old_tabs.iter().enumerate().take(cols) {
            self.tabs[c] = on;
        }
        self.damage.rows.resize(rows, false);
        // 只改行数时回滚缓冲的行与行号都不变，主程序的缓存不必丢弃：拖高面板时上方露出的历史
        // 行无需重新请求，不会先显示空白。
        self.damage.reset |= cols != old_cols;
        self.damage.all();
    }

    /// 主屏与回滚缓冲一起重排，返回行号是否因列宽变化而重编。
    fn resize_primary(&mut self, cols: usize, rows: usize, keep_history: bool) -> bool {
        if self.primary.rows.len() == rows && self.primary.rows[0].cells.len() == cols {
            return false;
        }
        // 尺寸变化后屏幕和回滚缓冲之间可能移动过行，上一次移入的内容不能再用于比较。
        self.last_kept = None;
        let old_cols = self.primary.rows[0].cells.len();
        let prompt = (cols != old_cols)
            .then(|| self.redrawing_prompt())
            .flatten();

        // 重排主屏的行。
        let primary = &mut self.primary;
        let cursor = primary.cursor;
        let last_content = primary
            .rows
            .iter()
            .rposition(|r| r.content_len() > 0 || r.wrapped);
        // 主屏上的隐藏光标停在内容下方时，空行不参与重排。重排后在内容下方恢复光标。
        let parked =
            last_content.filter(|&last| !self.alt && !self.cursor_visible && last < cursor.row);
        let pending_wrap = parked.is_none() && cursor.pending_wrap;
        // 等待折行时，以最后一个字符之后的一格作为重排位置。
        let at = parked.map_or(
            (cursor.row, cursor.col + usize::from(pending_wrap)),
            |last| (last, primary.rows[last].content_len().saturating_sub(1)),
        );
        let used = last_content.map_or(0, |i| i + 1).max(at.0 + 1);
        let mut screen = std::mem::take(&mut primary.rows);
        screen.truncate(used);
        let (screen, moved) = if cols == old_cols {
            reflow::resize_rows(
                &mut self.history,
                screen,
                at,
                self.cleared,
                cols,
                rows,
                keep_history,
            )
        } else {
            let (first, last) = self.history.range();
            let history = self.history.take_all();
            let result = reflow::reflow(
                history,
                screen,
                at,
                pending_wrap,
                (self.cleared.clamp(first, last) - first) as usize,
                old_cols,
                cols,
                rows,
                prompt,
                keep_history,
            );
            // 重排后行号从原来的起点继续排列。
            self.cleared = first + result.cleared as u64;
            self.history.extend(result.history);
            (result.rows, result.cursor)
        };
        self.primary.rows = screen;
        self.blocks.dirty = true;
        let below = parked.map_or(0, |last| cursor.row - last);
        let new = Pos {
            row: (moved.0 + below).min(rows - 1),
            col: parked.map_or(moved.1, |_| cursor.col).min(cols - 1),
            pending_wrap: pending_wrap && moved.1 >= cols,
        };
        self.primary.cursor = new;
        // 保存的光标（DECSC 与进入备用屏时保存的）随内容移动：与当前光标位置相同的直接取新
        // 位置，否则按光标移动的行数平移，切回主屏时提示符仍落在原来的内容上。
        if let Some(saved) = &mut self.primary.saved {
            saved.pos = if saved.pos == cursor {
                new
            } else {
                let row = (saved.pos.row + moved.0).saturating_sub(at.0);
                Pos {
                    row: row.min(rows - 1),
                    col: saved.pos.col.min(cols - 1),
                    pending_wrap: false,
                }
            };
        }
        cols != old_cols
    }

    /// 复位全部状态，回滚缓冲保留（RIS）。
    pub(super) fn hard_reset(&mut self) {
        let (cols, rows) = (self.cols, self.rows);
        self.primary = Screen::new(cols, rows);
        self.alternate = Screen::new(cols, rows);
        self.alt = false;
        self.last_kept = None;
        self.scheme_reports = false;
        self.soft_reset();
        self.modes = Modes(Modes::ALT_SCROLL);
        self.shape = None;
        self.blink = None;
        self.sync = false;
        self.reset_tabs();
        if self.status.clear() {
            self.events.push(crate::protocol::Event::Status(None));
        }
        self.graphics.clear();
        for alt in [false, true] {
            self.events
                .push(Event::Graphics(crate::protocol::GraphicsEvent::Delete(
                    crate::protocol::ImageDelete::All { alt, free: true },
                )));
        }
        self.damage.all();
    }

    /// 复位模式和画笔，屏幕内容不变（DECSTR）。
    pub(super) fn soft_reset(&mut self) {
        self.pen = Style::default();
        self.top = 0;
        self.bottom = self.rows;
        self.origin = false;
        self.autowrap = true;
        self.insert = false;
        self.cursor_visible = true;
        self.charsets = [false; 2];
        self.shift_out = false;
        self.modes.set(Modes::APP_CURSOR | Modes::APP_KEYPAD, false);
        self.screen_mut().saved = None;
    }

    /// 返回会由 shell 自行重画的提示符的第一行。
    ///
    /// shell 只重画最后一行时，是光标所在逻辑行的第一行：shell 从光标处按原来的行数往上退回这一
    /// 行重画，上方的提示符行不再重画，照常重排。
    fn redrawing_prompt(&self) -> Option<usize> {
        if self.alt || !self.blocks.at_prompt || self.blocks.redraw == Redraw::None {
            return None;
        }
        let rows = &self.primary.rows[..=self.primary.cursor.row];
        let prompt = rows
            .iter()
            .rposition(|r| r.marks.flags & Marks::PROMPT != 0)?;
        if self.blocks.redraw == Redraw::All {
            return Some(prompt);
        }
        let ended = rows[prompt..rows.len() - 1]
            .iter()
            .rposition(|r| !r.wrapped);
        Some(ended.map_or(prompt, |i| prompt + i + 1))
    }
}
