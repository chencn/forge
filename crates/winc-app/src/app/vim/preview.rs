//! 可编辑的 Markdown 预览中的 Vim 模式：显示行、上下移动、窗口中的行与滚动按预览的排版计算。
//!
//! 预览的光标即文档的光标（原文中的字符偏移），移动、操作符、文本对象与编辑命令在原文上求值，
//! 与源代码编辑区相同；只有与显示有关的几项由本模块按排版回答。排版的坐标见
//! [`Laid::caret_point`]。

use std::cell::Cell;
use std::ops::Range;

use ropey::Rope;
use winc_vim::Place;

use crate::app::App;
use crate::app::preview::markdown::laid::Laid;

/// Vim 层在预览中所需的排版与滚动状态，在借用文档之前取好。
pub(in crate::app) struct PreviewView<'a> {
    /// 预览的排版结果。
    pub(in crate::app) laid: &'a Laid,
    /// 取得排版时文档的版本号：文字在按键处理中改变后排版不再适用，改按文本行计算。
    pub(in crate::app) revision: u64,
    /// 滚动位置（逻辑像素）。
    pub(in crate::app) scroll: f32,
    /// 预览区域的高度（逻辑像素）。
    pub(in crate::app) height: f32,
    /// 滚动位置的上限（逻辑像素）。
    pub(in crate::app) max_scroll: f32,
    /// 正文一行的高度（逻辑像素），按行滚动和计算窗口的行数时使用。
    pub(in crate::app) row: f32,
    /// 连续上下移动时保持的横坐标（相对内容左边）及移动后光标的位置（字符偏移），
    /// 与可编辑预览中 ↑↓ 移动共用。
    pub(in crate::app) goal: Cell<Option<(f32, usize)>>,
}

impl PreviewView<'_> {
    /// 返回字符偏移 `pos` 所在显示行的范围（字符偏移）。
    pub(super) fn display_row(&self, rope: &Rope, pos: usize) -> Option<Range<usize>> {
        let (_, y, h) = self.laid.caret_point(byte(rope, pos))?;
        let middle = y + h / 2.0;
        let start = self.laid.source_near(f32::MIN / 4.0, middle)?;
        let end = self.laid.source_near(f32::MAX / 4.0, middle)?;
        Some(char(rope, start)..char(rope, end).max(pos))
    }

    /// 返回从 `pos` 上下移动 `delta` 个显示行之后的位置（字符偏移），保持连续移动时的横坐标；
    /// 已在第一行或最后一行时停在该行。
    pub(super) fn vertical(&self, rope: &Rope, pos: usize, delta: isize) -> Option<usize> {
        let mut source = byte(rope, pos);
        let (x, ..) = self.laid.caret_point(source)?;
        let goal = match self.goal.get() {
            Some((goal, at)) if at == pos => goal,
            _ => x,
        };
        let sign = delta.signum() as f32;
        let height = self.laid.height();
        for _ in 0..delta.unsigned_abs() {
            let Some((_, y, h)) = self.laid.caret_point(source) else {
                break;
            };
            // 块间留白高于一行时目标落在留白中，最近的仍是原来的行：每次再前进半行，直到到达
            // 其他行或超出内容范围。
            let mut target = y + h / 2.0 + sign * h;
            let mut moved = None;
            while (0.0..=height).contains(&target) {
                let found = self.laid.source_near(goal, target).filter(|&s| {
                    let point = self.laid.caret_point(s);
                    point.is_none_or(|(_, py, _)| (py - y).abs() >= 0.5)
                });
                if found.is_some() {
                    moved = found;
                    break;
                }
                target += sign * h / 2.0;
            }
            match moved {
                Some(found) => source = found,
                None => break,
            }
        }
        let pos = char(rope, source);
        self.goal.set(Some((goal, pos)));
        Some(pos)
    }

    /// 返回窗口中完整显示的文本行：首尾各留一行的距离，与源代码编辑区的计算一致。
    pub(super) fn visible_lines(&self, rope: &Rope) -> Range<usize> {
        let line = |y: f32| {
            let source = self.laid.source_near(0.0, y).unwrap_or(0);
            rope.byte_to_line(source.min(rope.len_bytes()))
        };
        let top = line(self.scroll + self.row);
        let bottom = line(self.scroll + self.height - self.row);
        top..bottom.max(top) + 1
    }

    /// 返回窗口可以容纳的行数。
    pub(super) fn rows(&self) -> usize {
        (self.height / self.row.max(1.0)) as usize
    }

    /// 滚动 `lines` 行，返回是否滚动了。
    pub(super) fn scroll_lines(&mut self, lines: isize) -> bool {
        let before = self.scroll;
        self.scroll = (before + lines as f32 * self.row).clamp(0.0, self.max_scroll.max(0.0));
        self.scroll != before
    }
}

impl App {
    /// 在可编辑的预览中纵向滚动到第 `line` 行位于窗口的 `place`；顶部与底部各留一行的距离，
    /// 与源代码编辑区一致。
    pub(super) fn vim_reveal_in_preview(&mut self, line: usize, place: Place) {
        let markdown = &self.preview.markdown;
        let rope = self.editor.active().and_then(|doc| doc.text().rope());
        let (Some(laid), Some(rope)) = (markdown.layout.as_ref(), rope) else {
            return;
        };
        let line = line.min(rope.len_lines().saturating_sub(1));
        let Some((_, y, h)) = laid.caret_point(rope.line_to_byte(line)) else {
            return;
        };
        let height = markdown.area.h;
        let target = match place {
            Place::Top => y - h,
            Place::Center => y + h / 2.0 - height / 2.0,
            Place::Bottom => y + 2.0 * h - height,
        };
        self.preview.markdown.scroll_to(target);
        self.request_redraw();
    }
}

/// 文档为空、排版中没有任何一行时按行滚动的行高（逻辑像素），约为正文一行的高度。
const FALLBACK_ROW: f32 = 20.0;

/// 返回预览中正文一行的高度（逻辑像素）：取光标所在处（原文字节偏移 `source`）的行高，
/// 找不到时取第一行的行高。
pub(super) fn preview_row(laid: &Laid, source: usize) -> f32 {
    let point = laid.caret_point(source).or_else(|| laid.caret_point(0));
    point.map_or(FALLBACK_ROW, |(_, _, h)| h)
}

/// 返回字符偏移 `pos` 对应的字节偏移。
fn byte(rope: &Rope, pos: usize) -> usize {
    rope.char_to_byte(pos.min(rope.len_chars()))
}

/// 返回字节偏移 `source` 对应的字符偏移。
fn char(rope: &Rope, source: usize) -> usize {
    rope.byte_to_char(source.min(rope.len_bytes()))
}
