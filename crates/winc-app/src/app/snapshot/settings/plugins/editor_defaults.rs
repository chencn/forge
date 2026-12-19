//! 插件为语言给出的编辑器默认值：作用于文档、让位于用户设置、插件之间的冲突。

use super::*;

#[test]
fn format_on_save_follows_only_the_formatter_that_runs() {
    let dir = search_folder("plugin-formatter-on-save-winner");
    let root = dir.join("plugins");
    for (id, flag) in [("a", ""), ("b", r#","formatOnSave":true"#)] {
        let formatters = format!(r#"[{{"language":"python","command":"black -"{flag}}}]"#);
        manifest(
            &root,
            id,
            &format!(
                r#"{{"id":"{id}","name":"{id}","version":"1.0.0","winc":">=0.2.0",
                "permissions":["process"],"contributes":{{"formatters":{formatters}}}}}"#
            ),
        );
    }
    let file = dir.join("a.py");
    winc_backend::fs::write(&file, b"x = 1\n").unwrap();
    let mut app = app_with(&file, false);
    app.config.plugins_enabled = Some(true);
    let process = [winc_config::plugin::Permission::Process];
    for id in ["a", "b"] {
        app.config.plugins_active.insert(id.into(), true);
        app.state.approve_plugin(id, "1.0.0", &process);
    }
    let catalog = Arc::new(PluginCatalog::load(root.clone(), &[], || true));
    app.receive_plugins(Some(catalog));
    let id = app.editor.active().unwrap().id;
    // 「a」的格式化命令生效，「b」的 formatOnSave 不生效。
    assert!(!app.prepares_on_save(id));

    // 只有「b」时生效，用户为该语言设置了格式化命令后不再生效。
    app.config.plugins_active.insert("a".into(), false);
    app.receive_plugins(Some(Arc::new(PluginCatalog::load(root, &[], || true))));
    assert!(app.prepares_on_save(id));
    app.config
        .format_commands
        .insert("python".into(), "yapf".into());
    assert!(!app.prepares_on_save(id));
    delete_for_test(&dir).unwrap();
}
