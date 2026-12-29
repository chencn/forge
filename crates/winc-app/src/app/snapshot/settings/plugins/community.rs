//! 社区插件列表解析、状态展示、已安装标记、模块关闭保护与社区插件启用确认测试。

use std::sync::Arc;

use winc_config::plugin::Permission;
use winc_i18n::t;
use winit::keyboard::{Key, NamedKey};

use super::*;
use crate::app::plugins::{CommunityError, PluginCatalog, PluginGitOutcome};
use winc_layout::{CommunityAction, CommunityView, PluginTab, Setting};

pub(super) use crate::app::plugins::COMMUNITY_SAMPLE;

fn registry_source(repository: &str) -> winc_config::PluginSource {
    winc_config::PluginSource {
        registry: Some(Box::new(winc_config::RegistrySource {
            identity: Some((31, 72)),
            ..Default::default()
        })),
        url: format!("https://github.com/{repository}"),
        commit: "a".repeat(40),
        path: Some("plugins/zig".into()),
    }
}

#[test]
fn standalone_community_install_keeps_errors_visible_and_accepts_retry_and_cancel() {
    let dir = search_folder("settings-community-install");
    let mut app = plugin_app(&dir, &dir.join("plugins"));
    app.window.settings_only = true;
    let fail_download = |app: &mut App| {
        let job = app.downloading_registry_job().unwrap();
        app.plugin_git_finished(
            job,
            PluginGitOutcome::Failed(crate::web::Failure::Network.message()),
        );
    };
    app.open_settings();
    app.settings_show_page(SettingsPage::Plugins);
    app.load_community_body_for_test(COMMUNITY_SAMPLE);
    click_part(&mut app, SettingsPart::Action(Setting::CommunityPlugin(0)));
    assert!(!app.window.hidden);
    assert!(app.overlays.form_dialog.is_none());
    assert_eq!(app.focus, Focus::Settings);
    assert_eq!(app.downloading_registry_plugin(), Some("acme.zig"));
    paint(&mut app);
    fail_download(&mut app);
    assert!(app.downloading_registry_plugin().is_none());
    assert!(app.overlays.alert.is_some());
    assert!(app.alert_key(&Key::Named(NamedKey::Escape), false));
    assert!(app.overlays.alert.is_none());

    // 再次点击安装可重试，下载中再次点击同一按钮即可取消，列表仍可操作。
    click_part(&mut app, SettingsPart::Action(Setting::CommunityPlugin(0)));
    assert_eq!(app.downloading_registry_plugin(), Some("acme.zig"));
    click_part(&mut app, SettingsPart::Action(Setting::CommunityPlugin(0)));
    assert!(app.downloading_registry_plugin().is_none());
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
    assert_eq!(app.settings.community_request, 0);

    app.config.plugins_enabled = Some(true);
    manifest(
        &root,
        "acme.zig",
        r#"{"id":"acme.zig","name":"Zig Tools","version":"1.0.0","winc":">=0.2.0"}"#,
    );
    app.receive_plugins(Some(Arc::new(PluginCatalog::load(root, &[], || true))));
    app.open_settings();
    app.settings_show_page(SettingsPage::Plugins);
    // 首次打开时没有市场安装记录，避免测试发起真实的定时检查。
    app.state
        .record_plugin_source("acme.zig", registry_source("acme/winc-zig"));
    assert_eq!(app.settings.community_request, 0);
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
    assert_eq!(app.settings.community_request, 0);
    shoot_if_asked(&mut app, "settings-plugins-community-network-consent");
    assert!(app.alert_key(&Key::Named(NamedKey::Escape), false));
    assert!(app.overlays.alert.is_none());
    assert_eq!(app.settings.community_request, 0);
    assert!(app.settings_layout().row(Setting::CommunityLoad).is_some());

    click_part(&mut app, SettingsPart::Action(Setting::CommunityLoad));
    assert!(app.alert_key(&Key::Named(NamedKey::Enter), false));
    assert!(app.overlays.alert.is_none());
    assert!(app.community_loading());
    assert_eq!(app.settings.community_request, 1);
    assert!(matches!(
        app.settings.listed.community,
        CommunityView::Loading
    ));

    app.load_community_body_for_test(COMMUNITY_SAMPLE);
    assert!(!app.community_loading());
    // 同一仓库里的插件按各自的标识匹配。
    let CommunityView::Loaded(listed) = &app.settings.listed.community else {
        panic!()
    };
    assert_eq!(listed[0].action, CommunityAction::Open(0));
    assert_eq!(listed[1].action, CommunityAction::Install);
    shoot_if_asked(&mut app, "settings-plugins-community-list");

    // 已安装条目触发安装时不会打开 Git 安装对话框。
    app.install_community_plugin(0);
    assert!(app.overlays.form_dialog.is_none());

    // 已安装条目的按钮直接切到「已安装」并选中该插件（不再跳离分栏视图），有可用更新时改为更新。
    click_part(&mut app, SettingsPart::Action(Setting::CommunityPlugin(0)));
    assert_eq!(app.settings.listed.plugin_tab, PluginTab::Installed);
    assert_eq!(app.settings.listed.selected_installed, 0);
    assert!(app.overlays.form_dialog.is_none());
    click_part(&mut app, SettingsPart::PluginTab(PluginTab::Marketplace));
    app.state
        .record_plugin_update("acme.zig", Ok("89abcdef0123456789abcdef0123456789abcdef"));
    app.refresh_plugins();
    let CommunityView::Loaded(rows) = &app.settings.listed.community else {
        panic!()
    };
    assert_eq!(rows[0].action, CommunityAction::Update(0));
    assert_eq!(rows[1].action, CommunityAction::Install);

    click_part(&mut app, SettingsPart::Action(Setting::CommunityRefresh));
    assert!(app.overlays.alert.is_none());
    assert_eq!(app.settings.community_request, 2);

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
    let pending = app.settings.community_request;
    app.settings_toggle(Setting::PluginsModule);
    app.community_plugins_loaded(pending, Err(CommunityError::Offline));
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

#[test]
fn stale_index_and_restart_cannot_reactivate_a_revoked_commit() {
    let dir = search_folder("plugin-registry-revoked");
    let root = dir.join("plugins");
    let id = "acme.zig";
    super::git::write_manifest(&root.join(id), id, "Zig", "0.9.0");
    let mut app = plugin_app(&dir, &root);
    let mut source = registry_source("acme/winc-zig");
    source.commit = "c".repeat(40);
    app.state.record_plugin_source(id, source);
    app.state.approve_plugin(id, "0.9.0", &[]);
    app.config.plugins_active.insert(id.into(), true);
    app.config.plugins_check_updates = Some(false);
    let old = COMMUNITY_SAMPLE.replacen('{', r#"{"publishedAt":"2026-12-17T12:00:00Z","#, 1);
    app.load_community_body_for_test(&old);
    assert!(app.plugin_on(0));

    let revoked = old.replace("T12:", "T13:").replacen(
        r#""status": "active""#,
        r#""status":"active","blockedCommits":["cccccccccccccccccccccccccccccccccccccccc"]"#,
        1,
    );
    app.load_community_body_for_test(&revoked);
    app.load_community_body_for_test(&old);
    assert!(!app.plugin_on(0));

    let mut restarted = plugin_app(&dir, &root);
    restarted.state = winc_config::State::parse(&app.state.to_json());
    restarted.config.plugins_active.insert(id.into(), true);
    reload_plugins(&mut restarted, &root);
    assert!(!restarted.plugin_on(0));
    delete_for_test(&dir).unwrap();
}

#[test]
fn tall_in_app_alert_scrolls_within_window_and_tracks_keyboard_focus() {
    use crate::app::AlertButton;

    let mut app = blank_app(false);
    let detail = (0..60)
        .map(|i| format!("Permission detail line {i}"))
        .collect::<Vec<_>>()
        .join("\n");
    app.show_in_app_alert(
        "Enable plugin?",
        &detail,
        vec![AlertButton::new("Enable"), AlertButton::cancel("Cancel")],
        Some(("I understand", false)),
        true,
        |_, _| None,
    );
    paint(&mut app);
    let alert = app.overlays.alert.as_ref().unwrap();
    assert!(!alert.keyboard);
    assert!(alert.parts.max_scroll > 0.0);
    assert!(alert.parts.buttons[0].bottom() <= app.layout.window.bottom());
    assert_eq!(
        app.scroll_target_at(320.0, 160.0),
        crate::app::ScrollTarget::Dialog
    );

    app.alert_wheel(-120.0);
    assert!(app.overlays.alert.as_ref().unwrap().scroll > 0.0);

    assert!(app.alert_key(&Key::Named(NamedKey::Tab), false));
    assert!(app.overlays.alert.as_ref().unwrap().keyboard);
    assert!(app.alert_mouse_down());
    assert!(!app.overlays.alert.as_ref().unwrap().keyboard);
}
