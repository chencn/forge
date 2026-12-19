use winc_preview::markdown::{parse, split_list_items};

use super::{InsertSide, TextInsert, plan_block_insert, plan_list_item_insert};

/// 对 `text` 应用 `insert`，并在光标位置插入 `|` 方便断言。
fn apply_with_caret(text: &str, insert: TextInsert) -> String {
    let mut out = format!(
        "{}{}{}",
        &text[..insert.range.start],
        insert.text,
        &text[insert.range.end..]
    );
    out.insert(insert.caret, '|');
    out
}

fn insert_block_live(text: &str, block: usize, side: InsertSide) -> String {
    insert_block_mode(text, block, side, true)
}

fn insert_block_split(text: &str, block: usize, side: InsertSide) -> String {
    insert_block_mode(text, block, side, false)
}

fn insert_block_mode(text: &str, block: usize, side: InsertSide, live: bool) -> String {
    let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let parsed = parse(text);
    let plan =
        plan_block_insert(text, &parsed.ranges, block, side, eol, live).expect("应生成插入方案");
    apply_with_caret(text, plan)
}

fn insert_item(text: &str, item: usize, side: InsertSide) -> String {
    let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let list = split_list_items(text).expect("应拆出列表项");
    let plan = plan_list_item_insert(text, 0, &list, item, side, eol).expect("应生成插入方案");
    apply_with_caret(text, plan)
}

#[test]
fn preserves_crlf_line_endings_when_inserting_blocks() {
    assert_eq!(
        insert_block_live("甲\r\n\r\n乙\r\n", 1, InsertSide::Above),
        "甲\r\n\r\n|\r\n乙\r\n"
    );
    assert_eq!(
        insert_block_live("甲\r\n\r\n乙\r\n", 0, InsertSide::Below),
        "甲\r\n\r\n|\r\n乙\r\n"
    );
    assert_eq!(
        insert_block_live("甲\r\n", 0, InsertSide::Below),
        "甲\r\n\r\n|"
    );
    assert_eq!(
        insert_block_split("甲\r\n\r\n乙\r\n", 1, InsertSide::Above),
        "甲\r\n\r\n|\r\n\r\n乙\r\n"
    );
}

#[test]
fn inserts_loose_and_ordered_list_items_with_renumbering() {
    assert_eq!(
        insert_item("- 甲\n\n- 乙\n", 0, InsertSide::Below),
        "- 甲\n\n- |\n\n- 乙\n"
    );
    assert_eq!(
        insert_item("- 甲\n\n- 乙\n", 1, InsertSide::Below),
        "- 甲\n\n- 乙\n\n- |\n"
    );
    assert_eq!(
        insert_item("1. 甲\n2. 乙\n3. 丙\n", 0, InsertSide::Above),
        "1. |\n2. 甲\n3. 乙\n4. 丙\n"
    );
    assert_eq!(
        insert_item("1. 甲\n2. 乙\n3. 丙\n", 1, InsertSide::Above),
        "1. 甲\n2. |\n3. 乙\n4. 丙\n"
    );
    assert_eq!(
        insert_item("1. 甲\n2. 乙\n3. 丙\n", 1, InsertSide::Below),
        "1. 甲\n2. 乙\n3. |\n4. 丙\n"
    );
    assert_eq!(
        insert_item("1. 甲\n2. 乙\n3. 丙\n", 2, InsertSide::Below),
        "1. 甲\n2. 乙\n3. 丙\n4. |\n"
    );
    // 自定义起始编号与 `)` 分隔符。
    assert_eq!(
        insert_item("5) 甲\n6) 乙\n", 0, InsertSide::Below),
        "5) 甲\n6) |\n7) 乙\n"
    );
    // 全部写作 `1.` 的有序列表保持原样，不改写其余编号。
    assert_eq!(
        insert_item("1. 甲\n1. 乙\n", 0, InsertSide::Below),
        "1. 甲\n1. |\n1. 乙\n"
    );
    // CRLF 有序列表。
    assert_eq!(
        insert_item("1. 甲\r\n2. 乙\r\n", 0, InsertSide::Below),
        "1. 甲\r\n2. |\r\n3. 乙\r\n"
    );
}
