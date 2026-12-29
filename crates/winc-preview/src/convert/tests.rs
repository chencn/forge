use super::{aligned_block, destination, escape};
use crate::markdown::{self, Align, Block};
use pulldown_cmark::{Event, Parser, Tag};

/// 写出的地址按 Markdown 读回来，要和原地址相同：地址以 `\` 结尾时不能吞掉右括号。
#[test]
fn a_destination_reads_back_unchanged() {
    for url in [r"img\a.png", r"C:\dir\", r"a\(1).png", "a(b).png"] {
        let text = format!("[x]({})", destination(url));
        let read = Parser::new(&text).find_map(|event| match event {
            Event::Start(Tag::Link { dest_url, .. }) => Some(dest_url.into_string()),
            _ => None,
        });
        assert_eq!(read.as_deref(), Some(url), "{text}");
    }
}

/// 回归：圆括号与方括号经 `escape` 后不触发 LaTeX 公式；居中块内的标点转义也应正常还原。
#[test]
fn escaped_parentheses_and_aligned_blocks_parse_cleanly() {
    let mut md = String::new();
    escape(
        "verdict (if indeed a fondness) and [Copyright 1894]",
        &mut md,
    );
    let doc = markdown::parse(&md);
    assert_eq!(doc.blocks.len(), 1);
    let Block::Paragraph(inline) = &doc.blocks[0] else {
        panic!("expected paragraph, got {:?}", doc.blocks[0]);
    };
    assert!(
        inline.images.is_empty(),
        "unexpected math/image: {inline:?}"
    );
    assert_eq!(
        inline.text,
        "verdict (if indeed a fondness) and [Copyright 1894]"
    );

    let mut contact = String::new();
    escape("jordan.smith@example.com — (2021)", &mut contact);
    let centered = aligned_block(Some("center"), contact);
    let doc = markdown::parse(&centered);
    let Block::Paragraph(inline) = &doc.blocks[0] else {
        panic!("expected centered paragraph, got {:?}", doc.blocks[0]);
    };
    assert_eq!(inline.align, Align::Center);
    assert_eq!(inline.text, "jordan.smith@example.com — (2021)");
}
