//! 进程消息的投递、顺序与退出。

use super::*;

const ID: &str = "acme.a";

fn running() -> App {
    let mut app = App::for_test(Editor::default(), Config::default());
    app.plugins = Some(Box::default());
    app.code_fake_start(ID, "test");
    app
}

fn process(app: &mut App) -> &mut Process {
    app.plugins
        .as_mut()
        .unwrap()
        .code
        .running
        .get_mut(ID)
        .unwrap()
}

fn file_page(app: &mut App, plugin: &str, name: &str) -> DocumentId {
    app.code_fake_file_page(plugin, "list", &["*.py"]);
    let path = std::env::temp_dir().join(name);
    let (id, _) = app
        .open_page_tab(plugin, "list", Some(&path), name)
        .unwrap();
    app.page_dirty(plugin, "list", id, false, (None, None), None);
    id
}

/// 目录不能作为图片粘贴，附件读取完成后会回退到剪贴板文字。
fn text_paste_page(name: &str) -> (App, DocumentId) {
    let mut app = running();
    let doc = file_page(&mut app, ID, name);
    app.code_message(
        ID,
        r#"{"method":"winc/render","params":{"page":"list",
        "nodes":[{"type":"input","id":"msg","images":true}]}}"#,
    );
    app.focus_page_field(doc, "msg".into());
    app.clipboard.copied_files = vec![std::env::temp_dir()];
    (app, doc)
}

/// 关闭前按顺序应用两次回退到文字的粘贴。已请求保存时等待应答，避免重复询问。
#[test]
fn closing_includes_pending_pastes() {
    for save in [false, true] {
        let (mut app, doc) = text_paste_page("pasted.py");
        for value in ["one", "two"] {
            app.clipboard.copied = Some(value.into());
            app.paste();
        }
        if save {
            app.save_all();
            app.save_active();
            file_page(&mut app, ID, "other.py");
        }
        app.close_tabs(vec![doc]);
        app.wait_page_files(ID);
        assert_eq!(
            app.plugin_page(doc).unwrap().inputs[0].field.text(),
            "onetwo"
        );
        if save {
            app.code_tick(Instant::now());
            let sent = app.code_fake_sent(ID);
            let saves: Vec<_> = sent.iter().filter(|m| m.contains("winc/save")).collect();
            assert_eq!(saves.len(), 1);
            let save = Json::parse(saves[0]).unwrap();
            let version = save.get("params").unwrap().get("version").unwrap();
            assert_eq!(
                version.as_number(),
                Some(app.editor.document(doc).unwrap().revision as f64)
            );
            assert!(app.notices.top().is_none());
            assert!(app.page_request_pending(doc));
            assert!(app.closing.prompt.is_none());
        } else {
            assert_eq!(app.closing.prompt.as_ref().unwrap().dirty[0].0, doc);
        }
    }
}

/// 附件后的提交保留当时的文字，之后的输入在保存前按顺序送达。
#[test]
fn pending_paste_keeps_submit_and_save_in_order() {
    for image in [true, false] {
        let mut app = running();
        let doc = file_page(&mut app, ID, "ordered.py");
        app.code_message(
            ID,
            r#"{"method":"winc/render","params":{"page":"list",
            "nodes":[{"type":"input","id":"msg","images":true},{"type":"input","id":"other"}]}}"#,
        );
        app.focus_page_field(doc, "msg".into());
        app.insert_field_text("A");
        if image {
            app.clipboard.copied_image = Some(vec![0x89, b'P', b'N', b'G']);
        } else {
            app.clipboard.copied_files = vec![std::env::temp_dir()];
            app.clipboard.copied = Some("B".into());
        }
        app.paste();
        app.code_fake_sent(ID);
        app.page_field_key(
            &winit::keyboard::Key::Named(winit::keyboard::NamedKey::Enter),
            false,
        );
        app.insert_field_text("C");
        app.code_tick(Instant::now());
        app.focus_page_field(doc, "other".into());
        app.insert_field_text("other");
        app.flush_page_inputs();
        app.focus_page_field(doc, "msg".into());
        app.insert_field_text("D");
        app.wait_page_files(ID);
        app.save_active();
        let sent: Vec<_> = app
            .code_fake_sent(ID)
            .iter()
            .filter_map(|s| Json::parse(s))
            .collect();
        let events: Vec<_> = sent
            .iter()
            .filter_map(|m| {
                let method = m.get("method")?.as_str()?;
                let params = m.get("params")?;
                matches!(
                    method,
                    "winc/paste" | "winc/submit" | "winc/input" | "winc/save"
                )
                .then(|| {
                    (
                        method,
                        params.get("value").and_then(Json::as_str).unwrap_or(""),
                    )
                })
            })
            .collect();
        let expected = if image {
            [
                ("winc/paste", ""),
                ("winc/submit", "A"),
                ("winc/input", "AC"),
                ("winc/input", "other"),
                ("winc/input", "ACD"),
                ("winc/save", ""),
            ]
        } else {
            [
                ("winc/input", "AB"),
                ("winc/submit", "AB"),
                ("winc/input", "ABC"),
                ("winc/input", "other"),
                ("winc/input", "ABCD"),
                ("winc/save", ""),
            ]
        };
        assert_eq!(events, expected);
        assert_eq!(
            app.plugin_page(doc).unwrap().inputs[0].field.text(),
            expected[4].1
        );
    }
}

/// 复用标识的代码框不能收到旧输入框的提交。转成单行时只同步保留下来的文字。
#[test]
fn queued_field_events_follow_the_published_input() {
    use winit::keyboard::{Key, NamedKey};

    for (node, expected) in [
        (r#"{"type":"input","id":"other"}"#, Some("x y")),
        (
            r#"{"type":"code","editable":true,"id":"other","text":"new"}"#,
            None,
        ),
    ] {
        let (mut app, doc) = text_paste_page("input-change.py");
        app.code_message(
            ID,
            r#"{"method":"winc/render","params":{"page":"list","nodes":[
            {"type":"input","id":"msg","images":true},
            {"type":"input","id":"other","multiline":true,"keys":["up"]}]}}"#,
        );
        app.focus_page_field(doc, "msg".into());
        app.clipboard.copied_image = Some(vec![0x89, b'P', b'N', b'G']);
        app.paste();
        app.focus_page_field(doc, "other".into());
        app.insert_field_text("x\ny");
        app.page_field_key(&Key::Named(NamedKey::ArrowUp), false);
        app.page_field_key(&Key::Named(NamedKey::Enter), true);
        app.code_message(ID, &format!(r#"{{"method":"winc/update","params":{{"page":"list","id":"other","node":{node}}}}}"#));
        app.wait_page_files(ID);
        let sent = app.code_fake_sent(ID);
        assert!(
            !sent
                .iter()
                .any(|s| s.contains("winc/key") || s.contains("winc/submit"))
        );
        let input = sent
            .iter()
            .find(|s| s.contains("winc/input"))
            .and_then(|s| Json::parse(s));
        assert_eq!(
            input
                .as_ref()
                .and_then(|m| m.get("params")?.get("value")?.as_str()),
            expected
        );
    }
}

/// 输入框达到上限时，拒绝的输入不能标脏或覆盖撤销记录。替换选区只截取新输入。
#[test]
fn field_limit_preserves_history_and_unselected_text() {
    use crate::app::plugins::pages::MAX_FIELD_TEXT;
    let (mut app, doc) = text_paste_page("field-limit.py");
    let text = "字".repeat(MAX_FIELD_TEXT);
    app.code_message(
        ID,
        &format!(
            r#"{{"method":"winc/setInput","params":{{
        "page":"list","id":"msg","value":"{text}"}}}}"#
        ),
    );
    let revision = app.editor.document(doc).unwrap().revision;
    app.insert_field_text("A");
    app.flush_page_inputs();
    let document = app.editor.document(doc).unwrap();
    assert!(!document.is_dirty() && document.revision == revision);
    assert!(
        !app.code_fake_sent(ID)
            .iter()
            .any(|s| s.contains("winc/input"))
    );
    let field = &mut app.focused_page_field().unwrap().field;
    field.set_caret(0, false);
    field.set_caret("字".len(), true);
    app.insert_field_text("AB");
    let field = &mut app.focused_page_field().unwrap().field;
    assert_eq!(field.text().strip_prefix('A'), text.strip_prefix('字'));
    assert!(field.undo());
    assert_eq!(field.text(), text);
    assert!(field.undo());
    assert_eq!(field.text(), "");
}

/// 回退后的界面文字和最后交给插件的文字必须一致。
fn finish_text_paste<'a>(app: &'a mut App, expected: &str) -> &'a mut crate::field::TextField {
    app.flush_page_inputs();
    app.wait_page_files(ID);
    let last = app
        .code_fake_sent(ID)
        .iter()
        .rev()
        .filter_map(|s| Json::parse(s))
        .find(|m| m.get("method").and_then(Json::as_str) == Some("winc/input"))
        .unwrap();
    assert_eq!(
        last.get("params")
            .unwrap()
            .get("value")
            .and_then(Json::as_str),
        Some(expected)
    );
    let field = &mut app.focused_page_field().unwrap().field;
    assert_eq!(field.text(), expected);
    field
}

/// 文字回退按点击的实际位置更新选区，重复字符和后续键入不能移动原来的粘贴位置。
#[test]
fn paste_tracks_later_edits() {
    for (old, paste, typed, edit, added, expected, before) in [
        ("XXX", 1..1, "", Some(2..3), "Z", "XXXZ", "XXXX"),
        ("XXX", 1..1, "X", Some(3..4), "Z", "XXXXZ", "XXXXX"),
        ("aXb", 1..2, "", None, "Y", "aXYb", "aXb"),
        ("abc", 1..1, "", Some(0..1), "B", "BXbc", "aXbc"),
        ("aa", 1..1, "", Some(0..0), "a", "aaXa", "aXa"),
        ("abc", 1..2, "", Some(1..2), "Y", "aYc", "aXc"),
        ("abcd", 0..4, "", None, "Y", "XY", "X"),
        (
            "abcd",
            2..2,
            "",
            Some(0..4),
            "replaced",
            "replaced",
            "abXcd",
        ),
    ] {
        let (mut app, _) = text_paste_page("paste-position.py");
        app.insert_field_text(old);
        let field = &mut app.focused_page_field().unwrap().field;
        field.set_caret(paste.start, false);
        field.set_caret(paste.end, true);
        app.clipboard.copied = Some("X".into());
        app.paste();
        if !typed.is_empty() {
            app.insert_field_text(typed);
        }
        if let Some(edit) = edit {
            let field = &mut app.focused_page_field().unwrap().field;
            field.set_caret(edit.start, false);
            field.set_caret(edit.end, true);
        }
        app.insert_field_text(added);
        let field = finish_text_paste(&mut app, expected);
        assert!(field.undo());
        assert_eq!(field.text(), before);
        assert!(field.redo());
        assert_eq!(field.text(), expected);
    }
}

/// 旧版保存应答和清洁状态都不能清除尚未发送的输入，进程退出时仍要保留它。
#[test]
fn pending_edits_survive_earlier_save_and_exit() {
    for save in [false, true] {
        let mut app = running();
        let doc = file_page(&mut app, ID, "pending-edit.py");
        app.code_fake_grants(ID, &[winc_config::plugin::Permission::AllFiles]);
        app.code_message(
            ID,
            r#"{"method":"winc/render","params":{"page":"list",
            "nodes":[{"type":"input","id":"msg","images":true}]}}"#,
        );
        app.focus_page_field(doc, "msg".into());
        app.insert_field_text("A");
        app.flush_page_inputs();
        let version = app.editor.document(doc).unwrap().revision;
        let reply = save.then(|| {
            app.save_active();
            let request = app
                .code_fake_sent(ID)
                .iter()
                .filter_map(|s| Json::parse(s))
                .find(|m| m.get("method").and_then(Json::as_str) == Some("winc/save"))
                .unwrap();
            Json::object([
                ("id", request.get("id").unwrap().clone()),
                ("result", Json::Bool(true)),
            ])
        });
        app.clipboard.copied_image = Some(vec![0x89, b'P', b'N', b'G']);
        app.paste();
        app.insert_field_text("C");
        app.flush_page_inputs();
        if let Some(reply) = reply {
            app.code_message(ID, &reply.compact());
            assert!(!app.page_request_pending(doc));
        } else {
            app.page_dirty(ID, "list", doc, false, (Some(version), None), None);
        }
        assert!(app.editor.document(doc).unwrap().is_dirty());
        app.code_fake_stop(ID);
        let page = app.plugin_page(doc).unwrap();
        assert!(page.detached());
        assert_eq!(page.inputs[0].field.text(), "AC");
    }
}

/// 等待附件期间一个进程退出，其余文档仍应收到全部保存请求。
#[test]
fn save_all_survives_one_plugin_exiting() {
    let mut app = running();
    let other = "acme.b";
    app.code_fake_start(other, "test");
    let dirty = file_page(&mut app, other, "dirty.py");
    app.page_dirty(other, "list", dirty, true, (None, None), None);
    let doc = file_page(&mut app, ID, "pending.py");
    app.code_message(
        ID,
        r#"{"method":"winc/render","params":{"page":"list",
        "nodes":[{"type":"input","id":"msg","images":true}]}}"#,
    );
    app.focus_page_field(doc, "msg".into());
    app.clipboard.copied_image = Some(vec![0x89, b'P', b'N', b'G']);
    app.paste();
    app.save_all();
    app.code_fake_stop(ID);
    app.code_tick(Instant::now());
    assert!(app.page_request_pending(dirty));
    assert_eq!(
        app.notices.top().unwrap().text,
        t!("plugin-page-save-failed")
    );
}

/// 同名同内容的图片可以共享，替换和删除只影响发出消息的进程。
#[test]
fn stored_images_are_isolated_between_plugins() {
    let mut app = running();
    let other = "acme.b";
    app.code_fake_start(other, "test");
    let first = file_page(&mut app, ID, "a.py");
    let second = file_page(&mut app, other, "b.py");
    for plugin in [ID, other] {
        app.code_message(
            plugin,
            r#"{"method":"winc/putImage","params":{"key":"logo","mime":"image/png","data":"YQ=="}}"#,
        );
    }
    app.code_message(
        ID,
        r#"{"method":"winc/putImage","params":{"key":"logo","mime":"image/png","data":"Yg=="}}"#,
    );
    assert_eq!(&*app.page_asset(first, "logo").unwrap().bytes, b"b");
    app.code_message(
        ID,
        r#"{"method":"winc/putImage","params":{"key":"logo","data":null}}"#,
    );
    assert!(app.page_asset(first, "logo").is_none());
    assert_eq!(&*app.page_asset(second, "logo").unwrap().bytes, b"a");
}

/// 退出期间保留组字提交的内容，放弃确认不涵盖脱离进程后的新输入。
#[test]
fn detached_page_edits_survive_exit_and_pending_discard() {
    use crate::app::{CloseRequest, SaveChoice};
    use winit::event::Ime;

    let mut app = running();
    let tab = file_page(&mut app, ID, "first.py");
    app.code_message(
        ID,
        r#"{"method":"winc/render","params":{"page":"list","nodes":[{"type":"input","id":"a"}]}}"#,
    );
    app.focus_page_field(tab, "a".into());
    app.on_ime(Ime::Preedit("汉".into(), None));
    app.code_message(
        ID,
        r#"{"method":"winc/render","params":{"page":"list","nodes":[]}}"#,
    );
    assert!(!process(&mut app).parked.is_empty());
    process(&mut app).drain_after_exit();
    app.on_ime(Ime::Commit("汉".into()));
    app.code_tick(Instant::now());
    app.show_code_page(ID, "list", Some(Path::new("new.py")));
    app.code_fake_stop(ID);
    let page = app.plugin_page(tab).unwrap();
    assert!(page.detached() && matches!(page.state, PageState::Ready(_)));
    assert_eq!(page.inputs[0].field.text(), "汉");

    let other = "acme.b";
    app.code_fake_start(other, "test");
    let live = file_page(&mut app, other, "live.py");
    app.page_dirty(other, "list", live, true, (None, None), None);
    app.request_close(CloseRequest::CloseFolder(None));
    app.answer_save_prompt(SaveChoice::Discard);
    assert!(app.page_request_pending(live));
    app.activate_tab(app.editor.index_of(tab).unwrap());
    app.focus_page_field(tab, "a".into());
    app.edit_field(|field| field.insert("字"));
    app.code_tick(Instant::now() + Duration::from_secs(3));
    assert!(
        matches!(app.closing.prompt.as_ref().unwrap().dirty.as_slice(), [(doc, _)] if *doc == tab)
    );
    assert_eq!(app.plugin_page(tab).unwrap().inputs[0].field.text(), "汉字");
}

fn pipes() -> (Launch, std::io::PipeWriter) {
    use std::io;
    use winc_lsp::{Control, Exit, Spawned};

    struct Pipes;
    impl Control for Pipes {
        fn id(&self) -> Option<u32> {
            None
        }
        fn try_wait(&mut self) -> io::Result<Option<Exit>> {
            Ok(None)
        }
        fn wait(&mut self) -> io::Result<Exit> {
            Ok(Exit {
                success: true,
                code: Some(0),
                text: String::new(),
            })
        }
        fn kill(&mut self) {}
    }
    let (stdout, writer) = io::pipe().unwrap();
    let (stderr, _) = io::pipe().unwrap();
    let launch = Launch::Spawned(Spawned {
        stdin: Box::new(io::sink()),
        stdout: Box::new(stdout),
        stderr: Box::new(stderr),
        control: Box::new(Pipes),
    });
    (launch, writer)
}

/// 最后一帧开始解码时，管道中的前序消息均已入队。
fn queued(app: &mut App, reply: &str, dirty: &str) -> std::io::PipeWriter {
    use std::io::Write;
    let (launch, mut writer) = pipes();
    let (done, ready) = std::sync::mpsc::channel();
    let source = app.plugins.as_ref().unwrap().code.source.clone();
    let peer = Peer::start_with(
        launch,
        messages::MAX_MESSAGE,
        move |body| {
            if body == "null" {
                done.send(()).unwrap();
            }
            messages::decode(body, &source)
        },
        || {},
    )
    .unwrap();
    for body in std::iter::repeat_n("{}", BATCH - 1).chain([reply, dirty, "null"]) {
        write!(writer, "Content-Length: {}\r\n\r\n{body}", body.len()).unwrap();
    }
    ready.recv_timeout(Duration::from_secs(5)).unwrap();
    process(app).peer = Some(peer);
    writer
}

#[test]
fn deleting_a_file_waits_for_queued_page_edits() {
    for changed in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let root = winc_config::files::canonicalize(dir.path()).unwrap();
        let file = root.join("note.py");
        std::fs::write(&file, b"on disk\n").unwrap();
        let mut app = running();
        app.code_fake_file_page(ID, "list", &["*.py"]);
        let (tab, _) = app.open_page_tab(ID, "list", Some(&file), "notes").unwrap();
        let dirty = format!(
            r#"{{"method":"winc/setDirty","params":{{"page":"list","tab":{},"dirty":true,"version":1,"checkpoint":"queued edits"}}}}"#,
            tab.0
        );
        let message = if changed { dirty.as_str() } else { "{}" };
        let _writer = queued(&mut app, "{}", message);
        app.delete_entries(std::slice::from_ref(&file), true);
        assert!(!file.exists());
        for _ in 0..3 {
            app.code_wake(ID);
            app.code_tick(Instant::now());
        }
        if changed {
            let page = app.plugin_page(tab).unwrap();
            assert_eq!(page.checkpoint.as_deref(), Some("queued edits"));
            assert!(app.editor.document(tab).unwrap().is_dirty());
        } else {
            assert!(app.editor.document(tab).is_none());
        }
    }
}

#[test]
fn text_composition_cannot_commit_into_a_later_plugin_field() {
    use winit::event::Ime;

    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("plain.txt");
    std::fs::write(&file, b"source\n").unwrap();
    let mut app = App::for_test(Editor::default(), Config::default());
    app.open_path(&file);
    assert!(!app.has_code_processes());
    app.on_ime(Ime::Preedit("待提交".into(), None));
    app.on_ime(Ime::Preedit(String::new(), None));
    app.plugins = Some(Box::default());
    app.code_fake_start(ID, "test");
    let page = file_page(&mut app, ID, "fixture-ime-page.py");
    app.code_message(
        ID,
        r#"{"method":"winc/render","params":{"page":"list","nodes":[{"type":"input","id":"body"}]}}"#,
    );
    app.focus_page_field(page, "body".into());
    assert_eq!(app.focused_page_field().unwrap().field.text(), "");
    app.on_ime(Ime::Commit("待提交".into()));
    assert_eq!(app.focused_page_field().unwrap().field.text(), "");
    app.on_ime(Ime::Preedit("新输入".into(), None));
    app.on_ime(Ime::Commit("新输入".into()));
    assert_eq!(app.focused_page_field().unwrap().field.text(), "新输入");
}

#[cfg(target_os = "macos")]
#[test]
fn native_text_does_not_consume_an_earlier_composition() {
    use winit::event::Ime;

    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("first.txt");
    let second = dir.path().join("second.txt");
    std::fs::write(&first, b"first\n").unwrap();
    std::fs::write(&second, b"second\n").unwrap();
    let mut app = App::for_test(Editor::default(), Config::default());
    app.open_path(&first);
    let source = app.editor.active().unwrap().id;
    app.on_ime(Ime::Preedit("旧输入".into(), None));
    app.on_ime(Ime::Preedit(String::new(), None));
    app.open_path(&second);
    app.handle_event(UserEvent::NativeText("★".into()));
    app.on_ime(Ime::Commit("旧输入".into()));
    let text = |doc: &winc_editor::Document| doc.text().rope().unwrap().to_string();
    assert_eq!(text(app.editor.active().unwrap()), "★second\n");
    assert_eq!(text(app.editor.document(source).unwrap()), "first\n");
}

fn finish_page_save(app: &mut App, tab: DocumentId, file: &Path) -> String {
    let save = app
        .code_fake_sent(ID)
        .into_iter()
        .filter_map(|s| Json::parse(&s))
        .find(|j| {
            j.get("method").and_then(Json::as_str) == Some("winc/save")
                && j.get("params")
                    .and_then(|p| p.get("tab"))
                    .and_then(Json::as_number)
                    == Some(tab.0 as f64)
        })
        .unwrap();
    let token = save
        .get("params")
        .unwrap()
        .get("saveToken")
        .unwrap()
        .as_str()
        .unwrap();
    let (_, written, _) = app
        .plugins
        .as_ref()
        .unwrap()
        .code
        .saving
        .iter()
        .find(|p| p.tab == tab)
        .unwrap()
        .writer(ID, token, file, Instant::now())
        .unwrap();
    std::fs::write(file, b"saved\n").unwrap();
    written
        .upgrade()
        .unwrap()
        .store(true, std::sync::atomic::Ordering::Release);
    format!(
        r#"{{"jsonrpc":"2.0","id":{},"result":true}}"#,
        save.get("id").unwrap().compact()
    )
}

#[test]
fn edits_during_save_as_follow_the_new_file() {
    let dir = tempfile::tempdir().unwrap();
    let root = winc_config::files::canonicalize(dir.path()).unwrap();
    let copy = root.join("copy.py");
    let mut app = running();
    let tab = file_page(&mut app, ID, "original.py");
    app.page_dirty(ID, "list", tab, true, (None, None), None);
    app.save_page(tab, Some(copy.clone()), None);
    let reply = finish_page_save(&mut app, tab, &copy);
    app.page_dirty(ID, "list", tab, true, (None, None), None);
    app.code_message(ID, &reply);
    assert!(app.editor.document(tab).unwrap().is_dirty());
    app.save_active();
    let save = &app.plugins.as_ref().unwrap().code.saving[0];
    assert_eq!(save.destination(), Some(copy.as_path()));
}

#[test]
fn close_batch_with_saving_pages() {
    use crate::app::{CloseRequest, SaveChoice};

    for (mixed, separate) in [(false, false), (true, false), (true, true)] {
        let dir = tempfile::tempdir().unwrap();
        let root = winc_config::files::canonicalize(dir.path()).unwrap();
        let mut app = running();
        app.code_fake_file_page(ID, "list", &["*.py"]);
        let mut tabs = Vec::new();
        let mut replies = Vec::new();
        for file in [root.join("first.py"), root.join("second.py")] {
            std::fs::write(&file, b"original\n").unwrap();
            let (tab, _) = app.open_page_tab(ID, "list", Some(&file), "list").unwrap();
            app.page_dirty(ID, "list", tab, true, (None, None), None);
            app.save_page(tab, None, None);
            replies.push(finish_page_save(&mut app, tab, &file));
            tabs.push(tab);
        }
        let saving = tabs.clone();
        let extra = if mixed {
            let notes = root.join("notes.txt");
            std::fs::write(&notes, b"keep on disk\n").unwrap();
            app.open_path(&notes);
            let text = app.editor.active().unwrap().id;
            app.run(winc_editor::Command::Insert("uncommitted ".into()));
            assert!(app.editor.document(text).unwrap().is_dirty());
            if !separate {
                tabs.push(text);
            }
            Some(text)
        } else {
            None
        };
        app.request_close(CloseRequest::Tabs(app.editor.panes.focused, tabs.clone()));
        assert!(saving.iter().all(|&tab| app.page_request_pending(tab)));
        if let Some(text) = extra.filter(|_| separate) {
            app.request_close(CloseRequest::Tabs(app.editor.panes.focused, vec![text]));
            assert!(app.closing.prompt.is_some());
        }
        let _writer = queued(&mut app, &replies[0], &replies[1]);
        for _ in 0..3 {
            app.code_wake(ID);
            app.code_tick(Instant::now());
        }
        if mixed {
            assert!(app.closing.prompt.is_some());
            app.answer_save_prompt(if separate {
                SaveChoice::Cancel
            } else {
                SaveChoice::Discard
            });
            app.code_tick(Instant::now());
        }
        assert!(tabs.iter().all(|&tab| app.editor.document(tab).is_none()));
        if let Some(text) = extra.filter(|_| separate) {
            assert!(app.editor.document(text).unwrap().is_dirty());
        }
    }
}

#[test]
fn save_all_resumes_after_a_concurrent_save_of_its_next_page() {
    let dir = tempfile::tempdir().unwrap();
    let root = winc_config::files::canonicalize(dir.path()).unwrap();
    let mut app = running();
    app.code_fake_file_page(ID, "list", &["*.py"]);
    let mut pages = Vec::new();
    for name in ["a.py", "b.py", "c.py"] {
        let file = root.join(name);
        std::fs::write(&file, b"original\n").unwrap();
        let (tab, _) = app.open_page_tab(ID, "list", Some(&file), "list").unwrap();
        app.page_dirty(ID, "list", tab, true, (None, None), None);
        pages.push((tab, file));
    }
    app.save_all();
    let first = finish_page_save(&mut app, pages[0].0, &pages[0].1);
    app.save_page(pages[1].0, None, None);
    let second = finish_page_save(&mut app, pages[1].0, &pages[1].1);
    app.code_message(ID, &first);
    assert!(!app.page_request_pending(pages[2].0));
    app.code_message(ID, &second);
    app.code_tick(Instant::now());
    let third = finish_page_save(&mut app, pages[2].0, &pages[2].1);
    app.code_message(ID, &third);
    for (tab, file) in pages {
        assert!(!app.editor.document(tab).unwrap().is_dirty());
        assert_eq!(std::fs::read(file).unwrap(), b"saved\n");
    }
}

#[test]
fn discarded_text_is_not_autosaved_while_another_page_is_saving() {
    use crate::app::{CloseRequest, SaveChoice};

    let dir = tempfile::tempdir().unwrap();
    let root = winc_config::files::canonicalize(dir.path()).unwrap();
    let text_path = root.join("text.txt");
    std::fs::write(&text_path, b"original\n").unwrap();
    let mut app = running();
    let a = file_page(&mut app, ID, "discard-a.py");
    let b = file_page(&mut app, ID, "saving-b.py");
    app.page_dirty(ID, "list", a, true, (None, None), None);
    app.open_path(&text_path);
    let text = app.editor.active().unwrap().id;
    app.run(winc_editor::Command::Insert("explicitly discarded ".into()));
    app.request_close(CloseRequest::CloseFolder(None));
    assert!(app.closing.prompt.is_some());
    app.answer_save_prompt(SaveChoice::Discard);
    assert!(app.page_request_pending(a));
    let id = process(&mut app).tokens;
    app.save_page(b, Some(root.join("saved.py")), None);
    assert!(app.page_request_pending(b));
    app.code_message(
        ID,
        &format!(r#"{{"jsonrpc":"2.0","id":{id},"result":true}}"#),
    );
    assert!(!app.page_request_pending(a));
    assert!(app.page_request_pending(b));
    assert!(app.awaiting_discard(text));
    app.config.auto_save = Some(winc_config::AutoSave::OnFocusChange);
    app.auto_save(&[text]);
    app.wait_for_saves();
    assert_eq!(std::fs::read(&text_path).unwrap(), b"original\n");
    let file = root.join("saved.py");
    let reply = finish_page_save(&mut app, b, &file);
    app.code_message(ID, &reply);
    app.code_tick(Instant::now());
    assert!(app.closing.prompt.is_none());
    assert!(app.editor.document(text).is_none());
}

/// 延迟的定位请求不能借用另一标签的操作，也不能把正在组字的文字送往别处。
#[test]
fn page_focus_is_bound_to_the_last_visible_tab_and_preserves_preedit() {
    use winit::event::Ime;
    use winit::keyboard::{Key, NamedKey};

    let mut app = running();
    let (first, _) = app
        .open_page_tab(ID, "list", Some(Path::new("a")), "A")
        .unwrap();
    let (second, _) = app
        .open_page_tab(ID, "list", Some(Path::new("b")), "B")
        .unwrap();
    app.code_message(ID, r#"{"method":"winc/render","params":{"page":"list","nodes":[{"type":"input","id":"a"},{"type":"code","id":"b","editable":true,"text":"内容"}]}}"#);
    let focus = r#"{"id":1,"method":"winc/focus","params":{"page":"list","id":"b","at":"start"}}"#;
    let delayed = messages::decode(focus.into(), &app.plugins.as_ref().unwrap().code.source);
    app.page_key_in(second, &Key::Named(NamedKey::Tab));
    app.apply_page_focus(second);
    app.code_inbound(ID, delayed);
    assert_eq!(app.plugin_page(second).unwrap().focus.as_deref(), Some("a"));
    app.code_message(
        ID,
        &format!(
            r#"{{"id":2,"method":"winc/reveal","params":{{"page":"list","tab":{},"id":"b"}}}}"#,
            first.0
        ),
    );
    assert!(app.plugin_page(first).unwrap().view.reveal.is_none());
    app.on_ime(Ime::Preedit("拼".into(), None));
    app.code_message(ID, focus);
    app.on_ime(Ime::Commit("拼".into()));
    assert_eq!(
        app.plugin_page(second).unwrap().inputs[0].field.text(),
        "拼"
    );
    app.page_field_key(&Key::Named(NamedKey::Escape), false);
    let sent = app.code_fake_sent(ID);
    let input = sent
        .iter()
        .position(|body| body.contains("winc/input"))
        .unwrap();
    let blur = sent
        .iter()
        .position(|body| body.contains("winc/focused") && body.contains(r#""id":null"#))
        .unwrap();
    assert!(input < blur);
    assert_eq!(
        sent.iter().filter(|body| body.contains("-32010")).count(),
        2,
        "{sent:?}"
    );
    assert_eq!(
        sent.iter().filter(|body| body.contains("-32011")).count(),
        1
    );
    app.set_focus(Focus::Terminal);
    app.code_message(ID, focus);
    assert_eq!(app.focus, Focus::Terminal);
    app.focus_page_field(second, "a".into());
    app.code_message(ID, focus);
    assert_eq!(app.focused_page_field().unwrap().id, "a");
    app.apply_page_focus(second);
    assert_eq!(app.focused_page_field().unwrap().id, "b");
    assert_eq!(app.focused_field().unwrap().caret(), 0);
    assert!(app.plugin_page(first).unwrap().focus.is_none());
}

/// 重绘和局部替换按实际文字计量，超额时保留原输入，删除后释放用量。
#[test]
fn page_retained_fields_keep_local_edits_at_the_window_limit() {
    use crate::app::plugins::pages::WINDOW_FIELD_CHARS;
    let mut app = running();
    let (doc, _) = app.open_plugin_page(ID, "list", "A").unwrap();
    app.code_message(
        ID,
        r#"{"method":"winc/render","params":{"page":"list","nodes":[
        {"type":"code","id":"c","editable":true,"text":"汉"},{"type":"input","id":"i"}]}}"#,
    );
    app.focus_page_field(doc, "c".into());
    app.insert_field_text("拼");
    let pages = &mut app.plugins.as_mut().unwrap().pages;
    assert_eq!(pages.field_chars, 2);
    // 其余标签占用剩余空间。
    pages.field_chars = WINDOW_FIELD_CHARS;
    app.code_message(
        ID,
        r#"{"method":"winc/render","params":{"page":"list","nodes":[
        {"type":"code","id":"c","editable":true,"text":""},{"type":"input","id":"i"},
        {"type":"code","id":"new","editable":true,"text":"字"}]}}"#,
    );
    app.code_message(
        ID,
        r#"{"method":"winc/setInput","params":{"page":"list","id":"i","value":"字"}}"#,
    );
    let page = app.plugin_page(doc).unwrap();
    assert_eq!(page.inputs.len(), 2);
    assert_eq!(page.inputs[0].field.text(), "拼汉");
    assert_eq!(page.inputs[1].field.text(), "");
    app.code_message(
        ID,
        r#"{"method":"winc/update","params":{"page":"list","id":"c","node":null}}"#,
    );
    app.code_message(
        ID,
        r#"{"method":"winc/setInput","params":{"page":"list","id":"i","value":"字"}}"#,
    );
    assert_eq!(app.plugin_page(doc).unwrap().inputs[0].field.text(), "字");
    assert_eq!(
        app.plugins.as_ref().unwrap().pages.field_chars,
        WINDOW_FIELD_CHARS - 1
    );
}

/// 退出后跳过限速中的请求，保留其后的未保存内容。
#[test]
fn exit_releases_grants_and_retains_the_queued_page_checkpoint() {
    let mut app = running();
    let (tab, _) = app
        .open_page_tab(ID, "list", Some(Path::new("a.py")), "a")
        .unwrap();
    app.code_interacted(ID);
    assert!(process(&mut app).edit_grant.is_some());
    assert!(process(&mut app).interaction.is_some());
    let now = Instant::now();
    app.code_fake_read_ready(ID, now + Duration::from_secs(60));
    app.code_message(ID, r#"{"id":1,"method":"winc/getEditor","params":{}}"#);
    app.code_message(ID, &format!(r#"{{"method":"winc/setDirty","params":{{"page":"list","tab":{},"dirty":true,"checkpoint":"新内容"}}}}"#, tab.0));
    assert_eq!(process(&mut app).backlog.len(), 2);
    process(&mut app).drain_after_exit();
    app.code_tick(now);
    assert!(process(&mut app).edit_grant.is_none());
    assert!(process(&mut app).interaction.is_none());
    assert!(app.code_fake_sent(ID).is_empty());
    app.code_fake_stop(ID);
    let page = app.plugin_page(tab).unwrap();
    assert!(page.detached());
    assert_eq!(page.checkpoint.as_deref(), Some("新内容"));
}

/// 在远端工作区收到的命令不能在切换后的本机启动。
#[test]
fn queued_run_cannot_move_to_local_host() {
    let mut app = running();
    let target = winc_backend::Target::new("example").unwrap();
    let root = winc_backend::virtual_path(&target, b"/project");
    let code = &mut app.plugins.as_mut().unwrap().code;
    code.running.clear();
    let mut peer = Process::new(Instant::now());
    peer.phase = Phase::Running;
    code.begin((Some(&root), Vec::new()), ID, peer);
    let request = messages::decode(
        r#"{"jsonrpc":"2.0","id":1,"method":"winc/run","params":{"argv":["unused"]}}"#.into(),
        &code.source,
    );
    app.code_watch_host();
    app.code_fake_sent(ID);
    app.code_inbound(ID, request);
    let (code, reason) = host::lost();
    assert_eq!(
        app.code_fake_sent(ID),
        [messages::error_response(Json::Number(1.0), code, &reason)]
    );
    assert!(process(&mut app).jobs.is_empty());
}

/// 启动队列尚未排空时，后来发出的应答和通知不能越过 `winc/pageOpened` 与启动期消息。
#[test]
fn startup_reopen_and_queue_drain_strictly_before_deferred_replies() {
    let mut app = running();
    let (tab, _) = app.open_plugin_page(ID, "list", "A").unwrap();
    app.code_tick(Instant::now());
    app.code_fake_sent(ID);
    let now = Instant::now();
    {
        let proc = process(&mut app);
        proc.phase = Phase::Starting;
        proc.reopen.push_back(tab);
        proc.send(messages::notification("winc/firstQueued", Json::Null), now);
        proc.phase = Phase::Running;
        assert!(!proc.ready(16));
        assert!(proc.send_with(32, now, || messages::response(
            Json::Number(1.0),
            Json::Null
        )));
        proc.send(messages::notification("winc/afterReply", Json::Null), now);
        assert!(proc.sent.is_empty());
    }
    app.code_tick(now);
    let sent: Vec<Json> = app
        .code_fake_sent(ID)
        .into_iter()
        .filter_map(|s| Json::parse(&s))
        .collect();
    let tag = |m: &Json| {
        m.get("method")
            .and_then(Json::as_str)
            .map(str::to_owned)
            .or_else(|| m.get("id").map(Json::compact))
            .unwrap()
    };
    let order: Vec<_> = sent.iter().map(tag).collect();
    assert_eq!(
        order,
        [
            "winc/pageOpened",
            "winc/firstQueued",
            "1",
            "winc/afterReply"
        ]
    );
}

/// 格式化等待、另存为面板、跨窗格保存阻塞与停用插件期间的关闭请求不会抢占或丢失。
#[test]
fn closing_preserves_quit_cross_pane_tabs_and_unwedges_after_plugins_drop() {
    use crate::app::{CloseRequest, Pick, SavePrompt};

    let mut app = running();
    app.new_file();
    let doc = app.editor.active().unwrap().id;
    app.run(winc_editor::Command::Insert("dirty".into()));
    app.format.then_close = Some(SavePrompt {
        request: None,
        dirty: vec![(doc, (1, 0))],
        confirmed: Vec::new(),
    });
    assert!(!app.quit_pending());
    app.request_close(CloseRequest::Quit);
    assert!(app.quit_pending());
    assert_eq!(
        app.format.then_close.take().unwrap().request,
        Some(CloseRequest::Quit)
    );

    // 同一页面保存期间先后收到跨窗格关闭标签和携带已确认放弃版本的退出升级时，均保留在 deferred 中。
    let dir = tempfile::tempdir().unwrap();
    let root = winc_config::files::canonicalize(dir.path()).unwrap();
    let saving_path = root.join("saving.py");
    std::fs::write(&saving_path, b"original\n").unwrap();
    app.code_fake_file_page(ID, "list", &["*.py"]);
    let (saving_page, _) = app
        .open_page_tab(ID, "list", Some(&saving_path), "list")
        .unwrap();
    app.page_dirty(ID, "list", saving_page, true, (None, None), None);
    app.save_page(saving_page, None, None);
    let pane_a = app.editor.panes.focused;
    let pane_b = winc_editor::panes::PaneId(pane_a.0 + 99);
    assert!(app.defer_page_close(&CloseRequest::Tabs(pane_a, vec![saving_page]), &[]));
    app.editor.panes.focused = pane_b;
    assert!(app.defer_page_close(&CloseRequest::Tabs(pane_b, vec![saving_page]), &[]));
    assert_eq!(
        app.plugins.as_ref().unwrap().code.saving[0].deferred.len(),
        2
    );
    app.editor.panes.focused = pane_a;
    assert!(app.defer_page_close(
        &CloseRequest::Quit,
        &[(doc, app.close_revision(app.editor.document(doc).unwrap()))],
    ));
    assert_eq!(
        app.plugins.as_ref().unwrap().code.saving[0].deferred.len(),
        1
    );
    assert!(app.page_saving(true));
    assert!(app.discarding_document(doc));
    let reply = finish_page_save(&mut app, saving_page, &saving_path);
    // 先阻塞恢复，检查保存完成后转入 saved 队列且保留已确认放弃版本。
    app.closing.continuation = Some(SavePrompt {
        request: Some(CloseRequest::Quit),
        dirty: vec![(doc, (1, 0))],
        confirmed: Vec::new(),
    });
    app.code_message(ID, &reply);
    assert!(app.awaiting_discard(doc));
    app.on_picked(Pick::SaveAs(doc), None);
    assert!(app.closing.continuation.is_none());
    app.closing.quit_requested = false;
    app.closing.approved.clear();

    // 另存为进行中（close_step_active）时收件箱就绪的 waiting 不抢跑；插件卸载且步骤结束后由 code_tick 排空。
    let clean_path = root.join("clean.py");
    std::fs::write(&clean_path, b"ok\n").unwrap();
    let (page, _) = app
        .open_page_tab(ID, "list", Some(&clean_path), "list")
        .unwrap();
    let _writer = queued(&mut app, "{}", "{}");
    app.request_close(CloseRequest::Tabs(app.editor.panes.focused, vec![page]));
    assert!(app.has_queued_page_closes());
    app.closing.continuation = Some(SavePrompt {
        request: Some(CloseRequest::Tabs(app.editor.panes.focused, vec![doc])),
        dirty: vec![(doc, (1, 0))],
        confirmed: Vec::new(),
    });
    app.plugins = None;
    assert!(app.code_tick(Instant::now()).is_some());
    assert!(app.editor.document(page).is_some());
    app.closing.continuation = None;
    assert_eq!(app.code_tick(Instant::now()), None);
    assert!(app.editor.document(page).is_none());
    assert!(!app.has_queued_page_closes());
}
