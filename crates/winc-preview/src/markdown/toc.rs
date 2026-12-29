//! 目录：只有 `[TOC]`（或 `[[TOC]]`）的段落换成按标题层级嵌套的列表。

use super::{Block, Inline, Item, Style, sections, syntax};

/// 把只有 `[TOC]`（或 `[[TOC]]`，不分大小写）的段落换成目录：按文中标题的层级嵌套的列表，每一项
/// 链接到对应的标题（锚点见 [`sections::heading_keys`]）。`blocks` 是正文的顶层块，不含脚注。
///
/// 目录随标题生成，标题改变时所在块的内容随之改变；没有标题时保留原段落。返回是否有这样的
/// 段落，有时改动标题须重新解析全文。
pub(super) fn contents(
    blocks: &mut [Block],
    fits: impl FnOnce(&Block, usize) -> bool,
) -> Option<bool> {
    // `[[TOC]]` 解析为名字是 `toc` 的维基链接，必须整段只含该链接本身，不能吞掉同段正文。
    let is_marker = |block: &Block| {
        let Block::Paragraph(inline) = block else {
            return false;
        };
        let text = inline.text.trim();
        let wiki = matches!(&inline.links[..], [url] if url.strip_prefix(syntax::WIKI)
            .is_some_and(|name| name.eq_ignore_ascii_case("toc")))
            && text.eq_ignore_ascii_case("toc");
        wiki || text.eq_ignore_ascii_case("[toc]")
    };
    if !blocks.iter().any(is_marker) {
        return Some(false);
    }
    let Some(list) = contents_list(blocks, &[]) else {
        return Some(true);
    };
    if !fits(&list, blocks.iter().filter(|b| is_marker(b)).count()) {
        return None;
    };
    for block in blocks.iter_mut().filter(|block| is_marker(block)) {
        *block = list.clone();
    }
    Some(true)
}

/// 返回目录收录的标题的级别和文字：顶层块中文字不全是空白的标题。
pub(super) fn listed(block: &Block) -> Option<(u8, &Inline)> {
    match block {
        Block::Heading(level, inline) if !inline.text.trim().is_empty() => Some((*level, inline)),
        _ => None,
    }
}

/// 按顶层块 `blocks` 中的标题生成目录列表，没有标题时返回 `None`。
///
/// `numbers` 为空时各项只有标题文字，否则与收录的标题一一对应，有编号的项文字前加上编号。
pub(super) fn contents_list(blocks: &[Block], numbers: &[Option<Box<str>>]) -> Option<Block> {
    let headings: Vec<(u8, String, String)> = blocks
        .iter()
        .zip(sections::heading_keys(blocks))
        .filter_map(|(block, key)| {
            let (level, inline) = listed(block)?;
            Some((level, inline.text.clone(), key?))
        })
        .collect();
    (!headings.is_empty()).then(|| Block::List(None, contents_items(&headings, numbers)))
}

/// 把按先后排列的（级别，标题，锚点）排成嵌套的列表项：级别比前一项高的标题排在前一项下面。
///
/// `numbers` 不为空时与 `headings` 一一对应，是各项文字前显示的编号，没有编号的项为 `None`。
fn contents_items(headings: &[(u8, String, String)], numbers: &[Option<Box<str>>]) -> Vec<Item> {
    let mut items = Vec::new();
    let mut i = 0;
    while i < headings.len() {
        let (level, text, anchor) = &headings[i];
        // 级别更深的后续标题都是这一项的子项。
        let end = headings[i + 1..]
            .iter()
            .position(|(l, _, _)| l <= level)
            .map_or(headings.len(), |k| i + 1 + k);
        let mut inline = Inline::default();
        inline.links.push(format!("#{anchor}"));
        let link = u16::try_from(inline.links.len()).unwrap_or(u16::MAX);
        let style = Style {
            link,
            ..Style::default()
        };
        match numbers.get(i).and_then(Option::as_deref) {
            Some(number) => inline.push(&format!("{number} {text}"), style),
            None => inline.push(text, style),
        }
        let mut blocks = vec![Block::Paragraph(inline)];
        if end > i + 1 {
            let numbers = numbers.get(i + 1..end).unwrap_or_default();
            blocks.push(Block::List(
                None,
                contents_items(&headings[i + 1..end], numbers),
            ));
        }
        items.push(Item {
            task: None,
            task_source: 0,
            blocks,
            bare: false,
        });
        i = end;
    }
    items
}

#[cfg(test)]
mod tests {
    use crate::markdown::{Block, parse};

    #[test]
    fn toc_deduplicates_heading_anchors_and_keeps_inline_wiki_toc_paragraphs() {
        let doc = parse(
            "[TOC]\n\n详见 [[TOC]] 说明。\n\n## Section A\n\n### Example\n\n## Section B\n\n### Example\n",
        );
        let Block::List(None, items) = &doc.blocks[0] else {
            panic!("expected [TOC] to become a list");
        };
        let Block::Paragraph(prose) = &doc.blocks[1] else {
            panic!("inline [[TOC]] paragraph must stay a paragraph");
        };
        assert_eq!(prose.text, "详见 TOC 说明。");
        let first_sub = match &items[0].blocks[1] {
            Block::List(None, sub) => match &sub[0].blocks[0] {
                Block::Paragraph(p) => p.links[0].as_str(),
                _ => panic!(),
            },
            _ => panic!(),
        };
        let second_sub = match &items[1].blocks[1] {
            Block::List(None, sub) => match &sub[0].blocks[0] {
                Block::Paragraph(p) => p.links[0].as_str(),
                _ => panic!(),
            },
            _ => panic!(),
        };
        assert_eq!(first_sub, "#example");
        assert_eq!(second_sub, "#example-1");
    }
}
