//! 独立插件设置页的导航、搜索、持久化和离屏截图。

use std::collections::BTreeMap;

use winc_config::Json;
use winc_config::plugin::SettingType;

use super::*;

const PLUGIN_ID: &str = "acme.tools";
const SETTINGS_MANIFEST: &str = r#"{
    "id": "acme.tools",
    "name": "Build Tools",
    "version": "1.2.0",
    "winc": ">=0.2.0",
    "description": "Local tools for building and checking a project.",
    "contributes": {
        "settings": [
            {"key":"target","title":"Target name","description":"Default executable name.",
             "type":"string","default":"app"},
            {"key":"warnings","title":"Show warnings","description":"Report build warnings.",
             "type":"boolean","default":true},
            {"key":"jobs","title":"Parallel jobs","type":"number","default":4},
            {"key":"profile","title":"Build profile","description":"Optimisation policy.",
             "type":"choice","default":"Debug","options":["Debug","Release"]}
        ],
        "inputs": [
            {"key":"last-target","title":"Last target","type":"text"}
        ]
    }
}"#;
const TEXT: Setting = Setting::PluginValue(1, 0, SettingType::String);
const SWITCH: Setting = Setting::PluginValue(1, 1, SettingType::Boolean);
const NUMBER: Setting = Setting::PluginValue(1, 2, SettingType::Number);

fn reload(app: &mut App, dir: &Path) {
    app.receive_plugins(Some(Arc::new(PluginCatalog::load(
        dir.join("plugins"),
        &[],
        || true,
    ))));
}

fn plugin_settings_app(dir: &Path, dark: bool) -> App {
    let plugins = dir.join("plugins");
    manifest(&plugins, "broken", "{");
    manifest(&plugins, "tools", SETTINGS_MANIFEST);
    manifest(
        &plugins,
        "theme",
        r#"{"id":"acme.visual","name":"Example theme","version":"1.0.0","winc":">=0.2.0"}"#,
    );
    let mut app = app_with(dir, dark);
    app.config.plugins_enabled = Some(true);
    app.config.plugins_active.insert("acme.visual".into(), true);
    app.state.approve_plugin("acme.visual", "1.0.0", &[]);
    reload(&mut app, dir);
    app.open_settings();
    app.settings_show_page(SettingsPage::Plugins);
    app
}

#[test]
fn plugin_settings_edit_and_reset_preserve_project_inputs() {
    let dir = search_folder("plugin-settings-persistence");
    let mut app = plugin_settings_app(&dir, false);
    let config_path = dir.join("config.json");
    app.store.config_path = Some(config_path.clone());
    let project = app.editor.root().unwrap().to_path_buf();
    let state_values = BTreeMap::from([("last-target".into(), Json::String("build-local".into()))]);
    app.state
        .remember_plugin_inputs(Some(&project), PLUGIN_ID, state_values.clone(), true);
    app.refresh_plugins();

    click_part(
        &mut app,
        SettingsPart::PluginTab(crate::layout::PluginTab::Installed),
    );
    click_part(&mut app, SettingsPart::PluginSelect(1));
    click_part(
        &mut app,
        SettingsPart::InstalledDetailTab(crate::layout::InstalledDetailTab::Settings),
    );
    assert!(!app.switch_on(Setting::Plugin(1)));
    app.settings.plugin_detail_fade = None;
    app.settings.plugin_tab_slide = None;
    paint(&mut app);
    shoot_if_asked(&mut app, "settings-plugins-installed-settings");
    click_part(&mut app, SettingsPart::Field(TEXT));
    app.edit_field(|field| field.insert("build-global"));
    app.settings_commit_field();
    click_part(&mut app, SettingsPart::Switch(SWITCH));
    let (saved, _) = Config::load_from(&config_path);
    assert_eq!(
        saved.plugins_settings[PLUGIN_ID],
        BTreeMap::from([
            ("target".into(), Json::String("build-global".into())),
            ("warnings".into(), Json::Bool(false))
        ])
    );
    assert_eq!(
        app.state.plugin_inputs(Some(&project), PLUGIN_ID),
        Some(&state_values)
    );

    paint(&mut app);
    click_part(&mut app, SettingsPart::Reset(TEXT));
    let (saved, _) = Config::load_from(&config_path);
    assert_eq!(
        saved.plugins_settings[PLUGIN_ID],
        BTreeMap::from([("warnings".into(), Json::Bool(false))])
    );
    assert_eq!(app.plugin_value_text(TEXT).as_deref(), Some("app"));

    click_part(&mut app, SettingsPart::Field(NUMBER));
    app.edit_field(|field| field.insert("8"));
    app.settings_commit_field();
    let (saved, _) = Config::load_from(&config_path);
    assert_eq!(saved.plugins_settings[PLUGIN_ID].len(), 2);
    click_part(&mut app, SettingsPart::Action(Setting::PluginResetAll(1)));
    let (saved, _) = Config::load_from(&config_path);
    assert!(!saved.plugins_settings.contains_key(PLUGIN_ID));
    assert!(app.switch_on(SWITCH));
    assert_eq!(app.plugin_value_text(NUMBER).as_deref(), Some("4"));
    assert_eq!(
        app.state.plugin_inputs(Some(&project), PLUGIN_ID),
        Some(&state_values)
    );
    delete_for_test(&dir).unwrap();
}
