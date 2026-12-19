//! 协议位置与文本字符偏移的换算。列单位随协商的编码变化，换行符不计入行内列数。

use std::ops::Range as CharRange;

use ropey::Rope;

/// 协议位置的列所用的编码。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum PositionEncoding {
    /// 按 Unicode 标量计列，与编辑器的字符偏移一致。
    Utf32,
    /// 按 UTF-16 代码单元计列，服务器未声明编码时使用。
    #[default]
    Utf16,
    /// 按 UTF-8 字节计列，插件命令的问题位置使用，不与服务器协商。落在字符中间的列取该字符。
    Utf8,
}

/// 协议中的行和列，从 0 起。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Position {
    /// 行号。
    pub line: usize,
    /// 以协商的编码计算的列。
    pub character: usize,
}

/// 协议中的半开范围。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Range {
    /// 起点。
    pub start: Position,
    /// 终点。
    pub end: Position,
}

/// 文档的一处增量改动，范围按应用此处改动之前的文本计算。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// 要替换的范围。
    pub range: Range,
    /// 插入的文字。
    pub text: String,
}

impl PositionEncoding {
    /// 将字符偏移转换为协议位置。落在 CRLF 中间或超出全文时返回 `None`。
    pub fn position(self, text: &Rope, offset: usize) -> Option<Position> {
        if offset > text.len_chars()
            || (offset > 0
                && text.get_char(offset) == Some('\n')
                && text.get_char(offset - 1) == Some('\r'))
        {
            return None;
        }
        let line = text.char_to_line(offset);
        let start = text.line_to_char(line);
        let character = match self {
            Self::Utf32 => offset - start,
            Self::Utf16 => text.char_to_utf16_cu(offset) - text.char_to_utf16_cu(start),
            Self::Utf8 => text.char_to_byte(offset) - text.char_to_byte(start),
        };
        Some(Position { line, character })
    }

    /// 将协议位置转换为字符偏移。列超出行尾时取行尾，代理对中间的位置无效。
    ///
    /// 行号不小于总行数时取全文末尾：服务器替换全文时常以最后一行的下一行或更大的行号
    /// 作为终点，此时不论列为多少。
    pub fn offset(self, text: &Rope, pos: Position) -> Option<usize> {
        if pos.line >= text.len_lines() {
            return Some(text.len_chars());
        }
        let start = text.try_line_to_char(pos.line).ok()?;
        let line = text.get_line(pos.line)?;
        let mut end = start + line.len_chars();
        if end > start && text.get_char(end - 1) == Some('\n') {
            end -= 1;
        }
        if end > start && text.get_char(end - 1) == Some('\r') {
            end -= 1;
        }
        match self {
            Self::Utf32 => Some(start + pos.character.min(end - start)),
            Self::Utf16 => {
                let base = text.char_to_utf16_cu(start);
                let units = base + pos.character.min(text.char_to_utf16_cu(end) - base);
                let offset = text.utf16_cu_to_char(units);
                (text.char_to_utf16_cu(offset) == units).then_some(offset)
            }
            Self::Utf8 => {
                let base = text.char_to_byte(start);
                Some(text.byte_to_char(base + pos.character.min(text.char_to_byte(end) - base)))
            }
        }
    }

    /// 将协议范围转换为字符范围。
    pub fn char_range(self, text: &Rope, range: Range) -> Option<CharRange<usize>> {
        let start = self.offset(text, range.start)?;
        let end = self.offset(text, range.end)?;
        (range.start <= range.end && start <= end).then_some(start..end)
    }

    /// 把按此编码给出的协议范围改写为编码 `to` 的写法；范围不在 `text` 中时返回 `None`。
    pub fn convert(self, text: &Rope, range: Range, to: Self) -> Option<Range> {
        if self == to {
            return Some(range);
        }
        let chars = self.char_range(text, range)?;
        Some(Range {
            start: to.position(text, chars.start)?,
            end: to.position(text, chars.end)?,
        })
    }
}

#[cfg(test)]
mod tests;
