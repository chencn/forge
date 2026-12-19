//! 插件代码片段的补全、面板、快捷键、热重载和停用测试。

use winc_backend::fs;

use super::*;
use crate::keymap::Action;

const VERSION: &str = "1.0.0";

fn enable(app: &mut App, ids: &[&str], catalog: Arc<PluginCatalog>) {
    app.config.plugins_enabled = Some(true);
    for id in ids {
        app.config.plugins_active.insert((*id).to_owned(), true);
        let development = catalog.development_folder(id);
        let key = winc_config::ApprovalKey { id, development };
        app.state.approve_plugin(key, VERSION, &[]);
    }
    app.receive_plugins(Some(catalog));
}

fn selection_ranges(app: &App) -> Vec<(usize, usize)> {
    app.editor
        .active()
        .unwrap()
        .selections()
        .0
        .iter()
        .map(|s| (s.from(), s.to()))
        .collect()
}

#[test]
fn plugin_snippets_reload_disable_escape_path_and_module_off() {
    let dir = search_folder("plugin-snippets-lifecycle");
    let root = dir.join("plugins");
    let dev = dir.join("dev/live");
    let outside = dir.join("outside.json");
    fs::write(
        &outside,
        br#"{ "Secret": { "prefix": "secret", "body": "leaked" } }"#,
    )
    .unwrap();
    fs::create_dir_all(dev.join("snippets")).unwrap();
    fs::write(
        dev.join("plugin.json"),
        br#"{
            "id": "acme.live",
            "name": "Live Snippets",
            "version": "1.0.0",
            "winc": ">=0.2.0",
            "contributes": {
                "snippets": [
                    { "language": "rust", "path": "snippets/live.json" },
                    { "language": "rust", "path": "../outside.json" },
                    { "language": "rust", "path": "snippets/link.json" },
                    { "language": "rust", "path": "snippets/missing.json" }
                ]
            }
        }"#,
    )
    .unwrap();
    fs::write(
        dev.join("snippets/live.json"),
        br#"{
            "Old": { "prefix": "oldsnip", "body": "old_body()" },
            "Broken": { "prefix": "bad", "body": "${1:unclosed" }
        }"#,
    )
    .unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, dev.join("snippets/link.json")).unwrap();

    let file = dir.join("lib.rs");
    fs::write(&file, b"").unwrap();
    let mut app = app_with(&file, false);

    // 模块关闭时不读取也不创建插件状态，命令与补全皆不可用。
    assert!(!app.plugins_enabled());
    assert!(app.plugins.is_none());
    assert!(!app.snippet_completion_available());
    assert!(!app.action_available(Action::InsertSnippet));
    let initial = Arc::new(PluginCatalog::load(
        root.clone(),
        std::slice::from_ref(&dev),
        || true,
    ));
    app.receive_plugins(Some(Arc::clone(&initial)));
    assert!(app.plugins.is_none());
    assert!(!app.snippet_completion_available());

    // 开启模块并启用开发插件后，合法片段入索引，越界路径、缺失文件和错误正文记入问题列表。
    enable(&mut app, &["acme.live"], initial);
    assert!(app.snippet_completions("rust", "old").next().is_some());
    assert!(app.snippet_completions("rust", "secret").next().is_none());
    assert!(app.snippet_completions("rust", "bad").next().is_none());
    assert!(plugin_has_problem(&app, 0, "snippets/missing.json"));
    assert!(plugin_has_problem(&app, 0, "Broken"));
    #[cfg(unix)]
    assert!(plugin_has_problem(&app, 0, "snippets/link.json"));

    // 修改开发插件片段文件并重新加载，索引替换为新内容。
    fs::write(
        dev.join("snippets/live.json"),
        br#"{ "Fresh": { "prefix": "freshsnip", "body": "fresh_body()" } }"#,
    )
    .unwrap();
    let reloaded = Arc::new(PluginCatalog::load(root, &[dev], || true));
    app.receive_plugins(Some(reloaded));
    assert!(app.snippet_completions("rust", "old").next().is_none());
    assert!(app.snippet_completions("rust", "fresh").next().is_some());

    // 关闭该插件后，索引随之清空。
    app.set_plugin(0, false);
    assert!(app.snippet_completions("rust", "fresh").next().is_none());
    assert!(!app.snippet_completion_available());

    delete_for_test(&dir).unwrap();
}

#[test]
fn customize_snippet_appends_the_entry_and_keeps_existing_entries() {
    let dir = search_folder("user-snippets-customize");
    let root = dir.join("plugins");
    manifest(
        &root,
        "kit",
        r#"{
            "id": "acme.kit",
            "name": "Kit",
            "version": "1.0.0",
            "winc": ">=0.2.0",
            "contributes": {
                "snippets": [{ "language": "rust", "path": "snippets/rust.json" }]
            }
        }"#,
    );
    fs::create_dir_all(root.join("kit/snippets")).unwrap();
    fs::write(
        root.join("kit/snippets/rust.json"),
        br#"{
            "Helper": {
                "prefix": ["hp", "helper"],
                "body": ["fn helper() {", "\t$0", "}"],
                "description": "Helper function"
            }
        }"#,
    )
    .unwrap();
    let user = dir.join("config/snippets/rust.json");
    let existing = r#"{
  // 保留这一行
  "Keep": { "prefix": "keep", "body": "keep" }
}
"#;
    fs::create_dir_all(user.parent().unwrap()).unwrap();
    fs::write(&user, existing).unwrap();
    let file = dir.join("lib.rs");
    fs::write(&file, b"").unwrap();

    let mut app = app_with(&file, false);
    app.store.config_path = Some(dir.join("config/config.json"));
    let catalog = Arc::new(PluginCatalog::load(root, &[], || true));
    enable(&mut app, &["acme.kit"], catalog);
    app.close_settings();

    // 片段选择器中按右键打开片段菜单，打开了目录时另有「自定义到项目」。
    let customize = |app: &mut App, project: bool| {
        app.open_path(&file);
        app.open_snippet_picker();
        assert!(app.picker_side(true));
        let commands = menu_commands(app);
        let offered = [false, true].map(|project| (MenuCommand::CustomizeSnippet(project), true));
        assert_eq!(commands, offered);
        app.run_menu_command(MenuCommand::CustomizeSnippet(project));
        assert!(!app.overlays.picker.open);
    };
    customize(&mut app, false);
    let added = r#"{
  // 保留这一行
  "Keep": { "prefix": "keep", "body": "keep" },
  "Helper": {
    "prefix": [
      "hp",
      "helper"
    ],
    "body": [
      "fn helper() {",
      "\t$0",
      "}"
    ],
    "description": "Helper function"
  }
}
"#;
    assert_eq!(fs::read_to_string(&user).unwrap(), added);
    let doc = app.editor.active().unwrap();
    assert_eq!(doc.path.as_deref(), Some(user.as_path()));
    assert!(!doc.is_dirty());
    let key = added[..added.find("\"Helper\"").unwrap()].chars().count();
    assert_eq!(selection_ranges(&app), [(key, key)]);

    // 已有同名的项时不改动文件，光标放在这一项上。
    customize(&mut app, false);
    assert_eq!(fs::read_to_string(&user).unwrap(), added);
    assert_eq!(selection_ranges(&app), [(key, key)]);

    // 自定义到项目时新建项目片段文件。
    customize(&mut app, true);
    let project = fs::read_to_string(dir.join(".winc/snippets/rust.json")).unwrap();
    assert!(project.starts_with("{\n  \"Helper\": {\n"), "{project}");

    delete_for_test(&dir).unwrap();
}
