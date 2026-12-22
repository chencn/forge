//! 补充 Make 的行首结构和展开范围，配方中的命令交由调用方按普通文字绘制。

use super::*;

type Span = (Range<usize>, TokenKind);

pub(super) fn each_from(
    source: &str,
    grammar: &limn::Grammar,
    first: usize,
    checkpoint: &limn::Checkpoint,
    initial: State,
    mut emit: impl FnMut(Range<usize>, Option<TokenKind>, u8) -> bool,
    mut save: impl FnMut(usize, &limn::Checkpoint, State) -> bool,
) {
    let make = RefCell::new(Make {
        state: initial,
        ..Make::default()
    });
    let mut lines = source[first..].split_inclusive('\n').peekable();
    let mut offset = first;
    let mut head = None;
    let stopped = Cell::new(false);
    let mut line = |text: &str, offset, head| {
        let mut make = make.borrow_mut();
        make.line(text.strip_suffix('\n').unwrap_or(text), head);
        make.spans.drain(..).all(|(span, kind)| {
            let span = span.start + offset..span.end + offset;
            let flags = if kind == TokenKind::Interpolation {
                0
            } else {
                NO_BRACKETS
            };
            emit(span, Some(kind), flags)
        })
    };
    limn::scan_from(
        &source[first..],
        first,
        checkpoint,
        Some(grammar),
        None,
        |raw| {
            if stopped.get() {
                return;
            }
            while let Some(&text) = lines.peek() {
                let end = offset + text.len();
                if raw.start as usize == offset + text.len() - text.trim_start_matches(' ').len() {
                    head = Some(raw.kind);
                }
                if (raw.end as usize) < end {
                    break;
                }
                lines.next();
                if !line(text, offset, head.take()) {
                    stopped.set(true);
                    return;
                }
                offset = end;
            }
        },
        |offset, checkpoint| {
            let more = !stopped.get() && save(offset, checkpoint, make.borrow().state);
            stopped.set(!more);
            more
        },
    );
    if !stopped.get() {
        for text in lines {
            if !line(text, offset, head.take()) {
                break;
            }
            offset += text.len();
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Context {
    Recipe,
    Value,
    Prerequisites,
    Condition,
    Paths,
    Names,
    Definition,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct State {
    continuation: Option<Context>,
    definitions: usize,
}

#[derive(Default)]
struct Make {
    state: State,
    spans: Vec<Span>,
    header: Vec<Span>,
}

impl Make {
    fn line(&mut self, line: &str, head: Option<L>) {
        let indent = line.len() - line.trim_start_matches(' ').len();
        if self.state.continuation.is_none() && head == Some(L::Comment) {
            push(&mut self.spans, indent..line.len(), TokenKind::Comment);
            return;
        }
        let mut start = indent;
        let context = if let Some(context) = self.state.continuation.take() {
            Some(context)
        } else if self.state.definitions == 0
            && let Some(recipe) = line.strip_prefix('\t')
        {
            start = 1 + recipe.bytes().take_while(|b| b"+@-".contains(b)).count();
            push(&mut self.header, 1..start, TokenKind::Keyword);
            Some(Context::Recipe)
        } else {
            self.directive(line, &mut start)
        };

        let bytes = line.as_bytes();
        let mut at = start;
        let mut separator = None;
        let mut end = line.len();
        while at < end {
            match bytes[at] {
                b'$' => at = expansion(line, at, &mut self.spans),
                b'\\'
                    if context != Some(Context::Recipe)
                        && matches!(bytes.get(at + 1), Some(b'\\' | b'#')) =>
                {
                    at += 2;
                }
                b'#' if context != Some(Context::Recipe) => {
                    push(&mut self.spans, at..end, TokenKind::Comment);
                    end = at;
                }
                b'=' | b':'
                    if (context.is_none() || context == Some(Context::Definition))
                        && separator.is_none() =>
                {
                    let min_start = self.spans.last().map_or(start, |(span, _)| span.end);
                    let (span, category) = separator_at(bytes, at, min_start);
                    at = span.end;
                    if context.is_none() || category == Context::Value {
                        separator = Some((span, category));
                    }
                }
                _ => at += 1,
            }
        }

        let mut context = context;
        let mut body = start..end;
        if let Some((op, category)) = &separator {
            let names = start..op.start;
            context = context.or(Some(*category));
            body.start = op.end;
            push(&mut self.header, op.clone(), TokenKind::Separator);
            if context == Some(Context::Definition) {
                self.definition_name(line, names);
            } else if *category == Context::Value {
                self.names(line, names, TokenKind::Variable, false);
            } else {
                self.names(line, names, TokenKind::Function, true);
            }
        }
        match context {
            Some(Context::Condition) => self.marks(bytes, body, b",", TokenKind::Separator),
            Some(Context::Paths) => self.marks(bytes, body, b"%", TokenKind::Builtin),
            Some(Context::Prerequisites) => self.marks(bytes, body, b"%*", TokenKind::Builtin),
            Some(Context::Names) => self.names(line, body, TokenKind::Variable, false),
            Some(Context::Definition) if separator.is_none() => self.definition_name(line, body),
            _ => {}
        }

        if let Some(context @ (Context::Recipe | Context::Value | Context::Prerequisites)) = context
            && end == bytes.len()
            && bytes.last() == Some(&b'\\')
            && self.spans.last().is_none_or(|(span, _)| span.end < end)
        {
            push(&mut self.header, end - 1..end, TokenKind::Escape);
            self.state.continuation = Some(context);
        }
        self.spans.append(&mut self.header);
        self.spans.sort_unstable_by_key(|(span, _)| span.start);
    }

    fn directive(&mut self, line: &str, start: &mut usize) -> Option<Context> {
        loop {
            let text = line[*start..].trim_start_matches([' ', '\t']);
            *start = line.len() - text.len();
            let word = text.split_ascii_whitespace().next().unwrap_or_default();
            let after = text[word.len()..].trim_ascii_start();
            if after.starts_with(['=', ':'])
                || ["+=", "?=", "!="].iter().any(|op| after.starts_with(op))
            {
                return None;
            }
            let context = match word {
                "override" | "private" | "export" => {
                    push(
                        &mut self.header,
                        *start..*start + word.len(),
                        TokenKind::Keyword,
                    );
                    *start += word.len();
                    if word == "export" && !after.contains('=') && !after.starts_with("define ") {
                        return Some(Context::Names);
                    }
                    continue;
                }
                "define" => {
                    self.state.definitions += 1;
                    Context::Definition
                }
                "endef" => {
                    self.state.definitions = self.state.definitions.saturating_sub(1);
                    Context::Value
                }
                _ if self.state.definitions > 0 => return Some(Context::Value),
                "-include" | "include" | "sinclude" | "vpath" => Context::Paths,
                "unexport" | "undefine" => Context::Names,
                "else" => {
                    push(
                        &mut self.header,
                        *start..*start + word.len(),
                        TokenKind::Keyword,
                    );
                    *start += word.len();
                    if ["ifeq", "ifneq", "ifdef", "ifndef"]
                        .contains(&after.split_ascii_whitespace().next().unwrap_or_default())
                    {
                        continue;
                    }
                    return Some(Context::Condition);
                }
                "ifeq" | "ifneq" | "ifdef" | "ifndef" | "endif" => Context::Condition,
                _ => return None,
            };
            push(
                &mut self.header,
                *start..*start + word.len(),
                TokenKind::Keyword,
            );
            *start += word.len();
            return Some(context);
        }
    }

    fn definition_name(&mut self, line: &str, body: Range<usize>) {
        let text = line[body.clone()].trim_ascii_start();
        let start = body.end - text.len();
        let end = text
            .find(|c: char| c.is_ascii_whitespace())
            .map_or(body.end, |at| start + at);
        self.names(line, start..end, TokenKind::Variable, false);
    }

    fn marks(&mut self, bytes: &[u8], body: Range<usize>, marks: &[u8], kind: TokenKind) {
        for span in gaps(&self.spans, body) {
            for at in span.filter(|&at| marks.contains(&bytes[at])) {
                push(&mut self.header, at..at + 1, kind);
            }
        }
    }

    fn names(&mut self, line: &str, range: Range<usize>, kind: TokenKind, patterns: bool) {
        for span in gaps(&self.spans, range) {
            let mut start = span.start;
            for at in span.clone() {
                let byte = line.as_bytes()[at];
                if byte.is_ascii_whitespace() || (patterns && byte == b'%') {
                    push(&mut self.header, start..at, kind);
                    if byte == b'%' {
                        push(&mut self.header, at..at + 1, TokenKind::Builtin);
                    }
                    start = at + 1;
                }
            }
            push(&mut self.header, start..span.end, kind);
        }
    }
}

fn gaps(spans: &[Span], range: Range<usize>) -> impl Iterator<Item = Range<usize>> + '_ {
    let mut start = range.start;
    spans
        .iter()
        .map(|(span, _)| span.start..span.end)
        .chain(std::iter::once(range.end..range.end))
        .map(move |span| {
            let gap = start..span.start.min(range.end);
            start = start.max(span.end);
            gap
        })
        .filter(|gap| !gap.is_empty())
}

fn push(spans: &mut Vec<Span>, span: Range<usize>, kind: TokenKind) {
    if !span.is_empty() {
        spans.push((span, kind));
    }
}

fn separator_at(bytes: &[u8], at: usize, min_start: usize) -> (Range<usize>, Context) {
    let tail = &bytes[at..];
    if let Some(op) = [b":::=".as_slice(), b"::=", b":=", b"="]
        .into_iter()
        .find(|op| tail.starts_with(op))
    {
        let start = if op == b"=" && at > min_start && b"?+!".contains(&bytes[at - 1]) {
            at - 1
        } else {
            at
        };
        (start..at + op.len(), Context::Value)
    } else {
        (
            at..at + if tail.starts_with(b"::") { 2 } else { 1 },
            Context::Prerequisites,
        )
    }
}

const FUNCTIONS: &str = "subst patsubst strip findstring filter filter-out sort word wordlist firstword lastword dir notdir suffix basename addsuffix addprefix join wildcard realpath abspath info error warning shell foreach if or and call eval value file guile origin flavor";

#[derive(Clone, Copy)]
enum Expansion {
    Variable(u8),
    Arguments(u8),
    Group(u8),
}

impl Expansion {
    fn close(self) -> u8 {
        match self {
            Self::Variable(close) | Self::Arguments(close) | Self::Group(close) => close,
        }
    }
}

fn open(line: &str, at: usize, close: u8, spans: &mut Vec<Span>) -> (usize, Expansion) {
    push(spans, at..at + 2, TokenKind::Interpolation);
    let start = at + 2;
    let len = line[start..]
        .bytes()
        .take_while(|b| b.is_ascii_lowercase() || *b == b'-')
        .count();
    let end = start + len;
    let name = &line[start..end];
    if line
        .as_bytes()
        .get(end)
        .is_some_and(u8::is_ascii_whitespace)
        && FUNCTIONS.split_ascii_whitespace().any(|func| func == name)
    {
        push(spans, start..end, TokenKind::Function);
        (end, Expansion::Arguments(close))
    } else {
        (start, Expansion::Variable(close))
    }
}

fn expansion(line: &str, start: usize, spans: &mut Vec<Span>) -> usize {
    let bytes = line.as_bytes();
    let mut at = start;
    let mut stack = Vec::new();
    loop {
        let next = match bytes.get(at + 1) {
            Some(b'(') => Some(b')'),
            Some(b'{') => Some(b'}'),
            _ => None,
        };
        if let Some(close) = next {
            let (end, frame) = open(line, at, close, spans);
            at = end;
            stack.push(frame);
        } else {
            let end = (at + 1).min(bytes.len());
            at = line[end..]
                .chars()
                .next()
                .map_or(end, |c| end + c.len_utf8());
            if at > end {
                push(spans, end - 1..at, TokenKind::Variable);
            }
        }

        while let Some(&frame) = stack.last() {
            let Some(&b) = bytes.get(at) else { return at };
            if b == b'$' {
                break;
            }
            if b == frame.close() {
                if !matches!(frame, Expansion::Group(_)) {
                    push(spans, at..at + 1, TokenKind::Interpolation);
                }
                stack.pop();
                at += 1;
            } else if matches!(frame, Expansion::Variable(_)) {
                let end = bytes[at..]
                    .iter()
                    .position(|&b| b == b'$' || b == frame.close())
                    .map_or(bytes.len(), |n| at + n);
                push(spans, at..end, TokenKind::Variable);
                at = end;
            } else {
                match b {
                    b'(' => stack.push(Expansion::Group(b')')),
                    b'{' => stack.push(Expansion::Group(b'}')),
                    b'%' | b'*' => push(spans, at..at + 1, TokenKind::Builtin),
                    b',' => push(spans, at..at + 1, TokenKind::Separator),
                    _ => {}
                }
                at += 1;
            }
        }
        if stack.is_empty() {
            return at;
        }
    }
}
