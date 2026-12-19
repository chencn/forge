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
    /// 完整的插入文本。
    pub text: String,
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

struct Mirror {
    text: String,
    chars: usize,
    nested: Vec<Stop>,
}

struct Builder<'a, F> {
    text: String,
    stops: Vec<Stop>,
    chars: usize,
    markers: Markers<'a>,
    mirrors: HashMap<u32, Mirror>,
    expanding: Vec<u32>,
    resolve: F,
}

impl<'a, F: FnMut(&str) -> Variable> Builder<'a, F> {
    fn push(&mut self, text: &str) {
        self.text.push_str(text);
        self.chars += text.chars().count();
    }

    fn render(&mut self, parts: &'a [Part]) {
        for part in parts {
            if self.text.len() >= MAX_TEXT || self.stops.len() >= MAX_STOPS {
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
                    self.stops.push(Stop {
                        number: (*number).into(),
                        range: start..start,
                        choices: choices.to_vec(),
                        transform: transform.clone(),
                    });
                    if let Some(choice) = choices.first() {
                        self.push(choice);
                    } else if let Some(mirror) = self.mirrors.get(number) {
                        self.text.push_str(&mirror.text);
                        self.chars += mirror.chars;
                        if transform.is_none() {
                            self.stops
                                .extend(mirror.nested.iter().cloned().map(|mut nested| {
                                    nested.range =
                                        start + nested.range.start..start + nested.range.end;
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
                                    chars: self.chars - start,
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
                        let replacement = transform.apply(&self.text[byte..]);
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
    indent: &str,
    unit: &str,
    resolve: impl FnMut(&str) -> Variable,
) -> Expansion {
    let mut builder = Builder {
        text: String::new(),
        stops: Vec::new(),
        chars: 0,
        markers: Markers::default(),
        mirrors: HashMap::new(),
        expanding: Vec::new(),
        resolve,
    };
    builder.markers.collect(parts);
    builder.render(parts);
    let (text, offsets) = indent_text(&builder.text, indent, unit);
    let mut stops = builder.stops;
    for stop in &mut stops {
        stop.range = offsets[stop.range.start]..offsets[stop.range.end];
    }
    Expansion { text, stops }
}

fn indent_text(source: &str, indent: &str, unit: &str) -> (String, Vec<usize>) {
    let mut result = String::new();
    let mut offsets = Vec::with_capacity(source.chars().count() + 1);
    let mut chars = source.chars().peekable();
    let mut at = 0;
    let mut leading = true;
    let mut new_line = false;
    while let Some(ch) = chars.next() {
        if new_line {
            result.push_str(indent);
            at += indent.chars().count();
            leading = true;
        }
        offsets.push(at);
        if leading && ch == '\t' {
            result.push_str(unit);
            at += unit.chars().count();
        } else {
            result.push(ch);
            at += 1;
            leading &= ch == ' ';
        }
        new_line = ch == '\n' || ch == '\r' && chars.peek() != Some(&'\n');
    }
    if new_line {
        result.push_str(indent);
        at += indent.chars().count();
    }
    offsets.push(at);
    (result, offsets)
}
