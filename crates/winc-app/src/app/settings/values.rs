//! 设置项的取值：菜单类设置显示的文字，以及哪些设置项改过、怎样恢复默认。

use super::*;
use crate::app::plugins::secrets::SecretState;
use crate::credentials::AppSecret;

impl App {
    /// 返回「光标样式」设置项 `setting` 当前的选择：终端页的取终端设置，其余取编辑器设置。
    pub(in crate::app) fn cursor_style_of(&self, setting: Setting) -> winc_config::CursorStyle {
        if setting == Setting::TerminalCursorStyle {
            self.terminal_cursor_style()
        } else {
            self.config.cursor_style.unwrap_or_default()
        }
    }

    /// 返回「复制路径的分隔符」设置项 `setting` 当前的选择。
    pub(in crate::app) fn path_separator_of(&self, setting: Setting) -> winc_config::PathSeparator {
        let choice = if setting == Setting::CopyRelativePathSeparator {
            self.config.copy_relative_path_separator
        } else {
            self.config.copy_path_separator
        };
        choice.unwrap_or_default()
    }

    /// 返回点击后弹出菜单的设置项 `setting` 显示的文字，以及是否写成淡色（没有选择时）。
    pub(crate) fn choice_text(&self, setting: Setting) -> (String, bool) {
        if matches!(setting, Setting::PluginValue(..)) {
            (self.plugin_value_text(setting).unwrap_or_default(), false)
        } else if setting == Setting::Language {
            let choice = self.config.language.clone().unwrap_or_default();
            (self.locale_choice_label(&choice), false)
        } else if setting == Setting::RenderWhitespace {
            let choice = self.config.render_whitespace.unwrap_or_default();
            (winc_layout::whitespace_label(choice).to_owned(), false)
        } else if setting == Setting::IndentGuides {
            (
                winc_layout::bracket_guides_label(self.indent_guides()).to_owned(),
                false,
            )
        } else if setting == Setting::BracketGuides {
            (
                winc_layout::bracket_guides_label(self.bracket_pair_guides()).to_owned(),
                false,
            )
        } else if setting == Setting::BracketGuidesHorizontal {
            (
                winc_layout::bracket_guides_label(self.bracket_pair_guides_horizontal()).to_owned(),
                false,
            )
        } else if setting == Setting::AutoSave {
            let choice = self.config.auto_save.unwrap_or_default();
            (winc_layout::auto_save_label(choice).to_owned(), false)
        } else if matches!(setting, Setting::CursorStyle | Setting::TerminalCursorStyle) {
            let choice = self.cursor_style_of(setting);
            (winc_layout::cursor_style_label(choice).to_owned(), false)
        } else if setting == Setting::TerminalTheme {
            let choice = self
                .config
                .terminal_theme
                .unwrap_or(winc_config::ThemeChoice::Auto);
            (winc_layout::terminal_theme_label(choice).to_owned(), false)
        } else if setting == Setting::SmoothCaret {
            let choice = self.config.smooth_caret_movement.unwrap_or_default();
            (winc_layout::smooth_caret_label(choice).to_owned(), false)
        } else if setting == Setting::OpenFolderInNewWindow {
            let label = winc_layout::open_folder_label(self.config.open_folder_in_new_window);
            (label.to_owned(), false)
        } else if setting == Setting::DropFolder {
            let choice = self.config.drop_folder.unwrap_or_default();
            (winc_layout::drop_folder_label(choice).to_owned(), false)
        } else if setting == Setting::TreeSortOrder {
            let choice = self.config.tree_sort_order.unwrap_or_default();
            (winc_layout::tree_sort_order_label(choice).to_owned(), false)
        } else if setting == Setting::FindInFiles {
            let choice = self.search_style();
            (winc_layout::search_style_label(choice).to_owned(), false)
        } else if setting == Setting::GitOpenWorktree {
            let choice = self.config.git_open_worktree.unwrap_or_default();
            (winc_layout::open_worktree_label(choice).to_owned(), false)
        } else if setting == Setting::GitLogPlacement {
            let choice = self.config.git_log_placement.unwrap_or_default();
            (winc_layout::log_placement_label(choice).to_owned(), false)
        } else if matches!(
            setting,
            Setting::CopyPathSeparator | Setting::CopyRelativePathSeparator
        ) {
            let choice = self.path_separator_of(setting);
            (winc_layout::path_separator_label(choice).to_owned(), false)
        } else if setting == Setting::StartupView {
            let choice = self.startup_view();
            (winc_layout::startup_view_label(choice).to_owned(), false)
        } else if setting == Setting::GitPullMode {
            let choice = self.config.git_pull.unwrap_or_default();
            (winc_layout::pull_mode_label(choice).to_owned(), false)
        } else if setting == Setting::AiProtocol {
            (
                self.config
                    .ai_protocol
                    .unwrap_or_default()
                    .name()
                    .to_owned(),
                false,
            )
        } else if setting == Setting::VimClipboard {
            let choice = self.config.vim_clipboard.unwrap_or_default();
            (winc_layout::vim_clipboard_label(choice).to_owned(), false)
        } else if let Setting::VimKey(c) = setting {
            let owner = winc_layout::vim_key_owner_label(self.vim_owns_key(c));
            (owner.to_owned(), false)
        } else if setting == Setting::Keymap {
            (winc_keymap::current_preset().title().to_owned(), false)
        } else if setting == Setting::Zoom {
            (format!("{}%", self.config.ui_zoom.unwrap_or(100)), false)
        } else if setting == Setting::DefaultLanguage {
            let name = match self.default_language() {
                Some(language) => language.name,
                None => crate::app::MenuCommand::UsePlainText.label(),
            };
            (name.to_owned(), false)
        } else if setting == Setting::SplitPreviewPosition {
            let text = winc_layout::split_preview_position_label(self.split_position());
            (text.to_owned(), false)
        } else if setting == Setting::OutlinePosition {
            let position = self.config.outline_position.unwrap_or_default();
            (
                winc_layout::outline_position_label(position).to_owned(),
                false,
            )
        } else if setting == Setting::TextWidth {
            let choice = self.config.markdown_text_width.unwrap_or_default();
            (winc_layout::text_width_label(choice).to_owned(), false)
        } else if setting == Setting::BackgroundFit {
            let choice = self.config.ui_background_fit.unwrap_or_default();
            (winc_layout::background_fit_label(choice).to_owned(), false)
        } else if setting == Setting::BackgroundImage {
            let name = (self.config.ui_background_image.as_deref())
                .map(|path| winc_editor::display_name(std::path::Path::new(path)).into_owned());
            let none = name.is_none();
            (
                name.unwrap_or_else(|| t!("settings-background-none").to_owned()),
                none,
            )
        } else if setting == Setting::AiCommitPrompt {
            let custom = self.settings.custom_commit_prompt;
            let text = if custom {
                t!("settings-ai-commit-prompt-custom")
            } else {
                t!("settings-ai-commit-prompt-builtin")
            };
            (text.to_owned(), !custom)
        } else if setting == Setting::TerminalPosition {
            let text = if self.terminal_right() {
                t!("settings-terminal-position-right")
            } else {
                t!("settings-terminal-position-bottom")
            };
            (text.to_owned(), false)
        } else if setting == Setting::TerminalTabPosition {
            let text = if self.config.terminal_vertical_tabs == Some(true) {
                t!("settings-terminal-tab-position-right")
            } else {
                t!("settings-terminal-tab-position-top")
            };
            (text.to_owned(), false)
        } else if setting == Setting::TerminalRightClick {
            let choice = self.config.terminal_right_click.unwrap_or_default();
            (winc_layout::right_click_label(choice).to_owned(), false)
        } else if setting == Setting::TerminalOptionAsMeta {
            let choice = (self.config.option_as_meta).unwrap_or(winc_config::OptionAsMeta::Left);
            (winc_layout::option_as_meta_label(choice).to_owned(), false)
        } else {
            let none = || t!("settings-skip-on-save-none").to_owned();
            (self.skipped_on_save().unwrap_or_else(none), false)
        }
    }

    /// 返回联网命令当前的代理方式。
    pub(crate) fn proxy_mode(&self) -> ProxyMode {
        let address = self.config.network_proxy.as_deref().unwrap_or_default();
        if !address.is_empty() {
            ProxyMode::Custom
        } else if self.config.system_proxy == Some(false)
            || !ProxyMode::LISTED.contains(&ProxyMode::System)
        {
            ProxyMode::Environment
        } else {
            ProxyMode::System
        }
    }

    /// 返回代理一行显示的文字：方式的名称，或去掉用户名、密码和末尾 `/` 的自定义地址。
    pub(crate) fn proxy_text(&self) -> String {
        match self.proxy_mode() {
            ProxyMode::System => t!("settings-proxy-system").to_owned(),
            ProxyMode::Environment => t!("settings-proxy-environment").to_owned(),
            ProxyMode::Custom => {
                let address = self.config.network_proxy.as_deref().unwrap_or_default();
                let address = address.trim_end_matches('/');
                match address.split_once('@') {
                    Some((user, host)) => match user.split_once("://") {
                        Some((scheme, _)) => format!("{scheme}://{host}"),
                        None => host.to_owned(),
                    },
                    None => address.to_owned(),
                }
            }
        }
    }

    /// 设置自定义地址及其留空时是否跟随系统，并让后续的联网命令使用新配置。
    pub(in crate::app) fn set_proxy(&mut self, address: Option<String>, system: Option<bool>) {
        if self.config.network_proxy != address || self.config.system_proxy != system {
            self.config.network_proxy = address;
            self.config.system_proxy = system;
            winc_editor::proxy::configure(&self.config);
            self.save_config();
        }
        self.settings.error = None;
        self.request_redraw();
    }

    /// `setting` 是否写在配置文件里；没有对应配置项的为否。
    pub(crate) fn setting_is_set(&self, setting: Setting) -> bool {
        if setting == Setting::Proxy {
            return self.config.network_proxy.is_some() || self.config.system_proxy.is_some();
        }
        setting.key().is_some_and(|key| self.config.is_set(key))
    }

    /// 返回 `setting` 当前取值的文字，只用来比较两份配置下的取值是否相同。
    fn setting_shown(&self, setting: Setting) -> String {
        match setting.control() {
            // 插件为某些语言开启了保存时格式化时，写了开或关都与默认不同。
            SettingControl::Switch
                if setting == Setting::FormatOnSave
                    && !self.plugin_format_on_save_languages().is_empty() =>
            {
                format!("{:?}", self.config.format_on_save)
            }
            SettingControl::Switch => self.switch_on(setting).to_string(),
            SettingControl::Stepper => self.setting_value(setting).0,
            SettingControl::Choice => self.choice_text(setting).0,
            SettingControl::Themes => {
                format!("{:?}", self.config.theme.unwrap_or(ThemeChoice::Auto))
            }
            _ => self.setting_is_set(setting).to_string(),
        }
    }

    /// 重新找出取值与默认不同的设置项（`SettingsState::changed`）：写在配置文件里，并且去掉
    /// 这一项后取值会变的。
    pub(in crate::app) fn refresh_changed_settings(&mut self) {
        self.refresh_format_on_save_note();
        let modules = winc_layout::Modules {
            git: true,
            terminal: true,
            remote: true,
            plugins: true,
            lsp: true,
            debug: true,
        };
        let mut changed = Vec::new();
        for setting in Setting::all(&self.settings.listed, modules) {
            if setting == Setting::Proxy {
                if self.proxy_mode() != ProxyMode::DEFAULT {
                    changed.push(setting);
                }
                continue;
            }
            let Some(key) = setting.key().filter(|key| self.config.is_set(key)) else {
                continue;
            };
            let now = self.setting_shown(setting);
            let mut plain = self.config.clone();
            plain.unset(key);
            let written = std::mem::replace(&mut self.config, plain);
            let default = self.setting_shown(setting);
            self.config = written;
            if now != default {
                changed.push(setting);
            }
        }
        // 各键的归属合在一项配置里，逐键比较默认的归属。
        let keys = self.settings.listed.vim_keys.iter();
        changed.extend(
            keys.filter(|&&c| self.vim_key_changed(c))
                .map(|&c| Setting::VimKey(c)),
        );
        // 写在配置文件中的密钥已在上面按配置项列出。
        for secret in AppSecret::ALL {
            let setting = secret.setting();
            if self.app_secret_state(secret) == SecretState::Set && !changed.contains(&setting) {
                changed.push(setting);
            }
        }
        changed.extend(self.changed_plugin_values());
        self.settings.changed = changed;
    }

    /// 把 `setting` 恢复为默认：去掉配置文件中的这一项，效果与在设置页中改回默认相同。
    pub(in crate::app) fn settings_reset(&mut self, setting: Setting) {
        if matches!(setting, Setting::PluginValue(..)) {
            return self.reset_plugin_value(setting);
        }
        if let Some(secret) = AppSecret::of(setting) {
            self.settings_cancel_field();
            if secret == AppSecret::AiApiKey {
                self.remove_configured_ai_api_key();
            }
            return self.clear_app_secret(secret);
        }
        if setting == Setting::Proxy {
            self.settings_cancel_field();
            self.set_proxy(None, None);
            return;
        }
        if let Setting::VimKey(c) = setting {
            self.settings_leave_field();
            self.reset_vim_key(c);
            return;
        }
        let Some(key) = setting.key().filter(|key| self.config.is_set(key)) else {
            return;
        };
        self.settings_leave_field();
        self.vim_forget_option(setting);
        let mut config = self.config.clone();
        config.unset(key);
        self.adopt_config(config);
        self.settings.error = None;
        self.save_config();
    }
}

/// 联网命令的代理方式，由 `network.proxy` 和 `network.systemProxy` 两项决定。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProxyMode {
    /// 使用代理环境变量，没有时使用系统设置中的代理。
    System,
    /// 只使用代理环境变量。
    Environment,
    /// 使用自定义地址，覆盖代理环境变量。
    Custom,
}

impl ProxyMode {
    /// 菜单列出的方式。只有 macOS 和 Windows 能读到系统设置中的代理，其他平台上「系统」与
    /// 「环境变量」效果相同，不单独列出。
    pub(crate) const LISTED: &[ProxyMode] = if cfg!(any(target_os = "macos", windows)) {
        &[ProxyMode::System, ProxyMode::Environment, ProxyMode::Custom]
    } else {
        &[ProxyMode::Environment, ProxyMode::Custom]
    };

    /// 配置中没有这两项时的方式，即菜单的第一项。
    pub(crate) const DEFAULT: ProxyMode = ProxyMode::LISTED[0];
}
