//! 多光标与列选择的测试：各命令在每个选区上执行、选区随修改移动、光标撤销与重做。

use super::*;
use crate::DocumentId;

/// 创建内容为 `text` 的 Python 文档（4 空格缩进、`#` 注释），光标放在 `cursors` 各处，
/// 最后一个为主光标。
fn doc(text: &str, cursors: &[usize]) -> Document {
    let mut doc = Document::from_text(DocumentId(1), text);
    doc.set_language("a.py");
    let all = cursors.iter().map(|&p| Selection::point(p)).collect();
    doc.set_selections(all, cursors.len() - 1);
    doc
}

fn text(doc: &Document) -> String {
    doc.text_range(0, usize::MAX).unwrap()
}

fn run(doc: &mut Document, command: Command) {
    doc.execute(command, 10, 4);
}

fn heads(doc: &Document) -> Vec<usize> {
    doc.selections().0.iter().map(|s| s.head).collect()
}

#[test]
fn typing_and_deleting_at_every_cursor_is_one_undo_step() {
    let mut d = doc("ab\nab\nab", &[1, 4, 7]);
    for c in ["x", "y"] {
        run(&mut d, Command::Insert(c.into()));
    }
    assert_eq!(text(&d), "axyb\naxyb\naxyb");
    assert_eq!(heads(&d), [3, 8, 13]);
    // 主光标仍是最后添加的那个。
    assert_eq!(d.selection, Selection::point(13));

    run(&mut d, Command::Backspace { word: false });
    run(&mut d, Command::Delete { word: false });
    assert_eq!(text(&d), "ax\nax\nax");

    // 连续键入合成一个撤销单元；退格、删除各是一个。撤销后光标也回到各自的位置。
    run(&mut d, Command::Undo);
    run(&mut d, Command::Undo);
    assert_eq!(text(&d), "axyb\naxyb\naxyb");
    run(&mut d, Command::Undo);
    assert_eq!(text(&d), "ab\nab\nab");
    assert_eq!(heads(&d), [1, 4, 7]);
    assert!(!d.is_dirty());
    run(&mut d, Command::Redo);
    assert_eq!(text(&d), "axyb\naxyb\naxyb");
    assert_eq!(heads(&d), [3, 8, 13]);
}

#[test]
fn paste_spreads_lines_when_the_counts_match() {
    let mut d = doc("a\nb\nc", &[1, 3, 5]);
    run(&mut d, Command::Paste("1\n2\n3".into()));
    assert_eq!(text(&d), "a1\nb2\nc3");

    // 行数不同时，每个光标都粘贴整段。
    let mut d = doc("a\nb", &[1, 3]);
    run(&mut d, Command::Paste("xy".into()));
    assert_eq!(text(&d), "axy\nbxy");
    run(&mut d, Command::Undo);
    assert_eq!(text(&d), "a\nb");

    // 整行粘贴：每个光标所在行的上方各插入一行。
    let mut d = doc("a\nb", &[0, 2]);
    run(&mut d, Command::InsertLinesAbove("1\n2\n".into()));
    assert_eq!(text(&d), "1\na\n2\nb");
}

#[test]
fn column_selection_skips_short_lines_and_types_on_each_line() {
    let mut d = doc("abcd\na\n\nabcd", &[0]);
    d.select_columns((0, 1), (3, 3), 4);
    // 「a」正好够到框的左边，放一个光标；空行比框的左边短，跳过。
    assert_eq!(
        d.selections().0,
        vec![
            Selection::new(1, 3),
            Selection::point(6),
            Selection::new(9, 11)
        ]
    );
    assert_eq!(d.selection, Selection::new(9, 11));
    run(&mut d, Command::Insert("-".into()));
    assert_eq!(text(&d), "a-d\na-\n\na-d");

    // 框整个在行尾右侧：每行在自己的行尾放一个光标。
    let mut d = doc("1\n22\n\n333", &[0]);
    d.select_columns((0, 8), (3, 8), 4);
    assert_eq!(heads(&d), [1, 4, 5, 9]);

    // 宽度为 0 的框：每行一个光标，向上框选时主光标在上面一行。
    let mut d = doc("ab\nab\nab", &[0]);
    d.select_columns((2, 1), (0, 1), 4);
    assert_eq!(heads(&d), [1, 4, 7]);
    assert_eq!(d.selection, Selection::point(1));
}

#[test]
fn line_commands_run_once_per_group_of_lines() {
    // 同一行上的两个光标只注释一次，相邻的行一起处理。
    let mut d = doc("a = 1\nb = 2\nc = 3", &[0, 2, 8]);
    run(&mut d, Command::ToggleComment);
    assert_eq!(text(&d), "# a = 1\n# b = 2\nc = 3");
    assert_eq!(heads(&d), [2, 4, 12]);
    run(&mut d, Command::Undo);
    assert_eq!(text(&d), "a = 1\nb = 2\nc = 3");

    // 隔开的行各移各的，同一组里的光标跟着整块移动。
    let mut d = doc("1\n2\n3\n4\n5", &[0, 4]);
    run(&mut d, Command::MoveLines { down: true });
    assert_eq!(text(&d), "2\n1\n4\n3\n5");
    assert_eq!(heads(&d), [2, 6]);
    run(&mut d, Command::MoveLines { down: false });
    assert_eq!(text(&d), "1\n2\n3\n4\n5");
    assert_eq!(heads(&d), [0, 4]);

    let mut d = doc("1\n2\n3", &[0, 2]);
    run(&mut d, Command::MoveLines { down: true });
    assert_eq!(text(&d), "3\n1\n2");
    assert_eq!(heads(&d), [2, 4]);
    run(&mut d, Command::DeleteLine);
    assert_eq!(text(&d), "3");
    assert!(!d.has_cursors());

    // 最后一个光标在空行上时，空行也随整块移动。
    let mut d = doc("x\r\n\r\ny", &[0, 3]);
    run(&mut d, Command::MoveLines { down: true });
    assert_eq!(text(&d), "y\r\nx\r\n");
    assert_eq!(heads(&d), [3, 6]);
}

#[test]
fn cursors_are_capped_at_the_limit() {
    // 两万行全选后 `⇧⌥I`：只保留 [`MAX_CURSORS`] 个，记下舍弃过，取出后清除。
    let content = "x\n".repeat(20_000);
    let mut d = doc(&content, &[0]);
    d.selection = Selection::new(0, content.chars().count());
    assert!(d.add_cursors_to_line_ends());
    assert_eq!(d.selections().0.len(), MAX_CURSORS);
    assert!(d.take_cursors_capped() && !d.take_cursors_capped());

    // 列选择拖过两万行：同样只保留上限个，主选区（`head` 所在的行）仍在其中。
    d.select_columns((0, 0), (19_999, 1), 4);
    assert_eq!(d.selections().0.len(), MAX_CURSORS);
    assert_eq!(d.text().pos_to_line_col(d.selection.head).0, 19_999);
    assert!(d.take_cursors_capped());
}

#[test]
fn positions_match_mapping_every_selection_through_every_change() {
    // 伪随机：每个选区上各一两处修改，可能删到、插到相邻选区的边上；覆盖从前往后与
    // 从后往前两种处理顺序，结果与逐个映射全部选区的结果比较。
    let mut seed = 0x2545_f491_4f6c_dd1d_u64;
    let mut next = |bound: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % bound.max(1) as u64) as usize
    };
    for round in 0..200 {
        let forward = round % 4 == 0;
        let mut all = Vec::new();
        let mut pos = 0;
        for _ in 0..1 + next(12) {
            pos += 1 + next(4);
            let len = next(3);
            all.push(if next(2) == 0 {
                Selection::new(pos, pos + len)
            } else {
                Selection::new(pos + len, pos)
            });
            pos += len;
        }
        let mut expected = all.clone();
        let mut positions = Positions::new(all.clone(), forward);
        let order: Vec<usize> = if forward {
            (0..expected.len()).collect()
        } else {
            (0..expected.len()).rev().collect()
        };
        for i in order {
            let lo = if i > 0 { expected[i - 1].to() } else { 0 };
            let hi = match expected.get(i + 1) {
                Some(s) => s.from().max(lo),
                None => expected[i].to() + 3,
            };
            let mut changes = Vec::new();
            for _ in 0..1 + next(2) {
                let start = lo + next(hi - lo + 1);
                let removed = next(hi.saturating_sub(start) + 1);
                changes.push(Change {
                    start,
                    removed: "r".repeat(removed),
                    inserted: "i".repeat(next(4)),
                });
            }
            for s in &mut expected {
                *s = shift_selection(*s, &changes);
            }
            let transaction = Transaction::new(changes, all[i], expected[i], EditKind::Other);
            positions.apply(i..i + 1, &Command::Newline, &transaction);
        }
        assert_eq!(positions.finish(), expected, "round {round}");
    }
}

#[test]
fn assigning_the_selection_drops_the_other_cursors() {
    let mut d = doc("abc\nabc", &[0, 4]);
    assert!(d.has_cursors());
    // 跳转、查找等代码直接给主选区赋值：其余光标随之作废。
    d.selection = Selection::point(2);
    assert!(!d.has_cursors());

    // 不带其余选区的事务改动文本后，其余光标同样作废。
    let mut d = doc("abc\nabc", &[0, 4]);
    let t = winc_core::edit::replace_selection(&d.text, Selection::point(4), "x", EditKind::Other);
    d.apply(t);
    assert!(!d.has_cursors());
}

#[test]
fn vertical_motion_and_rectangles_follow_wide_character_boundaries() {
    let mut d = doc("中文\nabcd", &[2]);
    d.set_advance(winc_core::text::Advance::measured(77., 64., 1.));
    d.move_vertically(1, false, 4);
    assert_eq!(d.selection.head, 5);
    d.move_vertically(-1, false, 4);
    assert_eq!(d.selection.head, 2);
    d.select_columns_units((0, 77), (1, 154), 4);
    assert_eq!(
        d.selections().0,
        [Selection::new(1, 2), Selection::new(4, 5)]
    );
}
