//! 编写插件清单时使用的结构说明、诊断与补全。
//!
//! 诊断运行真实的清单解析，再按清单文字找到每个问题对应的键或值。补全按内嵌的结构说明给出
//! 光标处可写的键和枚举值。

use std::ops::Range;

use super::issue::Step;

mod check;
pub(crate) mod complete;
mod schema;
mod targets;
pub(crate) mod tree;
pub(crate) use check::locate;

pub use check::{check, check_with, locale_references, missing_files};
pub use complete::complete;

/// 插件清单的结构说明（JSON Schema 2020-12），由构建脚本去掉空白并压缩嵌入，按需解压。
///
/// # Panics
///
/// 仅在构建期嵌入的数据损坏时 panic，正常构建不会触发。
pub fn schema() -> String {
    const COMPRESSED: &[u8] =
        include_bytes!(concat!(env!("OUT_DIR"), "/plugin.schema.json.deflate"));
    let bytes = miniz_oxide::inflate::decompress_to_vec(COMPRESSED)
        .expect("embedded plugin.schema.json must decompress");
    String::from_utf8(bytes).expect("embedded plugin.schema.json must be UTF-8")
}

/// 结构说明的发布地址，与其中的 `$id` 相同，供清单的 `$schema` 引用。
pub const SCHEMA_URL: &str = "https://winc.si/schema/plugin.schema.json";

/// 结构说明的文件名，清单的 `$schema` 以它结尾时按插件清单处理。
pub const SCHEMA_FILE: &str = "plugin.schema.json";

/// 插件清单的文件名。
pub const MANIFEST_FILE: &str = "plugin.json";

/// 文本中的位置，行与列都从 0 开始，列按 Unicode 标量计。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Position {
    /// 行号。
    pub line: usize,
    /// 列号。
    pub column: usize,
}

/// 清单中的一个问题。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// 起始位置。
    pub start: Position,
    /// 结束位置，不含。
    pub end: Position,
    /// 是否为错误：条目或清单因此无效。否则是被忽略的内容。
    pub error: bool,
    /// 问题说明。
    pub message: String,
}

/// 补全结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Completion {
    /// 接受候选项时替换的字节范围。
    pub range: Range<usize>,
    /// 候选项。
    pub items: Vec<CompletionItem>,
}

/// 一个补全候选项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionItem {
    /// 显示的键名或取值。
    pub label: String,
    /// 结构说明中的描述，没有时为空。
    pub detail: String,
    /// 插入的代码片段文字，`$0` 是插入后光标的位置。
    pub insert: String,
    /// 是否为取值。否则是键名。
    pub value: bool,
}

/// 清单文字的顶层是否有以 [`SCHEMA_FILE`] 结尾的 `$schema` 字符串。
pub fn declares_schema(text: &str) -> bool {
    tree::parse(text)
        .as_ref()
        .and_then(|root| root.get("$schema")?.as_str().map(str::to_owned))
        .is_some_and(|url| url.ends_with(SCHEMA_FILE))
}

/// 返回清单中被后面同名键覆盖的键：路径从清单顶层起，另附键在文字中的字节位置。
///
/// 被覆盖的值不会读取，因此不进入其内部查找。
pub(crate) fn duplicate_keys(text: &str) -> Vec<(Vec<Step>, usize)> {
    let mut out = Vec::new();
    if let Some(root) = tree::parse(text) {
        collect_duplicates(&root, &mut Vec::new(), &mut out);
    }
    out
}

fn collect_duplicates(node: &tree::Node, path: &mut Vec<Step>, out: &mut Vec<(Vec<Step>, usize)>) {
    if let Some(members) = node.members() {
        for (index, member) in members.iter().enumerate() {
            path.push(Step::Key(member.key.clone()));
            if members[index + 1..]
                .iter()
                .any(|later| later.key == member.key)
            {
                out.push((path.clone(), member.key_start));
            } else if let Some(value) = &member.value {
                collect_duplicates(value, path, out);
            }
            path.pop();
        }
    } else if let Some(items) = node.items() {
        for (index, item) in items.iter().enumerate() {
            path.push(Step::Index(index));
            collect_duplicates(item, path, out);
            path.pop();
        }
    }
}

/// 字节位置与行列的换算。
pub(crate) struct Lines<'a> {
    text: &'a str,
    starts: Vec<usize>,
}

impl<'a> Lines<'a> {
    /// 记录每行起点，连续的回车和换行只计一次。
    pub(crate) fn new(text: &'a str) -> Self {
        let starts = std::iter::once(0)
            .chain(text.match_indices(['\n', '\r']).filter_map(|(at, ch)| {
                (ch == "\n" || text.as_bytes().get(at + 1) != Some(&b'\n')).then_some(at + 1)
            }))
            .collect();
        Self { text, starts }
    }

    fn line_of(&self, offset: usize) -> usize {
        self.starts.partition_point(|&start| start <= offset) - 1
    }

    fn position(&self, offset: usize) -> Position {
        let offset = offset.min(self.text.len());
        let line = self.line_of(offset);
        let start = self.starts[line];
        let column = self
            .text
            .get(start..offset)
            .map_or(0, |part| part.chars().count());
        Position { line, column }
    }

    /// 返回第 `line` 行（从 0 开始）的字节范围，不含换行符。
    fn line(&self, line: usize) -> Range<usize> {
        let line = line.min(self.starts.len() - 1);
        let start = self.starts[line];
        let end = self.text[start..]
            .find(['\r', '\n'])
            .map_or(self.text.len(), |at| start + at);
        start..end
    }

    /// 把范围截到起始行之内，没有内容时延伸到行尾。
    pub(crate) fn problem(&self, span: Range<usize>, error: bool, message: String) -> Problem {
        let line = self.line(self.line_of(span.start.min(self.text.len())));
        let start = span.start.clamp(line.start, line.end);
        let mut end = span.end.min(line.end);
        if end <= start {
            end = line.end;
        }
        Problem {
            start: self.position(start),
            end: self.position(end),
            error,
            message,
        }
    }
}

/// 把文字转成代码片段中的字面内容。
pub(crate) fn snippet_literal(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(c, '$' | '}' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}
