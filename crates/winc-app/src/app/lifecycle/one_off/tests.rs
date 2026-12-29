//! 临时打开模式的测试：标准输入标签的读取、读完后的编辑和另存为，`--wait` 对 `--diff` 的等待。

use super::*;
use crate::cli::Diff;

/// 测试中标准输入标签的标题：测试以源语言运行，与 [`stdin_title`] 的结果相同。
const STDIN_TITLE: &str = "标准输入";

/// 返回打开了空的标准输入标签、正在接收的应用，以及标签和向它发送内容的通道。
fn reading_app() -> (App, DocumentId, mpsc::Sender<Piece>) {
    let mut app = App::for_test(Editor::default(), Config::default());
    let index = app.editor.show_output(STDIN_TITLE, "");
    let id = app.editor.documents[index].id;
    let (send, receive) = mpsc::channel();
    app.one_off.stdin = Some((id, receive));
    (app, id, send)
}

#[test]
fn saving_stdin_while_reading_turns_the_tab_into_the_file() {
    let dir = std::env::temp_dir().join(format!("winc-stdin-save-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (mut app, id, send) = reading_app();
    send.send(Piece::Text("one\n".to_owned())).unwrap();
    app.poll_stdin();

    // 上级是普通文件，保存失败：仍是只读的输出标签，继续接收。
    let file = dir.join("file");
    std::fs::write(&file, "").unwrap();
    assert!(!app.save_picked(id, file.join("out.txt")));
    assert!(app.reading_stdin(id));
    let doc = app.editor.document(id).unwrap();
    assert_eq!(doc.title.as_deref(), Some(STDIN_TITLE));
    assert!(doc.unwritable_reason().is_some());

    send.send(Piece::Text("two\n".to_owned())).unwrap();
    app.poll_stdin();
    let path = dir.join("out.txt");
    assert!(app.save_picked(id, path.clone()));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "one\ntwo\n");
    let doc = app.editor.document(id).unwrap();
    assert_eq!(doc.name(), "out.txt");
    assert!(doc.unwritable_reason().is_none() && !doc.is_dirty());
    // 保存后不再接收：接收端已丢弃，后台线程下次发送时退出。
    assert!(!app.reading_stdin(id));
    assert!(send.send(Piece::Text("three\n".to_owned())).is_err());

    let _ = std::fs::remove_dir_all(&dir);
}

/// 返回放有 `files`（文件名与内容）的临时目录，目录名含 `name`。
fn folder_with(name: &str, files: &[(&str, &[u8])]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("winc-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for (file, content) in files {
        std::fs::write(dir.join(file), content).unwrap();
    }
    dir
}

/// 返回 `winc --wait` 加上 `diffs` 的参数。
fn wait_for(diffs: Vec<Diff>) -> Args {
    Args {
        wait: true,
        diffs,
        ..Args::default()
    }
}

/// `--wait --diff`：比较结果送达之前关掉其他标签不结束等待；差异标签打开后加入等待，关闭后才
/// 退出。
#[test]
fn wait_lasts_until_the_diff_tab_closes() {
    let files: [(&str, &[u8]); 3] = [("old.txt", b"a\n"), ("new.txt", b"b\n"), ("note.txt", b"")];
    let dir = folder_with("wait-diff", &files);
    let mut app = App::for_test(Editor::default(), Config::default());
    let index = app.editor.open_tab_or_new(&dir.join("note.txt"));
    let note = app.editor.documents[index].id;
    let args = wait_for(vec![Diff {
        left: dir.join("old.txt"),
        right: dir.join("new.txt"),
    }]);
    app.start_one_off(&args);

    app.remove_tabs(&[note]);
    assert!(!app.one_off.waited);

    // 测试中后台任务在当前线程上执行：此处相当于比较结果在标签关闭之后送达。
    app.open_diffs(&args.diffs);
    let doc = app.editor.active().unwrap();
    assert_eq!(doc.title.as_deref(), Some("old.txt ↔ new.txt"));
    let diff = doc.id;
    assert!(!app.one_off.waited);
    app.remove_tabs(&[diff]);
    assert!(app.one_off.waited);
    assert!(!app.link.shared.fails_on_exit());
    let _ = std::fs::remove_dir_all(&dir);
}

/// `--wait --diff` 的文件读不了：说明原因；没有其他标签可等时以失败状态退出，有时继续等待。
#[test]
fn wait_fails_when_no_diff_opens() {
    let files: [(&str, &[u8]); 3] = [
        ("old.txt", b"a\n"),
        ("binary.bin", &[0, 1, 0]),
        ("note.txt", b""),
    ];
    let dir = folder_with("wait-diff-failed", &files);
    let args = wait_for(vec![Diff {
        left: dir.join("old.txt"),
        right: dir.join("binary.bin"),
    }]);

    let mut app = App::for_test(Editor::default(), Config::default());
    app.start_one_off(&args);
    app.open_diffs(&args.diffs);
    assert!(app.editor.documents.is_empty());
    let notice = app.notices.take_text().unwrap_or_default();
    assert!(notice.contains("binary.bin"), "{notice}");
    assert!(app.one_off.waited);
    assert!(app.link.shared.fails_on_exit());

    let mut app = App::for_test(Editor::default(), Config::default());
    app.editor.open_tab_or_new(&dir.join("note.txt"));
    app.start_one_off(&args);
    app.open_diffs(&args.diffs);
    assert_eq!(app.editor.documents.len(), 1);
    assert!(!app.one_off.waited);
    assert!(!app.link.shared.fails_on_exit());
    let _ = std::fs::remove_dir_all(&dir);
}

/// 另一个 `winc --wait` 交来的文件：标签关闭时丢弃答复通道，该进程随之退出。
#[test]
fn a_caller_waits_until_its_tabs_close() {
    let folder = folder_with("caller", &[("COMMIT_EDITMSG", b"")]);
    let path = folder.join("COMMIT_EDITMSG");
    let mut app = App::for_test(Editor::default(), Config::default());
    let (answer, answered) = mpsc::channel();
    app.open_files_for_caller(&[crate::cli::Target::path(path)], Some(answer));
    assert_eq!(answered.try_recv(), Err(mpsc::TryRecvError::Empty));
    app.close_tab(0);
    assert_eq!(answered.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    let _ = std::fs::remove_dir_all(&folder);
}

/// 等待的标签移到其他窗口后继续等待，关闭后才结束。本进程的 `--wait` 不因移走标签而退出，
/// 标签中未保存的内容因此不会丢失。
#[test]
fn waiting_follows_a_tab_to_another_window() {
    let folder = folder_with("wait-move", &[("COMMIT_EDITMSG", b"")]);
    let path = folder.join("COMMIT_EDITMSG");
    let mut winc = crate::winc::Winc::new(None, None);
    let mut add = || winc.add_detached(App::for_test(Editor::default(), Config::default()));
    let (a, b) = (add(), add());
    let move_active = |winc: &mut crate::winc::Winc| {
        let app = winc.app(a);
        app.move_tabs_to_new_window(&[app.editor.active().unwrap().id]);
        match winc.settle_for_test().0.pop() {
            Some(crate::winc::Request::MoveToNewWindow(_, tabs)) => tabs.take(),
            other => panic!("{other:?}"),
        }
    };
    let (answer, answered) = mpsc::channel();
    (winc.app(a)).open_files_for_caller(&[crate::cli::Target::path(path.clone())], Some(answer));
    let tabs = move_active(&mut winc);
    winc.app(b).adopt_documents(tabs);
    assert_eq!(answered.try_recv(), Err(mpsc::TryRecvError::Empty));
    winc.app(b).close_tab(0);
    assert_eq!(answered.try_recv(), Err(mpsc::TryRecvError::Disconnected));

    // 不能新建窗口时标签放回原窗口。
    winc.app(a).editor.open_tab_or_new(&path);
    winc.app(a).start_one_off(&wait_for(Vec::new()));
    let tabs = move_active(&mut winc);
    let app = winc.app(a);
    assert!(!app.one_off.waited && !app.closing_pending());
    app.adopt_documents(tabs);
    app.close_tab(0);
    assert!(app.one_off.waited);
    let _ = std::fs::remove_dir_all(&folder);
}

/// 同一文件同时在页面和文本编辑器中打开时，调用方只等自己打开的标签。
#[test]
fn caller_waits_for_the_requested_file_page() {
    let dir = folder_with("caller-page", &[("tool.py", b"one\ntwo")]);
    let mut target = crate::cli::Target::path(dir.join("tool.py"));
    let mut app = App::for_test(Editor::default(), Config::default());
    app.plugins = Some(Box::default());
    app.code_fake_start("acme.a", "test");
    app.code_fake_file_page("acme.a", "list", &["*.py"]);

    let (answer, answered) = mpsc::channel();
    app.open_files_for_caller(std::slice::from_ref(&target), Some(answer));
    let page = app.editor.active().unwrap().id;
    assert!(app.plugin_page_file(page).is_some());
    target.pos = Some(winc_editor::goto::TargetPos::point(2, Some(3)));
    app.open_files(&[target]);
    app.editor.load(app.editor.active.unwrap());
    app.run_when_loaded();
    let text = app.editor.active().unwrap();
    assert_eq!(text.selection.head, 6);
    let text = text.id;
    assert_eq!(answered.try_recv(), Err(mpsc::TryRecvError::Empty));
    app.close_tab(app.editor.index_of(page).unwrap());
    assert_eq!(answered.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    assert!(app.editor.document(text).is_some());
    let _ = std::fs::remove_dir_all(dir);
}
