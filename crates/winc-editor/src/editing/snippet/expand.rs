use std::collections::{HashMap, HashSet};
use std::ops::Range;

use super::Transform;
use super::parser::Part;

/// 调用方对变量的解析结果。
pub enum Variable {
    /// 已知变量的当前值。
    Value(String),
    /// 已知变量当前没有值，使用默认内容。
    Unavailable,
    /// 未知变量转换为显示其名称的制表位。
    Unknown,
}

/// 展开后的文本及制表位。
pub struct Expansion {
    /// 展开后的文本。
    pub text: String,
    /// 展开或调整缩进时是否因达到上限而截断。
    pub truncated: bool,
    /// 制表位的各次出现，按文本中的出现顺序排列。
    pub stops: Vec<Stop>,
}

/// 制表位的一次出现。
#[derive(Clone, Debug)]
pub struct Stop {
    /// 编号，零为最后一个制表位。
    pub number: u64,
    /// 相对于插入文本起点的字符范围。
    pub range: Range<usize>,
    /// 该编号提供的可选文本。
    pub choices: Vec<String>,
    /// 离开同编号的制表位时应用到此范围的替换。
    pub transform: Option<Transform>,
}

/// 展开文本的字节数上限（1 MiB）。镜像的默认内容逐层引用时展开量按层数指数增长，到达上限后
/// 不再继续展开。
const MAX_TEXT: usize = 1 << 20;

/// 制表位出现次数的上限，取值依据同 [`MAX_TEXT`]。
const MAX_STOPS: usize = 1000;

type DefaultText<'a> = (Option<&'a [Part]>, &'a [String]);

#[derive(Default)]
struct Markers<'a> {
    defaults: HashMap<u32, DefaultText<'a>>,
    seen: HashSet<u32>,
    repeated: HashSet<u32>,
    variables: HashMap<&'a str, u64>,
}

impl<'a> Markers<'a> {
    fn collect(&mut self, parts: &'a [Part]) {
        for part in parts {
            match part {
                Part::Stop(number, nested, choices, _) => {
                    if !self.seen.insert(*number) {
                        self.repeated.insert(*number);
                    }
                    if nested.is_some() || !choices.is_empty() {
                        self.defaults
                            .entry(*number)
                            .or_insert((nested.as_deref(), choices));
                    }
                    if let Some(nested) = nested {
                        self.collect(nested);
                    }
                }
                Part::Variable(name, nested, _) => {
                    let number = u64::from(u32::MAX) + 1 + self.variables.len() as u64;
                    self.variables.entry(name).or_insert(number);
                    if let Some(nested) = nested {
                        self.collect(nested);
                    }
                }
                Part::Group(nested) => self.collect(nested),
                Part::Text(_) => {}
            }
        }
    }
}

/// 所有停靠点累计保留的候选文字字节数上限（64 KiB）。
const MAX_CHOICE_BYTES: usize = 64 * 1024;

struct Mirror {
    text: String,
    nested: Vec<Stop>,
}

struct Builder<'a, F> {
    text: String,
    truncated: bool,
    stops: Vec<Stop>,
    chars: usize,
    choice_bytes: usize,
    seen_choices: std::collections::HashSet<u32>,
    markers: Markers<'a>,
    mirrors: HashMap<u32, Mirror>,
    expanding: Vec<u32>,
    resolve: F,
}

impl<'a, F: FnMut(&str) -> Variable> Builder<'a, F> {
    fn push(&mut self, text: &str) {
        let budget = MAX_TEXT.saturating_sub(self.text.len());
        let clipped = if text.len() <= budget {
            text
        } else {
            self.truncated = true;
            let mut end = budget;
            while end > 0 && !text.is_char_boundary(end) {
                end -= 1;
            }
            &text[..end]
        };
        self.text.push_str(clipped);
        self.chars += clipped.chars().count();
    }

    fn render(&mut self, parts: &'a [Part]) {
        for part in parts {
            if self.text.len() >= MAX_TEXT || self.stops.len() >= MAX_STOPS {
                self.truncated = true;
                return;
            }
            let start = self.chars;
            match part {
                Part::Group(parts) => self.render(parts),
                Part::Text(text) => self.push(text),
                Part::Stop(number, _, _, transform) => {
                    let (default, choices) = self
                        .markers
                        .defaults
                        .get(number)
                        .copied()
                        .unwrap_or_default();
                    let index = self.stops.len();
                    let stop_choices = if !choices.is_empty() && self.seen_choices.insert(*number) {
                        let added: usize = choices.iter().map(String::len).sum();
                        if self.choice_bytes.saturating_add(added) <= MAX_CHOICE_BYTES {
                            self.choice_bytes += added;
                            choices.to_vec()
                        } else {
                            Vec::new()
                        }
                    } else {
                        Vec::new()
                    };
                    self.stops.push(Stop {
                        number: (*number).into(),
                        range: start..start,
                        choices: stop_choices,
                        transform: transform.clone(),
                    });
                    if let Some(choice) = choices.first() {
                        self.push(choice);
                    } else if let Some(mirror) = self.mirrors.get(number) {
                        let mirror_text = mirror.text.clone();
                        let nested = mirror.nested.clone();
                        self.push(&mirror_text);
                        let grown = self.chars - start;
                        if transform.is_none() && grown == mirror_text.chars().count() {
                            self.stops.extend(nested.into_iter().map(|mut nested| {
                                nested.range = start + nested.range.start..start + nested.range.end;
                                nested
                            }));
                        }
                    } else if let Some(default) = default
                        && self.expanding.len() < 128
                        && !self.expanding.contains(number)
                    {
                        self.expanding.push(*number);
                        let byte = self.text.len();
                        self.render(default);
                        self.expanding.pop();
                        if self.markers.repeated.contains(number) {
                            let nested = self.stops[index + 1..]
                                .iter()
                                .cloned()
                                .map(|mut stop| {
                                    stop.range = stop.range.start - start..stop.range.end - start;
                                    stop
                                })
                                .collect();
                            self.mirrors.insert(
                                *number,
                                Mirror {
                                    text: self.text[byte..].into(),
                                    nested,
                                },
                            );
                        }
                        if transform.is_some() {
                            self.stops.truncate(index + 1);
                        }
                    }
                    self.stops[index].range.end = self.chars;
                }
                Part::Variable(name, default, transform) => {
                    let byte = self.text.len();
                    let index = self.stops.len();
                    match (self.resolve)(name) {
                        Variable::Value(text) => self.push(&text),
                        Variable::Unavailable => {
                            if let Some(default) = default {
                                self.render(default);
                            }
                        }
                        Variable::Unknown => {
                            if let Some(default) = default {
                                self.render(default);
                            } else {
                                let number = self.markers.variables[name.as_str()];
                                self.push(name);
                                self.stops.push(Stop {
                                    number,
                                    range: start..self.chars,
                                    choices: Vec::new(),
                                    transform: None,
                                });
                                continue;
                            }
                        }
                    }
                    if let Some(transform) = transform {
                        let budget = MAX_TEXT.saturating_sub(byte);
                        let Some(replacement) = transform.apply_checked(&self.text[byte..], budget)
                        else {
                            self.truncated = true;
                            return;
                        };
                        self.text.truncate(byte);
                        self.stops.truncate(index);
                        self.chars = start;
                        self.push(&replacement);
                    }
                }
            }
        }
    }
}

pub(super) fn expand(
    parts: &[Part],
    layout: (&str, &str, &str),
    resolve: impl FnMut(&str) -> Variable,
) -> Expansion {
    let mut builder = Builder {
        text: String::new(),
        truncated: false,
        stops: Vec::new(),
        chars: 0,
        choice_bytes: 0,
        seen_choices: std::collections::HashSet::new(),
        markers: Markers::default(),
        mirrors: HashMap::new(),
        expanding: Vec::new(),
        resolve,
    };
    builder.markers.collect(parts);
    builder.render(parts);
    let (text, offsets, full) = indent_text(&builder.text, layout);
    let mut stops = builder.stops;
    for stop in &mut stops {
        stop.range = offsets[stop.range.start]..offsets[stop.range.end];
    }
    Expansion {
        text,
        stops,
        truncated: builder.truncated || full,
    }
}

/// 为各行加上缩进，把行首的制表符换成 `unit`，换行统一为 `line_ending`，并返回原文各字符的新位置，
/// 以及结果是否因达到上限而截断。
fn indent_text(
    source: &str,
    (indent, unit, line_ending): (&str, &str, &str),
) -> (String, Vec<usize>, bool) {
    let mut result = String::new();
    let mut offsets = Vec::with_capacity(source.chars().count() + 1);
    let indent_chars = indent.chars().count();
    let unit_chars = unit.chars().count();
    let line_ending_chars = line_ending.chars().count();
    let mut chars = source.chars().peekable();
    let mut at = 0;
    let mut leading = true;
    let mut new_line = false;
    let mut full = false;
    let mut push = |text: &str, count: usize| -> usize {
        if full {
            return 0;
        }
        if result.len().saturating_add(text.len()) <= MAX_TEXT {
            result.push_str(text);
            count
        } else {
            full = true;
            0
        }
    };
    while let Some(ch) = chars.next() {
        if new_line {
            at += push(indent, indent_chars);
            leading = true;
        }
        offsets.push(at);
        new_line = matches!(ch, '\n' | '\r');
        if new_line {
            if ch == '\r' && chars.next_if_eq(&'\n').is_some() {
                offsets.push(at);
            }
            at += push(line_ending, line_ending_chars);
        } else if leading && ch == '\t' {
            at += push(unit, unit_chars);
        } else {
            let mut buf = [0u8; 4];
            at += push(ch.encode_utf8(&mut buf), 1);
            leading &= ch == ' ';
        }
    }
    if new_line {
        at += push(indent, indent_chars);
    }
    offsets.push(at);
    (result, offsets, full)
}
