//! 插件市场 / 已安装页的「顶部分段标签 + 左列表 + 右详情」分栏布局。

use winc_config::plugin::Category;
use winc_i18n::t;

use super::super::*;

/// 顶部原生分段标签栏区域高度。
pub const PLUGIN_TAB_BAR_H: f32 = 44.0;
/// 左侧列表内边距与行间距（左边与顶部标题、`segment_track` 统一对齐 `SETTINGS_PAD`）。
const LIST_PAD_L: f32 = SETTINGS_PAD;
const LIST_PAD_R: f32 = 10.0;
const LIST_PAD_Y: f32 = 10.0;
const LIST_GAP: f32 = 4.0;
/// 社区列表项高度。
const COMMUNITY_ITEM_H: f32 = 64.0;
/// 已安装列表项高度。
const INSTALLED_ITEM_H: f32 = 56.0;
/// 右侧详情区内边距。
pub const DETAIL_PAD_X: f32 = 20.0;
/// 插件详情区上下的内边距（逻辑像素）。
pub const DETAIL_PAD_Y: f32 = 18.0;
/// 标题、元信息和间距之后的子标签起点。
const DETAIL_TOOLBAR_TOP: f32 = DETAIL_PAD_Y + 24.0 + 4.0 + 18.0 + 10.0;
/// 子标签底槽内边距。
const DETAIL_SUBTAB_INSET: f32 = 2.0;

/// 市场右侧详情区的内联子标签。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MarketDetailTab {
    /// 当前插件的多语言说明。
    #[default]
    Readme,
    /// 所在仓库的说明。
    Contents,
}

/// 「已安装」右侧详情区的内联子标签。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum InstalledDetailTab {
    /// 简介、问题诊断、依赖程序、提供内容与本地文档。
    #[default]
    Overview,
    /// 全局设置与当前项目记住的运行时输入。
    Settings,
    /// 插件提供的快捷键绑定。
    Keys,
    /// 后台命令运行与输出记录。
    Runs,
}

impl InstalledDetailTab {
    /// 返回子标签上的文字。
    pub fn label(self) -> &'static str {
        match self {
            InstalledDetailTab::Overview => t!("settings-plugin-detail-overview"),
            InstalledDetailTab::Settings => t!("settings-plugin-tab-settings"),
            InstalledDetailTab::Keys => t!("settings-plugin-keys"),
            InstalledDetailTab::Runs => t!("settings-plugin-detail-runs"),
        }
    }
}

/// 插件页顶部的三个视图标签。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PluginTab {
    /// 社区插件市场（左列表 + 右详情）。
    #[default]
    Marketplace,
    /// 已安装插件（左列表 + 右概览，可一键进入完整插件设置页）。
    Installed,
    /// 来源与更新设置（自动检查更新、GitHub 令牌）。
    Settings,
}

/// 插件页顶部标签按显示顺序排列。
pub const PLUGIN_TABS: [PluginTab; 3] = [
    PluginTab::Marketplace,
    PluginTab::Installed,
    PluginTab::Settings,
];

/// 插件页分栏视图的几何与可点击操作集合。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PluginSplit {
    /// 当前显示的标签。
    pub tab: PluginTab,
    /// 顶部分段标签栏区域。
    pub tab_bar: Rect,
    /// 顶部分段控件（`segment_track`）的底槽矩形。
    pub tab_track: Rect,
    /// 三个标签段在底槽内的矩形。
    pub tabs: [(PluginTab, Rect); 3],
    /// 标签栏下方的正文区域。
    pub content: Rect,
    /// 左侧列表区域；非分栏模式时宽高为 0。
    pub list: Rect,
    /// 右侧详情区域；非分栏模式时宽高为 0，或铺满 `content`（未加载 / 加载中 / 错误居中态）。
    pub detail: Rect,
    /// 左侧列表当前选中的条目序号（社区序号或已安装序号）。
    pub selected: Option<usize>,
    /// 在标题行放置操作按钮时，为其预留空间后的标题矩形。
    pub title_line: Rect,
    /// 右侧详情操作栏与子标签中各按钮的矩形与对应部件（绘制与命中共用）。
    pub detail_actions: Vec<(Rect, SettingsPart)>,
    /// 右侧详情区原生分段子标签（`segment_track`）的底槽矩形；无子标签时宽高为 0。
    pub sub_tab_track: Rect,
    /// 「已安装」右侧详情区实际生效的子标签（当所选插件不含某子标签时回退到 `Overview`）。
    pub installed_tab: InstalledDetailTab,
    /// 右侧内联设置/快捷键/运行记录的分组底色区域。
    pub detail_groups: Vec<Rect>,
    /// 右侧内联设置/快捷键/运行记录的组标题。
    pub detail_headings: Vec<(Rect, Cow<'static, str>)>,
    /// 右侧内联设置/快捷键/运行记录的行分隔线。
    pub detail_separators: Vec<Rect>,
    /// 右侧内联设置/快捷键/运行记录的各设置行。
    pub detail_rows: Vec<SettingRow>,
    /// 右侧内联设置/快捷键/运行记录的内容总高度（用于右侧独立滚动条）。
    pub detail_content_h: f32,
}

impl PluginSplit {
    fn select(&mut self, visible: &[usize], preferred: usize) -> usize {
        let area = self.content;
        let width = (area.w * 0.41).min(300.0).round();
        self.list = Rect::new(area.x, area.y, width, area.h);
        self.detail = Rect::new(
            self.list.right() + 1.0,
            area.y,
            (area.w - width - 1.0).max(0.0),
            area.h,
        );
        let selected = if visible.contains(&preferred) {
            preferred
        } else {
            visible[0]
        };
        self.selected = Some(selected);
        selected
    }

    /// 返回详情区指定操作按钮的矩形范围。
    pub fn action_rect(&self, target: SettingsPart) -> Option<Rect> {
        self.detail_actions
            .iter()
            .find(|(_, part)| *part == target)
            .map(|&(rect, _)| rect)
    }

    /// 固定工具栏下的可滚动区域，布局、绘制和命中共用。
    pub fn detail_body(&self) -> Rect {
        let top = if self.sub_tab_track.h > 0.0 {
            self.sub_tab_track.bottom() + 11.0
        } else {
            self.detail.y + DETAIL_PAD_Y + 53.0
        };
        Rect::new(
            self.detail.x,
            top,
            self.detail.w,
            (self.detail.bottom() - top).max(0.0),
        )
    }

    /// 放不下整行时将操作按钮移至标题右侧，子标签独占下一行。
    fn toolbar(
        &mut self,
        tabs: &[(&str, SettingsPart)],
        primary: Option<(&str, f32, SettingsPart)>,
        menu: SettingsPart,
        measure: &mut dyn FnMut(&str, SettingsText) -> f32,
    ) {
        let x = self.detail.x + DETAIL_PAD_X;
        let room = (self.detail.w - 2.0 * DETAIL_PAD_X).max(0.0);
        let h = SETTINGS_CONTROL_H;
        let button_w = primary.map_or(0.0, |(label, icon_w, _)| {
            (measure(label, SettingsText::Label).ceil() + 24.0 + icon_w)
                .max(68.0)
                .min((room - h - 6.0).max(0.0))
        });
        let actions_w = h + if primary.is_some() {
            button_w + 6.0
        } else {
            0.0
        };
        let tab_y = self.detail.y + DETAIL_TOOLBAR_TOP;
        let title_y = self.detail.y + DETAIL_PAD_Y;
        self.title_line = Rect::new(x, title_y, room, 24.0);
        let mut actions_in_title = true;
        if tabs.len() > 1 {
            let inset = DETAIL_SUBTAB_INSET;
            let widths: Vec<_> = tabs
                .iter()
                .map(|(label, _)| {
                    (measure(label, SettingsText::Description).ceil() + 18.0).max(50.0)
                })
                .collect();
            let total: f32 = widths.iter().sum();
            let gaps = inset * 2.0 + SEGMENT_SPACING * (tabs.len() - 1) as f32;
            let width = (total + gaps).min(room);
            actions_in_title = width + 8.0 + actions_w > room;
            self.sub_tab_track = Rect::new(x, tab_y, width, h);
            let scale = (width - gaps).max(0.0) / total;
            let mut left = x + inset;
            for (&(_, part), w) in tabs.iter().zip(widths) {
                let rect = Rect::new(left, tab_y + inset, w * scale, h - 2.0 * inset);
                self.detail_actions.push((rect, part));
                left = rect.right() + SEGMENT_SPACING;
            }
        }
        let action_y = if actions_in_title {
            self.title_line.w = (room - actions_w - 8.0).max(0.0);
            title_y
        } else {
            tab_y
        };
        let menu_rect = Rect::new(x + room - h, action_y, h, h);
        self.detail_actions.push((menu_rect, menu));
        if let Some((_, _, part)) = primary {
            self.detail_actions.push((
                Rect::new(menu_rect.x - 6.0 - button_w, action_y, button_w, h),
                part,
            ));
        }
    }
}

/// 插件页分栏布局计算结果。
pub struct SplitResult {
    pub split: PluginSplit,
    /// 是否已完整布好分栏正文（`false` 表示下方继续走常规设置卡片流，例如「设置」页）。
    pub handles_body: bool,
    pub rows: Vec<SettingRow>,
    pub content_h: f32,
}

impl PluginTab {
    /// 返回标签上显示的文字。
    pub fn label(self, installed_count: usize) -> std::borrow::Cow<'static, str> {
        match self {
            PluginTab::Marketplace => {
                std::borrow::Cow::Borrowed(t!("settings-plugin-tab-marketplace"))
            }
            PluginTab::Installed => std::borrow::Cow::Owned(t!(
                "settings-plugin-tab-installed",
                count = installed_count
            )),
            PluginTab::Settings => std::borrow::Cow::Borrowed(t!("settings-plugin-tab-settings")),
        }
    }
}

/// 返回分类筛选按钮和菜单中 `category` 的文字，`None` 表示不按分类筛选。
pub fn plugin_category_label(category: Option<Category>) -> &'static str {
    category.map_or(t!("settings-plugin-category-all"), Category::label)
}

/// 计算插件列表页的顶部标签栏与左右分栏几何。
pub fn compute_plugin_split(
    body: Rect,
    listed: &Listed,
    scroll: f32,
    detail_scroll: f32,
    editing: Option<Setting>,
    themes: &Themes,
    measure: &mut dyn FnMut(&str, SettingsText) -> f32,
) -> SplitResult {
    let tab_bar = Rect::new(body.x, body.y, body.w, PLUGIN_TAB_BAR_H);
    let track_y = (tab_bar.y + (tab_bar.h - SETTINGS_CONTROL_H) / 2.0).round();
    let track_x = tab_bar.x + SETTINGS_PAD;
    let mut seg_x = track_x + 2.0;
    let mut tabs = [(PluginTab::Marketplace, Rect::default()); 3];
    for (i, &tab) in PLUGIN_TABS.iter().enumerate() {
        let text = tab.label(listed.plugins);
        let w = (measure(&text, SettingsText::Description).ceil() + 20.0).max(52.0);
        tabs[i] = (
            tab,
            Rect::new(seg_x, track_y + 2.0, w, SETTINGS_CONTROL_H - 4.0),
        );
        seg_x += w + SEGMENT_SPACING;
    }
    let track_w = (seg_x - SEGMENT_SPACING + 2.0 - track_x).max(0.0);
    let tab_track = Rect::new(track_x, track_y, track_w, SETTINGS_CONTROL_H);

    let mut rows = Vec::new();
    let tab = listed.plugin_tab;
    let bar_right = tab_bar.right() - SETTINGS_PAD;
    let btn_y = track_y;

    if tab == PluginTab::Marketplace && !matches!(listed.community, CommunityView::NotLoaded) {
        let refresh = Rect::new(
            bar_right - SETTINGS_CONTROL_H,
            btn_y,
            SETTINGS_CONTROL_H,
            SETTINGS_CONTROL_H,
        );
        rows.push(SettingRow {
            setting: Setting::CommunityRefresh,
            row: refresh,
            control: refresh,
        });
    } else if tab == PluginTab::Installed && listed.plugin_update_count() > 0 {
        let text = t!("settings-plugin-update-all");
        let w = (measure(text, SettingsText::Label).ceil() + 20.0).min(140.0);
        let rect = Rect::new(bar_right - w, btn_y, w, SETTINGS_CONTROL_H);
        rows.push(SettingRow {
            setting: Setting::PluginUpdateAll,
            row: rect,
            control: rect,
        });
    }

    if listed.has_plugin_categories() {
        let right = rows.last().map_or(bar_right, |row| row.control.x - 8.0);
        let label = plugin_category_label(listed.plugin_category);
        let w = (measure(label, SettingsText::Description).ceil() + 34.0)
            .min((right - tab_track.right() - 8.0).max(0.0));
        let rect = Rect::new(right - w, btn_y, w, SETTINGS_CONTROL_H);
        rows.push(SettingRow {
            setting: Setting::PluginCategory,
            row: rect,
            control: rect,
        });
    }

    let content = Rect::new(
        body.x,
        tab_bar.bottom(),
        body.w,
        (body.bottom() - tab_bar.bottom()).max(0.0),
    );
    let drawn = super::super::super::drawn_scroll(scroll);
    let drawn_detail = super::super::super::drawn_scroll(detail_scroll);

    let split = PluginSplit {
        tab,
        tab_bar,
        tab_track,
        tabs,
        content,
        ..Default::default()
    };
    match tab {
        PluginTab::Marketplace => layout_marketplace(split, listed, drawn, rows, measure),
        PluginTab::Installed => layout_installed(
            split,
            listed,
            drawn,
            drawn_detail,
            editing,
            themes,
            rows,
            measure,
        ),
        PluginTab::Settings => SplitResult {
            split,
            handles_body: false,
            rows,
            content_h: PLUGIN_TAB_BAR_H,
        },
    }
}

fn layout_marketplace(
    mut split: PluginSplit,
    listed: &Listed,
    drawn: f32,
    mut rows: Vec<SettingRow>,
    measure: &mut dyn FnMut(&str, SettingsText) -> f32,
) -> SplitResult {
    let visible: Vec<usize> = match &listed.community {
        CommunityView::Loaded(items) => {
            if !listed.plugins_filtered() {
                (0..items.len()).collect()
            } else {
                listed.community_matches.clone()
            }
        }
        _ => Vec::new(),
    };

    if let CommunityView::Loaded(items) = &listed.community
        && !visible.is_empty()
    {
        let selected = split.select(&visible, listed.selected_community);
        let list = split.list;
        let detail = split.detail;
        let action = SettingsPart::Action(Setting::CommunityPlugin(selected));
        if let Some(item) = items.get(selected) {
            let room = (detail.w - DETAIL_PAD_X * 2.0).max(0.0);
            let version_w =
                measure(&format!("  ·  {}", item.version), SettingsText::Description).ceil();
            let repo_w = measure(&format!("{} ↗", item.full_name), SettingsText::Description)
                .ceil()
                .min(room - version_w.min(room * 0.45));
            let repo_rect = Rect::new(
                detail.x + DETAIL_PAD_X,
                detail.y + DETAIL_PAD_Y + 28.0,
                repo_w,
                18.0,
            );
            split
                .detail_actions
                .push((repo_rect, SettingsPart::CommunityUrl(selected)));
            split.toolbar(
                &[
                    (
                        t!("settings-plugin-detail-readme"),
                        SettingsPart::MarketDetailTab(MarketDetailTab::Readme),
                    ),
                    (
                        t!("settings-plugin-detail-contents"),
                        SettingsPart::MarketDetailTab(MarketDetailTab::Contents),
                    ),
                ],
                Some((
                    item.action.label(),
                    if item.action == CommunityAction::Downloading {
                        18.0
                    } else {
                        0.0
                    },
                    action,
                )),
                SettingsPart::CommunityMenu(selected),
                measure,
            );
        }
        let primary = split.action_rect(action).unwrap_or_default();
        let item_w = (list.w - LIST_PAD_L - LIST_PAD_R).max(0.0);
        for (i, &index) in visible.iter().enumerate() {
            let y = list.y + LIST_PAD_Y - drawn + i as f32 * (COMMUNITY_ITEM_H + LIST_GAP);
            let item_rect = Rect::new(list.x + LIST_PAD_L, y, item_w, COMMUNITY_ITEM_H);
            let control = if index == selected {
                primary
            } else {
                Rect::new(item_rect.right(), item_rect.y, 0.0, 0.0)
            };
            rows.push(SettingRow {
                setting: Setting::CommunityPlugin(index),
                row: item_rect,
                control,
            });
        }

        let list_h = LIST_PAD_Y * 2.0
            + visible.len() as f32 * COMMUNITY_ITEM_H
            + visible.len().saturating_sub(1) as f32 * LIST_GAP;
        return SplitResult {
            split,
            handles_body: true,
            rows,
            content_h: PLUGIN_TAB_BAR_H + list_h,
        };
    }

    layout_empty(split, listed, rows, measure)
}

/// 按标签栏下方的可见区域居中。带按钮时，说明与按钮作为一个整体参与布局。
fn layout_empty(
    mut split: PluginSplit,
    listed: &Listed,
    mut rows: Vec<SettingRow>,
    measure: &mut dyn FnMut(&str, SettingsText) -> f32,
) -> SplitResult {
    let area = split.content;
    split.detail = area;
    let cx = area.x + area.w / 2.0;
    let cy = area.y + area.h / 2.0;
    let installed = split.tab == PluginTab::Installed;
    let button = if installed {
        (!listed.plugins_filtered()).then_some((
            Setting::PluginStarter,
            t!("settings-plugin-tab-marketplace"),
            30.0,
        ))
    } else {
        match listed.community {
            CommunityView::NotLoaded => {
                Some((Setting::CommunityLoad, Setting::CommunityLoad.label(), 30.0))
            }
            CommunityView::Error(_) => Some((
                Setting::CommunityRetry,
                t!("settings-plugin-community-retry"),
                52.0,
            )),
            CommunityView::Loading | CommunityView::Loaded(_) => None,
        }
    };
    let width = (area.w - SETTINGS_PAD * 2.0).max(0.0);
    let (setting, row, control) = if let Some((setting, label, above)) = button {
        let w = (measure(label, SettingsText::Label).ceil() + 28.0)
            .clamp(88.0, 220.0)
            .min(width);
        let h = above + SETTINGS_CONTROL_H;
        let row = Rect::new(area.x + SETTINGS_PAD, (cy - h / 2.0).round(), width, h);
        let control = Rect::new((cx - w / 2.0).round(), row.y + above, w, SETTINGS_CONTROL_H);
        (setting, row, control)
    } else {
        let setting = if installed {
            Setting::PluginsEmpty
        } else {
            Setting::CommunityStatus
        };
        let row = Rect::new(area.x + SETTINGS_PAD, cy - 16.0, width, 32.0);
        (setting, row, row)
    };
    rows.push(SettingRow {
        setting,
        row,
        control,
    });
    SplitResult {
        split,
        handles_body: true,
        rows,
        content_h: PLUGIN_TAB_BAR_H + area.h,
    }
}

#[allow(clippy::too_many_arguments)]
fn layout_installed(
    mut split: PluginSplit,
    listed: &Listed,
    drawn: f32,
    drawn_detail: f32,
    editing: Option<Setting>,
    themes: &Themes,
    mut rows: Vec<SettingRow>,
    measure: &mut dyn FnMut(&str, SettingsText) -> f32,
) -> SplitResult {
    let visible = if !listed.plugins_filtered() {
        &listed.installed_order
    } else {
        &listed.installed_matches
    };
    if visible.is_empty() {
        return layout_empty(split, listed, rows, measure);
    }
    let selected = split.select(visible, listed.selected_installed);
    let list = split.list;
    let detail = split.detail;

    let item_w = (list.w - LIST_PAD_L - LIST_PAD_R).max(0.0);
    for (i, &index) in visible.iter().enumerate() {
        let y = list.y + LIST_PAD_Y - drawn + i as f32 * (INSTALLED_ITEM_H + LIST_GAP);
        let item_rect = Rect::new(list.x + LIST_PAD_L, y, item_w, INSTALLED_ITEM_H);
        let control = Rect::new(
            item_rect.right() - 10.0 - SETTINGS_SWITCH_W,
            item_rect.y + 9.0,
            SETTINGS_SWITCH_W,
            SETTINGS_SWITCH_H,
        );
        rows.push(SettingRow {
            setting: Setting::Plugin(index),
            row: item_rect,
            control,
        });
    }

    let mut available = vec![InstalledDetailTab::Overview];
    if listed
        .plugin_values
        .get(selected)
        .is_some_and(|v| !v.is_empty())
        || listed.plugin_has_inputs(selected)
        || listed.plugin_required_section(selected).is_some()
    {
        available.push(InstalledDetailTab::Settings);
    }
    if listed
        .plugin_keys
        .get(selected)
        .is_some_and(|k| !k.lines.is_empty())
    {
        available.push(InstalledDetailTab::Keys);
    }
    if listed.plugin_runs_section(selected).is_some() {
        available.push(InstalledDetailTab::Runs);
    }
    let active_tab = if available.contains(&listed.installed_detail_tab) {
        listed.installed_detail_tab
    } else {
        InstalledDetailTab::Overview
    };

    if let Some(info) = listed.plugin_details_page.get(selected) {
        let items: Vec<_> = available
            .into_iter()
            .map(|tab| (tab.label(), SettingsPart::InstalledDetailTab(tab)))
            .collect();
        split.toolbar(
            &items,
            info.update.then_some((
                t!("settings-plugin-update"),
                0.0,
                SettingsPart::PluginUpdate(selected),
            )),
            SettingsPart::PluginMenu(selected),
            measure,
        );
    }
    split.installed_tab = active_tab;

    if active_tab != InstalledDetailTab::Overview {
        let start_y = split.detail_body().y + 14.0 - drawn_detail;
        let x = detail.x + DETAIL_PAD_X;
        let group_w = (detail.w - DETAIL_PAD_X * 2.0).max(0.0);
        let mut y = start_y;
        for (i, section) in listed
            .plugin_tab_sections(selected, active_tab)
            .into_iter()
            .enumerate()
        {
            if i > 0 {
                y += SETTINGS_GROUP_GAP;
            }
            let mut items = section.items.into_iter().peekable();
            if let Some(title) = section.title {
                let mut line = Rect::new(x, y, group_w, SETTINGS_TITLE);
                split.detail_rows.extend(super::take_heading_action(
                    &mut items, &mut line, listed, measure,
                ));
                split
                    .detail_headings
                    .push((line, listed.section_heading(title)));
                y += SETTINGS_TITLE;
            }
            let (in_group, below): (Vec<Setting>, Vec<Setting>) =
                items.partition(|&s| s.control() != SettingControl::Action || editing == Some(s));
            let described = in_group.iter().all(|s| s.description().is_some());
            let top = y;
            for (n, setting) in in_group.into_iter().enumerate() {
                if n > 0 {
                    let inner = group_w - SETTINGS_INSET * 2.0;
                    split.detail_separators.push(Rect::new(
                        x + SETTINGS_INSET,
                        y,
                        inner.max(0.0),
                        1.0,
                    ));
                }
                let is_editing = editing == Some(setting);
                let place = (Rect::new(x, y, group_w, 0.0), is_editing, described);
                let h = listed
                    .plugin_row_height(setting, place, false, measure)
                    .unwrap_or_else(|| {
                        row_height(setting, place, themes, &mut |text| {
                            measure(text, SettingsText::Description)
                        })
                    });
                let row = Rect::new(x, y, group_w, h);
                let control = control_rect(setting, row, is_editing);
                split.detail_rows.push(SettingRow {
                    setting,
                    row,
                    control,
                });
                y += h;
            }
            if y > top {
                split
                    .detail_groups
                    .push(Rect::new(x, top, group_w, y - top));
            }
            for setting in below {
                y += 8.0;
                let action = ActionButton::new(setting, listed);
                let w = action.width(measure(action.label, SettingsText::Label), group_w);
                let row = Rect::new(x, y, w, SETTINGS_LINK_H);
                split.detail_rows.push(SettingRow {
                    setting,
                    row,
                    control: row,
                });
                y += SETTINGS_LINK_H;
            }
        }
        split.detail_content_h = (y - start_y) + 15.0 + DETAIL_PAD_Y;
        rows.extend(split.detail_rows.iter().copied());
    }

    let list_h = LIST_PAD_Y * 2.0
        + visible.len() as f32 * INSTALLED_ITEM_H
        + visible.len().saturating_sub(1) as f32 * LIST_GAP;
    SplitResult {
        split,
        handles_body: true,
        rows,
        content_h: PLUGIN_TAB_BAR_H + list_h,
    }
}
