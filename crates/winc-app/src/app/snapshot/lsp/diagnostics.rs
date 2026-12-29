//! 诊断的显示：概览标尺上的标记、未使用与弃用的文字样式，以及合并悬停说明和快速修复的
//! 诊断卡片。

use super::interactive::{show_actions, text};
use super::*;

/// 启动以指定模式 `mode` 运行的测试语言服务器，等到当前文档完成接入。
fn start_mode(name: &str, mode: &str) -> (App, PathBuf, PathBuf) {
    let (mut app, dir, key, trace) = server_app(name, false);
    let uri = key.args[0].to_string_lossy();
    let program = key.program.display();
    let command = format!("\"{program}\" \"{uri}\" \"{}\" {mode}", trace.display());
    app.config
        .lsp_commands
        .insert("rust".into(), vec![command.into()]);
    app.config.lsp_auto_start = Some(true);
    app.forget_lsp_probes();
    let id = app.editor.active().unwrap().id;
    app.probe_lsp(id, false);
    wait_for(&mut app, |app| app.editor.active().unwrap().lsp_attached());
    (app, dir, trace)
}

/// 返回当前文档的诊断范围和说明。
fn pulled(app: &App) -> Vec<(std::ops::Range<usize>, String)> {
    let doc = app.editor.active().unwrap();
    let items = doc.lsp_diagnostics(0..usize::MAX);
    items
        .map(|(range, item)| (range, item.message.clone()))
        .collect()
}

/// 不接收文档改动通知的服务器（`SyncKind::None`）在保存后发布携带自增版本号的诊断应正常显示，
/// 文档未修改时其工作区编辑可正常应用，存在未保存修改时拒绝应用。
#[test]
fn unsynced_servers_publish_diagnostics_and_apply_saved_edits() {
    let (mut app, dir, trace) = start_mode("lsp-nosync", "nosync");
    let id = app.editor.active().unwrap().id;
    app.lsp_saved(id);
    wait_for(&mut app, |app| {
        pulled(app) == [(3..7, "Saved problem".to_owned())]
    });

    // 文档尚未修改：服务器携带自增版本号的工作区编辑可以正常应用。
    app.jump_to(0, 7, 0);
    paint(&mut app);
    show_actions(&mut app);
    app.run_menu_command(MenuCommand::LspApplyAction(0));
    wait_for(&mut app, |app| text(app).starts_with("fn fixed("));

    // 上述编辑后文档已含未保存修改：不接收改动的服务器再次发来的编辑被拒绝。
    show_actions(&mut app);
    app.run_menu_command(MenuCommand::LspApplyAction(0));
    wait_for(&mut app, |_| {
        std::fs::read_to_string(&trace)
            .unwrap_or_default()
            .contains(r#""applied":false"#)
    });
    assert!(text(&app).starts_with("fn fixed("));
    finish_server_fixture(app, dir);
}

/// 文件树与提交视图共享同一套诊断摘要：按文件汇总 Error / Warning 数量与最高严重级别，
/// 向父目录冒泡，并在诊断修复或清空后实时更新。
#[test]
fn file_lists_report_diagnostic_counts_severities_and_updates() {
    use winc_lsp::{Diagnostic, Position, Range, Severity};

    let dir = search_folder("lsp-file-list-diag-badges");
    let src = dir.join("src");
    std::fs::create_dir_all(&src).unwrap();
    let err_file = src.join("err.rs");
    let warn_file = src.join("warn.rs");
    std::fs::write(&err_file, "fn a() {}\n").unwrap();
    std::fs::write(&warn_file, "fn b() {}\n").unwrap();
    let dir = winc_config::files::canonicalize(&dir).unwrap();
    let src = dir.join("src");
    let err_file = src.join("err.rs");
    let warn_file = src.join("warn.rs");

    let mut app = app_with(&dir, false);
    app.open_path(&err_file);
    app.open_path(&warn_file);

    let diag = |severity: Severity, msg: &str| Diagnostic {
        range: Range {
            start: Position {
                line: 0,
                character: 0,
            },
            end: Position {
                line: 0,
                character: 2,
            },
        },
        severity: Some(severity),
        code: None,
        source: Some("test".into()),
        message: msg.into(),
        tags: Default::default(),
        data: None,
    };

    const SOURCE: u64 = 0x5151;
    // err.rs: 2 Error + 1 Warning -> total 3, severity Error
    // warn.rs: 1 Warning -> total 1, severity Warning
    for doc in &mut app.editor.documents {
        if doc.path.as_deref() == Some(err_file.as_path()) {
            doc.set_plugin_diagnostics(
                SOURCE,
                &[
                    diag(Severity::Error, "e1"),
                    diag(Severity::Error, "e2"),
                    diag(Severity::Warning, "w1"),
                ],
            );
        } else if doc.path.as_deref() == Some(warn_file.as_path()) {
            doc.set_plugin_diagnostics(SOURCE, &[diag(Severity::Warning, "w2")]);
        }
    }
    app.plugin_diagnostics_changed();

    let err_summary = app.file_diagnostics(&err_file);
    assert_eq!(err_summary.errors, 2);
    assert_eq!(err_summary.warnings, 1);
    assert_eq!(err_summary.total(), 3);
    assert_eq!(err_summary.severity(), Some(Severity::Error));

    let warn_summary = app.file_diagnostics(&warn_file);
    assert_eq!(warn_summary.errors, 0);
    assert_eq!(warn_summary.warnings, 1);
    assert_eq!(warn_summary.total(), 1);
    assert_eq!(warn_summary.severity(), Some(Severity::Warning));

    // 父目录冒泡最高严重级别（Error 优先于 Warning）。
    assert_eq!(app.tree_diagnostic_severity(&src), Some(Severity::Error));
    assert_eq!(app.tree_diagnostic_severity(&dir), Some(Severity::Error));

    // 清除 err.rs 的 Error，仅留 1 个 Warning：严重级别降为 Warning，父目录也随之降为 Warning。
    for doc in &mut app.editor.documents {
        if doc.path.as_deref() == Some(err_file.as_path()) {
            doc.set_plugin_diagnostics(SOURCE, &[diag(Severity::Warning, "w1")]);
        }
    }
    app.plugin_diagnostics_changed();
    assert_eq!(app.file_diagnostics(&err_file).total(), 1);
    assert_eq!(
        app.file_diagnostics(&err_file).severity(),
        Some(Severity::Warning)
    );
    assert_eq!(app.tree_diagnostic_severity(&src), Some(Severity::Warning));

    // 全部清除后计数归零、目录标记消失。
    for doc in &mut app.editor.documents {
        doc.set_plugin_diagnostics(SOURCE, &[]);
    }
    app.plugin_diagnostics_changed();
    assert!(app.file_diagnostics(&err_file).is_empty());
    assert!(app.file_diagnostics(&warn_file).is_empty());
    assert_eq!(app.tree_diagnostic_severity(&src), None);

    let _ = std::fs::remove_dir_all(&dir);
}
