//! 插件命令运行前的确认与运行时输入、运行前保存的先后顺序。

use winc_config::plugin::Permission;
use winit::keyboard::{Key, NamedKey};

use super::*;

const MANIFEST: &str = r#"{
    "id":"acme.clean","name":"Clean","version":"1.0.0","winc":">=0.2.0",
    "permissions":["process"],"contributes":{
        "inputs":[{"key":"target","title":"Target","type":"text","default":"all"}],
        "commands":[
            {"id":"clean","title":"%clean.title%","command":"make","args":["clean"],
             "in":"background","save":"file","confirm":"%clean.confirm%"},
            {"id":"build","title":"Build","command":"make","args":["${input:target}"],
             "in":"background","confirm":"Build the target?"}
        ]
    }
}"#;

fn enable(dir: &Path, file: &Path) -> App {
    let root = dir.join("plugins");
    manifest(&root, "clean", MANIFEST);
    let locales = root.join("clean/locales");
    winc_backend::fs::create_dir_all(&locales).unwrap();
    let table = r#"{"clean.title":"Clean All","clean.confirm":"Delete every build output?"}"#;
    winc_backend::fs::write(locales.join("en-US.json"), table).unwrap();
    winc_backend::fs::write(file, "old").unwrap();
    let mut app = app_with(dir, false);
    app.open_path(file);
    app.config.plugins_enabled = Some(true);
    app.config.plugins_active.insert("acme.clean".into(), true);
    app.state
        .approve_plugin("acme.clean", "1.0.0", &[Permission::Process]);
    app.receive_plugins(Some(Arc::new(PluginCatalog::load(root, &[], || true))));
    app
}

fn press(app: &mut App, key: NamedKey) {
    assert!(app.alert_key(&Key::Named(key), false));
    assert!(app.overlays.alert.is_none());
}

#[test]
fn confirmation_comes_before_saving_and_cancel_runs_nothing() {
    let dir = search_folder("plugin-confirm-save");
    let path = dir.join("notes.txt");
    let mut app = enable(&dir, &path);
    let unsaved = |app: &App, disk: &str| {
        let dirty = app.editor.active().unwrap().is_dirty();
        dirty && winc_backend::fs::read_to_string(&path).unwrap() == disk
    };
    app.run(winc_editor::Command::Insert("new ".to_owned()));

    assert!(app.run_plugin_command(0));
    let alert = app.overlays.alert.as_ref().unwrap();
    assert_eq!(alert.message, "Delete every build output?");
    assert_eq!(alert.detail, "Clean All");
    let titles: Vec<_> = alert.buttons.iter().map(|b| b.title.as_str()).collect();
    assert_eq!(
        titles,
        [
            t!("settings-plugin-command-confirm-run"),
            t!("common-cancel")
        ]
    );
    assert!(unsaved(&app, "old"));
    // 等待回答期间的再次运行被忽略，原来的确认仍可回答。
    assert!(app.run_plugin_command(0));
    press(&mut app, NamedKey::Enter);
    assert!(!app.editor.active().unwrap().is_dirty());
    assert_eq!(app.plugin_runtime.command_runs.background.len(), 1);
    assert_eq!(
        app.plugin_runtime.command_runs.background[0]
            .entry
            .config
            .args,
        ["clean"]
    );

    app.run(winc_editor::Command::Insert("more ".to_owned()));
    assert!(app.run_plugin_command(0));
    press(&mut app, NamedKey::Escape);
    assert!(unsaved(&app, "new old"));
    assert_eq!(app.plugin_runtime.command_runs.background.len(), 1);
    delete_for_test(&dir).unwrap();
}
