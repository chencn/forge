//! `reveal` 的测试：只显示光标所在元素的标记，续行去掉容器的标记。

use super::*;

#[test]
fn continuation_lines_drop_container_markers() {
    // 续行的 `>` 和缩进不显示，软换行照原文换行；文字与原文逐字对照。
    let text = "一 **二**\n> 三";
    let Block::Paragraph(inline) = reveal(text, Some(0), None) else {
        panic!();
    };
    assert_eq!(inline.text, "一 二\n三");
    let three = inline.text.find('三').unwrap();
    assert_eq!(inline.source_of(three), text.find('三'));
    let two = inline.text.find('二').unwrap();
    assert_eq!(inline.source_of(two), text.find('二'));
    // 输入法组字排在光标处，其后的文字向后移动。
    let Block::Paragraph(inline) = reveal("甲乙", Some(3), Some("丙")) else {
        panic!();
    };
    assert_eq!(inline.text, "甲丙乙");
    // 组字的字都对应光标的原文位置，其后的文字仍按原文对照。
    assert_eq!(inline.char_source_of("甲".len()), Some(3));
    assert_eq!(inline.char_source_of("甲丙".len()), Some(3));
    // 已输入为其他种类的块（尚未重新解析）时逐字显示。
    let Block::Paragraph(inline) = reveal("- 一\n- 二", Some(0), None) else {
        panic!();
    };
    assert_eq!(inline.text, "- 一\n- 二");
}

#[test]
fn reference_links_and_images_stay_styled_when_caret_is_elsewhere_in_paragraph() {
    let doc = "这一段包含一个[参考链接][ref]和![图][img]以及普通文字。\n\n[ref]: https://example.com\n[img]: https://example.com/a.png\n";
    let parsed = parse(doc);
    let defs = parsed.link_defs.as_deref().unwrap();
    let para = "这一段包含一个[参考链接][ref]和![图][img]以及普通文字。";
    let Block::Paragraph(inline) = reveal_with_defs(para, Some(para.len()), None, defs) else {
        panic!();
    };
    assert_eq!(inline.links, vec!["https://example.com".to_owned()]);
    assert_eq!(inline.images.len(), 1);
    assert!(!inline.text.contains("[ref]"));
    assert!(inline.text.contains("参考链接"));
}
