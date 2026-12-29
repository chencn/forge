//! 代码插件报告的问题、机密设置、文件变化通知和项目列表的权限，以及窗口之间的消息。

use std::time::Instant;

use super::*;

fn message(id: Option<f64>, method: &str, params: &str) -> String {
    let id = id.map_or(String::new(), |id| format!(r#""id":{id},"#));
    format!(r#"{{"jsonrpc":"2.0",{id}"method":"{method}","params":{params}}}"#)
}

/// 打开四行的 `notes.rs`，插件 `acme.a` 跟踪它。
fn app_with_document(dir: &Path) -> App {
    let mut app = app_with(dir, false);
    app.config.plugins_enabled = Some(true);
    app.receive_plugins(Some(Arc::new(PluginCatalog::load(
        dir.join("plugins"),
        &[],
        || true,
    ))));
    app.code_fake_documents("acme.a", &["rust"]);
    app.code_fake_start("acme.a", "test");
    let path = dir.join("notes.rs");
    winc_backend::fs::write(&path, b"// a\n// b\n// c\n// d\n").unwrap();
    app.open_path(&path);
    app.code_tick(Instant::now());
    app.code_fake_sent("acme.a");
    app
}

/// 不能报告工作区以外文件的问题。进程停止后，它报告的问题从打开的文档和问题列表中去掉。
#[test]
fn reported_problems_end_with_the_process() {
    let dir = sample_folder("settings-plugin-problems");
    let mut app = app_with_document(&dir);
    app.code_fake_grants("acme.a", &[]);
    let doc = app.editor.active().unwrap();
    let path = Json::String(doc.path.as_ref().unwrap().to_string_lossy().into_owned());
    let params = format!(
        r#"{{"files":[{{"path":{},"items":[{{"start":{{"line":2,"column":1}},"message":"no"}}]}}]}}"#,
        path.compact()
    );
    app.code_message("acme.a", &message(None, "winc/setDiagnostics", &params));
    let shown = |app: &App| {
        let doc = app.editor.active().unwrap();
        (
            doc.diagnostics(0..4).count(),
            app.code_problem_items().count(),
        )
    };
    assert_eq!(shown(&app), (1, 1));
    let in_workspace = Json::String(dir.join("other.rs").to_string_lossy().into_owned());
    let in_workspace_params = format!(
        r#"{{"files":[{{"path":{},"items":[{{"start":{{"line":1,"column":1}},"message":"ok"}}]}}]}}"#,
        in_workspace.compact()
    );
    app.code_message(
        "acme.a",
        &message(None, "winc/setDiagnostics", &in_workspace_params),
    );
    assert_eq!(shown(&app), (1, 2));
    let outside = dir.join("../outside-secret.rs");
    let outside_json = Json::String(outside.to_string_lossy().into_owned());
    let outside_params = format!(
        r#"{{"files":[{{"path":{},"items":[{{"start":{{"line":1,"column":1}},"message":"no"}}]}}]}}"#,
        outside_json.compact()
    );
    app.code_message(
        "acme.a",
        &message(None, "winc/setDiagnostics", &outside_params),
    );
    assert_eq!(shown(&app), (1, 2));
    app.code_fake_stop("acme.a");
    assert_eq!(shown(&app), (0, 0));
    delete_for_test(&dir).unwrap();
}

/// 清单没有声明的机密设置不能读取，没有读取文件的权限时不能得知文件变化。
#[test]
fn secrets_and_file_changes_need_their_grants() {
    let dir = sample_folder("settings-plugin-grants");
    let mut app = app_with_document(&dir);
    app.code_fake_grants("acme.a", &[]);
    app.code_fake_sent("acme.a");
    app.code_message(
        "acme.a",
        &message(Some(1.0), "winc/getSecret", r#"{"key":"token"}"#),
    );
    let watch = message(Some(2.0), "winc/watchFiles", r#"{"patterns":["*"]}"#);
    app.code_message("acme.a", &watch);
    app.code_tick(Instant::now());
    app.code_files_changed(false, &[dir.join("notes.rs")], None);
    let sent = app.code_fake_sent("acme.a");
    let refused = sent.iter().filter(|body| body.contains("-32010")).count();
    assert_eq!(refused, 2, "{sent:?}");
    assert!(
        !sent.iter().any(|body| body.contains("winc/filesChanged")),
        "{sent:?}"
    );
    delete_for_test(&dir).unwrap();
}

/// 项目列表须有 `projects` 权限，获准后不需要文件权限就能打开其中的项目，其他目录仍不能打开。
#[test]
fn listed_projects_open_without_file_access() {
    use winc_config::plugin::Permission;
    let dir = sample_folder("settings-plugin-projects");
    let other = sample_folder("settings-plugin-projects-other");
    let hidden = sample_folder("settings-plugin-projects-hidden");
    let mut app = app_with_document(&dir);
    app.state.remember(&other);
    let error = |app: &mut App| {
        let sent = app.code_fake_sent("acme.a");
        let reply = Json::parse(sent.last().unwrap()).unwrap();
        let error = reply.get("error").and_then(|error| error.get("code"));
        (reply.clone(), error.cloned())
    };
    let list = message(Some(1.0), "winc/getProjects", r#"{"watch":true}"#);
    app.code_message("acme.a", &list);
    assert_eq!(error(&mut app).1, Some(Json::Number(-32010.0)));

    app.code_fake_grants("acme.a", &[Permission::Projects]);
    app.code_message("acme.a", &list);
    let reply = error(&mut app).0;
    let listed = reply
        .get("result")
        .and_then(|r| r.get("projects")?.as_array())
        .is_some_and(|list| {
            list.iter()
                .filter_map(|item| item.get("path")?.as_str())
                .any(|path| winc_editor::same_folder(Path::new(path), &other))
        });
    assert!(listed, "{}", reply.compact());

    let open = |app: &mut App, folder: &Path| {
        let params = Json::object([("path", Json::String(folder.to_str().unwrap().into()))]);
        let body = message(Some(2.0), "winc/openFolder", &params.compact());
        app.code_message("acme.a", &body);
    };
    open(&mut app, &other);
    assert_eq!(error(&mut app).1, Some(Json::Number(-32004.0)));
    app.code_interacted("acme.a");
    open(&mut app, &hidden);
    assert_eq!(error(&mut app).1, Some(Json::Number(-32010.0)));

    app.state.set_recent_pinned(&other, true);
    app.code_tick(Instant::now() + std::time::Duration::from_secs(1));
    let sent = app.code_fake_sent("acme.a").join("");
    assert!(sent.contains("winc/projectsChanged"), "{sent}");
    app.code_interacted("acme.a");
    open(&mut app, &other);
    assert!(
        app.editor
            .root()
            .is_some_and(|root| winc_editor::same_folder(root, &other))
    );
    for dir in [dir, other, hidden] {
        delete_for_test(&dir).unwrap();
    }
}

/// 消息只送到其他窗口中同一插件的进程，指定窗口时只送到那个窗口。
#[test]
fn plugin_messages_reach_the_same_plugin_in_other_windows() {
    let dirs = ["a", "b", "c"].map(|n| sample_folder(&format!("settings-plugin-messages-{n}")));
    let mut winc = crate::winc::Winc::new(None, None);
    let keys = [0, 1, 2].map(|i| winc.add_detached(app_with_document(&dirs[i])));
    winc.app(keys[2]).code_fake_start("acme.b", "test");
    let mut post = |params: &str| {
        let body = message(None, "winc/postMessage", params);
        winc.app(keys[0]).code_message("acme.a", &body);
        winc.settle_for_test();
        let other = winc.app(keys[2]).code_fake_sent("acme.b");
        assert!(!other.join("").contains("winc/message"));
        keys.map(|key| {
            let sent = winc.app(key).code_fake_sent("acme.a").join("");
            sent.contains(r#"{"window":0,"message":{"state":"running"}}"#)
        })
    };
    assert_eq!(
        post(r#"{"message":{"state":"running"}}"#),
        [false, true, true]
    );
    let one = r#"{"window":1,"message":{"state":"running"}}"#;
    assert_eq!(post(one), [false, true, false]);
    for dir in dirs {
        delete_for_test(&dir).unwrap();
    }
}
