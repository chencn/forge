//! 设置项的输入框：开始编辑、键入时的字体预览、提交与放弃；字体的检查和选择见 `fonts`。

use super::*;
use crate::credentials::AppSecret;

impl App {
    /// 开始编辑文本设置，输入框中是当前的设置并全选，直接键入即替换。
    pub(in crate::app) fn settings_start_editing(&mut self, setting: Setting) {
        if matches!(&self.settings.editing, Some((s, _)) if *s == setting) {
            self.set_focus(Focus::Setting);
            return;
        }

        self.settings_leave_field();

        let current = match tool_setting(setting) {
            Some((task, id)) => self.user_command(task, id),
            None if let Setting::LspCommand(id, slot) = setting => self
                .lsp_commands_for(id)
                .and_then(|list| list.get(slot))
                .map(|entry| entry.line.clone()),
            None if self.plugin_value_secret(setting).is_some() => None,
            None if matches!(setting, Setting::GithubToken | Setting::AiApiKey) => None,
            None if matches!(setting, Setting::PluginValue(..)) => self.plugin_value_text(setting),
            None if setting == Setting::TerminalShell => self.config.terminal_shell.clone(),
            None if setting == Setting::Proxy => self.config.network_proxy.clone(),
            None if setting == Setting::GitPath => self.config.git_path.clone(),
            None if setting == Setting::LatexPath => self.config.latex_path.clone(),
            None if let Setting::DebugAdapter(name) = setting => {
                self.config.debug_adapters.get(name).cloned()
            }
            None if setting == Setting::EditorRulers => rulers_text(&self.config.editor_rulers),
            None if setting == Setting::FilesExclude => exclude_text(&self.config.files_exclude),
            None if setting.is_plain_text() => plain_text(&mut self.config, setting).clone(),
            None if setting.is_font_weight() => Some(self.setting_value(setting).0),
            None if setting.is_ai_header() => self.ai_header_value(setting),
            None if setting.is_host_setting() => self.host_value(setting),
            None => self.font_setting(setting).clone(),
        };
        // 输入密钥和机密设置时以圆点代替明文，输入框从空白开始。
        let mut field = match setting {
            Setting::AiApiKey | Setting::GithubToken => TextField::masked(),
            _ if self.plugin_value_secret(setting).is_some() => TextField::masked(),
            _ if self.plugin_value_multiline(setting) => TextField::multiline(),
            _ => TextField::default(),
        };
        let initial = current.as_deref().unwrap_or(match setting {
            Setting::WordSeparators => winc_core::movement::DEFAULT_WORD_SEPARATORS,
            _ => "",
        });
        field.set_text(initial);
        field.select_all();

        self.settings.selected = setting;
        self.settings.editing = Some((setting, field));
        self.settings.editing_original = current;
        self.settings.error = None;
        self.set_focus(Focus::Setting);
        self.reset_blink();
        self.request_redraw();
    }

    /// 离开正在编辑的输入框：先提交；字体名不对时放弃本次输入，字体设置退回开始编辑前的值，
    /// 出错原因仍显示在该行。
    ///
    /// 换页、点击其他控件、按 `Tab` 时调用，不会因为名字不对而把用户困在输入框中；只有按 `↩`
    /// 提交时，名字不对才停留在输入框里。
    pub(in crate::app) fn settings_leave_field(&mut self) {
        if self.settings.editing.is_none() {
            return;
        }
        self.settings_commit_field();
        let error = self.settings.error.take();
        self.settings_cancel_field();
        self.settings.error = error;
    }

    /// 键入时只更新配置中的值，不改变正在使用的字体。
    ///
    /// 键入到一半的名字（例如 `Menl`）原本就找不到，每敲一个字符就换一次字体会使界面反复变化。
    /// 回车提交时才真正换字体。
    pub(in crate::app) fn settings_live_font(&mut self) {
        let Some((setting, field)) = self.settings.editing.as_ref() else {
            return;
        };

        let setting = *setting;
        if setting.control() != SettingControl::Font {
            return;
        }
        let text = field.text().trim().to_owned();
        *self.font_setting(setting) = (!text.is_empty()).then_some(text);
        self.settings.error = None;
    }

    /// 放弃编辑：字体设置退回开始编辑前的值（键入过程中配置已被改为中间状态）。
    ///
    /// 格式化命令在键入时不改配置，因此不需要退回。
    pub(in crate::app) fn settings_cancel_field(&mut self) {
        let Some((setting, _)) = self.settings.editing.take() else {
            return;
        };

        let original = self.settings.editing_original.take();
        if setting.control() == SettingControl::Font {
            *self.font_setting(setting) = original;
        }
        self.settings.error = None;

        if self.focus == Focus::Setting {
            self.set_focus(Focus::Settings);
        }

        self.request_redraw();
    }

    /// 提交正在编辑的文本设置。
    pub(in crate::app) fn settings_commit_field(&mut self) {
        let Some((setting, field)) = self.settings.editing.as_ref() else {
            return;
        };
        let (setting, text) = (*setting, field.text().trim().to_owned());
        let value = (!text.is_empty()).then_some(text);

        match tool_setting(setting) {
            Some((task, id)) => self.settings_commit_command(task, id, value),
            None if matches!(setting, Setting::PluginValue(..)) => {
                self.commit_plugin_field(setting)
            }
            None if setting == Setting::GithubToken => self.commit_github_token(),
            // 留空提交不改变已保存的密钥。
            None if setting == Setting::AiApiKey => {
                self.settings_cancel_field();
                if let Some(key) = value {
                    self.save_app_secret(AppSecret::AiApiKey, key);
                }
            }
            None if let Setting::LspCommand(id, slot) = setting => {
                self.settings_commit_lsp(id, slot, value)
            }
            None if setting == Setting::TerminalShell => {
                self.settings.editing = None;
                self.settings.editing_original = None;
                self.settings.error = None;
                self.set_focus(Focus::Settings);
                self.set_terminal_shell(value);
            }
            // 地址无效时留在输入框中并说明原因，配置不变。
            None if setting == Setting::Proxy => {
                if value
                    .as_deref()
                    .is_some_and(|a| Config::proxy_address(a).is_none())
                {
                    self.settings.error = Some((setting, t!("settings-proxy-invalid").to_owned()));
                    self.request_redraw();
                    return;
                }
                self.settings_cancel_field();
                self.set_proxy(value, self.config.system_proxy);
            }
            None if setting == Setting::GitPath => {
                self.settings.editing = None;
                self.settings.editing_original = None;
                self.settings.error = None;
                self.set_focus(Focus::Settings);
                self.set_git_path(value);
            }
            None if setting == Setting::LatexPath => {
                self.settings.editing = None;
                self.settings.editing_original = None;
                self.settings.error = None;
                self.set_focus(Focus::Settings);
                self.set_latex_path(value);
            }
            None if let Setting::DebugAdapter(name) = setting => {
                self.settings_cancel_field();
                if value.is_some() {
                    self.allow_tools(false, true);
                }
                let enabled = self.debug_enabled();
                match value {
                    Some(command) => self.config.debug_adapters.insert(name.to_owned(), command),
                    None => self.config.debug_adapters.remove(name),
                };
                self.save_config();
                if self.debug_enabled() != enabled {
                    self.debug_module_changed();
                }
            }
            // 不是数字或超出范围时保留原来的字重。
            None if setting.is_font_weight() => {
                self.settings_cancel_field();
                let weight = value
                    .and_then(|text| text.parse::<f32>().ok())
                    .filter(|weight| Config::FONT_WEIGHT_RANGE.contains(weight));
                if let Some(weight) = weight {
                    self.set_font_weight(setting, weight.round() as u16);
                }
            }
            None if setting == Setting::EditorRulers => self.settings_commit_rulers(value),
            None if setting == Setting::FilesExclude => self.settings_commit_exclude(value),
            None if setting.is_ai_header() => self.settings_commit_ai_header(setting, value),
            None if setting.is_host_setting() => self.settings_commit_host(setting, value),
            None if setting.is_plain_text() => {
                self.settings.editing = None;
                self.settings.editing_original = None;
                self.settings.error = None;
                self.set_focus(Focus::Settings);
                let value = if setting == Setting::WordSeparators
                    && value.as_deref() == Some(winc_core::movement::DEFAULT_WORD_SEPARATORS)
                {
                    None
                } else {
                    value
                };
                let field = plain_text(&mut self.config, setting);
                if *field != value {
                    *field = value;
                    if setting == Setting::WordSeparators {
                        winc_core::movement::set_word_separators(
                            self.config.word_separators.as_deref(),
                        );
                    }
                    self.save_config();
                }
                self.request_redraw();
            }
            None => self.settings_commit_font(setting, value),
        }
    }

    /// 提交格式化（修复）命令并写回配置；`command` 为 `None`（清空）表示自动选择。
    ///
    /// 打开的目录在远端主机上时格式化命令写入这台主机的 `formatCommands`，清空即去掉主机的这一
    /// 项，改用全局的设置。命令对应的程序找不到时同样保存（工具可能只装在其他项目里，或稍后才
    /// 安装），提醒显示在名字下方。
    pub(super) fn settings_commit_command(
        &mut self,
        task: Task,
        id: &'static str,
        command: Option<String>,
    ) {
        self.settings.editing = None;
        self.settings.editing_original = None;
        self.settings.error = None;
        self.set_focus(Focus::Settings);
        if task == Task::Format && self.settings.listed.remote_host.is_some() {
            self.update_host(|host| {
                match command {
                    Some(command) => host.format_commands.insert(id.to_owned(), command),
                    None => host.format_commands.remove(id),
                };
            });
        } else {
            let commands = task_commands_mut(&mut self.config, task);
            match command {
                Some(command) => commands.insert(id.to_owned(), command),
                None => commands.remove(id),
            };
            self.save_config();
        }
        self.refresh_format_rows(false);
        self.request_redraw();
    }
}

/// 返回照原样保存的一项文本设置在配置中的值：调用模型的接口地址、模型名或推理强度
/// （见 [`Setting::is_ai_text`]），粘贴图片的目录、文件名（见 [`Setting::is_markdown_image`]），
/// 终端的启动目录，或单词分隔符。
fn plain_text(config: &mut Config, setting: Setting) -> &mut Option<String> {
    match setting {
        Setting::AiBaseUrl => &mut config.ai_base_url,
        Setting::AiModel => &mut config.ai_model,
        Setting::AiReasoningEffort => &mut config.ai_reasoning_effort,
        Setting::MarkdownImageFolder => &mut config.markdown_image_folder,
        Setting::MarkdownImageName => &mut config.markdown_image_name,
        Setting::TerminalStartFolder => &mut config.terminal_start_folder,
        _ => &mut config.word_separators,
    }
}
