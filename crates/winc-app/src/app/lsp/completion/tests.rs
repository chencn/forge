use super::*;

#[test]
fn parameters_stay_by_the_name_and_types_go_to_the_right() {
    let cases = [
        // (labelDetails.detail, description, 名称旁, 靠右)
        (" any", None, "", "any"),
        ("(ctx Context) error", None, "(ctx Context)", "error"),
        ("() (int, error)", None, "()", "(int, error)"),
        ("[T any](x T) T", None, "[T any](x T)", "T"),
        (
            "<F: Fn() -> u8>(f: F): u8",
            None,
            "<F: Fn() -> u8>(f: F)",
            "u8",
        ),
        ("[]func() error", None, "", "[]func() error"),
        (
            "(alias Map) (use a::B)",
            None,
            " (alias Map) (use a::B)",
            "",
        ),
        (" = 5", Some("u8"), " = 5", "u8"),
        (" *Logger", Some("go.uber.org/zap"), "", "go.uber.org/zap"),
    ];
    for (sent, description, left, right) in cases {
        let details = CompletionLabelDetails {
            detail: Some(sent.into()),
            description: description.map(Into::into),
        };
        let shown = row_texts(Some(&details), None);
        assert_eq!((&*shown.0, &*shown.1), (left, right), "{sent:?}");
    }
}

/// 指令候选的属性值占位符只在标记语言中去掉，光标落在引号中。
#[test]
fn an_attribute_placeholder_is_dropped_only_in_markup() {
    let insert = |file| without_placeholder("v-if=\"$1\"".into(), winc_syntax::detect(file));
    assert_eq!(insert("a.vue"), ("v-if=\"\"".into(), 6));
    assert_eq!(insert("a.sh"), ("v-if=\"$1\"".into(), 9));
}

#[test]
fn map_through_keeps_moves_or_drops_ranges_around_later_edits() {
    let before = Rope::from_str("use a;\nfn mainland() {}\n");
    let now = Rope::from_str("use a;\nfn mainland(é) {}\n");
    // 插入的「é」占 2 个字节、1 个字符。
    let edit = ByteEdit {
        old: 19..19,
        new: 19..21,
    };
    let edits = [edit];
    assert_eq!(map_through(&before, &now, &edits, 0..0), Some(0..0));
    assert_eq!(map_through(&before, &now, &edits, 20..22), Some(21..23));
    assert_eq!(map_through(&before, &now, &edits, 18..20), None);
    assert_eq!(map_through(&before, &before, &[], 3..5), Some(3..5));
    assert_eq!(map_through(&before, &before, &[], 3..99), None);
}

/// 范围夹在先后两次修改之间时保留：逐次换算，只与某一次修改相交时才放弃。
#[test]
fn map_through_keeps_ranges_between_two_later_edits() {
    let before = Rope::from_str("use a;\nfn main() {}\n");
    // 先在开头插入「x」，再在 `{` 之后插入「y」（位置相对于第一次修改之后的文本）。
    let now = Rope::from_str("xuse a;\nfn main() {y}\n");
    let edits = [
        ByteEdit {
            old: 0..0,
            new: 0..1,
        },
        ByteEdit {
            old: 19..19,
            new: 19..20,
        },
    ];
    assert_eq!(map_through(&before, &now, &edits, 6..7), Some(7..8));
    assert_eq!(map_through(&before, &now, &edits, 0..1), Some(1..2));
    assert_eq!(map_through(&before, &now, &edits, 17..19), None);
}

#[test]
fn fuzzy_completion_matches_abbreviations_and_ranks_quality() {
    let score = |q: &str, raw: &str| fuzzy_score(q, &raw.to_lowercase(), raw);
    assert!(score("httr", "HttpRequest").is_some());
    assert!(score("camel", "camelCaseName").is_some());
    assert!(score("xyz", "HttpRequest").is_none());

    // 前缀匹配高于中间子串匹配，词边界（驼峰/下划线）匹配高于零散匹配。
    assert!(score("req", "request").unwrap() > score("req", "HttpRequest").unwrap());
    assert!(score("hr", "HttpRequest").unwrap() > score("hr", "anchor").unwrap());
    assert!(score("fb", "foo_bar").unwrap() > score("fb", "fxxbxx").unwrap());
}

/// 只声明了补全的插件要正在运行并跟踪文档才参与补全：进程尚未启动或已停止时不算声明补全，
/// 也不提供它的触发字符。
#[test]
fn completion_requires_a_plugin_that_follows_the_document() {
    let mut app = App::for_test(
        winc_editor::Editor::default(),
        winc_config::Config::default(),
    );
    app.plugins = Some(Box::default());
    app.new_file();
    app.editor.active_mut().unwrap().set_language("short.rs");
    app.code_fake_documents("acme.a", &["rust"]);
    app.code_fake_completion_with("acme.a", false, &["."]);
    let declared = |app: &App| app.code_completion_declared(app.editor.active().unwrap());
    let triggers = |app: &App| app.code_completion_trigger(app.editor.active().unwrap(), ".");
    assert!(!declared(&app));
    assert!(!triggers(&app));

    app.code_fake_start("acme.a", "python3 main.py");
    app.code_tick(Instant::now());
    assert!(declared(&app));
    assert!(triggers(&app));

    app.code_fake_stop("acme.a");
    assert!(!declared(&app));
    assert!(!triggers(&app));
}

#[test]
fn malformed_keep_is_rejected_without_dropping_server_items() {
    use crate::app::plugins::code::completion::parse_reply;

    let text = Rope::from_str("main");
    for bad in [
        r#"{"result":{"keep":["bad"]}}"#,
        r#"{"result":{"keep":[-1]}}"#,
        r#"{"result":{"keep":[1.5]}}"#,
    ] {
        assert!(parse_reply(bad, &text, (4, 0..4)).is_err(), "{bad}");
    }
    let ok = parse_reply(r#"{"result":{"keep":[0,2]}}"#, &text, (4, 0..4)).unwrap();
    assert_eq!(ok.reply.keep, Some(vec![0, 2]));
}

#[test]
fn fast_plugin_and_transform_chain_survive_continued_identifier_typing() {
    use winc_config::Json;
    use winc_editor::Command;

    let mut app = App::for_test(
        winc_editor::Editor::default(),
        winc_config::Config::default(),
    );
    app.plugins = Some(Box::default());
    app.new_file();
    app.editor.active_mut().unwrap().set_language("short.rs");
    for (name, transform) in [("acme.fast", false), ("acme.tx", true)] {
        app.code_fake_documents(name, &["rust"]);
        app.code_fake_completion(name, transform);
        app.code_fake_start(name, "test");
    }
    app.run(Command::Insert("ma".into()));
    app.code_tick(Instant::now());
    app.code_fake_sent("acme.fast");
    app.code_fake_sent("acme.tx");

    let cursor = app.completion_cursor().unwrap();
    let rope = app.editor.active().unwrap().text().rope().unwrap().clone();
    app.ask_completion_plugins(cursor, &CompletionTrigger::Invoked, true);
    app.lsp.completion.lsp_pending = Some((cursor, rope, true));
    app.lsp.completion.seen = Some(cursor.position());

    let fast_req = app
        .code_fake_sent("acme.fast")
        .into_iter()
        .filter_map(|s| Json::parse(&s))
        .find(|m| m.get("method").and_then(Json::as_str) == Some("winc/completion"))
        .unwrap();
    let fast_id = fast_req.get("id").unwrap().compact();
    app.code_message(
        "acme.fast",
        &format!(
            r#"{{"jsonrpc":"2.0","id":{fast_id},"result":{{"items":[{{"label":"main_alpha"}},{{"label":"main_fast"}}]}}}}"#
        ),
    );
    app.preview.markdown.suggest.selected = 1;

    // 非转换插件先返回后继续输入同一标识符，不应取消在途的首次服务器补全，也不丢失选中项与等待中的转换插件。
    app.run(Command::Insert("i".into()));
    app.lsp_completion_tick(Instant::now());
    assert!(app.lsp.completion.lsp_pending.is_some());
    assert!(app.lsp.completion.plugin.busy());
    app.preview.markdown.suggest.selected = 1;

    let server = ServerKey {
        root: std::path::PathBuf::new(),
        program: std::path::PathBuf::from("fake-ls"),
        args: Vec::new(),
        options: None,
        user_options: None,
        env: Vec::new(),
        overrides: Vec::new(),
        plugin_env: false,
        project: None,
    };
    let lsp_list = Completion {
        incomplete: false,
        items: vec![
            CompletionItem::new("main_lsp".into()),
            CompletionItem::new("map_other".into()),
        ],
    };
    app.lsp_completion_result(vec![(server, PositionEncoding::Utf16, lsp_list)]);

    let tx_req = app
        .code_fake_sent("acme.tx")
        .into_iter()
        .filter_map(|s| Json::parse(&s))
        .find(|m| m.get("method").and_then(Json::as_str) == Some("winc/completion"))
        .unwrap();
    let tx_id = tx_req.get("id").unwrap().compact();

    // 转换链执行期间继续输入同一标识符，转换完成后按新前缀筛选并恢复之前选中的候选。
    app.run(Command::Insert("n".into()));
    app.lsp_completion_tick(Instant::now());
    assert!(app.lsp.completion.plugin.busy());
    app.code_message(
        "acme.tx",
        &format!(
            r#"{{"jsonrpc":"2.0","id":{tx_id},"result":{{"keep":[0],"items":[{{"label":"main_tx"}}]}}}}"#
        ),
    );
    let rows: Vec<_> = (app.preview.markdown.suggest.hits.iter())
        .filter_map(|hit| match hit {
            Hit::LanguageServer(row) => Some(row.label.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(rows, ["main_alpha", "main_fast", "main_lsp", "main_tx"]);
    assert_eq!(app.selected_completion_row().unwrap().0, "main_fast");

    // 主动取消后台刷新或移出标识符时，等待中的转换插件与转换链都必须清理干净。
    let cursor = app.completion_cursor().unwrap();
    app.ask_completion_plugins(cursor, &CompletionTrigger::Invoked, true);
    assert!(app.lsp.completion.plugin.busy());
    app.cancel_completion_refresh();
    app.code_fake_stop("acme.fast");
    app.lsp_completion_plugin_tick(Instant::now());
    assert!(!app.lsp.completion.plugin.busy());

    app.code_fake_start("acme.fast", "test");
    app.code_tick(Instant::now());
    let cursor = app.completion_cursor().unwrap();
    app.ask_completion_plugins(cursor, &CompletionTrigger::Invoked, true);
    app.run(Command::Insert(" ".into()));
    app.lsp_completion_tick(Instant::now());
    assert!(!app.lsp.completion.plugin.busy());
}

#[test]
fn stale_incomplete_lsp_reply_after_backspace_keeps_valid_popup() {
    use winc_editor::Command;

    let mut app = App::for_test(
        winc_editor::Editor::default(),
        winc_config::Config::default(),
    );
    app.plugins = Some(Box::default());
    app.new_file();
    app.editor.active_mut().unwrap().set_language("short.rs");
    app.code_fake_documents("acme.fast", &["rust"]);
    app.code_fake_completion("acme.fast", false);
    app.code_fake_start("acme.fast", "test");
    app.code_tick(Instant::now());
    app.focus = crate::app::Focus::Editor;
    app.run(Command::Insert("fo".into()));

    let server = ServerKey {
        root: std::path::PathBuf::new(),
        program: std::path::PathBuf::from("fake-ls"),
        args: Vec::new(),
        options: None,
        user_options: None,
        env: Vec::new(),
        overrides: Vec::new(),
        plugin_env: false,
        project: None,
    };
    let initial = Completion {
        incomplete: true,
        items: vec![
            CompletionItem::new("foo_one".into()),
            CompletionItem::new("for_two".into()),
        ],
    };
    app.lsp_completion_result(vec![(server.clone(), PositionEncoding::Utf16, initial)]);
    assert!(app.lsp.completion.list.is_some());
    assert!(app.preview.markdown.suggest.at.is_some());

    // 模拟输入 'o' 发起不完整刷新后退格回 "fo"，且旧刷新应答早于 `lsp_completion_tick` 到达。
    app.run(Command::Insert("o".into()));
    let cursor_foo = app.completion_cursor().unwrap();
    let rope_foo = app.editor.active().unwrap().text().rope().unwrap().clone();
    app.lsp.completion.lsp_pending = Some((cursor_foo, rope_foo, false));

    app.run(Command::Backspace { word: false });
    let stale = Completion {
        incomplete: false,
        items: vec![CompletionItem::new("foo_stale".into())],
    };
    app.lsp_completion_result(vec![(server, PositionEncoding::Utf16, stale)]);

    assert!(app.lsp.completion.list.is_some());
    assert!(app.preview.markdown.suggest.at.is_some());
    let rows: Vec<_> = (app.preview.markdown.suggest.hits.iter())
        .filter_map(|hit| match hit {
            Hit::LanguageServer(row) => Some(row.label.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(rows, ["foo_one", "for_two"]);
}

#[test]
fn plugin_only_trigger_character_is_not_clobbered_by_lsp_on_filter() {
    use winc_editor::Command;

    let mut app = App::for_test(
        winc_editor::Editor::default(),
        winc_config::Config::default(),
    );
    app.plugins = Some(Box::default());
    app.new_file();
    app.editor.active_mut().unwrap().set_language("short.rs");
    app.code_fake_documents("acme.at", &["rust"]);
    app.code_fake_completion_with("acme.at", false, &["@"]);
    app.code_fake_start("acme.at", "test");
    app.code_tick(Instant::now());
    app.focus = crate::app::Focus::Editor;

    app.run(Command::Insert("@".into()));
    app.request_completion(CompletionTrigger::Character("@".into()));
    let req = app
        .code_fake_sent("acme.at")
        .into_iter()
        .filter_map(|s| winc_config::Json::parse(&s))
        .find(|m| m.get("method").and_then(winc_config::Json::as_str) == Some("winc/completion"))
        .unwrap();
    let req_id = req.get("id").unwrap().compact();
    app.code_message(
        "acme.at",
        &format!(
            r#"{{"jsonrpc":"2.0","id":{req_id},"result":{{"items":[{{"label":"@param"}}]}}}}"#
        ),
    );
    assert!(app.lsp.completion.skip_lsp);
    assert!(app.lsp.completion.list.as_ref().is_some_and(|l| !l.has_lsp));

    app.run(Command::Insert("p".into()));
    app.lsp_completion_tick(Instant::now());
    assert!(app.lsp.completion.due.is_none());

    app.request_completion(CompletionTrigger::Incomplete);
    assert!(app.lsp.completion.skip_lsp);
    assert!(app.lsp.completion.lsp_pending.is_none());

    app.dismiss_lsp_completion();
    assert!(!app.lsp.completion.skip_lsp);
}

/// 多个光标时，候选写入每个光标处：请求之后继续输入仍换算到正确的位置，前缀不同的光标只插入
/// 不替换，一次撤销全部恢复。
#[test]
fn completion_is_applied_at_every_cursor() {
    use winc_editor::Command;

    let mut app = App::for_test(
        winc_editor::Editor::default(),
        winc_config::Config::default(),
    );
    app.plugins = Some(Box::default());
    app.new_file();
    app.editor.active_mut().unwrap().set_language("short.rs");
    app.code_fake_documents("acme.a", &["rust"]);
    app.code_fake_completion("acme.a", false);
    app.code_fake_start("acme.a", "test");
    app.code_tick(Instant::now());
    app.focus = crate::app::Focus::Editor;
    app.run(Command::Insert("fo\nfo\nx".into()));
    let edit = |from: (usize, usize), to: (usize, usize), text: &str| {
        let position = |(line, character)| winc_lsp::Position { line, character };
        TextEdit {
            range: winc_lsp::Range {
                start: position(from),
                end: position(to),
            },
            new_text: text.into(),
        }
    };
    let text = |app: &App| {
        app.editor
            .active()
            .unwrap()
            .text()
            .rope()
            .unwrap()
            .to_string()
    };

    let seed_list = |app: &mut App, item: CompletionItem| {
        let carets = [2, 5, 7].map(Selection::point).to_vec();
        app.editor.active_mut().unwrap().set_selections(carets, 1);
        let cursor = app.completion_cursor().unwrap();
        let rope = app.editor.active().unwrap().text().rope().unwrap().clone();
        let mut list = List::empty(cursor, rope, 1, false);
        list.items = vec![item];
        list.sources = vec![Source::Plugin("acme.a".into())];
        list.filters = vec!["food".into()];
        list.resolved = vec![false];
        index_filter_starts(&mut list);
        app.lsp.completion.list = Some(list);
        app.lsp.completion.seen = Some(cursor.position());
        cursor
    };

    for (snippet, inserted, expected, heads) in [
        (
            false,
            "food()",
            "use a;\nfood()\nfood()\nxofood()",
            [13, 20, 29],
        ),
        (
            true,
            "food($1)",
            "use a;\nfood()\nfood()\nxofood()",
            [12, 19, 28],
        ),
    ] {
        let mut item = CompletionItem::new("food".into());
        item.text_edit = Some(CompletionEdit::Replace(edit((1, 0), (1, 2), inserted)));
        item.insert_text_format = snippet.then_some(2);
        item.additional_text_edits = vec![edit((0, 0), (0, 0), "use a;\n")];
        let cursor = seed_list(&mut app, item);
        app.ask_completion_plugins(cursor, &CompletionTrigger::Invoked, false);

        app.run(Command::Insert("o".into()));
        let typed = text(&app);
        app.lsp_completion_tick(Instant::now());
        assert_eq!(app.preview.markdown.suggest.hits.len(), 1);
        app.accept_lsp_completion(0);
        assert_eq!(text(&app), expected);
        let (all, primary) = app.editor.active().unwrap().selections();
        assert_eq!(all, heads.map(Selection::point));
        assert_eq!(primary, 1);
        app.run(Command::Undo);
        assert_eq!(text(&app), typed);
        app.run(Command::Undo);
        assert_eq!(text(&app), "fo\nfo\nx");
    }

    // 主光标保持空选区、副光标出现非空选区时，按键前应刷新并收起补全列表。
    seed_list(&mut app, CompletionItem::new("food".into()));
    app.editor.active_mut().unwrap().set_selections(
        vec![
            Selection::new(0, 2),
            Selection::point(5),
            Selection::point(7),
        ],
        1,
    );
    app.refresh_completion_before_key();
    assert!(app.lsp.completion.list.is_none());
}
