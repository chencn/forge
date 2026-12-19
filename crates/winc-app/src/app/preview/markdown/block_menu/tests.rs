//! 块操作的纯函数测试：删除、粘贴与转换改写出的原文。

use std::ops::Range;

use winc_preview::markdown::{Alert, parse, split_list_items};

use super::*;

/// 按解析结果给出各顶层块的字节范围，与预览里用的范围相同。
fn ranges(text: &str) -> Vec<Range<usize>> {
    parse(text).with_blank_lines(text).ranges
}

/// 依次应用各处改动。
fn apply(text: &str, moved: &TextMove) -> String {
    let mut out = text.to_owned();
    for edit in &moved.edits {
        out.replace_range(edit.range.clone(), &edit.text);
    }
    out
}

/// 删除顶层块后的原文。
fn delete(text: &str, block: usize) -> String {
    let moved = plan_delete(text, &ranges(text), Element::Block(block), None, "\n")
        .expect("应生成删除方案");
    apply(text, &moved)
}

/// 删除列表项后的原文，列表是文档的第一个块。
fn delete_item(text: &str, item: usize) -> String {
    let list = split_list_items(text).expect("应拆出列表项");
    let moved = plan_delete(
        text,
        &ranges(text),
        Element::Item { block: 0, item },
        Some(&list),
        "\n",
    )
    .expect("应生成删除方案");
    apply(text, &moved)
}

/// 转换列表项之后的原文。
fn convert_item(text: &str, item: usize, target: BlockTarget) -> String {
    let list = split_list_items(text).expect("应拆出列表项");
    let moved = plan_convert(
        text,
        &ranges(text),
        Element::Item { block: 0, item },
        Some(&list),
        target,
        "\n",
    )
    .expect("应生成转换方案");
    apply(text, &moved)
}

/// 用指定的行尾转换顶层块之后的原文。
fn convert_with(text: &str, target: BlockTarget, eol: &str) -> String {
    let moved = plan_convert(text, &ranges(text), Element::Block(0), None, target, eol)
        .expect("应生成转换方案");
    apply(text, &moved)
}

/// 只有一个范围的范围表。
fn only(range: Range<usize>) -> Vec<Range<usize>> {
    std::iter::once(range).collect()
}

#[test]
fn converts_list_items_in_place() {
    // 原位替换首项。
    assert_eq!(
        convert_item("- 甲\n- 乙", 0, BlockTarget::Paragraph),
        "甲\n\n- 乙"
    );
    assert_eq!(
        convert_item("- 甲\n- 乙", 0, BlockTarget::Heading(1)),
        "# 甲\n\n- 乙"
    );
    assert_eq!(
        convert_item("- 甲\n- 乙", 0, BlockTarget::Quote),
        "> 甲\n\n- 乙"
    );
    // 有序列表首项转段落：后续项重新从 1 编号。
    assert_eq!(
        convert_item("1. 甲\n2. 乙\n3. 丙", 0, BlockTarget::Paragraph),
        "甲\n\n1. 乙\n2. 丙"
    );
    // 中间项原位替换：拆成三块，后段有序列表重新编号。
    assert_eq!(
        convert_item("1. 甲\n2. 乙\n3. 丙", 1, BlockTarget::Heading(4)),
        "1. 甲\n\n#### 乙\n\n1. 丙"
    );
    assert_eq!(
        convert_item("1. 甲\n2. 乙\n3. 丙", 1, BlockTarget::Code),
        "1. 甲\n\n```\n乙\n```\n\n1. 丙"
    );
    assert_eq!(
        convert_item("1. 甲\n2. 乙\n3. 丙", 1, BlockTarget::Bullet),
        "1. 甲\n\n- 乙\n\n1. 丙"
    );
    // 末项原位替换。
    assert_eq!(
        convert_item("- 甲\n- 乙", 1, BlockTarget::Callout(Alert::Tip)),
        "- 甲\n\n> [!TIP]\n> 乙"
    );
    // 无序列表项之间切换普通项与任务项：原位改记号，不拆列表。
    assert_eq!(
        convert_item("- 甲\n- 乙", 0, BlockTarget::Task),
        "- [ ] 甲\n- 乙"
    );
    assert_eq!(
        convert_item("- [ ] 甲\n- [ ] 乙", 0, BlockTarget::Bullet),
        "- 甲\n- [ ] 乙"
    );
    // 列表只剩一项时整块替换。
    let list = ListItems {
        ranges: only(0..5),
        ordered: None,
    };
    let moved = plan_convert(
        "- 甲",
        &ranges("- 甲"),
        Element::Item { block: 0, item: 0 },
        Some(&list),
        BlockTarget::Paragraph,
        "\n",
    )
    .expect("应生成转换方案");
    assert_eq!(apply("- 甲", &moved), "甲");
}

#[test]
fn deletes_blocks() {
    assert_eq!(delete("甲\n\n乙\n\n丙\n", 0), "乙\n\n丙\n");
    assert_eq!(delete("甲\n\n乙\n\n丙\n", 1), "甲\n\n丙\n");
    assert_eq!(delete("甲\n\n乙\n\n丙\n", 2), "甲\n\n乙\n");
    assert_eq!(delete("甲\n\n乙\n", 1), "甲\n");
    assert_eq!(delete("甲\n", 0), "");
    assert_eq!(delete("\n\n甲\n", 2), "\n\n");
}

#[test]
fn deletes_list_items() {
    assert_eq!(delete_item("- 甲\n- 乙\n- 丙\n", 0), "- 乙\n- 丙\n");
    assert_eq!(delete_item("- 甲\n- 乙\n- 丙\n", 1), "- 甲\n- 丙\n");
    assert_eq!(delete_item("- 甲\n- 乙\n- 丙\n", 2), "- 甲\n- 乙\n");
    assert_eq!(delete_item("1. 甲\n2. 乙\n3. 丙\n", 0), "1. 乙\n2. 丙\n");
    assert_eq!(delete_item("1. 甲\n2. 乙\n3. 丙\n", 1), "1. 甲\n2. 丙\n");
    assert_eq!(delete_item("1. 甲\n2. 乙\n3. 丙\n", 2), "1. 甲\n2. 乙\n");
    assert_eq!(delete_item("- 甲\n\n- 乙\n", 1), "- 甲\n");
}

#[test]
fn converts_a_crlf_document_without_extra_carriage_returns() {
    let out = convert_with("甲\r\n乙\r\n", BlockTarget::Bullet, "\r\n");
    assert_eq!(out, "- 甲\r\n  乙\r\n");
    assert!(!out.contains("\r\r\n"));
}
