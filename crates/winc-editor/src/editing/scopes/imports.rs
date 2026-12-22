//! 导入折叠。正则表达式识别声明的首行，文档的词法缓存区分代码、注释与字符串。

use std::collections::HashMap;

use regex::Regex;
use winc_core::Lines;
use winc_syntax::{Highlighter, Token, TokenKind};

use super::{FoldRange, head};

/// 导入组向前、向后最多查看的行数（行）。
///
/// 取自调参：覆盖常见长度的导入列表，同时限制每次查询的扫描量。
const IMPORT_SCAN: usize = 2_000;

/// 缓存的行数上限，超过后清空重建。
const IMPORT_MEMO: usize = 4_096;

/// 内置语言的导入行正则表达式。插件为同一语言给出的规则优先。
pub fn builtin_imports(language: &str) -> Option<&'static str> {
    Some(match language {
        "javascript" | "typescript" | "tsx" => r#"^import(\s|\{|\*|["'])"#,
        "python" => r"^(import|from)\s",
        "rust" => r"^(pub(\([^)]*\))?\s+)?use\s",
        "go" | "java" | "kotlin" => r"^import\s",
        "c" | "cpp" => r"^\s*#\s*include\b",
        "csharp" => r"^(global\s+)?using\s+(static\s+)?[\w.]+(\s*=\s*[\w.<>, ]+)?\s*;",
        _ => return None,
    })
}

/// 一种语言的导入折叠规则。
///
/// 匹配 `pattern` 的行开启一组，组向下延伸到第一个既不匹配也不是续行的行之前，其间的空行和
/// 注释可以出现，但不计入组的末尾。只有一行的组不折叠。`starts` 的查询结果按文档版本缓存。
#[derive(Debug)]
pub struct ImportRule {
    pattern: Regex,
    /// `starts` 缓存对应的文档版本。
    revision: (u64, u64),
    /// 导入行是否开启折叠组；其他行沿用一般折叠规则。
    known: HashMap<usize, Option<bool>>,
}

impl ImportRule {
    /// 用正则表达式 `pattern` 建立规则，表达式无效时返回 `None`。
    pub fn new(pattern: &str) -> Option<Self> {
        Some(Self {
            pattern: Regex::new(pattern).ok()?,
            revision: (0, 0),
            known: HashMap::new(),
        })
    }

    /// 规则的正则表达式。
    pub(crate) fn pattern(&self) -> &str {
        self.pattern.as_str()
    }

    /// 只在匹配行判断是否需要改用导入折叠。向上找到最近的导入后，按与整篇扫描相同的规则
    /// 确认它能否延伸到本行，避免跨过普通语句。
    pub(crate) fn starts(
        &mut self,
        text: &impl Lines,
        syntax: &mut Highlighter,
        line: usize,
        revision: u64,
    ) -> Option<bool> {
        let key = (revision, syntax.syntax_revision());
        if self.revision != key || self.known.len() >= IMPORT_MEMO {
            self.revision = key;
            self.known.clear();
        }
        if let Some(&known) = self.known.get(&line) {
            return known;
        }
        let mut scan = Scan::new(self, text, syntax);
        let result = scan.matches(line).then(|| {
            if let Some(above) = (line.saturating_sub(IMPORT_SCAN)..line)
                .rev()
                .find(|&above| scan.matches(above))
                && scan.end(above, line + 1) == line
            {
                return false;
            }
            scan.end(line, text.line_count().min(line + IMPORT_SCAN)) > line
        });
        self.known.insert(line, result);
        result
    }

    /// 按起始行依次合并缩进块与导入组。游标只前进，每个缩进块至多处理一次。
    pub(crate) fn add_groups(
        &self,
        text: &impl Lines,
        syntax: &mut Highlighter,
        found: &mut Vec<FoldRange>,
    ) {
        let mut scan = Scan::new(self, text, syntax);
        let mut start = 0;
        let mut groups = Vec::new();
        while start < text.line_count() {
            if !scan.matches(start) {
                start += 1;
                continue;
            }
            let end = scan.end(start, text.line_count());
            groups.push((start, end));
            start = end + 1;
        }
        if groups.is_empty() {
            return;
        }
        let mut remaining = groups.iter().copied().peekable();
        found.retain_mut(|range| {
            while remaining.peek().is_some_and(|&(_, end)| end < range.start) {
                remaining.next();
            }
            let Some(&(start, end)) = remaining.peek() else {
                return true;
            };
            if range.start < start {
                return true;
            }
            // 导入行不按缩进折叠，避免把声明之后缩进更深的语句也收起。
            if range.start == start || range.end > end || scan.matches(range.start) {
                return false;
            }
            range.level += 1;
            true
        });
        found.extend(
            groups
                .into_iter()
                .filter(|(start, end)| start < end)
                .map(|(start, end)| FoldRange {
                    start,
                    end,
                    level: 1,
                }),
        );
        found.sort_by_key(|r| r.start);
    }
}

/// 同一次扫描复用词法缓冲区，只分析导入声明和相邻的注释。
struct Scan<'a, T> {
    rule: &'a ImportRule,
    text: &'a T,
    syntax: &'a mut Highlighter,
    tokens: Vec<Token>,
}

impl<'a, T: Lines> Scan<'a, T> {
    fn new(rule: &'a ImportRule, text: &'a T, syntax: &'a mut Highlighter) -> Self {
        Self {
            rule,
            text,
            syntax,
            tokens: Vec::new(),
        }
    }

    fn matches(&mut self, line: usize) -> bool {
        let content = head(self.text, line);
        let whole = std::borrow::Cow::<str>::from(content.slice());
        self.rule
            .pattern
            .is_match(whole.trim_end_matches(['\r', '\n']))
            && !crate::document::starts_quoted(self.syntax, self.text, line)
    }

    /// 空白、整行注释可以夹在两条导入之间。块注释后同一行还有代码时结束分组。
    fn trivia(&mut self, line: usize) -> bool {
        let content = head(self.text, line);
        let slice = content.slice();
        let Some(first) = slice.chars().position(|c| !c.is_whitespace()) else {
            return true;
        };
        let lang = self.syntax.language();
        let lead = super::line_head(slice);
        if lang
            .line_comments
            .iter()
            .any(|c| lead.as_str().starts_with(c))
        {
            return true;
        }
        if !lang
            .block_comments
            .iter()
            .any(|(open, _)| lead.as_str().starts_with(open))
            && !crate::document::starts_quoted(self.syntax, self.text, line)
        {
            return false;
        }
        self.syntax.code_tokens(self.text, line, &mut self.tokens);
        let mut end = first;
        let len = slice.len_chars();
        for token in &self.tokens {
            if token.end > len
                || token.kind != TokenKind::Comment
                || token.start > end
                    && !slice
                        .slice(end..token.start)
                        .chars()
                        .all(char::is_whitespace)
            {
                return false;
            }
            end = token.end;
        }
        slice.slice(end..).chars().all(char::is_whitespace)
    }

    /// 只提交已闭合的声明；输入中尚未配对的括号不能把后面的代码折起来。
    fn end(&mut self, start: usize, limit: usize) -> usize {
        let mut end = start;
        let mut closing = Vec::new();
        let mut continued = false;
        for line in start..limit {
            if line != start && !continued && !self.matches(line) {
                if self.trivia(line) {
                    continue;
                }
                break;
            }
            if continued && (line - end >= IMPORT_SCAN || self.matches(line)) {
                break;
            }
            let content = head(self.text, line);
            let slice = content.slice();
            let mut last = None;
            if slice
                .chars()
                .any(|c| matches!(c, '(' | '[' | '{' | ')' | ']' | '}' | '\\' | ','))
            {
                self.syntax.code_tokens(self.text, line, &mut self.tokens);
                let mut tokens = self.tokens.iter().peekable();
                for (col, c) in slice.chars().enumerate() {
                    while tokens.peek().is_some_and(|t| t.end <= col) {
                        tokens.next();
                    }
                    if let Some(token) = tokens.peek().filter(|t| t.start <= col) {
                        match token.kind {
                            TokenKind::Comment => continue,
                            TokenKind::String | TokenKind::Escape => {
                                last = Some('"');
                                continue;
                            }
                            _ => {}
                        }
                    }
                    match c {
                        '(' => closing.push(')'),
                        '[' => closing.push(']'),
                        '{' => closing.push('}'),
                        ')' | ']' | '}' => {
                            if closing.pop() != Some(c) {
                                return end;
                            }
                        }
                        ';' if closing.is_empty() => {
                            last = Some(';');
                            break;
                        }
                        ';' => return end,
                        _ => {}
                    }
                    if !c.is_whitespace() {
                        last = Some(c);
                    }
                }
            }
            continued = !closing.is_empty() || matches!(last, Some('\\' | ','));
            if !continued {
                end = line;
            }
        }
        end
    }
}
