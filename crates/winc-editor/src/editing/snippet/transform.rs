use std::sync::Arc;

use fancy_regex::{Captures, Regex};

/// 在变量求值或离开制表位时执行的正则替换。
#[derive(Clone, Debug)]
pub struct Transform(Arc<Replacement>);

#[derive(Debug)]
struct Replacement {
    regex: Regex,
    format: Vec<Format>,
    global: bool,
}

#[derive(Debug)]
enum Format {
    Text(String),
    Capture(usize, Modifier),
}

#[derive(Debug)]
enum Modifier {
    Value,
    Case(Case),
    Conditional(Option<String>, Option<String>),
}

#[derive(Debug)]
enum Case {
    Upper,
    Lower,
    Capital,
    Camel,
    Pascal,
}

impl Transform {
    pub(super) fn new(regex: &str, format: &str, flags: &str) -> Option<Self> {
        let modes: String = flags.chars().filter(|&ch| ch != 'g').collect();
        let regex = if modes.is_empty() {
            Regex::new(regex)
        } else {
            Regex::new(&format!("(?{modes}){regex}"))
        }
        .ok()?;
        Some(Self(Arc::new(Replacement {
            regex,
            format: Format::parse(format),
            global: flags.contains('g'),
        })))
    }

    /// 对 `value` 执行替换并返回结果。
    pub fn apply(&self, value: &str) -> String {
        let Replacement {
            regex,
            format,
            global,
        } = &*self.0;
        let render = |caps: Option<&Captures<'_, str>>| {
            let mut text = String::new();
            for piece in format {
                match piece {
                    Format::Text(s) => text.push_str(s),
                    Format::Capture(group, modifier) => {
                        let value = caps
                            .and_then(|caps| caps.get(*group))
                            .map_or("", |m| m.as_str());
                        modifier.write(value, &mut text);
                    }
                }
            }
            text
        };
        match regex.try_replacen(value, usize::from(!global), |caps: &Captures<'_, str>| {
            render(Some(caps))
        }) {
            Ok(std::borrow::Cow::Borrowed(_))
                if format.iter().any(|part| {
                    matches!(part, Format::Capture(_, Modifier::Conditional(_, Some(s))) if !s.is_empty())
                }) =>
            {
                render(None)
            }
            Ok(text) => text.into_owned(),
            Err(_) => value.into(),
        }
    }
}

impl Format {
    fn parse(mut rest: &str) -> Vec<Self> {
        let mut parts = Vec::new();
        let mut text = String::new();
        while let Some(ch) = take(&mut rest) {
            if ch == '$'
                && let Some((capture, after)) = Self::capture(rest)
            {
                if !text.is_empty() {
                    parts.push(Self::Text(std::mem::take(&mut text)));
                }
                parts.push(capture);
                rest = after;
            } else if ch == '\\' && rest.starts_with(['\\', '$', '/', '}']) {
                text.extend(take(&mut rest));
            } else {
                text.push(ch);
            }
        }
        if !text.is_empty() {
            parts.push(Self::Text(text));
        }
        parts
    }

    fn capture(rest: &str) -> Option<(Self, &str)> {
        let (braced, mut rest) = match rest.strip_prefix('{') {
            Some(rest) => (true, rest),
            None => (false, rest),
        };
        let end = rest
            .find(|ch: char| !ch.is_ascii_digit())
            .unwrap_or(rest.len());
        let number = rest[..end].parse().ok()?;
        rest = &rest[end..];
        let modifier = if braced {
            if let Some(after) = rest.strip_prefix('}') {
                rest = after;
                Modifier::Value
            } else {
                rest = rest.strip_prefix(':')?;
                let modifier = Modifier::parse(&mut rest)?;
                rest = rest.strip_prefix('}')?;
                modifier
            }
        } else {
            Modifier::Value
        };
        Some((Self::Capture(number, modifier), rest))
    }
}

impl Modifier {
    fn parse(rest: &mut &str) -> Option<Self> {
        Some(match rest.chars().next()? {
            '/' => {
                let end = rest.find('}')?;
                let case = match &rest[1..end] {
                    "upcase" => Case::Upper,
                    "downcase" => Case::Lower,
                    "capitalize" => Case::Capital,
                    "camelcase" => Case::Camel,
                    "pascalcase" => Case::Pascal,
                    _ => return None,
                };
                *rest = &rest[end..];
                Self::Case(case)
            }
            '+' => {
                *rest = &rest[1..];
                Self::Conditional(Some(until(rest, '}')?), None)
            }
            '?' => {
                *rest = &rest[1..];
                let yes = until(rest, ':')?;
                *rest = rest.strip_prefix(':')?;
                Self::Conditional(Some(yes), Some(until(rest, '}')?))
            }
            '-' => {
                *rest = &rest[1..];
                Self::Conditional(None, Some(until(rest, '}')?))
            }
            _ => Self::Conditional(None, Some(until(rest, '}')?)),
        })
    }

    fn write(&self, value: &str, out: &mut String) {
        match self {
            Self::Value => out.push_str(value),
            Self::Conditional(_, fallback) if value.is_empty() => {
                out.push_str(fallback.as_deref().unwrap_or(""));
            }
            Self::Conditional(yes, _) => out.push_str(yes.as_deref().unwrap_or(value)),
            Self::Case(Case::Upper) => out.push_str(&value.to_uppercase()),
            Self::Case(Case::Lower) => out.push_str(&value.to_lowercase()),
            Self::Case(Case::Capital) => capitalize(value, out),
            Self::Case(case @ (Case::Camel | Case::Pascal)) => {
                let words = value
                    .split(|ch: char| !ch.is_alphabetic() && !ch.is_ascii_digit())
                    .filter(|word| !word.is_empty());
                let mut words = words.peekable();
                if words.peek().is_none() {
                    out.push_str(value);
                }
                for (i, word) in words.enumerate() {
                    if i == 0 && matches!(case, Case::Camel) {
                        let mut chars = word.chars();
                        out.extend(chars.next().into_iter().flat_map(char::to_lowercase));
                        out.push_str(chars.as_str());
                    } else {
                        capitalize(word, out);
                    }
                }
            }
        }
    }
}

fn capitalize(text: &str, out: &mut String) {
    let mut chars = text.chars();
    out.extend(chars.next().into_iter().flat_map(char::to_uppercase));
    out.push_str(chars.as_str());
}

fn take(rest: &mut &str) -> Option<char> {
    let ch = rest.chars().next()?;
    *rest = &rest[ch.len_utf8()..];
    Some(ch)
}

fn until(rest: &mut &str, end: char) -> Option<String> {
    let mut text = String::new();
    while !rest.starts_with(end) {
        let ch = take(rest)?;
        if ch == '}' {
            return None;
        }
        if ch == '\\' && rest.starts_with([end, '\\', '$', '/', '}']) {
            text.push(take(rest)?);
        } else {
            text.push(ch);
        }
    }
    Some(text)
}
