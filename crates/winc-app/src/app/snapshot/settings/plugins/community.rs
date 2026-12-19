//! 社区插件列表解析、状态展示、已安装标记、模块关闭保护与社区插件启用确认测试。

use std::sync::Arc;

use winc_config::plugin::Permission;
use winc_i18n::t;
use winit::keyboard::{Key, NamedKey};

use super::*;
use crate::app::input::context_menu::{MenuCommand, MenuEntry};
use crate::app::plugins::{
    CommunityError, CommunityOutcome, CommunityPlugin, MAX_DESCRIPTION_CHARS, MAX_RESPONSE_BYTES,
    PluginCatalog, parse_search_response,
};
use crate::layout::{CommunityView, PluginTab, Setting};

#[test]
fn community_search_response_parser_validates_and_sanitizes() {
    let long = "a".repeat(MAX_DESCRIPTION_CHARS + 40);
    let body = format!(
        r#"{{
            "items": [
                {{
                    "full_name": "acme/winc-zig",
                    "description": "Zig tools for Winc",
                    "stargazers_count": 42,
                    "pushed_at": "2026-11-20T12:34:56Z",
                    "html_url": "https://github.com/acme/winc-zig",
                    "clone_url": "https://github.com/acme/winc-zig.git"
                }},
                {{
                    "full_name": "minimal/theme",
                    "description": null,
                    "html_url": "https://github.com/minimal/theme",
                    "clone_url": "https://github.com/minimal/theme.git"
                }},
                {{
                    "full_name": "evil/\u0007repo\u001b\nname",
                    "description": "line1\n\tline2\u0000\u001b[31m\u202eend",
                    "stargazers_count": 7,
                    "pushed_at": "invalid-date",
                    "html_url": "https://github.com/evil/repo",
                    "clone_url": "https://github.com/evil/repo.git"
                }},
                {{
                    "full_name": "long/desc",
                    "description": "{long}",
                    "stargazers_count": 1,
                    "pushed_at": "2026-01-02T00:00:00Z",
                    "html_url": "https://github.com/long/desc",
                    "clone_url": "https://github.com/long/desc.git"
                }},
                {{
                    "full_name": "missing/clone",
                    "html_url": "https://github.com/missing/clone"
                }},
                {{
                    "full_name": "bad/url",
                    "html_url": "http://github.com/bad/url",
                    "clone_url": "https://user:token@github.com/bad/url.git"
                }}
            ]
        }}"#
    );
    let parsed = parse_search_response(body.as_bytes()).unwrap();
    assert_eq!(parsed.len(), 4);
    assert_eq!(
        parsed[0],
        CommunityPlugin {
            full_name: "acme/winc-zig".into(),
            description: "Zig tools for Winc".into(),
            stars: 42,
            pushed_at: "2026-11-20".into(),
            pushed_stamp: "2026-11-20T12:34:56Z".into(),
            html_url: "https://github.com/acme/winc-zig".into(),
            clone_url: "https://github.com/acme/winc-zig.git".into(),
            localized: None,
        }
    );
    assert_eq!(parsed[1].full_name, "minimal/theme");
    assert_eq!(parsed[1].description, "");
    assert_eq!(parsed[1].stars, 0);
    assert_eq!(parsed[1].pushed_at, "");

    assert_eq!(parsed[2].full_name, "evil/repo name");
    assert_eq!(parsed[2].description, "line1 line2[31mend");
    assert!(!parsed[2].full_name.chars().any(char::is_control));
    assert!(!parsed[2].description.chars().any(char::is_control));
    assert_eq!(parsed[2].pushed_at, "");

    assert!(parsed[3].description.ends_with('…'));
    assert_eq!(
        parsed[3].description.chars().count(),
        MAX_DESCRIPTION_CHARS + 1
    );

    // 非列表响应必须报错。
    assert!(parse_search_response(b"{}").is_err());
    assert!(parse_search_response(br#"{"items":"not-an-array"}"#).is_err());
    assert!(parse_search_response(b"[]").is_err());
    assert!(parse_search_response(b"{").is_err());

    // 超出 2 MiB 上限的响应体必须拒绝。
    let oversized = vec![b' '; MAX_RESPONSE_BYTES + 1];
    assert!(parse_search_response(&oversized).is_err());
}

const COMMUNITY_SAMPLE: &[u8] = br#"{
    "items": [
        {
            "full_name": "acme/winc-zig",
            "description": "Zig language server, formatter and dark theme for Winc.",
            "stargazers_count": 128,
            "pushed_at": "2026-11-20T09:15:00Z",
            "html_url": "https://github.com/acme/winc-zig",
            "clone_url": "https://github.com/acme/winc-zig.git"
        },
        {
            "full_name": "nord/winc-nord",
            "description": "Arctic color palette and syntax theme.",
            "stargazers_count": 64,
            "pushed_at": "2026-10-05T18:00:00Z",
            "html_url": "https://github.com/nord/winc-nord",
            "clone_url": "https://github.com/nord/winc-nord.git"
        }
    ]
}"#;

#[test]
fn standalone_community_install_keeps_errors_visible_and_accepts_retry_and_cancel() {
    let dir = search_folder("settings-community-install");
    let mut app = super::git::plugin_app(&dir, &dir.join("plugins"));
    app.window.settings_only = true;
    // 指向不存在的 Git，确定性地触发下载失败，不访问社区仓库。
    app.config.git_path = Some("winc-test-missing-git".into());
    app.git.tool.forget();
    app.open_settings();
    app.settings_show_page(SettingsPage::Plugins);
    app.load_community_body_for_test(COMMUNITY_SAMPLE);
    click_part(&mut app, SettingsPart::Action(Setting::CommunityPlugin(0)));
    assert!(!app.window.hidden);
    assert_eq!(app.focus, Focus::Dialog);
    paint(&mut app);
    let dialog = app.overlays.form_dialog.as_ref().unwrap();
    assert!(dialog.error.is_some());
    assert!(dialog.confirm_width.is_some());
    shoot_if_asked(&mut app, "settings-community-install-error");

    // 重新提交会再次返回错误；取消后同一个插件列表仍可操作。
    app.overlays.form_dialog.as_mut().unwrap().error = None;
    let confirm = app.dialog_layout().confirm;
    click(
        &mut app,
        (confirm.x + confirm.w / 2.0, confirm.y + confirm.h / 2.0),
    );
    assert!(app.overlays.form_dialog.as_ref().unwrap().error.is_some());
    let cancel = app.dialog_layout().cancel;
    click(
        &mut app,
        (cancel.x + cancel.w / 2.0, cancel.y + cancel.h / 2.0),
    );
    assert!(app.overlays.form_dialog.is_none());
    assert_eq!(app.focus, Focus::Settings);
    assert!(!app.window.hidden);
    assert_eq!(app.settings_layout().page, SettingsPage::Plugins);
    delete_for_test(&dir).unwrap();
}

#[test]
fn community_list_inline_consent_installed_and_snapshots() {
    let dir = search_folder("settings-plugins-community");
    let root = dir.join("plugins");
    let mut app = app_with(&dir, false);

    // 插件模块关闭时刷新列表不得触发请求或弹出确认框。
    app.refresh_community_plugins();
    assert!(app.plugins.is_none());
    assert!(app.overlays.alert.is_none());
    assert_eq!(app.community_fetch_count_for_test(), 0);

    app.config.plugins_enabled = Some(true);
    manifest(
        &root,
        "acme.zig",
        r#"{"id":"acme.zig","name":"Zig Tools","version":"1.0.0","winc":">=0.2.0"}"#,
    );
    app.receive_plugins(Some(Arc::new(PluginCatalog::load(root, &[], || true))));
    app.state.set_plugin_source(
        "acme.zig",
        "https://github.com/acme/winc-zig.git",
        "0123456789abcdef",
        None,
    );
    app.open_settings();
    app.settings_show_page(SettingsPage::Plugins);
    assert_eq!(app.community_fetch_count_for_test(), 0);
    assert!(app.overlays.alert.is_none());
    assert!(matches!(
        app.settings.listed.community,
        CommunityView::NotLoaded
    ));
    assert!(app.settings_layout().row(Setting::CommunityLoad).is_some());
    shoot_if_asked(&mut app, "settings-plugins-community-load");

    // 确认前不得请求列表，取消后保留加载入口。
    click_part(&mut app, SettingsPart::Action(Setting::CommunityLoad));
    assert!(app.overlays.alert.is_some());
    assert_eq!(app.community_fetch_count_for_test(), 0);
    shoot_if_asked(&mut app, "settings-plugins-community-network-consent");
    assert!(app.alert_key(&Key::Named(NamedKey::Escape), false));
    assert!(app.overlays.alert.is_none());
    assert_eq!(app.community_fetch_count_for_test(), 0);
    assert!(app.settings_layout().row(Setting::CommunityLoad).is_some());

    click_part(&mut app, SettingsPart::Action(Setting::CommunityLoad));
    assert!(app.alert_key(&Key::Named(NamedKey::Enter), false));
    assert!(app.overlays.alert.is_none());
    assert!(app.community_loading());
    assert_eq!(app.community_fetch_count_for_test(), 1);
    assert!(matches!(
        app.settings.listed.community,
        CommunityView::Loading
    ));

    app.load_community_body_for_test(COMMUNITY_SAMPLE);
    assert!(!app.community_loading());
    // 从仓库根目录安装过的条目显示插件名称，仓库全名移到星标之前。
    let rows = |app: &App| match &app.settings.listed.community {
        CommunityView::Loaded(rows) => rows.clone(),
        _ => Vec::new(),
    };
    let listed = rows(&app);
    assert_eq!(listed[0].title, "Zig Tools");
    assert_eq!(listed[0].full_name, "acme/winc-zig");
    assert_eq!(listed[0].installed, Some(0));
    assert_eq!(listed[0].stars, 128);
    assert_eq!(listed[0].pushed_at, "2026-11-20");
    assert_eq!(listed[1].title, "nord/winc-nord");
    assert_eq!(listed[1].installed, None);
    assert_eq!(listed[1].stars, 64);
    assert_eq!(
        app.community_plugin_menu_entries(0),
        vec![
            MenuEntry::Item(MenuCommand::InstallCommunityPlugin, false),
            MenuEntry::Item(MenuCommand::OpenCommunityPluginUrl, true),
            MenuEntry::Item(MenuCommand::ViewCommunityReadme, true),
            MenuEntry::Item(MenuCommand::ViewCommunityOverview, true),
        ]
    );
    assert_eq!(
        app.community_plugin_menu_entries(1),
        vec![
            MenuEntry::Item(MenuCommand::InstallCommunityPlugin, true),
            MenuEntry::Item(MenuCommand::OpenCommunityPluginUrl, true),
            MenuEntry::Item(MenuCommand::ViewCommunityReadme, true),
            MenuEntry::Item(MenuCommand::ViewCommunityOverview, true),
        ]
    );
    let layout = app.settings_layout();
    assert!(layout.row(Setting::CommunityLoad).is_none());
    assert!(layout.row(Setting::CommunityRefresh).is_some());
    assert_eq!(layout.plugin_split.as_ref().unwrap().selected, Some(0));
    app.community_inline_readme_loaded(
        "acme/winc-zig".to_owned(),
        Ok(Arc::new(winc_preview::markdown::parse(
            "# Zig Tools\n\nComplete Zig toolchain integration for **Winc**.\n\n## Included\n\n| Feature | Command | Notes |\n| --- | --- | --- |\n| LSP | `zls` | Diagnostics & hover |\n| Format | `zig fmt` | Format on save |\n\n```sh\nzig build test\n```\n",
        ))),
    );
    app.settings.plugin_detail_fade = None;
    app.settings.plugin_tab_slide = None;
    paint(&mut app);
    shoot_if_asked(&mut app, "settings-plugins-community-list");

    // 切换左侧选中项，右侧详情同步切换；切换顶部标签查看「已安装」与「设置」。
    click_part(&mut app, SettingsPart::CommunitySelect(1));
    assert_eq!(
        app.settings_layout()
            .plugin_split
            .as_ref()
            .unwrap()
            .selected,
        Some(1)
    );
    click_part(&mut app, SettingsPart::CommunitySelect(0));
    click_part(&mut app, SettingsPart::PluginTab(PluginTab::Installed));
    let installed_only = app.settings_layout();
    assert!(installed_only.row(Setting::Plugin(0)).is_some());
    assert!(installed_only.row(Setting::CommunityPlugin(0)).is_none());
    app.settings.plugin_detail_fade = None;
    app.settings.plugin_tab_slide = None;
    paint(&mut app);
    shoot_if_asked(&mut app, "settings-plugins-installed-split");
    click_part(&mut app, SettingsPart::PluginTab(PluginTab::Settings));
    let settings_only = app.settings_layout();
    assert!(settings_only.row(Setting::GithubToken).is_some());
    assert!(settings_only.row(Setting::Plugin(0)).is_none());
    click_part(&mut app, SettingsPart::PluginTab(PluginTab::Marketplace));

    // 已安装条目触发安装时不会打开 Git 安装对话框。
    app.install_community_plugin(0);
    assert!(app.overlays.form_dialog.is_none());

    // 已安装条目的按钮直接切到「已安装」并选中该插件（不再跳离分栏视图），有可用更新时改为更新。
    click_part(&mut app, SettingsPart::Action(Setting::CommunityPlugin(0)));
    assert_eq!(app.settings.listed.plugin_tab, PluginTab::Installed);
    assert_eq!(app.settings.listed.selected_installed, 0);
    assert!(app.overlays.form_dialog.is_none());
    click_part(&mut app, SettingsPart::PluginTab(PluginTab::Marketplace));
    assert!(!rows(&app)[0].update);
    app.state
        .record_plugin_update("acme.zig", Ok("89abcdef0123456789abcdef0123456789abcdef"));
    app.refresh_plugins();
    assert!(rows(&app)[0].update);
    assert!(!rows(&app)[1].update);

    // 离开插件页后重新进入时沿用内存缓存，手动刷新再次请求。
    app.settings_show_page(SettingsPage::Editor);
    assert!(
        app.settings_layout()
            .row(Setting::CommunityPlugin(0))
            .is_none()
    );
    app.settings_show_page(SettingsPage::Plugins);
    assert!(
        app.settings_layout()
            .row(Setting::CommunityPlugin(0))
            .is_some()
    );
    assert_eq!(app.community_fetch_count_for_test(), 1);
    click_part(&mut app, SettingsPart::Action(Setting::CommunityRefresh));
    assert!(app.overlays.alert.is_none());
    assert_eq!(app.community_fetch_count_for_test(), 2);

    app.fail_community_for_test(CommunityError::RateLimited {
        without_token: false,
    });
    let CommunityView::Error(message) = &app.settings.listed.community else {
        panic!("expected error view");
    };
    assert_eq!(message, t!("settings-plugin-community-rate-limited"));
    assert!(app.settings_layout().row(Setting::CommunityRetry).is_some());
    shoot_if_asked(&mut app, "settings-plugins-community-error");

    app.refresh_community_plugins();
    app.fail_community_for_test(CommunityError::RateLimited {
        without_token: true,
    });
    assert_eq!(
        app.settings.listed.community,
        CommunityView::Error(t!("settings-plugin-community-rate-limited-hint").to_owned())
    );
    app.refresh_community_plugins();
    app.fail_community_for_test(CommunityError::Offline);
    assert_eq!(
        app.settings.listed.community,
        CommunityView::Error(t!("settings-plugin-community-offline").to_owned())
    );
    app.refresh_community_plugins();
    let pending = app.community_fetch_count_for_test();
    app.settings_toggle(Setting::PluginsModule);
    app.community_plugins_loaded(pending, CommunityOutcome::Failed(CommunityError::Offline));
    assert!(app.plugins.is_none());
    assert!(matches!(
        app.settings.listed.community,
        CommunityView::NotLoaded
    ));
    assert!(
        app.settings_layout()
            .row(Setting::CommunityRefresh)
            .is_none()
    );

    delete_for_test(&dir).unwrap();
}

#[test]
fn community_plugin_consent_modal_lifecycle_and_snapshots() {
    let dir = search_folder("settings-plugins-consent");
    let root = dir.join("plugins");
    let dev = dir.join("dev");
    manifest(
        &root,
        "acme.theme",
        r#"{
            "id":"acme.theme","name":"Nord Theme","version":"1.0.0","winc":">=0.2.0",
            "description":"A community theme without permissions"
        }"#,
    );
    manifest(
        &root,
        "acme.tools",
        r#"{
            "id":"acme.tools","name":"Zig Tools","version":"1.0.0","winc":">=0.2.0",
            "permissions":["process", {"kind":"process","command":"zls"}]
        }"#,
    );
    manifest(
        &dev,
        "acme.dev",
        r#"{
            "id":"acme.dev","name":"Local Dev","version":"1.0.0","winc":">=0.2.0"
        }"#,
    );

    let mut app = app_with(&dir, false);
    app.config.plugins_enabled = Some(true);
    app.state.set_plugin_source(
        "acme.theme",
        "https://github.com/acme/nord-theme.git",
        "1111111111111111",
        None,
    );
    app.state.set_plugin_source(
        "acme.tools",
        "https://github.com/acme/zig-tools.git",
        "2222222222222222",
        None,
    );
    let dev_folder = dev.join("acme.dev");
    let reload = |app: &mut App| {
        app.receive_plugins(Some(Arc::new(PluginCatalog::load(
            root.clone(),
            std::slice::from_ref(&dev_folder),
            || true,
        ))));
    };
    reload(&mut app);
    app.open_settings();
    app.settings_show_page(SettingsPage::Plugins);

    // 排序按 id：0 = acme.dev，1 = acme.theme，2 = acme.tools。
    assert_eq!(app.plugin_row(0).unwrap().0, "Local Dev");
    assert_eq!(app.plugin_row(1).unwrap().0, "Nord Theme");
    assert_eq!(app.plugin_row(2).unwrap().0, "Zig Tools");

    // 开发插件无权限时不弹出社区插件确认对话框，直接开启。
    app.settings_toggle(Setting::Plugin(0));
    assert!(app.overlays.alert.is_none());
    assert!(app.plugin_on(0));

    // 启动程序的社区插件开启时弹出应用内确认框，列出来源和程序，未勾选前主按钮禁用且忽略回车。
    let declared = vec![Permission::Process, Permission::Program("zls".into())];
    app.settings_toggle(Setting::Plugin(2));
    let alert = app.overlays.alert.as_ref().unwrap();
    assert!(alert.suppression.is_some());
    assert!(alert.require_checked);
    assert!(!alert.checked);
    assert!(!alert.button_enabled(0));
    assert!(alert.detail.starts_with(t!("settings-plugin-consent-body")));
    assert!(
        alert
            .detail
            .contains("https://github.com/acme/zig-tools.git")
    );
    assert!(
        alert
            .detail
            .contains(t!("settings-plugin-permission-any-program"))
    );
    assert!(
        alert
            .detail
            .contains(&t!("settings-plugin-consent-program", program = "zls"))
    );
    shoot_if_asked(&mut app, "settings-plugins-consent-unchecked");

    assert!(app.alert_key(&Key::Named(NamedKey::Enter), false));
    assert!(app.overlays.alert.is_some());
    assert!(!app.plugin_on(2));
    assert!(
        app.state
            .plugin_grants("acme.tools", "1.0.0", &declared)
            .is_none()
    );

    // 直接点击禁用的开启按钮也不生效。
    paint(&mut app);
    let btn0 = app.overlays.alert.as_ref().unwrap().parts.buttons[0];
    app.pointer.mouse = (btn0.x + btn0.w / 2.0, btn0.y + btn0.h / 2.0);
    assert!(app.alert_mouse_down());
    assert!(app.overlays.alert.is_some());
    assert!(!app.plugin_on(2));

    // 取消后状态和批准记录均不变。
    assert!(app.alert_key(&Key::Named(NamedKey::Escape), false));
    assert!(app.overlays.alert.is_none());
    assert!(!app.plugin_on(2));
    assert!(
        app.state
            .plugin_grants("acme.tools", "1.0.0", &declared)
            .is_none()
    );

    // 再次开启并勾选确认框后，开启按钮启用，回车确认即开启并记录批准。
    app.settings_toggle(Setting::Plugin(2));
    assert!(app.alert_key(&Key::Named(NamedKey::Space), false));
    assert!(app.overlays.alert.as_ref().unwrap().checked);
    assert!(app.overlays.alert.as_ref().unwrap().button_enabled(0));
    shoot_if_asked(&mut app, "settings-plugins-consent-checked");

    assert!(app.alert_key(&Key::Named(NamedKey::Enter), false));
    assert!(app.overlays.alert.is_none());
    assert!(app.plugin_on(2));
    assert_eq!(
        app.state.plugin_grants("acme.tools", "1.0.0", &declared),
        Some(declared.as_slice())
    );

    // 确认后撤销单项权限保留同意记录。
    app.change_plugin_permission(&root.join("acme.tools"), 0, false);
    assert_eq!(
        app.state.plugin_grants("acme.tools", "1.0.0", &declared),
        Some(&[Permission::Program("zls".into())][..])
    );
    assert!(app.plugin_on(2));

    // 不启动程序的社区插件仍弹出确认框说明来源和内容，但没有勾选框，回车即开启并记录批准。
    app.settings_toggle(Setting::Plugin(1));
    let alert = app.overlays.alert.as_ref().unwrap();
    assert!(alert.suppression.is_none());
    assert!(!alert.require_checked);
    assert!(alert.button_enabled(0));
    assert!(
        alert
            .detail
            .starts_with(t!("settings-plugin-consent-declarative"))
    );
    assert!(
        alert
            .detail
            .contains("https://github.com/acme/nord-theme.git")
    );
    shoot_if_asked(&mut app, "settings-plugins-consent-declarative");

    assert!(app.alert_key(&Key::Named(NamedKey::Enter), false));
    assert!(app.overlays.alert.is_none());
    assert!(app.plugin_on(1));
    assert_eq!(
        app.state.plugin_grants("acme.theme", "1.0.0", &[]),
        Some(&[][..])
    );

    // 同一版本关闭再开启时不再重复弹出确认框。
    app.settings_toggle(Setting::Plugin(1));
    assert!(!app.plugin_on(1));
    app.settings_toggle(Setting::Plugin(1));
    assert!(app.overlays.alert.is_none());
    assert!(app.plugin_on(1));

    // 新版本开始启动程序时插件关闭，重新开启时弹出须勾选的社区插件确认框。
    manifest(
        &root,
        "acme.theme",
        r#"{
            "id":"acme.theme","name":"Nord Theme","version":"1.1.0","winc":">=0.2.0",
            "description":"Updated version","permissions":["process"]
        }"#,
    );
    reload(&mut app);
    assert!(!app.plugin_on(1));
    app.settings_toggle(Setting::Plugin(1));
    assert!(app.overlays.alert.is_some());
    assert!(app.overlays.alert.as_ref().unwrap().require_checked);
    assert!(!app.overlays.alert.as_ref().unwrap().checked);

    delete_for_test(&dir).unwrap();
}
