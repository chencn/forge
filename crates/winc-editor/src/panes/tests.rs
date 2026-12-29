//! `panes` 的测试：拆分、切换和合并窗格，各窗格的标签与视图状态，以及视图状态随修改移动。

use super::*;
use crate::{Command, Document, Editor};
use winc_core::Selection;

/// 前台窗格开着三个未命名文档，内容各是十行。
fn editor() -> Editor {
    let mut editor = Editor::default();
    for _ in 0..3 {
        let index = editor.new_untitled();
        let text = (0..10).map(|i| format!("line {i}\n")).collect::<String>();
        editor.documents[index].execute(Command::Insert(text), 10, 4);
    }
    editor
}

fn ids(editor: &Editor) -> Vec<u64> {
    editor.tabs().iter().map(|d| d.id.0).collect()
}

fn caret(doc: &Document) -> usize {
    doc.selection.head
}

#[test]
fn views_kept_by_other_panes_move_with_edits() {
    let mut editor = editor();
    editor.active = Some(0);
    let first = editor.panes.focused;
    editor.documents[0].selection = Selection::point(42);
    editor.documents[0].scroll_line = 5.0;
    editor.split(Axis::Column);

    // 在新窗格里于开头插入两行：留在原窗格里的光标和滚动位置跟着往下移。
    let doc = &mut editor.documents[0];
    doc.selection = Selection::point(0);
    doc.execute(Command::Insert("a\nb\n".into()), 10, 4);
    editor.focus_pane(first);
    let doc = editor.active().unwrap();
    assert_eq!(caret(doc), 46);
    assert_eq!(doc.scroll_line, 7.0);
}

#[test]
fn typing_after_reload_does_not_replace_the_other_panes_old_selection() {
    use winc_backend::fs;
    let dir = crate::test_util::scratch("split-reload");
    let path = dir.join("split.txt");
    fs::write(&path, "a\nold\n").unwrap();
    let mut editor = Editor::default();
    editor.open(&path);
    let first = editor.panes.focused;
    let doc = editor.active_mut().unwrap();
    doc.selection = Selection::new(2, 5);
    doc.ensure_wrap(Some(8), 4);
    editor.split(Axis::Row).unwrap();

    fs::write(&path, "much longer first line\nnew\n").unwrap();
    let doc = editor.active_mut().unwrap();
    assert_eq!(doc.sync_with_disk().unwrap(), crate::DiskChange::Reloaded);
    editor.focus_pane(first);
    let doc = editor.active_mut().unwrap();
    doc.ensure_wrap(Some(8), 4);
    assert!(doc.folds().rows_of(0) > 1);
    doc.execute(Command::Insert("!".into()), 10, 4);
    assert_eq!(
        doc.text_range(0, usize::MAX).unwrap(),
        "much longer first line\nnew!\n"
    );
    fs::remove_all(dir).unwrap();
}

#[test]
fn tabs_open_in_the_focused_pane_and_closing_keeps_documents_shown_elsewhere() {
    let mut editor = editor();
    editor.active = Some(0);
    let first = editor.panes.focused;
    let second = editor.split(Axis::Row).unwrap();

    // 新建的文档只进前台窗格。
    editor.new_untitled();
    assert_eq!(ids(&editor), [1, 4]);
    editor.focus_pane(first);
    assert_eq!(ids(&editor), [1, 2, 3]);

    // 关掉另一个窗格里也开着的文档：只去掉这里的标签，文档还在。
    assert!(editor.close(0).is_none());
    assert_eq!(ids(&editor), [2, 3]);
    assert!(editor.document(crate::DocumentId(1)).is_some());
    // 只在这里开着的文档真正关掉。
    assert!(editor.close(0).is_some());

    // 打开只在另一个窗格里的文档：成为这里的一个标签。
    let index = editor.index_of(crate::DocumentId(4)).unwrap();
    assert_eq!(editor.bring(index), 1);
    assert_eq!(ids(&editor), [3, 4]);
    assert_eq!(
        editor.pane_tabs(second).0,
        [crate::DocumentId(1), crate::DocumentId(4)]
    );
}

#[test]
fn shared_pins_stay_first_without_changing_the_active_document() {
    let mut editor = editor();
    let first = editor.panes.focused;
    let second = editor.split(Axis::Row).unwrap();
    editor.pin_tab(0, true);
    editor.new_untitled();
    editor.focus_pane(first);
    assert_eq!(ids(&editor), [3, 1, 2]);
    editor.pin_tab(2, true);
    editor.focus_pane(second);
    editor.unsplit();
    assert_eq!(ids(&editor), [3, 2, 4, 1]);
    assert_eq!(editor.active().unwrap().id.0, 4);
    editor.pin_tabs(&[0, 3], true);
    assert_eq!(ids(&editor), [3, 2, 1, 4]);
    editor.pin_tabs(&[0, 2], false);
    assert_eq!(ids(&editor), [2, 3, 1, 4]);
    assert_eq!(editor.active().unwrap().id.0, 4);
}

#[test]
fn pinned_plugin_pages_keep_their_indices_across_panes() {
    let mut editor = editor();
    let page = editor.open_page("Preview");
    let id = editor.documents[page].id;
    editor.pin_tab(page, true);
    assert_eq!(editor.page_index(id), Some(0));

    editor.active = Some(1);
    editor.split(Axis::Row).unwrap();
    let other = editor.open_page("Details");
    let details = editor.documents[other].id;
    editor.unsplit();
    assert_eq!(editor.page_index(id), Some(0));
    assert_eq!(editor.page_index(details), Some(2));
    assert_eq!(editor.active().unwrap().id, details);
}

#[test]
fn closing_a_link_tab_only_returns_to_a_surviving_opener_in_its_pane() {
    let mut editor = editor();
    let source = editor.documents[0].id;
    let target = editor.active().unwrap().id;
    editor.set_tab_opener(source);
    let first = editor.panes.focused;
    let second = editor.split(Axis::Row).unwrap();
    editor.adopt_tab(source, first);

    // 来源从原窗格移走后又移回（文档仍是同一个），不能恢复已经断开的关系。
    editor.focus_pane(first);
    editor.close(0);
    assert_eq!(editor.active().unwrap().id, target);
    editor.adopt_tab(source, second);
    editor.move_document(2, 0);
    editor.close(editor.active.unwrap());
    assert_eq!(editor.active().unwrap().id, crate::DocumentId(2));
}

#[test]
fn restoring_drops_closed_documents_and_empty_panes() {
    let mut editor = editor();
    let tree = Node::Split {
        axis: Axis::Row,
        share: 0.3,
        first: Box::new(Node::Pane(PaneId(4))),
        second: Box::new(Node::Split {
            axis: Axis::Column,
            share: 0.5,
            first: Box::new(Node::Pane(PaneId(5))),
            second: Box::new(Node::Pane(PaneId(6))),
        }),
    };
    let tabs = |id, tabs: &[u64], active| PaneTabs {
        id: PaneId(id),
        tabs: tabs.iter().map(|&t| crate::DocumentId(t)).collect(),
        active: Some(crate::DocumentId(active)),
    };
    let panes = vec![tabs(4, &[1, 2], 2), tabs(5, &[9], 9), tabs(6, &[3], 3)];
    editor.restore_panes(tree, panes);
    assert_eq!(editor.panes.focused, PaneId(4));
    assert_eq!(ids(&editor), [1, 2]);
    assert_eq!(editor.active().unwrap().id.0, 2);
    assert_eq!(editor.panes.tree.panes(), [PaneId(4), PaneId(6)]);
    assert_eq!(editor.panes.allocate(), PaneId(7));
}

#[test]
fn a_tab_from_another_pane_splits_off_before_the_focused_one_with_its_view() {
    let mut editor = editor();
    editor.active = Some(0);
    let first = editor.panes.focused;
    editor.documents[0].selection = Selection::point(24);
    let second = editor.split(Axis::Row).unwrap();
    editor.documents[0].selection = Selection::point(7);

    // 在右边的窗格上方拆出一个窗格，打开左边窗格里的第一个文档，光标取左边的。
    let doc = crate::DocumentId(1);
    let third = editor.split_with(Axis::Column, true, doc, first).unwrap();
    assert_eq!(editor.panes.focused, third);
    assert_eq!(ids(&editor), [1]);
    assert_eq!(caret(editor.active().unwrap()), 24);
    let tree = Node::Split {
        axis: Axis::Row,
        share: 0.5,
        first: Box::new(Node::Pane(first)),
        second: Box::new(Node::Split {
            axis: Axis::Column,
            share: 0.5,
            first: Box::new(Node::Pane(third)),
            second: Box::new(Node::Pane(second)),
        }),
    };
    assert_eq!(editor.panes.tree, tree);

    // 把左边窗格里的第二个文档也收进来，光标和滚动位置从左边来。
    assert_eq!(editor.adopt_tab(crate::DocumentId(2), first), Some(1));
    assert_eq!(ids(&editor), [1, 2]);
}

/// 回归 #1727：十六进制文档的文本只有几行，窗格切换时滚动位置不能按文本行数限制。
#[test]
fn hex_scroll_survives_switching_between_split_panes() {
    let dir = crate::test_util::scratch("hex-split-scroll");
    let path = dir.join("data.bin");
    std::fs::write(&path, vec![0u8; 16 * 100]).unwrap();
    let mut editor = editor();
    editor.active = Some(0);
    let first = editor.panes.focused;
    editor.documents[0].hex = Some(Box::new(crate::hex::HexView::open(&path)));
    editor.documents[0].scroll_line = 50.0;
    let second = editor.split(Axis::Row).unwrap();

    editor.focus_pane(first);
    assert_eq!(editor.active().unwrap().scroll_line, 50.0);
    editor.focus_pane(second);
    assert_eq!(editor.active().unwrap().scroll_line, 50.0);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// 自动换行开启后，显示行数可能远超文件行数；拆分多个窗格并在窗格间切换时，
/// 滚动位置应按恢复后的显示行数限制，而不能被截断到文件行数。
#[test]
fn wrapped_scroll_survives_switching_between_split_panes() {
    use winc_core::Lines;
    let mut editor = Editor::default();
    let long = "a".repeat(200);
    editor.open_untitled_with("wrap.sql", &format!("{long}\n{long}\n{long}\n"));
    let first = editor.panes.focused;
    let doc = editor.active_mut().unwrap();
    assert!(doc.ensure_wrap(Some(20), 4));
    assert!(doc.row_count() > doc.text().line_count() + 20);
    doc.scroll_line = 20.0;

    editor.split(Axis::Row).unwrap();
    editor.focus_pane(first);
    assert_eq!(editor.active().unwrap().scroll_line, 20.0);
}
