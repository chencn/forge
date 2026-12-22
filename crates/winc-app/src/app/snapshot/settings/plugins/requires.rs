//! 插件需要的程序：运行命令前查找，找不到时命令不运行并提示，引用设置的项按设置的值查找。

use winc_config::plugin::Permission;

use super::*;

/// 只装入插件 `id`（清单 `text`）并开启它，设置的值为 `values`。
fn enable(dir: &Path, (id, text): (&str, &str), values: &[(&str, &str)]) -> App {
    let root = dir.join("plugins");
    manifest(&root, "plugin", text);
    let mut app = app_with(dir, false);
    app.open_path(&dir.join("main.py"));
    app.config.plugins_enabled = Some(true);
    app.config.plugins_active.insert(id.into(), true);
    let saved = values
        .iter()
        .map(|&(key, value)| (key.into(), Json::String(value.into())));
    app.config
        .plugins_settings
        .insert(id.into(), saved.collect());
    app.state
        .approve_plugin(id, "1.0.0", &[Permission::Process]);
    app.receive_plugins(Some(Arc::new(PluginCatalog::load(root, &[], || true))));
    app
}

const PINNED: &str = r#"{
    "id":"acme.pinned","name":"Pinned","version":"1.0.0","winc":">=0.2.0",
    "permissions":["process"],"contributes":{"commands":[
        {"id":"check","title":"Check","command":"true ${file:name}","in":"background",
         "requires":[{"program":"sh"}]}
    ]}
}"#;

#[test]
fn a_command_waiting_for_its_lookup_keeps_the_tab_it_started_on() {
    let dir = search_folder("plugin-requires-pinned");
    let other = dir.join("other.py");
    winc_backend::fs::write(dir.join("main.py"), "a").unwrap();
    winc_backend::fs::write(&other, "b").unwrap();
    let mut app = enable(&dir, ("acme.pinned", PINNED), &[]);
    app.plugin_runtime.command_runs.requires.held = Some(Vec::new());

    // 查找期间切换到另一个标签，命令仍作用于开始查找时的文档。
    assert!(app.run_plugin_command(0));
    app.open_path(&other);
    let held = app
        .plugin_runtime
        .command_runs
        .requires
        .held
        .replace(Vec::new());
    for done in held.unwrap() {
        assert!(app.receive_plugin_requires(done));
    }
    let runs = &app.plugin_runtime.command_runs.background;
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].entry.config.command, "true 'main.py'");

    // 开始查找时的标签已关闭，命令不运行。
    app.notices.clear();
    assert!(app.run_plugin_command(0));
    let id = app.editor.active().unwrap().id;
    app.editor.close_everywhere(id);
    let held = app.plugin_runtime.command_runs.requires.held.take();
    for done in held.unwrap() {
        assert!(app.receive_plugin_requires(done));
    }
    assert_eq!(app.plugin_runtime.command_runs.background.len(), 1);
    assert_eq!(app.notices.kind(), Some(NoticeKind::Warning));
    delete_for_test(&dir).unwrap();
}
