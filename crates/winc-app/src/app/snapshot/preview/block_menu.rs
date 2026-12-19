//! Markdown 预览中块把手菜单的集成测试：转换与撤销、上移与下移，以及菜单命令作用的块。

use super::*;
use crate::app::input::context_menu::{BlockOp, MenuCommand};
use crate::app::preview::markdown::drag::Element;

/// 打开块操作测试文档，并显式打开默认关闭的把手开关。
fn block_doc(name: &str, text: &str) -> (App, PathBuf) {
    let (mut app, dir) = live_doc(name, text);
    app.config.markdown_drag = Some(true);
    settle(&mut app);
    (app, dir)
}

/// 返回单元把手中心（窗口坐标）。
fn handle_center(app: &App, element: Element) -> (f32, f32) {
    let rect = app
        .preview
        .markdown
        .handle_rect(app, element)
        .expect("应显示把手");
    (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0)
}

/// 在把手上单击，弹出窗口内块把手菜单，返回菜单中的全部命令。
fn open_block_menu(app: &mut App, element: Element) -> Vec<(MenuCommand, bool)> {
    let (x, y) = handle_center(app, element);
    app.on_mouse_move(x, y);
    paint(app);
    app.on_mouse_down(MouseButton::Left);
    paint(app);
    app.on_mouse_up(MouseButton::Left);
    settle(app);
    menu_commands(app)
}

/// 菜单打开期间文档被修改过：块序号可能已经指向别的块，菜单里的命令不再执行。
#[test]
fn a_menu_command_is_ignored_after_the_document_changed() {
    let (mut app, dir) = block_doc("md-block-menu-stale", "甲\n\n乙\n");
    let commands = open_block_menu(&mut app, Element::Block(1));
    let delete = commands
        .iter()
        .find(|(command, _)| *command == MenuCommand::MarkdownBlock(BlockOp::Delete))
        .expect("菜单里应有「删除」");
    app.run(winc_editor::Command::Insert("丙\n\n".to_owned()));
    settle(&mut app);
    let before = doc_text(&app);
    assert_eq!(before, "丙\n\n甲\n\n乙\n");
    app.run_menu_command(delete.0);
    settle(&mut app);
    assert_eq!(doc_text(&app), before, "文档变了之后菜单里的命令不应再执行");
    let _ = std::fs::remove_dir_all(&dir);
}
