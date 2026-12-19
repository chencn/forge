//! 通用页的「设置文件」一组：导出配置文件，以及导入导出的文件替换当前的设置。

use super::*;
use crate::app::workspace::files::Pick;
use crate::keymap::Action;

/// 返回用 `dir` 下的 `config.json` 作为配置文件的窗口。
fn app_with_config(dir: &Path) -> App {
    let mut app = app_with(dir, false);
    app.store.config_path = Some(dir.join("config.json"));
    app
}

/// 导入后立即改用文件中的设置和快捷键，原配置另存为备份；之后在设置页中的修改写在导入的配置上。
#[test]
fn imported_settings_replace_the_current_ones() {
    let dir = search_folder("settings-transfer-import");
    let mut app = app_with_config(&dir);
    app.settings_toggle(Setting::WordWrap);
    let old = std::fs::read_to_string(dir.join("config.json")).unwrap();
    let paste = crate::keymap::shortcut(Action::Paste);
    let from = dir.join("settings.json");
    let text = r#"{
  // 换一台设备上的设置
  "editor": { "size": 18 },
  "keyboard": { "shortcuts": { "paste": ["ctrl+alt+v"] } }
}
"#;
    std::fs::write(&from, text).unwrap();

    app.on_picked(Pick::ImportSettings, Some(from));
    assert_eq!(app.config.editor_size, Some(18.0));
    assert_eq!(app.config.word_wrap, None);
    assert_eq!(app.fonts.code, 18.0);
    assert_ne!(crate::keymap::shortcut(Action::Paste), paste);
    assert_eq!(
        std::fs::read_to_string(dir.join("config.json")).unwrap(),
        text
    );
    let backup = dir.join("config.json.bak");
    assert_eq!(std::fs::read_to_string(&backup).unwrap(), old);
    assert_eq!(app.notices.kind(), Some(NoticeKind::Info));
    let notice = app.notices.text().map(str::to_owned).unwrap();
    assert!(notice.contains(&backup.display().to_string()), "{notice}");

    app.settings_toggle(Setting::WordWrap);
    let (config, _) = Config::load_from(&dir.join("config.json"));
    assert_eq!(
        (config.editor_size, config.word_wrap),
        (Some(18.0), Some(true))
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

/// 用户配置和项目配置同名时，提示只跳转到实际出错的文件和数组项。
#[test]
fn config_notice_opens_the_reported_file_and_nested_value() {
    let dir = sample_folder("config-notice-target");
    let mut app = app_with_config(&dir);
    let path = dir.join("config.json");
    let source = r#"{
  "lsp": {"commands": {
    "rust": ["工𠮷具", 42]
  }, "servers": {"gopls": {"usePlaceholders": true}}}
}"#;
    std::fs::write(&path, source).unwrap();
    let other = winc_config::project_config_path(&dir);
    std::fs::create_dir_all(other.parent().unwrap()).unwrap();
    std::fs::write(&other, "{}").unwrap();
    app.open_path(&other);
    let (_, problems) = Config::load_from(&path);
    app.config_notice(&problems);
    app.run_notice_action(app.notices.top().unwrap().id);
    let doc = app.editor.active().unwrap();
    let offset = source.split_once("42").unwrap().0.chars().count();
    assert_eq!(doc.path.as_ref(), Some(&path));
    assert_eq!(doc.selection.from(), offset);
    assert_eq!(
        doc.plugin_diagnostics(0..usize::MAX)
            .next()
            .unwrap()
            .0
            .start,
        offset
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn switching_settings_context_writes_the_language_server_command_to_the_selected_host() {
    use crate::winc::{SettingsTarget, Winc};

    let dir = sample_folder("settings-lsp-host-context");
    let path = dir.join("config.json");
    let mut winc = Winc::new(None, None);
    let local = winc.add_detached(app_with(&dir, false));
    let remote = winc.add_detached(app_with(&dir, false));
    let settings = winc.add_detached(App::for_test(
        winc_editor::Editor::default(),
        Config::default(),
    ));
    let app = winc.app(settings);
    app.window.settings_only = true;
    app.config.lsp_enabled = Some(true);
    app.store.config_path = Some(path.clone());
    app.set_lsp_settings_context(Some((local, dir.clone())));
    app.open_settings_local(SettingsTarget::Default);
    app.settings_start_editing(Setting::LspCommand("rust", 0));
    assert!(app.settings.editing.is_some());

    let host = winc_backend::Target::new("review@example.invalid").unwrap();
    app.set_lsp_settings_context(Some((
        remote,
        winc_backend::virtual_path(&host, b"/project"),
    )));
    app.open_settings_local(SettingsTarget::Default);
    assert!(app.settings.editing.is_none());
    app.settings_commit_lsp("rust", 0, Some("fixture-ls".into()));
    let (saved, _) = Config::load_from(&path);
    assert!(!saved.lsp_commands.contains_key("rust"));
    assert_eq!(
        saved.host(host.as_str()).unwrap().lsp_commands["rust"][0].line,
        "fixture-ls"
    );

    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(unix)]
#[test]
fn saving_user_configuration_from_the_editor_restricts_destination_permissions() {
    use std::os::unix::fs::PermissionsExt;
    use winc_editor::Command;

    let dir = sample_folder("settings-editor-permissions");
    let config = dir.join("config.json");
    let draft = dir.join("draft.json");
    std::fs::write(&config, "").unwrap();
    std::fs::write(&draft, "").unwrap();
    let mut app = app_with_config(&dir);
    let text =
        r#"{"lsp":{"commands":{"rust":{"command":"fixture-ls","env":{"FIXTURE":"test-only"}}}}}"#;
    for (source, to) in [(&config, None), (&draft, Some(config.clone()))] {
        std::fs::set_permissions(&config, std::fs::Permissions::from_mode(0o644)).unwrap();
        app.open_path(source);
        let id = app.editor.active().unwrap().id;
        app.run(Command::Insert(text.into()));
        assert!(app.save_document(id, to));
        assert_eq!(
            std::fs::metadata(&config).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    assert_eq!(std::fs::read_to_string(config).unwrap(), text);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn user_config_saves_only_encodings_that_startup_accepts() {
    use crate::app::input::context_menu::MenuCommand;
    use winc_editor::encoding::CHOICES;
    use winc_editor::{Command, Encoding};

    let dir = sample_folder("settings-editor-encoding");
    let path = dir.join("config.json");
    let draft = dir.join("draft.json");
    let initial = r#"{"editor":{"size":16}}"#;
    let text = r#"{"editor":{"size":26}}"#;
    std::fs::write(&path, initial).unwrap();
    std::fs::write(&draft, text).unwrap();
    let mut app = app_with_config(&dir);
    let choice = |encoding| CHOICES.iter().position(|(e, _)| *e == encoding).unwrap();
    app.open_path(&draft);
    let id = app.editor.active().unwrap().id;
    app.run_status_command(MenuCommand::SaveEncoding(choice(Encoding::Utf16Le)), id);
    assert_eq!(app.editor.active().unwrap().encoding, Encoding::Utf16Le);
    assert!(!app.save_document(id, Some(path.clone())));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), initial);

    app.open_path(&path);
    let id = app.editor.active().unwrap().id;
    app.run(Command::SelectAll);
    app.run(Command::Insert(text.into()));
    app.run_status_command(MenuCommand::SaveEncoding(choice(Encoding::Utf16Le)), id);
    assert_eq!(app.editor.active().unwrap().encoding, Encoding::Utf8);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), initial);
    app.run_status_command(MenuCommand::SaveEncoding(choice(Encoding::Utf8Bom)), id);
    let (disk, problems) = Config::load_from(&path);
    assert!(problems.is_empty());
    assert_eq!(app.config.editor_size, Some(26.0));
    assert_eq!(disk.editor_size, app.config.editor_size);
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(unix)]
#[test]
fn user_config_permission_errors_do_not_offer_an_in_place_retry() {
    use crate::app::NoticeAction;
    let dir = sample_folder("settings-editor-private-retry");
    let config = dir.join("config.json");
    let ordinary = dir.join("ordinary.json");
    let mut app = app_with_config(&dir);
    for (path, can_retry) in [(&config, false), (&ordinary, true)] {
        std::fs::write(path, "{}").unwrap();
        app.open_path(path);
        let id = app.editor.active().unwrap().id;
        app.save_failed(
            id,
            "config.json",
            &std::io::Error::from_raw_os_error(libc::EACCES),
        );
        assert_eq!(
            app.notices.top().unwrap().action == Some(NoticeAction::SaveAsAdmin(id)),
            can_retry
        );
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn standalone_lsp_settings_open_the_selected_entry_in_the_editor() {
    use crate::app::input::context_menu::MenuCommand;
    use crate::winc::{Request, SettingsTarget, Winc};

    let dir = sample_folder("settings-server-config-location");
    let path = dir.join("config.json");
    let source = "// \"lsp\" / \"servers\" / \"gopls\"\n{\"lsp\":{\"commands\":{\"go\":\"gopls\"},\"servers\":{\"gopls\":{}}}}\n";
    std::fs::write(&path, source).unwrap();
    let mut winc = Winc::new(None, None);
    let editor = winc.add_detached(app_with_config(&dir));
    let settings = winc.add_detached(app_with_config(&dir));
    for key in [editor, settings] {
        let app = winc.app(key);
        app.config = Config::parse(source).0;
        app.store.saved_config = app.config.clone();
    }
    let app = winc.app(settings);
    app.window.settings_only = true;
    app.set_lsp_settings_context(Some((editor, dir.clone())));
    app.open_settings_local(SettingsTarget::Default);
    app.settings_choose_lsp("go", 0, MenuCommand::LspServerSettings);
    let (requests, _) = winc.settle_for_test();
    let Some(Request::LspFromSettings(from, target, action)) = requests.into_iter().next() else {
        panic!("no request to open the server configuration");
    };
    assert_eq!((from, target), (settings, Some(editor)));
    winc.lsp_from_settings(None, from, target, action);
    assert!(winc.app(settings).window.hidden);
    let doc = winc.app(editor).editor.active().unwrap();
    assert_eq!(doc.path.as_ref(), Some(&path));
    assert_eq!(doc.selection.from(), source.rfind("\"gopls\"").unwrap());
    assert_eq!(
        doc.text()
            .substring(doc.selection.from(), doc.selection.to()),
        "\"gopls\""
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_failed_server_settings_creation_can_be_retried() {
    let dir = sample_folder("settings-server-config-retry");
    let path = dir.join("config.json");
    let backup = dir.join("config.json.bak");
    let source = "{\n // user comment\n \"lsp\": {\"commands\": {\"go\": \"gopls\"}}\n}\n";
    std::fs::write(&path, source).unwrap();
    std::fs::create_dir(&backup).unwrap();
    let mut app = app_with_config(&dir);
    app.config = Config::parse(source).0;
    app.store.saved_config = app.config.clone();

    app.open_lsp_server_settings("gopls".into());
    assert_eq!(app.notices.kind(), Some(NoticeKind::Error));
    assert!(!app.config.lsp_servers.contains_key("gopls"));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), source);
    std::fs::remove_dir(&backup).unwrap();

    app.open_lsp_server_settings("gopls".into());
    assert!(
        Config::load_from(&path).0.lsp_servers["gopls"]
            .settings
            .is_some()
    );
    let doc = app.editor.active().unwrap();
    let caret = doc.selection.head;
    assert_eq!(doc.path.as_ref(), Some(&path));
    assert_eq!(doc.text().substring(caret - 1, caret), "{");
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(unix)]
#[test]
fn config_notices_open_and_fix_the_loaded_target_of_a_symbolic_link() {
    let dir = sample_folder("settings-config-link-target");
    let path = dir.join("config.json");
    let target = dir.join("prefs.json");
    let text = "{\n \"lsp\": {\"servers\": {\"gopls\": {\"usePlaceholders\": true}}}\n}\n";
    std::fs::write(&target, text).unwrap();
    std::os::unix::fs::symlink(&target, &path).unwrap();
    let (_, problems) = Config::load_from(&path);
    assert!(problems[0].move_server.is_some());
    for fix in [false, true] {
        let mut app = app_with_config(&dir);
        app.config_notice(&problems);
        let notice = app.notices.top().unwrap().id;
        if fix {
            app.fix_config_notice(notice);
        } else {
            app.run_notice_action(notice);
        }
        let doc = app.editor.active().unwrap();
        assert_eq!(doc.path.as_ref(), Some(&target));
        if fix {
            let text = doc.text().substring(0, doc.text().end_pos());
            assert!(doc.is_dirty());
            assert!(
                Config::parse(&text).0.lsp_servers["gopls"]
                    .settings
                    .is_some()
            );
        } else {
            assert_eq!(
                doc.selection.head,
                text.find("\"usePlaceholders\"").unwrap()
            );
        }
    }
    assert_eq!(std::fs::read_to_string(&target).unwrap(), text);
    std::fs::remove_dir_all(dir).unwrap();
}
