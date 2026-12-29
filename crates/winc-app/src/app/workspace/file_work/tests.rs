use super::*;
use winc_backend::fs;

#[test]
fn save_all_does_not_recreate_a_file_awaiting_its_rename_result() {
    let dir = std::env::temp_dir().join(winc_editor::backup::untitled_name());
    fs::create_dir(&dir).unwrap();
    let path = dir.join("old.txt");
    fs::write(&path, "disk").unwrap();
    let mut editor = winc_editor::Editor::default();
    let index = editor.open(&path);
    let doc = &mut editor.documents[index];
    doc.restore_draft("edited", doc.selection, false).unwrap();
    let mut app = App::for_test(editor, winc_config::Config::default());
    fs::rename(&path, dir.join("new.txt")).unwrap();
    app.disk
        .file_work
        .pending
        .insert(0, (None, Box::new(|_, _| {})));
    app.save_all();
    assert!(!fs::exists(&path));
    assert!(app.editor.documents[index].is_dirty());
    fs::remove_all(dir).unwrap();
}
