//! 插件设置页「按钮与命令」一组：插件声明的每个按钮和命令当前是否显示，不显示时的原因。

use super::*;

/// 插件设置页「按钮与命令」一组中的一行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PluginShownLine {
    /// 按钮或命令的标题。
    pub(crate) title: String,
    /// 种类，如「工具栏按钮」。
    pub(crate) kind: String,
    /// 当前是否显示。插件未开启时为 `None`，原因写在组标题下方。
    pub(crate) shown: Option<bool>,
    /// 显示时的补充说明或不显示的原因，没有时为空。
    pub(crate) detail: String,
}

impl PluginShownLine {
    /// 返回标题下方的说明：种类，有补充说明或原因时接在其后。
    pub(crate) fn subtitle(&self) -> String {
        match self.detail.is_empty() {
            true => self.kind.clone(),
            false => t!(
                "settings-plugin-shown-detail",
                kind = self.kind.as_str(),
                detail = self.detail.as_str()
            ),
        }
    }
}

/// 按「按钮与命令」一行中说明可用的宽度折行。
pub(crate) fn shown_lines(row: Rect, text: &str, measure: impl FnMut(&str) -> f32) -> Vec<&str> {
    let room = (row.w - SETTINGS_INSET * 2.0).max(0.0);
    crate::layout::wrap_text(text, room, measure)
}

impl Listed {
    /// 返回插件 `plugin` 设置页的「按钮与命令」一组，插件没有声明按钮和命令时为 `None`。
    pub(super) fn plugin_shown_section(&self, plugin: usize) -> Option<Section> {
        if self.plugin_page != Some(plugin) || self.plugin_shown.is_empty() {
            return None;
        }
        let note = self.plugin_shown_note.as_ref();
        let mut items: Vec<Setting> = note.map(|_| Setting::PluginShownNote).into_iter().collect();
        items.extend((0..self.plugin_shown.len()).map(|index| Setting::PluginShown(plugin, index)));
        Some(Section {
            title: Some(t!("settings-plugin-shown")),
            items,
        })
    }

    /// 返回打开着的插件设置页「按钮与命令」一组的第 `index` 行。
    pub(crate) fn plugin_shown_line(&self, index: usize) -> Option<&PluginShownLine> {
        self.plugin_shown.get(index)
    }

    /// 返回「按钮与命令」第 `index` 行的高度：标题一行，其下为折行后的说明。
    pub(super) fn plugin_shown_height(
        &self,
        index: usize,
        row: Rect,
        measure: &mut dyn FnMut(&str, SettingsText) -> f32,
    ) -> Option<f32> {
        let subtitle = self.plugin_shown.get(index)?.subtitle();
        let lines = shown_lines(row, &subtitle, |line| {
            measure(line, SettingsText::Description)
        });
        Some(SETTINGS_ROW_TALL + lines.len().saturating_sub(1) as f32 * SETTINGS_DESC_LINE)
    }
}
