//! 就地重命名的应用测试：各处出现同步编辑，确认、取消与撤销记录，状态栏提示。

use winc_core::Selection;
use winc_editor::Command;
use winit::keyboard::{Key, NamedKey};

use super::interactive::{count, ready, text};
use super::*;

/// 在第三、四行写入两处对 `main` 的引用，光标回到第一行的名称之后。
fn add_references(app: &mut App) {
    app.jump_to(2, 0, 0);
    app.run(Command::Insert(
        "    main();\n    let entry = main;\n".into(),
    ));
    app.jump_to(0, 7, 0);
}

/// 通过实际命令开始重命名，等到服务器给出各处出现后进入编辑。
fn open_rename(app: &mut App) {
    app.show_lsp_rename();
    wait_for(app, App::lsp_renaming);
}

/// 在编辑区按下 `key`，返回重命名是否处理了该键。
fn press(app: &mut App, key: NamedKey) -> bool {
    app.lsp_rename_key(&Key::Named(key))
}

/// 返回当前文档的撤销版本号与是否有可重做的修改。
fn history(app: &App) -> (u64, bool) {
    let doc = app.editor.active().unwrap();
    (doc.history.version(), doc.history.redo_origin().is_some())
}

/// 确认 `Esc` 恢复原文和开始前的选区，不发出请求，也不留下撤销记录。
#[test]
fn lsp_rename_escape_restores_without_history() {
    let (mut app, dir, trace) = ready("lsp-rename-cancel");
    add_references(&mut app);
    let original = text(&app);
    // 开始前有两个光标：取消后全部恢复。
    let doc = app.editor.active_mut().unwrap();
    doc.set_selections(vec![Selection::point(1), Selection::point(7)], 1);
    let before = (history(&app), app.editor.active().unwrap().selections());
    open_rename(&mut app);
    app.run(Command::Insert("x".into()));
    app.run(Command::Insert("y".into()));
    assert!(press(&mut app, NamedKey::Escape));
    assert!(!app.lsp_renaming());
    assert_eq!(text(&app), original);
    let after = (history(&app), app.editor.active().unwrap().selections());
    assert_eq!(after, before);
    // 撤销的是重命名之前写入的引用。
    app.run(Command::Undo);
    assert_eq!(text(&app), "fn main() {\n    println!(\"hello\");\n}\n");
    assert_eq!(count(&trace, "textDocument/rename"), 0);
    finish_server_fixture(app, dir);
}

/// 确认重命名期间从磁盘重新读取的内容得到保留，重命名随之结束。
#[test]
fn lsp_rename_keeps_content_reloaded_from_disk() {
    let (mut app, dir, _) = ready("lsp-rename-reload");
    open_rename(&mut app);
    let disk = "fn main() {\n    reloaded();\n}\n";
    std::thread::sleep(Duration::from_millis(20));
    std::fs::write(dir.join("short.rs"), disk).unwrap();
    app.check_disk();
    wait_for(&mut app, |app| text(app) == disk);
    app.check_lsp_rename();
    assert!(!app.lsp_renaming());
    app.cancel_lsp_rename();
    assert_eq!(text(&app), disk);
    finish_server_fixture(app, dir);
}
