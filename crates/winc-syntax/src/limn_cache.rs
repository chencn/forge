//! 将连续词法分析得到的字节范围转换成紧凑的行内字符范围。

use std::cell::{Cell, RefCell};
use std::ops::{ControlFlow, Range};

use winc_core::text::{Lines, MAX_LINE_BYTES, MAX_LINE_CHARS};

use crate::{Language, Token, TokenKind, limn_tokens};

/// 单次读取的字节上限，用于限制跳转时的工作量。
pub(crate) const EXACT_LIMIT: usize = 512 * 1024;
/// 近似分析的行块宽度。每个行块从前一个行块开始分析，用于远处的跳转。
pub(crate) const LIMN_WINDOW: usize = 96;
/// 精确缓存沿滚动方向预读的行数下限。
const WINDOW_AHEAD: usize = 128;
/// 编辑后续扫未变后缀时额外预读的行数。
const REPAIR_AHEAD: usize = 16;
/// 普通前视最多检查 256 字节，每字节至多跨一行。
const LOOKAHEAD: usize = 256;
/// 行起始条目中表示该行从字面量内部开始的标志。
const QUOTED: u32 = 1 << 31;
/// 保留相邻窗口以供同一帧中的编辑区和粘滞行复用。
const WINDOWS: usize = 4;

/// 一段行内着色范围，起点与终点以字符计。
#[derive(Clone, Debug)]
struct Compact {
    start: u16,
    end: u16,
    kind: TokenKind,
    /// 保存正则范围及其括号是否参与配对。
    flags: u8,
}

/// 调用方需要的范围类别。
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Read {
    Color,
    Code,
    Brackets,
}

/// 一段连续代码的词法缓存，供文档及嵌入区域共用。
#[derive(Clone, Debug, Default)]
pub(crate) struct Cache {
    exact: Track,
    runtime: Option<crate::runtime::Source>,
    windows: Vec<Track>,
    /// 最近一次编辑的首行，与收敛行一起给出重新分析过的范围。
    edit: Option<usize>,
}

/// 连续各行的偏移表和共用的着色范围数组。
#[derive(Clone, Debug, Default)]
struct Rows {
    from: usize,
    starts: Vec<u32>,
    tokens: Vec<Compact>,
    /// 各行行首续扫状态在 `states` 中的编号。
    checkpoints: Vec<u16>,
    /// 本段各行共用的续扫状态。
    states: Vec<Resume>,
}

/// 行首的续扫状态：limn 的扫描状态、该行是否从字面量内部开始，以及范围转换的状态。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Resume {
    checkpoint: limn::Checkpoint,
    quoted: bool,
    conversion: limn_tokens::State,
}

/// 该行行首没有可用的续扫状态。
const NO_CHECKPOINT: u16 = u16::MAX;
/// 该行行首处于初始状态，不需要保存。
const INITIAL: u16 = NO_CHECKPOINT - 1;
/// 每段保存的行数上限。
const PAGE: usize = 128;

/// 编辑后未变后缀在改动前和改动后的起始行。
#[derive(Clone, Copy, Debug)]
struct Suffix {
    old: usize,
    new: usize,
}

/// 分段保存范围，修改长度时只移动受影响段内的范围。
#[derive(Clone, Debug, Default)]
struct Track {
    /// 分析开始的行。
    origin: usize,
    /// 结果可供显示的首行，之前的各行只用于推算状态。
    visible: usize,
    /// 分析范围之后的首行。
    limit: usize,
    /// 有效结果之后的首行。
    valid: usize,
    pages: Vec<Rows>,
    /// 编辑后尚待续扫确认的未变后缀在改动后的起始行。
    suffix: Option<usize>,
    /// 续扫状态与改动前一致的行。
    converged: Option<usize>,
}

impl Track {
    fn row(&self, line: usize) -> Option<&Rows> {
        let index = self.pages.partition_point(|page| page.from <= line);
        self.pages
            .get(index.checked_sub(1)?)
            .filter(|page| page.has(line))
    }

    fn cached(&self, line: usize) -> Option<&Rows> {
        (self.visible <= line && line < self.valid)
            .then(|| self.row(line))
            .flatten()
    }

    fn checkpoint(&self, line: usize) -> Option<Resume> {
        if line == self.origin {
            return Some(Resume::default());
        }
        self.row(line)?.checkpoint(line)
    }

    fn restart(&self, line: usize) -> (usize, Resume) {
        // 待确认的后缀可能保留了 `valid` 处的旧续扫状态。
        let verified_end = self
            .valid
            .saturating_sub(usize::from(self.suffix.is_some()));
        let mut line = line.min(verified_end).max(self.origin);
        loop {
            if let Some(state) = self.checkpoint(line) {
                return (line, state);
            }
            line -= 1;
        }
    }

    fn replace(&mut self, from: usize, end: usize, fresh: Rows) {
        let start = self.pages.partition_point(|page| page.end() <= from);
        let finish = self
            .pages
            .partition_point(|page| page.from < end)
            .max(start);
        let mut replacement = Vec::new();
        if let Some(page) = self.pages.get(start).filter(|page| page.from < from) {
            replacement.push(page.slice(page.from..from));
        }
        let new_end = fresh.end();
        let mut page_from = fresh.from;
        while page_from < new_end {
            let page_end = (page_from + PAGE).min(new_end);
            push_page(&mut replacement, fresh.slice(page_from..page_end));
            page_from = page_end;
        }
        if let Some(page) = finish.checked_sub(1).and_then(|i| self.pages.get(i))
            && end < page.end()
        {
            let mut tail = page.slice(end..page.end());
            tail.from = new_end;
            push_page(&mut replacement, tail);
        }
        let count = replacement.len();
        self.pages.splice(start..finish, replacement);
        if end != new_end {
            for page in &mut self.pages[start + count..] {
                page.from = page.from - end + new_end;
            }
        }
    }

    fn fill(
        &mut self,
        language: &Language,
        buffer: &Buffer,
        checkpoint: &Resume,
        keep: usize,
        runtime: Option<&crate::runtime::Source>,
    ) {
        let from = buffer.from;
        let old_end = self.pages.last().map_or(from, Rows::end);
        let mut fresh = Rows {
            from,
            ..Rows::default()
        };
        let stop = fresh.fill(
            language,
            buffer,
            checkpoint,
            runtime,
            |line, checkpoint, conversion, quoted| {
                line < keep
                    && !self.suffix.is_some_and(|suffix| {
                        line >= suffix
                            && self.checkpoint(line).is_some_and(|old| {
                                old.quoted == quoted
                                    && old.checkpoint == *checkpoint
                                    && old.conversion == *conversion
                            })
                    })
            },
        );
        fresh.truncate(keep);
        let end = fresh.end();
        let converged = stop.is_some_and(|line| line < keep);
        if end > from {
            self.replace(from, end.min(old_end).max(from), fresh);
        }
        self.valid = if converged {
            self.converged = stop;
            self.suffix = None;
            old_end
        } else {
            end
        };
        if self.valid >= old_end {
            self.suffix = None;
        }
    }

    fn discard(&mut self, line: usize) {
        let cut = self.pages.partition_point(|page| page.from < line);
        self.pages.truncate(cut);
        if let Some(last) = self.pages.last_mut() {
            last.truncate(line);
        }
        self.valid = self.valid.min(line);
        self.suffix = None;
    }

    fn invalidate(&mut self, first: usize, suffix: Option<Suffix>) {
        self.converged = None;
        if first >= self.valid && self.suffix.is_none() {
            return;
        }
        if let Some(suffix) = suffix.filter(|s| {
            self.suffix.is_none() && self.pages.last().is_some_and(|page| page.end() > s.old)
        }) {
            if suffix.old != suffix.new {
                self.replace(
                    first,
                    suffix.old,
                    Rows {
                        from: suffix.new,
                        ..Rows::default()
                    },
                );
            }
            self.valid = self.valid.min(first);
            self.suffix = Some(suffix.new);
        } else {
            self.discard(first.min(self.valid));
        }
    }
}

fn push_page(pages: &mut Vec<Rows>, mut rows: Rows) {
    if let Some(last) = pages.last_mut()
        && last.end() == rows.from
        && last.starts.len() + rows.starts.len() <= PAGE
    {
        let offset = last.tokens.len() as u32;
        last.starts
            .extend(rows.starts.into_iter().map(|n| n + offset));
        last.tokens.append(&mut rows.tokens);
        for id in rows.checkpoints {
            let id = match id {
                INITIAL | NO_CHECKPOINT => id,
                _ => {
                    let state = &rows.states[usize::from(id)];
                    intern(
                        &mut last.states,
                        &state.checkpoint,
                        &state.conversion,
                        state.quoted,
                    )
                }
            };
            last.checkpoints.push(id);
        }
    } else {
        pages.push(rows);
    }
}

fn intern(
    states: &mut Vec<Resume>,
    checkpoint: &limn::Checkpoint,
    conversion: &limn_tokens::State,
    quoted: bool,
) -> u16 {
    if checkpoint.is_initial() && !quoted && conversion.is_initial() {
        return INITIAL;
    }
    let recent = states.len().saturating_sub(8);
    if let Some(index) = states[recent..].iter().rposition(|saved| {
        saved.quoted == quoted && saved.checkpoint == *checkpoint && saved.conversion == *conversion
    }) {
        return (recent + index) as u16;
    }
    if states.len() >= usize::from(INITIAL) {
        return NO_CHECKPOINT;
    }
    let index = states.len() as u16;
    states.push(Resume {
        checkpoint: checkpoint.clone(),
        quoted,
        conversion: conversion.clone(),
    });
    index
}

impl Rows {
    fn end(&self) -> usize {
        self.from + self.starts.len()
    }

    fn has(&self, line: usize) -> bool {
        (self.from..self.end()).contains(&line)
    }

    fn truncate(&mut self, line: usize) {
        let kept = line.saturating_sub(self.from);
        if let Some(&offset) = self.starts.get(kept) {
            self.tokens.truncate((offset & !QUOTED) as usize);
            self.starts.truncate(kept);
            self.checkpoints.truncate(kept);
        }
    }

    fn row(&self, line: usize) -> Option<(bool, &[Compact])> {
        let i = line.checked_sub(self.from)?;
        let start = *self.starts.get(i)?;
        let end = self
            .starts
            .get(i + 1)
            .map_or(self.tokens.len(), |n| (n & !QUOTED) as usize);
        Some((
            start & QUOTED != 0,
            &self.tokens[(start & !QUOTED) as usize..end],
        ))
    }

    fn slice(&self, range: Range<usize>) -> Self {
        let first = range.start - self.from;
        let last = range.end - self.from;
        let start = (self.starts[first] & !QUOTED) as usize;
        let end = self
            .starts
            .get(last)
            .map_or(self.tokens.len(), |n| (n & !QUOTED) as usize);
        let mut rows = Self {
            from: range.start,
            starts: self.starts[first..last]
                .iter()
                .map(|n| n - start as u32)
                .collect(),
            tokens: self.tokens[start..end].to_vec(),
            checkpoints: vec![NO_CHECKPOINT; last - first],
            states: Vec::new(),
        };
        for (index, &id) in self.checkpoints[first..last].iter().enumerate() {
            rows.checkpoints[index] = match id {
                INITIAL | NO_CHECKPOINT => id,
                _ => {
                    let state = &self.states[usize::from(id)];
                    intern(
                        &mut rows.states,
                        &state.checkpoint,
                        &state.conversion,
                        state.quoted,
                    )
                }
            };
        }
        rows
    }

    fn checkpoint(&self, line: usize) -> Option<Resume> {
        match self
            .checkpoints
            .get(line.checked_sub(self.from)?)
            .copied()?
        {
            NO_CHECKPOINT => None,
            INITIAL => Some(Resume::default()),
            id => Some(self.states[usize::from(id)].clone()),
        }
    }

    /// 从已读取的代码生成各行的着色范围。起始行之前的代码仅提供词法上下文。
    fn fill(
        &mut self,
        language: &Language,
        input: &Buffer,
        initial: &Resume,
        runtime: Option<&crate::runtime::Source>,
        mut save: impl FnMut(usize, &limn::Checkpoint, &limn_tokens::State, bool) -> bool,
    ) -> Option<usize> {
        let (mut from, mut start) = (input.from, 0);
        // 无法读取的行隔开近似分析段，避免把之前未闭合的注释带入后续代码。
        for lines in input.lines.split_inclusive(|line| line.skipped) {
            let last = &lines[lines.len() - 1];
            let end = if last.skipped {
                last.bytes.end
            } else {
                input.source.len()
            };
            let checkpoint = if start == 0 {
                initial
            } else {
                &Resume::default()
            };
            if let Some(stop) = self.fill_run(
                language,
                &input.source,
                start..end,
                from,
                lines,
                checkpoint,
                runtime,
                &mut save,
            ) {
                return Some(stop);
            }
            from += lines.len();
            start = end + usize::from(input.source.as_bytes().get(end) == Some(&b'\n'));
        }
        None
    }

    #[allow(clippy::too_many_arguments)]
    fn fill_run(
        &mut self,
        language: &Language,
        input: &str,
        range: Range<usize>,
        from: usize,
        lines: &[Row],
        initial: &Resume,
        runtime: Option<&crate::runtime::Source>,
        save: &mut impl FnMut(usize, &limn::Checkpoint, &limn_tokens::State, bool) -> bool,
    ) -> Option<usize> {
        let first = self.end() - from;
        if first >= lines.len() {
            return None;
        }
        let (mut row, mut cursor, mut col) = (first, lines[first].bytes.start, lines[first].column);
        self.starts
            .push(self.tokens.len() as u32 | if initial.quoted { QUOTED } else { 0 });
        let mut checkpoints = Vec::new();
        let last_literal = Cell::new(false);
        let pending_payload = Cell::new(false);
        let offset = from + first - self.from;
        let base = range.start;
        let source = &input[range];
        let ascii = source.is_ascii();
        let mut block = matches!(language.id, "ruby" | "yaml").then(BlockLiteral::default);
        let first_byte = cursor - base;
        let emit = |span: Range<usize>, kind, flags| {
            last_literal.set(is_literal(kind));

            let block_start = block
                .as_mut()
                .and_then(|block| block.first_payload(language.id, source, &span, kind))
                .map(|start| start + base);
            pending_payload.set(block.as_ref().is_some_and(|block| block.body.is_some()));
            if span.end <= first_byte {
                return true;
            }
            let span = span.start + base..span.end + base;
            while let Some(line) = lines.get(row).filter(|line| line.bytes.start <= span.end) {
                if block_start == Some(line.bytes.start)
                    || (span.start < line.bytes.start
                        && span.end > line.bytes.start
                        && (is_literal(kind) || flags & limn_tokens::REGEX != 0))
                {
                    self.starts[row - first + offset] |= QUOTED;
                }
                let start = span.start.max(line.bytes.start).max(cursor);
                let end = span.end.min(line.bytes.end);
                if line.color && start < end && (kind.is_some() || flags != 0) {
                    let width = if ascii {
                        col += start - cursor;
                        end - start
                    } else {
                        col += char_count(&input[cursor..start]);
                        char_count(&input[start..end])
                    };
                    self.tokens.push(Compact {
                        start: col as u16,
                        end: (col + width) as u16,
                        kind: kind.unwrap_or(TokenKind::Text),
                        flags,
                    });
                    col += width;
                    cursor = end;
                }
                if span.end <= line.bytes.end {
                    return true;
                }
                row += 1;
                if let Some(next) = lines.get(row) {
                    cursor = next.bytes.start;
                    col = next.column;
                    self.starts.push(self.tokens.len() as u32);
                }
            }
            row < lines.len()
        };
        let mut stopped = None;
        let mut checkpoint_at =
            |byte: usize, checkpoint: &limn::Checkpoint, conversion: &limn_tokens::State| {
                let Ok(index) = lines.binary_search_by_key(&(byte + base), |line| line.bytes.start)
                else {
                    return true;
                };
                if pending_payload.get() {
                    return true;
                }
                let quoted = if runtime.is_some() {
                    crate::runtime::quoted().unwrap_or(false)
                } else {
                    !checkpoint.is_initial() && last_literal.get()
                };
                let line = from + index;
                if !save(line, checkpoint, conversion, quoted) {
                    stopped = Some(line);
                    return false;
                }
                let id = intern(&mut self.states, checkpoint, conversion, quoted);
                checkpoints.push((line, id, quoted));
                true
            };
        if let Some(runtime) = runtime {
            runtime.each(source, &initial.checkpoint, emit, |byte, checkpoint| {
                checkpoint_at(byte, checkpoint, &initial.conversion)
            });
        } else {
            limn_tokens::each_from(
                language,
                source,
                0,
                &initial.checkpoint,
                &initial.conversion,
                emit,
                checkpoint_at,
            );
        }
        let end = stopped.unwrap_or(from + lines.len());
        self.starts
            .resize(end - self.from, self.tokens.len() as u32);
        self.checkpoints.resize(end - self.from, NO_CHECKPOINT);
        if from >= self.from && from < end {
            let id = intern(
                &mut self.states,
                &initial.checkpoint,
                &initial.conversion,
                initial.quoted,
            );
            self.checkpoints[from - self.from] = id;
        }
        for (line, id, quoted) in checkpoints {
            let index = line - self.from;
            self.checkpoints[index] = id;
            if quoted {
                self.starts[index] |= QUOTED;
            }
        }
        stopped
    }
}

/// 根据定界符识别从首个词法范围开始才着色的多行字面量。
#[derive(Default)]
struct BlockLiteral {
    body: Option<usize>,
    indent: usize,
}

impl BlockLiteral {
    fn first_payload(
        &mut self,
        language: &str,
        source: &str,
        span: &Range<usize>,
        kind: Option<TokenKind>,
    ) -> Option<usize> {
        let ruby = language == "ruby";
        let token = &source[span.clone()];
        if let Some(body) = self.body {
            if span.end <= body {
                return None;
            }
            let start = span.start.max(body);
            let content = &source[start..span.end];
            let literal = kind == Some(TokenKind::String)
                || (ruby && kind == Some(TokenKind::Keyword) && token.starts_with("#{"));
            if literal {
                self.body = None;
                let line = source[body..start]
                    .rfind('\n')
                    .map_or(body, |at| body + at + 1);
                let indent = &source[line..start];
                return (indent.trim_matches([' ', '\t']).is_empty()
                    && (ruby || indent.len() > self.indent))
                    .then_some(line);
            }
            if content.trim_ascii().is_empty() || (!ruby && kind == Some(TokenKind::Comment)) {
                return None;
            }
            self.body = None;
        }

        let before = &source[..span.start];
        let opens = if ruby {
            kind == Some(TokenKind::Keyword)
                && !token.starts_with("#{")
                && ["<<", "<<-", "<<~"]
                    .iter()
                    .any(|opener| before.ends_with(opener))
        } else {
            kind.is_none()
                && matches!(token.as_bytes(), [b'|' | b'>', suffix @ ..] if suffix.len() <= 2
                    && suffix.iter().all(|b| matches!(b, b'+' | b'-' | b'1'..=b'9')))
        };
        if opens {
            self.body =
                memchr::memchr(b'\n', &source.as_bytes()[span.end..]).map(|at| span.end + at + 1);
            if !ruby {
                let prefix = before.rsplit('\n').next().unwrap_or_default();
                self.indent = prefix.bytes().take_while(|&byte| byte == b' ').count();
            }
        }
        None
    }
}

struct Row {
    bytes: Range<usize>,
    column: usize,
    color: bool,
    skipped: bool,
}

/// 暂存本次分析的代码及其行边界。嵌入代码另存起始列，用于还原行内位置。
#[derive(Default)]
pub(crate) struct Buffer {
    source: String,
    lines: Vec<Row>,
    from: usize,
}

impl Buffer {
    /// 记录一行的内容。超长行只提供词法上下文，缺失的行隔开分析段。
    pub(crate) fn push(
        &mut self,
        content: Option<&str>,
        column: usize,
        ending: bool,
        limit: usize,
    ) -> bool {
        let line = content.unwrap_or_default();
        if self.source.len() + line.len() + usize::from(ending) > limit {
            return false;
        }
        let start = self.source.len();
        self.source.push_str(line);
        self.lines.push(Row {
            bytes: start..self.source.len(),
            column,
            color: short(line),
            skipped: content.is_none(),
        });
        if ending {
            self.source.push('\n');
        }
        true
    }

    fn reset(&mut self, from: usize) {
        self.from = from;
        self.source.clear();
        self.lines.clear();
    }

    /// 在总字节上限内读取指定范围，保留跨行注释所需的超长行。
    fn read(
        &mut self,
        text: &impl Lines,
        language: &Language,
        range: Range<usize>,
        limit: usize,
    ) -> bool {
        let scan_long = scan_long_lines(language);
        let cap = if scan_long {
            limit.min(EXACT_LIMIT)
        } else {
            MAX_LINE_BYTES
        };
        text.visit_short_lines(range.start, cap, |line, _, content| {
            let content = if scan_long {
                content
            } else {
                Some(content.filter(|line| short(line)).unwrap_or_default())
            };
            if line >= range.end || !self.push(content, 0, line + 1 < text.line_count(), limit) {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        });
        self.lines.len() == range.len()
    }
}

thread_local! {
    static BUFFER: RefCell<Buffer> = RefCell::new(Buffer::default());
}

impl Cache {
    pub(crate) fn with_runtime(source: crate::runtime::Source) -> Self {
        Self {
            runtime: Some(source),
            ..Self::default()
        }
    }

    /// 在同一词法上下文中复查定界符，区别字符串的起始引号与结束引号。
    pub(crate) fn closes_quote(
        &self,
        language: &Language,
        text: &impl Lines,
        line: usize,
        column: usize,
        budget: usize,
    ) -> bool {
        let (from, state) = self.exact.restart(line);
        if line - from > budget {
            return false;
        }
        BUFFER.with_borrow_mut(|buffer| {
            buffer.reset(from);
            if !buffer.read(text, language, from..line + 1, EXACT_LIMIT)
                || buffer.lines.iter().any(|row| row.skipped)
                || column >= buffer.lines[line - from].bytes.len()
            {
                return false;
            }
            let at = buffer.lines[line - from].bytes.start + column;
            let source = &mut buffer.source;
            let (grammar, registry) = if let Some(runtime) = &self.runtime {
                (&runtime.grammar, Some(runtime.grammars.as_ref()))
            } else {
                (
                    language.limn.expect("缺少词法规则")(),
                    limn_tokens::registry(language),
                )
            };
            let string_end = |source: &str| {
                let mut end = at;
                limn::scan_from(
                    source,
                    0,
                    &state.checkpoint,
                    Some(grammar),
                    registry,
                    |token| {
                        let (start, stop) = token.span();
                        if start <= at && at < stop && token.kind == limn::TokenKind::String {
                            end = stop;
                        }
                    },
                    |offset, _| offset <= at,
                );
                end
            };
            let end = string_end(source);
            let quote = source.as_bytes()[at];
            let suffix = &source.as_bytes()[at..end];
            if suffix.is_empty()
                || !suffix
                    .iter()
                    .all(|&b| b == quote || (b == b'#' && grammar.name() == "rs"))
            {
                return false;
            }
            source.replace_range(at..end, "x");
            string_end(source) > at
        })
    }

    /// 标记受改动影响的行，后缀可确定时保留续读所需的旧状态。
    pub(crate) fn invalidate_from(&mut self, language: &Language, line: usize) -> Option<usize> {
        self.invalidate(line, invalidated_line(language, line), None)
    }

    pub(crate) fn invalidate_edit(
        &mut self,
        language: &Language,
        text: &impl Lines,
        line: usize,
        old_suffix: usize,
        new_suffix: usize,
    ) -> Option<usize> {
        let first = if let Some(start) = line.checked_sub(1).and_then(|n| text.line_byte_end(n))
            && lookahead(language).is_some()
        {
            exact_end(
                0..line,
                |n| text.line_byte_end(n),
                start.saturating_sub(LOOKAHEAD),
            )
        } else {
            invalidated_line(language, line)
        };
        self.invalidate(
            line,
            first,
            Some(Suffix {
                old: old_suffix,
                new: new_suffix,
            }),
        )
    }

    fn invalidate(&mut self, line: usize, first: usize, suffix: Option<Suffix>) -> Option<usize> {
        let exact = (first < self.exact.valid || self.exact.suffix.is_some())
            .then_some(first.min(self.exact.valid).max(self.exact.origin));
        self.edit = exact;
        if let Some(first) = exact {
            self.exact.invalidate(first, suffix);
        }
        self.windows.retain_mut(|window| {
            if line <= window.origin {
                return suffix.is_some_and(|s| s.old == s.new && s.old <= window.origin);
            }
            if first >= window.valid && window.suffix.is_none() {
                return true;
            }
            window.invalidate(first.max(window.origin), suffix);
            if let Some(suffix) = suffix {
                window.limit = window
                    .limit
                    .saturating_add(suffix.new)
                    .saturating_sub(suffix.old);
            }
            true
        });
        exact
    }

    pub(crate) fn prepare(&mut self, language: &Language, text: &impl Lines, line: usize) {
        self.prepare_with(
            language,
            line,
            0..text.line_count(),
            LIMN_WINDOW,
            |line| text.line_byte_end(line),
            |buffer, range, limit| buffer.read(text, language, range, limit),
        );
    }

    pub(crate) fn repaired_range(&self) -> Option<Range<usize>> {
        Some(self.edit?..self.exact.converged?)
    }

    pub(crate) fn exact_end(&self) -> usize {
        self.exact.pages.last().map_or(0, Rows::end)
    }

    pub(crate) fn comment_language(
        &self,
        host: &'static Language,
        line: usize,
    ) -> Option<&'static Language> {
        let state = self.rows(line)?.checkpoint(line)?;
        Some(state.conversion.comment_language(host))
    }

    /// 第 `line` 行行首是否已知位于 JSX 标签之间的文字中。
    ///
    /// 嵌在表达式中的标签没有续扫状态，此时看行首的缩进：标签之间的文字是唯一不着色又不参与
    /// 括号配对的范围。
    pub(crate) fn in_jsx_text(&self, line: usize) -> bool {
        let Some(rows) = self.rows(line) else {
            return false;
        };
        match rows.checkpoint(line) {
            Some(state) => state.conversion.in_jsx_text(),
            None => (rows.row(line).and_then(|(_, row)| row.first())).is_some_and(|span| {
                span.start == 0
                    && span.kind == TokenKind::Text
                    && span.flags == limn_tokens::NO_BRACKETS
            }),
        }
    }

    /// 补齐所需的行。字节偏移以该段代码起点为基准。
    pub(crate) fn prepare_with(
        &mut self,
        language: &Language,
        line: usize,
        bounds: Range<usize>,
        window_width: usize,
        bytes: impl Fn(usize) -> Option<usize>,
        mut read: impl FnMut(&mut Buffer, Range<usize>, usize) -> bool,
    ) {
        if !bounds.contains(&line) || self.exact.cached(line).is_some() {
            return;
        }
        if self.exact.pages.is_empty() {
            self.exact.origin = bounds.start;
            self.exact.valid = self.exact.valid.max(bounds.start);
        }
        let anchor = self
            .exact
            .pages
            .last()
            .map_or(bounds.start, Rows::end)
            .max(bounds.start);
        let base = if anchor > bounds.start {
            bytes(anchor - 1).unwrap_or_default()
        } else {
            0
        };
        let near = bytes(line).is_some_and(|n| n <= base.saturating_add(EXACT_LIMIT));
        BUFFER.with_borrow_mut(|buffer| {
            if near {
                while self.exact.cached(line).is_none() {
                    let track = &mut self.exact;
                    let previous = track.valid;
                    let target = if track.suffix.is_some() {
                        line.min(previous + WINDOW_AHEAD)
                    } else {
                        line
                    };
                    let (from, checkpoint) = track.restart(previous);
                    let before =
                        |line: usize| line.checked_sub(1).and_then(&bytes).unwrap_or_default();
                    let limit =
                        EXACT_LIMIT.saturating_add(before(previous).saturating_sub(before(from)));
                    let ahead = lookahead(language);
                    let prefetch = if track.suffix.is_some() {
                        REPAIR_AHEAD
                    } else {
                        WINDOW_AHEAD
                    };
                    let needed = (target + 1 + prefetch).min(bounds.end);
                    let end = if let Some(ahead) = ahead {
                        let cap = bytes(needed - 1).map(|n| n.saturating_add(ahead));
                        cap.map_or((needed + ahead).min(bounds.end), |cap| {
                            exact_end(needed..bounds.end, &bytes, cap)
                        })
                    } else {
                        bounds.end
                    };
                    buffer.reset(from);
                    read(buffer, from..end, limit);
                    let available = from + buffer.lines.len();
                    let keep = if let Some(ahead) = ahead
                        && available < bounds.end
                    {
                        let cap = available
                            .checked_sub(1)
                            .and_then(&bytes)
                            .map(|n| n.saturating_sub(ahead));
                        cap.map_or(available.saturating_sub(ahead), |cap| {
                            exact_end(from..available, &bytes, cap)
                        })
                        .max((target + 1).min(available))
                    } else {
                        available
                    };
                    track.fill(language, buffer, &checkpoint, keep, self.runtime.as_ref());
                    if track.valid <= previous {
                        break;
                    }
                }
            }
            if self.exact.cached(line).is_none()
                && let Some(window) = self
                    .windows
                    .iter_mut()
                    .find(|window| window.visible <= line && line < window.limit)
                && window.cached(line).is_none()
            {
                let (from, checkpoint) = window.restart(window.valid);
                let end = window.limit.min(bounds.end);
                buffer.reset(from);
                read(buffer, from..end, EXACT_LIMIT);
                window.fill(language, buffer, &checkpoint, end, self.runtime.as_ref());
            }
            if self.rows(line).is_none() {
                let mut width = window_width;
                loop {
                    let start = window_start(line, width);
                    let from = start.saturating_sub(width).max(bounds.start);
                    let end = (start + width).min(bounds.end);
                    buffer.reset(from);
                    let complete = read(buffer, from..end, EXACT_LIMIT);
                    if complete || width == 1 {
                        if self.windows.len() == WINDOWS {
                            self.windows.remove(0);
                        }
                        let lookback = start.saturating_sub(from).min(buffer.lines.len());
                        for row in &mut buffer.lines[..lookback] {
                            row.color = false;
                        }
                        let mut window = Track {
                            origin: from,
                            visible: start.max(bounds.start),
                            limit: end,
                            valid: from,
                            ..Track::default()
                        };
                        window.fill(
                            language,
                            buffer,
                            &Resume::default(),
                            end,
                            self.runtime.as_ref(),
                        );
                        self.windows.push(window);
                        break;
                    }
                    width /= 2;
                }
            }
            buffer.reset(0);
        });
        self.windows.retain(|window| {
            window
                .pages
                .last()
                .is_some_and(|page| page.end() > self.exact.valid)
        });
    }

    pub(crate) fn prepare_exact_range(
        &mut self,
        language: &Language,
        text: &impl Lines,
        range: Range<usize>,
    ) {
        let end = document_exact_end(text, range.end);
        if end > range.start {
            self.prepare(language, text, end - 1);
        }
    }

    fn rows(&self, line: usize) -> Option<&Rows> {
        self.exact
            .cached(line)
            .or_else(|| self.windows.iter().find_map(|window| window.cached(line)))
    }

    pub(crate) fn read(&self, line: usize, out: &mut Vec<Token>, read: Read) -> Option<bool> {
        let (quoted, row) = self.rows(line)?.row(line)?;
        if read != Read::Brackets {
            out.reserve(row.len());
        }
        out.extend(row.iter().filter_map(|span| {
            let kind = match read {
                Read::Code if span.flags & limn_tokens::REGEX != 0 => TokenKind::String,
                Read::Color | Read::Code if span.kind != TokenKind::Text => span.kind,
                Read::Brackets if span.flags & limn_tokens::NO_BRACKETS != 0 => TokenKind::String,
                _ => return None,
            };
            Some(Token {
                start: span.start.into(),
                end: span.end.into(),
                kind,
            })
        }));
        Some(quoted)
    }

    /// 只检查未改动行的括号位置是否仍被词法范围屏蔽。
    pub(crate) fn literals_match(&self, line: usize, old: &crate::brackets::LineRecord) -> bool {
        self.rows(line)
            .and_then(|rows| rows.row(line))
            .is_some_and(|(_, row)| {
                old.exclusions_match(|col| {
                    let index = row.partition_point(|s| usize::from(s.end) <= col);
                    row.get(index).is_some_and(|s| {
                        usize::from(s.start) <= col && s.flags & limn_tokens::NO_BRACKETS != 0
                    })
                })
            })
    }

    pub(crate) fn context(&self, line: usize) -> Option<usize> {
        if self.exact.cached(line).is_some() {
            return Some(0);
        }
        self.windows
            .iter()
            .find(|window| window.cached(line).is_some())
            .map(|window| window.origin + 1)
    }

    pub(crate) fn quoted(&self, line: usize) -> Option<bool> {
        self.rows(line)?.row(line).map(|(quoted, _)| quoted)
    }
}

/// 返回行所在的近似行块的起点。
pub(crate) fn window_start(line: usize, width: usize) -> usize {
    line / width * width
}

/// 返回文档中精确分析的结束行，不含该行。
pub(crate) fn document_exact_end(text: &impl Lines, end: usize) -> usize {
    exact_end(
        0..end.min(text.line_count()),
        |line| text.line_byte_end(line),
        EXACT_LIMIT,
    )
}

/// 按字节上限找出最后一个可读取行之后的位置。
fn exact_end(
    mut range: Range<usize>,
    bytes: impl Fn(usize) -> Option<usize>,
    limit: usize,
) -> usize {
    while range.start < range.end {
        let mid = range.start + (range.end - range.start) / 2;
        if bytes(mid).is_some_and(|n| n <= limit) {
            range.start = mid + 1;
        } else {
            range.end = mid;
        }
    }
    range.start
}

/// 前视能影响的前置行数。Ruby 和 Elixir 的部分字面量需要查找跨行结束符。
fn lookahead(language: &Language) -> Option<usize> {
    match language.id {
        "ruby" | "elixir" => None,
        _ => Some(LOOKAHEAD),
    }
}

/// 返回需要重新生成着色范围的首行。
pub(crate) fn invalidated_line(language: &Language, line: usize) -> usize {
    lookahead(language).map_or(0, |ahead| line.saturating_sub(ahead))
}

pub(crate) fn short(line: &str) -> bool {
    line.len() <= MAX_LINE_BYTES
        && (line.len() <= MAX_LINE_CHARS || line.chars().nth(MAX_LINE_CHARS).is_none())
}

pub(crate) fn scan_long_lines(language: &Language) -> bool {
    !language.block_comments.is_empty() || language.long_brackets.is_some()
}

fn char_count(s: &str) -> usize {
    s.as_bytes().iter().filter(|&&b| b & 0xc0 != 0x80).count()
}

fn is_literal(kind: Option<TokenKind>) -> bool {
    matches!(
        kind,
        Some(TokenKind::String | TokenKind::Escape | TokenKind::Comment)
    )
}

/// 取原始字节区间内的完整 UTF-8 字符。
pub(crate) fn clip_to_chars(
    source: &str,
    mut start: usize,
    mut end: usize,
) -> Option<Range<usize>> {
    if start >= end || end > source.len() {
        return None;
    }
    while !source.is_char_boundary(start) {
        start += 1;
    }
    while !source.is_char_boundary(end) {
        end -= 1;
    }
    (start < end).then_some(start..end)
}

/// 分析代码块，结果按行排列。
pub fn highlight_block(language: &'static Language, source: &str) -> Vec<Vec<Token>> {
    let language = language.rules();
    let text = ropey::Rope::from_str(source);
    let count = text.len_lines();
    let runtime = crate::runtime::has_builtin_rules(language.id)
        .then(|| crate::runtime::builtin().select_now(language.id))
        .flatten();
    if language.limn.is_some() || runtime.is_some() {
        BUFFER.with_borrow_mut(|buffer| {
            buffer.reset(0);
            buffer.read(&text, language, 0..count, usize::MAX);
            let mut rows = Rows::default();
            rows.fill(
                language,
                buffer,
                &Resume::default(),
                runtime.as_ref(),
                |_, _, _, _| true,
            );
            let cache = Cache {
                exact: Track {
                    valid: rows.end(),
                    pages: vec![rows],
                    ..Track::default()
                },
                ..Cache::default()
            };
            let result = (0..count)
                .map(|line| {
                    let mut out = Vec::new();
                    cache.read(line, &mut out, Read::Color);
                    out
                })
                .collect();
            buffer.reset(0);
            result
        })
    } else {
        vec![Vec::new(); count]
    }
}

/// 把 `source` 当作 Typst 代码模式（相当于 `#{` 之后的内容）分析，结果按行排列。
///
/// 代码模式下的 `let f(x) = ..` 没有前导 `#`，按文档模式分析会全部落为普通文本。这里在代码块前
/// 加一行 `#{` 进入代码模式，再去掉这一行的结果，其余各行的行号和列偏移与 `source` 一致。
pub fn highlight_typst_code(source: &str) -> Vec<Vec<Token>> {
    let Some(language) = crate::find("typst") else {
        return vec![Vec::new(); source.split('\n').count()];
    };
    let mut rows = highlight_block(language, &format!("#{{\n{source}"));
    rows.remove(0);
    rows
}
