//! 插件设置页「打开文件」一组的内容和开关：每个声明了 `opens` 的页面是否用来打开匹配的文件。

use super::*;
use winc_layout::PluginFilePageLine;

impl App {
    /// 重新列出打开着的插件设置页「打开文件」一组的各行，内容改变时重绘。
    pub(crate) fn refresh_plugin_file_pages(&mut self) {
        let page = (self.settings.listed.plugin_page).filter(|_| self.settings.open);
        let lines = page.and_then(|index| self.plugin_file_page_lines(index));
        let lines = lines.unwrap_or_default();
        if self.settings.listed.plugin_file_pages != lines {
            self.settings.listed.plugin_file_pages = lines;
            self.request_redraw();
        }
    }

    /// 返回插件目录中第 `index` 个插件声明了 `opens` 的页面，按清单中的顺序。
    fn plugin_file_page_lines(&self, index: usize) -> Option<Vec<PluginFilePageLine>> {
        let installed = self
            .plugins
            .as_ref()?
            .catalog
            .as_ref()?
            .plugins
            .get(index)?;
        let plugin = installed.manifest.as_ref().ok()?;
        let pages = plugin.pages.iter().filter(|page| !page.opens.is_empty());
        let lines = pages.map(|page| PluginFilePageLine {
            plugin: plugin.id.clone(),
            page: page.id.clone(),
            title: page.title.clone(),
            patterns: page.opens.join(", "),
        });
        Some(lines.collect())
    }

    /// 打开（`on` 为真）或关掉「打开文件」一组第 `row` 行的页面：关掉的页面不再打开文件，也不
    /// 列在「打开方式」中。已打开的页面标签保持不变。
    pub(in crate::app) fn set_file_page_on(&mut self, row: usize, on: bool) {
        let Some(line) = self.settings.listed.plugin_file_page(row).cloned() else {
            return;
        };
        self.update_state(move |state| state.set_file_page_on(&line.plugin, &line.page, on));
        self.link
            .shared
            .request(crate::winc::Request::PluginGrantsChanged(self.link.key));
        self.refresh_plugins();
        self.request_redraw();
    }
}
