//! 社区插件列表的 GitHub 令牌：来源的顺序、只发往接口地址的请求头、请求频率受限时的提示、
//! 错误说明中不出现令牌，以及插件页中保存在系统凭据存储里的「GitHub 令牌」。

use std::cell::Cell;

use super::*;
use crate::app::plugins::secrets::DOTS;
use crate::app::plugins::{CommunityError, Token, authorization, resolve, scrub};
use crate::credentials::{self, AppSecret};
use crate::web::Failure;

/// 凭据存储中保存的令牌优先，其后依次是环境变量 `GH_TOKEN`、`GITHUB_TOKEN` 和 GitHub CLI。
/// 前面的来源找到有效的令牌时不再运行 `gh`，空的或含有空白、换行的值跳过。
#[test]
fn token_sources_are_tried_in_order() {
    let ran = Cell::new(0);
    let gh = |value: Option<&'static str>| {
        let ran = &ran;
        move || {
            ran.set(ran.get() + 1);
            value.map(str::to_owned)
        }
    };
    let stored = |value: Option<&'static str>| move || value.map(str::to_owned);
    let env = |pairs: &'static [(&'static str, &'static str)]| {
        move |name: &str| {
            (pairs.iter())
                .find(|(key, _)| *key == name)
                .map(|(_, value)| (*value).to_owned())
        }
    };
    let found = |token: Option<Token>| token.map(|token| token.secret().to_owned());

    let both = env(&[("GITHUB_TOKEN", "github_2"), ("GH_TOKEN", "gh_1")]);
    assert_eq!(
        found(resolve(both, gh(Some("cli")), stored(Some("stored_1")))).unwrap(),
        "stored_1"
    );
    let both = env(&[("GITHUB_TOKEN", "github_2"), ("GH_TOKEN", "gh_1")]);
    assert_eq!(
        found(resolve(both, gh(Some("cli")), stored(Some(" \n")))).unwrap(),
        "gh_1"
    );
    let second = env(&[("GH_TOKEN", ""), ("GITHUB_TOKEN", " github_2\n")]);
    assert_eq!(
        found(resolve(second, gh(Some("cli")), stored(None))).unwrap(),
        "github_2"
    );
    assert_eq!(ran.get(), 0);

    let unusable = env(&[
        ("GH_TOKEN", "two words"),
        ("GITHUB_TOKEN", "a\nAuthorization: x"),
    ]);
    assert_eq!(
        found(resolve(unusable, gh(Some("gho_cli\n")), stored(None))).unwrap(),
        "gho_cli"
    );
    assert_eq!(found(resolve(env(&[]), gh(None), stored(None))), None);
    assert_eq!(ran.get(), 2);
}

/// 只有 `https://api.github.com/` 之下的地址带 `Authorization`，原文地址、相似的主机名和
/// `http://` 都不带。请求频率受限且没有带令牌时提示添加令牌，带了令牌时不提示。失败说明和
/// 调试输出中不出现令牌。
#[test]
fn token_goes_only_to_the_api_and_never_into_messages() {
    let token = Token::new("ghp_SECRET0123").unwrap();
    assert_eq!(
        authorization("https://api.github.com/repos/a/b/readme", &token).as_deref(),
        Some("Authorization: Bearer ghp_SECRET0123")
    );
    for url in [
        "https://raw.githubusercontent.com/a/b/HEAD/OVERVIEW.md",
        "https://api.github.com.example.com/repos",
        "http://api.github.com/repos/a/b",
        "https://github.com/api.github.com/",
        "https://api.github.com",
    ] {
        assert_eq!(authorization(url, &token), None, "{url}");
    }

    let limited = |without_token| CommunityError::from_fetch(Failure::RateLimited, without_token);
    assert_eq!(
        limited(true).message(),
        t!("settings-plugin-community-rate-limited-hint")
    );
    assert_eq!(
        limited(false).message(),
        t!("settings-plugin-community-rate-limited")
    );

    let echoed = Failure::Other("curl: (43) bad header Bearer ghp_SECRET0123".into());
    let error = CommunityError::from_fetch(scrub(echoed, &token), false);
    let message = error.message();
    assert!(!message.contains("ghp_SECRET0123"), "{message}");
    assert!(message.contains(DOTS));
    assert!(!format!("{token:?} {error:?}").contains("ghp_SECRET0123"));
}

/// 插件页中的「GitHub 令牌」保存在系统凭据存储中，不写入配置文件，显示为固定的圆点。留空
/// 提交不改变已保存的值，「清除」删除它。
#[test]
fn github_token_field_keeps_the_token_in_the_credential_store() {
    let dir = search_folder("settings-plugins-github-token");
    let mut app = app_with(&dir, false);
    app.store.config_path = Some(dir.join("config.json"));
    app.config.plugins_enabled = Some(true);
    credentials::forget_app_secret(AppSecret::GithubToken);
    app.open_settings();
    app.settings_show_page(SettingsPage::Plugins);
    click_part(
        &mut app,
        SettingsPart::PluginTab(winc_layout::PluginTab::Settings),
    );
    let row = Setting::GithubToken;
    assert_eq!(app.plugin_value_text(row).as_deref(), Some(""));
    assert_eq!(
        app.plugin_value_placeholder(row),
        Some(t!("settings-plugin-secret-not-set"))
    );

    click_part(&mut app, SettingsPart::Field(row));
    app.edit_field(|field| field.insert("ghp_page0123"));
    app.settings_commit_field();
    assert_eq!(
        credentials::find_app_secret(AppSecret::GithubToken).as_deref(),
        Some("ghp_page0123")
    );
    let config = winc_backend::fs::read_to_string(dir.join("config.json")).unwrap_or_default();
    assert!(!config.contains("ghp_page0123"));
    assert_eq!(app.plugin_value_text(row).as_deref(), Some(DOTS));
    assert!(app.settings.changed.contains(&row));
    assert_eq!(app.reset_label(row), t!("settings-plugin-secret-clear"));
    shoot_if_asked(&mut app, "settings-plugins-github-token");

    click_part(&mut app, SettingsPart::Field(row));
    app.settings_commit_field();
    assert!(credentials::find_app_secret(AppSecret::GithubToken).is_some());
    paint(&mut app);
    click_part(&mut app, SettingsPart::Reset(row));
    assert_eq!(credentials::find_app_secret(AppSecret::GithubToken), None);
    assert_eq!(app.plugin_value_text(row).as_deref(), Some(""));
    assert!(!app.settings.changed.contains(&row));
    delete_for_test(&dir).unwrap();
}
