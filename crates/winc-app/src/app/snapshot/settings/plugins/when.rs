//! 插件 `when` 条件：设置取值、远端项目、运行主机的系统、嵌套的项目路径、仓库远程的主机、命令条件
//! 与对话框行条件。

use winc_config::plugin::Permission;

use super::*;
use winc_keymap::parse_spec;

fn load(app: &mut App, plugins: &Path, id: &str, permissions: &[Permission]) {
    app.config.plugins_enabled = Some(true);
    app.config.plugins_active.insert(id.into(), true);
    app.state.approve_plugin(id, "1.0.0", permissions);
    app.receive_plugins(Some(Arc::new(PluginCatalog::load(
        plugins.to_path_buf(),
        &[],
        || true,
    ))));
}

#[test]
fn shared_command_shortcut_follows_the_compiler_setting() {
    const ID: &str = "acme.compiler";
    const TARGET: &str = "acme.compiler.compile";
    const SHORTCUT: &str = "ctrl+alt+shift+f6";
    let dir = search_folder("plugin-when-command-variants");
    let plugins = dir.join("plugins");
    manifest(
        &plugins,
        "compiler",
        r#"{
            "id":"acme.compiler","name":"Compiler","version":"1.0.0","winc":">=0.2.0",
            "permissions":["process"],
            "contributes":{
                "settings":[{"key":"cCompiler","title":"Compiler","type":"choice",
                             "options":["gcc","clang"],"default":"gcc"}],
                "commands":[
                    {"id":"compile","title":"Compile File","command":"gcc","in":"background",
                     "when":{"settings":{"cCompiler":"gcc"}}},
                    {"id":"compile","title":"Compile File","command":"clang","in":"background",
                     "when":{"settings":{"cCompiler":"clang"}}}
                ]
            }
        }"#,
    );
    let mut app = app_with(&dir, false);
    app.open_path(&dir.join("short.rs"));
    app.config
        .shortcuts
        .insert(TARGET.into(), vec![SHORTCUT.into()]);
    load(&mut app, &plugins, ID, &[Permission::Process]);
    app.close_settings();

    let stroke = parse_spec(SHORTCUT).unwrap().0;
    let check = |app: &mut App, program| {
        let rows = app.plugin_key_rows().rows;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].target.as_deref(), Some(TARGET));
        assert!(rows[0].title.ends_with("Compile File"));
        assert!(app.on_shortcut(stroke));
        let run = app
            .plugin_runtime
            .command_runs
            .background
            .pop_front()
            .unwrap();
        assert_eq!(run.entry.plugin.unwrap().command.run.command, program);
    };
    check(&mut app, "gcc");
    app.choose_plugin_value(
        Setting::PluginValue(0, 0, SettingType::Choice, SettingsPage::Plugins),
        1,
    );
    check(&mut app, "clang");

    app.config.plugins_active.insert(ID.into(), false);
    app.refresh_plugins();
    let (off, rows) = app.plugin_page_key_rows(0);
    assert!(off);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].1.target.as_deref(), Some(TARGET));
    assert!(rows[0].1.title.ends_with("Compile File"));
    delete_for_test(&dir).unwrap();
}

#[test]
fn setting_rows_follow_their_when_conditions() {
    const ID: &str = "acme.fim-settings";
    let dir = search_folder("plugin-when-setting-rows");
    let plugins = dir.join("plugins");
    manifest(
        &plugins,
        "fim-settings",
        r#"{
            "id":"acme.fim-settings","name":"FIM Settings","version":"1.0.0",
            "winc":">=0.2.0",
            "contributes":{
                "settings":[
                    {"key":"provider","title":"Provider","type":"choice",
                     "options":["local","remote"],"default":"local"},
                    {"key":"localModel","title":"Local model","type":"string",
                     "default":"","when":{"settings":{"provider":["local"]}}},
                    {"key":"apiKey","title":"API key","type":"secret",
                     "when":{"settings":{"provider":"remote"}}},
                    {"key":"note","title":"Note","type":"string","default":"x"}
                ]
            }
        }"#,
    );
    let mut app = app_with(&dir, false);
    load(&mut app, &plugins, ID, &[]);
    app.open_plugin_settings_local(0);

    let row = |index, kind| Setting::PluginValue(0, index, kind, SettingsPage::Plugins);
    let provider = row(0, SettingType::Choice);
    let local = row(1, SettingType::String);
    let api_key = row(2, SettingType::Secret);
    let note = row(3, SettingType::String);
    let rows = |app: &App| app.settings.listed.plugin_value_rows(0).collect::<Vec<_>>();
    assert_eq!(rows(&app), [provider, local, note]);

    app.set_plugin_value(local, Json::String("/tmp/model.gguf".into()));
    app.settings.selected = local;
    app.choose_plugin_value(provider, 1);
    assert_eq!(rows(&app), [provider, api_key, note]);
    assert_ne!(app.settings.selected, local);
    assert_eq!(
        app.config.plugins_settings[ID].get("localModel"),
        Some(&Json::String("/tmp/model.gguf".into()))
    );
    // 被隐藏的本地设置在切回 local 后恢复，index 仍指向原设置项。
    app.choose_plugin_value(provider, 0);
    assert_eq!(rows(&app), [provider, local, note]);
    assert_eq!(
        app.plugin_value_text(local),
        Some("/tmp/model.gguf".to_owned())
    );
    assert_eq!(app.plugin_value_text(note), Some("x".to_owned()));
    delete_for_test(&dir).unwrap();
}
