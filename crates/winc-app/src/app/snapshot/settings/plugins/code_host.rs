//! 代码插件中文件的位置与在工作线程上应答的请求。

use std::time::{Duration, Instant};

use super::*;
use crate::app::plugins::PluginTarget;
use crate::app::plugins::code::CodeSource;

/// 远端主机上的文档 `path` 为 `null`，`remote` 带连接目标和主机上的路径。多个文件的动作上下文
/// 中 `paths` 与 `remote` 两个列表逐项对应，只认 `paths` 的插件不会把远端的文件当作本机文件。
#[test]
fn a_remote_file_has_no_local_path_and_names_its_host() {
    #[cfg(unix)]
    let _connections = crate::app::snapshot::remote::remote_test();
    let dir = sample_folder("settings-plugin-code-remote-place");
    let mut app = app_with_plugin(&dir);
    app.code_fake_grants("acme.a", &[winc_config::plugin::Permission::AllFiles]);
    let target = winc_backend::Target::new("devbox").unwrap();
    let remote = winc_backend::virtual_path(&target, b"/srv/app/main.rs");
    app.open_path(&dir.join("short.rs"));
    app.editor.active_mut().unwrap().path = Some(remote.clone());
    let (input, writer) = std::io::pipe().unwrap();
    let (reader, output) = std::io::pipe().unwrap();
    std::thread::spawn(move || {
        let _ = winc_backend::remote::serve(input, output);
    });
    let connection = winc_backend::remote::Connection::over(reader, writer).unwrap();
    winc_backend::remote::register(target.clone(), connection);
    app.editor.workspace.as_mut().unwrap().root = winc_backend::virtual_path(&target, b"/srv/app");
    let params = Json::object([("text", Json::Bool(false))]);
    app.code_message("acme.a", &request(text("e"), "winc/getEditor", params));
    let sent = app.code_fake_sent("acme.a");
    let reply = Json::parse(sent.last().unwrap()).unwrap();
    let result = reply.get("result").unwrap();
    let place = Json::object([("host", text("devbox")), ("path", text("/srv/app/main.rs"))]);
    assert_eq!(result.get("path"), Some(&Json::Null));
    assert_eq!(result.get("remote"), Some(&place));

    let local = dir.join("short.rs");
    let files = [remote, local.clone()];
    let context = app.code_context_for("acme.a", CodeSource::Menu, PluginTarget::Multiple(&files));
    let paths = Json::Array(vec![Json::Null, text(&local.to_string_lossy())]);
    assert_eq!(context.get("paths"), Some(&paths));
    assert_eq!(
        context.get("remote"),
        Some(&Json::Array(vec![place, Json::Null]))
    );
    winc_backend::remote::disconnect(&target);
    app.code_fake_read_ready("acme.a", Instant::now());
    app.code_message(
        "acme.a",
        &request(text("lost"), "winc/getEditor", Json::Null),
    );
    let sent = app.code_fake_sent("acme.a");
    let reply = Json::parse(sent.last().unwrap()).unwrap();
    assert_eq!(
        reply.get("error").unwrap().get("code"),
        Some(&Json::Number(-32006.0))
    );
    delete_for_test(&dir).unwrap();
}

/// 同名主机重新连接后，旧保存请求的成功应答不能清除页面的修改。
#[cfg(unix)]
#[test]
fn reconnect_invalidates_page_save_acknowledgement() {
    use crate::app::snapshot::remote::{loopback, remote_test};
    let _connections = remote_test();
    let dir = sample_folder("settings-plugin-remote-save");
    let mut app = app_with_plugin(&dir);
    let target = loopback("plugin-page-save");
    let root = winc_backend::virtual_path(&target, b"/project");
    let file = root.join("table.csv");
    app.editor.workspace.as_mut().unwrap().root = root;
    app.code_fake_file_page("acme.a", "grid", &["*.csv"]);
    let (tab, _) = app
        .open_page_tab("acme.a", "grid", Some(&file), "grid")
        .unwrap();
    app.code_message(
        "acme.a",
        &format!(
            r#"{{"method":"winc/setDirty","params":{{"page":"grid","tab":{},"dirty":true}}}}"#,
            tab.0
        ),
    );
    app.save_page(tab, None, None);
    let save = Json::parse(&app.code_fake_sent("acme.a").pop().unwrap()).unwrap();
    assert_eq!(save.get("method"), Some(&text("winc/save")));
    loopback("plugin-page-save");
    let reply = Json::object([
        ("id", save.get("id").unwrap().clone()),
        ("result", Json::Bool(true)),
    ]);
    app.code_message("acme.a", &reply.compact());
    assert!(!app.page_request_pending(tab));
    assert!(app.editor.document(tab).unwrap().is_dirty());
    winc_backend::remote::disconnect(&target);
    delete_for_test(&dir).unwrap();
}

/// 快照读取后重新连接，保存仍核对原文件版本并写回同一主机。
#[cfg(unix)]
#[test]
fn staged_page_saves_edits_after_reconnect() {
    use crate::app::snapshot::remote::{loopback, remote_test};
    let _connections = remote_test();
    let dir = sample_folder("settings-plugin-staged-reconnect");
    let mut app = app_with_plugin(&dir);
    let name = "staged-page-save";
    let target = loopback(name);
    let root = winc_backend::virtual_path(&target, dir.as_os_str().as_encoded_bytes());
    let file = dir.join("short.rs");
    app.editor.workspace.as_mut().unwrap().root = root.clone();
    let plugin = "acme.a";
    app.code_fake_file_page(plugin, "grid", &["*.rs"]);
    let (tab, _) = app
        .open_page_tab(plugin, "grid", Some(&root.join("short.rs")), "grid")
        .unwrap();
    app.code_fake_grants(plugin, &[]);
    let params = Json::object([
        ("tab", Json::Number(tab.0 as f64)),
        ("staged", Json::Bool(true)),
        (
            "remote",
            Json::object([("host", text(name)), ("path", text(file.to_str().unwrap()))]),
        ),
    ]);
    let next = |app: &mut App, field: &str, value: &str| {
        let until = Instant::now() + Duration::from_secs(3);
        loop {
            app.code_wake(plugin);
            app.code_tick(Instant::now());
            if let Some(msg) = app
                .code_fake_sent(plugin)
                .iter()
                .filter_map(|s| Json::parse(s))
                .find(|m| m.get(field).and_then(Json::as_str) == Some(value))
            {
                return msg;
            }
            assert!(Instant::now() < until, "{value}");
            std::thread::yield_now();
        }
    };
    app.code_message(plugin, &request(text("read"), "winc/readFile", params));
    assert!(next(&mut app, "id", "read").get("result").is_some());
    app.code_message(plugin, &format!(r#"{{"method":"winc/setDirty","params":{{"page":"grid","tab":{},"dirty":true,"version":1}}}}"#, tab.0));
    assert!(app.editor.document(tab).unwrap().is_dirty());
    loopback(name);
    app.save_page(tab, None, None);
    let save = next(&mut app, "method", "winc/save");
    let logical = root.join("short.rs");
    let unchanged = winc_editor::rename_at(&root, &logical, "short.rs").unwrap();
    app.renamed_on_disk(&logical, &unchanged);
    app.code_tick(Instant::now());
    assert!(app.page_request_pending(tab));
    let output = save.get("params").unwrap().get("output").unwrap();
    let bytes = "批注".as_bytes();
    winc_backend::fs::write(output.get("path").unwrap().as_str().unwrap(), bytes).unwrap();
    let result = Json::object([
        ("token", output.get("token").unwrap().clone()),
        ("version", Json::Number(1.0)),
        ("bytes", Json::Number(bytes.len() as f64)),
    ]);
    let reply = Json::object([
        ("jsonrpc", text("2.0")),
        ("id", save.get("id").unwrap().clone()),
        ("result", result),
    ]);
    app.code_message(plugin, &reply.compact());
    let done = next(&mut app, "method", "winc/saveFinished");
    assert_eq!(
        done.get("params").unwrap().get("saved"),
        Some(&Json::Bool(true))
    );
    assert_eq!(winc_backend::fs::read(file).unwrap(), bytes);
    assert!(!app.editor.document(tab).unwrap().is_dirty());
    winc_backend::remote::disconnect(&target);
    delete_for_test(&dir).unwrap();
}

/// 超长帧末尾的标识仍可应答，乱序写入不会截断文件，分块读取始终使用同一快照。
#[test]
fn oversized_request_and_atomic_chunk_round_trip() {
    let dir = sample_folder("settings-plugin-chunks");
    let mut app = app_with_plugin(&dir);
    app.code_fake_grants("acme.a", &[winc_config::plugin::Permission::WorkspaceFiles]);
    let body = format!(
        r#"{{"params":{{"id":0,"text":"{}"}},"method":"winc/writeFile","id":"large"}}"#,
        "x".repeat(4 << 20)
    );
    app.code_message("acme.a", &body);
    let reply = reply_to(&mut app, "large", Duration::from_secs(1)).unwrap();
    assert_eq!(
        reply.get("error").unwrap().get("code"),
        Some(&Json::Number(-32001.0))
    );
    let file = dir.join("short.rs");
    let old = winc_backend::fs::read(&file).unwrap();
    let part = |app: &mut App, offset, bytes: Option<&str>| {
        let mut params = vec![
            ("path", text(file.to_str().unwrap())),
            ("offset", Json::Number(offset)),
        ];
        let method = if let Some(bytes) = bytes {
            params.extend([("base64", text(bytes)), ("length", Json::Number(4.0))]);
            "winc/writeFile"
        } else {
            params.push(("length", Json::Number(2.0)));
            "winc/readFile"
        };
        app.code_message(
            "acme.a",
            &request(text("part"), method, Json::object(params)),
        );
        reply_to(app, "part", Duration::from_secs(3)).unwrap()
    };
    assert_eq!(
        part(&mut app, 0.0, Some("/wA="))
            .get("result")
            .unwrap()
            .get("written"),
        Some(&Json::Bool(false))
    );
    assert!(part(&mut app, 1.0, Some("YWI=")).get("error").is_some());
    assert_eq!(winc_backend::fs::read(&file).unwrap(), old);
    assert_eq!(
        part(&mut app, 0.0, Some("/wA="))
            .get("result")
            .unwrap()
            .get("written"),
        Some(&Json::Bool(false))
    );
    assert_eq!(
        part(&mut app, 2.0, Some("YWI="))
            .get("result")
            .unwrap()
            .get("written"),
        Some(&Json::Bool(true))
    );
    // 半途放弃的分块写入不能阻塞随后的非分块写入。
    assert_eq!(
        part(&mut app, 0.0, Some("/wA="))
            .get("result")
            .unwrap()
            .get("written"),
        Some(&Json::Bool(false))
    );
    app.code_message(
        "acme.a",
        &request(
            text("direct"),
            "winc/writeFile",
            Json::object([
                ("path", text(file.to_str().unwrap())),
                ("base64", text("/wBhYg==")),
            ]),
        ),
    );
    assert_eq!(
        reply_to(&mut app, "direct", Duration::from_secs(3))
            .unwrap()
            .get("result")
            .unwrap()
            .get("written"),
        Some(&Json::Bool(true))
    );
    assert_eq!(
        part(&mut app, 0.0, None)
            .get("result")
            .unwrap()
            .get("base64"),
        Some(&text("/wA="))
    );
    winc_backend::fs::write(&file, b"replaced").unwrap();
    assert_eq!(
        part(&mut app, 2.0, None)
            .get("result")
            .unwrap()
            .get("base64"),
        Some(&text("YWI="))
    );
    delete_for_test(&dir).unwrap();
}

/// `winc/run` 在工作区运行程序，应答带着请求的标识、退出码和两路输出。进程停止之后才完成的
/// 请求不再应答，重新启动的进程不会收到上一次运行的结果。
#[cfg(unix)]
#[test]
fn run_replies_to_its_request_and_not_after_a_restart() {
    let dir = sample_folder("settings-plugin-code-run");
    let mut app = app_with_plugin(&dir);
    app.code_fake_grants("acme.a", &[winc_config::plugin::Permission::Process]);
    let path = std::ffi::OsString::from("/usr/bin:/bin");
    app.format.formatter = winc_editor::format::Formatter::with_vars(vec![("PATH".into(), path)]);
    let run = |script: &str| {
        let argv = ["/bin/sh", "-c", script].map(text);
        Json::object([("argv", Json::Array(argv.to_vec()))])
    };
    let script = "printf \"$(basename \"$PWD\")\"; printf err >&2; exit 3";
    app.code_message("acme.a", &request(text("r1"), "winc/run", run(script)));
    let reply = reply_to(&mut app, "r1", Duration::from_secs(10)).expect("a reply to r1");
    let result = reply.get("result").unwrap();
    let folder = dir.file_name().unwrap().to_string_lossy();
    assert_eq!(result.get("code"), Some(&Json::Number(3.0)));
    assert_eq!(result.get("stdout"), Some(&text(&folder)));
    assert_eq!(result.get("stderr"), Some(&text("err")));
    assert_eq!(result.get("stdoutTruncated"), Some(&Json::Bool(false)));

    app.check_late_reply("acme.a", text("r2"));
    delete_for_test(&dir).unwrap();
}

/// 请求只使用当前授予的权限，文件权限与程序权限分别撤销。
#[test]
fn host_requests_require_their_own_grants() {
    use winc_config::plugin::Permission;
    let dir = sample_folder("settings-plugin-host-grants");
    let mut app = app_with_plugin(&dir);
    let read = Json::object([("path", text(dir.join("short.rs").to_str().unwrap()))]);
    let run = Json::object([("argv", Json::Array(vec![text("undeclared")]))]);
    let ask = |app: &mut App, method, params| {
        app.code_message("acme.a", &request(text("call"), method, params));
        reply_to(app, "call", Duration::from_secs(3)).unwrap()
    };
    let denied = |reply: Json| {
        assert_eq!(
            reply.get("error").unwrap().get("code"),
            Some(&Json::Number(-32010.0))
        );
    };
    app.code_fake_grants("acme.a", &[Permission::WorkspaceFiles]);
    assert!(
        ask(&mut app, "winc/readFile", read.clone())
            .get("result")
            .is_some()
    );
    denied(ask(&mut app, "winc/run", run));
    app.code_fake_grants("acme.a", &[Permission::Process]);
    denied(ask(&mut app, "winc/readFile", read));
    delete_for_test(&dir).unwrap();
}

/// 放到页面上的文件只能由该插件按确切路径读取，不能写入，同一目录的其他文件仍受权限限制。
#[test]
fn a_dropped_file_is_readable_by_its_exact_path_only() {
    use winc_config::plugin::Permission;
    let dir = sample_folder("settings-plugin-dropped-file");
    let mut app = app_with_plugin(&dir);
    app.open_plugin_page("acme.a", "main", "A").unwrap();
    app.code_fake_grants("acme.a", &[Permission::Process]);
    let doc = app.editor.active().unwrap().id;
    let nodes = r#"[{"type":"input","id":"msg","images":true}]"#;
    let render =
        format!(r#"{{"method":"winc/render","params":{{"page":"main","nodes":{nodes}}}}}"#);
    app.code_message("acme.a", &render);
    let dropped = dir.join("short.rs");
    let other = dir.join("other.rs");
    winc_backend::fs::write(&other, b"other").unwrap();
    let ask = |app: &mut App, method, path: &Path| {
        let params = Json::object([("path", text(path.to_str().unwrap()))]);
        let params = match method {
            "winc/writeFile" => {
                Json::object([("path", text(path.to_str().unwrap())), ("text", text("x"))])
            }
            _ => params,
        };
        app.code_message("acme.a", &request(text("call"), method, params));
        reply_to(app, "call", Duration::from_secs(3)).unwrap()
    };
    let code = |reply: &Json| (reply.get("error")).and_then(|e| e.get("code").cloned());
    let denied = Some(Json::Number(-32010.0));
    assert_eq!(code(&ask(&mut app, "winc/readFile", &dropped)), denied);
    app.code_fake_sent("acme.a");
    app.send_page_drop(doc, "msg", vec![other.clone()]);
    app.code_message(
        "acme.a",
        r#"{"method":"winc/render","params":{"page":"main","nodes":[]}}"#,
    );
    app.code_message("acme.a", &render);
    app.send_page_drop(doc, "msg", vec![dropped.clone(), dir.clone()]);
    app.wait_page_files("acme.a");
    let sent = app.code_fake_sent("acme.a");
    let drop = (sent.iter())
        .filter_map(|s| Json::parse(s))
        .find(|m| m.get("method") == Some(&text("winc/drop")))
        .unwrap();
    let paths = Json::Array(vec![text(dropped.to_str().unwrap())]);
    assert_eq!(drop.get("params").unwrap().get("paths"), Some(&paths));
    assert!(
        ask(&mut app, "winc/readFile", &dropped)
            .get("result")
            .is_some()
    );
    assert_eq!(code(&ask(&mut app, "winc/readFile", &other)), denied);
    assert_eq!(code(&ask(&mut app, "winc/writeFile", &dropped)), denied);
    delete_for_test(&dir).unwrap();
}
