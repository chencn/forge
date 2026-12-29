//! Git 页的 AI 请求头：每个请求头一行，右侧填写值，末尾的「添加请求头…」按「名称: 值」添加。

use super::*;
use winc_layout::kept;

impl App {
    /// 按配置重新列出 AI 提交信息与请求头行：打开设置、配置文件改动和提交请求头之后调用。
    pub(in crate::app) fn refresh_ai_header_rows(&mut self) {
        self.settings.listed.ai_commit_enabled =
            self.config.git_generate_commit_message == Some(true);
        let names = self.config.ai_headers.keys().map(|name| kept(name));
        self.settings.listed.ai_headers = names.collect();
    }

    /// 同步「生成提交信息」开关对应的设置行显隐：关闭时收起下方 AI 设置并清理其编辑/选中状态，
    /// 开启时刷新缓存并按需查找凭据存储中的 API 密钥。
    pub(in crate::app) fn sync_ai_commit_visibility(&mut self) {
        let enabled = self.config.git_generate_commit_message == Some(true);
        self.settings.listed.ai_commit_enabled = enabled;
        self.settings.cache = None;
        self.settings.scroll_base = None;
        let is_ai_sub = |s: Setting| {
            matches!(
                s,
                Setting::AiCommitPrompt
                    | Setting::AiBaseUrl
                    | Setting::AiApiKey
                    | Setting::AiProtocol
                    | Setting::AiModel
                    | Setting::AiReasoningEffort
                    | Setting::AiTimeout
                    | Setting::AiVerifyCertificate
                    | Setting::AiHeader(_)
                    | Setting::AddAiHeader
            )
        };
        if !enabled {
            if self
                .settings
                .editing
                .as_ref()
                .is_some_and(|(s, _)| is_ai_sub(*s))
            {
                self.settings_cancel_field();
            }
            if is_ai_sub(self.settings.selected) {
                self.settings.selected = Setting::GitGenerateCommitMessage;
            }
        } else if self.settings.open && self.settings.selected.page() == SettingsPage::Git {
            self.look_up_app_secret(crate::credentials::AppSecret::AiApiKey);
        }
    }

    /// 开始编辑时输入框中的内容：请求头的值；「添加请求头…」为空。
    pub(super) fn ai_header_value(&self, setting: Setting) -> Option<String> {
        match setting {
            Setting::AiHeader(name) => self.config.ai_headers.get(name).cloned(),
            _ => None,
        }
    }

    /// 提交请求头一行的值 `value`，清空即移除这一项；「添加请求头…」在第一个冒号处分开名称和
    /// 值，与已有的一项只差大小写时代替该项。
    ///
    /// 无法发送时留在输入框中并说明原因，配置不变。
    pub(super) fn settings_commit_ai_header(&mut self, setting: Setting, value: Option<String>) {
        let (name, value) = match (setting, value) {
            (Setting::AiHeader(name), value) => (name.to_owned(), value),
            (_, None) => return self.settings_cancel_field(),
            (_, Some(line)) => match line.split_once(':') {
                Some((name, value)) => (name.trim().to_owned(), Some(value.trim().to_owned())),
                None => (line, Some(String::new())),
            },
        };
        if let Some(value) = &value
            && !Config::ai_header_valid(&name, value)
        {
            let message = t!("settings-ai-header-invalid").to_owned();
            self.settings.error = Some((setting, message));
            self.request_redraw();
            return;
        }
        self.settings_cancel_field();

        let index = (self.settings.listed.ai_headers.iter()).position(|&n| n == name);
        let mut headers = self.config.ai_headers.clone();
        headers.retain(|n, _| !n.eq_ignore_ascii_case(&name));
        let removed = value.is_none();
        if let Some(value) = value {
            headers.insert(name.clone(), value);
        }
        if headers != self.config.ai_headers {
            self.config.ai_headers = headers;
            self.save_config();
            self.refresh_ai_header_rows();
        }
        // 移除后选中原位置上的下一行，没有了就选中「添加请求头…」。
        let listed = &self.settings.listed.ai_headers;
        self.settings.selected = if removed {
            (index.and_then(|index| listed.get(index).or(listed.last())))
                .map_or(Setting::AddAiHeader, |&next| Setting::AiHeader(next))
        } else {
            Setting::AiHeader(kept(&name))
        };
        self.settings_scroll_into_view();
        self.request_redraw();
    }
}
