//! 插件页及工具选择。

mod authoring;
mod code;
mod code_asks;
mod code_edit;
mod code_host;
mod code_nodes;
mod code_notes;
mod commands;
mod community;
mod confirm;
mod docs;
mod editor_defaults;
mod file_pages;
mod git;
mod github;
mod highlighting;
mod inputs;
mod interface;
mod key_when;
mod lifecycle;
mod overflow;
mod page;
mod palette;
mod pickers;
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

fn text(value: &str) -> Json {
    Json::String(value.into())
}

pub(super) use crate::app::plugins::code::messages::{notification, request};

fn node(kind: &str, fields: &[(&str, Json)]) -> Json {
    let mut map = vec![("type", text(kind))];
    map.extend(fields.iter().map(|(key, value)| (*key, value.clone())));
    Json::object(map)
}

fn reload_plugins(app: &mut App, root: &Path) {
    app.receive_plugins(Some(Arc::new(PluginCatalog::load(
        root.to_path_buf(),
        &[],
        || true,
    ))));
}

fn plugin_app(dir: &Path, root: &Path) -> App {
    let mut app = app_with(dir, false);
    app.config.plugins_enabled = Some(true);
    reload_plugins(&mut app, root);
    app
}

fn enable_catalog(app: &mut App, ids: &[&str], catalog: Arc<PluginCatalog>) {
    app.config.plugins_enabled = Some(true);
    for id in ids {
        app.config.plugins_active.insert((*id).to_owned(), true);
        let development = catalog.development_folder(id);
        let key = winc_config::ApprovalKey { id, development };
        app.state.approve_plugin(key, "1.0.0", &[]);
    }
    app.receive_plugins(Some(catalog));
}

/// 打开插件可用的窗口，登记插件 `acme.a` 已启动。
fn app_with_plugin(dir: &Path) -> App {
    let mut app = plugin_app(dir, &dir.join("plugins"));
    app.code_fake_start("acme.a", "python3 main.py");
    app
}

/// 取走插件 `acme.a` 收到的消息，直到有一条的标识为 `id` 或过了 `wait`。
fn reply_to(app: &mut App, id: &str, wait: std::time::Duration) -> Option<Json> {
    let until = std::time::Instant::now() + wait;
    while std::time::Instant::now() < until {
        app.code_wake("acme.a");
        let sent = app.code_fake_sent("acme.a");
        let found = (sent.iter())
            .filter_map(|body| Json::parse(body))
            .find(|message| message.get("id") == Some(&text(id)));
        if found.is_some() {
            return found;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    None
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
    let notice = app.notices.top().unwrap();
    assert_eq!(notice.text, request);
    let old_id = notice.id;
    let previous = notice.action.clone().unwrap();
    let config = project.join(".winc/config.json");
    winc_backend::fs::write(&config, br#"{"plugins":{"active":{"tool":false}}}"#).unwrap();
    app.load_project_plugins();
    winc_backend::fs::write(&config, br#"{"plugins":{"active":{"tool":true}}}"#).unwrap();
    app.load_project_plugins();
    app.perform_notice_action(previous);
    assert!(!app.plugin_on(0));
    assert_ne!(app.notices.top().unwrap().id, old_id);
    app.run_notice_action(old_id);
    assert!(!app.plugin_on(0));
    assert_eq!(app.notices.take_text().as_deref(), Some(request.as_str()));
    assert_eq!(
        app.notices
            .history()
            .iter()
            .filter(|logged| logged.text == request)
            .count(),
        2
    );
    app.open_notice_history();
    let mut rejected = app.state.clone();
    let slot = app.editor.root().unwrap().join(".winc/plugins/tool");
    rejected.approve_command_only(&slot, "off");
    app.notice_history_accept();
    assert!(app.plugin_on(0));
    assert_eq!(app.config.plugins_active.get("tool"), Some(&false));

    let state_path = dir.join("state.json");
    rejected.save_to(&state_path).unwrap();
    app.store.state_path = Some(state_path);
    app.reload_state();
    assert!(!app.plugin_on(0));
    app.store.state_path = None;

    // 关闭后记下决定，不再开启，也不再提示。
    app.set_plugin(0, false);
    app.load_project_plugins();
    assert!(!app.plugin_on(0));
    assert_eq!(app.notices.take_text(), None);
    app.open_notice_history();
    app.notice_history_accept();
    assert!(!app.plugin_on(0));
    app.set_plugin(0, true);
    assert!(app.plugin_on(0));
    delete_for_test(&dir).unwrap();
}

#[test]
fn project_consent_notifies_pending_development_permissions() {
    use winc_config::{ApprovalKey, plugin::Permission};

    let dir = search_folder("plugin-project-dev-pending");
    let dev = dir.join("dev-tool");
    winc_backend::fs::create_dir_all(&dev).unwrap();
    winc_backend::fs::write(
        dev.join("plugin.json"),
        br#"{"id":"dev.tool","name":"DevTool","version":"1.1.0","winc":">=0.2.0","permissions":["file"]}"#,
    )
    .unwrap();
    let project = dir.join("project");
    winc_backend::fs::create_dir_all(project.join(".winc")).unwrap();
    winc_backend::fs::write(
        project.join(".winc/config.json"),
        br#"{"plugins":{"active":{"dev.tool":true}}}"#,
    )
    .unwrap();
    let mut app = app_with(&project, false);
    app.config.plugins_enabled = Some(true);
    app.config.plugins_active.insert("dev.tool".into(), false);
    let key = ApprovalKey {
        id: "dev.tool",
        development: Some(dev.as_path()),
    };
    app.state.approve_plugin(key, "1.0.0", &[]);
    let root = dir.join("plugins");
    app.receive_plugins(Some(Arc::new(PluginCatalog::load(
        root,
        std::slice::from_ref(&dev),
        || true,
    ))));

    assert!(!app.plugin_on(0));
    let notice = app.notices.top().unwrap();
    assert_eq!(
        notice.text,
        t!("settings-plugin-project-request", name = "DevTool")
    );
    let allow = notice.action.clone().unwrap();
    app.perform_notice_action(allow);
    assert!(app.plugin_on(0));
    let expected = t!(
        "settings-plugin-new-permissions",
        name = "DevTool",
        permissions = Permission::WorkspaceFiles.label()
    );
    assert_eq!(
        app.notices.top().map(|n| n.text.as_str()),
        Some(expected.as_str())
    );
    delete_for_test(&dir).unwrap();
}
