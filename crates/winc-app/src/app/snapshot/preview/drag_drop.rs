//! Markdown 预览中放下块之后的测试：撤销与重做、选区、只读文档、改变块结构的放置、front matter
//! 与收起的标题，以及拖动中切换标签页、放下后等待解析。

use super::*;
use crate::app::preview::markdown::drag::Element;
use winc_core::Selection;

/// 打开拖动测试文档，并显式打开默认关闭的拖动开关。
fn drag_doc(name: &str, text: &str) -> (App, PathBuf) {
    let (mut app, dir) = live_doc(name, text);
    app.config.markdown_drag = Some(true);
    settle(&mut app);
    (app, dir)
}

/// 把鼠标移到第 `block` 块上，再移到该块的把手上并按下，返回把手的横坐标。
fn grab_block(app: &mut App, block: usize) -> f32 {
    grab(app, Element::Block(block))
}

/// 返回单元把手的中心（窗口坐标）。
fn handle_center(app: &App, element: Element) -> (f32, f32) {
    let rect = (app.preview.markdown)
        .handle_rect(app, element)
        .expect("应显示把手");
    (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0)
}

/// 把鼠标移到单元所在的块上，再移到单元的把手上并按下，返回把手的横坐标。
fn grab(app: &mut App, element: Element) -> f32 {
    let block = element.block();
    let laid = app.preview.markdown.layout.as_ref().unwrap();
    let top = app.preview.markdown.block_top(block).unwrap();
    let height = laid.blocks[block].block.height;
    app.on_mouse_move(laid.left + 30.0, top + height / 2.0);
    paint(app);
    let (x, y) = handle_center(app, element);
    app.on_mouse_move(x, y);
    paint(app);
    app.on_mouse_down(MouseButton::Left);
    x
}

/// 按住第 `block` 块向上拖到第 `target` 块的上沿并松开。
fn drag_block_up(app: &mut App, block: usize, target: usize) {
    let x = grab_block(app, block);
    let top = app.preview.markdown.block_top(target).unwrap();
    app.on_mouse_move(x, top + 1.0);
    app.on_mouse_up(MouseButton::Left);
    settle(app);
}

/// 返回当前文档的全部选区（按位置排序）。
fn selections(app: &App) -> Vec<Selection> {
    app.editor.active().unwrap().selections().0
}

#[test]
fn undo_and_redo_restore_the_text_and_every_cursor() {
    let (mut app, dir) = drag_doc("md-drop-undo", "甲\n\n乙\n\n丙\n");
    // 两个光标：「甲」之后（主光标）与「乙」之后。
    let doc = app.editor.active_mut().unwrap();
    doc.set_selections(vec![Selection::point(1), Selection::point(4)], 0);
    settle(&mut app);
    drag_block_up(&mut app, 2, 0);
    assert_eq!(doc_text(&app), "丙\n\n甲\n\n乙\n");
    let doc = app.editor.active().unwrap();
    assert_eq!(doc.selection, Selection::point(4), "主光标随「甲」移动");
    assert_eq!(selections(&app), [Selection::point(4), Selection::point(7)]);

    app.run(winc_editor::Command::Undo);
    settle(&mut app);
    assert_eq!(doc_text(&app), "甲\n\n乙\n\n丙\n");
    assert_eq!(app.editor.active().unwrap().selection, Selection::point(1));
    assert_eq!(selections(&app), [Selection::point(1), Selection::point(4)]);
    assert!(!app.editor.active().unwrap().is_dirty());

    app.run(winc_editor::Command::Redo);
    settle(&mut app);
    assert_eq!(doc_text(&app), "丙\n\n甲\n\n乙\n");
    assert_eq!(app.editor.active().unwrap().selection, Selection::point(4));
    assert_eq!(selections(&app), [Selection::point(4), Selection::point(7)]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn dropping_on_a_read_only_document_changes_nothing() {
    let (mut app, dir) = drag_doc("md-drop-locked", "甲\n\n乙\n\n丙\n");
    let x = grab_block(&mut app, 2);
    let top = app.preview.markdown.block_top(0).unwrap();
    app.on_mouse_move(x, top + 1.0);
    let revision = app.editor.active().unwrap().revision;
    // 拖动期间文档被设为只读：松手时不改写原文，也不播放放下的过渡。
    app.editor.active_mut().unwrap().set_locked(true);
    assert!(!app.finish_markdown_block_drag());
    assert_eq!(doc_text(&app), "甲\n\n乙\n\n丙\n");
    assert_eq!(app.editor.active().unwrap().revision, revision);
    assert!(app.preview.markdown.drag.drop_card.is_none());
    assert!(app.preview.markdown.drag.release.is_none());
    assert!(!app.preview.markdown.drag.slide.is_some());
    let _ = std::fs::remove_dir_all(&dir);
}
