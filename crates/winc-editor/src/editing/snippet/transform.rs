use std::sync::Arc;

use fancy_regex::{Captures, Regex, RegexBuilder};

const MAX_REGEX_BYTES: usize = 512;
const MAX_FORMAT_BYTES: usize = 1024;
const MAX_OUTPUT_BYTES: usize = 1 << 20;
const REGEX_BACKTRACK_LIMIT: usize = 10_000;
const REGEX_SIZE_LIMIT: usize = 256 << 10;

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

#[derive(Debug, Clone, Copy)]
enum Case {
    Upper,
    Lower,
    Capital,
    Camel,
    Pascal,
}

impl Transform {
    pub(super) fn new(regex: &str, format: &str, flags: &str) -> Option<Self> {
        if regex.len() > MAX_REGEX_BYTES || format.len() > MAX_FORMAT_BYTES {
            return None;
        }
        let modes: String = flags.chars().filter(|&ch| ch != 'g').collect();
        let pattern = if modes.is_empty() {
            regex.to_owned()
        } else {
            format!("(?{modes}){regex}")
        };
        let regex = RegexBuilder::new(&pattern)
            .backtrack_limit(REGEX_BACKTRACK_LIMIT)
            .delegate_size_limit(REGEX_SIZE_LIMIT)
            .build()
            .ok()?;
        Some(Self(Arc::new(Replacement {
            regex,
            format: Format::parse(format),
            global: flags.contains('g'),
        })))
    }

    /// 对 `value` 执行替换并返回结果（默认上限 1 MiB）。
    pub fn apply(&self, value: &str) -> String {
        self.apply_bounded(value, MAX_OUTPUT_BYTES)
    }

    /// 对 `value` 执行替换，结果超过 `limit` 字节时返回 `None`。
    pub(super) fn apply_checked(&self, value: &str, limit: usize) -> Option<String> {
        // 多留一个 UTF-8 字符的空间，以区分刚好达到上限和超出上限。
        let result = self.apply_bounded(value, limit + 4);
        (result.len() <= limit).then_some(result)
    }

    /// 对 `value` 执行有界替换，输出达到 `max_bytes` 时立即截断并返回。
    pub(super) fn apply_bounded(&self, value: &str, max_bytes: usize) -> String {
        let Replacement {
            regex,
            format,
            global,
        } = &*self.0;
        let render_into = |out: &mut String, caps: Option<&Captures<'_, str>>| -> bool {
            for piece in format {
                let room = max_bytes.saturating_sub(out.len());
                if room == 0 {
                    return false;
                }
                let ok = match piece {
                    Format::Text(s) => push_bounded(out, s, max_bytes),
                    Format::Capture(group, modifier) => {
                        let raw = caps
                            .and_then(|caps| caps.get(*group))
                            .map_or("", |m| m.as_str());
                        if let Modifier::Case(case @ (Case::Camel | Case::Pascal)) = modifier {
                            write_camel_or_pascal(raw, *case, out, max_bytes)
                        } else {
                            let cap = utf8_prefix(raw, room.saturating_mul(4).max(64));
                            let mut piece_text = String::new();
                            modifier.write(cap, &mut piece_text);
                            push_bounded(out, &piece_text, max_bytes)
                        }
                    }
                };
                if !ok {
                    return false;
                }
            }
            true
        };
        let mut out = String::new();
        let mut pos = 0;
        let mut matched = false;
        let mut truncated = false;
        while pos <= value.len() && out.len() < max_bytes {
            let caps = match regex.captures_from_pos(value, pos) {
                Ok(Some(caps)) => caps,
                Ok(None) => break,
                Err(_) => {
                    out.clear();
                    push_bounded(&mut out, value, max_bytes);
                    return out;
                }
            };
            let Some(m) = caps.get(0) else {
                break;
            };
            matched = true;
            if !push_bounded(&mut out, &value[pos..m.start()], max_bytes) {
                truncated = true;
                break;
            }
            if !render_into(&mut out, Some(&caps)) {
                truncated = true;
                break;
            }
            if !*global {
                pos = m.end();
                break;
            }
            if m.start() == m.end() {
                let Some(ch) = value[m.end()..].chars().next() else {
                    pos = value.len();
                    break;
                };
                if !push_bounded(
                    &mut out,
                    &value[m.end()..m.end() + ch.len_utf8()],
                    max_bytes,
                ) {
                    truncated = true;
                    break;
                }
                pos = m.end() + ch.len_utf8();
            } else {
                pos = m.end();
            }
        }
        if !matched {
            if format.iter().any(|part| {
                matches!(part, Format::Capture(_, Modifier::Conditional(_, Some(s))) if !s.is_empty())
            }) {
                render_into(&mut out, None);
                return out;
            }
            push_bounded(&mut out, value, max_bytes);
            return out;
        }
        if !truncated && pos < value.len() {
            push_bounded(&mut out, &value[pos..], max_bytes);
        }
        out
    }
}

fn utf8_prefix(slice: &str, max_bytes: usize) -> &str {
    if slice.len() <= max_bytes {
        return slice;
    }
    let mut end = max_bytes;
    while !slice.is_char_boundary(end) {
        end -= 1;
    }
    &slice[..end]
}

/// 向 `out` 追加不超过 `max_bytes` 的 UTF-8 前缀；发生截断时返回 `false`。
fn push_bounded(out: &mut String, slice: &str, max_bytes: usize) -> bool {
    if slice.is_empty() {
        return true;
    }
    let room = max_bytes.saturating_sub(out.len());
    if room == 0 {
        return false;
    }
    if slice.len() <= room {
        out.push_str(slice);
        return true;
    }
    out.push_str(utf8_prefix(slice, room));
    false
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
                let _ = write_camel_or_pascal(value, *case, out, usize::MAX);
            }
        }
    }
}

fn write_camel_or_pascal(value: &str, case: Case, out: &mut String, max_bytes: usize) -> bool {
    let mut words = value
        .split(|ch: char| !ch.is_alphabetic() && !ch.is_ascii_digit())
        .filter(|word| !word.is_empty())
        .peekable();
    if words.peek().is_none() {
        return push_bounded(out, value, max_bytes);
    }
    let mut head = String::new();
    for (i, word) in words.enumerate() {
        let mut chars = word.chars();
        let Some(first) = chars.next() else {
            continue;
        };
        head.clear();
        if i == 0 && matches!(case, Case::Camel) {
            head.extend(first.to_lowercase());
        } else {
            head.extend(first.to_uppercase());
        }
        if !push_bounded(out, &head, max_bytes) || !push_bounded(out, chars.as_str(), max_bytes) {
            return false;
        }
    }
    true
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

#[cfg(test)]
#[test]
fn apply_bounded_caps_global_expansion_and_handles_zero_len_matches() {
    let t = Transform::new("a", "xxxxxxxxxxxxxxxxxxxx", "g").unwrap();
    let out = t.apply_bounded(&"a".repeat(200), 64);
    assert_eq!(out.len(), 64);
    let zero = Transform::new("", "y", "g").unwrap();
    let out = zero.apply_bounded("abc", 5);
    assert!(out.len() <= 5);
    // 多字节字符截断后不得继续拼接后面的字符。
    assert_eq!(zero.apply_bounded("中", 2), "y");
    // 回溯超限时保留原文，不误走条件兜底分支（在量词内部放前瞻以强制进入回溯引擎）。
    let evil = Transform::new("(a+(?=a))+!", "${1:-fallback}", "").unwrap();
    let bad = "a".repeat(30);
    assert!(evil.0.regex.captures_from_pos(&bad, 0).is_err());
    assert_eq!(evil.apply_bounded(&bad, 1024), bad);
    // 失败回退的字面量 `${a/b}` 不消耗 transform 计数上限。
    let src = format!("{}{}", "${a/b}".repeat(20), "${1/x/y/}");
    let (parts, _) = super::parser::parse(&src);
    assert!(matches!(
        parts.last(),
        Some(super::parser::Part::Stop(1, None, _, Some(_)))
    ));
    // PascalCase/CamelCase 不因前导分隔符超过 64 字节而被预截断。
    let lead = format!("{}_foo", "_".repeat(70));
    let pascal = Transform::new("(.*)", "${1:/pascalcase}", "").unwrap();
    assert_eq!(pascal.apply_bounded(&lead, 64), "Foo");
    // 重复相同的 transform 复用缓存，不消耗 MAX_TRANSFORMS 上限。
    let repeated = "${1/(.*)/${1:/pascalcase}/}".repeat(24);
    let (parts, invalid) = super::parser::parse(&repeated);
    assert!(!invalid);
    assert_eq!(parts.len(), 24);
    // 超过 64 个不同且编译失败的 transform 仍会触发 MAX_TRANSFORMS 上限。
    let failing: String = (0..70)
        .map(|i| format!("${{1/[z{i}/x/}}"))
        .collect::<Vec<_>>()
        .join("")
        + "${1/x/y/}";
    let (parts, _) = super::parser::parse(&failing);
    assert!(
        !parts
            .iter()
            .any(|p| matches!(p, super::parser::Part::Stop(1, None, _, Some(_)))),
        "distinct failing transforms should exhaust MAX_TRANSFORMS"
    );
}
