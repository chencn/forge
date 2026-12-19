//! 用户为文件选择的语言和编码：为扩展名记下的语言，以及热退出、重新启动后的恢复。

use super::session::backup_root;
use super::*;

/// 回归：没有未保存修改的文件「通过编码重新打开」选的编码，重新启动后回到自动识别的编码；
/// 有备份的文件恢复后不再记着该编码，之后从磁盘重读时按自动识别的编码解码。
#[test]
fn reopened_encodings_return_after_a_restart() {
    use winc_editor::encoding::CHOICES;
    let dir = search_folder("session-encoding");
    let root = backup_root("session-encoding");
    let choice = CHOICES.iter().position(|(_, name)| name.contains("GBK"));
    let (choice, gbk) = (choice.unwrap(), CHOICES[choice.unwrap()].0);
    let files = [dir.join("a.txt"), dir.join("b.txt"), dir.join("c.txt")];
    for file in &files {
        std::fs::write(file, gbk.encode("简体中文").unwrap()).unwrap();
    }
    let mut app = app_with(&dir.join("src/main.rs"), false);
    app.backup.root = Some(root.clone());
    for file in &files {
        app.open_path(file);
        let id = app.editor.active().unwrap().id;
        assert_ne!(app.editor.active().unwrap().encoding, gbk);
        app.run_status_command(MenuCommand::ReopenEncoding(choice), id);
        assert_eq!(app.editor.active().unwrap().encoding, gbk);
    }
    // 第三个文件有未保存的修改，内容取自备份。
    app.run(Command::Insert("x".into()));
    app.activate_tab(0);
    app.request_quit();
    assert!(app.closing.prompt.is_none() && app.closing.quit_requested);
    app.save_session();
    let session = app.state.last_session().cloned().unwrap();
    let expected = files.clone().map(|file| (file, "GBK".to_owned()));
    assert_eq!(session.encodings, expected);

    // 下次启动：前两个文件尚未读取，读取时按 GBK 解码；没有读取的标签再次退出时仍记着编码。
    drop(app);
    let mut editor = Editor::default();
    assert!(crate::open_session_folder(&mut editor, &session));
    let restored = crate::app::restore_at_launch(&mut editor, Some(&session), Some(&root));
    let mut next = App::for_test(editor, Config::default());
    next.backup.root = Some(root.clone());
    next.adopt_restored(restored);
    let pending: Vec<_> = (next.editor.documents.iter())
        .map(winc_editor::Document::is_pending)
        .collect();
    assert_eq!(pending, [false, true, true, false]);
    next.activate_tab(2);
    next.poll_loads();
    next.save_session();
    let again = next.state.last_session().unwrap();
    assert_eq!(again.encodings, expected);
    assert!(next.editor.load(1));
    let docs = &next.editor.documents[1..];
    for (doc, text) in docs.iter().zip(["简体中文", "简体中文", "x简体中文"]) {
        assert_eq!((doc.encoding, doc.chosen_encoding()), (gbk, Some(gbk)));
        assert_eq!(doc.text().rope().unwrap().to_string(), text);
    }

    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&root);
}
