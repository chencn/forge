//! 解析插件命令声明的问题模式及其捕获组。

use regex::Regex;

use crate::Json;

use super::constraints::regex_error;
use super::issue::{Expected, Issue, Reason, Report, required, unknown_keys};
use super::keys::PROBLEM_PATTERN_FIELDS;
use super::valid_key;

mod builtin;

/// 一个命令最多声明的问题模式数。
const MAX_PATTERNS: usize = 4;

/// 清单顶层 `problemPatterns` 中命名的问题模式，有问题的名称对应 `None`。
pub(super) type Named = Vec<(String, Option<Vec<ProblemPattern>>)>;

/// 读取清单顶层的 `problemPatterns`。有问题的名称记入 `report`，命令引用时说明它有问题。
pub(super) fn parse_named(value: Option<&Json>, report: &mut Report) -> Named {
    let Some(value) = value else {
        return Vec::new();
    };
    let at = |issue: Issue| issue.at("problemPatterns");
    let Some(object) = value.as_object() else {
        report.top(at(Reason::Type(Expected::Object).into()), true);
        return Vec::new();
    };
    let mut named = Vec::new();
    for (name, value) in object {
        if !valid_key(name) {
            let issue = Issue::from(Reason::BadKey(name.clone())).at(name).on_key();
            report.top(at(issue), true);
            named.push((name.clone(), None));
            continue;
        }
        let mut notes = Vec::new();
        let patterns = match nested(value, |item| object.contains_key(item)) {
            Some(issue) => Err(issue),
            None => ProblemPattern::parse_list(value, &[], &mut notes),
        };
        for note in notes {
            report.top(at(note.at(name)), false);
        }
        match patterns {
            Ok(patterns) => named.push((name.clone(), Some(patterns))),
            Err(issue) => {
                report.top(at(issue.at(name)), true);
                named.push((name.clone(), None));
            }
        }
    }
    named
}

/// 返回命名模式 `value` 中引用命名模式的第一项的问题，`named` 判断名称是否是命名模式。
fn nested(value: &Json, named: impl Fn(&str) -> bool) -> Option<Issue> {
    let nested = |item: &Json| {
        let name = item.as_str().filter(|name| named(name))?;
        Some(Issue::from(Reason::NestedPattern(name.to_owned())))
    };
    match value.as_array() {
        Some(items) => {
            (items.iter().enumerate()).find_map(|(index, item)| Some(nested(item)?.index(index)))
        }
        None => nested(value),
    }
}

/// 用于识别进程输出中问题位置的表达式及其捕获组。
#[derive(Debug, Clone)]
pub struct ProblemPattern {
    regexp: Regex,
    groups: ProblemGroups,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ProblemGroups {
    file: usize,
    line: usize,
    column: Option<usize>,
    end_line: Option<usize>,
    end_column: Option<usize>,
    severity: Option<usize>,
    message: usize,
    code: Option<usize>,
}

/// 输出行中捕获到的问题位置和说明。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProblemMatch<'a> {
    /// 文件路径，可能相对于命令的工作目录。
    pub file: &'a str,
    /// 起始行号，从一开始。
    pub line: usize,
    /// 起始列号，从一开始。
    pub column: Option<usize>,
    /// 结束行号，从一开始。
    pub end_line: Option<usize>,
    /// 结束列号，从一开始。
    pub end_column: Option<usize>,
    /// 问题级别的原始文本。
    pub severity: Option<&'a str>,
    /// 问题说明。
    pub message: &'a str,
    /// 问题代码。
    pub code: Option<&'a str>,
}

impl PartialEq for ProblemPattern {
    fn eq(&self, other: &Self) -> bool {
        self.regexp.as_str() == other.regexp.as_str() && self.groups == other.groups
    }
}

impl Eq for ProblemPattern {}

impl ProblemPattern {
    /// 读取一项或至多 4 项的数组，问题的位置相对于该字段。每项是模式对象，或 `named` 中的
    /// 名称，或以 `winc:` 开头的内置模式名称。
    pub(super) fn parse_list(
        value: &Json,
        named: &[(String, Option<Vec<Self>>)],
        notes: &mut Vec<Issue>,
    ) -> Result<Vec<Self>, Issue> {
        let Some(items) = value.as_array() else {
            return Self::parse_item(value, named, notes);
        };
        if items.len() > MAX_PATTERNS {
            return Err(Reason::TooMany(MAX_PATTERNS).into());
        }
        let mut patterns = Vec::new();
        for (index, item) in items.iter().enumerate() {
            let mut found = Vec::new();
            let item = Self::parse_item(item, named, &mut found);
            notes.extend(found.into_iter().map(|issue| issue.index(index)));
            patterns.extend(item.map_err(|issue| issue.index(index))?);
        }
        Ok(patterns)
    }

    /// 读取一项：模式对象或模式名称。
    fn parse_item(
        value: &Json,
        named: &[(String, Option<Vec<Self>>)],
        notes: &mut Vec<Issue>,
    ) -> Result<Vec<Self>, Issue> {
        let Some(name) = value.as_str() else {
            return Ok(vec![Self::parse(value, notes)?]);
        };
        if let Some((_, patterns)) = named.iter().find(|(own, _)| own == name) {
            return (patterns.clone()).ok_or_else(|| Reason::BrokenPattern(name.to_owned()).into());
        }
        if let Some(patterns) = builtin::get(name) {
            return Ok(patterns.to_vec());
        }
        let available: Vec<String> = (named.iter())
            .filter(|(_, patterns)| patterns.is_some())
            .map(|(own, _)| own.clone())
            .chain(builtin::names().map(str::to_owned))
            .collect();
        Err(Reason::UnknownPattern(name.to_owned(), available.join(", ")).into())
    }

    fn parse(value: &Json, notes: &mut Vec<Issue>) -> Result<Self, Issue> {
        let fields = value
            .as_object()
            .ok_or_else(|| Issue::from(Reason::Type(Expected::Object)))?;
        notes.extend(unknown_keys(value, PROBLEM_PATTERN_FIELDS));
        let pattern = required(value, "regexp")?
            .as_str()
            .ok_or_else(|| Issue::from(Reason::Type(Expected::String)).at("regexp"))?;
        if pattern.len() > 1024 {
            return Err(Issue::from(Reason::TooLong(1024)).at("regexp"));
        }
        let regexp = Regex::new(pattern)
            .map_err(|error| Issue::from(Reason::BadRegex(regex_error(&error))).at("regexp"))?;
        let group = |field: &'static str| {
            let value = fields.get(field).ok_or(Reason::Missing(field))?;
            value
                .as_number()
                .and_then(|value| (1_u8..=9).find(|&index| f64::from(index) == value))
                .map(usize::from)
                .filter(|&index| index < regexp.captures_len())
                .ok_or_else(|| Issue::from(Reason::Group).at(field))
        };
        let optional = |field: &'static str| match fields.get(field) {
            Some(_) => group(field).map(Some),
            None => Ok(None),
        };
        let groups = ProblemGroups {
            file: group("file")?,
            line: group("line")?,
            column: optional("column")?,
            end_line: optional("endLine")?,
            end_column: optional("endColumn")?,
            severity: optional("severity")?,
            message: group("message")?,
            code: optional("code")?,
        };
        Ok(Self { regexp, groups })
    }

    /// 在单行纯文本中提取第一个有效问题。
    pub fn captures<'a>(&self, line: &'a str) -> Option<ProblemMatch<'a>> {
        let captures = self.regexp.captures(line)?;
        let get = |index| captures.get(index).map(|value| value.as_str());
        let number = |index| get(index)?.parse::<usize>().ok().filter(|&n| n > 0);
        let groups = self.groups;
        Some(ProblemMatch {
            file: get(groups.file).filter(|file| !file.is_empty())?,
            line: number(groups.line)?,
            column: groups.column.and_then(number),
            end_line: groups.end_line.and_then(number),
            end_column: groups.end_column.and_then(number),
            severity: groups.severity.and_then(get),
            message: get(groups.message)?,
            code: groups.code.and_then(get),
        })
    }
}
