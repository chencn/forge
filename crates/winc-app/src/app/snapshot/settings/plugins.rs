//! 插件页及工具选择。

mod authoring;
mod commands;
mod community;
mod confirm;
mod docs;
mod editor_defaults;
mod git;
mod github;
mod highlighting;
mod inputs;
mod interface;
mod key_when;
mod lifecycle;
mod overflow;
mod page;
#[cfg(unix)] // 用 `sh` 作为一定能在 `PATH` 中找到的程序
mod requires;
mod runs;
mod secrets;
mod snippets;
mod sources;
mod when;

use std::sync::Arc;

use winc_config::{Json, plugin::SettingType};
use winc_editor::format::Task;
use winc_i18n::t;

use super::*;
use crate::app::plugins::PluginCatalog;

fn manifest(root: &Path, id: &str, text: &str) {
    let folder = root.join(id);
    winc_backend::fs::create_dir_all(&folder).unwrap();
    winc_backend::fs::write(folder.join("plugin.json"), text.as_bytes()).unwrap();
}

fn show_row(app: &mut App, setting: Setting) {
    let layout = app.settings_layout();
    let row = layout.row(setting).unwrap().row;
    let midpoint = row.y + row.h / 2.0;
    app.settings_scroll_by(layout.body.y + layout.body.h / 2.0 - midpoint);
}

fn plugin_has_problem(app: &App, index: usize, text: &str) -> bool {
    app.settings.listed.plugin_details_page[index]
        .problems
        .iter()
        .any(|problem| problem.contains(text))
}

#[test]
fn a_project_turns_on_a_disabled_plugin_only_after_consent() {
    let dir = search_folder("plugin-project-consent");
    let root = dir.join("plugins");
    manifest(
        &root,
        "tool",
        r#"{"id":"tool","name":"Tool","version":"1.0.0","winc":">=0.2.0"}"#,
    );
    let project = dir.join("project");
    winc_backend::fs::create_dir_all(project.join(".winc")).unwrap();
    winc_backend::fs::write(
        project.join(".winc/config.json"),
        br#"{"plugins":{"active":{"tool":true}}}"#,
    )
    .unwrap();
    let mut app = app_with(&project, false);
    app.config.plugins_enabled = Some(true);
    app.config.plugins_active.insert("tool".into(), false);
    app.state.approve_plugin("tool", "1.0.0", &[]);
    app.receive_plugins(Some(Arc::new(PluginCatalog::load(root, &[], || true))));

    assert!(!app.plugin_on(0));
    let request = t!("settings-plugin-project-request", name = "Tool");
    assert_eq!(app.notices.take_text(), Some(request));
    app.set_plugin(0, true);
    assert!(app.plugin_on(0));
    assert_eq!(app.config.plugins_active.get("tool"), Some(&false));

    // 关闭后记下决定，不再开启，也不再提示。
    app.set_plugin(0, false);
    app.load_project_plugins();
    assert!(!app.plugin_on(0));
    assert_eq!(app.notices.take_text(), None);
    delete_for_test(&dir).unwrap();
}
