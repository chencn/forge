//! 将运行时规则接入 limn 的范围输出与续扫接口。

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ops::Range;
use std::sync::{Arc, Mutex, PoisonError};

use crate::TokenKind;
use crate::definition::{KINDS, Program, Rule, SKIP, WORD, action, mode_flags, role, rule_flags};
use crate::limn_cache::clip_to_chars;

use super::{colors, matcher};

const MAX_DEPTH: usize = 16;
const MAX_DELIMITER: usize = 128;
const MAX_STATES: usize = 4096;

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
struct Frame {
    mode: u16,
    count: u16,
    delimiter: Arc<str>,
    embed: Option<Embed>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Embed {
    target: Arc<str>,
    kind: u8,
    line: bool,
    resume: Option<usize>,
    quoted: bool,
}

#[derive(Debug, Default)]
struct States {
    by_stack: HashMap<Vec<Frame>, u32>,
    stacks: Vec<Vec<Frame>>,
    children: Vec<limn::Checkpoint>,
}

#[derive(Debug)]
pub(super) struct Compiled {
    program: Program,
    matchers: Vec<matcher::MatchMode>,
    states: Mutex<States>,
}

impl Compiled {
    pub(super) fn new(program: Program) -> Result<Self, String> {
        let matchers = matcher::compile(&program)?;
        Ok(Self {
            program,
            matchers,
            states: Mutex::default(),
        })
    }

    fn resume(&self, state: &[u8]) -> Vec<Frame> {
        let id = <[u8; 4]>::try_from(state).ok().map(u32::from_le_bytes);
        let mut stack = id
            .filter(|&id| id != 0)
            .and_then(|id| {
                self.states
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .stacks
                    .get(id as usize - 1)
                    .cloned()
            })
            .unwrap_or_else(|| vec![Frame::default()]);
        if state.is_empty()
            && let Some(mode) = self.program.first_line
        {
            stack.push(Frame {
                mode,
                ..Frame::default()
            });
        }
        stack
    }

    fn checkpoint(&self, emitter: &mut limn::Emitter<'_>, offset: usize, stack: &[Frame]) -> bool {
        if !emitter.wants_checkpoints() {
            return emitter.checkpoint(offset, &[]);
        }
        if [Frame::default()] == stack && self.program.first_line.is_none() {
            return colors::with_quoted(false, || emitter.checkpoint(offset, &[]));
        }
        let id = {
            let mut states = self.states.lock().unwrap_or_else(PoisonError::into_inner);
            if [Frame::default()] == stack {
                0
            } else if let Some(&id) = states.by_stack.get(stack) {
                id
            } else {
                if states.stacks.len() == MAX_STATES {
                    return true;
                }
                let id = states.stacks.len() as u32 + 1;
                states.stacks.push(stack.to_vec());
                states.by_stack.insert(stack.to_vec(), id);
                id
            }
        };
        let frame = stack.last().expect("起始模式存在");
        let kind = self.program.modes[usize::from(frame.mode)].kind;
        let quoted = frame.embed.as_ref().map_or(
            matches!(
                KINDS[usize::from(kind)].1,
                Some(TokenKind::String | TokenKind::Comment)
            ),
            |embed| embed.quoted,
        );
        colors::with_quoted(quoted, || emitter.checkpoint(offset, &id.to_le_bytes()))
    }

    pub(super) fn scan(&self, source: &str, emitter: &mut limn::Emitter<'_>) {
        let mut stack = self.resume(emitter.resume_state());
        let mut start = 0;
        let mut at = 0;
        let mut raw = Vec::new();
        let mut pending = None;
        let mut value = false;
        let mut limit = line_end(source, start);
        let mut fuel = line_fuel(limit - start);
        while at <= limit {
            let frame = stack.last().expect("起始模式存在");
            let mode_index = usize::from(frame.mode);
            let mode = &self.program.modes[mode_index];
            if let Some(embed) = &frame.embed {
                self.emit(source, &mut raw, emitter);
                let end = if embed.line {
                    source[at..]
                        .split_inclusive('\n')
                        .scan(at, |offset, line| {
                            let start = *offset;
                            *offset += line.len();
                            Some((start, line))
                        })
                        .find_map(|(at, line)| fence_closes(line, &frame.delimiter).then_some(at))
                } else {
                    source[at..]
                        .find(frame.delimiter.as_ref())
                        .map(|offset| at + offset)
                };
                let close = end.map(|end| {
                    let next = if embed.line {
                        line_end(source, end)
                    } else {
                        end + frame.delimiter.len()
                    };
                    Raw {
                        start: end,
                        end: next,
                        kind: embed.kind,
                        word: false,
                    }
                });
                if !self.embedded(source, at..end.unwrap_or(source.len()), &mut stack, emitter) {
                    return;
                }
                let Some(close) = close else { return };
                at = close.end;
                raw.push(close);
                stack.pop();
                start = source[..at].rfind('\n').map_or(0, |index| index + 1);
                limit = line_end(source, at);
                fuel = line_fuel(limit - start);
                continue;
            }
            if at == limit {
                self.emit(source, &mut raw, emitter);
                while stack.len() > 1
                    && self.program.modes[usize::from(stack.last().expect("起始模式存在").mode)]
                        .flags
                        & mode_flags::EOL_POP
                        != 0
                {
                    stack.pop();
                }
                if let Some(frame) = pending.take().filter(|_| stack.len() < MAX_DEPTH) {
                    stack.push(frame);
                }
                if limit == source.len() {
                    break;
                }
                start = limit + 1;
                if !self.checkpoint(emitter, start, &stack) {
                    break;
                }
                at = start;
                limit = line_end(source, start);
                value = false;
                fuel = line_fuel(limit - start);
                continue;
            }
            if mode.flags & mode_flags::UNTIL_DELIM != 0 && !frame.delimiter.is_empty() {
                let rest = &source[at..limit];
                let close = delimiter_end(rest, at == start, &frame.delimiter, mode.flags);
                if let Some((offset, end)) = close {
                    if mode.flags & mode_flags::DELIM_LINE != 0 {
                        raw.push(Raw {
                            start: at + offset,
                            end: at + end,
                            kind: mode.close,
                            word: false,
                        });
                    } else {
                        raw.push(Raw {
                            start: at,
                            end: at + end,
                            kind: mode.kind,
                            word: false,
                        });
                    }
                    at += end;
                    if stack.len() > 1 {
                        stack.pop();
                    }
                    continue;
                }
                if mode.flags & mode_flags::DELIM_LINE == 0
                    || (mode.rules.is_empty() && mode.base.is_none())
                {
                    raw.push(Raw {
                        start: at,
                        end: limit,
                        kind: mode.kind,
                        word: false,
                    });
                    at = limit;
                    continue;
                }
            }
            if fuel == 0 {
                at = limit;
                continue;
            }
            let bytes = &source.as_bytes()[start..limit];
            let pos = at - start;
            let found = self.find(mode_index, bytes, pos, value, &mut fuel);
            let Some((index, rule_index, end)) = found else {
                if mode.flags & mode_flags::FALLTHROUGH != 0 && stack.len() > 1 {
                    stack.pop();
                    continue;
                }
                let width = source[at..limit].chars().next().map_or(1, char::len_utf8);
                let end = at + width;
                raw.push(Raw {
                    start: at,
                    end,
                    kind: mode.kind,
                    word: false,
                });
                if !bytes[pos].is_ascii_whitespace() {
                    value = matches!(bytes[pos], b')' | b']' | b'}');
                }
                at = end;
                continue;
            };
            let rule = &self.program.modes[index].rules[rule_index];
            let parts = &self.matchers[index].parts[rule_index];
            let body = parts[0]
                .as_ref()
                .and_then(|lead| lead.find(bytes, pos, bytes.len(), &mut fuel))
                .map_or(pos, |(end, _)| end);
            let end = parts[1]
                .as_ref()
                .and_then(|body_match| body_match.find(bytes, body, bytes.len(), &mut fuel))
                .map_or(end, |(body_end, _)| body_end.min(end));
            let end = end
                .saturating_sub(usize::from(rule.ahead))
                .max(pos + 1)
                .min(bytes.len());
            let mut next = start + end;
            while next < limit && !source.is_char_boundary(next) {
                next += 1;
            }
            let body = start + body.min(end);
            let token = if rule.flags & rule_flags::LEAD_SPACE != 0 {
                next - source.as_bytes()[at..next].trim_ascii_start().len()
            } else {
                (body + usize::from(rule.lead)).min(next)
            };
            let kind = if rule.kind == WORD {
                self.keyword(source.get(body..next).unwrap_or_default())
            } else {
                rule.kind
            };
            let word = kind == WORD;
            let kind = if word { rule.fallback } else { kind };
            raw.push(Raw {
                start: token,
                end: next,
                kind,
                word,
            });
            let popped = rule.action == action::CLOSE && frame.count == 0;
            if rule.flags & rule_flags::VALUE != 0 {
                value = true;
            } else if rule.flags & rule_flags::NOT_VALUE != 0
                && (rule.action != action::CLOSE || popped)
            {
                value = false;
            } else if kind != SKIP {
                value =
                    word || matches!(
                        KINDS[usize::from(kind)].1,
                        Some(
                            TokenKind::Builtin
                                | TokenKind::Type
                                | TokenKind::String
                                | TokenKind::Number
                                | TokenKind::Property
                                | TokenKind::Variable
                        )
                    ) || matches!(source.as_bytes()[next - 1], b')' | b']' | b'}');
            }
            act(rule, &source[at..next], &mut stack, &mut pending);
            at = next;
        }
    }

    fn embedded(
        &self,
        source: &str,
        range: Range<usize>,
        stack: &mut [Frame],
        emitter: &mut limn::Emitter<'_>,
    ) -> bool {
        let embed = stack
            .last()
            .and_then(|frame| frame.embed.as_ref())
            .expect("内嵌模式存在");
        let grammar = emitter.lookup(&embed.target);
        let fallback = limn_kind(embed.kind);
        if range.is_empty() {
            return true;
        }
        let Some((grammar, registry)) = grammar
            .zip(colors::registry())
            .filter(|_| emitter.wants_checkpoints())
        else {
            emitter.embed(source, range.start, range.end, grammar, fallback);
            return true;
        };
        let checkpoint = embed
            .resume
            .and_then(|id| {
                self.states
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .children
                    .get(id)
                    .cloned()
            })
            .unwrap_or_default();
        let was_quoted = embed.quoted;
        let result = colors::descend(|| {
            let emitter = RefCell::new(&mut *emitter);
            let continued = Cell::new(true);
            let last_literal = Cell::new(was_quoted);
            limn::scan_from(
                &source[range.clone()],
                range.start,
                &checkpoint,
                Some(grammar),
                Some(&registry),
                |token| {
                    let (start, end) = token.span();
                    last_literal.set(matches!(
                        token.kind,
                        limn::TokenKind::String
                            | limn::TokenKind::Comment
                            | limn::TokenKind::Escape
                    ));
                    let kind = if token.kind == limn::TokenKind::Plain {
                        fallback
                    } else {
                        token.kind
                    };
                    emitter.borrow_mut().emit(start, end, kind);
                },
                |offset, checkpoint| {
                    let resume = if checkpoint.is_initial() {
                        None
                    } else {
                        let mut states = self.states.lock().unwrap_or_else(PoisonError::into_inner);
                        let index = states.children.iter().position(|saved| saved == checkpoint);
                        if index.is_none() && states.children.len() == MAX_STATES {
                            return true;
                        }
                        Some(index.unwrap_or_else(|| {
                            let id = states.children.len();
                            states.children.push(checkpoint.clone());
                            id
                        }))
                    };
                    let embed = stack
                        .last_mut()
                        .and_then(|frame| frame.embed.as_mut())
                        .expect("内嵌模式存在");
                    embed.resume = resume;
                    embed.quoted =
                        colors::quoted().unwrap_or(!checkpoint.is_initial() && last_literal.get());
                    let keep = self.checkpoint(&mut emitter.borrow_mut(), offset, stack);
                    continued.set(keep);
                    keep
                },
            );
            continued.get()
        });
        if let Some(continued) = result {
            return continued;
        }
        emitter.embed(source, range.start, range.end, None, fallback);
        true
    }

    fn keyword(&self, word: &str) -> u8 {
        if self.program.ignore_case {
            self.program
                .keywords
                .get(word.to_ascii_lowercase().as_str())
        } else {
            self.program.keywords.get(word)
        }
        .copied()
        .unwrap_or(WORD)
    }

    fn find(
        &self,
        mut mode: usize,
        bytes: &[u8],
        at: usize,
        value: bool,
        fuel: &mut usize,
    ) -> Option<(usize, usize, usize)> {
        loop {
            if let Some((end, rule)) = self.matchers[mode].find(bytes, at, bytes.len(), value, fuel)
            {
                return Some((mode, rule, end));
            }
            mode = usize::from(self.program.modes[mode].base?);
        }
    }

    fn emit(&self, source: &str, raw: &mut Vec<Raw>, emitter: &mut limn::Emitter<'_>) {
        let text = |token: &Raw| source.get(token.start..token.end).unwrap_or_default();
        let significant = |token: &Raw| token.kind != SKIP && !text(token).trim_ascii().is_empty();
        let mut previous = None;
        let mut next = 0;
        let mut output: Option<(std::ops::Range<usize>, TokenKind)> = None;
        for (index, token) in raw.iter().enumerate() {
            if next <= index {
                next = (index + 1..raw.len())
                    .find(|&i| significant(&raw[i]))
                    .unwrap_or(raw.len());
            }
            let from = if token.word { WORD } else { token.kind };
            let role = self.program.roles.iter().find(|rule| {
                rule.from == from
                    && match rule.condition {
                        role::AFTER => previous
                            .is_some_and(|previous| rule.words.iter().any(|word| previous == word)),
                        role::BEFORE => raw.get(next).is_some_and(|token| {
                            rule.words.iter().any(|word| text(token).starts_with(word))
                        }),
                        role::CAPITALIZED => crate::lexer::capitalized(text(token)),
                        _ => false,
                    }
            });
            if significant(token) {
                previous = Some(text(token));
            }
            let kind = role.map_or(token.kind, |rule| rule.to);
            let Some(kind) = KINDS[usize::from(kind)]
                .1
                .filter(|&kind| kind != TokenKind::Text)
            else {
                continue;
            };
            let Some(span) = clip_to_chars(source, token.start, token.end) else {
                continue;
            };
            if let Some((last, last_kind)) = &mut output
                && *last_kind == kind
                && last.end == span.start
                && matches!(kind, TokenKind::String | TokenKind::Comment)
            {
                last.end = span.end;
                continue;
            }
            if let Some((last, kind)) = output.replace((span, kind)) {
                colors::emit(source, last, kind, emitter);
            }
        }
        if let Some((span, kind)) = output {
            colors::emit(source, span, kind, emitter);
        }
        raw.clear();
    }
}

struct Raw {
    start: usize,
    end: usize,
    kind: u8,
    word: bool,
}

fn line_end(source: &str, start: usize) -> usize {
    memchr::memchr(b'\n', &source.as_bytes()[start..]).map_or(source.len(), |end| start + end)
}

/// 限制失败匹配反复读取同一段文字的总工作量。
fn line_fuel(bytes: usize) -> usize {
    bytes.saturating_mul(64).saturating_add(4096)
}

fn delimiter_end(
    source: &str,
    line_start: bool,
    delimiter: &str,
    flags: u8,
) -> Option<(usize, usize)> {
    if flags & mode_flags::DELIM_LINE == 0 {
        let at = source.find(delimiter)?;
        return Some((at, at + delimiter.len()));
    }
    if !line_start {
        return None;
    }
    let rest = if flags & mode_flags::DELIM_INDENT != 0 {
        source.trim_ascii_start()
    } else {
        source
    };
    let suffix = rest.strip_prefix(delimiter)?;
    let valid = if flags & mode_flags::DELIM_PREFIX != 0 {
        !suffix
            .as_bytes()
            .first()
            .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
    } else {
        suffix.trim_ascii().is_empty()
    };
    let offset = source.len() - rest.len();
    valid.then_some((offset, offset + delimiter.len()))
}

fn fence_closes(line: &str, delimiter: &str) -> bool {
    let line = line.trim_ascii();
    if let Some(ch @ (b'`' | b'~')) = delimiter.as_bytes().first().copied() {
        line.len() >= delimiter.len() && line.bytes().all(|b| b == ch)
    } else {
        line == delimiter
    }
}

fn act(rule: &Rule, matched: &str, stack: &mut Vec<Frame>, pending: &mut Option<Frame>) {
    let depth = stack.len();
    let frame = stack.last_mut().expect("起始模式存在");
    match rule.action {
        action::OPEN => frame.count = frame.count.saturating_add(1),
        action::CLOSE if frame.count > 0 => frame.count -= 1,
        action::POP | action::CLOSE if depth > 1 => {
            stack.pop();
        }
        action::SWITCH => frame.mode = rule.arg,
        action::PUSH | action::EMBED | action::EMBED_INFO if depth < MAX_DEPTH => {
            let Some(delimiter) = delimiter(rule, matched) else {
                return;
            };
            let embed = match rule.action {
                action::EMBED if !delimiter.is_empty() => Some(Arc::from(rule.target.as_str())),
                action::EMBED_INFO if !delimiter.is_empty() => {
                    let info = matched
                        .trim_ascii_start()
                        .trim_start_matches(['`', '~'])
                        .trim_ascii();
                    Some(Arc::from(
                        info.split_ascii_whitespace().next().unwrap_or_default(),
                    ))
                }
                _ => None,
            };
            let frame = Frame {
                mode: rule.arg,
                count: 0,
                delimiter,
                embed: embed.map(|target| Embed {
                    target,
                    kind: rule.kind,
                    line: rule.flags & rule_flags::DELIM_LINE != 0,
                    resume: None,
                    quoted: false,
                }),
            };
            if rule.flags & rule_flags::NEXT_LINE != 0 {
                pending.get_or_insert(frame);
            } else {
                stack.push(frame);
            }
        }
        _ => {}
    }
}

fn delimiter(rule: &Rule, matched: &str) -> Option<Arc<str>> {
    if rule.template.is_empty() {
        return Some(Arc::from(""));
    }
    let capture = if rule.flags & rule_flags::DELIM_RUN != 0 {
        let text = matched.trim_ascii_start();
        let ch = text.chars().next()?;
        &text[..text.chars().take_while(|&c| c == ch).count() * ch.len_utf8()]
    } else {
        matched.trim_matches(|ch| rule.trim.contains(ch))
    };
    let mut delimiter = String::new();
    let mut template = rule.template.chars();
    while let Some(ch) = template.next() {
        match ch {
            '$' => delimiter.push_str(capture),
            '\\' => match template.next() {
                Some(next @ ('$' | '\\')) => delimiter.push(next),
                next => {
                    delimiter.push(ch);
                    delimiter.extend(next);
                }
            },
            _ => delimiter.push(ch),
        }
        if delimiter.len() > MAX_DELIMITER {
            return None;
        }
    }
    Some(Arc::from(delimiter))
}

pub(super) fn limn_kind(kind: u8) -> limn::TokenKind {
    use limn::TokenKind as L;
    match KINDS[usize::from(kind)].1 {
        Some(TokenKind::Keyword | TokenKind::Decorator | TokenKind::Tag | TokenKind::Strong) => {
            L::Keyword
        }
        Some(TokenKind::Builtin | TokenKind::Constant) => L::Constant,
        Some(TokenKind::Type | TokenKind::Namespace | TokenKind::Emphasis) => L::Type,
        Some(TokenKind::String) => L::String,
        Some(TokenKind::Escape) => L::Escape,
        Some(TokenKind::Number) => L::Number,
        Some(TokenKind::Comment) => L::Comment,
        Some(TokenKind::Function | TokenKind::Macro | TokenKind::Link) => L::Func,
        Some(TokenKind::Variable | TokenKind::Parameter | TokenKind::Interpolation) => L::Variable,
        Some(TokenKind::Property | TokenKind::Attribute) => L::Property,
        Some(TokenKind::Operator) => L::Operator,
        Some(TokenKind::Heading) => L::Section,
        Some(TokenKind::Inserted) => L::Inserted,
        Some(TokenKind::Deleted) => L::Deleted,
        Some(TokenKind::Warning) => L::Error,
        Some(TokenKind::Separator) => L::Punctuation,
        _ => L::Plain,
    }
}
