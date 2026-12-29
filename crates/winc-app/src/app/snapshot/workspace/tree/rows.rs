//! 文件树各行的测试：合并的目录、过长的名称和悬停时的展开。

use super::*;

#[test]
fn late_file_creation_does_not_submit_a_partial_rename() {
    let (mut app, root, _) = compact_app("late-file-creation");
    app.start_new_entry(false);
    let first = app.panels.name_input.take().unwrap();
    let path = root.join("new.rs");
    winc_backend::fs::create_new(&path, &[]).unwrap();
    app.start_rename(&root.join("src/main"));
    app.panels
        .name_input
        .as_mut()
        .unwrap()
        .field
        .set_text("part");

    app.entry_created(first, "new.rs", Ok((path, None, Default::default())));

    assert!(root.join("src/main").is_dir());
    assert_eq!(app.panels.name_input.as_ref().unwrap().field.text(), "part");
}

#[test]
fn renaming_a_merged_folder_changes_only_that_level() {
    let (mut app, root, row) = compact_app("compact-rename");
    let main = root.join("src/main");

    app.start_rename(&main);
    let entry = app.panels.name_input.as_mut().unwrap();
    assert_eq!(entry.field.text(), "main");
    entry.field.set_text("core");
    app.submit_name_input();
    assert!(root.join("src/core/java/a").is_dir());
    assert_eq!(
        app.editor.workspace.as_ref().unwrap().rows()[row].label(),
        "src/core/java"
    );
}
