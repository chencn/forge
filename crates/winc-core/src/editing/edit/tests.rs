//! `edit` 模块的测试：换行的缩进规则、缩进与注释切换、行的移动与删除、粘贴的缩进调整，
//! 以及撤销栈的合并与裁剪。

use ropey::Rope;

use super::*;

/// 测试用的编辑参数：4 空格缩进、LF 换行、`#` 行注释、单引号界定字符串。
const OPTIONS: EditOptions<'static> = EditOptions {
    tab_width: 4,
    indent_unit: "    ",
    line_ending: "\n",
    indent_after: &[':', '{'],
    tag_indent: false,
    line_comment: Some("# "),
    block_comment: None,
    single_quote_string: true,
    brackets: None,
};

fn run(
    text: &str,
    selection: Selection,
    f: impl Fn(&Rope, Selection) -> Option<Transaction>,
) -> (String, Selection, String) {
    let original = Rope::from_str(text);
    let mut rope = original.clone();
    let transaction = f(&rope, selection).expect("transaction");
    transaction.apply(&mut rope);
    let after = rope.to_string();

    let mut history = History::default();
    history.push(transaction.clone());
    history.undo(&mut rope).unwrap();
    assert_eq!(rope.to_string(), text, "撤销后应恢复原文");

    (after, transaction.after, original.to_string())
}

#[test]
fn move_lines_swaps_with_the_neighbour_and_keeps_line_endings() {
    let mut text = Rope::from_str("a\r\nbb\r\nccc\r\n");
    // 光标在 `bb` 的第二个字符上，向上移动：与 `a` 对调，光标随之移动。
    let sel = Selection::point(4);
    let tx = move_lines(&text, sel, false).unwrap();
    tx.apply(&mut text);
    assert_eq!(text.to_string(), "bb\r\na\r\nccc\r\n");
    assert_eq!(tx.after, Selection::point(1));
    // 已在首行，无法继续向上移动。
    assert!(move_lines(&text, tx.after, false).is_none());

    // 选中两行向下移动。
    let mut text = Rope::from_str("1\n2\n3\n4");
    let sel = Selection::new(0, 3);
    let tx = move_lines(&text, sel, true).unwrap();
    tx.apply(&mut text);
    assert_eq!(text.to_string(), "3\n1\n2\n4");
    assert_eq!(tx.after, Selection::new(2, 5));
    // 已在末行，无法继续向下移动。
    let last = Selection::point(text.len_chars());
    assert!(move_lines(&text, last, true).is_none());

    // 选中一整行（到下一行行首）、下一行是最后一行：选区不越过文本末尾。
    let mut text = Rope::from_str("a\nb\n");
    let tx = move_lines(&text, Selection::new(2, 4), true).unwrap();
    tx.apply(&mut text);
    assert_eq!(text.to_string(), "a\n\nb");
    assert_eq!(tx.after, Selection::new(3, 4));
}

/// 拖放选中的文字：移到前面、移到后面、复制，撤销一次即恢复；放在选区之内不改动。
#[test]
fn drop_text_moves_or_copies_the_selection() {
    let original = "one two three";
    // 选中「two」（4..7）。
    let sel = Selection::new(4, 7);

    // 移到开头：先删后插，插入点不受影响。
    let mut text = Rope::from_str(original);
    let tx = drop_text(&text, sel, 0, false).unwrap();
    tx.apply(&mut text);
    assert_eq!(text.to_string(), "twoone  three");
    assert_eq!(tx.after, Selection::new(0, 3));
    // 撤销按相反顺序逐条撤回。
    for change in tx.changes.iter().rev() {
        change.revert(&mut text);
    }
    assert_eq!(text.to_string(), original);

    // 移到末尾：插入点在删除处之后，前移三个字符。
    let mut text = Rope::from_str(original);
    let tx = drop_text(&text, sel, 13, false).unwrap();
    tx.apply(&mut text);
    assert_eq!(text.to_string(), "one  threetwo");
    assert_eq!(tx.after, Selection::new(10, 13));

    // 复制：原处保留，可以放在选区的端点上。
    let mut text = Rope::from_str(original);
    let tx = drop_text(&text, sel, 7, true).unwrap();
    tx.apply(&mut text);
    assert_eq!(text.to_string(), "one twotwo three");
    assert_eq!(tx.after, Selection::new(7, 10));

    // 放在选区之内、移动到选区端点、空选区，都不改动。
    let text = Rope::from_str(original);
    assert!(drop_text(&text, sel, 5, false).is_none());
    assert!(drop_text(&text, sel, 5, true).is_none());
    assert!(drop_text(&text, sel, 7, false).is_none());
    assert!(drop_text(&text, Selection::point(4), 0, false).is_none());
}

#[test]
fn word_deletion_stops_at_cjk_latin_and_punctuation_boundaries() {
    // 向后删除一个词删到词尾，保留其后的空白；向前删除一个词删到词首。
    let text = "说明：使用VSCode编辑  文本";
    let (out, _, _) = run(text, Selection::point(5), |t, s| delete_forward(t, s, true));
    assert_eq!(out, "说明：使用编辑  文本");
    let (out, _, _) = run(text, Selection::point(13), |t, s| {
        delete_forward(t, s, true)
    });
    assert_eq!(out, "说明：使用VSCode编辑");
    let (out, _, _) = run(text, Selection::point(13), |t, s| {
        backspace(t, s, true, &OPTIONS)
    });
    assert_eq!(out, "说明：使用VSCode  文本");
    let (out, _, _) = run(text, Selection::point(3), |t, s| {
        backspace(t, s, true, &OPTIONS)
    });
    // 光标左侧是单个标点且其左侧紧邻词时，连同该词一起删除。
    assert_eq!(out, "使用VSCode编辑  文本");
}

#[test]
fn delete_lines_and_to_line_start() {
    let (out, sel, _) = run("ab\ncd\nef", Selection::point(4), delete_lines);
    assert_eq!(out, "ab\nef");
    assert_eq!(sel, Selection::point(4));

    let (out, _, _) = run("ab\ncd", Selection::point(4), delete_lines);
    assert_eq!(out, "ab");

    // `⌘⌫`：删到行首；已在行首时与上一行相接；有选区时删除选区。
    let (out, sel, _) = run("ab\n  cd", Selection::point(6), delete_to_line_start);
    assert_eq!((out.as_str(), sel), ("ab\nd", Selection::point(3)));
    let (out, sel, _) = run("ab\ncd", Selection::point(3), delete_to_line_start);
    assert_eq!((out.as_str(), sel), ("abcd", Selection::point(2)));
    let (out, _, _) = run("ab\ncd", Selection::new(1, 4), delete_to_line_start);
    assert_eq!(out, "ad");

    // `⌃K`：删到行尾；已在行尾时删除换行符，与下一行相接；最后一行行尾无事可做；有选区时
    // 删除选区。
    let (out, sel, _) = run("ab  cd\nef", Selection::point(2), delete_to_line_end);
    assert_eq!((out.as_str(), sel), ("ab\nef", Selection::point(2)));
    let (out, sel, _) = run("ab\ncd", Selection::point(2), delete_to_line_end);
    assert_eq!((out.as_str(), sel), ("abcd", Selection::point(2)));
    assert!(delete_to_line_end(&Rope::from_str("ab\ncd"), Selection::point(5)).is_none());
    let (out, _, _) = run("ab\ncd", Selection::new(1, 4), delete_to_line_end);
    assert_eq!(out, "ad");
}

#[test]
fn undo_reverts_every_change_in_reverse_order() {
    let mut rope = Rope::from_str("ab");
    let mut history = History::default();
    let changes = vec![
        Change {
            start: 0,
            removed: "a".to_string(),
            inserted: "xyz".to_string(),
        },
        Change {
            start: 3,
            removed: "b".to_string(),
            inserted: String::new(),
        },
    ];
    let mut t = Transaction::new(
        changes,
        Selection::new(0, 2),
        Selection::point(3),
        EditKind::Other,
    );
    t.extra_before = vec![Selection::point(1)];
    t.apply(&mut rope);
    assert_eq!(rope.to_string(), "xyz");
    history.push(t);

    let restored = history.undo(&mut rope).unwrap();
    assert_eq!(rope.to_string(), "ab");
    assert_eq!(restored.selection, Selection::new(0, 2));
    assert_eq!(restored.extra, [Selection::point(1)]);
    assert_eq!(restored.first, 0);
    history.redo(&mut rope).unwrap();
    assert_eq!(rope.to_string(), "xyz");
}

#[test]
fn trimming_the_oldest_edits_keeps_the_dirty_mark_right() {
    let mut rope = Rope::new();
    let mut history = History::default();
    let push = |history: &mut History, rope: &mut Rope, c: &str| {
        let at = rope.len_chars();
        let t = replace_selection(&*rope, Selection::point(at), c, EditKind::Other);
        t.apply(rope);
        history.push(t);
    };

    // 保存时的内容（`a`）随最早的事务一起丢弃：撤到底也回不去，一直算有修改。
    for c in ["a", "b", "c"] {
        push(&mut history, &mut rope, c);
        if c == "a" {
            history.mark_saved();
        }
    }
    let one = history.undo_bytes / 3;
    history.trim(one);
    assert_eq!((history.undo.len(), history.undo_bytes), (1, one));
    assert!(history.is_dirty());
    history.undo(&mut rope).unwrap();
    assert_eq!(rope.to_string(), "ab");
    assert!(history.undo(&mut rope).is_none(), "最早的两次已丢弃");
    assert!(history.is_dirty());
    assert_eq!(history.undo_bytes, 0);

    // 保存时的内容恰是撤到底时的内容：撤到底后不算有修改。
    history.clear();
    push(&mut history, &mut rope, "d");
    history.mark_saved();
    push(&mut history, &mut rope, "e");
    history.trim(one);
    assert_eq!(history.undo.len(), 1);
    assert!(history.is_dirty());
    history.undo(&mut rope).unwrap();
    assert_eq!(rope.to_string(), "abd");
    assert!(!history.is_dirty());
    history.redo(&mut rope).unwrap();
    assert!(history.is_dirty());
    assert_eq!(history.undo_bytes, one);

    // 栈顶的一个总会保留，即使栈顶事务本身就超过上限。
    history.trim(0);
    assert_eq!(history.undo.len(), 1);
}

/// 在 `rope` 的 `at` 处把 `removed` 个字符替换为 `text`，应用后入栈。
fn replaced(
    history: &mut History,
    rope: &mut Rope,
    at: usize,
    removed: usize,
    text: &str,
    kind: EditKind,
) {
    let t = replace_selection(&*rope, Selection::new(at, at + removed), text, kind);
    t.apply(rope);
    history.push(t);
}

#[test]
fn a_group_is_one_undo_unit_whatever_the_kinds_and_intervals() {
    let mut rope = Rope::from_str("one two three");
    let mut history = History::default();

    // 一次删除，之后在别处键入，再隔开超过合并间隔后换行：类别、位置、间隔都不满足键入的合并条件。
    history.begin_group();
    replaced(&mut history, &mut rope, 4, 4, "", EditKind::Other);
    replaced(&mut history, &mut rope, 0, 0, "x", EditKind::Typing);
    let mut late = replace_selection(&rope, Selection::point(1), "\n", EditKind::Other);
    late.time += history::MERGE_WINDOW * 3;
    late.apply(&mut rope);
    history.push(late);
    history.end_group();

    assert_eq!(rope.to_string(), "x\none three");
    assert_eq!(history.undo.len(), 1);
    assert_eq!(history.undo_bytes, history.undo[0].bytes);
    assert_eq!(
        history.undo[0].bytes,
        history::changes_size(&history.undo[0].changes)
    );

    // 撤销回到第一个事务之前的选区，重做回到最后一个事务之后的选区。
    let restored = history.undo(&mut rope).unwrap();
    assert_eq!(rope.to_string(), "one two three");
    assert_eq!(restored.selection, Selection::new(4, 8));
    assert_eq!(restored.first, 0);
    assert!(!history.is_dirty());
    assert!(history.undo(&mut rope).is_none());
    let restored = history.redo(&mut rope).unwrap();
    assert_eq!(rope.to_string(), "x\none three");
    assert_eq!(restored.selection, Selection::point(2));
    assert_eq!(history.undo_bytes, history.undo[0].bytes);
}

/// 整体替换在分组中也是独立的撤销单元，占用计入撤销栈；撤销、重做都报告它的版本号，有了新的
/// 修改、不能再重做或超过撤销栈的上限之后不再保留。
#[test]
fn a_replacement_stays_its_own_undo_unit() {
    let mut rope = Rope::from_str("abc");
    let mut history = History::default();
    history.begin_group();
    replaced(&mut history, &mut rope, 3, 0, "d", EditKind::Other);
    let bytes = history.undo_bytes;
    history.push(Transaction::replaced(
        Selection::new(0, 4),
        Selection::point(0),
        100,
    ));
    assert_eq!(history.undo_bytes, bytes + 100);
    let version = history.version();
    replaced(&mut history, &mut rope, 0, 0, "x", EditKind::Other);
    history.end_group();
    assert_eq!(history.undo.len(), 3);

    assert_eq!(history.undo(&mut rope).unwrap().replaced, None);
    let restored = history.undo(&mut rope).unwrap();
    assert_eq!(
        (restored.replaced, restored.selection),
        (Some(version), Selection::new(0, 4))
    );
    assert_eq!(history.redo(&mut rope).unwrap().replaced, Some(version));
    assert!(history.holds(version));
    history.undo(&mut rope).unwrap();
    replaced(&mut history, &mut rope, 0, 0, "y", EditKind::Other);
    assert!(!history.holds(version));

    // 计入撤销栈的上限：超过时与其他事务一样从最早的丢弃。
    history.push(Transaction::replaced(
        Selection::point(0),
        Selection::point(0),
        100,
    ));
    let version = history.version();
    replaced(&mut history, &mut rope, 0, 0, "z", EditKind::Other);
    history.trim(50);
    assert!(!history.holds(version));
}

#[test]
fn sealing_inside_a_group_starts_a_new_unit() {
    let mut rope = Rope::new();
    let mut history = History::default();

    // 一次插入的中途发起保存：保存之前、之后的输入各成一个撤销单元，撤销一次正好回到写出的内容。
    history.begin_group();
    replaced(&mut history, &mut rope, 0, 0, "ab", EditKind::Typing);
    replaced(&mut history, &mut rope, 2, 0, "\n", EditKind::Other);
    let version = history.seal();
    replaced(&mut history, &mut rope, 3, 0, "c", EditKind::Typing);
    replaced(&mut history, &mut rope, 4, 0, "\n", EditKind::Other);
    history.end_group();
    history.mark_saved_version(version);

    assert_eq!(history.undo.len(), 2);
    assert!(history.is_dirty());
    history.undo(&mut rope).unwrap();
    assert_eq!(rope.to_string(), "ab\n");
    assert!(!history.is_dirty());
    history.undo(&mut rope).unwrap();
    assert_eq!(rope.to_string(), "");

    // 分组期间撤销之后入栈的事务同样另起一个单元。
    history.begin_group();
    replaced(&mut history, &mut rope, 0, 0, "x", EditKind::Other);
    history.undo(&mut rope).unwrap();
    replaced(&mut history, &mut rope, 0, 0, "y", EditKind::Other);
    replaced(&mut history, &mut rope, 1, 0, "z", EditKind::Other);
    history.end_group();
    assert_eq!(history.undo.len(), 1);
    assert_eq!(rope.to_string(), "yz");
}

/// 在 `rope` 的 `at` 处键入 `text`，记入 `history`。
fn type_at(rope: &mut Rope, history: &mut History, at: usize, text: &str) {
    let t = replace_selection(&*rope, Selection::point(at), text, EditKind::Typing);
    t.apply(rope);
    history.push(t);
}

#[test]
fn provisional_edits_leave_no_undo_or_redo_entries() {
    let mut rope = Rope::new();
    let mut history = History::default();
    type_at(&mut rope, &mut history, 0, "ab");
    type_at(&mut rope, &mut history, 2, "c");
    history.undo(&mut rope).unwrap();
    assert_eq!(rope.to_string(), "");
    history.redo(&mut rope).unwrap();
    type_at(&mut rope, &mut history, 3, "d");
    history.undo(&mut rope).unwrap();
    // 撤销栈中是 `abc`，重做栈中是 `d`；临时键入紧接在 `abc` 之后，也不并入该撤销单元。
    let (version, dirty) = (history.version(), history.is_dirty());
    history.begin_provisional();
    assert!(history.in_provisional());
    type_at(&mut rope, &mut history, 3, "x");
    type_at(&mut rope, &mut history, 4, "y");
    assert_eq!(rope.to_string(), "abcxy");
    // 撤销不越过开始时的位置。
    history.undo(&mut rope).unwrap();
    assert!(history.undo(&mut rope).is_none());
    assert_eq!(rope.to_string(), "abc");
    history.redo(&mut rope).unwrap();
    assert_eq!(history.end_provisional(&mut rope), Some(3));
    assert!(!history.in_provisional());
    assert_eq!(rope.to_string(), "abc");
    assert_eq!((history.version(), history.is_dirty()), (version, dirty));
    // 开始前的重做记录仍可重做，撤销栈仍是开始前的一个单元。
    history.redo(&mut rope).unwrap();
    assert_eq!(rope.to_string(), "abcd");
    history.undo(&mut rope).unwrap();
    history.undo(&mut rope).unwrap();
    assert_eq!(rope.to_string(), "");
    assert!(history.undo(&mut rope).is_none());
}

#[test]
fn provisional_edits_do_not_amend_earlier_units_and_end_after_clear() {
    let mut rope = Rope::new();
    let mut history = History::default();
    type_at(&mut rope, &mut history, 0, "a");
    history.begin_provisional();
    let t = replace_selection(&rope, Selection::point(1), "b", EditKind::Other);
    t.apply(&mut rope);
    history.amend(t);
    assert_eq!(history.end_provisional(&mut rope), Some(1));
    assert_eq!(rope.to_string(), "a");
    assert_eq!(history.end_provisional(&mut rope), None);
    // 没有修改时结束不改变文本。
    history.begin_provisional();
    assert_eq!(history.end_provisional(&mut rope), None);
    // 重新读取文件清空记录后，临时编辑随之结束。
    history.begin_provisional();
    history.clear();
    assert!(!history.in_provisional());
}

/// 在 `rope` 上把 `ranges` 各处替换为 `text`，作为一个事务记入 `history`。
fn replace_all(rope: &mut Rope, history: &mut History, ranges: &[(usize, usize)], text: &str) {
    let mut changes = Vec::new();
    let mut grown = 0isize;
    for &(a, b) in ranges {
        let start = a.saturating_add_signed(grown);
        let removed: String = rope.slice(a..b).to_string();
        changes.push(Change {
            start,
            removed,
            inserted: text.to_owned(),
        });
        grown += text.chars().count() as isize - (b - a) as isize;
    }
    let t = Transaction::new(
        changes,
        Selection::point(0),
        Selection::point(0),
        EditKind::Other,
    );
    t.apply(rope);
    history.push(t);
}

#[test]
fn rebase_maps_edits_outside_the_provisional_regions() {
    let mut rope = Rope::from_str("foo(foo); bar\n");
    let mut history = History::default();
    history.begin_provisional();
    replace_all(&mut rope, &mut history, &[(0, 3), (4, 7)], "quux");
    assert_eq!(rope.to_string(), "quux(quux); bar\n");
    // 在 `bar` 之后插入：撤回临时编辑之后位置前移两个字符。
    let outside = replace_selection(&rope, Selection::point(15), "!", EditKind::Other);
    let rebased = history.rebase_provisional(&outside).unwrap();
    assert_eq!(rebased.changes[0].start, 13);
    assert_eq!(rebased.after, Selection::point(14));
    // 紧挨着或落在改动过的区间中的修改无法换算。
    for at in [4, 7, 9] {
        let touching = replace_selection(&rope, Selection::point(at), "!", EditKind::Other);
        assert!(history.rebase_provisional(&touching).is_none(), "{at}");
    }
    history.end_provisional(&mut rope);
    rebased.apply(&mut rope);
    assert_eq!(rope.to_string(), "foo(foo); bar!\n");
}

/// 切换选区块注释；每个用例为（原文，选区两端，结果）。
#[test]
fn block_comment_wraps_and_unwraps_the_selection() {
    for (text, from, to, expected) in [
        ("a bc d", 2, 4, "a /* bc */ d"),
        ("a /* bc */ d", 5, 7, "a bc d"),
        ("ab", 1, 1, "a/*  */b"),
        ("x\ny", 0, 3, "/* x\ny */"),
        // 两端分属两段注释时不拆开已有的注释。
        ("/* a */ b /* c */", 3, 14, "/* /* a */ b /* c */ */"),
    ] {
        let (out, _, _) = run(text, Selection::new(from, to), |t, s| {
            toggle_selection_block_comment(t, s, Some(("/*", "*/")))
        });
        assert_eq!(out, expected, "{text:?} {from}..{to}");
    }
}

/// 制表符和空格混用时，注释前缀按显示列对齐，不插进缩进中间。
#[test]
fn line_comments_align_by_display_column() {
    let options = EditOptions {
        line_comment: Some("// "),
        ..OPTIONS
    };
    let toggle = |text: &str| {
        let end = Rope::from_str(text).len_chars();
        run(text, Selection::new(0, end), |t, s| {
            toggle_comment(t, s, &options)
        })
        .0
    };
    assert_eq!(toggle("\tfoo\n    bar"), "\t// foo\n    // bar");
    assert_eq!(toggle("\t\tfoo\n    bar"), "\t// \tfoo\n    // bar");
}

#[test]
fn consecutive_deletes_undo_as_one_unit() {
    let mut rope = Rope::from_str("abcdefghij\nxyz");
    let mut history = History::default();
    let mut sel = Selection::point(10);
    let run = |history: &mut History, rope: &mut Rope, sel: &mut Selection, forward: bool| {
        let t = if forward {
            delete_forward(&*rope, *sel, false)
        } else {
            backspace(&*rope, *sel, false, &OPTIONS)
        };
        let t = t.unwrap();
        t.apply(rope);
        *sel = t.after;
        history.push(t);
    };

    // 退格连续删掉 `defghij` 为一个撤销单元，一次撤销放回整段。
    for _ in 0..7 {
        run(&mut history, &mut rope, &mut sel, false);
    }
    assert_eq!(rope.to_string(), "abc\nxyz");
    assert_eq!(history.undo.len(), 1);
    history.undo(&mut rope).unwrap();
    assert_eq!(rope.to_string(), "abcdefghij\nxyz");

    // 退格删掉换行符另起一个撤销单元，不与前后的删除合并。
    let mut history = History::default();
    sel = Selection::point(11);
    for _ in 0..4 {
        run(&mut history, &mut rope, &mut sel, false);
    }
    assert_eq!(rope.to_string(), "abcdefgxyz");
    assert_eq!(history.undo.len(), 2);
    let restored = history.undo(&mut rope).unwrap();
    history.undo(&mut rope).unwrap();
    assert_eq!(rope.to_string(), "abcdefghij\nxyz");
    assert_eq!(restored.selection, Selection::point(10));

    // 向后删除同样合并；中间键入则另起一个撤销单元。
    let mut history = History::default();
    sel = Selection::point(3);
    for _ in 0..3 {
        run(&mut history, &mut rope, &mut sel, true);
    }
    assert_eq!(rope.to_string(), "abcghij\nxyz");
    replaced(&mut history, &mut rope, 3, 0, "-", EditKind::Typing);
    sel = Selection::point(4);
    run(&mut history, &mut rope, &mut sel, true);
    assert_eq!(history.undo.len(), 3);
    history.undo(&mut rope).unwrap();
    history.undo(&mut rope).unwrap();
    history.undo(&mut rope).unwrap();
    assert_eq!(rope.to_string(), "abcdefghij\nxyz");
}

/// 字符串与注释中的括号是普通文字，单独的引号字符不算字符串。
#[test]
fn newline_ignores_brackets_in_strings_and_comments() {
    let options = EditOptions {
        line_comment: Some("//"),
        block_comment: Some(("/*", "*/")),
        single_quote_string: false,
        ..OPTIONS
    };
    // `|` 是光标的位置。
    let enter = |line: &str| {
        let at = line.find('|').unwrap();
        let text = line.replacen('|', "", 1);
        run(&text, Selection::point(at), |t, s| {
            Some(newline(t, s, &options))
        })
        .0
    };
    assert_eq!(enter("let s = \"{|}\";"), "let s = \"{\n}\";");
    assert_eq!(enter("foo(\"{|}\")"), "foo(\"{\n}\")");
    assert_eq!(enter("// {|"), "// {\n");
    assert_eq!(enter("/* { */|"), "/* { */\n");
    assert_eq!(enter("foo(a, // {|"), "foo(a, // {\n    ");
    assert_eq!(enter("if x {|}"), "if x {\n    \n}");
    assert_eq!(enter("if c == '\"' {|}"), "if c == '\"' {\n    \n}");
    assert_eq!(
        enter("if c == '\"' {| return \"hi\"; }"),
        "if c == '\"' {\n     return \"hi\"; }"
    );
    assert_eq!(
        enter(r"if (/^\//.test(x)) {|"),
        "if (/^\\//.test(x)) {\n    "
    );
    // JSX/TSX 等带 `tag_indent` 的语言，字符串或注释内的标签不触发额外缩进。
    let mut jsx = options;
    jsx.tag_indent = true;
    let enter_jsx = |line: &str| {
        let at = line.find('|').unwrap();
        let text = line.replacen('|', "", 1);
        run(&text, Selection::point(at), |t, s| {
            Some(newline(t, s, &jsx))
        })
        .0
    };
    assert_eq!(enter_jsx("\"<div>|\""), "\"<div>\n\"");
    assert_eq!(enter_jsx("// <div>|"), "// <div>\n");
    assert_eq!(enter_jsx("<div>|"), "<div>\n    ");
}

#[test]
fn tab_aligns_to_block_indent_at_line_start() {
    let tab = |text: &str, sel: Selection, opts: &EditOptions<'_>| {
        run(text, sel, |t, s| Some(indent(t, s, opts)))
    };
    let code = "function run(ready) {\n    if (ready) {\n\n    }\n}\n";
    let line3 = "function run(ready) {\n    if (ready) {\n".len();

    // 空行行首按一次 Tab 直接对齐到 8 格，再按一次恢复逐级缩进（12 格）。
    let (out, after, _) = tab(code, Selection::point(line3), &OPTIONS);
    assert_eq!(
        out,
        "function run(ready) {\n    if (ready) {\n        \n    }\n}\n"
    );
    assert_eq!(after, Selection::point(line3 + 8));

    let (out2, after2, _) = tab(&out, after, &OPTIONS);
    assert_eq!(
        out2,
        "function run(ready) {\n    if (ready) {\n            \n    }\n}\n"
    );
    assert_eq!(after2, Selection::point(line3 + 12));

    // 已有部分空格（2 格）按一次 Tab 补齐到 8 格。
    let partial = "function run(ready) {\n    if (ready) {\n  \n    }\n}\n";
    let (out, after, _) = tab(partial, Selection::point(line3 + 2), &OPTIONS);
    assert_eq!(
        out,
        "function run(ready) {\n    if (ready) {\n        \n    }\n}\n"
    );
    assert_eq!(after, Selection::point(line3 + 8));

    // 行首缩进不足的代码行一次补齐；已对齐的代码行在 col 0 按 Tab 仍正常加一级。
    let under = "function run(ready) {\n    if (ready) {\n  foo();\n    }\n}\n";
    let (out, after, _) = tab(under, Selection::point(line3), &OPTIONS);
    assert_eq!(
        out,
        "function run(ready) {\n    if (ready) {\n        foo();\n    }\n}\n"
    );
    assert_eq!(after, Selection::point(line3 + 8));

    let (out, _, _) = tab(&out, Selection::point(line3), &OPTIONS);
    assert_eq!(
        out,
        "function run(ready) {\n    if (ready) {\n            foo();\n    }\n}\n"
    );

    // 右括号行对齐到块起始层级（4 格），不缩进到块内部（8 格）。
    let closing = "function run(ready) {\n    if (ready) {\n}\n}\n";
    let (out, after, _) = tab(closing, Selection::point(line3), &OPTIONS);
    assert_eq!(out, "function run(ready) {\n    if (ready) {\n    }\n}\n");
    assert_eq!(after, Selection::point(line3 + 4));

    // 行内按 Tab 保持按制表位补齐。
    let inline = "function run(ready) {\n    if (ready) {\n        foo()\n    }\n}\n";
    let (out, _, _) = tab(inline, Selection::point(line3 + 12), &OPTIONS);
    assert_eq!(
        out,
        "function run(ready) {\n    if (ready) {\n        foo(    )\n    }\n}\n"
    );

    // 制表符缩进模式下直接补齐两级制表符。
    let tab_opts = EditOptions {
        indent_unit: "\t",
        ..OPTIONS
    };
    let tabs = "function run(ready) {\n\tif (ready) {\n\n\t}\n}\n";
    let tab_line3 = "function run(ready) {\n\tif (ready) {\n".len();
    let (out, after, _) = tab(tabs, Selection::point(tab_line3), &tab_opts);
    assert_eq!(out, "function run(ready) {\n\tif (ready) {\n\t\t\n\t}\n}\n");
    assert_eq!(after, Selection::point(tab_line3 + 2));
}
