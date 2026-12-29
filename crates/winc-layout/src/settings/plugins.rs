//! 插件行及插件设置的布局数据。

use winc_config::plugin::Category;

use super::*;

mod file_pages;
mod provides;
mod runs;
mod shown;
mod split;

pub use file_pages::PluginFilePageLine;
pub use provides::{PROVIDES_GAP, ProvidesLine, ProvidesValue, provides_layout};
pub use runs::PluginRunsListed;
pub use shown::{PluginShownLine, shown_lines};
pub use split::{
    DETAIL_PAD_X, DETAIL_PAD_Y, PLUGIN_TAB_BAR_H, compute_plugin_split, plugin_category_label,
};
pub use split::{InstalledDetailTab, MarketDetailTab, PluginSplit, PluginTab};

/// 搜索结果中插件设置项的缩进。
pub const PLUGIN_SETTING_INDENT: f32 = 12.0;
/// 插件多选设置中一列勾选框的宽度。
const PLUGIN_CHECKS_W: f32 = 200.0;
/// 插件多选设置中每个勾选框所占的高度。
const PLUGIN_CHECK_H: f32 = 20.0;
/// 两行高的插件多选设置中第一个勾选框与行上沿的距离，使它与名称垂直居中对齐。
const PLUGIN_CHECKS_TOP: f32 = 8.0;

/// 插件列表中单行的展示数据。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommunityPluginRow {
    /// 社区插件唯一标识。
    pub id: String,
    /// 按当前语言显示的插件名称。
    pub title: String,
    /// 仓库全名（`owner/name`）。
    pub full_name: String,
    /// 经过清理和截断的简介。
    pub description: String,
    /// 插件版本号。
    pub version: String,
    /// 是否为官方收录插件。
    pub official: bool,
    /// 作者声明的分类。
    pub categories: Vec<Category>,
    /// 收录版本的提交日期（`YYYY-MM-DD`），缺失时为空。
    pub pushed_at: String,
    /// 右侧操作按钮对应的动作。
    pub action: CommunityAction,
}

/// 列表状态、按钮与点击行为使用同一个来源判断。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommunityAction {
    /// 未安装：点击安装。
    Install,
    /// 正在内联下载：再次点击取消。
    Downloading,
    /// 存在同名/替换来源：点击替换安装。
    Replace,
    /// 已安装：点击打开对应已安装插件序号。
    Open(usize),
    /// 有更新：点击更新对应已安装插件序号。
    Update(usize),
}

impl CommunityAction {
    /// 返回按钮展示文字。
    pub fn label(self) -> &'static str {
        match self {
            Self::Install => t!("settings-plugin-community-install"),
            Self::Downloading => t!("settings-plugin-registry-downloading"),
            Self::Replace => t!("cmd-replace"),
            Self::Open(_) => t!("common-open"),
            Self::Update(_) => t!("settings-plugin-update"),
        }
    }

    /// 该动作是否会发起安装。
    pub fn can_install(self) -> bool {
        matches!(self, Self::Install | Self::Replace)
    }
}

/// 插件列表当前展示状态。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum CommunityView {
    /// 尚未请求列表。
    #[default]
    NotLoaded,
    /// 正在请求列表。
    Loading,
    /// 已加载插件列表，可能为空。
    Loaded(Vec<CommunityPluginRow>),
    /// 加载失败的原因。
    Error(String),
}

/// 插件单个配置项的展示数据。
#[derive(Debug, Clone, PartialEq)]
pub struct PluginValueRow {
    /// 配置项类型。
    pub kind: winc_config::plugin::SettingType,
    /// 显示标题。
    pub title: String,
    /// 详细说明。
    pub description: String,
    /// 多选设置的选项数，其他类型为 0。
    pub checks: usize,
    /// 是否同时列在语言服务器页中。
    pub lsp: bool,
    /// 当前设置值是否满足显示条件。
    pub visible: bool,
}

/// 单个插件在当前项目中记住的运行时输入展示数据。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PluginInputsListed {
    /// 该插件是否声明了至少一个运行时输入。
    pub has_inputs: bool,
    /// 该插件是否声明了至少一个可记住的运行时输入。
    pub has_rememberable: bool,
    /// 当前项目中与默认值不同而记住的各输入项（标题与格式化后的值）。
    pub remembered: Vec<(String, String)>,
    /// 当前项目是否已确认过该插件的输入。
    pub confirmed: bool,
}

/// 插件设置页「快捷键」一组中的一行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginKeyLine {
    /// 命令、片段或对话框的标题，不含插件名称。
    pub title: std::sync::Arc<str>,
    /// 生效的键的显示文字，没有键时为空。
    pub keys: Vec<String>,
    /// 是否为插件为内置命令或内联片段指定、不能修改的键。
    pub fixed: bool,
    /// 该行在「快捷键」页插件行列表中的序号，插件未开启时为 `None`。
    pub row: Option<usize>,
}

/// 插件设置页「快捷键」一组的展示数据。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PluginKeysListed {
    /// 插件是否未开启：未开启时各行按清单列出，不能点击。
    pub off: bool,
    /// 该插件的各行。
    pub lines: Vec<PluginKeyLine>,
}

/// 插件设置页用于绘制标题和问题的展示数据。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PluginPageRow {
    /// 插件名称。
    pub name: String,
    /// 插件简介。
    pub description: String,
    /// 当前状态文案。
    pub status: String,
    /// 插件版本号。
    pub version: Option<String>,
    /// 插件唯一标识。
    pub id: Option<String>,
    /// 作者声明的分类。
    pub categories: Vec<Category>,
    /// 插件配置或加载问题列表。
    pub problems: Vec<String>,
    /// 开关或配置较上次保存是否已变动。
    pub changed: bool,
    /// 当前项目是否使用单独的设置。
    pub own: bool,
    /// 插件的开关是否开启。
    pub on: bool,
    /// 从 Git 安装的插件是否有可用更新。
    pub update: bool,
    /// 插件目录中可以查看的说明文件和更新日志。
    pub docs: Vec<PluginDoc>,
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
    pub fn breadcrumb_clip(mut header: Rect, close: Rect) -> Rect {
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
        sections.extend(self.plugin_global_section(plugin));
        sections.extend(self.plugin_keys_section(plugin));
        sections.extend(self.plugin_inputs_section(plugin));
        sections.extend(self.plugin_file_pages_section(plugin));
        sections.extend(self.plugin_shown_section(plugin));
        sections
    }

    fn plugin_global_section(&self, plugin: usize) -> Option<Section> {
        let visible = self
            .plugin_values
            .get(plugin)?
            .iter()
            .any(|row| row.visible);
        if !visible
            && !self
                .plugin_details_page
                .get(plugin)
                .is_some_and(|row| row.changed)
        {
            return None;
        }
        let mut items = Vec::new();
        if self
            .plugin_details_page
            .get(plugin)
            .is_some_and(|row| row.changed)
        {
            items.push(Setting::PluginResetAll(plugin));
        }
        let own = (self.plugin_details_page.get(plugin)).is_some_and(|row| row.own);
        if self.plugin_project.is_some() {
            items.push(Setting::PluginOwnSettings(plugin));
        }
        if !own {
            items.push(Setting::PluginGlobalScope);
        }
        items.extend(self.plugin_value_rows(plugin));
        Some(Section {
            title: Some(match own {
                true => t!("settings-plugin-own-title"),
                false => t!("settings-plugin-global"),
            }),
            items,
        })
    }

    fn plugin_keys_section(&self, plugin: usize) -> Option<Section> {
        let keys = self
            .plugin_keys
            .get(plugin)
            .filter(|keys| !keys.lines.is_empty())?;
        let mut items = vec![Setting::PluginKeysNote(keys.off)];
        items.extend((0..keys.lines.len()).map(|index| Setting::PluginKey(plugin, index)));
        Some(Section {
            title: Some(t!("settings-plugin-keys")),
            items,
        })
    }

    fn plugin_inputs_section(&self, plugin: usize) -> Option<Section> {
        if !self.plugin_has_inputs(plugin) {
            return None;
        }
        // 「编辑…」和「清除」放在组标题右侧。
        let (mut items, values): (Vec<_>, Vec<_>) = self
            .plugin_remembered_rows(plugin)
            .into_iter()
            .partition(|setting| setting.heading_action());
        items.push(Setting::PluginProject);
        items.extend(values);
        Some(Section {
            title: Some(t!("settings-plugin-remembered-project")),
            items,
        })
    }

    /// 返回「已安装」右侧详情某个子标签对应的设置分组。
    fn plugin_tab_sections(&self, plugin: usize, tab: InstalledDetailTab) -> Vec<Section> {
        let mut sections = Vec::new();
        match tab {
            InstalledDetailTab::Overview => {}
            InstalledDetailTab::Settings => {
                sections.extend(self.plugin_required_section(plugin));
                sections.extend(self.plugin_global_section(plugin));
                sections.extend(self.plugin_inputs_section(plugin));
            }
            InstalledDetailTab::Keys => sections.extend(self.plugin_keys_section(plugin)),
            InstalledDetailTab::Runs => sections.extend(self.plugin_runs_section(plugin)),
        }
        sections
    }

    fn plugin_list_sections(&self) -> Vec<Section> {
        let plain = |items| Section { title: None, items };
        let mut sections = vec![plain(vec![Setting::InstallPlugin])];
        if self.has_plugin_categories() {
            sections.push(plain(vec![Setting::PluginCategory]));
        }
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
                        if !self.plugins_filtered() {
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
                let mut installed: Vec<_> = if !self.plugins_filtered() {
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
                    if !self.plugins_filtered() {
                        installed.push(Setting::PluginStarter);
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
        Cow::Owned(if !self.plugins_filtered() {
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
    pub fn sort_installed(&mut self) {
        let mut order: Vec<usize> = (0..self.plugins).collect();
        order.sort_by_key(|&index| {
            !self
                .plugin_details_page
                .get(index)
                .is_some_and(|row| row.on)
        });
        self.installed_order = order;
    }

    /// 插件列表是否按搜索词或分类筛选。
    pub fn plugins_filtered(&self) -> bool {
        !self.plugin_filter.is_empty() || self.plugin_category.is_some()
    }

    /// [`Self::plugin_categories`] 是否不为空，不分配内存。
    pub fn has_plugin_categories(&self) -> bool {
        let listed = match (self.plugin_tab, &self.community) {
            (PluginTab::Marketplace, CommunityView::Loaded(items)) => {
                items.iter().any(|item| !item.categories.is_empty())
            }
            (PluginTab::Installed, _) => {
                (self.plugin_details_page.iter()).any(|page| !page.categories.is_empty())
            }
            _ => return false,
        };
        listed || self.plugin_category.is_some()
    }

    /// 返回当前标签的列表中出现的分类和正在筛选的分类，按界面显示的顺序排列。
    pub fn plugin_categories(&self) -> Vec<Category> {
        let mut found: Vec<Category> = match (self.plugin_tab, &self.community) {
            (PluginTab::Marketplace, CommunityView::Loaded(items)) => items
                .iter()
                .flat_map(|item| &item.categories)
                .copied()
                .collect(),
            (PluginTab::Installed, _) => (self.plugin_details_page.iter())
                .flat_map(|page| &page.categories)
                .copied()
                .collect(),
            _ => return Vec::new(),
        };
        found.extend(self.plugin_category);
        found.sort_unstable();
        found.dedup();
        found
    }

    /// 按当前搜索词和分类重新筛选已安装与市场插件列表。
    pub fn refresh_plugin_filter(&mut self) {
        self.installed_matches.clear();
        self.community_matches.clear();
        if !self.plugins_filtered() {
            return;
        }
        let query = &self.plugin_filter;
        let matches = |text: &str| text.to_lowercase().contains(query);
        let chosen = |categories: &[Category]| {
            self.plugin_category
                .is_none_or(|category| categories.contains(&category))
        };
        let in_category = |categories: &[Category]| {
            (categories.iter()).any(|category| matches(category.key()) || matches(category.label()))
        };
        let pages = &self.plugin_details_page;
        self.installed_matches
            .extend(self.installed_order.iter().copied().filter(|&index| {
                pages.get(index).is_some_and(|plugin| {
                    chosen(&plugin.categories)
                        && (matches(&plugin.name)
                            || matches(&plugin.description)
                            || plugin.id.as_deref().is_some_and(matches)
                            || in_category(&plugin.categories))
                })
            }));
        if let CommunityView::Loaded(items) = &self.community {
            self.community_matches
                .extend(items.iter().enumerate().filter_map(|(index, item)| {
                    let found = [&item.id, &item.title, &item.full_name, &item.description];
                    let found = chosen(&item.categories)
                        && (found.into_iter().any(|text| matches(text))
                            || in_category(&item.categories));
                    found.then_some(index)
                }));
        }
    }

    /// 返回有可用更新的插件数。
    pub fn plugin_update_count(&self) -> usize {
        self.plugin_details_page
            .iter()
            .filter(|row| row.update)
            .count()
    }

    /// 返回插件设置页「快捷键」一组中的一行。
    pub fn plugin_key(&self, setting: Setting) -> Option<&PluginKeyLine> {
        let Setting::PluginKey(plugin, index) = setting else {
            return None;
        };
        self.plugin_keys.get(plugin)?.lines.get(index)
    }

    /// 插件设置页「快捷键」一组中的一行能否点击：插件已开启时点击后在「快捷键」页中查看该行。
    pub fn plugin_key_opens(&self, setting: Setting) -> bool {
        self.plugin_key(setting)
            .is_some_and(|line| line.row.is_some())
    }

    /// 返回插件设置页一组开头的说明文字，`setting` 不是说明行时为 `None`。
    pub fn plugin_note(&self, setting: Setting) -> Option<&str> {
        match setting {
            Setting::PluginGlobalScope | Setting::PluginKeysNote(_) => Some(setting.label()),
            Setting::PluginProject => {
                Some((self.plugin_project.as_deref()).unwrap_or_else(|| setting.label()))
            }
            Setting::PluginShownNote => self.plugin_shown_note.as_deref(),
            _ => None,
        }
    }

    /// 返回插件配置项对应的展示行。
    pub fn plugin_value(&self, setting: Setting) -> Option<&PluginValueRow> {
        let Setting::PluginValue(plugin, index, ..) = setting else {
            return None;
        };
        self.plugin_values.get(plugin)?.get(index)
    }

    /// 插件是否声明了运行时输入。
    pub fn plugin_has_inputs(&self, plugin: usize) -> bool {
        self.plugin_inputs
            .get(plugin)
            .is_some_and(|info| info.has_inputs)
    }

    /// 返回插件在当前项目中记住的运行时输入信息。
    pub fn plugin_remembered(&self, plugin: usize) -> Option<&PluginInputsListed> {
        self.plugin_inputs.get(plugin)
    }

    /// 返回插件详情页「已记住的输入」一组的全部设置项行。
    pub fn plugin_remembered_rows(&self, plugin: usize) -> Vec<Setting> {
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

    /// 返回语言服务器页中各插件的设置，每个插件一组，标题为插件名称。
    pub(super) fn plugin_lsp_sections(&self) -> impl Iterator<Item = Section> {
        let names = self.plugin_details_page.iter().map(|page| &page.name);
        (self.plugin_values.iter().zip(names).enumerate()).filter_map(|(plugin, (rows, name))| {
            let items: Vec<_> = (rows.iter().enumerate())
                .filter(|(_, row)| row.lsp && row.visible)
                .map(|(index, row)| {
                    Setting::PluginValue(plugin, index, row.kind, SettingsPage::LanguageServices)
                })
                .collect();
            (!items.is_empty()).then(|| Section {
                title: Some(kept(name)),
                items,
            })
        })
    }

    /// 迭代插件声明的全部配置项行。
    pub fn plugin_value_rows(&self, plugin: usize) -> impl Iterator<Item = Setting> {
        self.plugin_values
            .get(plugin)
            .into_iter()
            .flatten()
            .enumerate()
            .filter(|(_, row)| row.visible)
            .map(move |(index, row)| {
                Setting::PluginValue(plugin, index, row.kind, SettingsPage::Plugins)
            })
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
                let lines =
                    crate::wrap_text(text, room, |line| measure(line, SettingsText::Description));
                Some(SETTINGS_ROW_TALL + lines.len().saturating_sub(1) as f32 * SETTINGS_DESC_LINE)
            }
            Setting::PluginHeader(_) => Some(SETTINGS_ROW_TALL + 8.0),
            Setting::PluginProvides(plugin) => self.plugin_provides_height(plugin, row, measure),
            Setting::PluginRun(..) | Setting::PluginLog(_) | Setting::PluginFilePage(..) => {
                Some(SETTINGS_ROW_TALL)
            }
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
            Setting::PluginValue(.., page) => {
                let value = self.plugin_value(setting)?;
                let checks = match value.checks {
                    0 => 0.0,
                    count => count as f32 * PLUGIN_CHECK_H + PLUGIN_CHECKS_TOP * 2.0,
                };
                let text = &value.description;
                if text.is_empty() {
                    return Some(SETTINGS_ROW.max(checks));
                }
                let indent = if searching && page == SettingsPage::Plugins {
                    PLUGIN_SETTING_INDENT
                } else {
                    0.0
                };
                let room = (description_room(row, control) - indent).max(0.0);
                let lines =
                    crate::wrap_text(text, room, |line| measure(line, SettingsText::Description));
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
pub fn plugin_check_rect(control: Rect, index: usize) -> Rect {
    let y = control.y + index as f32 * PLUGIN_CHECK_H;
    Rect::new(control.x, y, control.w, PLUGIN_CHECK_H)
}

/// 返回插件多选设置中纵坐标 `y` 处勾选框的下标，`control` 为那列勾选框的位置。
pub(super) fn plugin_check_at(control: Rect, y: f32) -> usize {
    ((y - control.y) / PLUGIN_CHECK_H).floor().max(0.0) as usize
}

/// 按插件详情和问题行可用的宽度折行。
pub fn plugin_detail_lines(row: Rect, text: &str, measure: impl FnMut(&str) -> f32) -> Vec<&str> {
    let room = (row.w - SETTINGS_INSET * 2.0).max(0.0);
    crate::wrap_text(text, room, measure)
}

impl Setting {
    /// 是否为放在组标题右侧的文字按钮。
    pub fn heading_action(self) -> bool {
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
pub fn plugin_search_rect(row: &SettingRow) -> Rect {
    let w = (row.control.x - 8.0 - row.row.x).max(0.0);
    Rect::new(row.row.x, row.row.y, w, row.row.h)
}

/// 返回已安装插件行末尾操作菜单「⋯」的位置，位于开关之后。
pub fn plugin_row_menu_rect(row: &SettingRow) -> Rect {
    Rect::new(
        row.row.right() - SETTINGS_INSET - SETTINGS_CONTROL_H,
        row.control.y + (row.control.h - SETTINGS_CONTROL_H) / 2.0,
        SETTINGS_CONTROL_H,
        SETTINGS_CONTROL_H,
    )
}

/// 返回插件设置页标题行中操作菜单的位置，与已安装插件行相同，位于开关之后。
pub fn plugin_header_menu_rect(row: &SettingRow) -> Rect {
    plugin_row_menu_rect(row)
}
