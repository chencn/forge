//! 插件的安装、替换与移除：同一标识的多份插件、来源变化与插件目录中的文件夹。

use super::git::write_manifest;
use super::*;

const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";

/// 按配置中登记的开发插件重新读取插件目录。
fn reload(app: &mut App, root: &Path) {
    let dev = app.config.plugins_dev.clone();
    let catalog = PluginCatalog::load(root.to_path_buf(), &dev, || true);
    app.receive_plugins(Some(Arc::new(catalog)));
}

/// 移除清单无法读取的插件时，按文件夹名删除以该标识记下的批准记录和 Git 来源记录。
#[test]
fn removing_a_plugin_with_a_broken_manifest_drops_its_records() {
    let dir = search_folder("plugin-remove-broken");
    let root = dir.join("plugins");
    let folder = root.join("acme.broken");
    winc_backend::fs::create_dir_all(&folder).unwrap();
    winc_backend::fs::write(folder.join("plugin.json"), b"{").unwrap();
    let mut app = plugin_app(&dir, &root);
    app.state.approve_plugin("acme.broken", "1.0.0", &[]);
    let url = "https://example.com/broken.git";
    app.state
        .set_plugin_source("acme.broken", url, COMMIT, None);
    app.remove_plugin(folder.clone());
    assert!(!folder.exists());
    assert_eq!(app.state.plugin_grants("acme.broken", "1.0.0", &[]), None);
    assert_eq!(app.state.plugin_source("acme.broken"), None);
    delete_for_test(&dir).unwrap();
}

/// 以同一来源、相同内容替换插件时保留批准记录与机密设置，本地来源的内容变化时只删除批准记录。
/// 以不同的来源替换同一标识的插件时两者都删除。
#[test]
fn replacing_a_plugin_from_another_source_asks_for_approval_again() {
    use winit::keyboard::{Key, NamedKey};

    let id = "acme.moved";
    let dir = search_folder("plugin-source-change");
    let root = dir.join("plugins");
    let mut app = plugin_app(&dir, &root);
    let source = dir.join("local");
    write_manifest(&source, id, "Moved", "1.0.0");
    app.prepare_plugin(source.clone(), false);
    app.state.approve_plugin(id, "1.0.0", &[]);
    crate::credentials::save_plugin_secret(id, "token", "tok-1");
    let approved = |app: &App| app.state.plugin_grants(id, "1.0.0", &[]).is_some();
    let secret = || crate::credentials::find_plugin_secret(id, "token").is_some();

    reload(&mut app, &root);
    app.prepare_plugin(source.clone(), false);
    assert!(app.alert_key(&Key::Named(NamedKey::Enter), false));
    assert!(approved(&app) && secret());

    winc_backend::fs::write(source.join("extra.txt"), b"new").unwrap();
    reload(&mut app, &root);
    app.prepare_plugin(source.clone(), false);
    assert!(app.alert_key(&Key::Named(NamedKey::Enter), false));
    assert!(!approved(&app) && secret());
    app.state.approve_plugin(id, "1.0.0", &[]);

    let url = "https://example.com/moved.git";
    app.state.set_plugin_source(id, url, COMMIT, None);
    reload(&mut app, &root);
    app.prepare_plugin(source, false);
    assert!(app.alert_key(&Key::Named(NamedKey::Enter), false));
    assert!(!approved(&app) && !secret());
    assert_eq!(app.state.plugin_source(id), None);
    crate::credentials::forget_plugin_secrets(id);
    delete_for_test(&dir).unwrap();
}

/// 以新插件标识命名的文件夹中是另一个插件时不替换它，新插件装入加了后缀的文件夹。
#[test]
fn a_folder_named_after_a_new_plugin_but_holding_another_is_kept() {
    let dir = search_folder("plugin-install-taken-folder");
    let root = dir.join("plugins");
    write_manifest(&root.join("acme.new"), "acme.other", "Other", "1.0.0");
    let mut app = plugin_app(&dir, &root);
    write_manifest(&dir.join("new"), "acme.new", "New", "1.0.0");
    app.prepare_plugin(dir.join("new"), false);
    assert!(app.overlays.alert.is_none());
    let manifest_in = |folder: &str| {
        winc_backend::fs::read_to_string(root.join(folder).join("plugin.json")).unwrap()
    };
    assert!(manifest_in("acme.new").contains("acme.other"));
    assert!(manifest_in("acme.new-2").contains(r#""id":"acme.new""#));
    delete_for_test(&dir).unwrap();
}

/// 替换插件时异常退出、旧版本已移入临时目录而新版本尚未移入的，清理临时目录时放回旧版本。
/// 插件文件夹已存在时不放回，标记为空时保留临时目录。
#[test]
fn cleanup_restores_a_plugin_left_in_an_interrupted_replace() {
    use crate::app::plugins::cleanup_stale_temps;

    let dir = search_folder("plugin-interrupted-replace");
    let root = dir.join("plugins");
    let stage = |name: &str, marker: &str| {
        let stage = root.join(format!("~winc-plugin-999999-{name}"));
        write_manifest(&stage.join("previous"), "acme.kept", "Kept", "1.0.0");
        winc_backend::fs::write(stage.join(".winc-keep"), marker.as_bytes()).unwrap();
        stage
    };
    let (lost, present, kept) = (
        stage("1", "acme.kept"),
        stage("2", "acme.kept"),
        stage("3", ""),
    );
    cleanup_stale_temps(&root);
    assert!(root.join("acme.kept/plugin.json").is_file());
    assert!(!lost.exists() && !present.exists());
    assert!(kept.join("previous/plugin.json").is_file());
    delete_for_test(&dir).unwrap();
}

/// 开发中的插件改了版本和权限声明后保持开启。新声明的权限在提示中允许之后才授予。
#[test]
fn a_development_plugin_stays_on_when_its_version_and_permissions_change() {
    let dir = search_folder("plugin-dev-approval");
    let root = dir.join("plugins");
    let dev = dir.join("source");
    let write = |version: &str, permissions: &str| {
        let json = format!(
            r#"{{"id":"acme.dev","name":"Dev","version":"{version}","winc":">=0.2.0",
            "permissions":{permissions},
            "contributes":{{"formatters":[{{"language":"python","command":"ruff format -"}}]}}}}"#
        );
        winc_backend::fs::create_dir_all(&dev).unwrap();
        winc_backend::fs::write(dev.join("plugin.json"), json.as_bytes()).unwrap();
    };
    write("1.0.0", "[]");
    let mut app = plugin_app(&dir, &root);
    app.config.plugins_dev = vec![dev.clone()];
    app.config.plugins_active.insert("acme.dev".into(), true);
    let key = winc_config::ApprovalKey {
        id: "acme.dev",
        development: Some(&dev),
    };
    app.state.approve_plugin(key, "1.0.0", &[]);
    let on =
        |app: &App| app.settings.listed.plugin_details[0].starts_with(t!("settings-plugin-on"));
    let formatter = |app: &App| app.format_command(Task::Format, "python", None).2.is_some();

    write("1.1.0", "[]");
    reload(&mut app, &root);
    assert!(on(&app));
    assert!(app.notices.is_empty());

    write("1.2.0", r#"["process"]"#);
    reload(&mut app, &root);
    assert!(on(&app) && !formatter(&app));
    let notice = app.notices.top().unwrap();
    let expected = t!(
        "settings-plugin-new-permissions",
        name = "Dev",
        permissions = winc_config::plugin::Permission::Process.label()
    );
    assert_eq!(notice.text, expected);
    let id = notice.id;
    let historical = notice.action.clone().unwrap();
    app.run_notice_action(id);
    assert!(on(&app) && formatter(&app));

    use winc_config::plugin::Permission;
    app.state.set_plugin_grant(
        key,
        "1.2.0",
        &[Permission::Process],
        &Permission::Process,
        false,
    );
    app.refresh_plugins();
    assert!(!formatter(&app));
    app.perform_notice_action(historical.clone());
    assert!(!formatter(&app));

    write("1.2.0", "[]");
    reload(&mut app, &root);
    write("1.2.0", r#"["process"]"#);
    reload(&mut app, &root);
    app.perform_notice_action(historical);
    assert!(!formatter(&app));
    let id = app.notices.top().unwrap().id;
    app.run_notice_action(id);
    assert!(formatter(&app));
    delete_for_test(&dir).unwrap();
}

#[test]
fn disabled_development_plugin_rejects_an_old_permission_prompt() {
    let dir = search_folder("plugin-dev-disabled-grant");
    let root = dir.join("plugins");
    let dev = dir.join("source");
    let write = |version: &str, permissions: &str| {
        let json = format!(
            r#"{{"id":"acme.dev","name":"Dev","version":"{version}","winc":">=0.2.0",
            "permissions":{permissions},
            "contributes":{{"formatters":[{{"language":"python","command":"ruff format -"}}]}}}}"#
        );
        winc_backend::fs::create_dir_all(&dev).unwrap();
        winc_backend::fs::write(dev.join("plugin.json"), json.as_bytes()).unwrap();
    };
    write("1.0.0", "[]");
    let mut app = plugin_app(&dir, &root);
    app.config.plugins_dev = vec![dev.clone()];
    app.config.plugins_active.insert("acme.dev".into(), true);
    let key = winc_config::ApprovalKey {
        id: "acme.dev",
        development: Some(&dev),
    };
    app.state.approve_plugin(key, "1.0.0", &[]);
    let on =
        |app: &App| app.settings.listed.plugin_details[0].starts_with(t!("settings-plugin-on"));
    let formatter = |app: &App| app.format_command(Task::Format, "python", None).2.is_some();

    write("1.2.0", r#"["process"]"#);
    reload(&mut app, &root);
    assert!(on(&app) && !formatter(&app));
    let id = app.notices.top().unwrap().id;
    let historical = app.notices.top().unwrap().action.clone().unwrap();
    app.set_plugin(0, false);
    assert!(!on(&app));
    app.run_notice_action(id);
    assert!(!on(&app));
    app.perform_notice_action(historical);
    app.set_plugin(0, true);
    assert!(on(&app) && !formatter(&app));
    delete_for_test(&dir).unwrap();
}

/// 与已安装插件同标识的开发插件不沿用已安装插件的批准。取消登记开发插件后，已安装插件的批准
/// 记录不变，插件仍然开启。
#[test]
fn a_development_checkout_leaves_the_installed_approval_alone() {
    let dir = search_folder("plugin-dev-installed-approval");
    let root = dir.join("plugins");
    let dev = dir.join("source");
    let write = |folder: &Path, version: &str| {
        let json = format!(
            r#"{{"id":"acme.zig","name":"Zig","version":"{version}","winc":">=0.2.0",
            "permissions":["process"]}}"#
        );
        winc_backend::fs::create_dir_all(folder).unwrap();
        winc_backend::fs::write(folder.join("plugin.json"), json.as_bytes()).unwrap();
    };
    write(&root.join("acme.zig"), "1.0.0");
    write(&dev, "1.1.0");
    let process = [winc_config::plugin::Permission::Process];
    let mut app = plugin_app(&dir, &root);
    app.config.plugins_active.insert("acme.zig".into(), true);
    app.state.approve_plugin("acme.zig", "1.0.0", &process);
    let on =
        |app: &App| app.settings.listed.plugin_details[0].starts_with(t!("settings-plugin-on"));

    app.config.plugins_dev = vec![dev.clone()];
    reload(&mut app, &root);
    assert!(!on(&app));
    assert!(
        app.state
            .plugin_grants("acme.zig", "1.0.0", &process)
            .is_some()
    );

    app.remove_plugin(dev.clone());
    reload(&mut app, &root);
    assert!(app.config.plugins_dev.is_empty());
    assert!(on(&app));
    delete_for_test(&dir).unwrap();
}

#[test]
fn project_prompt_is_bound_to_the_approved_plugin_instance() {
    let dir = search_folder("project-prompt-plugin-instance");
    let root = dir.join("plugins");
    let dev = dir.join("development");
    let project = dir.join("project");
    let installed = root.join("tool");
    for (folder, name) in [(&installed, "Installed"), (&dev, "Development")] {
        winc_backend::fs::create_dir_all(folder).unwrap();
        let manifest =
            format!(r#"{{"id":"tool","name":"{name}","version":"1.0.0","winc":">=0.2.0"}}"#);
        winc_backend::fs::write(folder.join("plugin.json"), manifest).unwrap();
    }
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
    let dev = winc_editor::canonical_path(&dev);
    app.state.approve_plugin(
        winc_config::ApprovalKey {
            id: "tool",
            development: Some(&dev),
        },
        "1.0.0",
        &[],
    );
    let key = app.editor.root().unwrap().join(".winc/plugins/tool");
    app.state.approve_command_only(&key, "on");
    reload(&mut app, &root);
    assert!(!app.plugin_on(0));
    let old = app.notices.top().unwrap();
    assert!(old.text.contains("Installed"));
    let old = old.id;
    app.open_notice_history();
    app.config.plugins_dev = vec![dev];
    reload(&mut app, &root);
    let development = (0..)
        .map_while(|index| app.plugin_row(index).map(|(name, _)| (index, name)))
        .find(|(_, name)| *name == "Development")
        .unwrap()
        .0;
    let current = app.notices.top().unwrap();
    assert!(current.text.contains("Development"));
    let current = current.id;
    app.notice_history_accept();
    assert!(!app.plugin_on(development));
    app.run_notice_action(old);
    assert!(!app.plugin_on(development));
    app.run_notice_action(current);
    assert!(app.plugin_on(development));
    let decision = dir.join("state.json");
    app.state.save_to(&decision).unwrap();
    app.store.state_path = Some(decision);
    app.reload_state();
    assert!(app.plugin_on(development));
    app.config.plugins_dev.clear();
    reload(&mut app, &root);
    assert!(!app.plugin_on(0));
    assert!(app.notices.top().unwrap().text.contains("Installed"));
    delete_for_test(&dir).unwrap();
}
