//! 解析时启用的语法扩展，以及维基链接的地址。

use std::ops::Range;

use pulldown_cmark::{Event, LinkType, Options, Parser, Tag};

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

/// 返回 `kind` 类链接的地址：维基链接在 `dest` 之前加上 [`WIKI`]。
pub(super) fn link_url(kind: LinkType, dest: &str) -> String {
    match kind {
        LinkType::WikiLink { .. } => format!("{WIKI}{dest}"),
        _ => dest.to_owned(),
    }
}
