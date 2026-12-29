//! 代码插件经 `winc/lspRequest` 使用文档已关联的语言服务器。

use std::sync::Arc;

use winc_config::Json;

use super::interactive::attach;
use super::*;
use crate::app::plugins::PluginCatalog;
use crate::app::plugins::code::messages;

/// 轮询服务器事件，直到插件收到对请求 `id` 的应答。
fn reply_to(app: &mut App, id: f64) -> Json {
    let until = Instant::now() + TIMEOUT;
    loop {
        app.poll_lsp(None);
        app.code_tick(Instant::now());
        let found = app
            .code_fake_sent("acme.a")
            .iter()
            .filter_map(|body| Json::parse(body))
            .find(|message| message.get("id") == Some(&Json::Number(id)));
        if let Some(reply) = found {
            return reply;
        }
        assert!(Instant::now() < until, "no reply to request {id}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// 插件的请求交给文档的服务器，使用 Winc 的文档 URI 而不是插件给出的，服务器收到请求前已有文档
/// 的当前文本，服务器的结果原样交还。
#[test]
fn plugin_requests_reach_the_attached_server_with_the_current_text() {
    let (mut app, dir, key, trace) = server_app("lsp-plugin-request", false);
    app.config.plugins_enabled = Some(true);
    app.receive_plugins(Some(Arc::new(PluginCatalog::load(
        dir.join("plugins"),
        &[],
        || true,
    ))));
    let app = attach(app, key);
    let mut app = app;
    app.code_fake_documents("acme.a", &["rust"]);
    app.code_fake_start("acme.a", "test");
    app.code_tick(Instant::now());
    let doc = app.editor.active().unwrap();
    let document = Json::Number(doc.id.0 as f64);

    app.code_message(
        "acme.a",
        &messages::request(
            Json::Number(1.0),
            "winc/lspServers",
            Json::object([("document", document.clone())]),
        ),
    );
    let servers = reply_to(&mut app, 1.0);
    let listed = servers.get("result").and_then(|r| r.get("servers"));
    let expected = Json::parse(r#"[{"name":"fake-ls","encoding":"utf-16"}]"#).unwrap();
    assert_eq!(listed, Some(&expected), "{servers:?}");

    app.run(winc_editor::Command::Insert("x".into()));
    let revision = app.editor.active().unwrap().revision;
    let position = Json::parse(r#"{"line":0,"character":4}"#).unwrap();
    let elsewhere = Json::parse(r#"{"uri":"file:///elsewhere.rs"}"#).unwrap();
    let params = Json::object([("textDocument", elsewhere), ("position", position.clone())]);
    let body = Json::object([
        ("document", document),
        ("revision", Json::Number(revision as f64)),
        ("method", Json::String("textDocument/hover".into())),
        ("params", params),
    ]);
    app.code_message(
        "acme.a",
        &messages::request(Json::Number(2.0), "winc/lspRequest", body),
    );
    let reply = reply_to(&mut app, 2.0);
    let result = reply.get("result").unwrap();
    assert_eq!(result.get("server"), Some(&Json::String("fake-ls".into())));
    assert_eq!(result.get("encoding"), Some(&Json::String("utf-16".into())));
    let hover = result.get("result").and_then(|r| r.get("contents"));
    let value = hover.and_then(|c| c.get("value")?.as_str());
    assert!(
        value.is_some_and(|v| v.contains("Application entry point")),
        "{reply:?}"
    );

    let uri = winc_lsp::file_uri(&dir.join("short.rs")).unwrap();
    let frames: Vec<_> = std::fs::read_to_string(&trace)
        .unwrap()
        .lines()
        .filter_map(Json::parse)
        .collect();
    let method = |frame: &Json| {
        frame
            .get("method")
            .and_then(Json::as_str)
            .map(str::to_owned)
    };
    let hover_at = frames
        .iter()
        .position(|f| method(f).as_deref() == Some("textDocument/hover"))
        .unwrap();
    let params = frames[hover_at].get("params").unwrap();
    let sent_uri = params
        .get("textDocument")
        .and_then(|t| t.get("uri")?.as_str());
    assert_eq!(sent_uri, Some(uri.as_str()));
    assert_eq!(params.get("position"), Some(&position));
    let changed = frames[..hover_at]
        .iter()
        .rev()
        .find(|f| method(f).as_deref() == Some("textDocument/didChange"))
        .expect("the server must receive the edit before the request");
    assert!(changed.compact().contains('x'));
    finish_server_fixture(app, dir);
}

/// 轮询服务器事件，直到插件收到方法为 `method` 的请求，返回请求的正文。
fn request_to(app: &mut App, method: &str) -> Json {
    let until = Instant::now() + TIMEOUT;
    loop {
        app.poll_lsp(None);
        app.code_tick(Instant::now());
        let found = app
            .code_fake_sent("acme.a")
            .iter()
            .filter_map(|body| Json::parse(body))
            .find(|message| message.get("method").and_then(Json::as_str) == Some(method));
        if let Some(request) = found {
            return request;
        }
        assert!(Instant::now() < until, "no {method} request");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// 转换服务器候选的插件丢弃一个服务器候选并加入自己的候选，接受后按它给出的范围替换，附加修改
/// 与主编辑在同一个撤销单元中。
#[test]
fn plugin_completion_filters_the_servers_items_and_applies_its_own_edits() {
    use super::interactive::text;
    use crate::app::preview::markdown::suggest::Hit;
    use winc_editor::Command;
    use winit::keyboard::{Key, NamedKey};

    let (mut app, dir, key, _) = server_app("lsp-plugin-completion", false);
    app.config.plugins_enabled = Some(true);
    app.receive_plugins(Some(Arc::new(PluginCatalog::load(
        dir.join("plugins"),
        &[],
        || true,
    ))));
    let mut app = attach(app, key);
    app.code_fake_documents("acme.a", &["rust"]);
    app.code_fake_completion("acme.a", true);
    app.code_fake_start("acme.a", "test");
    app.code_tick(Instant::now());
    let before = text(&app);

    app.show_lsp_completion();
    let request = request_to(&mut app, "winc/completion");
    let params = request.get("params").unwrap();
    let sent: Vec<_> = (params.get("items").and_then(Json::as_array).unwrap().iter())
        .filter_map(|item| item.get("label")?.as_str())
        .collect();
    assert_eq!(sent, ["main_other", "mainland"]);
    assert_eq!(params.get("trigger"), Some(&Json::String("invoked".into())));

    let result = Json::parse(
        r#"{"keep":[0],"items":[{"label":"main_vue","documentation":"**vue** item",
        "insertText":"main_vue","range":{"start":{"line":1,"column":4},"end":{"line":1,"column":8}},
        "additionalEdits":[{"range":{"start":{"line":1,"column":1},"end":{"line":1,"column":1}},
        "text":"// vue\n"}]}]}"#,
    )
    .unwrap();
    let reply = Json::object([
        ("jsonrpc", Json::String("2.0".into())),
        ("id", request.get("id").cloned().unwrap()),
        ("result", result),
    ]);
    app.code_message("acme.a", &reply.compact());
    let rows = |app: &App| -> Vec<String> {
        (app.preview.markdown.suggest.hits.iter())
            .filter_map(|hit| match hit {
                Hit::LanguageServer(row) => Some(row.label.clone()),
                _ => None,
            })
            .collect()
    };
    assert_eq!(rows(&app), ["main_other", "main_vue"]);

    paint(&mut app);
    assert!(app.suggest_key(&Key::Named(NamedKey::ArrowDown)));
    assert!(app.suggest_key(&Key::Named(NamedKey::Tab)));
    let expected = format!("// vue\n{}", before.replacen("main", "main_vue", 1));
    assert_eq!(text(&app), expected);
    app.run(Command::Undo);
    app.relayout();
    assert_eq!(text(&app), before);
    finish_server_fixture(app, dir);
}

/// 工作区换掉之后插件取消尚未应答的 `winc/lspRequest`：原请求的凭据已失效，应答按会话丢失
/// 报告，而不是按取消发出。
#[test]
fn cancelling_a_language_request_after_a_workspace_change_reports_the_lost_session() {
    let (mut app, dir, key, _) = server_app("lsp-plugin-cancel", false);
    let other = sample_folder("lsp-plugin-cancel-other");
    app.config.plugins_enabled = Some(true);
    app.receive_plugins(Some(Arc::new(PluginCatalog::load(
        dir.join("plugins"),
        &[],
        || true,
    ))));
    let mut app = attach(app, key);
    app.code_fake_documents("acme.a", &["rust"]);
    app.code_fake_start("acme.a", "test");
    app.code_tick(Instant::now());
    let doc = app.editor.active().unwrap();
    let body = Json::object([
        ("document", Json::Number(doc.id.0 as f64)),
        ("revision", Json::Number(doc.revision as f64)),
        ("method", Json::String("textDocument/hover".into())),
        (
            "params",
            Json::parse(r#"{"textDocument":{},"position":{"line":0,"character":4}}"#).unwrap(),
        ),
    ]);
    app.code_message(
        "acme.a",
        &messages::request(Json::Number(7.0), "winc/lspRequest", body),
    );

    app.editor.workspace.as_mut().unwrap().root = other.clone();
    app.code_watch_host();
    let cancel =
        messages::notification("$/cancelRequest", Json::object([("id", Json::Number(7.0))]));
    app.code_message("acme.a", &cancel);
    let reply = app
        .code_fake_sent("acme.a")
        .iter()
        .filter_map(|body| Json::parse(body))
        .find(|message| message.get("id") == Some(&Json::Number(7.0)))
        .expect("the plugin must receive a reply");
    let code = reply
        .get("error")
        .and_then(|error| error.get("code"))
        .and_then(Json::as_number);
    assert_eq!(code, Some(-32006.0), "{}", reply.compact());
    finish_server_fixture(app, dir);
    delete_for_test(&other).unwrap();
}
