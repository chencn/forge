//! 远端主机上的项目：语言服务器经连接在远端运行，路径与 URI 按远端的写法换算。

use std::os::unix::ffi::OsStrExt;

use super::*;
use crate::app::snapshot::remote::{loopback, remote_test};

/// 远端项目的服务器经连接运行：初始化声明文件监视，文档以远端路径的 URI 打开，诊断回到
/// 远端的文档，编辑经保持打开的标准输入送达。
#[test]
fn servers_for_a_remote_project_run_over_the_connection() {
    let _connections = remote_test();
    let dir = sample_folder("lsp-remote");
    let script = dir.join("fake-ls");
    let trace = dir.join("messages.jsonl");
    winc_backend::testing::write_script(&script, SERVER);
    let target = loopback("app-lsp-remote");
    let root = winc_backend::virtual_path(&target, dir.as_os_str().as_bytes());
    let file = root.join("short.rs");
    let uri = winc_lsp::file_uri(&dir.join("short.rs")).unwrap();
    assert_eq!(
        winc_editor::shell::lsp_uri(&file).as_deref(),
        Some(uri.as_str())
    );

    let mut app = blank_app(false);
    app.config.remote_enabled = Some(true);
    app.config.lsp_enabled = Some(true);
    app.config.lsp_auto_start = Some(true);
    let command = format!(
        "\"{}\" \"{uri}\" \"{}\" ok",
        script.display(),
        trace.display()
    );
    app.config
        .lsp_commands
        .insert("rust".into(), vec![command.into()]);
    app.open_folder(&root);
    winc_backend::remote::allow_blocking(|| app.open_path(&file));
    wait_for(&mut app, |app| {
        app.editor.active().is_some_and(|doc| !doc.is_pending())
    });
    let id = app.editor.active().unwrap().id;
    winc_backend::remote::allow_blocking(|| app.probe_lsp(id, false));
    wait_for(&mut app, |app| {
        app.editor.active().unwrap().lsp_diagnostics(0..2).count() == 2
    });

    app.jump_to(0, 0, 0);
    app.run(winc_editor::Command::Insert("x".into()));
    app.track_lsp();
    wait_for(&mut app, |_| {
        methods(&trace)
            .iter()
            .any(|m| m == "textDocument/didChange")
    });
    let messages = std::fs::read_to_string(&trace).unwrap();
    assert!(
        messages.contains(r#""didChangeWatchedFiles":{"dynamicRegistration":true"#),
        "{messages}"
    );
    assert!(
        messages.contains(&format!(r#""uri":"{uri}""#)),
        "{messages}"
    );
    finish_server_fixture(app, dir);
    winc_backend::remote::disconnect(&target);
}
