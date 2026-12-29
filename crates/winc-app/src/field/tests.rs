//! `field` 的测试：光标按字素、词、行移动，选区的收起与删除，输入过滤与首行提取，连续键入合并
//! 撤销，输入历史的翻阅与恢复草稿，过时位置落到字符边界，以及绘制几何到字节偏移的映射。

use super::*;

#[test]
fn line_deletion_uses_current_utf8_boundaries_before_repaint() {
    let mut field = TextField::multiline();
    field.set_text("a\nxyz");
    field.view.stops = vec![(0, 0.0), (2, 0.0), (3, 1.0)];
    field.view.rows = vec![0, 1, 1];
    field.set_text("中");
    field.set_caret(3, false);
    assert!(field.delete(Unit::Line, false));
    assert_eq!(field.text(), "");
    assert!(field.undo());
    assert_eq!(field.text(), "中");
}

fn field(text: &str) -> TextField {
    let mut field = TextField::default();
    field.insert(text);
    field
}

#[test]
fn typing_merges_into_one_undo_step() {
    let mut f = TextField::default();

    for c in ["f", "o", "o"] {
        f.insert(c);
    }

    f.move_caret(Unit::Char, false, false);
    f.insert("x");
    assert_eq!(f.text(), "foxo");

    assert!(f.undo());
    assert_eq!(f.text(), "foo");
    assert!(f.undo());
    assert_eq!(f.text(), "");
    assert!(!f.undo());

    assert!(f.redo());
    assert!(f.redo());
    assert_eq!((f.text(), f.caret()), ("foxo", 3));
    assert!(!f.redo());
}

#[test]
fn history_recalls_entries_and_restores_the_draft() {
    let mut f = TextField::default();
    f.insert("foo");
    f.remember();
    f.set_text("bar");
    f.remember();
    // 正在输入、还没记下的文字，往回翻时先记下，往后翻还能回来。
    f.set_text("baz");

    assert!(f.recall(true));
    assert_eq!((f.text(), f.caret(), f.selected_text()), ("bar", 3, ""));
    assert!(f.recall(true));
    assert_eq!(f.text(), "foo");
    assert!(!f.recall(true));

    assert!(f.recall(false));
    assert!(f.recall(false));
    assert_eq!(f.text(), "baz");
    // 翻过最新的一条就清空，再往回翻又回到最新的一条。
    assert!(f.recall(false));
    assert_eq!(f.text(), "");
    assert!(!f.recall(false));
    assert!(f.recall(true));
    assert_eq!(f.text(), "baz");

    // 翻历史可以撤销；重复记下的条目挪到最新。
    assert!(f.undo());
    assert_eq!(f.text(), "");
    f.set_text("foo");
    f.remember();
    assert!(f.recall(true));
    assert_eq!(f.text(), "baz");
}

#[test]
fn stale_positions_land_on_a_character_boundary() {
    // 上一帧记录的是「ab」的字素边界，之后文字换成了「中文」：位置 1、2 落在「中」的中间。
    let mut f = field("中文");
    f.set_caret(1, false);
    assert_eq!(f.caret(), 0);
    f.set_caret(5, true);
    assert_eq!((f.caret(), f.selected_text()), (3, "中"));
    f.set_caret(100, false);
    assert_eq!(f.caret(), "中文".len());
    // 在该位置插入文字不会切在字符中间。
    f.set_caret(4, false);
    assert!(f.insert("x"));
    assert_eq!(f.text(), "中x文");
}

#[test]
fn multiline_set_text_normalizes_crlf_and_cr() {
    let mut f = TextField::multiline();
    f.set_text("feat: title\r\n\r\nbody line\rnext");
    assert_eq!(f.text(), "feat: title\n\nbody line\nnext");
    assert!(!f.text().contains('\r'));

    // 再次写入等价的 CRLF 文本不重复记录撤销步骤。
    f.set_text("feat: title\r\n\r\nbody line\r\nnext");
    assert!(f.undo());
    assert_eq!(f.text(), "");
}
