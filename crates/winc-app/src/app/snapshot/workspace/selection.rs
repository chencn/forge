//! 文件树多选的测试：⌘ 单击、⇧ 单击、⇧↑↓ 选中多项，对选中的各项删除、复制、复制路径、
//! 拖动移动（按着 ⌥ 时复制），剪切后粘贴移动，一起打开，比较两个文件。

use winit::keyboard::ModifiersState;

use super::*;

/// 返回文件树里选中的各项的名字，按显示顺序。
fn selected_names(app: &App) -> Vec<String> {
    app.editor
        .workspace
        .as_ref()
        .unwrap()
        .selection()
        .iter()
        .map(|p| winc_editor::display_name(p).into_owned())
        .collect()
}

/// 按着 `modifiers` 单击文件树第 `index` 行。
fn click_row_with(app: &mut App, index: usize, modifiers: ModifiersState) {
    app.pointer.modifiers = modifiers;
    let at = tree_row_center(app, index);
    click(app, at);
    app.pointer.modifiers = ModifiersState::empty();
}

#[test]
fn copy_as_prompt_respects_ignore_rules_only_when_expanding_folders() {
    let dir = sample_folder("tree-copy-prompt-ignore");
    let selected = dir.join("src");
    std::fs::create_dir_all(dir.join(".git")).unwrap();
    std::fs::write(dir.join(".gitignore"), "target/\n*.o\n/src/vendor/\n").unwrap();
    std::fs::create_dir_all(selected.join("vendor/.git")).unwrap();
    std::fs::write(selected.join("vendor/.gitignore"), "private.rs\n").unwrap();
    std::fs::write(selected.join("vendor/lib.rs"), "nested repository").unwrap();
    std::fs::write(
        selected.join("vendor/private.rs"),
        "ignored by nested repository",
    )
    .unwrap();
    std::fs::create_dir_all(selected.join("target")).unwrap();
    let compiled = selected.join("target/compiled.rs");
    std::fs::write(&compiled, "generated").unwrap();
    std::fs::write(selected.join("cache.o"), "generated").unwrap();

    let mut app = app_with(&dir, false);
    paint(&mut app);
    let folder_at = tree_row_center(&app, row_of(&app, "src"));
    right_click(&mut app, folder_at);
    assert!(menu_commands(&app).contains(&(MenuCommand::CopyAsPrompt, true)));
    app.run_menu_command(MenuCommand::CopyAsPrompt);
    let copied = app.clipboard.copied.as_deref().unwrap();
    assert!(copied.contains("File: src/main.rs\n"));
    assert!(!copied.contains("generated"));
    assert!(copied.contains("File: src/vendor/lib.rs\n"));
    assert!(!copied.contains("vendor/private.rs"));

    app.copy_as_prompt(vec![selected, compiled.clone(), compiled]);
    let copied = app.clipboard.copied.as_deref().unwrap();
    assert!(copied.contains("File: src/main.rs\n"));
    assert_eq!(copied.matches("File: src/target/compiled.rs\n").count(), 1);
    assert!(!copied.contains("cache.o"));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn delete_key_trashes_the_selection_and_a_selected_folder_covers_its_children() {
    let dir = sample_folder("tree-multi-delete-key");
    let mut app = app_with(&dir, false);
    app.trash = delete_for_test;
    paint(&mut app);
    let root = app.editor.workspace.as_ref().unwrap().root.clone();

    // 展开 `src`，连同其中的 `main.rs` 一起选中：只删除 `src` 一次，不会再删除已不存在的
    // `main.rs`。
    let src = row_of(&app, "src");
    click_row_with(&mut app, src, ModifiersState::empty());
    let main = row_of(&app, "main.rs");
    click_row_with(&mut app, main, ModifiersState::SHIFT);
    let a = row_of(&app, "a.txt");
    click_row_with(&mut app, a, command_modifiers());
    assert_eq!(selected_names(&app), ["src", "main.rs", "a.txt"]);
    assert_eq!(app.tree_targets(), [root.join("src"), root.join("a.txt")]);

    app.run_action(crate::keymap::Action::DeleteFile);
    assert!(!root.join("src").exists());
    assert!(!root.join("a.txt").exists());
    let moved = format!("已将 2 项移到{}", crate::app::snapshot::trash_name());
    assert_eq!(app.status.message.as_deref(), Some(moved.as_str()));

    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn cut_and_paste_in_the_tree_moves_the_selection_once() {
    let dir = sample_folder("tree-multi-cut");
    std::fs::create_dir_all(dir.join("lib")).unwrap();
    let mut app = app_with(&dir, false);
    paint(&mut app);
    let root = app.editor.workspace.as_ref().unwrap().root.clone();

    let a = row_of(&app, "a.txt");
    let short = row_of(&app, "short.rs");
    click_row_with(&mut app, a, ModifiersState::empty());
    click_row_with(&mut app, short, command_modifiers());
    app.focus = Focus::Tree;
    app.run_action(crate::keymap::Action::Cut);
    assert_eq!(
        *app.link.shared.cut_files.borrow(),
        [root.join("a.txt"), root.join("short.rs")]
    );
    assert_eq!(
        app.clipboard.copied_files,
        *app.link.shared.cut_files.borrow()
    );
    assert_eq!(app.status.message.as_deref(), Some("已剪切 2 项"));

    // 粘贴到 lib：两项移过去，剪切的记录清掉，移过去的两项选中。
    let lib = row_of(&app, "lib");
    click_row_with(&mut app, lib, ModifiersState::empty());
    app.focus = Focus::Tree;
    app.run_action(crate::keymap::Action::Paste);
    assert!(root.join("lib/a.txt").is_file());
    assert!(root.join("lib/short.rs").is_file());
    assert!(!root.join("a.txt").exists() && !root.join("short.rs").exists());
    assert!(app.link.shared.cut_files.borrow().is_empty());
    assert_eq!(selected_names(&app), ["a.txt", "short.rs"]);

    // 先前剪切过的文件不参与这次复制：按普通复制处理。
    let docker = row_of(&app, "Dockerfile");
    click_row_with(&mut app, docker, ModifiersState::empty());
    app.focus = Focus::Tree;
    app.run_action(crate::keymap::Action::Cut);
    app.run_action(crate::keymap::Action::Copy);
    assert!(app.link.shared.cut_files.borrow().is_empty());

    std::fs::remove_dir_all(&dir).unwrap();
}
