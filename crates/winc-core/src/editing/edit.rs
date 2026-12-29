//! 编辑事务与撤销栈，以及生成事务的各种编辑操作。
//!
//! 编辑操作（输入、删除、缩进、移动行等）只读文本，返回一个 [`Transaction`]，由调用方应用到
//! 文本，再交给 [`History`] 记录。撤销时按相反顺序逐条撤回事务中的修改：删去插入的文本，
//! 恢复删除的文本。

mod history;
mod rebase;

pub use history::*;

use std::cell::RefCell;
use std::time::{Duration, Instant};

use ropey::RopeSlice;

use crate::editing::movement;
use crate::editing::selection::Selection;
use crate::text::{self, EditBuffer, Lines};

/// 一处修改：在 `start` 处删除 `removed`，再插入 `inserted`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// 修改的起点（位置，从 0 起的 `char` 偏移）。
    pub start: usize,
    /// 被删除的文本。
    pub removed: String,
    /// 插入的文本。
    pub inserted: String,
}

impl Change {
    /// 应用这条修改：在 `start` 处删除 `removed` 并插入 `inserted`。
    pub fn apply(&self, text: &mut impl EditBuffer) {
        text.replace(self.start, self.removed.chars().count(), &self.inserted);
    }

    /// 撤回这条修改：在 `start` 处删除 `inserted` 并放回 `removed`。
    fn revert(&self, text: &mut impl EditBuffer) {
        text.replace(self.start, self.inserted.chars().count(), &self.removed);
    }
}

/// 撤销单元的类别，决定相邻的编辑能否合并成一个撤销单元。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditKind {
    /// 连续键入的单个字符，可以和上一次合并成一个撤销单元。
    Typing,
    /// 连续删除（退格、向后删除，无选区）：删除的文字首尾相接、不跨行时可以和上一次合并成一个
    /// 撤销单元。
    Deleting,
    /// 其他编辑，各自是独立的撤销单元。
    Other,
    /// 整体换成了另一份文本：事务不记录修改的文字，撤销、重做时由调用方换回自己保存的文本（见
    /// [`Restored::replaced`]）。总是独立的撤销单元。
    Replaced,
}

/// 一次用户操作产生的全部修改，以及操作前后的选区。
#[derive(Debug, Clone)]
pub struct Transaction {
    /// 本次操作产生的全部修改，按应用顺序排列；撤销时按相反顺序逐条撤回。
    pub changes: Vec<Change>,
    /// 操作前的选区。
    pub before: Selection,
    /// 操作后的选区。
    pub after: Selection,
    /// 多光标编辑时，操作前主选区以外的其余选区（按位置排序）；单光标时为空。
    pub extra_before: Vec<Selection>,
    /// 多光标编辑时，操作后主选区以外的其余选区（按位置排序）；单光标时为空。
    pub extra_after: Vec<Selection>,
    /// 撤销单元的类别，决定能否与上一次键入合并。
    pub kind: EditKind,
    /// 操作发生的时间，用于判断两次键入是否落在 [`MERGE_WINDOW`] 之内。
    time: Instant,
    /// 本次操作的版本号，入栈时由 [`History::push`] 分配；0 表示尚未入栈。
    version: u64,
    /// 在撤销栈中占用的内存（字节，按 [`changes_size`] 估算），入栈时由 [`History::push`]
    /// 计算。
    bytes: usize,
}

impl Transaction {
    /// 创建记录一组修改和操作前后选区的事务。
    ///
    /// 时间取当前时刻，版本号由 [`History::push`] 在入栈时分配。其余选区（多光标）为空，由多光标
    /// 编辑另行填入 `extra_before`、`extra_after`。
    pub fn new(changes: Vec<Change>, before: Selection, after: Selection, kind: EditKind) -> Self {
        Self {
            changes,
            before,
            after,
            extra_before: Vec::new(),
            extra_after: Vec::new(),
            kind,
            time: Instant::now(),
            version: 0,
            bytes: 0,
        }
    }

    /// 整体替换（[`EditKind::Replaced`]）：选区从 `before` 变为 `after`，调用方为撤销保存的
    /// 文本占用 `held` 字节，计入撤销栈的内存上限。
    pub fn replaced(before: Selection, after: Selection, held: usize) -> Self {
        Self {
            bytes: held,
            ..Self::new(Vec::new(), before, after, EditKind::Replaced)
        }
    }

    /// 是整体替换（[`EditKind::Replaced`]）时返回版本号。
    fn replaced_version(&self) -> Option<u64> {
        (self.kind == EditKind::Replaced).then_some(self.version)
    }

    /// 按顺序应用全部修改。
    pub fn apply(&self, text: &mut impl EditBuffer) {
        if let [change] = &self.changes[..] {
            change.apply(text);
            return;
        }
        let changes: Vec<_> = (self.changes.iter())
            .map(|c| (c.start, c.removed.chars().count(), c.inserted.as_str()))
            .collect();
        text.replace_each(&changes);
    }

    /// 返回修改涉及的最小位置（`char` 偏移），用于决定从哪一行开始重新高亮；没有修改时返回 0。
    pub fn first_offset(&self) -> usize {
        self.changes.iter().map(|c| c.start).min().unwrap_or(0)
    }
}

/// 编辑操作需要的语言相关参数。
#[derive(Debug, Clone, Copy)]
pub struct EditOptions<'a> {
    /// 制表位宽度（显示列）。
    pub tab_width: usize,
    /// 一级缩进的文本，例如 4 个空格或一个制表符。
    pub indent_unit: &'a str,
    /// 插入换行时使用的换行符，取自文档的行尾风格。
    pub line_ending: &'a str,
    /// 换行后多缩进一级的触发字符：光标之前最近的非空白字符属于其中时多缩进一级。
    ///
    /// 例如 Python 的 `:`、C 系语言的 `{`。为空时不做多缩进，括号也不参与判断。
    pub indent_after: &'a [char],
    /// 是否在光标之前以开始标签结尾时多缩进一级（HTML、XML），规则见 [`newline`]。
    pub tag_indent: bool,
    /// 行注释前缀（不含缩进，例如 `//`、`#`）；语言没有行注释时为 `None`。
    pub line_comment: Option<&'a str>,
    /// 块注释的开始和结束（例如 `/*` 和 `*/`）；没有行注释时切换注释改用它，语言也没有块注释时
    /// 为 `None`。
    pub block_comment: Option<(&'a str, &'a str)>,
    /// 单引号是否界定字符串（Python、JS 为真）。
    ///
    /// Rust 的单引号多用于生命周期，为假。
    pub single_quote_string: bool,
    /// 一次命令在多个光标处换行时共用的括号统计，只换一处时为 `None`。
    pub brackets: Option<&'a BracketMemo>,
}

/// 同一行上记录括号状态的间隔（字符），短于该长度的行不记录。
const BRACKET_STEP: usize = 1024;

/// 一次命令在同一行的多个光标处换行时共用的括号统计，见 [`newline`]。
///
/// 每隔 `BRACKET_STEP` 个字符记下一处状态，下一个光标从它之前最近的一处继续统计。光标须从后
/// 往前处理：此时光标之前的文字尚未改动，记下的状态仍然有效。
#[derive(Debug, Default)]
pub struct BracketMemo(RefCell<BracketRun>);

/// [`BracketMemo`] 记下的一行。
#[derive(Debug, Default)]
struct BracketRun {
    /// 行首的位置和行注释前缀，两者不变时记下的状态才适用。
    key: Option<(usize, String)>,
    /// 各处的列（字符，从 0 起）和该列之前的状态，按列排序。
    states: Vec<(usize, BracketState)>,
}

/// 从行首统计到某一列时的括号状态。
#[derive(Debug, Clone, Copy, Default)]
struct BracketState {
    /// 未闭合的括号层数。
    depth: i32,
    /// 所在字符串的引号，不在字符串内时为 `None`。
    quote: Option<char>,
    /// 前一个字符是否为反斜杠。
    escaped: bool,
    /// 是否在注释内。
    comment: bool,
}

impl BracketState {
    /// 状态所在的位置是否在注释或字符串内，`rest` 是同一行余下的内容。右引号不在这一行时不算
    /// 字符串：单独的引号可能是字符常量或正则表达式的一部分。
    fn literal(self, rest: RopeSlice<'_>) -> bool {
        let mut escaped = self.escaped;
        let closes = |quote| {
            rest.chars().any(|c| {
                let plain = !std::mem::take(&mut escaped);
                escaped = plain && c == '\\';
                plain && c == quote
            })
        };
        self.comment || self.quote.is_some_and(closes)
    }
}

impl BracketRun {
    /// 返回行首在 `line`、行注释前缀为 `comment` 的行上不晚于第 `col` 列的最后一处状态及其列号，
    /// 并丢弃其后的状态，没有记录时返回行首的状态。
    fn resume(&mut self, line: usize, comment: &str, col: usize) -> (usize, BracketState) {
        let same = |key: &(usize, String)| key.0 == line && key.1 == comment;
        if !self.key.as_ref().is_some_and(same) {
            self.key = Some((line, comment.to_owned()));
            self.states.clear();
        }
        let keep = self.states.partition_point(|&(at, _)| at <= col);
        self.states.truncate(keep);
        self.states.last().copied().unwrap_or_default()
    }
}

/// 返回用 `inserted` 替换选区的事务，光标落在插入文本之后。
pub fn replace_selection(
    text: &impl Lines,
    selection: Selection,
    inserted: &str,
    kind: EditKind,
) -> Transaction {
    let range = selection.range();
    let removed = text.substring(range.start, range.end);
    let after = Selection::point(range.start + inserted.chars().count());

    Transaction::new(
        vec![Change {
            start: range.start,
            removed,
            inserted: inserted.to_owned(),
        }],
        selection,
        after,
        kind,
    )
}

/// 返回删除位置区间 `from..to` 的事务，光标落在 `from`；区间为空时返回 `None`。
pub(crate) fn delete_range(
    text: &impl Lines,
    selection: Selection,
    from: usize,
    to: usize,
) -> Option<Transaction> {
    if from >= to {
        return None;
    }

    let removed = text.substring(from, to);

    Some(Transaction::new(
        vec![Change {
            start: from,
            removed,
            inserted: String::new(),
        }],
        selection,
        Selection::point(from),
        EditKind::Other,
    ))
}

/// 返回退格的事务；没有可删内容时返回 `None`。
///
/// 有选区时删除选区；`word` 为真时删到上一个词的开头。光标位于行首缩进内、且缩进全是空格时，
/// 按缩进单位退到上一个缩进位置。
pub fn backspace(
    text: &impl Lines,
    selection: Selection,
    word: bool,
    options: &EditOptions<'_>,
) -> Option<Transaction> {
    if !selection.is_empty() {
        return delete_range(text, selection, selection.from(), selection.to());
    }

    let pos = selection.head;
    let (line, col) = text.pos_to_line_col(pos);
    let content = text.line_content(line);
    let slice = content.slice();
    let indent = text::leading_whitespace(slice);

    let from = if word {
        movement::prev_word(text, pos)
    } else if col > 0 && col <= indent && slice.chars().take(col).all(|c| c == ' ') {
        // 在缩进里：删到上一个缩进位置。
        let unit = options.indent_unit.chars().count().max(1);
        let target = (col - 1) / unit * unit;
        text.line_start(line) + target
    } else {
        movement::prev_grapheme(text, pos)
    };

    deleting(delete_range(text, selection, from, pos))
}

/// 把没有选区时的删除标为 [`EditKind::Deleting`]，使连续的删除合并成一个撤销单元。
fn deleting(transaction: Option<Transaction>) -> Option<Transaction> {
    transaction.map(|transaction| Transaction {
        kind: EditKind::Deleting,
        ..transaction
    })
}

/// 返回删除光标前后各一个字符的事务，用于删除空的括号或引号对；光标位于文档开头时返回 `None`。
///
/// 撤销后光标恢复到两个字符之间。
pub fn delete_pair(text: &impl Lines, selection: Selection) -> Option<Transaction> {
    let from = selection.head.checked_sub(1)?;
    delete_range(text, selection, from, selection.head + 1)
}

/// 返回删除到行首（`⌘⌫`，macOS）的事务。
///
/// 有选区时删除选区；光标已在行首时等同于退格，即删除前一个字素，与上一行相接。
pub fn delete_to_line_start(text: &impl Lines, selection: Selection) -> Option<Transaction> {
    if !selection.is_empty() {
        return delete_range(text, selection, selection.from(), selection.to());
    }
    let pos = selection.head;
    let start = text.line_start(text.line_of(pos));
    let from = if pos == start {
        movement::prev_grapheme(text, pos)
    } else {
        start
    };
    delete_range(text, selection, from, pos)
}

/// 返回删除到行尾的事务。
///
/// 有选区时删除选区；光标已在行尾时删除换行符，与下一行相接。
pub fn delete_to_line_end(text: &impl Lines, selection: Selection) -> Option<Transaction> {
    if !selection.is_empty() {
        return delete_range(text, selection, selection.from(), selection.to());
    }
    let pos = selection.head;
    let end = text.line_end(text.line_of(pos));
    let to = if pos >= end {
        movement::next_grapheme(text, pos)
    } else {
        end
    };
    delete_range(text, selection, pos, to)
}

/// 返回向后删除一个字素（`word` 为真时删除一个词）的事务；有选区时删除选区。
pub fn delete_forward(text: &impl Lines, selection: Selection, word: bool) -> Option<Transaction> {
    if !selection.is_empty() {
        return delete_range(text, selection, selection.from(), selection.to());
    }

    let pos = selection.head;
    let to = if word {
        movement::next_word(text, pos)
    } else {
        movement::next_grapheme(text, pos)
    };
    deleting(delete_range(text, selection, pos, to))
}

/// 返回回车（插入换行）的事务。
///
/// 新行沿用当前行的缩进。光标之前最近的非空白字符属于 `indent_after`、这一行含未闭合的括号
/// （例如 `foo(a,`），或开启 `tag_indent` 时以开始标签结尾，则多缩进一级。结束标签、自闭合
/// 标签、注释、声明和空元素不算。光标前后最近的非空白字符是一对括号时，右括号移到再下一行。
/// 注释中光标之前的字符和字符串中的字符是普通文字，不按上述规则处理。
pub fn newline(text: &impl Lines, selection: Selection, options: &EditOptions<'_>) -> Transaction {
    let from = selection.from();
    let (line, col) = text.pos_to_line_col(from);
    let content = text.line_content(line);
    let slice = content.slice();
    let indent: String = slice
        .chars()
        .take_while(|&c| c == ' ' || c == '\t')
        .take(col)
        .collect();
    let before = slice.chars_at(col).reversed().find(|c| !c.is_whitespace());
    // 选区内的文本会被替换，因此向后取字符要从选区末端开始。
    let (end_line, end_col) = text.pos_to_line_col(selection.to());
    let end_content = text.line_content(end_line);
    let rest = end_content.slice().slice(end_col..);
    let after = rest.chars().find(|c| !c.is_whitespace());

    // 纯文本和 Markdown 的 `indent_after` 为空，括号也不参与判断：行文中的括号不是代码结构。
    let start = Some(text.line_start(line));
    let (opens, literal) = opens_block(slice.slice(..col), start, before, rest, options);
    let between_pair = !literal
        && matches!(
            (before, after),
            (Some('{'), Some('}')) | (Some('('), Some(')')) | (Some('['), Some(']'))
        );

    let mut inserted = String::from(options.line_ending);
    inserted.push_str(&indent);

    if opens {
        inserted.push_str(options.indent_unit);
    }

    let caret = from + inserted.chars().count();

    if between_pair {
        inserted.push_str(options.line_ending);
        inserted.push_str(&indent);
    }

    let mut transaction = replace_selection(text, selection, &inserted, EditKind::Other);
    transaction.after = Selection::point(caret);
    transaction
}

/// 返回在选区覆盖的行下方（`below` 为真）或上方开一个新行的事务，光标移到新行，不拆分当前行。
///
/// 下方的新行同回车（[`newline`]）一样沿用缩进、必要时多缩进一级；上方的新行沿用当前行的缩进。
pub fn open_line(
    text: &impl Lines,
    selection: Selection,
    below: bool,
    options: &EditOptions<'_>,
) -> Transaction {
    let (first, last) = selected_lines(text, selection);
    let mut transaction = if below {
        newline(text, Selection::point(text.line_end(last)), options)
    } else {
        let start = text.line_start(first);
        let indent: String = (text.line_content(first).slice().chars())
            .take_while(|&c| c == ' ' || c == '\t')
            .collect();
        let inserted = format!("{indent}{}", options.line_ending);
        let mut transaction =
            replace_selection(text, Selection::point(start), &inserted, EditKind::Other);
        transaction.after = Selection::point(start + indent.chars().count());
        transaction
    };
    transaction.before = selection;
    transaction
}

/// 不需要结束标签的 HTML 空元素：其后换行不多缩进。
///
/// 依据 HTML 规范中不允许有内容、因此省略结束标签的元素列表。
const VOID_ELEMENTS: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];

/// `before`（光标之前的一段行内容，最后一个非空白字符是 `>`）是否以开始标签结尾，且光标之后的
/// `rest`（同一行余下的内容）里没有该开始标签的结束标签；规则见 [`newline`]。
///
/// 只看这一行：属性写成多行的标签，最后一行里找不到 `<`，不算。
fn opens_tag(before: RopeSlice<'_>, rest: RopeSlice<'_>) -> bool {
    // 从光标往回找最后一个 `>` 和它前面最近的 `<`，只扫描这一段，很长的一行也不整行取出。
    let mut back = before.chars_at(before.len_chars()).reversed();
    let Some(close) = back
        .position(|c| c == '>')
        .map(|n| before.len_chars() - 1 - n)
    else {
        return false;
    };
    let Some(open) = back.position(|c| c == '<').map(|n| close - 1 - n) else {
        return false;
    };
    // 标签名紧跟 `<`：`</div>`、`<!-- -->`、`<!DOCTYPE>`、`<?xml ?>` 和 `a < b > c` 都没有。
    let tag = before.slice(open + 1..close);
    let last = tag.len_chars().checked_sub(1).and_then(|i| tag.get_char(i));
    if !tag.get_char(0).is_some_and(|c| c.is_alphabetic()) || last == Some('/') {
        return false;
    }
    let name: String = tag
        .chars()
        .take_while(|&c| c.is_alphanumeric() || matches!(c, '-' | '_' | ':' | '.'))
        .map(|c| c.to_ascii_lowercase())
        .collect();
    if VOID_ELEMENTS.contains(&name.as_str()) {
        return false;
    }
    // 光标之后有没有 `</name`（不分大小写）：逐个位置比，不把余下的整段拼成字符串。
    let end: Vec<char> = format!("</{name}").chars().collect();
    let mut at = rest.chars();
    loop {
        let here = at.clone().map(|c| c.to_ascii_lowercase()).take(end.len());
        if here.eq(end.iter().copied()) {
            return false;
        }
        if at.next().is_none() {
            return true;
        }
    }
}

/// 返回光标处的括号状态，`before` 是光标之前的一段行内容，`line` 是该行行首的位置。
///
/// 字符串和注释内的括号不计入。逐个字符扫描，不复制这一段。`line` 为 `None` 时不使用
/// `options.brackets`。
fn bracket_state(
    before: RopeSlice<'_>,
    line: Option<usize>,
    options: &EditOptions<'_>,
) -> BracketState {
    let comment = options.line_comment.map_or("", str::trim_end);
    let (block, block_end) = options.block_comment.unwrap_or_default();
    // `c` 与其后的字符 `rest` 是否以 `mark` 开头。
    let starts = |mark: &str, c: char, rest: &ropey::iter::Chars<'_>| {
        let mut mark = mark.chars();
        mark.next() == Some(c) && mark.clone().eq(rest.clone().take(mark.count()))
    };
    let len = before.len_chars();
    let mut memo = (options.brackets.zip(line))
        .filter(|_| len >= BRACKET_STEP)
        .map(|(memo, line)| (memo.0.borrow_mut(), line));
    let (mut at, mut state) = match &mut memo {
        Some((run, line)) => run.resume(*line, comment, len),
        None => Default::default(),
    };
    let mut chars = before.chars_at(at);
    let mut skip = 0;
    while let Some(c) = chars.next() {
        if skip == 0
            && at.is_multiple_of(BRACKET_STEP)
            && let Some((run, _)) = &mut memo
            && run.states.last().is_none_or(|&(last, _)| last < at)
        {
            run.states.push((at, state));
        }
        at += 1;
        if skip > 0 {
            skip -= 1;
            continue;
        }
        if state.comment {
            if starts(block_end, c, &chars) {
                state.comment = false;
                skip = block_end.chars().count() - 1;
            }
            continue;
        }
        match state.quote {
            _ if state.escaped => state.escaped = false,
            // 字符串之外的反斜杠用于正则表达式：`/\//` 中没有注释。
            _ if c == '\\' => state.escaped = true,
            Some(q) if c == q => state.quote = None,
            Some(_) => {}
            None if starts(block, c, &chars) => {
                state.comment = true;
                skip = block.chars().count() - 1;
            }
            None if starts(comment, c, &chars) => {
                state.comment = true;
                break;
            }
            None => match c {
                '"' | '`' => state.quote = Some(c),
                '\'' if options.single_quote_string => state.quote = Some(c),
                // 非单引号字符串语言跳过单字符字面量（如 `'"'`、`'\''`），避免其中的引号误开启字符串；
                // Rust 生命周期 `'a` 无紧随的右单引号，不受影响。
                '\'' => {
                    let mut peek = chars.clone();
                    match (peek.next(), peek.next(), peek.next()) {
                        (Some('\\'), Some(_), Some('\'')) => skip = 3,
                        (Some(ch), Some('\''), _) if ch != '\\' && ch != '\'' => skip = 2,
                        _ => {}
                    }
                }
                '(' | '[' | '{' => state.depth += 1,
                ')' | ']' | '}' => state.depth = (state.depth - 1).max(0),
                _ => {}
            },
        }
    }
    state
}

/// 返回选区覆盖的行范围（起止行号，从 0 起，含两端）。
///
/// 选区跨越多行且结束在某行的第 0 列时，该行不计入。
pub fn selected_lines(text: &impl Lines, selection: Selection) -> (usize, usize) {
    let (first, _) = text.pos_to_line_col(selection.from());
    let (mut last, last_col) = text.pos_to_line_col(selection.to());

    if last > first && last_col == 0 {
        last -= 1;
    }

    (first, last)
}

/// `before_slice`（行内截至光标处的内容，`before` 是其中最后一个非空白字符）是否开启了一个
/// 新的缩进块，以及光标是否在注释或字符串内，见 [`newline`] 与 [`indent`]。`line` 的含义见
/// [`bracket_state`]。`indent_after` 为空时不区分注释和字符串。
fn opens_block(
    before_slice: RopeSlice<'_>,
    line: Option<usize>,
    before: Option<char>,
    rest: RopeSlice<'_>,
    options: &EditOptions<'_>,
) -> (bool, bool) {
    let tag = options.tag_indent && before == Some('>') && opens_tag(before_slice, rest);
    if options.indent_after.is_empty() {
        return (tag, false);
    }
    let state = bracket_state(before_slice, line, options);
    let literal = state.literal(rest);
    let after = before.is_some_and(|c| options.indent_after.contains(&c));
    // 注释之后的一行仍在未闭合的括号内，字符串中换行则不加缩进；字符串/注释内的标签也不加缩进。
    let inside = state.depth > 0 && (state.comment || !literal);
    (((tag || after) && !literal) || inside, literal)
}

/// 向上查找参考行时最多扫描的空行数，避免在超大空文件里线性扫描。
const INDENT_CONTEXT_SCAN: usize = 64;

/// 根据 `line` 上方最近的非空行推算当前行的目标缩进；无法推算时返回 `None`。
///
/// `starts_closing` 为真表示当前行以右括号（`}`、`]`、`)`）开头，目标是与开启该块的缩进对齐。
fn contextual_indent(
    text: &impl Lines,
    line: usize,
    starts_closing: bool,
    options: &EditOptions<'_>,
) -> Option<String> {
    let min_line = line.saturating_sub(INDENT_CONTEXT_SCAN);
    for prev in (min_line..line).rev() {
        let content = text.line_content(prev);
        let slice = content.slice();
        let before = slice
            .chars_at(slice.len_chars())
            .reversed()
            .find(|c| !c.is_whitespace());
        let Some(last) = before else {
            continue;
        };
        let mut target: String = slice
            .chars()
            .take_while(|&c| c == ' ' || c == '\t')
            .collect();
        let (opens, _) = opens_block(slice, None, Some(last), RopeSlice::from(""), options);
        if starts_closing {
            if !opens {
                dedent_once(&mut target, options);
            }
        } else if opens {
            target.push_str(options.indent_unit);
        }
        return Some(target);
    }
    None
}

/// 从缩进字符串 `indent` 末尾去掉一级缩进。
fn dedent_once(indent: &mut String, options: &EditOptions<'_>) {
    if indent.ends_with('\t') {
        indent.pop();
        return;
    }
    let unit = if options.indent_unit == "\t" {
        options.tab_width.max(1)
    } else {
        options.indent_unit.chars().count().max(1)
    };
    let trim = indent
        .bytes()
        .rev()
        .take(unit)
        .take_while(|&b| b == b' ')
        .count();
    indent.truncate(indent.len() - trim);
}

/// 返回 Tab 键的事务。
///
/// 没有选区时：光标位于空行或行首缩进区域且当前缩进小于上下文目标缩进时，一次补齐到目标层级；
/// 否则在光标处插入一级缩进（缩进单位是空格时补齐到下一个缩进位）。有选区时对选区覆盖的行整体缩进。
pub fn indent(text: &impl Lines, selection: Selection, options: &EditOptions<'_>) -> Transaction {
    let multi_line = {
        let (a, b) = selected_lines(text, selection);
        a != b
    };

    if !multi_line && selection.is_empty() {
        let (line, col) = text.pos_to_line_col(selection.head);
        let content = text.line_content(line);
        let slice = content.slice();
        let leading_ws = slice.chars().take_while(|&c| c == ' ' || c == '\t').count();

        if col <= leading_ws {
            let starts_closing = !options.indent_after.is_empty()
                && matches!(slice.get_char(leading_ws), Some('}' | ']' | ')'));
            if let Some(target) = contextual_indent(text, line, starts_closing, options) {
                let existing_cell = text::col_to_cell(slice, leading_ws, options.tab_width);
                let target_cell = text::col_to_cell(
                    RopeSlice::from(target.as_str()),
                    target.chars().count(),
                    options.tab_width,
                );
                if target_cell > existing_cell {
                    let start = text.line_start(line);
                    let mut transaction = replace_selection(
                        text,
                        Selection::new(start, start + leading_ws),
                        &target,
                        EditKind::Other,
                    );
                    transaction.before = selection;
                    transaction.after = Selection::point(start + target.chars().count());
                    return transaction;
                }
            }
        }

        let inserted = if options.indent_unit == "\t" {
            "\t".to_owned()
        } else {
            let unit = options.indent_unit.chars().count().max(1);
            let cell = text::col_to_cell(slice, col, options.tab_width);
            " ".repeat(unit - cell % unit)
        };

        return replace_selection(text, selection, &inserted, EditKind::Other);
    }

    indent_lines(text, selection, options)
}

/// 返回增加缩进（`⌘]`）的事务：选区覆盖的行（没有选区时为光标所在行）各加一级缩进。
///
/// 结果与光标在行内的位置无关；空行和只含空白的行不加。
pub fn indent_lines(
    text: &impl Lines,
    selection: Selection,
    options: &EditOptions<'_>,
) -> Transaction {
    let (first, last) = selected_lines(text, selection);
    let unit_len = options.indent_unit.chars().count();
    let mut changes = Vec::new();

    for line in first..=last {
        if text::is_blank(text.line_content(line).slice()) {
            continue;
        }

        // 修改按顺序应用：前面各行已插入缩进单位，后面行的起点要加上这部分偏移。
        let shift = changes.len() * unit_len;
        changes.push(Change {
            start: text.line_start(line) + shift,
            removed: String::new(),
            inserted: options.indent_unit.to_owned(),
        });
    }

    let after = shift_selection(selection, &changes);
    Transaction::new(changes, selection, after, EditKind::Other)
}

/// 返回减少缩进（`⇧⇥`）的事务：选区覆盖的各行最多去掉一级缩进。
///
/// 没有行可以去掉缩进时返回 `None`。
pub fn outdent(
    text: &impl Lines,
    selection: Selection,
    options: &EditOptions<'_>,
) -> Option<Transaction> {
    let (first, last) = selected_lines(text, selection);
    // 一级缩进折合的空格数：缩进单位是制表符时按 `tab_width` 计算，使用空格缩进的行也能一次退一级。
    let spaces = if options.indent_unit == "\t" {
        options.tab_width.max(1)
    } else {
        options.indent_unit.chars().count().max(1)
    };
    let mut changes = Vec::new();
    let mut removed_total = 0usize;
    // 末行去掉缩进后，剩余缩进末尾的位置（修改后的偏移）；末行没有去掉缩进时为 `None`。
    let mut last_indent_end = None;

    for line in first..=last {
        let content = text.line_content(line);
        let slice = content.slice();
        let count = match slice.chars().next() {
            Some('\t') => 1,
            Some(' ') => slice.chars().take(spaces).take_while(|c| *c == ' ').count(),
            _ => 0,
        };

        if count == 0 {
            continue;
        }

        let start = text.line_start(line) - removed_total;
        if line == last {
            last_indent_end = Some(start + text::leading_whitespace(slice) - count);
        }
        changes.push(Change {
            start,
            removed: slice.slice(..count).to_string(),
            inserted: String::new(),
        });
        removed_total += count;
    }

    if changes.is_empty() {
        return None;
    }

    let mut after = shift_selection(selection, &changes);

    // 跨行选区的结尾落在末行被去掉的缩进里时，按位置换算会移到行首，使末行不再计入选区，
    // 再按一次只减少前面几行的缩进。改为停在剩余缩进的末尾，选区仍覆盖同样的行。
    if first != last
        && let Some(end) = last_indent_end
    {
        let to = selection.to();
        let (line, col) = text.pos_to_line_col(to);
        let removed = changes.last().map_or(0, |c| c.removed.chars().count());
        if line == last && col > 0 && col <= removed {
            if selection.head == to {
                after.head = end;
            } else {
                after.anchor = end;
            }
        }
    }

    Some(Transaction::new(changes, selection, after, EditKind::Other))
}

/// 返回切换行注释的事务，语言没有注释时返回 `None`。
///
/// 所有非空行都已注释时取消注释，否则在这些行的最小缩进处加上注释前缀，空行不参与判断，也不加
/// 注释。缩进按显示列比较，最小缩进落在某行的制表符中间时取较近的一侧。覆盖的行都是空行时，在
/// 这些行的最小宽度处加上注释前缀。语言没有行注释、只有块注释（CSS、HTML）时改为切换块注释：选中
/// 的各行整体包进块注释，已经整体包着时去掉。
pub fn toggle_comment(
    text: &impl Lines,
    selection: Selection,
    options: &EditOptions<'_>,
) -> Option<Transaction> {
    let Some(prefix) = options.line_comment else {
        return toggle_block_comment(text, selection, options.block_comment?);
    };
    let (first, last) = selected_lines(text, selection);
    let trimmed = prefix.trim_end();

    let filled: Vec<usize> = (first..=last)
        .filter(|&l| !text::is_blank(text.line_content(l).slice()))
        .collect();

    let (lines, all_commented) = if filled.is_empty() {
        ((first..=last).collect(), false)
    } else {
        let all = filled.iter().all(|&l| {
            let content = text.line_content(l);
            let slice = content.slice();
            text::starts_with(slice.slice(text::leading_whitespace(slice)..), trimmed)
        });
        (filled, all)
    };

    let mut changes = Vec::new();
    let mut delta: isize = 0;

    if all_commented {
        for &line in &lines {
            let content = text.line_content(line);
            let slice = content.slice();
            let indent = text::leading_whitespace(slice);
            let remove = if text::starts_with(slice.slice(indent..), prefix) {
                prefix
            } else {
                trimmed
            };
            let count = remove.chars().count();
            let start = (text.line_start(line) as isize + indent as isize + delta) as usize;
            changes.push(Change {
                start,
                removed: remove.to_owned(),
                inserted: String::new(),
            });
            delta -= count as isize;
        }
    } else {
        let tab_width = options.tab_width.max(1);
        let cells = lines
            .iter()
            .map(|&l| text::indent_cells(text.line_content(l).slice(), tab_width))
            .min()
            .unwrap_or(0);

        for &line in &lines {
            let column = text::cell_to_col(text.line_content(line).slice(), cells, tab_width);
            let start = (text.line_start(line) as isize + column as isize + delta) as usize;
            changes.push(Change {
                start,
                removed: String::new(),
                inserted: prefix.to_owned(),
            });
            delta += prefix.chars().count() as isize;
        }
    }

    let after = shift_selection(selection, &changes);
    Some(Transaction::new(changes, selection, after, EditKind::Other))
}

/// 返回切换块注释 `(open, close)` 的事务：选中的各行从第一行的缩进之后到最后一个非空行的末尾
/// （不含行尾空白）整体包进块注释，两端各隔一个空格，已经整体包着时去掉。
///
/// 只覆盖一行空行时在行末插入一对注释符，中间隔两个空格，光标落在两个空格之间。覆盖多行且都是
/// 空行时返回 `None`。
fn toggle_block_comment(
    text: &impl Lines,
    selection: Selection,
    (open, close): (&str, &str),
) -> Option<Transaction> {
    let (first, last) = selected_lines(text, selection);
    let filled = |l: usize| !text::is_blank(text.line_content(l).slice());
    let Some(top) = (first..=last).find(|&l| filled(l)) else {
        return (first == last)
            .then(|| insert_block_comment(selection, text.line_end(first), open, close));
    };
    let bottom = (first..=last).rev().find(|&l| filled(l))?;
    let start = text.line_start(top) + text::leading_whitespace(text.line_content(top).slice());
    let tail = text.line_content(bottom);
    let tail = tail.slice();
    let trailing = (0..tail.len_chars())
        .rev()
        .take_while(|&i| tail.char(i).is_whitespace())
        .count();
    let end = text.line_start(bottom) + tail.len_chars() - trailing;
    let inner = text.substring(start, end);
    let length = |s: &str| s.chars().count();

    let changes = if inner.starts_with(open)
        && inner.ends_with(close)
        && length(&inner) >= length(open) + length(close)
        && !splits_comment(&inner[open.len()..inner.len() - close.len()], open, close)
    {
        // 去掉注释符，以及紧挨着的一个空格（两个空格不重叠时）。
        let body = &inner[open.len()..inner.len() - close.len()];
        let spaced = body.len() >= 2 && body.starts_with(' ') && body.ends_with(' ');
        let (head, foot) = if spaced {
            (format!("{open} "), format!(" {close}"))
        } else {
            (open.to_owned(), close.to_owned())
        };
        vec![
            Change {
                start,
                removed: head.clone(),
                inserted: String::new(),
            },
            Change {
                start: end - length(&head) - length(&foot),
                removed: foot,
                inserted: String::new(),
            },
        ]
    } else {
        let head = format!("{open} ");
        vec![
            Change {
                start,
                removed: String::new(),
                inserted: head.clone(),
            },
            Change {
                start: end + length(&head),
                removed: String::new(),
                inserted: format!(" {close}"),
            },
        ]
    };
    let after = shift_selection(selection, &changes);
    Some(Transaction::new(changes, selection, after, EditKind::Other))
}

/// 两端的注释符 `(open, close)` 是否分属两段注释：`body` 是两者之间的文字，按嵌套配对时开头的
/// `open` 在其中已经结束，之后又有新的 `open`。
fn splits_comment(body: &str, open: &str, close: &str) -> bool {
    let (mut depth, mut skip) = (1, 0);
    for (at, _) in body.char_indices().filter(|_| open != close) {
        if at < skip {
            continue;
        }
        if body[at..].starts_with(open) {
            depth += 1;
            skip = at + open.len();
        } else if body[at..].starts_with(close) {
            depth -= 1;
            skip = at + close.len();
            if depth == 0 {
                return body[skip..].contains(open);
            }
        }
    }
    false
}

/// 返回切换选区块注释 `(open, close)` 的事务，`block_comment` 为 `None` 时返回 `None`。
///
/// 选区（去掉两端的空白）的开头所在行在开头处或之前有 `open`、结尾所在行在结尾处或之后有
/// `close`，且两者之间没有别的 `close` 时，去掉这对注释符以及紧挨着的各一个空格。否则用块注释
/// 包住选区，两端各隔一个空格，选区仍是原来的文字。没有选区时在光标处插入一对注释符，中间隔两个
/// 空格，光标落在两个空格之间。
pub fn toggle_selection_block_comment(
    text: &impl Lines,
    selection: Selection,
    block_comment: Option<(&str, &str)>,
) -> Option<Transaction> {
    let (open, close) = block_comment?;
    let (from, to) = (selection.from(), selection.to());
    let changes = match enclosing_block_comment(text, from, to, open, close) {
        Some(changes) => changes,
        None if selection.is_empty() => {
            return Some(insert_block_comment(selection, from, open, close));
        }
        None => {
            let head = format!("{open} ");
            let shift = head.chars().count();
            let changes = vec![
                Change {
                    start: from,
                    removed: String::new(),
                    inserted: head,
                },
                Change {
                    start: to + shift,
                    removed: String::new(),
                    inserted: format!(" {close}"),
                },
            ];
            let after = Selection::new(selection.anchor + shift, selection.head + shift);
            return Some(Transaction::new(changes, selection, after, EditKind::Other));
        }
    };
    let after = shift_selection(selection, &changes);
    Some(Transaction::new(changes, selection, after, EditKind::Other))
}

/// 返回去掉包住 `from..to` 的块注释 `(open, close)` 的修改，没有包住时返回 `None`。
///
/// 只查看范围去掉两端空白后开头和结尾所在的两行。`open` 取开头所在行中开头处或之前的最后一个，
/// `close` 取结尾所在行中从结尾前 `close` 长度处起的第一个。注释符内侧紧挨着的空格一并去掉，
/// 两侧共用同一个空格时只去掉一次。
fn enclosing_block_comment(
    text: &impl Lines,
    from: usize,
    to: usize,
    open: &str,
    close: &str,
) -> Option<Vec<Change>> {
    let blank = |pos: usize| text.char_at(pos).is_some_and(char::is_whitespace);
    let mut start = from;
    while start < to && blank(start) {
        start += 1;
    }
    let mut end = to;
    while end > start && blank(end - 1) {
        end -= 1;
    }

    let (open, close): (Vec<char>, Vec<char>) = (open.chars().collect(), close.chars().collect());
    let (first, start_col) = text.pos_to_line_col(start);
    let (last, end_col) = text.pos_to_line_col(end);
    let head: Vec<char> = text.line_content(first).slice().chars().collect();
    let tail: Vec<char> = if last == first {
        head.clone()
    } else {
        text.line_content(last).slice().chars().collect()
    };
    let at = |line: &[char], i: usize, token: &[char]| line[i..].starts_with(token);

    let open_at = (0..=start_col.min(head.len().checked_sub(open.len())?))
        .rev()
        .find(|&i| at(&head, i, &open))?;
    let inner = open_at + open.len();
    let lowest = end_col.saturating_sub(close.len());
    let lowest = if last == first {
        lowest.max(inner)
    } else {
        lowest
    };
    let close_at =
        (lowest..=tail.len().checked_sub(close.len())?).find(|&i| at(&tail, i, &close))?;

    // 两个注释符之间另有 `close` 时，它们分属两段注释，选区不在同一段注释中。
    let contains = |line: &[char]| line.windows(close.len()).any(|w| w == close.as_slice());
    let split = if last == first {
        contains(&head[inner..close_at])
    } else {
        contains(&head[inner..]) || contains(&tail[..close_at])
    };
    if split {
        return None;
    }

    let head_space = head.get(inner) == Some(&' ') && (last != first || inner < close_at);
    let tail_space = close_at > 0
        && tail[close_at - 1] == ' '
        && (last != first || close_at > inner + usize::from(head_space));
    let mut removed_head: String = open.iter().collect();
    if head_space {
        removed_head.push(' ');
    }
    let mut removed_tail: String = close.iter().collect();
    if tail_space {
        removed_tail.insert(0, ' ');
    }
    let open_pos = text.line_start(first) + open_at;
    let close_pos = text.line_start(last) + close_at - usize::from(tail_space);
    let shift = removed_head.chars().count();
    Some(vec![
        Change {
            start: open_pos,
            removed: removed_head,
            inserted: String::new(),
        },
        Change {
            start: close_pos - shift,
            removed: removed_tail,
            inserted: String::new(),
        },
    ])
}

/// 返回在 `at` 处插入 `open  close` 的事务，光标落在两个空格之间。
fn insert_block_comment(selection: Selection, at: usize, open: &str, close: &str) -> Transaction {
    let changes = vec![Change {
        start: at,
        removed: String::new(),
        inserted: format!("{open}  {close}"),
    }];
    let after = Selection::point(at + open.chars().count() + 1);
    Transaction::new(changes, selection, after, EditKind::Other)
}

/// 返回粘贴的事务；多行代码在满足条件时先调整缩进。
///
/// 光标之前只有缩进（空格或制表符）时，把整块代码移到光标所在的缩进上，块内各行的相对缩进不变。
/// 以下情况原样粘贴：
///
/// - 第一行不带缩进。从行中间开始复制时，第一行的缩进已丢失，无法确定其余各行该移动多少。
/// - 光标在行首。空行没有缩进，粘贴通常是为了保留代码原有的缩进，而不是顶格。
/// - 光标之前有非空白字符，或粘贴内容只有一行。
pub fn paste(text: &impl Lines, selection: Selection, pasted: &str) -> Transaction {
    let (line, col) = text.pos_to_line_col(selection.from());
    let content = text.line_content(line);
    let slice = content.slice();
    // 光标之前有非空白字符时原样粘贴：先数缩进，很长的一行上不必把光标之前的整段取出。
    let fitted = (text::leading_whitespace(slice) >= col)
        .then(|| fit_indent(pasted, &slice.slice(..col).to_string()))
        .flatten();
    replace_selection(
        text,
        selection,
        fitted.as_deref().unwrap_or(pasted),
        EditKind::Other,
    )
}

/// 返回把 `pasted` 移到缩进 `target` 上的结果；不需要调整时返回 `None`。
///
/// 按行切分时各行保留自己的换行符，LF、CRLF 和单独的 CR 都能认出（粘贴的内容已换成文档的换行符）。
fn fit_indent(pasted: &str, target: &str) -> Option<String> {
    let is_indent = |c: char| c == ' ' || c == '\t';
    let lines = crate::diff::lines(pasted);
    let first = lines.first()?;
    let indented = !target.is_empty() && target.chars().all(is_indent);
    if !pasted.contains(['\n', '\r']) || !indented || !first.starts_with(is_indent) {
        return None;
    }

    let blank = |line: &str| line.trim_end_matches(['\r', '\n']).chars().all(is_indent);
    let base = lines
        .iter()
        .filter(|l| !blank(l))
        .map(|l| &l[..l.len() - l.trim_start_matches(is_indent).len()])
        .reduce(|a, b| {
            let common = a.bytes().zip(b.bytes()).take_while(|(x, y)| x == y).count();
            &a[..common]
        })?;

    let mut fitted = String::with_capacity(pasted.len() + lines.len() * target.len());
    for (i, line) in lines.iter().enumerate() {
        match line.strip_prefix(base) {
            _ if blank(line) => fitted.push_str(line.trim_start_matches(is_indent)),
            Some(rest) if i == 0 => fitted.push_str(rest),
            Some(rest) => {
                fitted.push_str(target);
                fitted.push_str(rest);
            }
            None => fitted.push_str(line),
        }
    }
    Some(fitted)
}

/// 返回在光标所在行上方插入整行内容的事务，光标随原来的行下移。
///
/// `lines` 以换行符结尾。没有选区时复制和剪切的是整行，粘贴也按整行处理，因此只用于空选区。
pub fn insert_lines_above(text: &impl Lines, selection: Selection, lines: &str) -> Transaction {
    let (line, _) = text.pos_to_line_col(selection.head);
    let start = text.line_start(line);
    let after = Selection::point(selection.head + lines.chars().count());

    Transaction::new(
        vec![Change {
            start,
            removed: String::new(),
            inserted: lines.to_owned(),
        }],
        selection,
        after,
        EditKind::Other,
    )
}

/// 返回把当前行（或选区覆盖的行）与上一行（`down` 为真时与下一行）对调的事务，选区随之移动。
///
/// 行与行之间原有的换行符原样保留，不会把 CRLF 改成 LF。已在首行（向上）或末行（向下）时
/// 返回 `None`。
pub fn move_lines(text: &impl Lines, selection: Selection, down: bool) -> Option<Transaction> {
    let (first, last) = selected_lines(text, selection);

    // `neighbor` 是被对调的相邻行（上一行或下一行），`start..end` 是两段合起来的位置范围。
    let (start, end, inserted, shift) = if down {
        if last + 1 >= text.line_count() {
            return None;
        }
        let block = text.substring(text.line_start(first), text.line_end(last));
        let separator = text.substring(text.line_end(last), text.line_start(last + 1));
        let neighbor = text.substring(text.line_start(last + 1), text.line_end(last + 1));
        let shift = neighbor.chars().count() + separator.chars().count();
        (
            text.line_start(first),
            text.line_end(last + 1),
            format!("{neighbor}{separator}{block}"),
            shift as isize,
        )
    } else {
        if first == 0 {
            return None;
        }
        let neighbor = text.substring(text.line_start(first - 1), text.line_end(first - 1));
        let separator = text.substring(text.line_end(first - 1), text.line_start(first));
        let block = text.substring(text.line_start(first), text.line_end(last));
        let shift = neighbor.chars().count() + separator.chars().count();
        (
            text.line_start(first - 1),
            text.line_end(last),
            format!("{block}{separator}{neighbor}"),
            -(shift as isize),
        )
    };

    // 选区停在下一行行首（向下移动、下一行是最后一行）时，平移后会越过文本末尾一个换行符的
    // 长度。文本总长度不变，限制在末尾之内。
    let moved = |pos: usize| pos.saturating_add_signed(shift).min(text.end_pos());
    Some(Transaction::new(
        vec![Change {
            start,
            removed: text.substring(start, end),
            inserted,
        }],
        selection,
        Selection::new(moved(selection.anchor), moved(selection.head)),
        EditKind::Other,
    ))
}

/// 返回复制当前行（或选区覆盖的行）的事务：副本放在原行下方（`down` 为真）或上方，选区落在
/// 副本上。
pub fn copy_lines(
    text: &impl Lines,
    selection: Selection,
    down: bool,
    options: &EditOptions<'_>,
) -> Transaction {
    let (first, last) = selected_lines(text, selection);
    let block = text.substring(text.line_start(first), text.line_end(last));

    let (start, inserted, after) = if down {
        // 插在块末尾：插入「换行 + 块」，选区后移到副本上。
        let inserted = format!("{}{block}", options.line_ending);
        let offset = inserted.chars().count();
        let after = Selection::new(selection.anchor + offset, selection.head + offset);
        (text.line_end(last), inserted, after)
    } else {
        // 插在块之前：插入「块 + 换行」，原行下移；选区位置不变，因此落在上方的副本上。
        let inserted = format!("{block}{}", options.line_ending);
        (text.line_start(first), inserted, selection)
    };

    Transaction::new(
        vec![Change {
            start,
            removed: String::new(),
            inserted,
        }],
        selection,
        after,
        EditKind::Other,
    )
}

/// 返回把选区的文字拖放到位置 `at`（字符偏移）的事务：`copy` 为真时复制，否则移动；选区落在
/// 放下的文字上。
///
/// 移动在一次事务中先删除原处、再插入新处，撤销一次即恢复。选区为空、放在选区之内，或移动到
/// 选区的两端（文字不动）时返回 `None`。
pub fn drop_text(
    text: &impl Lines,
    selection: Selection,
    at: usize,
    copy: bool,
) -> Option<Transaction> {
    let (from, to) = (selection.from(), selection.to());
    let inside = if copy {
        from < at && at < to
    } else {
        (from..=to).contains(&at)
    };
    if from == to || inside || at > text.end_pos() {
        return None;
    }
    let dragged = text.substring(from, to);
    let len = dragged.chars().count();
    let insert = |start: usize| Change {
        start,
        removed: String::new(),
        inserted: dragged.clone(),
    };
    let (changes, start) = if copy {
        (vec![insert(at)], at)
    } else {
        // 插入点在原处之后时，删除原处后它前移了 `len` 个字符。
        let start = if at > to { at - len } else { at };
        let remove = Change {
            start: from,
            removed: dragged.clone(),
            inserted: String::new(),
        };
        (vec![remove, insert(start)], start)
    };
    Some(Transaction::new(
        changes,
        selection,
        Selection::new(start, start + len),
        EditKind::Other,
    ))
}

/// 返回删除当前行（或选区覆盖的行，含换行符）的事务；没有可删内容时返回 `None`。
///
/// 光标保持原来的列号（不超过目标行的长度），落到删除后占据该位置的行上。
pub fn delete_lines(text: &impl Lines, selection: Selection) -> Option<Transaction> {
    let (first, last) = selected_lines(text, selection);
    let (_, col) = text.pos_to_line_col(selection.head);
    let start = text.line_start(first);

    // 删除后光标所在的行：后面还有行时是原来的下一行，否则是上一行；全部删除后文本为空。
    let (from, to, after) = if last + 1 < text.line_count() {
        (
            start,
            text.line_start(last + 1),
            start + col.min(text.line_len(last + 1)),
        )
    } else if first > 0 {
        let above = text.line_start(first - 1) + col.min(text.line_len(first - 1));
        (text.line_end(first - 1), text.end_pos(), above)
    } else {
        (start, text.end_pos(), 0)
    };

    let mut transaction = delete_range(text, selection, from, to)?;
    transaction.after = Selection::point(after);
    Some(transaction)
}

/// 按顺序把选区两端映射过每一处修改，返回新选区。
///
/// 修改位于位置之前时，位置按增减量平移；位置在被删除的区间内时，移到修改点。修改点正好
/// 落在位置上时，非空选区的起点留在原地（整行缩进后选区仍从行首开始），其余情况随修改平移。
pub fn shift_selection(selection: Selection, changes: &[Change]) -> Selection {
    let map = |mut pos: usize, stays_at_start: bool| {
        for change in changes {
            let removed = change.removed.chars().count();
            let inserted = change.inserted.chars().count();

            if pos < change.start || (pos == change.start && stays_at_start) {
                continue;
            }

            pos = if pos < change.start + removed {
                change.start
            } else {
                pos - removed + inserted
            };
        }

        pos
    };

    let anchor_is_from = selection.anchor <= selection.head && !selection.is_empty();
    let head_is_from = selection.head < selection.anchor;

    Selection::new(
        map(selection.anchor, anchor_is_from),
        map(selection.head, head_is_from),
    )
}

#[cfg(test)]
mod tests;
