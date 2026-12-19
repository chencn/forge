//! 文件树拖放的测试：拖动阈值、拖入目录移动文件、放回原处、悬停展开与边缘滚动，
//! 拖出窗口，以及从窗口外拖入文件。

use super::*;

/// 创建拖放测试用的目录并返回其路径。
///
/// 有 `src`、`lib` 两个目录，`lib` 中有子目录 `deep`（默认收起），以及若干文件。
fn drag_folder(name: &str) -> PathBuf {
    let dir = search_folder(name);
    std::fs::create_dir_all(dir.join("lib/deep")).unwrap();
    std::fs::write(dir.join("lib/deep/x.rs"), "").unwrap();
    std::fs::write(dir.join("notes.md"), "notes\n").unwrap();
    dir
}

/// 按住第 `from` 行（从 0 起），移到第 `to` 行上，不松开鼠标。
fn drag_row(app: &mut App, from: usize, to: usize) {
    let (x, y) = tree_row_center(app, from);
    app.on_mouse_move(x, y);
    app.on_mouse_down(MouseButton::Left);
    let (_, to_y) = tree_row_center(app, to);
    app.on_mouse_move(x + 10.0, to_y);
}

#[test]
fn dragging_a_file_onto_a_folder_moves_it_and_its_tab_follows() {
    let dir = drag_folder("drag-move");
    let mut app = app_with(&dir, false);
    let root = app.editor.workspace.as_ref().unwrap().root.clone();
    app.open_path(&root.join("notes.md"));
    app.run(Command::Insert("edited ".into()));
    paint(&mut app);

    // 拖到 `lib` 上：`lib` 是放置目标，鼠标下的行不显示悬停高亮，鼠标旁跟随显示被拖动的名称。
    let notes = row_of(&app, "notes.md");
    let lib = row_of(&app, "lib");
    drag_row(&mut app, notes, lib);
    // 形成拖动后松开不会打开文件，不算待打开。
    assert!(!app.tree_open_pending());
    let drag = app.tree_dragging().unwrap();
    assert_eq!(drag.target.as_deref(), Some(root.join("lib").as_path()));
    assert_eq!(app.pointer.hover, Hover::None);
    paint(&mut app);

    // 拖到文件上等于放入该文件所在的目录；拖回被拖文件原本所在的目录没有意义，因此没有放置目标。
    let main = row_of(&app, "src");
    app.editor.workspace.as_mut().unwrap().toggle(main);
    paint(&mut app);
    let config = row_of(&app, "config.rs");
    let (_, y) = tree_row_center(&app, config);
    app.on_mouse_move(60.0, y);
    let target = app.tree_dragging().unwrap().target.clone();
    assert_eq!(target.as_deref(), Some(root.join("src").as_path()));
    let cargo = row_of(&app, "Cargo.toml");
    let (_, y) = tree_row_center(&app, cargo);
    app.on_mouse_move(60.0, y);
    assert_eq!(app.tree_dragging().unwrap().target, None);

    // 放在 `lib` 上：文件移入，已打开标签的路径更新为新路径，未保存的修改仍然保留。
    let lib = row_of(&app, "lib");
    let (_, y) = tree_row_center(&app, lib);
    app.on_mouse_move(60.0, y);
    app.on_mouse_up(MouseButton::Left);
    assert!(root.join("lib/notes.md").is_file());
    assert!(!root.join("notes.md").exists());
    let doc = app.editor.active().unwrap();
    assert_eq!(
        doc.path.as_deref(),
        Some(root.join("lib/notes.md").as_path())
    );
    assert!(doc.is_dirty());
    let ws = app.editor.workspace.as_ref().unwrap();
    assert_eq!(ws.selected_entry().unwrap().path, root.join("lib/notes.md"));
    assert!(app.panels.tree.drag.is_none());

    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_folder_cannot_go_into_itself_and_escape_cancels() {
    let dir = drag_folder("drag-refuse");
    let mut app = app_with(&dir, false);
    let root = app.editor.workspace.as_ref().unwrap().root.clone();
    let lib = row_of(&app, "lib");
    app.editor.workspace.as_mut().unwrap().toggle(lib);
    paint(&mut app);

    // 将 `lib` 拖到 `lib` 自己的子目录 `deep` 上：不能放置，不移动任何文件。
    let deep = row_of(&app, "deep");
    drag_row(&mut app, lib, deep);
    assert_eq!(app.tree_dragging().unwrap().target, None);
    app.on_mouse_up(MouseButton::Left);
    assert!(root.join("lib/deep/x.rs").is_file());

    // 拖到 `src` 上再按 Esc（按键处理中调用的就是 `cancel_tree_drag`）：取消拖动，
    // 松开鼠标也不移动。
    let src = row_of(&app, "src");
    drag_row(&mut app, lib, src);
    assert!(app.tree_dragging().unwrap().target.is_some());
    app.cancel_tree_drag();
    assert!(app.tree_dragging().is_none());
    app.on_mouse_up(MouseButton::Left);
    assert!(root.join("lib").is_dir());

    // 不覆盖同名文件：`src` 里已有 `main.rs`，把根目录下的同名文件拖进去会提示错误。
    std::fs::write(root.join("main.rs"), "top\n").unwrap();
    app.editor.workspace.as_mut().unwrap().refresh();
    paint(&mut app);
    let top = row_of(&app, "main.rs");
    let src = row_of(&app, "src");
    drag_row(&mut app, top, src);
    app.on_mouse_up(MouseButton::Left);
    assert_eq!(
        std::fs::read_to_string(root.join("main.rs")).unwrap(),
        "top\n"
    );
    assert!(
        app.notices
            .text()
            .unwrap()
            .starts_with("无法移动「main.rs」")
    );

    std::fs::remove_dir_all(&dir).unwrap();
}
