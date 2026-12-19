//! 经符号链接打开的目录：工作区、标签、现场与最近列表、附加的目录、Git 都按链接下的路径记录，
//! 判断是否为同一个目录时按真实路径。

use super::*;

/// 建一个测试目录和指向它的符号链接 `<name>-link`，返回（真实路径，链接）。
fn linked_folder(name: &str) -> (PathBuf, PathBuf) {
    let real = sample_folder(name);
    let link = real.with_file_name(format!("{name}-link"));
    let _ = std::fs::remove_file(&link);
    std::os::unix::fs::symlink(&real, &link).unwrap();
    (real, link)
}

/// 删除测试目录和指向它的链接。
fn remove(real: &Path, link: &Path) {
    let _ = std::fs::remove_file(link);
    let _ = std::fs::remove_dir_all(real);
}

#[test]
fn a_file_reached_through_either_path_is_one_tab_under_the_link() {
    let (real, link) = linked_folder("links-tabs");
    let mut app = app_with(&link, false);
    let file = link.join("src/main.rs");
    app.open_path(&file);
    let tabs = app.editor.documents.len();
    assert_eq!(
        app.editor.active().unwrap().path.as_deref(),
        Some(file.as_path())
    );

    // 外部给出的真实路径（命令行、拖入）换回链接下的写法，切到已有的标签。
    app.open_path(&real.join("src/main.rs"));
    assert_eq!(app.editor.documents.len(), tabs);
    assert_eq!(
        app.editor.active().unwrap().path.as_deref(),
        Some(file.as_path())
    );
    assert_eq!(
        app.editor.document_path(&real.join("src")),
        link.join("src")
    );
    remove(&real, &link);
}

/// 未保存的内容按链接下的路径备份，下次启动时恢复到链接下的同一个标签。
#[test]
fn unsaved_text_comes_back_under_the_link() {
    let (real, link) = linked_folder("links-backup");
    let backups = super::session::backup_root("links-backup");
    let file = link.join("src/main.rs");
    let mut app = app_with(&link, false);
    app.backup.root = Some(backups.clone());
    app.open_path(&file);
    app.run(Command::Insert("// 还没存\n".into()));
    app.request_quit();
    app.save_session();
    let session = app.state.last_session().cloned().unwrap();
    assert_eq!(session.folder, link);
    drop(app);

    let mut editor = Editor::default();
    assert!(crate::open_session_folder(&mut editor, &session));
    let restored = crate::app::restore_at_launch(&mut editor, Some(&session), Some(&backups));
    let mut app = App::for_test(editor, Config::default());
    app.backup.root = Some(backups.clone());
    app.adopt_restored(restored);
    let docs: Vec<_> = (app.editor.documents.iter())
        .filter(|doc| doc.path.is_some())
        .collect();
    assert_eq!(docs.len(), 1);
    assert_eq!(docs[0].path.as_deref(), Some(file.as_path()));
    assert!(docs[0].is_dirty());
    let text = docs[0].text().rope().unwrap().to_string();
    assert!(text.starts_with("// 还没存"), "{text}");
    let _ = std::fs::remove_dir_all(&backups);
    remove(&real, &link);
}
