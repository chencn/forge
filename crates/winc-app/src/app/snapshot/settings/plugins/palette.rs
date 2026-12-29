//! 命令面板中最近用过的插件条目。

use winc_config::plugin::Plugin;

use super::*;

/// 重新列出命令面板，返回最近用过的各项的标题。
fn recent_titles(app: &mut App) -> Vec<String> {
    app.open_palette();
    let picker = &app.overlays.picker;
    let titles = (picker.hits[..picker.recent].iter())
        .map(|&hit| match crate::app::palette().get(hit) {
            Some(action) => action.title().to_owned(),
            None => app.palette_plugin_row(hit).unwrap().0.into_owned(),
        })
        .collect();
    app.close_picker();
    titles
}

/// 每种条目的标识都指向原来的那一项。插件关闭后它的条目不列出但保留记录，再开启时回到原位。
#[test]
fn recent_items_keep_their_targets_while_the_plugin_is_off() {
    let dir = sample_folder("palette-recent-items");
    let root = dir.join("plugins");
    let text = r#"{"id":"acme.tool","name":"Tool","version":"1.0.0","winc":">=0.2.0",
            "permissions":["process"],"main":{"command":"fixture-tool"},
            "contributes":{
                "inputs":[{"key":"name","title":"Name","type":"text"}],
                "commands":[
                    {"id":"first","title":"First","command":"fixture-tool","in":"background"},
                    {"id":"build","title":"Build","command":"fixture-tool","in":"background",
                     "args":["${input:name}"]}
                ],
                "dialogs":[{"id":"setup","title":"Setup","fields":["name"]}],
                "pages":[{"id":"main","title":"Main"}]
            }}"#;
    manifest(&root, "tool", text);
    let permissions = Plugin::parse(text, "0.4.0").unwrap().permissions;
    let mut app = app_with(&dir, false);
    app.config.plugins_enabled = Some(true);
    app.config.plugins_active.insert("acme.tool".into(), true);
    app.state.approve_plugin("acme.tool", "1.0.0", &permissions);
    reload_plugins(&mut app, &root);

    let expected = [
        ("acme.tool.build", "Build".to_owned()),
        (
            "dialog:acme.tool.setup",
            t!(
                "settings-plugin-dialog-palette",
                name = "Tool",
                title = "Setup"
            ),
        ),
        (
            "page:acme.tool.main",
            t!(
                "settings-plugin-page-palette",
                name = "Tool",
                title = "Main"
            ),
        ),
        (
            "restart:acme.tool",
            t!("settings-plugin-restart-palette", name = "Tool"),
        ),
        (
            "log:acme.tool",
            t!("settings-plugin-log-palette", name = "Tool"),
        ),
        (
            "inputs:acme.tool",
            t!("settings-plugin-remembered-palette", name = "Tool"),
        ),
        (
            "settings:acme.tool",
            t!("settings-plugin-settings-palette", name = "Tool"),
        ),
        (
            "quickOpen",
            winc_keymap::Action::QuickOpen.title().to_owned(),
        ),
    ];
    for (id, _) in expected.iter().rev() {
        app.state.remember_command(id);
    }
    // 记录经状态文件的内容读回后不变。
    app.state = winc_config::State::parse(&app.state.to_json());
    let titles: Vec<_> = expected.iter().map(|(_, title)| title.clone()).collect();
    assert_eq!(recent_titles(&mut app), titles);

    app.config.plugins_active.insert("acme.tool".into(), false);
    reload_plugins(&mut app, &root);
    assert_eq!(recent_titles(&mut app), titles[6..]);
    app.config.plugins_active.insert("acme.tool".into(), true);
    reload_plugins(&mut app, &root);
    assert_eq!(recent_titles(&mut app), titles);

    // 从面板运行的条目以自己的标识移到最前。
    app.open_palette();
    app.overlays.picker.selected = 1;
    app.palette_accept();
    assert!(app.overlays.plugin_input.is_some());
    assert_eq!(app.state.recent_commands()[0], expected[1].0);
    assert_eq!(app.state.recent_commands().len(), expected.len());
    app.clear_recent();
    assert!(app.state.recent_commands().is_empty());
    delete_for_test(&dir).unwrap();
}
