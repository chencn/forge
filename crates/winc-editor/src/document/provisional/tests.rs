//! 临时编辑的测试：多光标修改在结束时撤回，撤销与重做记录不变。

use winc_core::Selection;

use crate::{Command, Document, DocumentId};

fn text(doc: &Document) -> String {
    doc.text_range(0, usize::MAX).unwrap()
}

#[test]
fn provisional_multi_cursor_edits_revert_without_history() {
    let mut doc = Document::from_text(DocumentId(1), "foo(foo)\n");
    doc.execute(Command::Insert("x".into()), 10, 4);
    doc.execute(Command::Undo, 10, 4);
    assert!(!doc.is_dirty());
    doc.begin_provisional();
    doc.set_selections(vec![Selection::new(0, 3), Selection::new(4, 7)], 0);
    doc.execute_provisional(Command::Paste("bar_baz".into()), 10, 4, Default::default());
    assert_eq!(text(&doc), "bar_baz(bar_baz)\n");
    assert_eq!(doc.extra_selections().len(), 1);
    let revision = doc.revision;
    doc.end_provisional();
    assert!(doc.revision > revision);
    assert_eq!(text(&doc), "foo(foo)\n");
    assert!(!doc.in_provisional());
    assert!(!doc.is_dirty());
    assert!(doc.extra_selections().is_empty());
    // 开始前撤销的键入仍可重做，之后撤到底。
    doc.execute(Command::Redo, 10, 4);
    assert_eq!(text(&doc), "xfoo(foo)\n");
    doc.execute(Command::Undo, 10, 4);
    doc.execute(Command::Undo, 10, 4);
    assert_eq!(text(&doc), "foo(foo)\n");
}

/// 开始临时编辑，把 `foo(foo)\nbar\n` 中的两处 `foo` 改为 `quux`。
fn renamed() -> Document {
    let mut doc = Document::from_text(DocumentId(1), "foo(foo)\nbar\n");
    doc.begin_provisional();
    doc.set_selections(vec![Selection::new(0, 3), Selection::new(4, 7)], 0);
    doc.execute_provisional(Command::Paste("quux".into()), 10, 4, Default::default());
    assert_eq!(text(&doc), "quux(quux)\nbar\n");
    doc
}

#[test]
fn commands_from_elsewhere_end_the_provisional_edits_without_losing_text() {
    // 单个光标：换算到撤回之后的文本上。
    let mut doc = renamed();
    doc.set_selections(vec![Selection::point(14)], 0);
    doc.execute(Command::Insert("!".into()), 10, 4);
    doc.end_provisional();
    assert_eq!(text(&doc), "foo(foo)\nbar!\n");
    // 多个光标：修改依据的是临时编辑之后的文本，保留两者。
    let mut doc = renamed();
    doc.execute(Command::Insert("x".into()), 10, 4);
    assert!(!doc.in_provisional());
    doc.end_provisional();
    assert_eq!(text(&doc), "quuxx(quuxx)\nbar\n");
    doc.execute(Command::Undo, 10, 4);
    doc.execute(Command::Undo, 10, 4);
    assert_eq!(text(&doc), "foo(foo)\nbar\n");
}
