use std::collections::HashMap;

use super::Transform;

#[derive(Clone, Debug)]
pub(super) enum Part {
    Text(String),
    Group(Vec<Part>),
    Stop(u32, Option<Vec<Part>>, Vec<String>, Option<Transform>),
    Variable(String, Option<Vec<Part>>, Option<Transform>),
}

fn push(parts: &mut Vec<Part>, ch: char) {
    if let Some(Part::Text(text)) = parts.last_mut() {
        text.push(ch);
    } else {
        parts.push(Part::Text(ch.into()));
    }
}

const MAX_TRANSFORMS: usize = 64;

pub(super) fn parse(source: &str) -> (Vec<Part>, bool) {
    let mut parser = Parser {
        rest: source,
        invalid: false,
        transforms: 0,
        cache: HashMap::new(),
    };
    let parts = parser.parts(false, 0);
    (parts, parser.invalid)
}

struct Parser<'a> {
    rest: &'a str,
    invalid: bool,
    transforms: usize,
    cache: HashMap<(String, String, String), Option<Transform>>,
}

impl<'a> Parser<'a> {
    fn take(&mut self) -> Option<char> {
        let ch = self.rest.chars().next()?;
        self.rest = &self.rest[ch.len_utf8()..];
        Some(ch)
    }

    fn eat(&mut self, ch: char) -> bool {
        if let Some(rest) = self.rest.strip_prefix(ch) {
            self.rest = rest;
            true
        } else {
            false
        }
    }

    fn prefix(&mut self, matches: impl Fn(char) -> bool) -> &'a str {
        let end = self.rest.find(|ch| !matches(ch)).unwrap_or(self.rest.len());
        let (prefix, rest) = self.rest.split_at(end);
        self.rest = rest;
        prefix
    }

    fn parts(&mut self, braced: bool, depth: usize) -> Vec<Part> {
        let mut parts = Vec::new();
        while !self.rest.is_empty() && !(braced && self.rest.starts_with('}')) {
            match self.take() {
                Some('\\') => {
                    let ch = match self.rest.chars().next() {
                        Some('$' | '}' | '\\') => self.take().unwrap_or('\\'),
                        _ => '\\',
                    };
                    push(&mut parts, ch);
                }
                Some('$') => {
                    let after = self.rest;
                    if let Some(part) = self.marker(depth) {
                        parts.push(part);
                    } else {
                        self.invalid |= after.starts_with('{')
                            || after.starts_with(|ch: char| ch.is_ascii_digit());
                        self.rest = after;
                        push(&mut parts, '$');
                    }
                }
                Some(ch) => push(&mut parts, ch),
                None => break,
            }
        }
        parts
    }

    fn marker(&mut self, depth: usize) -> Option<Part> {
        let marker = self.rest;
        let braced = self.eat('{');
        let number = self.prefix(|ch| ch.is_ascii_digit());
        let (number, name) = if number.is_empty() {
            let first = self.rest.chars().next()?;
            if !(first.is_ascii_alphabetic() || first == '_') {
                return None;
            }
            (
                None,
                self.prefix(|ch| ch.is_ascii_alphanumeric() || ch == '_'),
            )
        } else {
            (Some(number.parse().ok()?), "")
        };
        let mut default = None;
        let mut choices = Vec::new();
        let mut transform = None;
        if braced && !self.eat('}') {
            if self.eat(':') && depth < 128 {
                let prefix = &marker[..marker.len() - self.rest.len()];
                let mut nested = self.parts(true, depth + 1);
                if !self.eat('}') {
                    self.invalid = true;
                    nested.insert(0, Part::Text(format!("${prefix}")));
                    return Some(Part::Group(nested));
                }
                default = Some(nested);
            } else if number.is_some() && self.eat('|') {
                choices = self.choices()?;
            } else if self.eat('/') {
                let regex = self.regex()?;
                let format = self.format()?;
                let flags = self.prefix(|ch| matches!(ch, 'g' | 'i' | 'm' | 's'));
                if !self.eat('}') {
                    return None;
                }
                let key = (regex, format, flags.to_owned());
                let parsed = if let Some(cached) = self.cache.get(&key) {
                    cached.clone()?
                } else {
                    if self.transforms >= MAX_TRANSFORMS {
                        return None;
                    }
                    self.transforms += 1;
                    let compiled = Transform::new(&key.0, &key.1, &key.2);
                    self.cache.insert(key, compiled.clone());
                    compiled?
                };
                transform = Some(parsed);
            } else {
                return None;
            }
        }
        Some(match number {
            Some(number) => Part::Stop(number, default, choices, transform),
            None => Part::Variable(name.into(), default, transform),
        })
    }

    fn choices(&mut self) -> Option<Vec<String>> {
        let mut choices = Vec::new();
        let mut text = String::new();
        while let Some(ch) = self.take() {
            match ch {
                '\\' if self.rest.starts_with([',', '|', '\\']) => text.push(self.take()?),
                ',' => choices.push(std::mem::take(&mut text)),
                '|' if self.eat('}') => {
                    choices.push(text);
                    return Some(choices);
                }
                '|' => return None,
                _ => text.push(ch),
            }
        }
        None
    }

    fn regex(&mut self) -> Option<String> {
        let mut regex = String::new();
        while let Some(ch) = self.take() {
            match ch {
                '/' => return Some(regex),
                '\\' => {
                    let next = self.take()?;
                    if next != '/' {
                        regex.push(ch);
                    }
                    regex.push(next);
                }
                _ => regex.push(ch),
            }
        }
        None
    }

    fn format(&mut self) -> Option<String> {
        let mut format = String::new();
        let mut braced = false;
        while let Some(ch) = self.take() {
            match ch {
                '/' if !braced => return Some(format),
                '\\' => {
                    format.push(ch);
                    format.push(self.take()?);
                }
                '$' if self.eat('{') => {
                    format.push_str("${");
                    braced = true;
                }
                '}' => {
                    format.push(ch);
                    braced = false;
                }
                _ => format.push(ch),
            }
        }
        None
    }
}
