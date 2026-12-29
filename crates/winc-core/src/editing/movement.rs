//! 光标移动：按字素、按词、按行、按段落，上下移动时保持目标显示列。
//!
//! 位置都是 `char` 偏移，行号从 0 起。

use std::sync::atomic::{AtomicBool, Ordering};

use ropey::RopeSlice;
use unicode_segmentation::UnicodeSegmentation;

use crate::text::{CellLayout, Lines, leading_whitespace};

mod paragraph;

pub use paragraph::{is_blank_line, paragraph_edge, paragraph_line};

/// 查找字素边界时向前或向后最多读取的字符数（字符）。
///
/// 64 大于常见 emoji 序列的长度（例如家庭 emoji 为 7 个字符），用于限制单次查找的
/// 字符数。
const GRAPHEME_WINDOW: usize = 64;

/// 按扩展字素簇依次返回文本切片。
pub fn graphemes(text: &str) -> impl Iterator<Item = &str> {
    text.graphemes(true)
}

/// 返回 `pos` 向左移动一个字素后的位置。
///
/// 在行首时返回上一行行末，在文本开头时返回 0。只检查 `pos` 之前至多 `GRAPHEME_WINDOW` 个
/// 字符，更长的字素簇会被拆开。
pub fn prev_grapheme(text: &impl Lines, pos: usize) -> usize {
    let (line, col) = text.pos_to_line_col(pos);

    if col == 0 {
        return if line == 0 {
            0
        } else {
            text.line_end(line - 1)
        };
    }

    let content = text.line_content(line);
    let from = col.saturating_sub(GRAPHEME_WINDOW);
    let window = content.slice().slice(from..col).to_string();
    let last = window
        .grapheme_indices(true)
        .next_back()
        .map_or(0, |(i, _)| i);

    text.line_start(line) + from + window[..last].chars().count()
}

/// 返回 `pos` 向右移动一个字素后的位置。
///
/// 在行末时返回下一行行首，在文本末尾时返回文本末尾的位置。只检查 `pos` 之后至多
/// `GRAPHEME_WINDOW` 个字符。
pub fn next_grapheme(text: &impl Lines, pos: usize) -> usize {
    let (line, col) = text.pos_to_line_col(pos);
    let content = text.line_content(line);
    let slice = content.slice();
    let len = slice.len_chars();

    if col >= len {
        return if line + 1 < text.line_count() {
            text.line_start(line + 1)
        } else {
            text.line_end(line)
        };
    }

    let window = slice
        .slice(col..(col + GRAPHEME_WINDOW).min(len))
        .to_string();
    let first = window.graphemes(true).next().map_or(window.len(), str::len);

    text.line_start(line) + col + window[..first].chars().count()
}

/// 返回 `pos` 所在字素簇的开头位置；`pos` 本身是簇边界时原样返回。
///
/// 簇指带肤色修饰的 emoji、国旗、带组合声调的字母等。按显示列换算位置（上下移动、鼠标点击）
/// 只按单个字符的宽度计算，结果可能落在簇中间，之后的编辑会拆开该簇，因此需要先移动到簇边界。
pub fn snap_to_grapheme(text: &impl Lines, pos: usize) -> usize {
    let start = prev_grapheme(text, pos);
    if next_grapheme(text, start) == pos {
        pos
    } else {
        start
    }
}

/// 按词移动与选词时字符所属的类别；连续的同类字符算一个词。
///
/// 汉字、平假名、片假名、谚文各自成类，与拉丁字母和数字分开；全角标点属于标点。不按词典分词，
/// 连续的汉字算一个词。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WordClass {
    /// 空白字符。
    Space,
    /// 标点与符号：空白和文字以外的字符，包括全角标点与 emoji。
    Punct,
    /// 字母、数字和 `_`，汉字、假名、谚文除外。
    Word,
    /// 汉字，包括 `々`、`〇`。
    Han,
    /// 平假名。
    Hiragana,
    /// 片假名，包括长音符 `ー` 与半角片假名。
    Katakana,
    /// 谚文。
    Hangul,
}

impl WordClass {
    /// 是否属于词，即空白和标点以外的类别。
    pub fn is_word(self) -> bool {
        !matches!(self, Self::Space | Self::Punct)
    }
}

/// 默认的 ASCII 分词符集合（与 VS Code `editor.wordSeparators` 默认值及内置规则一致）。
pub const DEFAULT_WORD_SEPARATORS: &str = "`~!@#$%^&*()-=+[{]}\\|;:'\",.<>/?";

/// 是否启用了自定义分词符（`editor.wordSeparators`）。
static CUSTOM_SEPARATORS: AtomicBool = AtomicBool::new(false);
/// 自定义模式下各 ASCII 字符是否为分词符（`WordClass::Punct`）。
static ASCII_SEPARATORS: [AtomicBool; 128] = [const { AtomicBool::new(false) }; 128];

/// 设置自定义分词符集合；传入 `None` 或空字符串时恢复内置分词规则。
///
/// 空白字符始终归为 [`WordClass::Space`]；非 ASCII 标点与中日韩文字保留既有边界规则，
/// 避免直接粘贴纯 ASCII 分词符字符串时破坏中文等语言的分词体验。
pub fn set_word_separators(separators: Option<&str>) {
    let Some(separators) = separators.filter(|s| !s.is_empty()) else {
        CUSTOM_SEPARATORS.store(false, Ordering::Release);
        return;
    };
    let mut table = [false; 128];
    for ch in separators.chars() {
        if ch.is_ascii() && !ch.is_whitespace() {
            table[ch as usize] = true;
        }
    }
    for (slot, flag) in ASCII_SEPARATORS.iter().zip(table) {
        slot.store(flag, Ordering::Relaxed);
    }
    CUSTOM_SEPARATORS.store(true, Ordering::Release);
}

/// 返回字符 `c` 按词移动时所属的类别。
///
/// 各类文字的码位区间依据 Unicode 的区块划分（`Blocks.txt`），只对字母和数字生效，区块中的标点
/// 仍属于标点。
pub fn word_class(c: char) -> WordClass {
    if c.is_whitespace() {
        return WordClass::Space;
    }
    if CUSTOM_SEPARATORS.load(Ordering::Acquire) {
        if c.is_ascii() {
            return if ASCII_SEPARATORS[c as usize].load(Ordering::Relaxed) {
                WordClass::Punct
            } else {
                WordClass::Word
            };
        }
    } else if c.is_ascii_alphanumeric() || c == '_' {
        return WordClass::Word;
    }
    if !c.is_alphanumeric() {
        return WordClass::Punct;
    }
    match u32::from(c) {
        0x3005
        | 0x3007
        | 0x3021..=0x3029
        | 0x3038..=0x303B
        | 0x3400..=0x4DBF
        | 0x4E00..=0x9FFF
        | 0xF900..=0xFAFF
        | 0x20000..=0x3FFFF => WordClass::Han,
        0x3040..=0x309F => WordClass::Hiragana,
        0x30A0..=0x30FF | 0x31F0..=0x31FF | 0xFF66..=0xFF9F => WordClass::Katakana,
        0x1100..=0x11FF | 0x3130..=0x318F | 0xA960..=0xA97F | 0xAC00..=0xD7FF => WordClass::Hangul,
        _ => WordClass::Word,
    }
}

/// 字符 `c` 是否附着在前一个字符上，与其组成同一个字素：组合声调、元音附标、零宽连接符等。
///
/// 字母和数字不算，按各自的类别处理。附着的字符按词移动时属于其前一个字符的类别。
pub fn is_attached(c: char) -> bool {
    if c.is_ascii() || c.is_alphanumeric() {
        return false;
    }
    let mut pair = [b'a'; 5];
    let len = c.encode_utf8(&mut pair[1..]).len();
    std::str::from_utf8(&pair[..=len]).is_ok_and(|pair| pair.graphemes(true).nth(1).is_none())
}

/// 返回 `slice` 中第 `col` 列之前的字符所属的类别，附着的字符取其前一个字符的类别。
fn class_before(slice: RopeSlice<'_>, col: usize) -> WordClass {
    let base = slice.chars_at(col).reversed().find(|&c| !is_attached(c));
    base.map_or(WordClass::Punct, word_class)
}

/// 返回 `slice` 中第 `col` 列之前连续的 `class` 类字符的起始列，附着的字符随其前一个字符计入。
fn class_start(slice: RopeSlice<'_>, col: usize, class: WordClass) -> usize {
    let (mut start, mut at) = (col, col);
    for c in slice.chars_at(col).reversed() {
        at -= 1;
        if is_attached(c) {
            continue;
        }
        if word_class(c) != class {
            return start;
        }
        start = at;
    }
    at
}

/// 返回 `pos` 向左移动一个词后的位置：先跳过空白，再跳过同一类字符，停在词首。
///
/// 类别见 [`WordClass`]。跳过空白后紧邻的是单个标点、且标点左侧紧邻词时，连同该词一起跳过，
/// 停在词首。在行首时等同于 [`prev_grapheme`]，即跳到上一行行末。
pub fn prev_word(text: &impl Lines, pos: usize) -> usize {
    let (line, col) = text.pos_to_line_col(pos);

    if col == 0 {
        return prev_grapheme(text, pos);
    }

    let content = text.line_content(line);
    let slice = content.slice();
    let mut chars = slice.chars_at(col).reversed().peekable();
    let mut i = col;

    while chars
        .next_if(|&c| word_class(c) == WordClass::Space)
        .is_some()
    {
        i -= 1;
    }

    if let Some(&c) = chars.peek() {
        let mut class = class_before(slice, i);

        if class == WordClass::Punct && i >= 2 && !is_attached(c) {
            let beyond = class_before(slice, i - 1);
            if beyond.is_word() {
                i -= 1;
                class = beyond;
            }
        }

        i = class_start(slice, i, class);
    }

    text.line_start(line) + i
}

/// 返回 `pos` 向右移动一个词后的位置：先跳过空白，再跳过同一类字符，停在词尾。
///
/// 类别见 [`WordClass`]。跳过空白后紧邻的是单个标点、且标点右侧紧邻词时，连同该词一起跳过，
/// 停在词尾。行中其后只有空白时停在行末。在行末时等同于 [`next_grapheme`]，即跳到下一行行首。
pub fn next_word(text: &impl Lines, pos: usize) -> usize {
    let (line, col) = text.pos_to_line_col(pos);
    let content = text.line_content(line);
    let slice = content.slice();
    let len = slice.len_chars();

    if col >= len {
        return next_grapheme(text, pos);
    }

    let mut chars = slice.chars_at(col).peekable();
    let mut i = col;

    while chars
        .next_if(|&c| word_class(c) == WordClass::Space)
        .is_some()
    {
        i += 1;
    }

    if let Some(&c) = chars.peek() {
        let mut class = word_class(c);

        if class == WordClass::Punct && i + 1 < len {
            let beyond = word_class(slice.char(i + 1));
            if beyond.is_word() {
                chars.next();
                i += 1;
                class = beyond;
            }
        }

        while chars
            .next_if(|&c| word_class(c) == class || is_attached(c))
            .is_some()
        {
            i += 1;
        }
    }

    text.line_start(line) + i
}

/// 返回双击选词的位置范围 `(起点, 终点)`，终点不含。
///
/// 范围是包含 `pos` 的同类字符区间（类别见 [`WordClass`]）。`pos` 紧跟在词之后、且当前字符
/// 不属于词时，选中左侧的词。
pub fn word_at(text: &impl Lines, pos: usize) -> (usize, usize) {
    let (line, col) = text.pos_to_line_col(pos);
    let content = text.line_content(line);
    let slice = content.slice();
    let len = slice.len_chars();
    let base = text.line_start(line);

    if len == 0 {
        return (base, base);
    }

    let at_word_end = col > 0 && class_before(slice, col).is_word();
    let at = if col == len || (at_word_end && !word_class(slice.char(col)).is_word()) {
        col - 1
    } else {
        col
    };
    let class = class_before(slice, at + 1);
    let start = class_start(slice, at + 1, class);
    let after = slice
        .chars_at(at)
        .take_while(|&c| word_class(c) == class || is_attached(c))
        .count();

    (base + start, base + at + after)
}

/// 返回上下移动 `delta` 行后的（位置，目标显示列）。
///
/// `goal` 是连续上下移动时保持的目标显示列，为 `None` 时取 `pos` 当前的显示列。`delta` 为负时
/// 向上移动；越过首行得到位置 0，越过末行得到文本末尾。结果位置会移动到字素簇边界。
pub fn vertical(
    text: &impl Lines,
    pos: usize,
    delta: isize,
    goal: Option<usize>,
    layout: impl CellLayout,
) -> (usize, usize) {
    let (line, col) = text.pos_to_line_col(pos);
    let goal = goal.unwrap_or_else(|| layout.col_to_cell(text.line_content(line).slice(), col));
    let target = line as isize + delta;

    if target < 0 {
        return (0, goal);
    }

    let target = target as usize;

    if target >= text.line_count() {
        return (text.end_pos(), goal);
    }

    let col = layout.cell_to_col(text.line_content(target).slice(), goal);
    (
        snap_to_grapheme(text, text.line_col_to_pos(target, col)),
        goal,
    )
}

/// 返回「智能行首」的目标位置（`char` 偏移）。
///
/// 光标不在首个非空白字符时移到该字符；已在该字符时移到行首（第 0 列）。
pub fn smart_home(text: &impl Lines, pos: usize) -> usize {
    let (line, col) = text.pos_to_line_col(pos);
    let indent = leading_whitespace(text.line_content(line).slice());
    let start = text.line_start(line);

    if col == indent { start } else { start + indent }
}

/// 返回光标紧邻的括号及与之配对的另一半的位置（较小者在前）。
///
/// 依次检查光标左侧和右侧的字符，只认 `()`、`[]`、`{}` 三种，不区分字符串和注释中的括号。
/// 向前或向后最多扫描 `limit` 个字符，超出时返回 `None`。
pub fn matching_bracket(text: &impl Lines, pos: usize, limit: usize) -> Option<(usize, usize)> {
    matching_code_bracket(text, pos, limit, |_, _| false)
}

/// 同 [`matching_bracket`]，但注释和字符串中的括号只与同样位于其中的括号配对。
///
/// `quoted` 判断第几行第几列的括号是否位于注释或字符串中。
pub fn matching_code_bracket(
    text: &impl Lines,
    pos: usize,
    limit: usize,
    mut quoted: impl FnMut(usize, usize) -> bool,
) -> Option<(usize, usize)> {
    let (line, col) = text.pos_to_line_col(pos);
    let content = text.line_content(line);
    let slice = content.slice();
    let candidates = [col.checked_sub(1), (col < slice.len_chars()).then_some(col)];

    for at in candidates.into_iter().flatten() {
        let (open, close, forward) = match slice.char(at) {
            '(' => ('(', ')', true),
            '[' => ('[', ']', true),
            '{' => ('{', '}', true),
            ')' => ('(', ')', false),
            ']' => ('[', ']', false),
            '}' => ('{', '}', false),
            _ => continue,
        };
        let base = text.line_start(line);
        let start_quoted = quoted(line, at);
        let counts = |line, col| quoted(line, col) == start_quoted;

        let found = if forward {
            scan_forward(text, (line, at), (open, close), limit, counts)
        } else {
            scan_backward(text, (line, at), (open, close), limit, counts)
        };

        if let Some(other) = found {
            let here = base + at;
            return Some((here.min(other), here.max(other)));
        }
    }

    None
}

/// 返回从第 `line` 行第 `col` 列的左括号向后找到的配对右括号的位置。
///
/// 最多扫描 `limit` 个字符，每行的换行符也算一个，因此空行同样消耗预算；超出或找不到时返回
/// `None`。`counts` 判断一处括号是否参与配对。
fn scan_forward(
    text: &impl Lines,
    (line, col): (usize, usize),
    (open, close): (char, char),
    limit: usize,
    mut counts: impl FnMut(usize, usize) -> bool,
) -> Option<usize> {
    let (mut depth, mut budget) = (0i32, limit);

    for l in line..text.line_count() {
        budget = budget.checked_sub(1)?;
        let content = text.line_content(l);
        let skip = if l == line { col } else { 0 };

        for (i, c) in content.slice().chars_at(skip).enumerate() {
            budget = budget.checked_sub(1)?;
            if (c != open && c != close) || !counts(l, skip + i) {
                continue;
            }
            depth += if c == open { 1 } else { -1 };

            if depth == 0 {
                return Some(text.line_start(l) + skip + i);
            }
        }
    }

    None
}

/// 返回从第 `line` 行第 `col` 列的右括号向前找到的配对左括号的位置。
///
/// 预算和 `counts` 与 [`scan_forward`] 相同，超出或找不到时返回 `None`。
fn scan_backward(
    text: &impl Lines,
    (line, col): (usize, usize),
    (open, close): (char, char),
    limit: usize,
    mut counts: impl FnMut(usize, usize) -> bool,
) -> Option<usize> {
    let (mut depth, mut budget) = (0i32, limit);

    for l in (0..=line).rev() {
        budget = budget.checked_sub(1)?;
        let content = text.line_content(l);
        let slice = content.slice();
        let end = if l == line {
            col + 1
        } else {
            slice.len_chars()
        };

        for (i, c) in slice.chars_at(end).reversed().enumerate() {
            budget = budget.checked_sub(1)?;
            if (c != open && c != close) || !counts(l, end - 1 - i) {
                continue;
            }
            depth += if c == close { 1 } else { -1 };

            if depth == 0 {
                return Some(text.line_start(l) + end - 1 - i);
            }
        }
    }

    None
}

#[cfg(test)]
mod tests;
