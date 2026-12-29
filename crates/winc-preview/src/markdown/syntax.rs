//! 解析时启用的语法扩展，以及维基链接的地址。

use std::ops::Range;

use pulldown_cmark::{CodeBlockKind, Event, LinkType, Options, Parser, Tag, TagEnd};

/// 维基链接 `[[名字]]` 的地址前缀，其后是名字（可以带 `#标题`）：按文件名查找，不是路径。
pub const WIKI: &str = "\u{1}wiki:";

/// 解析时启用的扩展：GFM 的表格、删除线、任务列表、提示块，以及脚注、公式和维基链接。文首的
/// YAML 由 [`parse`] 处理。
pub(super) fn options() -> Options {
    Options::ENABLE_TABLES
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_GFM
        | Options::ENABLE_MATH
        | Options::ENABLE_WIKILINKS
}

/// 返回整份文档 `text` 带原文字节范围的解析事件。
///
/// 只有文首 `---` 之间的内容按 YAML 元数据解析：开启该扩展时解析库把文中任意一对 `---` 都当作
/// 元数据，因此其余部分不开启，`---` 仍是分隔线。
pub(super) fn parse(text: &str) -> impl Iterator<Item = (Event<'_>, Range<usize>)> {
    let metadata = options() | Options::ENABLE_YAML_STYLE_METADATA_BLOCKS;
    let mut head = 0;
    if text.starts_with("---")
        && let Some((Event::Start(Tag::MetadataBlock(_)), range)) =
            Parser::new_ext(text, metadata).into_offset_iter().next()
        && range.start == 0
    {
        head = range.end;
    }
    let rest = Parser::new_ext(&text[head..], options())
        .into_offset_iter()
        .map(move |(event, range)| (event, range.start + head..range.end + head));
    Parser::new_ext(&text[..head], metadata)
        .into_offset_iter()
        .chain(rest)
}

/// 已闭合的 Markdown 围栏代码块。
pub struct FencedCode {
    /// 正文各行在原文中的字节范围，不含开闭围栏行。
    pub range: Range<usize>,
    /// 围栏信息字符串中的语言标识。
    pub language: Option<String>,
    /// 解析后的正文，已去掉列表和引用标记、围栏的缩进。
    pub text: String,
}

/// 返回原文字节位置 `at` 所在的非空围栏代码块。光标在开闭围栏行时返回 `None`。
pub fn fenced_code_at(source: &str, at: usize) -> Option<FencedCode> {
    let mut events = parse(source);
    let (info, block) = events.find_map(|(event, range)| match event {
        Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(info))) if range.contains(&at) => {
            Some((info, range))
        }
        _ => None,
    })?;
    let start = block.start + source[block.clone()].find('\n')? + 1;
    let mut end = start;
    let mut text = String::new();
    for (event, range) in events {
        match event {
            Event::Text(line) => {
                text.push_str(&line);
                end = range.end;
            }
            Event::End(TagEnd::CodeBlock) => break,
            _ => {}
        }
    }
    // 文档或外层容器结束时解析器也会结束代码块，只有显式闭合时正文之后才有围栏。
    let range = start..end;
    let mark = source[block.start..start]
        .trim_start()
        .as_bytes()
        .first()
        .copied()
        .filter(|&b| matches!(b, b'`' | b'~'))?;
    let mark = char::from(mark);
    if !range.contains(&at)
        || text.trim().is_empty()
        || !source[end..block.end].trim_end().ends_with(mark)
    {
        return None;
    }
    let language =
        winc_core::text::fence::language_in_info(&info).map(|word| info[word].to_owned());
    Some(FencedCode {
        range,
        language,
        text,
    })
}

/// 返回 `kind` 类链接的地址：维基链接在 `dest` 之前加上 [`WIKI`]。
pub(super) fn link_url(kind: LinkType, dest: &str) -> String {
    match kind {
        LinkType::WikiLink { .. } => format!("{WIKI}{dest}"),
        _ => dest.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fenced_code_at_handles_indented_and_unclosed_fences() {
        let indented = "  ```rust\n  let x = 1;\n  ```\n";
        let at = indented.find("let").unwrap();
        let block = fenced_code_at(indented, at).unwrap();
        assert_eq!(block.language.as_deref(), Some("rust"));
        assert_eq!(block.text, "let x = 1;\n");

        let unclosed = "  ```rust\n  let x = 1;\n";
        assert!(fenced_code_at(unclosed, unclosed.find("let").unwrap()).is_none());
    }
}
