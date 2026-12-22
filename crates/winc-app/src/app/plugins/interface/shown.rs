//! 插件按钮当前是否显示：依次沿用收集按钮、筛选按钮和排布按钮时的判断，不显示时给出原因。

use super::super::hidden::Shown;
use super::*;

impl App {
    /// 返回插件目录中第 `plugin` 个插件清单里第 `row` 个按钮在栏 `bar` 上的显示情况。按钮
    /// 不在已收集的贡献中（插件未开启）时为 `None`。
    pub(in crate::app::plugins) fn plugin_button_shown(
        &self,
        plugin: usize,
        row: usize,
        bar: ButtonLocation,
    ) -> Option<Result<Shown, Hidden>> {
        let all = &self.contributions()?.interface;
        if let Some(&hidden) = all.skipped.get(&(plugin, row)) {
            return Some(Err(hidden));
        }
        let index = (all.buttons[bar as usize].iter())
            .position(|button| button.entry.plugin == plugin && button.row == row)?;
        let entry = &all.buttons[bar as usize][index].entry;
        Some(self.collected_button_shown(entry, bar, index))
    }

    /// 返回栏 `bar` 上已收集的第 `index` 个按钮 `entry` 的显示情况。
    fn collected_button_shown(
        &self,
        entry: &Entry,
        bar: ButtonLocation,
        index: usize,
    ) -> Result<Shown, Hidden> {
        let sidebar = bar == ButtonLocation::Sidebar;
        if !sidebar && self.plugin_button_document().is_none() {
            return Err(Hidden::NoDocument);
        }
        let at = PluginTarget::Active;
        let input = self.interface_input(at, self.plugin_command_context_at(at).platform());
        if let Some(hidden) = self.plugin_entry_hidden(entry, &input, at) {
            return Err(hidden);
        }
        let status = bar == ButtonLocation::StatusBar;
        if !status && !sidebar && self.showing_background_pane() {
            return Err(Hidden::OtherPane);
        }
        let visible = self.visible_plugin_buttons(bar).iter();
        if !visible.into_iter().any(|button| button.index == index) {
            return Err(Hidden::Full);
        }
        if status && !self.status_bar_shown() {
            return Err(Hidden::StatusBarOff);
        }
        if sidebar && !self.file_tree_shown() {
            return Err(Hidden::SidebarOff);
        }
        if (self.plugin_button_rects(bar).iter()).any(|&(_, placed)| placed == index) {
            return Ok(Shown::Bar);
        }
        if bar == ButtonLocation::Toolbar && self.folded_plugin_buttons().contains(&index) {
            return Ok(Shown::More);
        }
        Err(Hidden::NoRoom)
    }
}
