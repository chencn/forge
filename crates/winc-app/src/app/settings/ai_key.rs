//! Git 页中的「API 密钥」：保存在系统凭据存储中，不写入配置文件。
//!
//! 凭据存储中没有密钥时使用配置文件中的 `ai.apiKey`。在设置页中保存密钥后，配置文件中的明文随之
//! 去掉；写入凭据存储失败时明文保持不变。读写在凭据线程中进行，界面只使用是否已保存的缓存。

use super::*;
use crate::app::plugins::secrets::{DOTS, SecretState};
use crate::credentials::{self, AppSecret};

/// 返回请求使用的密钥：系统凭据存储中保存的优先，没有时使用配置文件中的 `configured`。
///
/// 访问系统的凭据存储，可能等待用户解锁钥匙串：应在后台线程调用。
pub(in crate::app) fn effective(configured: Option<String>) -> Option<String> {
    credentials::find_app_secret(AppSecret::AiApiKey).or(configured)
}

/// 返回密钥 `key` 的显示文本：8 个圆点加末尾 4 个字符；不超过 8 个字符时只显示圆点。
fn masked(key: &str) -> String {
    let count = key.chars().count();
    let shown = if count > 8 { 4 } else { 0 };
    let tail: String = key.chars().skip(count - shown).collect();
    format!("{DOTS}{tail}")
}

impl App {
    /// 「API 密钥」一项显示的文字：已保存时为固定的圆点，使用配置文件中的密钥时另显示末尾几位，
    /// 都没有时返回 `None`。
    pub(crate) fn ai_api_key_text(&self) -> Option<String> {
        if self.app_secret_state(AppSecret::AiApiKey) == SecretState::Set {
            return Some(DOTS.to_owned());
        }
        self.config.ai_api_key.as_deref().map(masked)
    }

    /// 「API 密钥」一项为空时显示的提示文字。
    pub(crate) fn ai_api_key_placeholder(&self) -> &'static str {
        let editing = matches!(&self.settings.editing, Some((s, _)) if *s == Setting::AiApiKey);
        match self.app_secret_state(AppSecret::AiApiKey) {
            SecretState::Unavailable => t!("settings-plugin-secret-unavailable"),
            _ if editing && self.ai_api_key_text().is_some() => DOTS,
            _ => t!("settings-ai-api-key-unset"),
        }
    }

    /// 去掉配置文件中的 `ai.apiKey`；没有这一项时不写文件。
    pub(in crate::app) fn remove_configured_ai_api_key(&mut self) {
        if self.config.ai_api_key.take().is_some() {
            self.save_config();
        }
    }
}
