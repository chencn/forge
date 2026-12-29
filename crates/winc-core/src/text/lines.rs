//! 行、列、显示列之间的换算，以及 rope 和按需读取的大文件共用的文本接口。
//!
//! [`Lines`] 是只读的行接口，位置用 `char` 偏移；[`EditBuffer`] 提供替换操作；
//! [`LineEnding`] 描述行尾风格，[`CellLayout`] 描述行内列与显示列的换算。

use std::ops::{ControlFlow, Range};

use super::Advance;
use ropey::{Rope, RopeSlice};
use unicode_width::UnicodeWidthChar;

/// 每行最多显示和高亮的字符数（字符）。
///
/// 更长的行（例如压缩过的 JS）只处理开头的这些字符。取自调参：该上限使超长行的绘制与词法分析
/// 开销有界，常见源代码的行远短于该长度，不受截断影响。
pub const MAX_LINE_CHARS: usize = 10_000;
/// 读取一行开头 [`MAX_LINE_CHARS`] 个字符所需的最大字节数（字节）。
///
/// UTF-8 单个字符最多占 4 字节（RFC 3629）。再多留 2 个字符的余量：读到的字符数超过
/// `MAX_LINE_CHARS` 时，即可判断这一行已被截断。
pub const MAX_LINE_BYTES: usize = (MAX_LINE_CHARS + 2) * 4;

/// 文件的行尾风格。
///
/// 读入时检测，新插入的换行使用同一风格，保存时原样写回。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LineEnding {
    /// LF（`\n`），Unix 风格。
    #[default]
    Lf,
    /// CRLF（`\r\n`），Windows 风格。
    CrLf,
    /// CR（`\r`），经典 Mac OS 风格。
    Cr,
}

impl LineEnding {
    /// 返回行尾对应的字符串（`\n`、`\r\n` 或 `\r`）。
    pub fn as_str(self) -> &'static str {
        match self {
            LineEnding::Lf => "\n",
            LineEnding::CrLf => "\r\n",
            LineEnding::Cr => "\r",
        }
    }

    /// 返回显示用的行尾名称（`LF`、`CRLF`、`CR`）。
    pub fn label(self) -> &'static str {
        match self {
            LineEnding::Lf => "LF",
            LineEnding::CrLf => "CRLF",
            LineEnding::Cr => "CR",
        }
    }

    /// 统计文本前 1000 行的行尾，返回出现次数最多的一种。
    ///
    /// 同一文件的行尾风格通常一致，因此只扫描前 1000 行，不遍历全文。1000 行取自调参，混有少量
    /// 其他行尾时仍能得出多数风格。没有换行符时返回 `LF`。
    pub fn detect(text: &Rope) -> LineEnding {
        let (mut lf, mut crlf, mut cr) = (0usize, 0usize, 0usize);

        for line in text.lines().take(1000) {
            match ending_of(line) {
                2 => crlf += 1,
                1 if line.byte(line.len_bytes() - 1) == b'\r' => cr += 1,
                1 => lf += 1,
                _ => {}
            }
        }

        pick_ending(lf, crlf, cr)
    }

    /// 统计字符串前 1000 个换行符（`\r\n`、`\r`、`\n`），返回出现次数最多的一种。
    ///
    /// 直接扫描 `text.as_bytes()`，无需构造 [`Rope`]。没有换行符时返回 `LF`。
    pub fn detect_str(text: &str) -> LineEnding {
        let (mut lf, mut crlf, mut cr) = (0usize, 0usize, 0usize);
        let bytes = text.as_bytes();
        let mut i = 0;

        while i < bytes.len() && lf + crlf + cr < 1000 {
            match bytes[i] {
                b'\r' => {
                    if bytes.get(i + 1) == Some(&b'\n') {
                        crlf += 1;
                        i += 1;
                    } else {
                        cr += 1;
                    }
                }
                b'\n' => lf += 1,
                _ => {}
            }
            i += 1;
        }

        pick_ending(lf, crlf, cr)
    }
}

/// 根据各类换行符的计数选出多数行尾风格；没有换行符或平局时偏向 `LF`。
fn pick_ending(lf: usize, crlf: usize, cr: usize) -> LineEnding {
    if crlf > lf && crlf >= cr {
        LineEnding::CrLf
    } else if cr > lf && cr > crlf {
        LineEnding::Cr
    } else {
        LineEnding::Lf
    }
}

/// 返回 `line` 末尾换行符占用的字符数（0、1 或 2）。
fn ending_of(line: RopeSlice<'_>) -> usize {
    let len = line.len_bytes();

    if len == 0 {
        return 0;
    }

    match line.byte(len - 1) {
        b'\n' if len >= 2 && line.byte(len - 2) == b'\r' => 2,
        b'\n' | b'\r' => 1,
        _ => 0,
    }
}

fn is_line_break(c: char) -> bool {
    matches!(
        c,
        '\n' | '\r' | '\x0b' | '\x0c' | '\u{0085}' | '\u{2028}' | '\u{2029}'
    )
}

/// 两段字符序列的长度，以及各换行符的位置与种类是否完全一致。
pub fn same_line_breaks(
    mut old: impl Iterator<Item = char>,
    mut new: impl Iterator<Item = char>,
) -> bool {
    loop {
        match (old.next(), new.next()) {
            (None, None) => return true,
            (Some(x), Some(y))
                if is_line_break(x) == is_line_break(y) && (!is_line_break(x) || x == y) => {}
            _ => return false,
        }
    }
}

/// 一行内容：借用 rope 中的文本，或持有从磁盘读出的副本（大文件）。
pub enum Line<'a> {
    /// 借用 rope 中的文本。
    Slice(RopeSlice<'a>),
    /// 从磁盘读出的副本（大文件）。
    Owned(String),
}

impl Line<'_> {
    /// 以 [`RopeSlice`] 的形式返回这一行的内容（不含换行符）。
    pub fn slice(&self) -> RopeSlice<'_> {
        match self {
            Line::Slice(slice) => *slice,
            Line::Owned(text) => RopeSlice::from(text.as_str()),
        }
    }
}

/// 按行只读访问的文本接口。
///
/// rope 和大文件都实现 `Lines`，光标移动、编辑、绘制和搜索只依赖该接口。位置是 `char` 偏移，
/// 行号、列号均从 0 起：第 `line` 行第 `col` 个字符的位置是 `line_start(line) + col`。
///
/// 只读打开的超长行文件例外：一行中超出可访问部分的字符仍占用位置，但光标无法到达。
pub trait Lines {
    /// 返回行数。
    ///
    /// 文本以换行符结尾时，末尾多出一个空行，光标可以停在该行。
    fn line_count(&self) -> usize;

    /// 返回第 `line` 行末尾的字节偏移（含换行符）。按需读取的文本返回 `None`。
    fn line_byte_end(&self, line: usize) -> Option<usize> {
        let _ = line;
        None
    }

    /// 返回第 `line` 行行首的位置；`line` 超过最后一行时按最后一行计算。
    fn line_start(&self, line: usize) -> usize;

    /// 返回 `pos` 所在的行号。
    fn line_of(&self, pos: usize) -> usize;

    /// 返回第 `line` 行的内容，不含换行符。
    fn line_content(&self, line: usize) -> Line<'_>;

    /// 返回第 `line` 行的开头部分，不含换行符。
    ///
    /// 结果至少包含前 `max_bytes` 字节，整行不足时为整行，截断处不切开字符。只需要行首（缩进、
    /// 开头的若干字符）时使用，按需读取的大文件因此不必读出整行；默认实现返回整行。
    fn line_prefix(&self, line: usize, max_bytes: usize) -> Line<'_> {
        let _ = max_bytes;
        self.line_content(line)
    }

    /// 返回位置区间 `from..to` 内的文本，包含其中的换行符。
    fn substring(&self, from: usize, to: usize) -> String;

    /// 返回文本末尾的位置，即文本的总字符数。
    fn end_pos(&self) -> usize;

    /// 返回第 `line` 行的字符数，不含换行符。
    fn line_len(&self, line: usize) -> usize {
        self.line_content(line).slice().len_chars()
    }

    /// 返回第 `line` 行行末（换行符之前）的位置。
    fn line_end(&self, line: usize) -> usize {
        self.line_start(line) + self.line_len(line)
    }

    /// 从第 `from` 行起依次对每一行调用 `f`，直到 `f` 返回 `Break` 或到达文本末尾。
    ///
    /// `f` 的参数依次为行号、行首位置和行内容。行内容最多取 `max_bytes` 字节，截断处不切开字符。
    /// `f` 返回 `Break` 时，返回该行的行号；遍历到末尾时返回 `None`。
    fn visit_lines(
        &self,
        from: usize,
        max_bytes: usize,
        mut f: impl FnMut(usize, usize, &str) -> ControlFlow<()>,
    ) -> Option<usize> {
        let mut text = String::new();

        for line in from..self.line_count() {
            text.clear();
            push_prefix(&mut text, self.line_content(line).slice(), max_bytes);

            if f(line, self.line_start(line), &text).is_break() {
                return Some(line);
            }
        }

        None
    }

    /// 同 [`Lines::visit_lines`]，但在按块顺序读取的大文件上允许按完整行块提前跳过。
    ///
    /// `skip_chunk` 收到当前块的起始行号、行首字符偏移以及若干以 `\n` 结尾的完整行文本；
    /// 返回 `Continue(true)` 时跳过整块，返回 `Continue(false)` 时逐行交出，返回 `Break(())` 时停止。
    fn visit_lines_filtered(
        &self,
        from: usize,
        max_bytes: usize,
        mut skip_chunk: impl FnMut(usize, usize, &str) -> ControlFlow<(), bool>,
        f: impl FnMut(usize, usize, &str) -> ControlFlow<()>,
    ) -> Option<usize> {
        let _ = &mut skip_chunk;
        self.visit_lines(from, max_bytes, f)
    }

    /// 同 [`Lines::visit_lines`]，但超过 `max_bytes` 字节的行不交出内容，以 `None` 表示。
    ///
    /// 供对超长行另有处理的调用方使用（如推算高亮状态时保持原状态），按需读取的大文件
    /// 因此无需读取和解码超长行。
    fn visit_short_lines(
        &self,
        from: usize,
        max_bytes: usize,
        mut f: impl FnMut(usize, usize, Option<&str>) -> ControlFlow<()>,
    ) -> Option<usize> {
        // 截断处不切开字符，多取 4 字节（UTF-8 字符的最大长度）后，超过 `max_bytes` 字节的行
        // 交出的内容必然长于 `max_bytes`。
        self.visit_lines(from, max_bytes.saturating_add(4), |line, start, content| {
            f(line, start, (content.len() <= max_bytes).then_some(content))
        })
    }

    /// 返回 `pos` 处的字符；行尾的换行符一律返回 `'\n'`，`pos` 不在文本范围内时返回 `None`。
    fn char_at(&self, pos: usize) -> Option<char> {
        if pos >= self.end_pos() {
            return None;
        }

        let line = self.line_of(pos);
        let col = pos - self.line_start(line);
        Some(
            self.line_content(line)
                .slice()
                .get_char(col)
                .unwrap_or('\n'),
        )
    }

    /// 返回第 `line` 行的位置范围，包含行尾换行符；用于选中整行和复制整行。
    fn line_span(&self, line: usize) -> Range<usize> {
        let start = self.line_start(line);
        let end = if line + 1 < self.line_count() {
            self.line_start(line + 1)
        } else {
            self.end_pos()
        };
        start..end
    }

    /// 把位置转换为（行号，列号）；`pos` 超过文本末尾时按末尾计算。
    fn pos_to_line_col(&self, pos: usize) -> (usize, usize) {
        let pos = pos.min(self.end_pos());
        let line = self.line_of(pos);
        let col = (pos - self.line_start(line)).min(self.line_len(line));
        (line, col)
    }

    /// 返回位置范围 `range` 跨过的行数，用于状态栏显示选中了几行。
    ///
    /// 止于行首的范围不计入那一行：选中几个整行时，选区停在下一行的行首。空范围算一行。
    fn lines_spanned(&self, range: Range<usize>) -> usize {
        let first = self.line_of(range.start.min(self.end_pos()));
        let (last, col) = self.pos_to_line_col(range.end);
        last.saturating_sub(first) + usize::from(col > 0 || last <= first)
    }

    /// 把（行号，列号）转换为位置；行号超过末行时取末行，列号超过行长时取行末。
    fn line_col_to_pos(&self, line: usize, col: usize) -> usize {
        let line = line.min(self.line_count() - 1);
        self.line_start(line) + col.min(self.line_len(line))
    }
}

/// 可修改的文本。
///
/// 编辑事务通过该 trait 应用到 rope 或大文件上。
pub trait EditBuffer {
    /// 删除从 `start` 起的 `removed` 个字符，再在 `start` 处插入 `inserted`。
    ///
    /// # Panics
    ///
    /// 实现方（例如 `Rope`）在 `start + removed` 超过字符数时 panic；`removed` 为 0 且
    /// `inserted` 非空时，`start` 超过字符数同样 panic。
    fn replace(&mut self, start: usize, removed: usize, inserted: &str);

    /// 依次应用 `changes` 中的每一处修改，结果为逐处调用 [`Self::replace`] 后的文本。
    ///
    /// 每一项是起点、删除的字符数和插入的文字，起点是应用之前各项修改后的位置。默认实现逐处
    /// 调用 [`Self::replace`]；逐处修改代价高的实现（大文件的片段表）可以一次完成全部修改。
    fn replace_each(&mut self, changes: &[(usize, usize, &str)]) {
        for &(start, removed, inserted) in changes {
            self.replace(start, removed, inserted);
        }
    }
}

impl Lines for Rope {
    fn line_byte_end(&self, line: usize) -> Option<usize> {
        Some(self.line_to_byte(line.saturating_add(1).min(self.len_lines())))
    }

    fn line_count(&self) -> usize {
        self.len_lines()
    }

    fn line_start(&self, line: usize) -> usize {
        self.line_to_char(line.min(self.len_lines() - 1))
    }

    fn line_of(&self, pos: usize) -> usize {
        self.char_to_line(pos.min(self.len_chars()))
    }

    fn line_content(&self, line: usize) -> Line<'_> {
        Line::Slice(line_slice(self, line))
    }

    fn substring(&self, from: usize, to: usize) -> String {
        let to = to.min(self.len_chars());
        self.slice(from.min(to)..to).to_string()
    }

    fn end_pos(&self) -> usize {
        self.len_chars()
    }

    fn line_len(&self, line: usize) -> usize {
        let slice = self.line(line);
        slice.len_chars() - ending_of(slice)
    }

    fn visit_lines(
        &self,
        from: usize,
        max_bytes: usize,
        mut f: impl FnMut(usize, usize, &str) -> ControlFlow<()>,
    ) -> Option<usize> {
        if from >= self.len_lines() {
            return None;
        }

        let mut text = String::new();
        let mut start = self.line_start(from);

        for (index, line) in self.lines_at(from).enumerate() {
            let content = if let Some(s) = line.as_str() {
                &s[..s.floor_char_boundary(max_bytes)]
            } else {
                text.clear();
                push_prefix(&mut text, line, max_bytes);
                &text
            };
            let content = content.trim_end_matches(['\r', '\n']);

            if f(from + index, start, content).is_break() {
                return Some(from + index);
            }

            start += line.len_chars();
        }

        None
    }

    fn char_at(&self, pos: usize) -> Option<char> {
        self.get_char(pos)
    }
}

impl EditBuffer for Rope {
    fn replace(&mut self, start: usize, removed: usize, inserted: &str) {
        if removed > 0 {
            self.remove(start..start + removed);
        }

        if !inserted.is_empty() {
            self.insert(start, inserted);
        }
    }
}

/// 把 `slice` 追加到 `out`，使 `out` 的长度不超过 `max_bytes`（字节），截断处不切开字符。
fn push_prefix(out: &mut String, slice: RopeSlice<'_>, max_bytes: usize) {
    for chunk in slice.chunks() {
        let room = max_bytes.saturating_sub(out.len());

        if chunk.len() <= room {
            out.push_str(chunk);
            continue;
        }

        let mut cut = room;

        while !chunk.is_char_boundary(cut) {
            cut -= 1;
        }

        out.push_str(&chunk[..cut]);
        break;
    }
}

/// 返回 rope 中第 `line` 行去掉换行符后的切片。
///
/// # Panics
///
/// `line` 不小于 rope 的行数时 panic。
pub fn line_slice(text: &Rope, line: usize) -> RopeSlice<'_> {
    let slice = text.line(line);
    slice.slice(..slice.len_chars() - ending_of(slice))
}

/// 控制字符显示为标签时最多占用的显示列数（列）。
///
/// [`control_label`] 返回的全部 ASCII 缩写均为 2 或 3 个字符，最大值为 3。
pub const MAX_CONTROL_CELLS: usize = 3;

/// 返回控制字符 `c` 显示为标签时的 ASCII 缩写；非控制字符及制表符、换行符返回 `None`。
///
/// 覆盖 C0 控制字符（`\t`、`\n`、`\r` 除外）、`DEL`（U+007F）和 C1 控制字符（U+0080–U+009F）。
pub fn control_label(c: char) -> Option<&'static str> {
    const C0: [Option<&str>; 32] = [
        Some("NUL"),
        Some("SOH"),
        Some("STX"),
        Some("ETX"),
        Some("EOT"),
        Some("ENQ"),
        Some("ACK"),
        Some("BEL"),
        Some("BS"),
        None,
        None,
        Some("VT"),
        Some("FF"),
        None,
        Some("SO"),
        Some("SI"),
        Some("DLE"),
        Some("DC1"),
        Some("DC2"),
        Some("DC3"),
        Some("DC4"),
        Some("NAK"),
        Some("SYN"),
        Some("ETB"),
        Some("CAN"),
        Some("EM"),
        Some("SUB"),
        Some("ESC"),
        Some("FS"),
        Some("GS"),
        Some("RS"),
        Some("US"),
    ];
    const C1: [&str; 32] = [
        "PAD", "HOP", "BPH", "NBH", "IND", "NEL", "SSA", "ESA", "HTS", "HTJ", "VTS", "PLD", "PLU",
        "RI", "SS2", "SS3", "DCS", "PU1", "PU2", "STS", "CCH", "MW", "SPA", "EPA", "SOS", "SGC",
        "SCI", "CSI", "ST", "OSC", "PM", "APC",
    ];
    match c as u32 {
        code @ 0x00..=0x1F => C0[code as usize],
        0x7F => Some("DEL"),
        code @ 0x80..=0x9F => Some(C1[(code - 0x80) as usize]),
        _ => None,
    }
}

/// 测宽与断行的列宽规则：制表位宽度，以及是否把控制字符按标签宽度计入显示列。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CellRule {
    /// 制表位宽度（显示列）。
    pub tab_width: usize,
    /// 为真时控制字符按 [`control_label`] 的字符数计宽，为假时占 0 列。
    pub controls: bool,
    /// 宽字符的水平步进。
    pub advance: Advance,
}

impl CellRule {
    /// 返回制表位宽度为 `tab_width`、控制字符按 `controls` 计宽的规则。
    pub const fn new(tab_width: usize, controls: bool) -> Self {
        Self {
            tab_width,
            advance: Advance::GRID,
            controls,
        }
    }

    /// 返回制表位宽度为 `tab_width`、控制字符占 0 列的规则。
    pub const fn plain(tab_width: usize) -> Self {
        Self {
            tab_width,
            advance: Advance::GRID,
            controls: false,
        }
    }

    /// 指定宽字符的水平步进，保留逻辑列宽规则。
    pub const fn with_advance(mut self, advance: Advance) -> Self {
        self.advance = advance;
        self
    }

    /// 单个字符（含制表符、宽字符和按标签显示的控制字符）最多占用的显示列数（显示列）。
    pub const fn max_cell_step(self) -> usize {
        let non_tab = if self.controls { MAX_CONTROL_CELLS } else { 2 };
        if self.tab_width > non_tab {
            self.tab_width
        } else {
            non_tab
        }
    }
}

impl From<usize> for CellRule {
    fn from(tab_width: usize) -> Self {
        Self::plain(tab_width)
    }
}

/// 返回字符 `c` 从显示列 `cell` 起占用的显示列数。
///
/// 制表符补齐到下一个制表位；控制字符按 `rule.controls` 计宽或返回 0；其余没有显示宽度的字符
/// 返回 0。
///
/// # Panics
///
/// `c` 是制表符且 `rule.tab_width` 为 0 时 panic。
#[inline(always)]
pub fn char_cells(c: char, cell: usize, rule: impl Into<CellRule>) -> usize {
    let rule = rule.into();
    match c {
        '\t' => rule.tab_width - cell % rule.tab_width,
        // 可打印 ASCII 字符占 1 个显示列，无需查 Unicode 宽度表。断行与测宽都逐字符调用本函数，
        // 该分支随调用方内联，查表放在单独的函数中。
        ' '..='~' => 1,
        _ => table_cells(c, rule.controls),
    }
}

/// 按规则返回非可打印 ASCII 字符 `c` 占的显示列数；没有显示宽度的字符返回 0。
#[inline(never)]
fn table_cells(c: char, controls: bool) -> usize {
    if controls && let Some(label) = control_label(c) {
        return label.len();
    }
    c.width().unwrap_or(0)
}

/// 计算显示列时保存的前两个字符，用于判断其后的字符是否属于 emoji 序列。
///
/// 一个 emoji 序列（见 [`winc_emoji::joined`]）占 2 列：序列的后续字符不占列；变体选择符 16、
/// 肤色修饰符接在占 1 列的符号之后，或键帽接在数字之后时占 1 列，补足 2 列。从行中间开始计算时用
/// [`Behind::after`] 给出该位置之前的两个字符，结果与从行首计算相同。
#[derive(Debug, Clone, Copy, Default)]
pub struct Behind {
    /// 前面第二个字符。
    earlier: Option<char>,
    /// 前一个字符。
    previous: Option<char>,
}

impl Behind {
    /// 返回位于 `earlier`、`previous` 两个字符之后的状态；行首或只有一个字符时为 `None`。
    pub fn after(earlier: Option<char>, previous: Option<char>) -> Self {
        Self { earlier, previous }
    }

    /// 返回 `chars` 中第 `index` 个字符之前的状态。
    pub fn before(chars: &[char], index: usize) -> Self {
        let at = |back: usize| index.checked_sub(back).and_then(|i| chars.get(i)).copied();
        Self::after(at(2), at(1))
    }

    /// 记录字符 `c` 而不计算其列数，供自行计算 ASCII 字符宽度的调用方使用。
    #[inline]
    pub fn pass(&mut self, c: char) {
        self.earlier = self.previous;
        self.previous = Some(c);
    }

    /// 返回字符 `c` 从显示列 `cell` 起占用的显示列数，并记下 `c`。
    ///
    /// # Panics
    ///
    /// `c` 是制表符且 `rule.tab_width` 为 0 时 panic。
    #[inline(always)]
    pub fn cells(&mut self, c: char, cell: usize, rule: impl Into<CellRule>) -> usize {
        let rule = rule.into();
        let width = match c {
            '\t' => rule.tab_width - cell % rule.tab_width,
            // 可打印 ASCII 字符占 1 个显示列，不属于任何序列。
            ' '..='~' => 1,
            _ => self.wide(c, rule.controls),
        };
        self.earlier = self.previous;
        self.previous = Some(c);
        width
    }

    /// 返回非可打印 ASCII 字符 `c` 占的显示列数，见 [`Behind`]。
    #[inline(never)]
    fn wide(&self, c: char, controls: bool) -> usize {
        if controls && let Some(label) = control_label(c) {
            return label.len();
        }
        if !winc_emoji::joined((self.earlier, self.previous), c) {
            return table_cells(c, false);
        }
        // 选择符、修饰符接在占 1 列的符号之后时补 1 列；经连接符并入的符号不占列，不再补。ASCII
        // 字符只在组成键帽时按 emoji 显示，由键帽补 1 列。
        let narrow = |p: char| table_cells(p, false) == 1 && self.earlier != Some(winc_emoji::ZWJ);
        let widens = match c {
            winc_emoji::KEYCAP => true,
            winc_emoji::VS16 => self.previous.is_some_and(|p| !p.is_ascii() && narrow(p)),
            c => winc_emoji::modifier(c) && self.previous.is_some_and(narrow),
        };
        usize::from(widens)
    }
}

/// 返回 `chars` 的首字符及其后属于同一 emoji 序列的字符从显示列 `cell` 起占的显示列数；
/// `chars` 为空时返回 0。
///
/// 用于块状光标和按列选择：`❤` 加变体选择符占 2 列。
///
/// # Panics
///
/// 开头的字符是制表符且 `rule.tab_width` 为 0 时 panic。
pub fn sequence_cells(
    chars: impl IntoIterator<Item = char>,
    cell: usize,
    rule: impl Into<CellRule>,
) -> usize {
    let rule = rule.into();
    let mut chars = chars.into_iter();
    let Some(base) = chars.next() else {
        return 0;
    };
    let mut behind = Behind::default();
    let mut width = behind.cells(base, cell, rule);
    let mut previous = base;
    for c in chars {
        let pair = winc_emoji::regional(previous) && winc_emoji::regional(c) && width == 1;
        if !pair && !winc_emoji::joined((behind.earlier, behind.previous), c) {
            break;
        }
        width += behind.cells(c, cell + width, rule);
        previous = c;
    }
    width
}

/// 返回 `chars` 从显示列 `start` 起依次排下之后到达的显示列，emoji 序列按合成后的宽度计。
///
/// # Panics
///
/// `chars` 中含制表符且 `rule.tab_width` 为 0 时 panic。
pub fn text_cells(
    chars: impl IntoIterator<Item = char>,
    start: usize,
    rule: impl Into<CellRule>,
) -> usize {
    let rule = rule.into();
    let mut behind = Behind::default();
    chars
        .into_iter()
        .fold(start, |cell, c| cell + behind.cells(c, cell, rule))
}

/// 返回 `line` 前 `col` 个字符占用的显示宽度（显示列数）。
///
/// # Panics
///
/// `line` 的前 `col` 个字符中含制表符且 `rule.tab_width` 为 0 时 panic。
pub fn col_to_cell(line: RopeSlice<'_>, col: usize, rule: impl Into<CellRule>) -> usize {
    text_cells(line.chars().take(col), 0, rule)
}

/// 返回 `chars` 从显示列 `start` 起依次排下之后到达的显示列。
///
/// 制表符排到下一个制表位，宽字符占 2 个显示列。自动换行时后续各段从缩进处起排，`start` 即为
/// 缩进宽度；第一段从行首起排，`start` 为 0。
///
/// # Panics
///
/// `chars` 中含制表符且 `rule.tab_width` 为 0 时 panic。
pub fn slice_cells(chars: &[char], start: usize, rule: impl Into<CellRule>) -> usize {
    text_cells(chars.iter().copied(), start, rule)
}

/// 返回 `chars` 中每个字符起始处的显示列，共 `chars.len() + 1` 项。
///
/// 第 `i` 项是前 `i` 个字符排下之后到达的显示列，末项为全部字符排下之后的显示列。同一行内
/// 需要换算多个位置（查找结果、选区）时，先计算整张表，每个位置再各查表一次。
///
/// # Panics
///
/// `chars` 中含制表符且 `rule.tab_width` 为 0 时 panic。
pub fn prefix_cells(chars: &[char], rule: impl Into<CellRule>) -> Vec<usize> {
    let rule = rule.into();
    if chars.iter().all(|c| (' '..='~').contains(c)) {
        return (0..=chars.len()).collect();
    }
    let mut cell = 0;
    let mut behind = Behind::default();
    let mut out = Vec::with_capacity(chars.len() + 1);
    out.push(0);
    for &c in chars {
        cell += behind.cells(c, cell, rule);
        out.push(cell);
    }
    out
}

/// 行内列与显示列的换算方式。
///
/// [`CellRule`] 与 `usize` 的实现按 [`col_to_cell`] 换算；CSV、TSV 按列对齐时使用 [`Aligned`]。
pub trait CellLayout {
    /// 返回 `line` 前 `col` 个字符占用的显示宽度（显示列数）。
    fn col_to_cell(&self, line: RopeSlice<'_>, col: usize) -> usize;
    /// 把显示列 `cell` 转换为 `line` 的行内列；落在字符中间时取距离更近的一侧。
    fn cell_to_col(&self, line: RopeSlice<'_>, cell: usize) -> usize;
}

impl CellLayout for CellRule {
    fn col_to_cell(&self, line: RopeSlice<'_>, col: usize) -> usize {
        col_to_cell(line, col, *self)
    }

    fn cell_to_col(&self, line: RopeSlice<'_>, cell: usize) -> usize {
        cell_to_col(line, cell, *self)
    }
}

impl CellLayout for usize {
    fn col_to_cell(&self, line: RopeSlice<'_>, col: usize) -> usize {
        col_to_cell(line, col, *self)
    }

    fn cell_to_col(&self, line: RopeSlice<'_>, cell: usize) -> usize {
        cell_to_col(line, cell, *self)
    }
}

/// 按分隔符分列（CSV 的逗号、TSV 的制表符）时各列的起始显示列。
///
/// 只影响显示，不改动文本。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Columns {
    /// 分隔各列的字符，例如 CSV 的 `,` 和 TSV 的制表符。
    pub separator: char,
    /// 各列的起始显示列：第 `i` 列从 `starts[i]` 开始，`starts[0]` 为 0。
    ///
    /// 超出 `starts` 的列紧接在分隔符之后绘制。
    pub starts: Vec<usize>,
}

/// 逐字符切分表格（CSV、TSV）的字段，列宽、对齐和着色共用。
///
/// 引号内的分隔符不分列，`"a, b"` 是一个字段。以引号开头的字段可以含有换行，换行后的文字仍属于
/// 该字段，见 [`Fields::open`]。
#[derive(Debug, Clone, Copy)]
pub struct Fields {
    /// 当前字段的序号，从 0 起。
    pub field: usize,
    /// 是否在引号内。
    quoted: bool,
    /// 当前字段是否还没有字符。
    empty: bool,
    /// 当前字段是否以引号开头。
    enclosed: bool,
}

impl Fields {
    /// 从一行的开头起切分。`open` 是这一行开头所在的引号内字段的序号，行首不在引号内时为 `None`。
    pub fn new(open: Option<usize>) -> Fields {
        Fields {
            field: open.unwrap_or(0),
            quoted: open.is_some(),
            empty: open.is_none(),
            enclosed: open.is_some(),
        }
    }

    /// 读入一个字符，返回它是否为结束当前字段的分隔符。是则 `field` 已改为下一个字段。
    pub fn separates(&mut self, c: char, separator: char) -> bool {
        if c == separator && !self.quoted {
            *self = Fields {
                field: self.field + 1,
                ..Fields::new(None)
            };
            return true;
        }
        if c == '"' {
            self.quoted = !self.quoted;
            self.enclosed |= self.empty;
        }
        self.empty = false;
        false
    }

    /// 在此处换行时，下一行开头所在的引号内字段的序号，换行结束整行时为 `None`。
    pub fn open(&self) -> Option<usize> {
        (self.quoted && self.enclosed).then_some(self.field)
    }
}

/// 相邻两列之间的最小空隙（显示列）。
///
/// 取能分开相邻两列内容的最小值 1：为 0 时相邻列的内容连在一起，取值更大则占用更多水平空间。
const COLUMN_GAP: usize = 1;

/// 按列对齐时一列最多占用的宽度（显示列，不含分隔符和空隙）。
///
/// 取 32：编辑区宽 80 个显示列时，至少能并排显示两列（每列连同分隔符和空隙占 34 列）。更宽的
/// 字段只推后同一行中其后的各列，不改变其他行的对齐。
pub const MAX_COLUMN_WIDTH: usize = 32;

impl Columns {
    /// 根据文本内容计算各列的起始显示列。
    ///
    /// 每列的宽度取该列所有字段中最宽者，不超过 [`MAX_COLUMN_WIDTH`]，再加上分隔符（1 个显示列）
    /// 和 `COLUMN_GAP`。引号内的分隔符不分列，`"a, b"` 是一个字段。
    ///
    /// `chunks` 是整个文件的文本，按段给出（例如 rope 的 `chunks()`），整体只遍历一遍。
    pub fn measure<'a>(
        separator: char,
        chunks: impl IntoIterator<Item = &'a str>,
        rule: impl Into<CellRule>,
    ) -> Columns {
        ColumnWidths::measure(separator, chunks, rule).columns()
    }

    /// 计算 `line` 前 `limit` 个字符的排布，写入调用方给出的缓冲区（先清空）。
    ///
    /// `cells` 依次是每个字符起始处的显示列，末尾多一项，为这些字符绘制结束处的显示列；`fields`
    /// 依次是每个字符所属的字段序号（从 0 起）。分隔符属于其前面的字段，其后的字符从下一列的
    /// 起始显示列开始。`open` 见 [`Fields::new`]，不为 `None` 时这一行从该字段所在的列开始。
    ///
    /// 缓冲区由调用方复用：每帧绘制都要为每个可见行计算一次，复用后无需逐行分配内存。
    pub fn layout(
        &self,
        (line, open): (RopeSlice<'_>, Option<usize>),
        rule: impl Into<CellRule>,
        limit: usize,
        cells: &mut Vec<usize>,
        mut fields: Option<&mut Vec<usize>>,
    ) {
        let rule = rule.into();
        cells.clear();
        if let Some(fields) = fields.as_deref_mut() {
            fields.clear();
        }
        let mut at = Fields::new(open);
        let mut cell = open.map_or(0, |field| self.starts.get(field).copied().unwrap_or(0));
        let mut behind = Behind::default();
        for c in line.chars().take(limit) {
            cells.push(cell);
            if let Some(fields) = fields.as_deref_mut() {
                fields.push(at.field);
            }
            if at.separates(c, self.separator) {
                cell += 1;
                if let Some(&start) = self.starts.get(at.field) {
                    cell = cell.max(start);
                }
            } else {
                cell += behind.cells(c, cell, rule);
            }
        }
        cells.push(cell);
    }
}

/// 逐个字段调用 `f(字段序号, 显示宽度)`，字段序号从 0 起。
///
/// 分隔符结束当前字段，其宽度不计入字段。换行（`\n`、`\r`）开始新的一行，引号内的字段含有换行时
/// 每一行各算一次宽度。`open` 见 [`Fields::new`]，返回 `chunks` 之后的一行的 `open`。
fn for_each_field<'a>(
    open: Option<usize>,
    chunks: impl IntoIterator<Item = &'a str>,
    separator: char,
    rule: CellRule,
    mut f: impl FnMut(usize, usize),
) -> Option<usize> {
    let (mut at, mut width) = (Fields::new(open), 0);
    for chunk in chunks {
        // ASCII 字节无需解码和查宽度表：0x20 至 0x7E 的可打印字符占 1 个显示列，其余控制字符按
        // `rule` 计宽（制表符和换行在下面单独处理）。
        for (i, &b) in chunk.as_bytes().iter().enumerate() {
            if b >= 0x80 {
                // 只处理多字节字符的首字节（0xC0 及以上），续字节（0x80 至 0xBF）跳过。
                if b >= 0xC0
                    && let Some(c) = chunk[i..].chars().next()
                {
                    let field = at.field;
                    if at.separates(c, separator) {
                        f(field, width);
                        width = 0;
                    } else {
                        // 序列中的字符按它前面的两个字符计（键帽之前是 ASCII 数字）。
                        let mut back = chunk[..i].chars().rev();
                        let (previous, earlier) = (back.next(), back.next());
                        width += Behind::after(earlier, previous).cells(c, width, rule);
                    }
                }
                continue;
            }
            let c = b as char;
            if c == '\n' || c == '\r' {
                f(at.field, width);
                (at, width) = (Fields::new(at.open()), 0);
                continue;
            }
            let field = at.field;
            if at.separates(c, separator) {
                f(field, width);
                width = 0;
            } else if c == '\t' {
                width += char_cells(c, width, rule);
            } else if (0x20..=0x7E).contains(&b) {
                width += 1;
            } else if rule.controls
                && let Some(label) = control_label(c)
            {
                width += label.len();
            }
        }
    }
    f(at.field, width);
    at.open()
}

/// 按列对齐时各列的最大宽度，可以随改动增量更新，输入时不必重新测量整个文件。
///
/// 每列记录最宽字段的宽度，以及同为最宽的字段个数。改动后先计入新文字中的字段，再减去旧文字
/// 中的字段；某一列最宽的字段全部被删除时无法得知次宽字段的宽度，此时
/// [`ColumnWidths::update`] 返回 `false`，由调用方重新测量。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColumnWidths {
    /// 分隔各列的字符。
    pub separator: char,
    /// 列宽计算规则。
    pub rule: CellRule,
    /// 各列最宽的字段的显示宽度。
    widths: Vec<usize>,
    /// 各列中宽度等于该列最大宽度的字段个数。
    holders: Vec<usize>,
}

impl ColumnWidths {
    /// 测量 `chunks`（整个文件的文本，按段给出）各列的宽度，规则同 [`Columns::measure`]。
    pub fn measure<'a>(
        separator: char,
        chunks: impl IntoIterator<Item = &'a str>,
        rule: impl Into<CellRule>,
    ) -> ColumnWidths {
        let mut widths = ColumnWidths {
            separator,
            rule: rule.into(),
            widths: Vec::new(),
            holders: Vec::new(),
        };
        widths.add(None, chunks);
        widths
    }

    /// 把文字 `removed` 替换为 `inserted` 后更新各列宽度。
    ///
    /// 两段都必须是完整的行：从行首开始，到换行或文件末尾结束。`open` 是两段的第一行开头所在的
    /// 引号内字段，见 [`Fields::new`]。
    ///
    /// 某一列最宽的字段全部被删除，或改动使其后的行进入或离开引号时，结果不再准确，返回 `false`，
    /// 调用方应重新测量整个文件。
    pub fn update<'a, 'b>(
        &mut self,
        open: Option<usize>,
        removed: impl IntoIterator<Item = &'a str>,
        inserted: impl IntoIterator<Item = &'b str>,
    ) -> bool {
        let after = self.add(open, inserted);
        let (widths, holders) = (&self.widths, &mut self.holders);
        let mut exact = true;
        let before = for_each_field(open, removed, self.separator, self.rule, |field, width| {
            if widths.get(field) == Some(&width) {
                holders[field] = holders[field].saturating_sub(1);
                exact &= holders[field] > 0;
            }
        });
        exact && before == after
    }

    fn add<'a>(
        &mut self,
        open: Option<usize>,
        chunks: impl IntoIterator<Item = &'a str>,
    ) -> Option<usize> {
        let (widths, holders) = (&mut self.widths, &mut self.holders);
        for_each_field(open, chunks, self.separator, self.rule, |field, width| {
            if field >= widths.len() {
                widths.resize(field + 1, 0);
                holders.resize(field + 1, 0);
            }
            if width > widths[field] {
                (widths[field], holders[field]) = (width, 1);
            } else if width == widths[field] {
                holders[field] += 1;
            }
        })
    }

    /// 各列的起始显示列；列宽不超过 [`MAX_COLUMN_WIDTH`]。
    pub fn columns(&self) -> Columns {
        let mut starts = Vec::with_capacity(self.widths.len().max(1));
        let mut at = 0;
        for width in &self.widths {
            starts.push(at);
            // 分隔符占 1 个显示列，之后再留出 `COLUMN_GAP` 的空隙。
            at += width.min(&MAX_COLUMN_WIDTH) + 1 + COLUMN_GAP;
        }
        if starts.is_empty() {
            starts.push(0);
        }
        Columns {
            separator: self.separator,
            starts,
        }
    }
}

/// 按列对齐的显示列换算：分隔符之后的字符从下一列的起始显示列开始绘制。
#[derive(Debug, Clone, Copy)]
pub struct Aligned<'a> {
    /// 各列的起始显示列。
    pub columns: &'a Columns,
    /// 列宽计算规则。
    pub rule: CellRule,
    /// 要换算的行开头所在的引号内字段，见 [`Fields::new`]。
    pub open: Option<usize>,
}

impl CellLayout for Aligned<'_> {
    fn col_to_cell(&self, line: RopeSlice<'_>, col: usize) -> usize {
        let mut cells = Vec::new();
        self.columns
            .layout((line, self.open), self.rule, col, &mut cells, None);
        cells[cells.len() - 1]
    }

    fn cell_to_col(&self, line: RopeSlice<'_>, cell: usize) -> usize {
        let mut cells = Vec::new();
        self.columns
            .layout((line, self.open), self.rule, usize::MAX, &mut cells, None);
        nearest_col(&cells, cell)
    }
}

/// 返回 `positions` 中距离显示列 `cell` 最近的字符边界（行内列）。
///
/// `positions` 是每个字符的起始显示列，末项是行尾所在的显示列。
///
/// # Panics
///
/// `positions` 为空时，debug 构建因减法溢出而 panic。
pub(crate) fn nearest_col(positions: &[usize], cell: usize) -> usize {
    let last = positions.len() - 1;
    let after = positions.partition_point(|&p| p <= cell);
    if after == 0 {
        return 0;
    }
    if after > last {
        return last;
    }
    let (left, right) = (positions[after - 1], positions[after]);
    if cell - left > (right - left) / 2 {
        after
    } else {
        after - 1
    }
}

/// 把显示列 `target` 转换为行内列；落在宽字符或制表符中间时取距离更近的一侧。
///
/// # Panics
///
/// 在到达目标列之前遇到制表符且 `rule.tab_width` 为 0 时 panic。
pub fn cell_to_col(line: RopeSlice<'_>, target: usize, rule: impl Into<CellRule>) -> usize {
    let rule = rule.into();
    let mut cell = 0;
    let mut behind = Behind::default();

    for (col, c) in line.chars().enumerate() {
        let width = behind.cells(c, cell, rule);

        if cell + width > target {
            return if target - cell > width / 2 {
                col + 1
            } else {
                col
            };
        }

        cell += width;
    }

    line.len_chars()
}

/// 返回行首空白（空格和制表符）的字符数。
pub fn leading_whitespace(line: RopeSlice<'_>) -> usize {
    line.chars().take_while(|&c| c == ' ' || c == '\t').count()
}

/// 返回行首缩进的显示宽度（显示列数）。
///
/// # Panics
///
/// 行首含制表符且 `tab_width` 为 0 时 panic。
pub fn indent_cells(line: RopeSlice<'_>, tab_width: usize) -> usize {
    col_to_cell(line, leading_whitespace(line), CellRule::plain(tab_width))
}

/// 是否整行只由空格和制表符组成。
pub fn is_blank(line: RopeSlice<'_>) -> bool {
    line.chars().all(|c| c == ' ' || c == '\t')
}

/// 是否 `slice` 以 `prefix` 开头；逐字符比较，不分配内存。
pub fn starts_with(slice: RopeSlice<'_>, prefix: &str) -> bool {
    let mut chars = slice.chars();
    prefix.chars().all(|p| chars.next() == Some(p))
}

#[cfg(test)]
mod tests;
