//! 设置页中的字体设置：检查字体能否使用，提交和选择字体及后备字体。

use super::*;

/// 返回字体设置值 `value` 不能用的原因；未设置或能用时返回 `None`。
fn font_error(value: &Option<String>) -> Option<String> {
    let (spec, name, error) = unusable_font(value)?;
    let name = name.as_str();
    Some(match (error, spec) {
        (FontError::NotFound, FontSpec::Name(_)) => t!("settings-font-not-installed", name = name),
        (FontError::NotFound, FontSpec::Path(_)) => t!("settings-font-file-not-found", name = name),
        // 渲染层以后可能加入新的原因，都按无法使用处理。
        _ => t!("settings-font-unsupported", name = name),
    })
}

impl App {
    /// 返回 `page` 上配置了但用不了的字体，以及原因；没有时返回 `None`。
    ///
    /// 这样的字体在启动时已改用默认字体，但设置中仍是原来的名字，因此在该行写明原因。
    pub(super) fn broken_font(&self, page: SettingsPage) -> Option<(Setting, String)> {
        let fonts = [
            Setting::EditorFont,
            Setting::UiFont,
            Setting::TerminalFont,
            Setting::MarkdownFont,
        ];
        fonts
            .into_iter()
            .filter(|setting| setting.page() == page)
            .find_map(|setting| font_error(self.font_value(setting)).map(|error| (setting, error)))
    }

    /// 字体设置项 `setting` 在配置中的值：以逗号分隔的字体列表，未设置时为 `None`。
    pub(in crate::app) fn font_value(&self, setting: Setting) -> &Option<String> {
        match setting {
            Setting::UiFont => &self.config.ui_font,
            Setting::TerminalFont => &self.config.terminal_font,
            Setting::MarkdownFont => &self.config.markdown_font,
            _ => &self.config.editor_font,
        }
    }

    /// 字体设置项 `setting` 在配置中的值，可以修改，见 [`Self::font_value`]。
    pub(super) fn font_setting(&mut self, setting: Setting) -> &mut Option<String> {
        match setting {
            Setting::UiFont => &mut self.config.ui_font,
            Setting::TerminalFont => &mut self.config.terminal_font,
            Setting::MarkdownFont => &mut self.config.markdown_font,
            _ => &mut self.config.editor_font,
        }
    }

    /// 提交字体名：立刻换字体并写回配置。
    ///
    /// 名字无法识别就留在输入框里，配置退回原值。
    ///
    /// 清空表示使用平台默认字体，这是允许的：配置中留空即默认，输入框中显示「系统默认」。
    pub(super) fn settings_commit_font(&mut self, setting: Setting, value: Option<String>) {
        // 无法识别的字体名要在这里拦截：渲染层找不到字体时会静默回退到默认字体，
        // 用户会以为设置已生效，但画面没有变化。
        if let Some(message) = font_error(&value) {
            self.settings.error = Some((setting, message));
            self.request_redraw();
            return;
        }

        let original = self.settings.editing_original.clone();
        *self.font_setting(setting) = value;

        match self.apply_fonts() {
            Ok(()) => {
                self.settings.editing = None;
                self.settings.editing_original = None;
                self.settings.error = None;
                self.set_focus(Focus::Settings);
                self.save_config();
            }
            Err(message) => {
                // 无法应用时退回原值，配置中不保留无法使用的字体。
                *self.font_setting(setting) = original;
                self.settings.error = Some((setting, message));
            }
        }

        self.request_redraw();
    }

    /// 应用字体菜单中选中的字体；`None` 表示系统默认。
    ///
    /// 字体不能使用时配置保持原值，原因显示在该行。
    pub(in crate::app) fn settings_choose_font(&mut self, setting: Setting, value: Option<String>) {
        self.settings.editing_original = self.font_setting(setting).clone();
        self.settings_commit_font(setting, value);
        self.settings.editing_original = None;
    }

    /// 字体菜单中选中字体 `name`：换掉列表中的第一个字体，其后的后备字体保留（`name` 原在其中
    /// 时从中移去）。
    pub(in crate::app) fn settings_choose_primary_font(&mut self, setting: Setting, name: &str) {
        let current = self.font_value(setting).clone();
        let list = winc_config::font_list(current.as_deref());
        let rest = list.into_iter().skip(1).filter(|&n| n != name);
        let list: Vec<&str> = std::iter::once(name).chain(rest).collect();
        self.settings_choose_font(setting, Some(list.join(", ")));
    }

    /// 「后备字体」中点击字体 `name`：不在列表中时加到末尾，已在其中时移去。第一个字体不变。
    pub(in crate::app) fn settings_toggle_fallback_font(&mut self, setting: Setting, name: &str) {
        let current = self.font_value(setting).clone();
        let mut list = winc_config::font_list(current.as_deref());
        if list.first().is_none_or(|&first| first == name) {
            return;
        }
        match list.iter().position(|&n| n == name) {
            Some(at) => _ = list.remove(at),
            None => list.push(name),
        }
        self.settings_choose_font(setting, Some(list.join(", ")));
    }
}
