//! 插件行及插件设置的布局数据。

use super::*;

mod provides;
mod runs;
mod shown;
mod split;

pub(crate) use provides::{PROVIDES_GAP, ProvidesLine, ProvidesValue, provides_layout};
pub(crate) use runs::PluginRunsListed;
pub(crate) use shown::{PluginShownLine, shown_lines};
pub(crate) use split::{DETAIL_PAD_X, DETAIL_PAD_Y, PLUGIN_TAB_BAR_H, compute_plugin_split};
pub use split::{InstalledDetailTab, MarketDetailTab, PluginSplit, PluginTab};

/// 搜索结果中插件设置项的缩进。
pub(crate) const PLUGIN_SETTING_INDENT: f32 = 12.0;
/// 插件多选设置中一列勾选框的宽度。
const PLUGIN_CHECKS_W: f32 = 200.0;
/// 插件多选设置中每个勾选框所占的高度。
const PLUGIN_CHECK_H: f32 = 20.0;
/// 两行高的插件多选设置中第一个勾选框与行上沿的距离，使它与名称垂直居中对齐。
const PLUGIN_CHECKS_TOP: f32 = 8.0;

/// 社区插件列表中单行的展示数据。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CommunityPluginRow {
    /// 行标题：已安装时为插件名称，否则为仓库全名。
    pub(crate) title: String,
    /// 仓库全名（`owner/name`）。
    pub(crate) full_name: String,
    /// 经过清理和截断的简介。
    pub(crate) description: String,
    /// GitHub 星标数。
    pub(crate) stars: u64,
    /// 最近推送日期（`YYYY-MM-DD`），缺失时为空。
    pub(crate) pushed_at: String,
    /// 从该仓库根目录安装的插件在安装列表中的序号。
    pub(crate) installed: Option<usize>,
    /// 已安装的插件是否有可用更新。
    pub(crate) update: bool,
}

/// 社区插件列表当前展示状态。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) enum CommunityView {
    /// 尚未请求列表。
    #[default]
    NotLoaded,
    /// 正在请求列表。
    Loading,
    /// 已加载仓库列表，可能为空。
    Loaded(Vec<CommunityPluginRow>),
    /// 加载失败的原因。
    Error(String),
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PluginValueRow {
    pub(crate) kind: winc_config::plugin::SettingType,
    pub(crate) title: String,
    pub(crate) description: String,
    /// 多选设置的选项数，其他类型为 0。
    pub(crate) checks: usize,
}

/// 单个插件在当前项目中记住的运行时输入展示数据。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct PluginInputsListed {
    /// 该插件是否声明了至少一个运行时输入。
    pub(crate) has_inputs: bool,
    /// 该插件是否声明了至少一个可记住的运行时输入。
    pub(crate) has_rememberable: bool,
    /// 当前项目中与默认值不同而记住的各输入项（标题与格式化后的值）。
    pub(crate) remembered: Vec<(String, String)>,
    /// 当前项目是否已确认过该插件的输入。
    pub(crate) confirmed: bool,
}

/// 插件设置页「快捷键」一组中的一行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PluginKeyLine {
    /// 命令、片段或对话框的标题，不含插件名称。
    pub(crate) title: std::sync::Arc<str>,
    /// 生效的键的显示文字，没有键时为空。
    pub(crate) keys: Vec<String>,
    /// 是否为插件为内置命令或内联片段指定、不能修改的键。
    pub(crate) fixed: bool,
    /// 该行在「快捷键」页插件行列表中的序号，插件未开启时为 `None`。
    pub(crate) row: Option<usize>,
}

/// 插件设置页「快捷键」一组的展示数据。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct PluginKeysListed {
    /// 插件是否未开启：未开启时各行按清单列出，不能点击。
    pub(crate) off: bool,
    /// 该插件的各行。
    pub(crate) lines: Vec<PluginKeyLine>,
}

/// 插件设置页用于绘制标题和问题的展示数据。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct PluginPageRow {
    pub(crate) name: String,
    pub(crate) description: String,
    pub(crate) status: String,
    pub(crate) version: Option<String>,
    pub(crate) id: Option<String>,
    pub(crate) problems: Vec<String>,
    pub(crate) changed: bool,
    /// 插件的开关是否开启。
    pub(crate) on: bool,
    /// 从 Git 安装的插件是否有可用更新。
    pub(crate) update: bool,
    /// 插件目录中可以查看的说明文件和更新日志。
    pub(crate) docs: Vec<PluginDoc>,
}

pub(super) fn plugin_back_rect(
    header: Rect,
    close: Rect,
    measure: &mut dyn FnMut(&str, SettingsText) -> f32,
) -> Rect {
    let x = header.x + SETTINGS_PAD + measure(t!("settings-title"), SettingsText::Label) + 16.0;
    let w = 8.0 + measure(SettingsPage::Plugins.title(), SettingsText::Label);
    let h = SETTINGS_CONTROL_H.min(header.h);
    Rect::new(x, header.y + (header.h - h) / 2.0, w, h)
        .intersect(SettingsLayout::breadcrumb_clip(header, close))
}

impl SettingsLayout {
    /// 返回标题行中路径段可用的区域：关闭按钮在标题行右端时止于关闭按钮左边缘。
    pub(crate) fn breadcrumb_clip(mut header: Rect, close: Rect) -> Rect {
        if close.w > 0.0 && close.x >= header.x {
            header.w = close.x - header.x;
        }
        header
    }
}

impl Listed {
    pub(super) fn plugin_sections(&self) -> Vec<Section> {
        let Some(plugin) = self.plugin_page else {
            return self.plugin_list_sections();
        };

        let mut header = Section {
            title: None,
            items: vec![Setting::PluginHeader(plugin)],
        };
        if self
            .plugin_detail_text
            .get(plugin)
            .is_some_and(|text| !text.is_empty())
        {
            header.items.push(Setting::PluginDetails(plugin));
        }
        let details = self.plugin_details_page.get(plugin);
        let mut sections = vec![header];
        if let Some(row) = details.filter(|row| !row.problems.is_empty()) {
            sections.push(Section {
                title: Some(t!("settings-plugin-problems")),
                items: (0..row.problems.len())
                    .map(|index| Setting::PluginProblem(plugin, index))
                    .collect(),
            });
        }
        sections.extend(self.plugin_provides_section(plugin));
        sections.extend(self.plugin_required_section(plugin));
        sections.extend(self.plugin_runs_section(plugin));
        // 没有设置项的插件不显示「全局设置」一组。
        if self
            .plugin_values
            .get(plugin)
            .is_some_and(|values| !values.is_empty())
        {
            let mut globals = Vec::new();
            if details.is_some_and(|row| row.changed) {
                globals.push(Setting::PluginResetAll(plugin));
            }
            globals.push(Setting::PluginGlobalScope);
            globals.extend(self.plugin_value_rows(plugin));
            sections.push(Section {
                title: Some(t!("settings-plugin-global")),
                items: globals,
            });
        }
        if let Some(keys) = self
            .plugin_keys
            .get(plugin)
            .filter(|keys| !keys.lines.is_empty())
        {
            let mut items = vec![Setting::PluginKeysNote(keys.off)];
            items.extend((0..keys.lines.len()).map(|index| Setting::PluginKey(plugin, index)));
            sections.push(Section {
                title: Some(t!("settings-plugin-keys")),
                items,
            });
        }
        if self.plugin_has_inputs(plugin) {
            // 「编辑…」和「清除」放在组标题的右侧，与「全部恢复默认」相同。
            let (actions, values): (Vec<Setting>, Vec<Setting>) =
                (self.plugin_remembered_rows(plugin).into_iter())
                    .partition(|setting| setting.heading_action());
            let mut items = actions;
            items.push(Setting::PluginProject);
            items.extend(values);
            sections.push(Section {
                title: Some(t!("settings-plugin-remembered-project")),
                items,
            });
        }
        sections.extend(self.plugin_shown_section(plugin));
        sections
    }

    /// 返回「已安装」右侧详情某个子标签对应的设置分组。
    pub(super) fn plugin_tab_sections(
        &self,
        plugin: usize,
        tab: InstalledDetailTab,
    ) -> Vec<Section> {
        let details = self.plugin_details_page.get(plugin);
        let mut sections = Vec::new();
        match tab {
            InstalledDetailTab::Overview => {}
            InstalledDetailTab::Settings => {
                sections.extend(self.plugin_required_section(plugin));
                if self
                    .plugin_values
                    .get(plugin)
                    .is_some_and(|values| !values.is_empty())
                {
                    let mut globals = Vec::new();
                    if details.is_some_and(|row| row.changed) {
                        globals.push(Setting::PluginResetAll(plugin));
                    }
                    globals.push(Setting::PluginGlobalScope);
                    globals.extend(self.plugin_value_rows(plugin));
                    sections.push(Section {
                        title: Some(t!("settings-plugin-global")),
                        items: globals,
                    });
                }
                if self.plugin_has_inputs(plugin) {
                    let (actions, values): (Vec<Setting>, Vec<Setting>) =
                        (self.plugin_remembered_rows(plugin).into_iter())
                            .partition(|setting| setting.heading_action());
                    let mut items = actions;
                    items.push(Setting::PluginProject);
                    items.extend(values);
                    sections.push(Section {
                        title: Some(t!("settings-plugin-remembered-project")),
                        items,
                    });
                }
            }
            InstalledDetailTab::Keys => {
                if let Some(keys) = self
                    .plugin_keys
                    .get(plugin)
                    .filter(|keys| !keys.lines.is_empty())
                {
                    let mut items = vec![Setting::PluginKeysNote(keys.off)];
                    items.extend(
                        (0..keys.lines.len()).map(|index| Setting::PluginKey(plugin, index)),
                    );
                    sections.push(Section {
                        title: Some(t!("settings-plugin-keys")),
                        items,
                    });
                }
            }
            InstalledDetailTab::Runs => {
                sections.extend(self.plugin_runs_section(plugin));
            }
        }
        sections
    }

    fn plugin_list_sections(&self) -> Vec<Section> {
        let plain = |items| Section { title: None, items };
        let mut sections = vec![plain(vec![Setting::InstallPlugin])];
        match self.plugin_tab {
            PluginTab::Marketplace => {
                let mut community = Vec::new();
                if !matches!(self.community, CommunityView::NotLoaded) {
                    community.push(Setting::CommunityRefresh);
                }
                match &self.community {
                    CommunityView::NotLoaded => community.push(Setting::CommunityLoad),
                    CommunityView::Loading => community.push(Setting::CommunityStatus),
                    CommunityView::Error(_) => community.push(Setting::CommunityRetry),
                    CommunityView::Loaded(items) => {
                        let start = community.len();
                        if self.plugin_filter.is_empty() {
                            community.extend((0..items.len()).map(Setting::CommunityPlugin));
                        } else {
                            community.extend(
                                self.community_matches
                                    .iter()
                                    .copied()
                                    .map(Setting::CommunityPlugin),
                            );
                        }
                        if community.len() == start {
                            community.push(Setting::CommunityStatus);
                        }
                    }
                }
                sections.push(Section {
                    title: Some(t!("settings-plugin-community-title")),
                    items: community,
                });
            }
            PluginTab::Installed => {
                if self.plugin_update_count() > 0 {
                    sections.push(plain(vec![Setting::PluginUpdateAll]));
                }
                let mut installed: Vec<_> = if self.plugin_filter.is_empty() {
                    self.installed_order
                        .iter()
                        .copied()
                        .map(Setting::Plugin)
                        .collect()
                } else {
                    self.installed_matches
                        .iter()
                        .copied()
                        .map(Setting::Plugin)
                        .collect()
                };
                if installed.is_empty() {
                    installed.push(Setting::PluginsEmpty);
                    if self.plugin_filter.is_empty() {
                        installed.extend(
                            [PluginStarter::Official, PluginStarter::Community]
                                .map(Setting::PluginStarter),
                        );
                    }
                }
                sections.push(Section {
                    title: Some(t!("settings-plugin-installed")),
                    items: installed,
                });
            }
            PluginTab::Settings => {
                sections.push(Section {
                    title: Some(t!("settings-plugin-sources-title")),
                    items: vec![Setting::PluginCheckUpdates, Setting::GithubToken],
                });
            }
        }
        sections
    }

    pub(super) fn section_heading(&self, title: &'static str) -> Cow<'static, str> {
        if title != t!("settings-plugin-installed") {
            return Cow::Borrowed(title);
        }
        Cow::Owned(if self.plugin_filter.is_empty() {
            t!("settings-plugin-installed-count", count = self.plugins)
        } else {
            t!(
                "settings-plugin-installed-filtered",
                shown = self.installed_matches.len(),
                total = self.plugins
            )
        })
    }

    /// 按开关的当前状态重新排列已安装插件行。
    ///
    /// 只在打开插件页、搜索文字改变以及插件增减时调用。切换开关后不调用，以免行离开指针所在的位置。
    pub(crate) fn sort_installed(&mut self) {
        let mut order: Vec<usize> = (0..self.plugins).collect();
        order.sort_by_key(|&index| {
            !self
                .plugin_details_page
                .get(index)
                .is_some_and(|row| row.on)
        });
        self.installed_order = order;
    }

    pub(crate) fn refresh_plugin_filter(&mut self) {
        self.installed_matches.clear();
        self.community_matches.clear();
        let query = &self.plugin_filter;
        if query.is_empty() {
            return;
        }
        let matches = |text: &str| text.to_lowercase().contains(query);
        let pages = &self.plugin_details_page;
        self.installed_matches
            .extend(self.installed_order.iter().copied().filter(|&index| {
                pages.get(index).is_some_and(|plugin| {
                    matches(&plugin.name)
                        || matches(&plugin.description)
                        || plugin.id.as_deref().is_some_and(matches)
                })
            }));
        if let CommunityView::Loaded(items) = &self.community {
            self.community_matches
                .extend(items.iter().enumerate().filter_map(|(index, item)| {
                    let found = [&item.title, &item.full_name, &item.description];
                    found.into_iter().any(|text| matches(text)).then_some(index)
                }));
        }
    }

    /// 返回有可用更新的插件数。
    pub(crate) fn plugin_update_count(&self) -> usize {
        self.plugin_details_page
            .iter()
            .filter(|row| row.update)
            .count()
    }

    /// 返回插件设置页「快捷键」一组中的一行。
    pub(crate) fn plugin_key(&self, setting: Setting) -> Option<&PluginKeyLine> {
        let Setting::PluginKey(plugin, index) = setting else {
            return None;
        };
        self.plugin_keys.get(plugin)?.lines.get(index)
    }

    /// 插件设置页「快捷键」一组中的一行能否点击：插件已开启时点击后在「快捷键」页中查看该行。
    pub(crate) fn plugin_key_opens(&self, setting: Setting) -> bool {
        self.plugin_key(setting)
            .is_some_and(|line| line.row.is_some())
    }

    /// 返回插件设置页一组开头的说明文字，`setting` 不是说明行时为 `None`。
    pub(crate) fn plugin_note(&self, setting: Setting) -> Option<&str> {
        match setting {
            Setting::PluginGlobalScope | Setting::PluginKeysNote(_) => Some(setting.label()),
            Setting::PluginProject => {
                Some((self.plugin_project.as_deref()).unwrap_or_else(|| setting.label()))
            }
            Setting::PluginShownNote => self.plugin_shown_note.as_deref(),
            _ => None,
        }
    }

    pub(crate) fn plugin_value(&self, setting: Setting) -> Option<&PluginValueRow> {
        let Setting::PluginValue(plugin, index, _) = setting else {
            return None;
        };
        self.plugin_values.get(plugin)?.get(index)
    }

    pub(crate) fn plugin_has_inputs(&self, plugin: usize) -> bool {
        self.plugin_inputs
            .get(plugin)
            .is_some_and(|info| info.has_inputs)
    }

    pub(crate) fn plugin_remembered(&self, plugin: usize) -> Option<&PluginInputsListed> {
        self.plugin_inputs.get(plugin)
    }

    pub(crate) fn plugin_remembered_rows(&self, plugin: usize) -> Vec<Setting> {
        let Some(info) = self
            .plugin_inputs
            .get(plugin)
            .filter(|info| info.has_inputs)
        else {
            return Vec::new();
        };
        let mut rows = Vec::new();
        if info.remembered.is_empty() {
            rows.push(Setting::PluginRememberedEmpty(plugin));
        } else {
            for index in 0..info.remembered.len() {
                rows.push(Setting::PluginRememberedValue(plugin, index));
            }
        }
        if info.has_rememberable {
            rows.push(Setting::PluginEditInputs(plugin));
        }
        if info.confirmed {
            rows.push(Setting::PluginForgetInputs(plugin));
        }
        rows
    }

    pub(crate) fn plugin_value_rows(&self, plugin: usize) -> impl Iterator<Item = Setting> {
        self.plugin_values
            .get(plugin)
            .into_iter()
            .flatten()
            .enumerate()
            .map(move |(index, row)| Setting::PluginValue(plugin, index, row.kind))
    }

    pub(super) fn search_plugins(&self, whole: bool, named: impl Fn(&str) -> bool) -> Vec<Setting> {
        let mut rows = Vec::new();
        let group_matches = named(t!("settings-plugin-remembered-title"))
            || named(t!("settings-plugin-remembered-project"));
        for &plugin in &self.installed_order {
            let values: Vec<_> = self
                .plugin_value_rows(plugin)
                .filter(|&setting| {
                    self.plugin_value(setting)
                        .is_some_and(|row| whole || named(&row.title) || named(&row.description))
                })
                .collect();
            let inputs_match = self.plugin_has_inputs(plugin)
                && (whole
                    || group_matches
                    || self
                        .plugin_remembered(plugin)
                        .is_some_and(|info| info.remembered.iter().any(|(title, _)| named(title))));
            let plugin_matches = self.plugin_details_page.get(plugin).is_some_and(|row| {
                named(&row.name) || named(&row.description) || row.id.as_deref().is_some_and(&named)
            });
            if whole || plugin_matches || !values.is_empty() || inputs_match {
                rows.push(Setting::Plugin(plugin));
                rows.extend(values);
                if inputs_match {
                    rows.extend(self.plugin_remembered_rows(plugin));
                }
            }
        }
        for setting in [Setting::PluginCheckUpdates, Setting::GithubToken] {
            let described = setting.description().is_some_and(|text| named(&text));
            if whole || named(setting.label()) || described {
                rows.push(setting);
            }
        }
        rows
    }

    pub(super) fn plugin_row_height(
        &self,
        setting: Setting,
        (row, editing, described): (Rect, bool, bool),
        searching: bool,
        measure: &mut dyn FnMut(&str, SettingsText) -> f32,
    ) -> Option<f32> {
        let base = Rect {
            h: SETTINGS_ROW_TALL,
            ..row
        };
        let control = control_rect(setting, base, editing);
        match setting {
            Setting::FormatOnSave => {
                let text = self.format_on_save_note.as_deref().filter(|_| described)?;
                let room = description_room(row, control);
                let mut measure = |line: &str| measure(line, SettingsText::Description);
                let lines = description_lines(setting, text, room, &mut measure).len();
                Some(SETTINGS_ROW_TALL + lines.saturating_sub(1) as f32 * SETTINGS_DESC_LINE)
            }
            Setting::Plugin(index) => {
                let text = self.plugin_details.get(index).map_or("", String::as_str);
                // 有可用更新时说明止于「更新」按钮左侧，与绘制时相同。
                let update = self
                    .plugin_details_page
                    .get(index)
                    .is_some_and(|page| page.update);
                let room = match update {
                    true => {
                        let text_w = measure(t!("settings-plugin-update"), SettingsText::Label);
                        plugin_update_button(control, control.x - 8.0, text_w)
                    }
                    false => control,
                };
                let room = description_room(row, room);
                let lines = crate::layout::wrap_text(text, room, |line| {
                    measure(line, SettingsText::Description)
                });
                Some(SETTINGS_ROW_TALL + lines.len().saturating_sub(1) as f32 * SETTINGS_DESC_LINE)
            }
            Setting::PluginStarter(starter) => {
                let room = description_room(row, control);
                let lines = crate::layout::wrap_text(starter.description(), room, |line| {
                    measure(line, SettingsText::Description)
                });
                Some(SETTINGS_ROW_TALL + lines.len().saturating_sub(1) as f32 * SETTINGS_DESC_LINE)
            }
            Setting::CommunityRetry => {
                let text = match &self.community {
                    CommunityView::Error(message) => message.as_str(),
                    _ => "",
                };
                let room = description_room(row, control);
                let lines = crate::layout::wrap_text(text, room, |line| {
                    measure(line, SettingsText::Description)
                });
                Some(SETTINGS_ROW_TALL + lines.len().saturating_sub(1) as f32 * SETTINGS_DESC_LINE)
            }
            Setting::CommunityPlugin(index) => {
                let CommunityView::Loaded(items) = &self.community else {
                    return None;
                };
                let item = items.get(index)?;
                let room = description_room(row, plugin_menu_rect(control));
                let desc_lines = if item.description.is_empty() {
                    0
                } else {
                    crate::layout::wrap_text(&item.description, room, |line| {
                        measure(line, SettingsText::Description)
                    })
                    .len()
                };
                let sub_lines = desc_lines + 1;
                Some(SETTINGS_ROW_TALL + sub_lines.saturating_sub(1) as f32 * SETTINGS_DESC_LINE)
            }
            Setting::PluginHeader(_) => Some(SETTINGS_ROW_TALL + 8.0),
            Setting::PluginProvides(plugin) => self.plugin_provides_height(plugin, row, measure),
            Setting::PluginRun(..) | Setting::PluginLog(_) => Some(SETTINGS_ROW_TALL),
            Setting::PluginShown(_, index) => self.plugin_shown_height(index, row, measure),
            Setting::PluginDetails(plugin) => {
                let text = self.plugin_detail_text.get(plugin)?;
                Some(
                    plugin_detail_lines(row, text, |line| measure(line, SettingsText::Description))
                        .len() as f32
                        * SETTINGS_DESC_LINE
                        + 16.0,
                )
            }
            Setting::PluginGlobalScope
            | Setting::PluginProject
            | Setting::PluginKeysNote(_)
            | Setting::PluginShownNote => {
                let text = self.plugin_note(setting)?;
                Some(
                    plugin_detail_lines(row, text, |line| measure(line, SettingsText::Description))
                        .len() as f32
                        * SETTINGS_DESC_LINE
                        + 16.0,
                )
            }
            Setting::PluginProblem(plugin, index) => {
                let text = self.plugin_details_page.get(plugin)?.problems.get(index)?;
                Some(
                    plugin_detail_lines(row, text, |line| measure(line, SettingsText::Description))
                        .len() as f32
                        * SETTINGS_DESC_LINE
                        + 16.0,
                )
            }
            Setting::PluginRequired(..) => self.plugin_required_height(setting, row, measure),
            Setting::PluginValue(..) => {
                let value = self.plugin_value(setting)?;
                let checks = match value.checks {
                    0 => 0.0,
                    count => count as f32 * PLUGIN_CHECK_H + PLUGIN_CHECKS_TOP * 2.0,
                };
                let text = &value.description;
                if text.is_empty() {
                    return Some(SETTINGS_ROW.max(checks));
                }
                let indent = if searching {
                    PLUGIN_SETTING_INDENT
                } else {
                    0.0
                };
                let room = (description_room(row, control) - indent).max(0.0);
                let lines = crate::layout::wrap_text(text, room, |line| {
                    measure(line, SettingsText::Description)
                });
                let text_h =
                    SETTINGS_ROW_TALL + lines.len().saturating_sub(1) as f32 * SETTINGS_DESC_LINE;
                Some(text_h.max(checks))
            }
            Setting::PluginRememberedEmpty(_) | Setting::PluginRememberedValue(..) => {
                Some(SETTINGS_ROW)
            }
            _ => None,
        }
    }
}

/// 返回插件多选设置一行 `row` 中那列勾选框的位置：靠右，单行高的行中垂直居中，两行高的行中
/// 第一个勾选框与名称对齐。
pub(super) fn checks_rect(row: Rect) -> Rect {
    let w = PLUGIN_CHECKS_W.min((row.w - SETTINGS_INSET * 2.0 - 80.0).max(0.0));
    let top = if row.h >= SETTINGS_ROW_TALL {
        PLUGIN_CHECKS_TOP
    } else {
        (row.h - PLUGIN_CHECK_H) / 2.0
    };
    let h = (row.h - top * 2.0).max(0.0);
    Rect::new(row.right() - SETTINGS_INSET - w, row.y + top, w, h)
}

/// 返回插件多选设置中第 `index` 个勾选框所在的行，`control` 为那列勾选框的位置。
pub(crate) fn plugin_check_rect(control: Rect, index: usize) -> Rect {
    let y = control.y + index as f32 * PLUGIN_CHECK_H;
    Rect::new(control.x, y, control.w, PLUGIN_CHECK_H)
}

/// 返回插件多选设置中纵坐标 `y` 处勾选框的下标，`control` 为那列勾选框的位置。
pub(super) fn plugin_check_at(control: Rect, y: f32) -> usize {
    ((y - control.y) / PLUGIN_CHECK_H).floor().max(0.0) as usize
}

/// 按插件详情和问题行可用的宽度折行。
pub(crate) fn plugin_detail_lines(
    row: Rect,
    text: &str,
    measure: impl FnMut(&str) -> f32,
) -> Vec<&str> {
    let room = (row.w - SETTINGS_INSET * 2.0).max(0.0);
    crate::layout::wrap_text(text, room, measure)
}

impl Setting {
    /// 是否为放在组标题右侧的文字按钮。
    pub(crate) fn heading_action(self) -> bool {
        matches!(
            self,
            Setting::PluginResetAll(_)
                | Setting::PluginEditInputs(_)
                | Setting::PluginForgetInputs(_)
        )
    }
}

/// 取出组开头放在组标题右侧的按钮，返回它们的行，并把标题行 `line` 缩短到按钮左侧。按钮从左到
/// 右按原来的顺序排列。
pub(super) fn take_heading_action(
    items: &mut std::iter::Peekable<std::vec::IntoIter<Setting>>,
    line: &mut Rect,
    listed: &Listed,
    measure: &mut dyn FnMut(&str, SettingsText) -> f32,
) -> Vec<SettingRow> {
    let mut taken = Vec::new();
    while let Some(setting) =
        items.next_if(|setting| setting.heading_action() || *setting == Setting::CommunityRefresh)
    {
        taken.push(setting);
    }
    let room = line.w / 2.0;
    let mut rows: Vec<SettingRow> = (taken.into_iter().rev())
        .map(|setting| {
            let w = if setting == Setting::CommunityRefresh {
                SETTINGS_TITLE.min(line.w)
            } else {
                // 标题行的文字靠右，按钮只取文字所需的宽度，并排的几个按钮之间不留空。
                let action = ActionButton::new(setting, listed);
                let text_w = measure(action.label, SettingsText::Label).ceil();
                (action.text_inset() + text_w + SETTINGS_INSET).min(room)
            };
            let row = Rect::new(line.right() - w, line.y, w, line.h);
            line.w -= w;
            SettingRow {
                setting,
                row,
                control: row,
            }
        })
        .collect();
    rows.reverse();
    rows
}

/// 返回插件列表在标题行中的工具行：搜索框在左，「添加插件」在右，右端在关闭按钮左边，左端
/// 不越过标题文字。`row` 为两者合起来的区域，`control` 为按钮。
pub(super) fn plugin_tools_row(
    header: Rect,
    right: f32,
    measure: &mut dyn FnMut(&str, SettingsText) -> f32,
) -> SettingRow {
    let title = measure(t!("settings-title"), SettingsText::Label)
        + measure(SettingsPage::Plugins.title(), SettingsText::Label);
    let left = header.x + SETTINGS_PAD + title + 20.0 + 16.0;
    let y = header.y + (header.h - SETTINGS_CONTROL_H) / 2.0;
    let button_w = SETTINGS_BUTTON_W.min((right - left).max(0.0));
    let control = Rect::new(right - button_w, y, button_w, SETTINGS_CONTROL_H);
    let search_w = KEYS_SEARCH_W.min((control.x - 8.0 - left).max(0.0));
    let x = control.x - 8.0 - search_w;
    SettingRow {
        setting: Setting::InstallPlugin,
        row: Rect::new(x, y, right - x, SETTINGS_CONTROL_H),
        control,
    }
}

/// 返回插件搜索框在标题行工具行中的位置。
pub(crate) fn plugin_search_rect(row: &SettingRow) -> Rect {
    let w = (row.control.x - 8.0 - row.row.x).max(0.0);
    Rect::new(row.row.x, row.row.y, w, row.row.h)
}

/// 返回已安装插件行末尾操作菜单「⋯」的位置，位于开关之后。
pub(crate) fn plugin_row_menu_rect(row: &SettingRow) -> Rect {
    Rect::new(
        row.row.right() - SETTINGS_INSET - SETTINGS_CONTROL_H,
        row.control.y + (row.control.h - SETTINGS_CONTROL_H) / 2.0,
        SETTINGS_CONTROL_H,
        SETTINGS_CONTROL_H,
    )
}

/// 返回插件设置页标题行中操作菜单的位置，与已安装插件行相同，位于开关之后。
pub(crate) fn plugin_header_menu_rect(row: &SettingRow) -> Rect {
    plugin_row_menu_rect(row)
}
