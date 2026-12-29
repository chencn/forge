//! 代码插件发来的页面内容：按上限截取，只写入发出消息的插件自己的页面。

use super::*;
use crate::app::plugins::pages::{NodeKind, PageEvent, PageState};

fn render(page: &str, nodes: Vec<Json>) -> String {
    let params = Json::object([("page", text(page)), ("nodes", Json::Array(nodes))]);
    notification("winc/render", params)
}

/// 内容中无效的节点被略去，节点数和文字长度受上限约束，按钮标识超过 128 个字符的按钮被略去。
/// 内容只写入发出消息的插件的同名页面，另一个插件的同名页面不受影响，格式错误的消息不改变
/// 任何页面。
#[test]
fn render_messages_fill_only_the_senders_page_and_obey_the_caps() {
    let dir = sample_folder("settings-plugin-code-render");
    let mut app = app_with(&dir, false);
    app.config.plugins_enabled = Some(true);
    app.receive_plugins(Some(Arc::new(PluginCatalog::load(
        dir.join("plugins"),
        &[],
        || true,
    ))));
    let (mine, _) = app.open_plugin_page("acme.a", "main", "A").unwrap();
    let (other, _) = app.open_plugin_page("acme.b", "main", "B").unwrap();
    let (second, _) = app.open_plugin_page("acme.a", "second", "A2").unwrap();

    let long_id = "x".repeat(129);
    let edge_id = "y".repeat(128);
    let mut nodes = vec![
        node("video", &[("text", text("unknown"))]),
        node(
            "button",
            &[("id", text(&long_id)), ("text", text("too long"))],
        ),
        node("button", &[("text", text("no id"))]),
        node("heading", &[]),
        node(
            "button",
            &[("id", text(&edge_id)), ("primary", Json::Bool(true))],
        ),
    ];
    nodes.push(node("text", &[("text", text(&"字".repeat(100_100)))]));
    nodes.extend((0..4200).map(|_| node("text", &[("text", text("x"))])));
    app.code_message("acme.a", &render("main", nodes));

    let state = |app: &App, doc| app.plugin_page(doc).unwrap().state.clone();
    let PageState::Ready(content) = state(&app, mine) else {
        panic!("the page must receive the content");
    };
    let content = &content.roots;
    assert_eq!(content.len(), 4096);
    assert_eq!(content[0].id.as_deref(), Some(edge_id.as_str()));
    assert_eq!(
        content[0].kind,
        NodeKind::Button {
            text: edge_id,
            icon: None,
            compact: false,
            primary: true,
            subtle: false,
            chip: false,
            dismiss: false,
            disabled: false,
            tooltip: None,
        }
    );
    assert!(matches!(&content[1].kind, NodeKind::Text(text) if text.chars().count() == 100_000));
    assert!(
        content
            .iter()
            .skip(2)
            .all(|node| matches!(&node.kind, NodeKind::Text(text) if text == "x"))
    );
    let content = state(&app, mine);
    assert_eq!(state(&app, other), PageState::Starting);
    assert_eq!(state(&app, second), PageState::Starting);

    for body in [
        "not json".to_owned(),
        "[]".to_owned(),
        r#"{"jsonrpc":"2.0","method":"winc/render","params":{"page":1,"nodes":[]}}"#.to_owned(),
        r#"{"jsonrpc":"2.0","method":"winc/render","params":{"page":"main"}}"#.to_owned(),
        r#"{"jsonrpc":"2.0","id":7,"method":"winc/render","params":{}}"#.to_owned(),
    ] {
        app.code_message("acme.a", &body);
    }
    assert_eq!(state(&app, mine), content);
    assert_eq!(state(&app, other), PageState::Starting);
    delete_for_test(&dir).unwrap();
}

/// `winc/openFile` 没有近期的用户操作时被忽略并写入记录，操作之后只生效一次。
#[test]
fn open_file_needs_a_fresh_interaction_and_is_used_once() {
    let dir = sample_folder("settings-plugin-code-open-file");
    let mut app = app_with(&dir, false);
    app.config.plugins_enabled = Some(true);
    app.receive_plugins(Some(Arc::new(PluginCatalog::load(
        dir.join("plugins"),
        &[],
        || true,
    ))));
    app.code_fake_start("acme.a", "python3 main.py");
    app.code_fake_grants("acme.a", &[winc_config::plugin::Permission::AllFiles]);
    let open = |name: &str| {
        let path = Json::String(dir.join(name).to_string_lossy().into_owned());
        let params = Json::object([("path", path)]);
        let message = Json::object([
            ("jsonrpc", text("2.0")),
            ("method", text("winc/openFile")),
            ("params", params),
        ]);
        message.compact()
    };
    let active = |app: &App| {
        let doc = app.editor.active();
        doc.and_then(|doc| doc.path.as_ref()?.file_name()?.to_str().map(str::to_owned))
    };

    app.code_message("acme.a", &open("short.rs"));
    assert_ne!(active(&app).as_deref(), Some("short.rs"));
    let log = app.plugin_runtime.command_runs.logs.text("acme.a").unwrap();
    assert!(log.contains("winc/openFile"), "{log}");

    app.plugin_page_event("acme.a", "main", PageEvent::Click("go".into()));
    app.code_message("acme.a", &open("short.rs"));
    assert_eq!(active(&app).as_deref(), Some("short.rs"));
    app.code_message("acme.a", &open("a.txt"));
    assert_eq!(active(&app).as_deref(), Some("short.rs"));
    delete_for_test(&dir).unwrap();
}

/// 返回 `winc/applyEdit` 的一处修改：第 `line` 行第 `from` 到第 `to` 列换成 `inserted`。
fn edit(line: f64, from: f64, to: f64, inserted: &str) -> Json {
    let at = |column| {
        Json::object([
            ("line", Json::Number(line)),
            ("column", Json::Number(column)),
        ])
    };
    Json::object([
        ("start", at(from)),
        ("end", at(to)),
        ("text", text(inserted)),
    ])
}

/// 返回插件 `acme.a` 最近收到的一条消息。
fn last_reply(app: &mut App) -> Json {
    let sent = app.code_fake_sent("acme.a");
    Json::parse(sent.last().expect("the plugin must receive a reply")).unwrap()
}

/// 打开 `short.rs` 并登记插件 `acme.a` 已启动，返回插件用 `winc/getEditor` 读到的文档标识和
/// 版本号。
fn editor_with_plugin(dir: &Path) -> (App, Json, f64) {
    let mut app = app_with(dir, false);
    app.config.plugins_enabled = Some(true);
    app.receive_plugins(Some(Arc::new(PluginCatalog::load(
        dir.join("plugins"),
        &[],
        || true,
    ))));
    app.code_fake_grants("acme.a", &[winc_config::plugin::Permission::AllFiles]);
    app.open_path(&dir.join("short.rs"));
    app.code_fake_start("acme.a", "python3 main.py");
    app.code_message(
        "acme.a",
        &request(text("read"), "winc/getEditor", Json::Null),
    );
    let reply = last_reply(&mut app);
    assert_eq!(reply.get("id"), Some(&text("read")));
    let result = reply.get("result").unwrap();
    assert_eq!(result.get("name"), Some(&text("short.rs")));
    assert_eq!(
        result.get("text"),
        Some(&text("fn main() {\n    println!(\"hello\");\n}\n"))
    );
    let document = result.get("document").unwrap().clone();
    let revision = result.get("revision").and_then(Json::as_number).unwrap();
    (app, document, revision)
}

/// 返回当前文档的全文。
fn whole_text(app: &App) -> String {
    let doc = app.editor.active().unwrap();
    doc.text().rope().unwrap().to_string()
}

/// `winc/applyEdit` 的版本号与插件读到的不符时被拒绝，文本不变。用户操作之后按读到的版本号
/// 发来的两处修改（顺序与位置相反）一起应用，主光标停在后一处插入的文字末尾，一次撤销恢复原文。
#[test]
fn apply_edit_checks_the_revision_and_is_one_undo_step() {
    let dir = sample_folder("settings-plugin-code-apply-edit");
    let (mut app, document, revision) = editor_with_plugin(&dir);
    let original = whole_text(&app);
    let edits = Json::Array(vec![
        edit(2.0, 5.0, 13.0, "print!"),
        edit(1.0, 4.0, 8.0, "start"),
    ]);
    let apply = |revision: f64, edits: &Json| {
        let params = Json::object([
            ("document", document.clone()),
            ("revision", Json::Number(revision)),
            ("edits", edits.clone()),
        ]);
        request(Json::Number(9.0), "winc/applyEdit", params)
    };
    app.plugin_page_event("acme.a", "main", PageEvent::Click("go".into()));

    app.code_message("acme.a", &apply(revision + 1.0, &edits));
    let reply = last_reply(&mut app);
    assert_eq!(reply.get("id"), Some(&Json::Number(9.0)));
    let code = reply.get("error").and_then(|e| e.get("code")?.as_number());
    assert_eq!(code, Some(-32002.0));
    assert_eq!(whole_text(&app), original);

    // 等值替换和空插入不移动选区、不消耗本次操作的编辑授权。
    let selection = app.editor.active().unwrap().selection;
    let same = Json::Array(vec![edit(1.0, 4.0, 8.0, "main"), edit(2.0, 1.0, 1.0, "")]);
    app.code_message("acme.a", &apply(revision, &same));
    assert_eq!(
        last_reply(&mut app)
            .get("result")
            .and_then(|r| r.get("applied")),
        Some(&Json::Bool(true))
    );
    let doc = app.editor.active().unwrap();
    assert!(!doc.is_dirty());
    assert_eq!(doc.selection, selection);
    assert_eq!(doc.revision as f64, revision);

    app.code_message("acme.a", &apply(revision, &edits));
    let reply = last_reply(&mut app);
    let applied = reply.get("result").and_then(|r| r.get("applied"));
    assert_eq!(applied, Some(&Json::Bool(true)), "{reply:?}");
    assert_eq!(
        whole_text(&app),
        "fn start() {\n    print!(\"hello\");\n}\n"
    );
    assert_eq!(app.editor.active().unwrap().selection, Selection::point(23));
    assert!(app.editor.active().unwrap().is_dirty());

    app.run(winc_editor::Command::Undo);
    assert_eq!(whole_text(&app), original);
    assert!(!app.editor.active().unwrap().is_dirty());
    delete_for_test(&dir).unwrap();
}

/// 设置了 `snippet` 的修改展开为代码片段：其余修改作为纯文本一起应用，光标选中第一个制表位，
/// Tab 移到下一个制表位，一次撤销恢复原文。有多处片段修改或片段语法无效的请求被拒绝，文本不变。
#[test]
fn apply_edit_expands_one_snippet_and_tab_moves_between_stops() {
    use winit::keyboard::{Key, NamedKey};
    let dir = sample_folder("settings-plugin-code-apply-edit-snippet");
    let (mut app, document, revision) = editor_with_plugin(&dir);
    let original = whole_text(&app);
    let snippet = |from, to, source: &str| {
        let mut edit = edit(2.0, from, to, source);
        if let Json::Object(fields) = &mut edit {
            fields.insert("snippet".into(), Json::Bool(true));
        }
        edit
    };
    let apply = |id: f64, edits: Vec<Json>| {
        let params = Json::object([
            ("document", document.clone()),
            ("revision", Json::Number(revision)),
            ("edits", Json::Array(edits)),
        ]);
        request(Json::Number(id), "winc/applyEdit", params)
    };
    let error = |app: &mut App| {
        let reply = last_reply(app);
        reply.get("error").and_then(|e| e.get("code")?.as_number())
    };
    app.plugin_page_event("acme.a", "main", PageEvent::Click("go".into()));

    let two = vec![snippet(5.0, 13.0, "a${1}"), snippet(14.0, 15.0, "b")];
    app.code_message("acme.a", &apply(1.0, two));
    assert_eq!(error(&mut app), Some(-32602.0));
    let broken = vec![snippet(5.0, 13.0, "${1:a")];
    app.code_message("acme.a", &apply(2.0, broken));
    assert_eq!(error(&mut app), Some(-32602.0));
    assert_eq!(whole_text(&app), original);

    app.clipboard.set_text("SECRET_CLIP".into(), false);
    let edits = vec![
        edit(1.0, 4.0, 8.0, "start"),
        snippet(5.0, 13.0, "log!(${1:left}, ${2:right})$CLIPBOARD$0"),
    ];
    app.code_message("acme.a", &apply(3.0, edits));
    let reply = last_reply(&mut app);
    let applied = reply.get("result").and_then(|r| r.get("applied"));
    assert_eq!(applied, Some(&Json::Bool(true)), "{reply:?}");
    let text = whole_text(&app);
    assert!(!text.contains("SECRET_CLIP"), "{text}");
    assert_eq!(text, "fn start() {\n    log!(left, right)(\"hello\");\n}\n");
    let at = |needle: &str| {
        let start = text.find(needle).unwrap();
        let start = text[..start].chars().count();
        start..start + needle.chars().count()
    };
    let selected = |app: &App| {
        let selection = app.editor.active().unwrap().selection;
        selection.from()..selection.to()
    };
    assert_eq!(selected(&app), at("left"));
    assert!(app.snippet_key(&Key::Named(NamedKey::Tab)));
    assert_eq!(selected(&app), at("right"));

    app.run(winc_editor::Command::Undo);
    assert_eq!(whole_text(&app), original);
    delete_for_test(&dir).unwrap();
}

/// 关闭时补入的行尾换行须在保存和关闭通知之前同步。
#[test]
fn followed_document_syncs_final_newline_before_save_and_close() {
    use crate::app::SaveChoice;
    use std::time::Instant;
    let dir = sample_folder("plugin-save-close");
    let mut app = app_with(&dir, false);
    app.config.plugins_enabled = Some(true);
    app.config.files_insert_final_newline = Some(true);
    app.receive_plugins(Some(Arc::new(PluginCatalog::load(
        dir.join("plugins"),
        &[],
        || true,
    ))));
    app.code_fake_documents("acme.a", &["rust"]);
    app.code_fake_start("acme.a", "test");
    for first_save in [false, true] {
        let path = dir.join("tail.rs");
        if first_save {
            app.new_file_with_text("// 行".to_owned(), Some(winc_syntax::detect("tail.rs")));
        } else {
            winc_backend::fs::write(&path, b"// ").unwrap();
            app.open_path(&path);
            app.run(Command::Insert("行".into()));
        }
        let id = app.editor.active().unwrap().id;
        app.code_tick(Instant::now());
        assert!(
            app.code_fake_sent("acme.a")
                .iter()
                .any(|body| body.contains("winc/documentOpened"))
        );
        app.close_tab(app.editor.active.unwrap());
        app.answer_save_prompt(SaveChoice::Save);
        if first_save {
            app.on_picked(crate::app::Pick::SaveAs(id), Some(dir.join("first.rs")));
        }
        app.code_tick(Instant::now());
        let sent: Vec<_> = app
            .code_fake_sent("acme.a")
            .into_iter()
            .filter(|s| s.contains("winc/document"))
            .collect();
        assert_eq!(sent.len(), 3, "{sent:?}");
        assert!(sent[0].contains("winc/documentChanged") && sent[0].contains("\\n"));
        assert!(sent[1].contains("winc/documentSaved"));
        assert!(sent[2].contains("winc/documentClosed"));
        let revision = |s: &str| {
            Json::parse(s)
                .unwrap()
                .get("params")
                .unwrap()
                .get("revision")
                .unwrap()
                .clone()
        };
        assert_eq!(revision(&sent[0]), revision(&sent[1]));
    }

    let mut ids = Vec::new();
    for name in ["one.rs", "two.rs", "three.rs"] {
        let path = dir.join(name);
        winc_backend::fs::write(&path, format!("{}// 尾", "// 文本\n".repeat(24)).as_bytes())
            .unwrap();
        app.open_path(&path);
        app.run(Command::Insert("行".into()));
        ids.push(app.editor.active().unwrap().id);
    }
    app.code_tick(Instant::now());
    app.code_fake_sent("acme.a");
    app.close_tabs(ids.clone());
    app.answer_save_prompt(SaveChoice::Save);
    app.code_tick(Instant::now());
    let sent = app.code_fake_sent("acme.a");
    for id in ids {
        let messages: Vec<_> = sent
            .iter()
            .filter_map(|body| Json::parse(body))
            .filter(|msg| {
                msg.get("params").and_then(|p| p.get("document"))
                    == Some(&Json::Number(id.0 as f64))
            })
            .collect();
        let methods: Vec<_> = messages
            .iter()
            .filter_map(|m| m.get("method")?.as_str())
            .collect();
        assert_eq!(
            methods,
            [
                "winc/documentChanged",
                "winc/documentSaved",
                "winc/documentClosed"
            ]
        );
        assert!(messages[0].get("params").unwrap().get("changes").is_some());
    }
    delete_for_test(&dir).unwrap();
}

/// 文件号随原子保存改变。关闭后仍须按保存顺序投递每个已订阅版本的正文。
#[test]
fn workspace_subscription_follows_consecutive_saves() {
    use std::time::{Duration, Instant};
    let dir = sample_folder("plugin-consecutive-saves");
    let (mut app, _, _) = editor_with_plugin(&dir);
    app.code_fake_documents("acme.a", &["rust"]);
    app.code_fake_grants("acme.a", &[winc_config::plugin::Permission::WorkspaceFiles]);
    let through = |app: &mut App, last: &str| {
        let until = Instant::now() + Duration::from_secs(5);
        let mut events = Vec::new();
        loop {
            app.code_tick(Instant::now());
            for body in app.code_fake_sent("acme.a") {
                let message = Json::parse(&body).unwrap();
                let Some(method) = message.get("method").and_then(Json::as_str) else {
                    continue;
                };
                if let Some(name) = method.strip_prefix("winc/document") {
                    let version = message
                        .get("params")
                        .unwrap()
                        .get("revision")
                        .and_then(Json::as_number);
                    events.push((name.to_owned(), version));
                    if name == last {
                        return events;
                    }
                }
            }
            assert!(Instant::now() < until, "{events:?}");
            std::thread::sleep(Duration::from_millis(1));
        }
    };
    through(&mut app, "Opened");
    let mut expected = Vec::new();
    for value in ["x", "y"] {
        app.run(Command::Insert(value.into()));
        app.save_active();
        app.wait_for_saves();
        let version = Some(app.editor.active().unwrap().revision as f64);
        expected.extend([
            ("Changed".to_owned(), version),
            ("Saved".to_owned(), version),
        ]);
    }
    app.close_tab(app.editor.active.unwrap());
    expected.push(("Closed".to_owned(), None));
    assert_eq!(through(&mut app, "Closed"), expected);
    delete_for_test(&dir).unwrap();
}

/// 插件打开页面不会更新操作许可，切换标签也不会改变编辑许可的目标。
#[test]
fn page_navigation_cannot_renew_or_redirect_grants() {
    let dir = sample_folder("settings-plugin-grant-origin");
    let (mut app, document, revision) = editor_with_plugin(&dir);
    app.code_fake_file_page("acme.a", "outline", &["*.txt"]);
    let open = |name: &str| {
        let params = Json::object([("path", text(name))]);
        Json::object([
            ("jsonrpc", text("2.0")),
            ("method", text("winc/openFile")),
            ("params", params),
        ])
        .compact()
    };
    app.code_interacted("acme.a");
    app.code_message("acme.a", &open("a.txt"));
    let page = app.editor.active().unwrap().id;
    assert!(app.plugin_page(page).is_some());
    app.code_message("acme.a", &open("short.rs"));
    assert_eq!(app.editor.active().unwrap().id, page);
    app.open_text_path(&dir.join("a.txt"));
    let other = app.editor.active().unwrap();
    let apply = |document: Json, revision| {
        let params = Json::object([
            ("document", document),
            ("revision", Json::Number(revision)),
            ("edits", Json::Array(vec![edit(1.0, 1.0, 1.0, "x")])),
        ]);
        request(text("edit"), "winc/applyEdit", params)
    };
    let wrong = apply(Json::Number(other.id.0 as f64), other.revision as f64);
    app.code_message("acme.a", &wrong);
    assert_eq!(
        last_reply(&mut app).get("error").unwrap().get("code"),
        Some(&Json::Number(-32004.0))
    );
    app.code_message("acme.a", &apply(document, revision));
    assert!(last_reply(&mut app).get("result").is_some());
    delete_for_test(&dir).unwrap();
}

/// `winc/editorKey` 只发给获准读取按键的插件的进程。
#[test]
fn editor_keys_reach_only_granted_processes() {
    use winc_config::plugin::Permission;
    use winit::keyboard::{Key, KeyCode, PhysicalKey};
    let dir = sample_folder("settings-plugin-code-editor-key");
    let mut app = app_with(&dir, false);
    app.config.plugins_enabled = Some(true);
    app.receive_plugins(Some(Arc::new(PluginCatalog::load(
        dir.join("plugins"),
        &[],
        || true,
    ))));
    app.code_fake_grants("acme.a", &[Permission::Keys]);
    app.code_fake_grants("acme.b", &[Permission::AllFiles]);
    app.open_path(&dir.join("short.rs"));
    app.code_fake_start("acme.a", "python3 main.py");
    app.code_fake_start("acme.b", "python3 main.py");
    app.code_subscriptions();
    app.focus = crate::app::Focus::Editor;
    let keys = |app: &mut App, plugin: &str| {
        (app.code_fake_sent(plugin).iter())
            .filter(|body| body.contains("winc/editorKey"))
            .count()
    };
    keys(&mut app, "acme.a");
    keys(&mut app, "acme.b");
    app.code_editor_key(
        &Key::Character("x".into()),
        PhysicalKey::Code(KeyCode::KeyX),
        false,
    );
    assert_eq!(keys(&mut app, "acme.a"), 1);
    assert_eq!(keys(&mut app, "acme.b"), 0);
    app.pointer.modifiers =
        winit::keyboard::ModifiersState::CONTROL | winit::keyboard::ModifiersState::ALT;
    app.code_editor_key(
        &Key::Character("@".into()),
        PhysicalKey::Code(KeyCode::KeyQ),
        true,
    );
    let sent = app.code_fake_sent("acme.a");
    assert!(
        sent.iter()
            .any(|body| body.contains("winc/editorKey") && body.contains("\"modifiers\":[]"))
    );
    delete_for_test(&dir).unwrap();
}

/// `winc/runCommand` 只为获准 `commands` 的插件执行命令，且不执行插件不能执行的命令。
#[test]
fn run_command_needs_the_grant_and_refuses_listed_commands() {
    use winc_config::plugin::Permission;
    let dir = sample_folder("settings-plugin-code-run-command");
    let mut app = app_with(&dir, false);
    app.config.plugins_enabled = Some(true);
    app.receive_plugins(Some(Arc::new(PluginCatalog::load(
        dir.join("plugins"),
        &[],
        || true,
    ))));
    app.code_fake_grants("acme.a", &[Permission::Commands]);
    app.code_fake_grants("acme.b", &[Permission::AllFiles]);
    app.open_path(&dir.join("short.rs"));
    app.code_fake_start("acme.a", "python3 main.py");
    app.code_fake_start("acme.b", "python3 main.py");
    let run = |command| {
        let params = Json::object([("command", text(command))]);
        request(text("run"), "winc/runCommand", params)
    };
    let code = |app: &mut App, plugin: &str| {
        let sent = app.code_fake_sent(plugin);
        let reply = Json::parse(sent.last().expect("the plugin must receive a reply")).unwrap();
        reply
            .get("error")
            .and_then(|error| error.get("code"))
            .cloned()
    };
    app.code_message("acme.b", &run("toggleWordWrap"));
    assert_eq!(code(&mut app, "acme.b"), Some(Json::Number(-32010.0)));
    app.code_message("acme.a", &run("newCodePlugin"));
    assert_eq!(code(&mut app, "acme.a"), Some(Json::Number(-32602.0)));

    // Real winc/sendKeys guard checks: Vim mode enabled, clip/ex/format/prompt blocked.
    app.config.vim_enabled = Some(true);
    app.vim_apply_config();
    app.focus = crate::app::Focus::Editor;
    app.vim_sync();
    let before = app.editor.active().unwrap().text().substring(0, 200);
    app.clipboard.set_text("SECRET_CLIP".into(), false);
    let send_keys = |keys: &str| {
        request(
            text("keys"),
            "winc/sendKeys",
            Json::object([("keys", text(keys))]),
        )
    };
    app.code_message("acme.a", &send_keys(":w<CR>:q!<CR>"));
    app.code_message("acme.a", &send_keys("\"+p=="));
    assert_eq!(
        app.editor.active().unwrap().text().substring(0, 200),
        before
    );
    app.code_message("acme.a", &send_keys(":"));
    assert_eq!(app.focus, crate::app::Focus::Editor);
    assert!(!app.vim_prompt_active());
    // Macro Ex bypass must not execute `:set` or leave edits behind.
    app.code_message("acme.a", &send_keys("o:set cb=unnamed<Esc>\"ayyu@a"));
    assert_eq!(
        app.editor.active().unwrap().text().substring(0, 200),
        before
    );
    assert_eq!(app.focus, crate::app::Focus::Editor);
    assert!(!app.vim_prompt_active());
    // Foreign user registers (`""`, `"0`) must not be readable from `winc/sendKeys`.
    app.vim_feed("yy");
    app.code_message("acme.a", &send_keys("\"\"p\"0p"));
    assert_eq!(
        app.editor.active().unwrap().text().substring(0, 200),
        before
    );
    // 用户未完成的按键不与插件的按键拼成命令，失败的按键之后不再执行，用户的宏记录不受影响。
    app.vim_feed("jd");
    app.code_message("acme.a", &send_keys("gg"));
    app.code_message("acme.a", &send_keys(":%d<CR>"));
    app.vim_feed("qa");
    app.code_message("acme.a", &send_keys("jq"));
    app.vim_feed("q@a");
    assert_eq!(
        app.editor.active().unwrap().text().substring(0, 200),
        before
    );
    // Focus stays on a plugin page when `winc/sendKeys` runs from it.
    app.focus = crate::app::Focus::PanelPage;
    app.code_message("acme.a", &send_keys("j"));
    assert_eq!(app.focus, crate::app::Focus::PanelPage);
    delete_for_test(&dir).unwrap();
}

/// `winc/setSelection` 需要 `commands` 权限和插件读到的版本号，用户在别处输入时不移动光标。
/// 设置之后 `winc/getEditor` 给出同样的选区，主选区和方向不变，重叠的选区合并。
/// 用户未完成的 Vim 命令不作用于插件设置的位置。
#[test]
fn set_selection_round_trips_and_only_moves_the_caret_when_commands_may_run() {
    use crate::app::Focus;
    use winc_config::plugin::Permission;
    let dir = sample_folder("settings-plugin-set-selection");
    let (mut app, document, revision) = editor_with_plugin(&dir);
    let at = |line: f64, column: f64| {
        Json::object([
            ("line", Json::Number(line)),
            ("column", Json::Number(column)),
        ])
    };
    let range = |start: Json, end: Json, reversed| {
        Json::object([
            ("start", start),
            ("end", end),
            ("reversed", Json::Bool(reversed)),
        ])
    };
    let main = range(at(2.0, 5.0), at(2.0, 12.0), true);
    let other = range(at(1.0, 1.0), at(1.0, 3.0), false);
    let wanted = Json::Array(vec![main.clone(), other.clone()]);
    let set = |revision: f64, selections: Json| {
        let params = Json::object([
            ("document", document.clone()),
            ("revision", Json::Number(revision)),
            ("selections", selections),
        ]);
        request(text("set"), "winc/setSelection", params)
    };
    let code = |app: &mut App| {
        let reply = last_reply(app);
        reply.get("error").and_then(|e| e.get("code")?.as_number())
    };
    let applied = |app: &mut App| {
        let reply = last_reply(app);
        reply
            .get("result")
            .and_then(|r| r.get("applied")?.as_bool())
    };
    let caret = app.editor.active().unwrap().selection;
    app.focus = Focus::Editor;

    app.code_message("acme.a", &set(revision, wanted.clone()));
    assert_eq!(code(&mut app), Some(-32010.0));
    app.code_fake_grants("acme.a", &[Permission::AllFiles, Permission::Commands]);
    app.code_message("acme.a", &set(revision + 1.0, wanted.clone()));
    assert_eq!(code(&mut app), Some(-32002.0));
    let outside = Json::Array(vec![range(at(1.0, 1.0), at(9.0, 1.0), false)]);
    app.code_message("acme.a", &set(revision, outside));
    assert_eq!(code(&mut app), Some(-32602.0));
    app.focus = Focus::Terminal;
    app.code_message("acme.a", &set(revision, wanted.clone()));
    assert_eq!(applied(&mut app), Some(false));
    assert_eq!(app.editor.active().unwrap().selection, caret);

    app.focus = Focus::PanelPage;
    let inner = range(at(2.0, 6.0), at(2.0, 8.0), false);
    let overlapping = Json::Array(vec![main, other, inner]);
    app.code_message("acme.a", &set(revision, overlapping));
    assert_eq!(applied(&mut app), Some(true));
    assert_eq!(app.focus, Focus::PanelPage);
    app.code_message(
        "acme.a",
        &request(text("read"), "winc/getEditor", Json::Null),
    );
    let reply = last_reply(&mut app);
    let selections = reply.get("result").and_then(|r| r.get("selections"));
    assert_eq!(selections, Some(&wanted));

    app.config.vim_enabled = Some(true);
    app.vim_apply_config();
    app.focus = Focus::Editor;
    let point = |line| Json::Array(vec![range(at(line, 1.0), at(line, 1.0), false)]);
    app.code_message("acme.a", &set(revision, point(1.0)));
    let before = whole_text(&app);
    app.vim_feed("d");
    app.code_message("acme.a", &set(revision, point(2.0)));
    app.vim_feed("d");
    assert_eq!(whole_text(&app), before);

    // 仅在背景窗格打开的文档被 `winc/setSelection` 设置选区后，单次光标撤销（⌘U）应直接回到原位置。
    app.config.vim_enabled = Some(false);
    app.vim_apply_config();
    app.run_action(winc_keymap::Action::SplitRight);
    let bg_pane = app.background_panes()[0];
    let other_file = dir.join("other.txt");
    std::fs::write(&other_file, "other\n").unwrap();
    app.open_path(&other_file);
    app.editor.close(0);
    let before_bg = app.with_pane(bg_pane, |app| app.editor.active().unwrap().selection);
    app.code_message("acme.a", &set(revision, point(3.0)));
    assert_eq!(applied(&mut app), Some(true));
    let (after_bg, undone_once) = app.with_pane(bg_pane, |app| {
        let after = app.editor.active().unwrap().selection;
        let doc = app.editor.active_mut().unwrap();
        assert!(doc.undo_cursors());
        (after, doc.selection)
    });
    assert_ne!(after_bg, before_bg);
    assert_eq!(undone_once, before_bg);
    delete_for_test(&dir).unwrap();
}

/// 当前文档在 `.git` 目录内时，插件的命令不能修改它。
#[test]
fn commands_leave_documents_in_the_git_folder_alone() {
    use winc_config::plugin::Permission;
    let dir = sample_folder("settings-plugin-command-git");
    let (mut app, ..) = editor_with_plugin(&dir);
    app.code_fake_grants("acme.a", &[Permission::AllFiles, Permission::Commands]);
    let file = dir.join(".git/COMMIT_EDITMSG");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "one\ntwo\n").unwrap();
    app.open_path(&file);
    app.focus = crate::app::Focus::Editor;
    let params = Json::object([("command", text("deleteLine"))]);
    app.code_message(
        "acme.a",
        &request(Json::Number(1.0), "winc/runCommand", params),
    );
    let ran = last_reply(&mut app)
        .get("result")
        .and_then(|r| r.get("ran").cloned());
    assert_eq!(ran, Some(Json::Bool(false)));
    assert_eq!(whole_text(&app), "one\ntwo\n");
    delete_for_test(&dir).unwrap();
}

/// 只有 `file` 权限或没有用户操作时，插件不能用 `winc/openFolder` 换工作区。
#[test]
fn open_folder_needs_unlimited_files_and_an_interaction() {
    use winc_config::plugin::Permission;
    let dir = sample_folder("settings-plugin-open-folder");
    let other = sample_folder("settings-plugin-open-folder-other");
    let (mut app, ..) = editor_with_plugin(&dir);
    let params = Json::object([("path", text(other.to_str().unwrap()))]);
    let open = request(Json::Number(1.0), "winc/openFolder", params);
    let root = |app: &App| app.editor.root().unwrap().to_path_buf();
    let first = root(&app);
    for (grant, code) in [
        (Permission::AllFiles, -32004.0),
        (Permission::WorkspaceFiles, -32010.0),
    ] {
        app.code_fake_grants("acme.a", &[grant]);
        app.code_message("acme.a", &open);
        let error = last_reply(&mut app).get("error").cloned().unwrap();
        assert_eq!(error.get("code"), Some(&Json::Number(code)));
        app.code_interacted("acme.a");
    }
    assert_eq!(root(&app), first);
    app.code_fake_grants("acme.a", &[Permission::AllFiles]);
    app.code_message("acme.a", &open);
    assert!(winc_editor::same_folder(&root(&app), &other));
    delete_for_test(&dir).unwrap();
    delete_for_test(&other).unwrap();
}

/// `winc/applyEdit` 在 CRLF 文档中统一插入 CRLF；无近期用户操作时 `winc/showPick` 和
/// `winc/showDiff` 均统一返回 `-32004`。
#[test]
fn apply_edit_normalizes_crlf_and_interaction_errors_use_32004() {
    let dir = sample_folder("settings-plugin-crlf-and-32004");
    winc_backend::fs::write(dir.join("crlf.txt"), b"one\r\ntwo\r\n").unwrap();
    let mut app = app_with_plugin(&dir);
    app.code_fake_grants("acme.a", &[winc_config::plugin::Permission::AllFiles]);
    app.open_path(&dir.join("crlf.txt"));
    let pick = Json::object([
        ("title", text("Pick")),
        (
            "items",
            Json::Array(vec![Json::object([("label", text("a"))])]),
        ),
    ]);
    app.code_message("acme.a", &request(text("pick"), "winc/showPick", pick));
    assert_eq!(
        last_reply(&mut app)
            .get("error")
            .and_then(|e| e.get("code")),
        Some(&Json::Number(-32004.0))
    );

    let diff = Json::object([
        (
            "left",
            Json::object([("title", text("L")), ("text", text("a"))]),
        ),
        (
            "right",
            Json::object([("title", text("R")), ("text", text("b"))]),
        ),
    ]);
    app.code_message("acme.a", &request(text("diff"), "winc/showDiff", diff));
    assert_eq!(
        last_reply(&mut app)
            .get("error")
            .and_then(|e| e.get("code")),
        Some(&Json::Number(-32004.0))
    );

    let doc = app.editor.active().unwrap();
    assert_eq!(doc.line_ending, winc_core::LineEnding::CrLf);
    let (id, rev) = (doc.id.0 as f64, doc.revision as f64);
    let no_grant_edit = Json::object([
        ("document", Json::Number(id)),
        ("revision", Json::Number(rev)),
        ("edits", Json::Array(vec![edit(1.0, 1.0, 1.0, "x")])),
    ]);
    app.code_message(
        "acme.a",
        &request(text("no-grant"), "winc/applyEdit", no_grant_edit),
    );
    assert_eq!(
        last_reply(&mut app)
            .get("error")
            .and_then(|e| e.get("code")),
        Some(&Json::Number(-32004.0))
    );
    let (id, rev) = (Json::Number(id), Json::Number(rev));
    app.code_interacted("acme.a");
    let params = Json::object([
        ("document", id),
        ("revision", rev),
        ("edits", Json::Array(vec![edit(1.0, 4.0, 4.0, "\nmid")])),
    ]);
    app.code_message("acme.a", &request(text("crlf"), "winc/applyEdit", params));
    let reply = last_reply(&mut app);
    assert!(reply.get("result").is_some(), "{}", reply.compact());
    assert_eq!(whole_text(&app), "one\r\nmid\r\ntwo\r\n");
    delete_for_test(&dir).unwrap();
}
