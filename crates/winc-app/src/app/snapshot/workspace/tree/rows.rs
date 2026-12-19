//! 文件树各行的测试：合并的目录、过长的名称和悬停时的展开。

use super::*;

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
