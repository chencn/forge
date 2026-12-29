//! 快速打开面板的插件来源。

use winc_config::plugin::Plugin;

use super::*;

/// 查询变化后，新的结果列出之前按回车不对旧的候选项运行命令。选中的值作为一个参数代入。
#[test]
fn a_source_accepts_only_items_of_the_current_query() {
    let dir = sample_folder("quick-open-source");
    let root = dir.join("plugins");
    let text = r#"{"id":"acme.find","name":"Find","version":"1.0.0","winc":">=0.2.0",
            "permissions":["process"],
            "contributes":{"pickerProviders":[{
                "id":"docs","title":"Docs","trigger":"?","mode":"query",
                "command":{"command":"fixture-tool","args":["${picker:query}"]},
                "accept":{"command":"fixture-tool ${picker:value} ${picker:query}"}
            }]}}"#;
    manifest(&root, "find", text);
    let permissions = Plugin::parse(text, "0.4.0").unwrap().permissions;
    let mut app = app_with(&dir, false);
    app.config.plugins_enabled = Some(true);
    app.config.plugins_active.insert("acme.find".into(), true);
    app.state.approve_plugin("acme.find", "1.0.0", &permissions);
    reload_plugins(&mut app, &root);

    app.open_picker();
    app.overlays.picker.input.set_text("?a");
    app.picker_refresh();
    app.picker_fake_output("old\tOld\n");
    app.overlays.picker.input.set_text("?ab");
    app.picker_refresh();
    app.picker_accept();
    assert!(app.overlays.picker.open);
    assert!(app.plugin_runtime.command_runs.background.is_empty());

    let due = app.picker_source_tick(std::time::Instant::now()).unwrap();
    assert_eq!(app.picker_source_tick(due), None);
    app.picker_fake_output("first\nit; rm x\tSecond\tdetail\n");
    app.overlays.picker.selected = 1;
    app.picker_accept();
    assert!(!app.overlays.picker.open);
    let run = app.plugin_runtime.command_runs.background.pop_front();
    let command = run.unwrap().entry.config.command;
    // 引号随 shell 而不同，Windows 上程序名会改写。
    let line = command.replace('"', "'");
    assert!(line.ends_with(" 'it; rm x' 'ab'"), "{command}");
    delete_for_test(&dir).unwrap();
}
