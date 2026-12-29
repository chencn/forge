//! 插件设置页「打开文件」一组：插件声明了 `opens` 的每个页面，以及是否用它打开匹配的文件。

use super::*;

/// 「打开文件」一组中的一行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginFilePageLine {
    /// 插件标识。
    pub plugin: String,
    /// 插件内的页面标识。
    pub page: String,
    /// 页面的标题。
    pub title: String,
    /// 页面打开的文件名模式，以逗号连接。
    pub patterns: String,
}

impl Listed {
    /// 返回插件 `plugin` 设置页的「打开文件」一组，插件没有声明 `opens` 的页面时为 `None`。
    pub(super) fn plugin_file_pages_section(&self, plugin: usize) -> Option<Section> {
        if self.plugin_page != Some(plugin) || self.plugin_file_pages.is_empty() {
            return None;
        }
        let rows = 0..self.plugin_file_pages.len();
        Some(Section {
            title: Some(t!("settings-plugin-file-pages")),
            items: rows
                .map(|row| Setting::PluginFilePage(plugin, row))
                .collect(),
        })
    }

    /// 返回打开着的插件设置页「打开文件」一组的第 `row` 行。
    pub fn plugin_file_page(&self, row: usize) -> Option<&PluginFilePageLine> {
        self.plugin_file_pages.get(row)
    }
}
