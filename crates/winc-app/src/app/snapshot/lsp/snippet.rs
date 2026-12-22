use super::interactive::{attach, text};
use super::*;
use winc_editor::Command;
use winit::keyboard::{Key, NamedKey};

fn fixture(name: &str, item: &str, resolved: Option<&str>) -> (App, PathBuf, PathBuf) {
    let (app, dir, key, trace) = server_app(name, false);
    let mut script = String::new();
    for line in SERVER.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("reply '{\"isIncomplete\":false,\"items\":[{\"label\":\"mainland\"")
        {
            script.push_str(&format!("            reply '[{item}]'\n"));
        } else if let Some(resolved) = resolved
            && trimmed.starts_with("reply '{\"label\":\"mainland\",\"documentation\":")
        {
            script.push_str(&format!("            reply '{resolved}'\n"));
        } else {
            script.push_str(line);
            script.push('\n');
        }
    }
    winc_backend::testing::write_script(&key.program, &script);
    (attach(app, key), dir, trace)
}

fn accept(app: &mut App) {
    app.show_lsp_completion();
    wait_for(app, |app| app.preview.markdown.suggest.hits.len() == 1);
    paint(app);
    assert!(app.suggest_key(&Key::Named(NamedKey::Tab)));
}

#[test]
fn snippet_lsp_text_edit_and_import_share_an_undo_step() {
    let item = r#"{"label":"mainland","insertTextFormat":2,
        "textEdit":{"range":{"start":{"line":0,"character":3},"end":{"line":0,"character":9}},
                    "newText":"mainland(${1:route})$0"},
        "additionalTextEdits":[{"range":{"start":{"line":0,"character":0},
                                        "end":{"line":0,"character":0}},"newText":"// imported\n"}]}"#
        .lines().map(str::trim).collect::<String>();
    let (mut app, dir, _) = fixture("lsp-snippet-edit", &item, None);
    let before = text(&app);
    accept(&mut app);
    assert!(text(&app).starts_with("// imported\nfn mainland(route) {"));
    let doc = app.editor.active().unwrap();
    assert_eq!(
        doc.text_range(doc.selection.from(), doc.selection.to())
            .as_deref(),
        Some("route")
    );
    assert!(app.snippet.is_some());
    app.run(Command::Undo);
    app.relayout();
    assert_eq!(text(&app), before);
    assert!(app.snippet.is_none());
    finish_server_fixture(app, dir);
}

#[test]
fn snippet_lsp_inserts_before_resolve_and_adds_late_imports() {
    let resolved = r#"{"label":"mainland","additionalTextEdits":[{"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":0}},"newText":"// imported\n"}]}"#;
    // 单个制表位时应答到达前继续输入；镜像制表位时应答不改变各光标选中的文字。
    for (name, snippet, typed, expected) in [
        ("typed", "mainland(${1:a})", true, "fn mainland(x)"),
        ("mirror", "mainland(${1:a}, $1)", false, "fn mainland(a, a)"),
    ] {
        let item = format!(
            r#"{{"label":"mainland","insertTextFormat":2,"insertText":"{snippet}","data":9}}"#
        );
        let (mut app, dir, _) = fixture(&format!("lsp-snippet-{name}"), &item, Some(resolved));
        accept(&mut app);
        assert!(text(&app).starts_with("fn mainland("), "{name}");
        if typed {
            app.run(Command::Insert("x".into()));
        }
        wait_for(&mut app, |app| text(app).starts_with("// imported\n"));
        assert!(text(&app).contains(expected), "{name}: {}", text(&app));
        let doc = app.editor.active().unwrap();
        assert_eq!(doc.extra_selections().len(), usize::from(!typed), "{name}");
        assert!(app.snippet.is_some(), "{name}");
        finish_server_fixture(app, dir);
    }
}

/// 服务器声明的命令在补全与附加修改之后发送；撤销补全后不再发送。
#[test]
fn resolved_completion_commands_require_a_declaration_and_current_edit() {
    let edit = r#""textEdit":{"range":{"start":{"line":0,"character":3},"end":{"line":0,"character":7}},"newText":"mainland"}"#;
    // 候选在补充应答处理之后执行命令。
    for (name, command, undo, sent) in [
        ("resolved", "sample.fix", false, true),
        ("client", "editor.action.triggerSuggest", false, false),
        ("undo", "sample.fix", true, false),
    ] {
        let item = format!(
            r#"{{"label":"mainland","kind":3,{edit},"data":1,"command":{{"title":"Apply","command":"{command}","arguments":[1]}}}}"#,
        );
        let resolved = undo.then_some(r#"{"label":"mainland","documentation":"Mainland"}"#);
        let (mut app, dir, trace) = fixture(&format!("lsp-command-{name}"), &item, resolved);
        let before = text(&app);
        accept(&mut app);
        if undo {
            assert_ne!(text(&app), before);
            app.run(Command::Undo);
            assert_eq!(text(&app), before);
            // 服务器按顺序答复；下一份候选到达表示此前的 resolve 应答已处理。
            app.show_lsp_completion();
            wait_for(&mut app, |app| app.preview.markdown.suggest.hits.len() == 1);
        } else if sent {
            wait_for(&mut app, |_| {
                methods(&trace)
                    .iter()
                    .any(|m| m == "workspace/executeCommand")
            });
        } else {
            wait_for(&mut app, |app| text(app).starts_with("// imported\n"));
        }
        app.stop_all_lsp();
        wait_for(&mut app, |app| !app.lsp_running());
        let methods = methods(&trace);
        let position = |method: &str| methods.iter().position(|m| m == method);
        assert!(position("completionItem/resolve").is_some(), "{name}");
        assert_eq!(
            position("workspace/executeCommand").is_some(),
            sent,
            "{name}"
        );
        if sent {
            assert!(
                position("textDocument/didChange") < position("workspace/executeCommand"),
                "{name}"
            );
        }
        drop(app);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn equivalent_command_forms_request_completion_once() {
    use winc_config::{Config, Json};

    let (mut app, dir, key, trace) = server_app("lsp-completion-command-forms", false);
    let line = app.config.lsp_commands["rust"][0].line.clone();
    let argv = winc_config::split_tool_command(&line, None).unwrap();
    let structured = Json::object([
        ("command", Json::String(argv[0].clone())),
        (
            "args",
            Json::Array(argv[1..].iter().cloned().map(Json::String).collect()),
        ),
    ]);
    let text = format!(
        r#"{{"lsp":{{"commands":{{"rust":[{},{}]}}}}}}"#,
        Json::String(line).compact(),
        structured.compact()
    );
    app.config.lsp_commands = Config::parse(&text).0.lsp_commands;
    next_run(&mut app);
    let id = app.editor.active().unwrap().id;
    app.probe_lsp(id, false);
    let mut app = attach(app, key);
    app.show_lsp_completion();
    wait_for(&mut app, |app| {
        !app.preview.markdown.suggest.hits.is_empty()
    });
    assert_eq!(
        methods(&trace)
            .iter()
            .filter(|m| m.as_str() == "textDocument/completion")
            .count(),
        1
    );
    finish_server_fixture(app, dir);
}

/// 候选的筛选文字与其编辑范围起点到光标之间的文字比较，范围可以越过点号和连字符。
#[test]
fn completion_filter_starts_at_the_item_edit_range() {
    let range = |end: usize| {
        format!(r#"{{"start":{{"line":0,"character":0}},"end":{{"line":0,"character":{end}}}}}"#)
    };
    let dot = format!(
        r#"{{"label":"log","filterText":".log","textEdit":{{"range":{},"newText":".log"}}}}"#,
        range(1)
    );
    let dash = format!(
        r#"{{"label":"v-if","textEdit":{{"range":{},"newText":"v-if"}}}}"#,
        range(3)
    );
    for (name, item, typed, then) in [("dot", dot, ".", Some("l")), ("dash", dash, "v-i", None)] {
        let (mut app, dir, _) = fixture(&format!("lsp-filter-{name}"), &item, None);
        app.jump_to(0, 0, 0);
        app.run(Command::Insert(typed.into()));
        app.show_lsp_completion();
        wait_for(&mut app, |app| app.preview.markdown.suggest.hits.len() == 1);
        if let Some(more) = then {
            app.run(Command::Insert(more.into()));
            app.lsp_feature_tick(Instant::now());
            assert_eq!(app.preview.markdown.suggest.hits.len(), 1, "{name}");
        }
        finish_server_fixture(app, dir);
    }
}

#[test]
fn tab_prefers_the_current_snippet_unless_a_server_item_was_selected() {
    let (mut app, dir, _) = fixture("snippet-tab-selection", r#"{"label":"mainland"}"#, None);
    std::fs::create_dir_all(dir.join("snippets")).unwrap();
    std::fs::write(
        dir.join("snippets/rust.json"),
        r#"{ "Entry": { "prefix": "main", "body": "entry" } }"#,
    )
    .unwrap();
    app.store.config_path = Some(dir.join("config.json"));
    app.config.plugins_enabled = Some(true);
    app.receive_plugins(None);
    for (manual, expected) in [(false, "fn entry()"), (true, "fn mainland()")] {
        app.show_lsp_completion();
        wait_for(&mut app, |app| app.preview.markdown.suggest.hits.len() == 2);
        paint(&mut app);
        if manual {
            app.show_lsp_completion();
            assert!(app.suggest_key(&Key::Named(NamedKey::ArrowDown)));
            // 测试服务器依次应答，悬停结果到达时前一轮补全已处理。
            app.show_lsp_hover();
            wait_for(&mut app, |app| app.lsp_hover_card().is_some());
        }
        assert!(app.suggest_key(&Key::Named(NamedKey::Tab)));
        assert!(text(&app).starts_with(expected), "{}", text(&app));
        app.run(Command::Undo);
    }
    finish_server_fixture(app, dir);
}
