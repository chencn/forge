use super::*;
use winc_preview::markdown::{parse, split_list_items};

/// 按解析结果给出各顶层块的字节范围，与预览拖动时所用的范围相同。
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

/// 把第 `block` 块移到第 `target` 块之前，返回新原文和改动。
fn try_move(text: &str, block: usize, target: usize) -> (String, TextMove) {
    let moved = moved_block(text, &ranges(text), block, target, "\n").expect("应有改动");
    (apply(text, &moved), moved)
}

/// 把第 `block` 块移到第 `target` 块之前，返回改写后的原文是否保持原来的各块。
fn keeps_structure(text: &str, block: usize, target: usize) -> bool {
    let (out, moved) = try_move(text, block, target);
    keeps_blocks(text, &parse(text).with_blank_lines(text), &out, &moved)
}

/// 把列表的第 `item` 项移到第 `slot` 项之前，返回改动。
fn move_item(text: &str, item: usize, slot: usize) -> Option<TextMove> {
    let list = split_list_items(text).unwrap();
    moved_list_text(text, 0, &list, item, slot)
}

#[test]
fn the_caret_at_the_end_of_a_file_without_a_final_newline_stays_with_its_block() {
    // 光标在文末「B」之后；A 移到文末后插在该处，光标仍在「B」之后。
    let text = "A\n\nB";
    let (out, moved) = try_move(text, 0, 2);
    assert_eq!(out, "B\n\nA");
    assert_eq!(moved.map(4), 1);
    // A 末尾的光标随 A 移动。
    assert_eq!(moved.map(1), 4);
}

#[test]
fn moves_that_change_the_block_structure_are_detected() {
    // 移走两个同类列表之间唯一的段落：两个列表合成一个。
    assert!(!keeps_structure("- a\n- b\n\nP\n\n- c\n\nQ\n", 1, 3));
    // 缩进代码块移到列表项之后：成为该项的内容。
    assert!(!keeps_structure("- a\n\nP\n\n    code\n", 2, 1));
    // 未闭合的围栏移到前面：吞掉其后的各块。
    assert!(!keeps_structure("A\n\n```\nx\n", 1, 0));
    // 两个空行同样不能掩盖结构变化：空行在解析结果中是空段落，围栏仍是下一块。
    assert!(!keeps_structure("A\n\n\n```\nx\n", 2, 0));
    // 块移到文末：落进未闭合的围栏。
    assert!(!keeps_structure("A\n\n```\nx", 0, 2));
    // 普通的移动保持原来的各块。
    assert!(keeps_structure("- a\n- b\n\nP\n\n# H\n", 1, 0));
}

#[test]
fn the_caret_follows_renumbered_markers() {
    let text = "9. 甲\n   续\n10. 乙\n    续\n";
    let moved = move_item(text, 0, 2).unwrap();
    let out = apply(text, &moved);
    assert_eq!(out, "9. 乙\n   续\n10. 甲\n    续\n");
    // 「甲」之后：编号由 9 变为 10，光标仍在「甲」之后。
    let after_first = "9. 甲".len();
    assert_eq!(&out[..moved.map(after_first)], "9. 乙\n   续\n10. 甲");
    // 续行末尾：续行多缩进一列，光标仍在续行末尾。
    let after_rest = "9. 甲\n   续".len();
    assert_eq!(
        &out[..moved.map(after_rest)],
        "9. 乙\n   续\n10. 甲\n    续"
    );
    // 被移到前面的「乙」：编号由 10 变为 9。
    let after_second = "9. 甲\n   续\n10. 乙".len();
    assert_eq!(&out[..moved.map(after_second)], "9. 乙");
}
