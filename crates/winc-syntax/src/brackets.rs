//! 括号对：找出不在注释和字符串中的括号，给出配对关系、嵌套层级，以及括号对引导线的位置。
//!
//! 解析结果按行缓存。未改动的行在词法状态收敛或括号屏蔽范围相同时沿用。
//! 每次更新按行数限制分析量，配对关系从第一处变动起重建。
//!
//! 参与配对的是 `()`、`[]`、`{}`。词法分析提供各行中不参与配对的范围。

use std::ops::Range;

use winc_core::text::{self, Lines, MAX_LINE_BYTES};

use crate::{Highlighter, Language, Token, TokenKind, limn_cache};

/// `brackets`、`stack` 等表中表示「没有」的下标。
const NONE: u32 = u32::MAX;

/// 参与配对的括号：（开括号，闭括号），类型序号为在表中的下标。
const PAIRS: [(char, char); 3] = [('(', ')'), ('[', ']'), ('{', '}')];

/// 返回字符 `c` 的括号类型；不是 [`PAIRS`] 中的括号时为 `None`。
fn bracket_kind(c: char) -> Option<BracketKind> {
    PAIRS.iter().enumerate().find_map(|(ty, &(open, close))| {
        (c == open || c == close).then_some(BracketKind {
            ty: ty as u8,
            open: c == open,
        })
    })
}

/// 一个字符的括号类型。
#[derive(Debug, Clone, Copy)]
struct BracketKind {
    /// 在 [`PAIRS`] 中的下标。
    ty: u8,
    /// 是否开括号。
    open: bool,
}

/// 文档中的一个位置：行号（从 0 起）和行内字符序号（从 0 起）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BracketPosition {
    /// 行号（从 0 起）。
    pub line: usize,
    /// 行内字符序号（从 0 起）。
    pub col: usize,
}

/// 文档中一个括号的解析结果。
///
/// 层级是括号所在的嵌套深度：最外层的开括号为 0，闭括号与其配对的开括号同级。没有配对的
/// 开括号是「未闭合」，没有配对的闭括号是「未开启」。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParsedBracket {
    /// 括号的位置。
    pub position: BracketPosition,
    /// 括号字符。
    pub ch: char,
    /// 是否开括号。
    pub open: bool,
    /// 嵌套深度（从 0 起）。
    pub level: u32,
    /// 配对括号的位置；未闭合或未开启时为 `None`。
    pub pair: Option<BracketPosition>,
}

/// 一对括号及其引导线的位置。
///
/// 开、闭括号不在同一行时提供竖线所在的列；在同一行内闭合时也提供，但只画横线（见
/// [`Guide::single_line`]）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Guide {
    /// 括号对的嵌套深度（从 0 起）。
    pub level: u32,
    /// 开括号的位置。
    pub open: BracketPosition,
    /// 闭括号的位置。
    pub close: BracketPosition,
    /// 开括号所在的显示列（从 0 起）。
    pub open_cells: u32,
    /// 闭括号所在的显示列（从 0 起）。
    pub close_cells: u32,
    /// 竖线所在的显示列：开括号、闭括号和括号内各行缩进的最小值。
    pub cells: u32,
    /// 是否在同一行内闭合：这样的括号对只画一条横线，不画竖线。
    pub single_line: bool,
}

impl Guide {
    /// 竖线是否与开括号对齐，即开括号所在行不需要横向引导线。
    pub fn open_aligned(&self) -> bool {
        self.cells >= self.open_cells
    }

    /// 竖线是否与闭括号对齐，即闭括号所在行不需要横向引导线。
    pub fn close_aligned(&self) -> bool {
        self.cells >= self.close_cells
    }
}

/// 一个括号在文档中的位置、配对关系和引导线列。
#[derive(Debug)]
struct Bracket {
    line: u32,
    col: u32,
    /// 字符所在的显示列。
    cells: u32,
    /// 括号类型序号，见 [`PAIRS`]。
    ty: u8,
    open: bool,
    /// 所在的嵌套深度（从 0 起）。
    level: u32,
    /// 配对括号在本表中的下标；没有配对时为 [`NONE`]。
    partner: u32,
    /// 所在括号对的开括号（本表中的下标）；最外层时为 [`NONE`]。
    parent: u32,
    /// 开括号入栈时外层括号的最小缩进（见 [`OpenBracket::min_indent`]）：该括号出栈之前外层的
    /// 值不变，从中间一行起重建配对关系时据此恢复栈。闭括号不使用。
    outer_min: u32,
    /// 引导线所在的显示列；单行括号对和未闭合的括号不使用。
    guide: u32,
}

/// 尚未配对的括号及其内容的最小缩进。
#[derive(Debug, Clone, Copy)]
struct OpenBracket {
    /// `Brackets::brackets` 中的下标。
    index: u32,
    /// 该括号位于栈顶时各行的缩进与已出栈的更内层括号的最小缩进，两者中的最小值；还没有
    /// 内容行时为 [`NONE`]。出栈时并入下一层，因此栈顶以下的各项不随每行更新。
    min_indent: u32,
}

/// 一行中检出的括号。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RawBracket {
    /// 行内字符序号。
    col: u32,
    /// 字符所在的显示列。
    cells: u32,
    ty: u8,
    open: bool,
}

/// 一行检出的括号及影响配对的词法范围。
#[derive(Debug, Default)]
pub(super) struct LineRecord {
    /// 行首非空白字符所在的显示列；整行只有空白时为 `None`。
    indent: Option<u32>,
    brackets: Box<[RawBracket]>,
    /// 不参与配对的括号列，与各个参与配对的括号一起用于增量复用。
    literals: Box<[u16]>,
    valid: bool,
}

impl LineRecord {
    /// 检查各个括号是否仍然处于相同的屏蔽状态。
    pub(super) fn exclusions_match(&self, blocked: impl Fn(usize) -> bool) -> bool {
        self.brackets.iter().all(|b| !blocked(b.col as usize))
            && self.literals.iter().all(|&col| blocked(col.into()))
    }
}

/// 更新解析结果所需的参数。
#[derive(Debug, Clone, Copy)]
pub struct ParseContext {
    /// 词法分析使用的语言。
    pub language: &'static Language,
    /// Tab 的显示宽度（显示列）。
    pub tab_width: usize,
    /// 文档版本。
    pub revision: u64,
    /// 自上次更新以来第一处可能改动的行。
    pub first_changed_line: usize,
    /// 未改动内容在新文档中的起始行；旧文档中的对应行按行数差算出。
    ///
    /// 为 `None` 时从 `first_changed_line` 起重新分析到文档末尾。
    pub reuse: Option<usize>,
    /// 本次更新最多分析的行数；其余的行留到下次更新（见 [`Brackets::pending`]）。
    pub budget: usize,
}

/// 一个文档的括号对解析结果。
#[derive(Debug)]
pub struct Brackets {
    /// 词法分析使用的语言。
    language: &'static Language,
    /// Tab 的显示宽度（显示列）。
    tab_width: usize,
    /// 上次更新时的文档版本。
    revision: u64,
    /// 是否已经解析过：新建的结果还没有各行记录，不能因为版本相同就跳过。
    parsed: bool,
    /// 上次更新时重新分析的行数。
    analyzed: usize,
    /// 各行的词法状态和括号，行数与文档相同。尚未分析的行是空记录，或是沿用的旧记录。
    lines: Vec<LineRecord>,
    /// 已按当前内容分析过的开头行数：其后的行有待分析或核对行首词法状态。
    checked: usize,
    /// 纯文本从此行起可以复用未改动的括号。
    scan_until: usize,
    /// 上次解析时精确分析的结束行，不含该行。
    exact_end: usize,
    limn_end: usize,
    /// 全部括号，按位置排列。
    brackets: Vec<Bracket>,
    /// 每行行首最内层的开括号（`brackets` 中的下标）；没有时为 [`NONE`]。
    line_open: Vec<u32>,
    /// 每行行首、计入该行缩进之前栈顶的最小缩进（见 [`OpenBracket::min_indent`]）。
    line_min: Vec<u32>,
    /// 每行第一个括号的下标；末尾多一项，为最后一行的最后一个括号之后。
    line_first: Vec<u32>,
    /// 组装配对关系时使用的开括号栈，保留容量。
    stack: Vec<OpenBracket>,
    /// 栈中每种括号类型各有几个开括号：没有时不必扫描整个栈。
    open_counts: [u32; PAIRS.len()],
}

impl Brackets {
    /// 创建空的解析结果。
    pub fn new(language: &'static Language, tab_width: usize) -> Self {
        Self {
            language,
            tab_width,
            revision: 0,
            parsed: false,
            analyzed: 0,
            lines: Vec::new(),
            checked: 0,
            scan_until: 0,
            exact_end: 0,
            limn_end: 0,
            brackets: Vec::new(),
            line_open: Vec::new(),
            line_min: Vec::new(),
            line_first: Vec::new(),
            stack: Vec::new(),
            open_counts: [0; PAIRS.len()],
        }
    }

    /// 返回上次更新时的文档版本。
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// 解析参数是否与给定的相同。
    fn matches(&self, language: &Language, tab_width: usize) -> bool {
        self.language.id == language.id && self.tab_width == tab_width
    }

    /// 是否还有尚未分析的行：需要再次调用 [`Self::update`]，期间的配对关系是近似的。
    pub fn pending(&self) -> bool {
        self.checked < self.lines.len()
    }

    /// 按文档当前内容更新解析结果，最多分析 `context.budget` 行，返回是否还有待分析的行。
    ///
    /// 语言或 Tab 宽度变化时丢弃全部缓存。版本和参数都没变且分析完成时不做任何事。
    pub fn update(
        &mut self,
        text: &impl Lines,
        context: &ParseContext,
        highlighter: &mut Highlighter,
    ) -> bool {
        let ParseContext {
            language,
            tab_width,
            revision,
            budget,
            ..
        } = *context;
        if highlighter.refresh_runtime() {
            self.parsed = false;
        }
        let current = self.parsed && self.revision == revision && self.matches(language, tab_width);
        if current && !self.pending() {
            self.analyzed = 0;
            return false;
        }
        if !current {
            if self.refresh_local(text, context, highlighter) {
                self.revision = revision;
                return false;
            }
            self.follow_edit(text, context, highlighter);
        }
        let from = self.checked;
        self.revision = revision;
        self.parsed = true;
        self.analyzed = self.scan(text, budget, highlighter);
        self.assemble(from);
        self.pending()
    }

    /// 保留配对关系，只更新受影响的行内括号位置。
    fn refresh_local(
        &mut self,
        text: &impl Lines,
        context: &ParseContext,
        highlighter: &mut Highlighter,
    ) -> bool {
        let Some(cache) = &mut highlighter.cache else {
            return false;
        };
        let Some(suffix) = context.reuse else {
            return false;
        };
        let first = context.first_changed_line;
        if !self.parsed
            || self.pending()
            || !self.matches(context.language, context.tab_width)
            || self.revision.checked_add(1) != Some(context.revision)
            || self.lines.len() != text.line_count()
            || !(first < suffix && suffix < self.lines.len())
        {
            return false;
        }
        cache.prepare(self.language.rules(), text, suffix - 1);
        let Some(range) = cache
            .repaired_range()
            .filter(|range| range.len() <= context.budget)
        else {
            return false;
        };
        let mut scanner = Scanner::new(self.tab_width);
        let mut updates = Vec::new();
        for line in range {
            let old = &self.lines[line];
            if (line < first || line >= suffix) && cache.literals_match(line, old) {
                continue;
            }
            scanner.tokens.clear();
            cache.read(line, &mut scanner.tokens, limn_cache::Read::Brackets);
            let record = scanner.analyze_tokens(text, line);
            let at = self.line_first[line] as usize;
            if old.indent != record.indent || old.brackets.len() != record.brackets.len() {
                return false;
            }
            for (index, (before, after)) in old.brackets.iter().zip(&record.brackets).enumerate() {
                if before == after {
                    continue;
                }
                let partner = self.brackets[at + index].partner;
                if before.ty != after.ty
                    || before.open != after.open
                    || partner == NONE
                    || self.brackets[partner as usize].line as usize != line
                {
                    return false;
                }
            }
            updates.push((line, at, record));
        }
        self.analyzed = updates.len();
        for (line, at, record) in updates {
            for (index, raw) in record.brackets.iter().enumerate() {
                let bracket = &mut self.brackets[at + index];
                bracket.col = raw.col;
                bracket.cells = raw.cells;
            }
            for bracket in at..at + record.brackets.len() {
                let partner = self.brackets[bracket].partner;
                if self.brackets[bracket].open
                    && partner != NONE
                    && self.brackets[partner as usize].line as usize == line
                {
                    self.brackets[bracket].guide = self.brackets[bracket]
                        .cells
                        .min(self.brackets[partner as usize].cells);
                }
            }
            self.lines[line] = record;
        }
        true
    }

    /// 调整改动范围与后缀的位置，并确定需要重新核对的行。
    fn follow_edit(
        &mut self,
        text: &impl Lines,
        context: &ParseContext,
        highlighter: &mut Highlighter,
    ) {
        let line_count = text.line_count();
        let params_changed = !self.parsed || !self.matches(context.language, context.tab_width);
        if params_changed {
            self.language = context.language;
            self.tab_width = context.tab_width;
            self.lines.clear();
            self.checked = 0;
            self.scan_until = 0;
            self.exact_end = 0;
            self.limn_end = 0;
        }
        let first = context
            .first_changed_line
            .min(line_count)
            .min(self.lines.len());
        let old_count = self.lines.len();
        // 复用的后缀必须与改动后的文档行数一致，且不能伸进改动的各行。
        let reuse = context.reuse.and_then(|new_line| {
            let old_line = (new_line as i64) - (line_count as i64 - old_count as i64);
            (0 <= old_line
                && new_line <= line_count
                && first <= new_line
                && first <= old_line as usize
                && line_count - new_line == old_count - old_line as usize)
                .then_some((new_line, old_line as usize))
        });
        let mut start = first;
        if let Some(cache) = &highlighter.cache {
            let width = limn_cache::LIMN_WINDOW;
            let exact_end = limn_cache::document_exact_end(text, line_count)
                .max(cache.exact_end().min(line_count));
            start = if first < exact_end.max(self.exact_end) {
                limn_cache::invalidated_line(self.language.rules(), first)
            } else {
                limn_cache::window_start(first, width)
            };
            self.limn_end = match reuse {
                Some((new, old)) if new.abs_diff(old).is_multiple_of(width) => {
                    let old_end = if self.pending() {
                        self.exact_end.max(self.limn_end)
                    } else {
                        self.exact_end
                    };
                    let old_end = old_end.saturating_add(new).saturating_sub(old);
                    let affected =
                        limn_cache::window_start(new.saturating_sub(1).max(first), width)
                            + 2 * width;
                    exact_end.max(old_end).max(affected).min(line_count)
                }
                _ => line_count,
            };
            self.exact_end = exact_end;
        } else {
            self.limn_end = line_count;
        }
        self.resize_lines(first, line_count, reuse);
        self.checked = self.checked.min(start);
    }

    fn resize_lines(&mut self, first: usize, count: usize, reuse: Option<(usize, usize)>) {
        match reuse {
            Some((new, old)) => {
                let until = if self.pending() {
                    self.scan_until.max(self.checked)
                } else {
                    self.scan_until
                };
                self.lines
                    .splice(first..old, (first..new).map(|_| LineRecord::default()));
                self.scan_until = if until <= old { new } else { until - old + new };
            }
            None => {
                self.lines.truncate(first);
                self.lines.resize_with(count, LineRecord::default);
                self.scan_until = count;
            }
        }
    }

    /// 核对至多 `budget` 行，返回重新分析的行数。
    fn scan(&mut self, text: &impl Lines, budget: usize, highlighter: &mut Highlighter) -> usize {
        let mut scanner = Scanner::new(self.tab_width);
        let mut analyzed = 0;
        let end = self.checked.saturating_add(budget).min(self.limn_end);
        if let Some(cache) = &mut highlighter.cache {
            cache.prepare_exact_range(self.language.rules(), text, self.checked..end);
            for line in self.checked..end {
                cache.prepare(self.language.rules(), text, line);
                let record = &mut self.lines[line];
                if record.valid && cache.literals_match(line, record) {
                    continue;
                }
                scanner.tokens.clear();
                cache.read(line, &mut scanner.tokens, limn_cache::Read::Brackets);
                *record = scanner.analyze_tokens(text, line);
                analyzed += 1;
            }
            self.checked = if end == self.limn_end {
                self.lines.len()
            } else {
                end
            };
        } else {
            while self.checked < end {
                let line = self.checked;
                let record = &mut self.lines[line];
                if line >= self.scan_until && record.valid {
                    self.checked = self.lines.len();
                    break;
                }
                *record = scanner.analyze_tokens(text, line);
                self.checked += 1;
                analyzed += 1;
            }
        }
        if !self.pending() {
            self.scan_until = 0;
        }
        analyzed
    }

    /// 返回第 `line` 行行首仍处于打开状态的括号对的开括号，从最内层到最外层。
    ///
    /// 结果可能包含未闭合的开括号：它们的引导线不绘制，但其中的括号对仍按各自的层级绘制。
    pub fn enclosing(&self, line: usize) -> Enclosing<'_> {
        Enclosing {
            brackets: &self.brackets,
            next: self.line_open.get(line).copied().unwrap_or(NONE),
        }
    }

    /// 返回第 `line` 行上开始的括号的开括号下标，按出现顺序；包括同一行内闭合的括号对。
    ///
    /// 调用方用 [`Brackets::guide`] 过滤掉没有引导线的括号对。
    pub fn opening_on(&self, line: usize) -> OpeningOn<'_> {
        let (start, end) = self.line_range(line);
        OpeningOn {
            brackets: &self.brackets,
            next: start,
            end,
            line,
        }
    }

    /// 返回第 `line` 行上所有参与配对的括号，按列升序交出 `(行内字符列, 嵌套深度, 是否配对)`。
    ///
    /// 正确的代码中也会单独出现的括号没有配对时不交出：Shell 的 `case` 分支以 `)` 结尾，LaTeX 与
    /// Typst 的正文可以含有 `[0, 1)` 这样的区间（花括号不在其列）。
    pub fn line_brackets(&self, line: usize) -> impl Iterator<Item = (usize, u32, bool)> + '_ {
        let (start, end) = self.line_range(line);
        let (arms, prose) = match self.language.id {
            "shell" | "dockerfile" | "makefile" | "justfile" => (true, false),
            "latex" | "typst" => (false, true),
            _ => (false, false),
        };
        self.brackets[start..end]
            .iter()
            .filter(move |b| {
                let closes_arm = arms && !b.open && PAIRS[b.ty as usize].1 == ')';
                let interval = prose && PAIRS[b.ty as usize].0 != '{';
                b.partner != NONE || !(interval || closes_arm)
            })
            .map(|b| (b.col as usize, b.level, b.partner != NONE))
    }

    /// 返回第 `line` 行的括号在 [`Self::brackets`] 中的下标范围；越界或尚未组装时为空范围。
    fn line_range(&self, line: usize) -> (usize, usize) {
        let start = self.line_first.get(line).copied().unwrap_or(NONE);
        let end = self.line_first.get(line + 1).copied().unwrap_or(NONE);
        if start == NONE || end == NONE {
            (0, 0)
        } else {
            (start as usize, end as usize)
        }
    }

    /// 返回开括号 `open` 所属括号对的引导线；没有配对时为 `None`。
    pub fn guide(&self, open: u32) -> Option<Guide> {
        let bracket = self.brackets.get(open as usize)?;
        if !bracket.open || bracket.partner == NONE {
            return None;
        }
        let close = &self.brackets[bracket.partner as usize];
        Some(Guide {
            level: bracket.level,
            open: BracketPosition {
                line: bracket.line as usize,
                col: bracket.col as usize,
            },
            close: BracketPosition {
                line: close.line as usize,
                col: close.col as usize,
            },
            open_cells: bracket.cells,
            close_cells: close.cells,
            cells: bracket.guide,
            single_line: bracket.line == close.line,
        })
    }

    /// 返回包含位置 `line` 行 `col` 列（光标位于该字符之前）的最内层括号对的开括号。
    ///
    /// 同一行内闭合的括号对也算：光标在 `foo(a|)` 中时取圆括号，而不是外层跨行的括号对。
    pub fn innermost_pair_at(&self, line: usize, col: usize) -> Option<u32> {
        let mut best: Option<u32> = None;
        for open in self.opening_on(line) {
            let bracket = &self.brackets[open as usize];
            if bracket.partner == NONE {
                continue;
            }
            if self.contains(open, line, col) {
                let deeper = best.is_none_or(|id| self.brackets[id as usize].level < bracket.level);
                if deeper {
                    best = Some(open);
                }
            }
        }
        if best.is_some() {
            return best;
        }
        self.enclosing(line).find(|&open| {
            self.brackets[open as usize].partner != NONE && self.contains(open, line, col)
        })
    }

    /// 返回与行范围 `lines` 相交的全部多行括号对，按开括号位置排列。
    pub fn pairs_in(&self, lines: Range<usize>) -> Vec<Guide> {
        let mut out = Vec::new();
        if lines.is_empty() {
            return out;
        }
        for line in lines.clone() {
            for open in self.opening_on(line) {
                if let Some(guide) = self.guide(open)
                    && !guide.single_line
                {
                    out.push(guide);
                }
            }
        }
        // 范围以前打开、仍在范围以内的括号对。
        for open in self.enclosing(lines.start) {
            if let Some(guide) = self.guide(open)
                && !guide.single_line
                && guide.open.line < lines.start
                && lines.start <= guide.close.line
            {
                out.push(guide);
            }
        }
        out.sort_by_key(|guide| (guide.open.line, guide.open.col));
        out.dedup_by_key(|guide| (guide.open.line, guide.open.col));
        out
    }

    /// 返回文档中全部括号的解析结果，按位置排列。
    pub fn parsed(&self) -> Vec<ParsedBracket> {
        (0..self.brackets.len() as u32)
            .map(|index| self.parsed_at(index))
            .collect()
    }

    /// 返回第 `line` 行的第一个非空白字符所在的显示列；整行只有空白时为 `None`。
    pub fn indent(&self, line: usize) -> Option<u32> {
        self.lines.get(line).and_then(|record| record.indent)
    }

    /// 返回下标为 `index` 的括号的解析结果。
    fn parsed_at(&self, index: u32) -> ParsedBracket {
        let bracket = &self.brackets[index as usize];
        let pair = (bracket.partner != NONE).then(|| {
            let partner = &self.brackets[bracket.partner as usize];
            BracketPosition {
                line: partner.line as usize,
                col: partner.col as usize,
            }
        });
        let (open, close) = PAIRS[bracket.ty as usize];
        let ch = if bracket.open { open } else { close };
        ParsedBracket {
            position: BracketPosition {
                line: bracket.line as usize,
                col: bracket.col as usize,
            },
            ch,
            open: bracket.open,
            level: bracket.level,
            pair,
        }
    }

    /// 位置 (`line`, `col`) 是否在开括号 `open` 所属的括号对内。
    fn contains(&self, open: u32, line: usize, col: usize) -> bool {
        let bracket = &self.brackets[open as usize];
        if bracket.partner == NONE {
            return false;
        }
        let close = &self.brackets[bracket.partner as usize];
        let at = (line, col);
        (bracket.line as usize, bracket.col as usize) <= at
            && at <= (close.line as usize, close.col as usize)
    }

    /// 从第 `from` 行起按行记录重建括号的配对关系、层级、引导线列和每行行首的栈顶；之前各行的
    /// 结果沿用，栈按第 `from` 行行首的栈顶和各括号记下的外层最小缩进恢复。
    ///
    /// 组装时顺带维护每个开括号内各行的最小缩进：每行行首的缩进只计入栈顶，括号出栈时并入
    /// 下一层，代价与重建的行数和括号数之和成正比，不随未闭合括号的数量增长。配对时取最小缩进、
    /// 开括号列和闭括号列中的最小值，即竖线所在的列。
    fn assemble(&mut self, from: usize) {
        let lines = self.lines.len();
        // 上次组装的结果只记到各行行首：从文档末尾起重建时退回到上次的最后一行。
        let from = from.min(self.line_open.len().saturating_sub(1));
        self.stack.clear();
        self.open_counts = [0; PAIRS.len()];
        let cut = self.line_first.get(from).map_or(0, |&first| first as usize);
        let mut next = self.line_open.get(from).copied().unwrap_or(NONE);
        let mut min_indent = self.line_min.get(from).copied().unwrap_or(NONE);
        // 第 `from` 行行首仍未闭合的括号：配对在重建的部分中重新确定。
        while next != NONE {
            let bracket = &mut self.brackets[next as usize];
            bracket.partner = NONE;
            bracket.guide = NONE;
            self.open_counts[bracket.ty as usize] += 1;
            self.stack.push(OpenBracket {
                index: next,
                min_indent,
            });
            min_indent = bracket.outer_min;
            next = bracket.parent;
        }
        self.stack.reverse();
        self.brackets.truncate(cut);
        self.line_open.truncate(from);
        self.line_open.resize(lines, NONE);
        self.line_min.truncate(from);
        self.line_min.resize(lines, NONE);
        self.line_first.truncate(from);
        self.line_first.reserve(lines + 1 - from);
        for line in from..lines {
            self.line_min[line] = self.stack.last().map_or(NONE, |open| open.min_indent);
            if let Some(indent) = self.lines[line].indent
                && let Some(top) = self.stack.last_mut()
            {
                top.min_indent = top.min_indent.min(indent);
            }
            self.line_open[line] = self.stack.last().map_or(NONE, |open| open.index);
            self.line_first.push(self.brackets.len() as u32);
            for index in 0..self.lines[line].brackets.len() {
                let raw = self.lines[line].brackets[index];
                if raw.open {
                    let parent = self.stack.last().map_or(NONE, |open| open.index);
                    let outer_min = self.stack.last().map_or(NONE, |open| open.min_indent);
                    let level = self.stack.len() as u32;
                    let index = self.brackets.len() as u32;
                    self.brackets.push(Bracket {
                        line: line as u32,
                        col: raw.col,
                        cells: raw.cells,
                        ty: raw.ty,
                        open: true,
                        level,
                        partner: NONE,
                        parent,
                        guide: NONE,
                        outer_min,
                    });
                    self.stack.push(OpenBracket {
                        index,
                        min_indent: NONE,
                    });
                    self.open_counts[raw.ty as usize] += 1;
                    continue;
                }
                // 栈中没有这种开括号时不可能配上，不必扫描整个栈。
                let matched = if self.open_counts[raw.ty as usize] == 0 {
                    None
                } else {
                    self.stack
                        .iter()
                        .rposition(|open| self.brackets[open.index as usize].ty == raw.ty)
                };
                let index = self.brackets.len() as u32;
                match matched {
                    Some(position) => {
                        let open = self.stack[position].index;
                        // 一并出栈的未闭合括号位于该括号对之内，它们的内容也计入最小缩进。
                        let mut indent = NONE;
                        for popped in &self.stack[position..] {
                            let ty = self.brackets[popped.index as usize].ty as usize;
                            self.open_counts[ty] -= 1;
                            indent = indent.min(popped.min_indent);
                        }
                        self.stack.truncate(position);
                        if let Some(outer) = self.stack.last_mut() {
                            outer.min_indent = outer.min_indent.min(indent);
                        }
                        self.brackets[open as usize].partner = index;
                        self.brackets[open as usize].guide = self.brackets[open as usize]
                            .cells
                            .min(raw.cells)
                            .min(indent);
                        let level = self.brackets[open as usize].level;
                        let parent = self.brackets[open as usize].parent;
                        self.brackets.push(Bracket {
                            line: line as u32,
                            col: raw.col,
                            cells: raw.cells,
                            ty: raw.ty,
                            open: false,
                            level,
                            partner: open,
                            parent,
                            guide: NONE,
                            outer_min: NONE,
                        });
                    }
                    None => {
                        let level = self.stack.len() as u32;
                        let parent = self.stack.last().map_or(NONE, |open| open.index);
                        self.brackets.push(Bracket {
                            line: line as u32,
                            col: raw.col,
                            cells: raw.cells,
                            ty: raw.ty,
                            open: false,
                            level,
                            partner: NONE,
                            parent,
                            guide: NONE,
                            outer_min: NONE,
                        });
                    }
                }
            }
        }
        self.line_first.push(self.brackets.len() as u32);
    }
}

/// [`Brackets::enclosing`] 的迭代器：从最内层到最外层。
pub struct Enclosing<'a> {
    brackets: &'a [Bracket],
    next: u32,
}

impl Iterator for Enclosing<'_> {
    type Item = u32;

    fn next(&mut self) -> Option<Self::Item> {
        if self.next == NONE {
            return None;
        }
        let bracket = self.brackets.get(self.next as usize)?;
        let index = self.next;
        self.next = bracket.parent;
        Some(index)
    }
}

/// [`Brackets::opening_on`] 的迭代器：只交出这一行上开始的开括号。
pub struct OpeningOn<'a> {
    brackets: &'a [Bracket],
    next: usize,
    end: usize,
    line: usize,
}

impl Iterator for OpeningOn<'_> {
    type Item = u32;

    fn next(&mut self) -> Option<Self::Item> {
        while self.next < self.end {
            let index = self.next as u32;
            self.next += 1;
            let bracket = &self.brackets[index as usize];
            if bracket.open && bracket.line as usize == self.line {
                return Some(index);
            }
        }
        None
    }
}

/// 逐行分析的缓冲区，跨行复用。
struct Scanner {
    tab_width: usize,
    tokens: Vec<Token>,
}

impl Scanner {
    fn new(tab_width: usize) -> Self {
        Self {
            tab_width,
            tokens: Vec::new(),
        }
    }

    fn analyze_tokens(&mut self, text: &impl Lines, line: usize) -> LineRecord {
        let content = text.line_prefix(line, MAX_LINE_BYTES);
        let source = std::borrow::Cow::from(content.slice());
        let (brackets, literals) = if limn_cache::short(&source) {
            detect(&source, &self.tokens, self.tab_width)
        } else {
            Default::default()
        };
        LineRecord {
            indent: indent_of(&source, self.tab_width),
            brackets,
            literals,
            valid: true,
        }
    }
}

/// 返回 `line` 行首非空白字符所在的显示列；整行只有空白时为 `None`。
fn indent_of(line: &str, tab_width: usize) -> Option<u32> {
    let mut cells = 0usize;
    let mut behind = text::Behind::default();
    for c in line.chars() {
        if c != ' ' && c != '\t' {
            return Some(cells as u32);
        }
        cells += behind.cells(c, cells, tab_width);
    }
    None
}

/// 检出代码括号，按需记录受词法范围屏蔽的括号列。
fn detect(line: &str, tokens: &[Token], tab_width: usize) -> (Box<[RawBracket]>, Box<[u16]>) {
    let mut out = Vec::new();
    let mut excluded = Vec::new();
    let mut token = 0;
    let mut cells = 0usize;
    let mut behind = text::Behind::default();
    for (col, c) in line.chars().enumerate() {
        if let Some(kind) = bracket_kind(c) {
            while tokens.get(token).is_some_and(|token| token.end <= col) {
                token += 1;
            }
            let quoted = tokens
                .get(token)
                .is_some_and(|token| token.start <= col && is_quoted(token.kind));
            if !quoted {
                out.push(RawBracket {
                    col: col as u32,
                    cells: cells as u32,
                    ty: kind.ty,
                    open: kind.open,
                });
            } else {
                excluded.push(col as u16);
            }
        }
        cells += behind.cells(c, cells, tab_width);
    }
    (out.into_boxed_slice(), excluded.into_boxed_slice())
}

impl Highlighter {
    /// 返回一个函数，判断第几行第几列的括号是否位于注释或字符串中，所在的行按需分析。
    pub fn quoted_brackets<'a>(
        &'a mut self,
        text: &'a impl Lines,
    ) -> impl FnMut(usize, usize) -> bool + 'a {
        let mut tokens = Vec::new();
        let mut read = None;
        move |line, col| {
            if read != Some(line) {
                self.tokens_for(text, line, &mut tokens, limn_cache::Read::Brackets);
                read = Some(line);
            }
            let at = tokens.partition_point(|token| token.end <= col);
            (tokens.get(at)).is_some_and(|token| token.start <= col && is_quoted(token.kind))
        }
    }
}

/// 类别为 `kind` 的 token 中的括号不参与配对。
fn is_quoted(kind: TokenKind) -> bool {
    matches!(
        kind,
        TokenKind::Comment | TokenKind::String | TokenKind::Escape
    )
}
