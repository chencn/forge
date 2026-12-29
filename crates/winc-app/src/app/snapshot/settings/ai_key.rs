//! Git 页中的「API 密钥」：保存到系统凭据存储，兼容配置文件中的 `ai.apiKey`。

use super::*;
use crate::app::plugins::secrets::{AppSecretChange, SecretsDone};
use crate::app::settings::ai_key::effective;
use crate::credentials::{self, AppSecret};

/// 写入凭据存储失败时保留配置文件中的密钥，保存成功后从配置文件中去掉，其他设置不变。留空
/// 提交不改变密钥，「清除」同时删除两处的密钥。
#[test]
fn saving_the_api_key_moves_it_out_of_the_config_file() {
    let dir = search_folder("settings-ai-api-key");
    let path = dir.join("config.json");
    std::fs::write(&path, r#"{"ai":{"apiKey":"sk-legacy","model":"m"}}"#).unwrap();
    let mut app = app_with(&dir, false);
    app.config = Config::load_from(&path).0;
    app.store.saved_config = app.config.clone();
    app.store.config_path = Some(path.clone());
    credentials::forget_app_secret(AppSecret::AiApiKey);
    let used = |app: &App| effective(app.config.ai_api_key.clone());
    let row = Setting::AiApiKey;
    app.open_settings();
    app.settings_show_page(SettingsPage::Git);

    let failed = SecretsDone::app(AppSecret::AiApiKey, true, false, AppSecretChange::Failed);
    app.receive_plugin_secrets(failed);
    assert_eq!(used(&app).as_deref(), Some("sk-legacy"));

    app.settings_start_editing(row);
    app.edit_field(|field| field.insert("sk-stored"));
    app.settings_commit_field();
    assert_eq!(used(&app).as_deref(), Some("sk-stored"));
    let saved = Config::load_from(&path).0;
    assert_eq!(saved.ai_api_key, None);
    assert_eq!(saved.ai_model.as_deref(), Some("m"));

    app.settings_start_editing(row);
    app.settings_commit_field();
    assert_eq!(used(&app).as_deref(), Some("sk-stored"));

    app.config.ai_api_key = Some("sk-again".into());
    app.save_config();
    app.settings_reset(row);
    assert_eq!(used(&app), None);
    assert_eq!(Config::load_from(&path).0.ai_api_key, None);
    delete_for_test(&dir).unwrap();
}
