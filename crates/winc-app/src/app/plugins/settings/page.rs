//! 单个插件设置页的导航、焦点与命中区域。

use super::*;
use winc_layout::{PluginTab, plugin_header_menu_rect, plugin_row_menu_rect};

impl App {
    /// 选中的行在插件重新载入后不再存在时，改为选中同一页中的另一行，
    /// 这一页不再列出时改到「模块」页。
    pub(in crate::app) fn settle_settings_selection(&mut self) {
        let selected = self.settings.selected;
        let missing = match selected {
            Setting::Plugin(index) => index >= self.settings.listed.plugins,
            Setting::PluginValue(.., SettingsPage::LanguageServices) => {
                !SettingsPage::LanguageServices
                    .sections(&self.settings.listed)
                    .iter()
                    .any(|section| section.items.contains(&selected))
            }
            Setting::PluginValue(..) => !self
                .settings
                .listed
                .plugin_value(selected)
                .is_some_and(|row| row.visible),
            Setting::LspCommand(id, slot) => !self.settings.listed.lsp.contains(&(id, slot)),
            Setting::DebugAdapter(name) => !self.settings.listed.debug_adapters.contains(&name),
            Setting::PluginRememberedEmpty(index)
            | Setting::PluginRememberedValue(index, _)
            | Setting::PluginEditInputs(index)
            | Setting::PluginForgetInputs(index) => !self.settings.listed.plugin_has_inputs(index),
            Setting::PluginUpdateAll => self.settings.listed.plugin_update_count() == 0,
            Setting::PluginCategory => !self.settings.listed.has_plugin_categories(),
            Setting::PluginRun(index, run) => self.settings.listed.plugin_run(index, run).is_none(),
            setting if setting.page() == SettingsPage::Plugins => !self.plugins_enabled(),
            _ => false,
        };
        if missing && matches!(&self.settings.editing, Some((edited, _)) if *edited == selected) {
            self.settings_cancel_field();
        }
        if missing && selected.page() != SettingsPage::Plugins {
            self.settings.selected = if selected.page() == SettingsPage::Debug {
                (self.settings.listed.debug_adapters.first())
                    .map_or(selected, |name| Setting::DebugAdapter(name))
            } else {
                Setting::LspAutoStart
            };
        } else if missing {
            self.settings.selected = if self.plugins_enabled() {
                Setting::PluginSearch
            } else {
                if self.focus == Focus::PluginSearch {
                    self.set_focus(Focus::Settings);
                }
                Setting::PluginsModule
            };
        }
        self.leave_unlisted_settings_page();
    }

    /// 页面标签和市场的「打开」按钮使用相同的导航与选中项加载逻辑。
    pub(in crate::app) fn show_plugin_tab(&mut self, tab: PluginTab) {
        let prev = self.settings.listed.plugin_tab;
        self.settings.listed.plugin_tab = tab;
        self.settings.scroll = 0.0;
        self.settings.cache = None;
        self.reset_plugin_detail();
        self.settings.plugin_tab_slide = self
            .settings
            .plugin_detail_fade
            .filter(|_| prev != tab)
            .map(|clock| (prev, clock));
        match tab {
            PluginTab::Marketplace => self.ensure_market_detail(),
            PluginTab::Installed => {
                self.prepare_installed_plugin_detail(self.settings.listed.selected_installed)
            }
            PluginTab::Settings => {}
        }
        self.request_redraw();
    }

    pub(in crate::app) fn reset_plugin_detail(&mut self) {
        self.settings.plugin_detail_scroll = 0.0;
        self.settings.plugin_subtab_slide = None;
        self.settings.plugin_body_fade = None;
        self.settings.plugin_detail_fade = self.clock(crate::app::animation::DETAILS_FADE);
    }

    pub(in crate::app) fn switch_plugin_detail_tab(&mut self, from: SettingsPart) {
        self.settings.plugin_detail_scroll = 0.0;
        self.settings.plugin_body_fade = self.clock(crate::app::animation::DETAILS_FADE);
        self.settings.plugin_subtab_slide =
            self.settings.plugin_body_fade.map(|clock| (from, clock));
    }

    fn load_plugin_secrets(&mut self, index: usize) {
        let owner = self
            .plugin_at(index)
            .and_then(|entry| entry.manifest.as_ref().ok());
        self.look_up_plugin_secrets(owner.and_then(secrets::secret_owner));
    }

    /// 查找语言服务器页列出的插件机密设置是否已保存。
    pub(in crate::app) fn look_up_listed_plugin_secrets(&mut self) {
        let sections = SettingsPage::LanguageServices.sections(&self.settings.listed);
        for setting in sections.into_iter().flat_map(|section| section.items) {
            if let Setting::PluginValue(index, _, plugin::SettingType::Secret, _) = setting {
                self.load_plugin_secrets(index);
            }
        }
    }

    /// 为「已安装」右侧分栏详情加载所选插件的凭据掩码、重置状态与本地文档（不离开分栏视图）。
    pub(in crate::app) fn prepare_installed_plugin_detail(&mut self, index: usize) {
        self.load_plugin_secrets(index);
        self.refresh_plugin_reset_links();
        self.look_up_plugin_requires(false);
        self.ensure_local_plugin_readme(index);
    }

    pub(in crate::app) fn open_plugin_settings(&mut self, index: usize) {
        self.open_settings_target(crate::winc::SettingsTarget::Plugin(index));
    }

    pub(in crate::app) fn open_plugin_settings_local(&mut self, index: usize) {
        let Some(folder) = self.plugin_at(index).map(|entry| entry.folder.clone()) else {
            return;
        };
        self.load_plugin_secrets(index);
        self.open_settings_local(crate::winc::SettingsTarget::Default);
        self.settings_leave_field();
        if self.settings.plugin_page.is_none()
            && self.settings.selected.page() == SettingsPage::Plugins
            && !self.settings_searching()
        {
            self.settings.plugin_list_scroll = Some(self.settings.scroll);
        }
        self.settings.plugin_page = Some(folder);
        self.settings.listed.plugin_page = Some(index);
        self.settings.selected = Setting::PluginHeader(index);
        self.settings.scroll = 0.0;
        self.finish_plugin_page_navigation();
        self.settings_nav_into_view();
        self.refresh_plugin_reset_links();
        self.look_up_plugin_requires(true);
        self.refresh_plugin_shown();
    }

    pub(in crate::app) fn close_plugin_settings(&mut self) -> bool {
        if self.settings.plugin_page.take().is_none() {
            return false;
        }
        let index = self.settings.listed.plugin_page.take();
        self.settings_cancel_field();
        self.settings.selected = if !self.plugins_enabled() {
            Setting::PluginsModule
        } else if let Some(index) = index.filter(|index| {
            !self.settings.listed.plugins_filtered()
                || self.settings.listed.installed_matches.contains(index)
        }) {
            Setting::Plugin(index)
        } else {
            Setting::InstallPlugin
        };
        self.settings.scroll = self.settings.plugin_list_scroll.take().unwrap_or(0.0);
        self.refresh_plugin_reset_links();
        self.community_page_opened();
        self.finish_plugin_page_navigation();
        self.settings.scroll = self
            .settings
            .scroll
            .min(self.settings_layout().max_scroll());
        true
    }

    fn finish_plugin_page_navigation(&mut self) {
        self.settings.search.set_text("");
        self.settings.before_search = None;
        self.settings.error = None;
        self.settings.cache = None;
        self.settings.scroll_base = None;
        self.settings.scrolled_at = None;
        self.settings.hover = None;
        self.pointer.settings_plugin_pressed = None;
        self.set_hover(Hover::None);
        if matches!(
            self.focus,
            Focus::Settings | Focus::SettingsSearch | Focus::Setting | Focus::PluginSearch
        ) {
            self.set_focus(Focus::Settings);
        }
        self.request_redraw();
    }

    /// 重新读取插件后，插件页所示的插件是否仍在同一位置，且目录、是否拥有设置值和声明的设置都
    /// 没有变化：这时页面上选中的行和正在编辑的值仍指向同一项设置，可以保留。
    pub(in crate::app::plugins) fn plugin_page_kept(
        &self,
        catalog: Option<&PluginCatalog>,
    ) -> bool {
        let Some(index) = self.settings.listed.plugin_page else {
            return false;
        };
        fn settings(plugin: &InstalledPlugin) -> (bool, Option<&[plugin::Setting]>) {
            let manifest = plugin.manifest.as_ref().ok();
            (
                plugin.owns_values(),
                manifest.map(|manifest| &manifest.settings[..]),
            )
        }
        let new = catalog.and_then(|catalog| catalog.plugins.get(index));
        matches!((self.plugin_at(index), new), (Some(old), Some(new))
            if old.folder == new.folder && settings(old) == settings(new))
    }

    fn plugin_index_at(&self, folder: &Path) -> Option<usize> {
        self.plugins
            .as_ref()?
            .catalog
            .as_ref()?
            .plugins
            .iter()
            .position(|plugin| plugin.folder == folder)
    }

    pub(in crate::app::plugins) fn sync_plugin_page(&mut self) {
        let Some(folder) = &self.settings.plugin_page else {
            self.refresh_plugin_reset_links();
            return;
        };
        let old = self.settings.listed.plugin_page;
        self.settings.listed.plugin_page = self.plugin_index_at(folder);
        match self.settings.listed.plugin_page {
            None => {
                self.close_plugin_settings();
            }
            Some(index)
                if !self.settings_searching()
                    && (old != Some(index)
                        || !self
                            .plugin_page_items(index)
                            .contains(&self.settings.selected)
                            && self.settings.selected != Setting::PluginHeader(index)) =>
            {
                self.settings.selected = Setting::PluginHeader(index);
            }
            Some(_) => {}
        }
        self.refresh_plugin_reset_links();
        if self.settings.listed.plugin_page.is_some()
            && self.settings.scroll > 0.0
            && !self.settings_searching()
        {
            self.settings.scroll = self
                .settings
                .scroll
                .min(self.settings_layout().max_scroll());
        }
        self.look_up_plugin_requires(false);
    }

    /// 返回当前正在查看详情或设置的插件序号（兼容独立插件页与分栏「已安装」右栏）。
    pub(in crate::app) fn active_plugin_detail_index(&self) -> Option<usize> {
        self.settings.listed.plugin_page.or_else(|| {
            (self.settings.listed.plugin_tab == winc_layout::PluginTab::Installed)
                .then_some(self.settings.listed.selected_installed)
                .filter(|&i| i < self.settings.listed.plugins)
        })
    }

    pub(in crate::app) fn refresh_plugin_reset_links(&mut self) {
        self.settings
            .changed
            .retain(|setting| !matches!(setting, Setting::PluginValue(..)));
        let changed = self.changed_plugin_values();
        self.settings.changed.extend(changed);
    }

    /// 返回显示着的插件设置页和语言服务器页中取值与默认不同的插件设置。
    pub(in crate::app) fn changed_plugin_values(&self) -> Vec<Setting> {
        let listed = &self.settings.listed;
        let shown = self.active_plugin_detail_index().into_iter();
        let shown = shown.flat_map(|index| listed.plugin_value_rows(index));
        let page = SettingsPage::LanguageServices.sections(listed);
        shown
            .chain(page.into_iter().flat_map(|section| section.items))
            .filter(|&setting| self.plugin_value_changed(setting))
            .collect()
    }

    pub(in crate::app) fn plugin_page_items(&self, plugin: usize) -> Vec<Setting> {
        let mut items = vec![Setting::PluginBreadcrumb];
        for setting in SettingsPage::Plugins
            .sections(&self.settings.listed)
            .into_iter()
            .flat_map(|section| section.items)
        {
            match setting {
                Setting::PluginHeader(_) => {
                    if self.plugin_has_switch(plugin) {
                        items.push(setting);
                    }
                    items.push(Setting::PluginActions(plugin));
                }

                Setting::PluginValue(plugin, index, kind, _)
                    if self.plugin_value_editable(setting) =>
                {
                    items.push(setting);
                    if self.plugin_value_changed(setting) {
                        items.push(Setting::PluginReset(plugin, index, kind));
                    }
                }
                Setting::PluginResetAll(_)
                | Setting::PluginEditInputs(_)
                | Setting::PluginForgetInputs(_)
                | Setting::PluginRun(..)
                | Setting::PluginLog(_)
                | Setting::PluginOwnSettings(_)
                | Setting::PluginFilePage(..) => items.push(setting),
                Setting::PluginKey(..) if self.settings.listed.plugin_key_opens(setting) => {
                    items.push(setting);
                }
                Setting::PluginRequired(..) if self.plugin_required_url(setting).is_some() => {
                    items.push(setting);
                }
                Setting::PluginRememberedEmpty(_)
                | Setting::PluginRememberedValue(..)
                | Setting::PluginValue(..)
                    if setting == self.settings.selected =>
                {
                    items.push(setting);
                }
                _ => {}
            }
        }
        items
    }

    pub(in crate::app) fn plugin_settings_part_at(
        &self,
        layout: &SettingsLayout,
        x: f32,
        y: f32,
    ) -> Option<SettingsPart> {
        if let Some(split) = &layout.plugin_split {
            if split.tab_bar.contains(x, y) {
                for &(tab, rect) in &split.tabs {
                    if rect.contains(x, y) {
                        return Some(SettingsPart::PluginTab(tab));
                    }
                }
                for setting in [
                    Setting::CommunityRefresh,
                    Setting::PluginUpdateAll,
                    Setting::PluginCategory,
                ] {
                    if let Some(row) = layout.row(setting)
                        && row.control.contains(x, y)
                    {
                        if setting == Setting::CommunityRefresh && self.community_loading() {
                            return None;
                        }
                        if setting == Setting::PluginUpdateAll && self.plugin_update_all_running() {
                            return None;
                        }
                        return Some(SettingsPart::Action(setting));
                    }
                }
                return None;
            }
            if split.list.contains(x, y) {
                for row in &layout.rows {
                    if !row.row.contains(x, y) {
                        continue;
                    }
                    match row.setting {
                        Setting::CommunityPlugin(index) => {
                            return Some(SettingsPart::CommunitySelect(index));
                        }
                        Setting::Plugin(index) => {
                            if self.plugin_has_switch(index) && row.control.contains(x, y) {
                                return Some(SettingsPart::Switch(row.setting));
                            }
                            return Some(SettingsPart::PluginSelect(index));
                        }
                        _ => {}
                    }
                }
                return None;
            }
        }
        let row = layout.rows.iter().find(|row| row.row.contains(x, y))?;
        if let Setting::PluginHeader(index) = row.setting {
            if plugin_header_menu_rect(row).contains(x, y) {
                return Some(SettingsPart::PluginMenu(index));
            }
            if let Some(kind) = self.plugin_doc_at(row, index, x, y) {
                return Some(SettingsPart::PluginDoc(index, kind));
            }
        }
        if let Setting::Plugin(index) = row.setting {
            if plugin_row_menu_rect(row).contains(x, y) {
                return Some(SettingsPart::PluginMenu(index));
            }
            if self.plugin_update_at(row, index, x, y) {
                return Some(SettingsPart::PluginUpdate(index));
            }
        }
        if let Some(part) = self.plugin_required_link_at(row, x, y) {
            return Some(part);
        }
        if self.settings.listed.plugin_key_opens(row.setting) {
            return Some(SettingsPart::Action(row.setting));
        }
        if layout.searching && plugin_search_index(row.setting).is_some() {
            return Some(SettingsPart::PluginSearchHit(row.setting));
        }
        if let Setting::Plugin(index) = row.setting
            && !(self.plugin_has_switch(index) && row.control.contains(x, y))
        {
            return Some(SettingsPart::Action(row.setting));
        }
        None
    }

    /// 在「快捷键」页中查看插件设置页「快捷键」一组中的一行，插件未开启时不处理。
    pub(in crate::app) fn open_plugin_key(&mut self, setting: Setting) {
        if let Some(row) = self
            .settings
            .listed
            .plugin_key(setting)
            .and_then(|line| line.row)
        {
            self.show_plugin_key_row(row);
        }
    }

    pub(in crate::app) fn open_plugin_search_hit(&mut self, setting: Setting) -> bool {
        let Some(index) = plugin_search_index(setting) else {
            return false;
        };
        self.open_plugin_settings(index);
        if self.settings.listed.plugin_page == Some(index) {
            self.settings.selected = if matches!(setting, Setting::Plugin(_)) {
                Setting::PluginHeader(index)
            } else {
                setting
            };
            self.settings.keyboard = true;
            self.settings_scroll_into_view();
        }
        true
    }
}

fn plugin_search_index(setting: Setting) -> Option<usize> {
    match setting {
        Setting::Plugin(index)
        | Setting::PluginValue(index, .., SettingsPage::Plugins)
        | Setting::PluginRememberedEmpty(index)
        | Setting::PluginRememberedValue(index, _)
        | Setting::PluginEditInputs(index)
        | Setting::PluginForgetInputs(index) => Some(index),
        _ => None,
    }
}
