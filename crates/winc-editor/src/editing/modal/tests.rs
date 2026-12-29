//! 模态编辑层所需接口的测试：按位置给出的修改与撤销分组、新开的行、行注释、折叠与显示行。

use winc_core::{Change, Lines, Selection};

use crate::{Command, Document, DocumentId};

fn doc(text: &str) -> Document {
    Document::from_text(DocumentId(1), text)
}

fn text(doc: &Document) -> String {
    doc.text_range(0, doc.text().end_pos()).unwrap()
}

fn insertion(start: usize, inserted: &str) -> Change {
    Change {
        start,
        removed: String::new(),
        inserted: inserted.to_owned(),
    }
}

#[test]
fn changes_apply_with_the_given_carets_and_group_into_one_unit() {
    let mut d = doc("one two\n");
    d.selection = Selection::point(4);
    d.begin_undo_group();
    let removal = Change {
        start: 4,
        removed: "two".to_owned(),
        inserted: String::new(),
    };
    assert!(d.apply_changes(vec![removal], 4, 4));
    // 分组期间经编辑命令输入的文字属于同一个撤销单元。
    d.execute(Command::Insert("x".into()), 10, 4);
    d.execute(Command::Newline, 10, 4);
    d.end_undo_group();
    assert_eq!(text(&d), "one x\n\n");

    d.execute(Command::Undo, 10, 4);
    assert_eq!(
        (text(&d).as_str(), d.selection),
        ("one two\n", Selection::point(4))
    );
    // 重做之前可以取得该单元执行之前光标所在的位置。
    assert_eq!(d.redo_origin(), Some(4));
    d.execute(Command::Redo, 10, 4);
    assert_eq!((text(&d).as_str(), d.redo_origin()), ("one x\n\n", None));

    // 修改之后的光标与撤销之后的光标各按给定的位置。
    assert!(d.apply_changes(vec![insertion(0, "ab")], 3, 1));
    assert_eq!(d.selection, Selection::point(1));
    d.execute(Command::Undo, 10, 4);
    assert_eq!(d.selection, Selection::point(3));
}

#[test]
fn read_only_documents_and_oversized_ranges_are_refused() {
    let mut d = doc("abc\n");
    assert!(d.fits_edit(0, 3));
    d.readonly = true;
    assert!(!d.apply_changes(vec![insertion(0, "x")], 0, 1));
    assert!(!d.toggle_comment_lines(0, 0, 4));
    d.open_line_at(3, 4);
    assert_eq!(text(&d), "abc\n");
}

#[test]
fn marks_keep_position_only_when_line_breaks_stay_in_place() {
    let replace = |d: &mut Document, removed: &str, inserted: &str| {
        assert!(d.apply_changes(
            vec![Change {
                start: 0,
                removed: removed.to_owned(),
                inserted: inserted.to_owned(),
            }],
            0,
            0,
        ));
    };
    for (initial, replaced) in [
        ("AB\nCD", "ab\ncd"),
        ("AB\r\nCD", "ab\r\ncd"),
        ("AB\rCD", "ab\rcd"),
        ("中文\n甲乙", "甲乙\n中文"),
    ] {
        let last = initial.chars().count() - 1;
        let mut d = doc(initial);
        d.set_modal_mark('a', 1);
        d.set_modal_mark('b', last);
        replace(&mut d, initial, replaced);
        assert_eq!(d.modal_mark('a'), Some(1), "{initial:?}");
        assert_eq!(d.modal_mark('b'), Some(last), "{initial:?}");
    }
    for (initial, replaced, pos) in [("aaaa\nb", "a\nbbbb", 1), ("aa\r\nbb", "a\r\nbbb", 2)] {
        let mut d = doc(initial);
        d.set_modal_mark('a', pos);
        replace(&mut d, initial, replaced);
        assert_eq!(d.modal_mark('a'), None, "{initial:?} -> {replaced:?}");
    }
}
