//! 设置浮层的测试：模态行为、键盘遍历、快捷键打开、分类列表的滚动、窗口位置的记录，以及开始页的
//! 首次设置。

mod ai_key;
// 格式化设置页的测试用 sh 脚本冒充格式化工具。
mod appearance;
mod plugins;
mod transfer;

use super::*;

#[cfg(windows)]
#[test]
fn standalone_settings_allows_native_resize_below_the_title_bar() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{HTBOTTOM, HTCLIENT, HTRIGHT};
    let mut app = blank_app(false);
    app.window.settings_only = true;
    app.window.controls = true;
    app.open_settings();
    let hit = app.window_hit_test();
    assert_eq!(hit.hit(799.0, 300.0, 800.0, 600.0, false), HTRIGHT);
    assert_eq!(hit.hit(400.0, 599.0, 800.0, 600.0, false), HTBOTTOM);
    assert_eq!(hit.hit(400.0, 599.0, 800.0, 600.0, true), HTCLIENT);
}

#[test]
fn settings_window_header_clears_window_controls() {
    let mut app = blank_app(false);
    app.config.plugins_enabled = Some(true);
    app.window.settings_only = true;
    app.window.controls = true;
    app.frame.renderer = Some(offscreen(&app, (860.0, 620.0), SCALE));
    app.set_window_controls(WindowControls::default());
    app.relayout();
    app.open_settings();
    app.settings_show_page(SettingsPage::Keys);
    let keys = app.keys_layout().header;
    shoot_if_asked(&mut app, "settings-window-keys");
    app.settings_show_page(SettingsPage::Plugins);
    shoot_if_asked(&mut app, "settings-window-plugins");
    let layout = app.settings_layout();
    let tools = layout.row(Setting::InstallPlugin).unwrap();
    let search = winc_layout::plugin_search_rect(tools);
    assert_eq!(app.window_control_rects().count(), 3);
    let items = [keys.search, keys.record, search, tools.control];
    let end = app.layout.controls.x - 8.0;
    assert!(
        items.iter().all(|r| r.w > 0.0 && r.right() <= end),
        "{items:?}, end = {end}"
    );
    assert!(keys.search.y >= layout.header.y && keys.search.bottom() <= layout.header.bottom());
    app.set_window_controls(WindowControls {
        left: WindowControl::ALL.to_vec(),
        right: Vec::new(),
    });
    let left_search = app.settings_layout().search;
    assert!(left_search.y >= app.layout.controls_left.bottom());
    assert!(left_search.w > 120.0);
}

#[test]
fn remote_settings_page_shows_global_defaults_and_host_overrides() {
    let mut app = blank_app(false);
    app.config.remote_enabled = Some(true);
    app.config.remote_server_dir = Some("~/.local/share/winc-server".into());
    app.config
        .remote_env
        .insert("HTTP_PROXY".into(), "http://127.0.0.1:7890".into());
    app.window.settings_only = true;
    app.frame.renderer = Some(offscreen(&app, (860.0, 680.0), SCALE));
    app.relayout();
    app.open_settings();
    app.settings_show_page(SettingsPage::Remote);

    let layout = app.settings_layout();
    assert!(layout.row(Setting::RemoteServerDir).is_some());
    assert!(layout.row(Setting::AddRemoteEnv).is_some());
    assert!(layout.row(Setting::HostServerDir).is_none());
    shoot_if_asked(&mut app, "settings-remote-global");

    app.settings.listed.remote_host = Some("prod");
    let layout = app.settings_layout();
    assert!(layout.row(Setting::HostServerDir).is_some());
    assert!(layout.row(Setting::AddHostEnv).is_some());
    shoot_if_asked(&mut app, "settings-remote-with-host");
}

#[test]
fn palette_shortcuts_outline_toggle_and_open_global_config() {
    use winc_keymap::Action;

    let dir = search_folder("keymap-commands-preview");
    let config_path = dir.join("config.json");
    let mut app = app_with(&dir, false);
    app.store.config_path = Some(config_path.clone());
    app.frame.renderer = Some(offscreen(&app, (980.0, 660.0), SCALE));
    app.relayout();

    // 1. ShowOutline 两次触发切换大纲显示与隐藏。
    assert!(!app.panels.outline.open);
    app.run_action(Action::ShowOutline);
    assert!(app.panels.outline.open);
    app.run_action(Action::ShowOutline);
    assert!(!app.panels.outline.open);

    // 2. 命令面板 `>` 显示右侧快捷键配置按钮，点击直达对应命令的快捷键录制。
    app.open_palette();
    app.overlays.picker.input.set_text(">折叠所有目录");
    app.palette_refresh();
    draw(&mut app);
    shoot_if_asked(&mut app, "palette-shortcuts-light");
    let hit = app.overlays.picker.hits[0];
    let part = crate::app::PickerPart::ConfigureShortcut(hit);
    assert!(app.hits.picker_parts.iter().any(|(_, p)| *p == part));
    app.press_picker_part(part);
    assert!(app.settings.open);
    assert_eq!(app.settings.selected.page(), SettingsPage::Keys);
    assert_eq!(
        app.settings.key_edit.as_ref().map(|e| e.row),
        Some(winc_keymap::RowId::Action(Action::CollapseAllFolders))
    );
    shoot_if_asked(&mut app, "settings-keys-jump-light");

    // 3. 设置 → 通用 中的「全局配置文件」按钮一键写出并打开 config.json。
    app.settings_show_page(SettingsPage::General);
    app.settings.scroll = app.settings_layout().max_scroll();
    shoot_if_asked(&mut app, "settings-general-config-light");
    app.run_action(Action::OpenConfigFile);
    assert!(!app.settings.open);
    assert!(config_path.exists());
    assert_eq!(
        app.editor.active().and_then(|d| d.path.as_deref()),
        Some(config_path.as_path())
    );

    // 4. 项目配置文件：不存在时创建 .winc/config.json 并打开，已存在时不覆写内容。
    let project_config = winc_config::project_config_path(&dir);
    assert!(!project_config.exists());
    assert!(app.run_action(Action::OpenProjectConfigFile));
    assert!(project_config.exists());
    assert_eq!(
        app.editor.active().and_then(|d| d.path.as_deref()),
        Some(project_config.as_path())
    );
    let custom = "{\n  \"files\": {\"exclude\": [\"dist/**\"]}\n}\n";
    std::fs::write(&project_config, custom).unwrap();
    assert!(app.run_action(Action::OpenProjectConfigFile));
    assert_eq!(std::fs::read_to_string(&project_config).unwrap(), custom);

    std::fs::remove_dir_all(&dir).unwrap();
}

/// 关闭设置后记住上次停留的分类页与滚动位置，普通再打开及重启后恢复；
/// 明确入口跳转不被覆盖，搜索等临时状态不记入，模块关闭后安全回退到通用页（#2833）。
#[test]
fn settings_remembers_page_and_scroll_without_overriding_explicit_targets() {
    let dir = search_folder("settings-memory");
    let state_path = dir.join("state.json");
    let mut app = blank_app(false);
    app.store.state_path = Some(state_path.clone());
    app.config.git_enabled = Some(true);
    app.frame.renderer = Some(offscreen(&app, (860.0, 360.0), SCALE));
    app.relayout();

    // 1. 切到编辑器页并滚动后关闭，验证持久化并能在重启（重新加载 State）后恢复。
    app.open_settings_local(crate::winc::SettingsTarget::Default);
    app.settings_show_page(SettingsPage::Editor);
    app.settings.scroll = 140.0;
    app.settings.nav_scroll = 24.0;
    app.close_settings();
    winc_config::state_writer::flush();

    app.state = winc_config::State::load_from(&state_path);
    app.open_settings_local(crate::winc::SettingsTarget::Default);
    assert_eq!(app.settings.selected.page(), SettingsPage::Editor);
    assert!((app.settings.scroll - 140.0).abs() < 0.5);
    assert!((app.settings.nav_scroll - 24.0).abs() < 0.5);

    // 2. 明确入口仍跳到指定设置项，不被上次记忆覆盖。
    app.close_settings();
    app.open_settings_local(crate::winc::SettingsTarget::Setting(Setting::AutoSave));
    assert_eq!(app.settings.selected, Setting::AutoSave);
    assert_eq!(app.settings.selected.page(), SettingsPage::General);

    // 3. 在搜索状态下关闭不记住搜索词与搜索滚动，再次打开回到干净分类页。
    app.settings_show_page(SettingsPage::Markdown);
    app.settings.search.set_text("font");
    app.settings_search_changed();
    app.settings.scroll = 88.0;
    app.close_settings();
    app.open_settings_local(crate::winc::SettingsTarget::Default);
    assert_eq!(app.settings.selected.page(), SettingsPage::Markdown);
    assert_eq!(app.settings.search.text(), "");
    assert_eq!(app.settings.scroll, 0.0);

    // 4. 上次停留在 Git 页、随后关闭 Git 模块：再打开回退到通用页。
    app.settings_show_page(SettingsPage::Git);
    app.close_settings();
    app.config.git_enabled = Some(false);
    app.open_settings_local(crate::winc::SettingsTarget::Default);
    assert_eq!(app.settings.selected.page(), SettingsPage::General);

    std::fs::remove_dir_all(&dir).unwrap();
}
