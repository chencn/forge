//! 交互请求通过真实管道的应用测试。

use winc_editor::Command;

use super::*;

/// 等到语言服务器完成初始化和文档登记。
pub(super) fn ready(name: &str) -> (App, PathBuf, PathBuf) {
    let (app, dir, key, trace) = server_app(name, false);
    (attach(app, key), dir, trace)
}

/// 启动服务器，等到文档登记后把光标放在 `main` 之后。
pub(super) fn attach(mut app: App, key: ServerKey) -> App {
    app.enable_lsp(key);
    wait_for(&mut app, |app| app.editor.active().unwrap().lsp_attached());
    app.jump_to(0, 7, 0);
    paint(&mut app);
    app
}

/// 返回服务器收到的 `method` 请求数。
pub(super) fn count(trace: &Path, method: &str) -> usize {
    methods(trace).iter().filter(|m| *m == method).count()
}

/// 保持快速打开和输入不变，重启时清掉旧符号，新进程就绪后自动补查。
#[test]
fn workspace_symbols_follow_a_restarted_server() {
    let (app, dir, key, trace) = server_app("lsp-symbols-restart", false);
    let mut app = attach(app, key.clone());
    app.open_picker();
    app.overlays.picker.input.set_text("#main");
    app.picker_refresh();
    app.lsp_feature_tick(Instant::now());
    wait_for(&mut app, |app| app.workspace_symbol_row(0).is_some());
    app.stop_lsp(&key, true);
    assert!(app.overlays.picker.hits.is_empty());
    wait_for(&mut app, |app| {
        starts(&trace) == 2 && app.editor.active().unwrap().lsp_attached()
    });
    app.lsp_feature_tick(Instant::now());
    wait_for(&mut app, |app| app.workspace_symbol_row(0).is_some());
    assert_eq!(count(&trace, "workspace/symbol"), 2);
    finish_server_fixture(app, dir);
}

/// 确认不带版本的工作区编辑在文档有尚未发送的修改时被拒绝，并向服务器报告失败。
#[test]
fn lsp_unversioned_workspace_edit_requires_synced_document() {
    let (mut app, dir, trace) = ready("lsp-stale-edit");
    show_actions(&mut app);
    app.run_menu_command(MenuCommand::LspApplyAction(0));
    wait_for(&mut app, |_| {
        methods(&trace)
            .iter()
            .any(|method| method == "workspace/executeCommand")
    });
    // 服务器在 0.5 秒后发出编辑；此前插入的内容尚未发送，编辑的范围依据的是旧文本。
    app.jump_to(0, 0, 0);
    app.run(Command::Insert("x".into()));
    std::thread::sleep(Duration::from_secs(1));
    wait_for(&mut app, |_| {
        std::fs::read_to_string(&trace)
            .unwrap_or_default()
            .contains(r#""id":"apply-1","result":{"applied":false"#)
    });
    assert!(text(&app).starts_with("xfn main("));
    finish_server_fixture(app, dir);
}

/// 未配置外部工具时，保存（含后台非激活标签）依次通过语言服务器执行 `source.fixAll` 与格式化；
/// 显式配置外部命令后则让位于外部命令。
#[test]
fn save_reuses_lsp_for_fix_all_and_formatting_when_unconfigured() {
    let (mut app, dir, trace) = ready("lsp-fixall-save");
    let file = dir.join("short.rs");
    app.config.fix_on_save = Some(true);
    app.config.format_on_save = Some(true);

    // 1. 当前标签保存：依次走 `source.fixAll`（含 `codeAction/resolve`）→ `didChange` → `formatting` → 落盘。
    app.save_active();
    app.wait_formatting();
    app.wait_formatting();
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        "fn pretty_main() {\n    eprint!(\"hello\");\n}\n"
    );
    assert!(!app.editor.active().unwrap().is_dirty());
    assert_eq!(count(&trace, "textDocument/codeAction"), 1);
    assert_eq!(count(&trace, "codeAction/resolve"), 1);
    assert_eq!(count(&trace, "textDocument/formatting"), 1);

    // 2. 修改 `short.rs` 后切到其他标签再触发「全部保存」：后台非激活标签也能通过 LSP 正常格式化并落盘，且不污染当前活动标签。
    app.config.fix_on_save = Some(false);
    let other = dir.join("a.txt");
    let other_before = std::fs::read_to_string(&other).unwrap();
    std::fs::write(&file, "fn main() {\n    println!(\"bg\");\n}\n").unwrap();
    let short_id = app.editor.active().unwrap().id;
    let _ = app.editor.document_mut(short_id).unwrap().sync_with_disk();
    let end = app.editor.document(short_id).unwrap().text().end_pos();
    app.select(end, end);
    app.run(Command::Insert("// tail\n".into()));
    app.open_path(&other);
    app.run_action(winc_keymap::Action::SaveAll);
    app.wait_formatting();
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        "fn pretty_main() {\n    println!(\"bg\");\n}\n// tail\n"
    );
    assert_eq!(text(&app), other_before);
    assert_eq!(std::fs::read_to_string(&other).unwrap(), other_before);
    assert_eq!(count(&trace, "textDocument/formatting"), 2);

    // 3. 显式配置了外部格式化命令后，不再走 LSP `textDocument/formatting`。
    let tool = dir.join("ext-fmt");
    winc_backend::testing::write_script(&tool, "#!/bin/sh\ncat\n");
    app.config
        .format_commands
        .insert("rust".into(), format!("'{}'", tool.display()));
    app.open_path(&file);
    app.jump_to(0, 0, 0);
    app.run(Command::Insert("// ext\n".into()));
    app.save_active();
    app.wait_formatting();
    assert_eq!(count(&trace, "textDocument/formatting"), 2);

    // 4. `codeAction/resolve` 返回 `disabled` 且同时附带 `edit` 时，保存应跳过该编辑、保留原文。
    let disabled = dir.join("disabled.rs");
    let before = "fn main() {\n    println!(\"keep\");\n}\n";
    std::fs::write(&disabled, before).unwrap();
    app.config.fix_on_save = Some(true);
    app.config.format_on_save = Some(false);
    app.open_path(&disabled);
    wait_for(&mut app, |app| app.editor.active().unwrap().lsp_attached());
    app.save_active();
    app.wait_formatting();
    assert_eq!(std::fs::read_to_string(&disabled).unwrap(), before);
    assert_eq!(count(&trace, "codeAction/resolve"), 2);

    finish_server_fixture(app, dir);
}

/// 通过实际命令显示快速修复菜单。
pub(super) fn show_actions(app: &mut App) {
    app.show_lsp_actions();
    wait_for(app, |app| app.overlays.context_menu.is_some());
}

/// 返回当前测试文档的全文。
pub(super) fn text(app: &App) -> String {
    app.editor
        .active()
        .unwrap()
        .text()
        .rope()
        .unwrap()
        .to_string()
}
