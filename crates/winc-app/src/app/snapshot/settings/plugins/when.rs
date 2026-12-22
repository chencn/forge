//! 插件 `when` 条件：设置取值、远端项目、运行主机的系统、嵌套的项目路径、仓库远程的主机、命令条件
//! 与对话框行条件。

use winc_config::plugin::Permission;

use super::*;
use crate::keymap::parse_spec;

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
    app.choose_plugin_value(Setting::PluginValue(0, 0, SettingType::Choice), 1);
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
