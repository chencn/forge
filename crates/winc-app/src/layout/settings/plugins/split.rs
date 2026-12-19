//! 插件市场 / 已安装页的「顶部分段标签 + 左列表 + 右详情」分栏布局。

use winc_i18n::t;

use super::super::*;

/// 顶部原生分段标签栏区域高度。
pub(crate) const PLUGIN_TAB_BAR_H: f32 = 44.0;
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
pub(crate) const DETAIL_PAD_X: f32 = 20.0;
pub(crate) const DETAIL_PAD_Y: f32 = 18.0;
/// 右侧详情区合并工具栏（左侧原生分段标签 + 右侧主操作与菜单）距离详情顶部的偏移。
const DETAIL_TOOLBAR_TOP: f32 = DETAIL_PAD_Y + 24.0 + 4.0 + 18.0 + 10.0;
/// 右侧详情区原生分段子标签底槽高度（与顶部 `segment_track` 及按钮高度对齐）。
const DETAIL_SUBTAB_TRACK_H: f32 = SETTINGS_CONTROL_H;
/// 子标签底槽内边距。
const DETAIL_SUBTAB_INSET: f32 = 2.0;

/// 市场右侧详情区的内联子标签。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MarketDetailTab {
    /// 仓库内联 `README.md`。
    #[default]
    Readme,
    /// 仓库包含插件介绍（`OVERVIEW.md` / 插件清单，点击后按需加载）。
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
    pub(crate) fn label(self) -> &'static str {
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
#[derive(Debug, Clone, PartialEq)]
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
    /// 右侧详情操作栏与子标签中各按钮的矩形与对应部件（绘制与命中共用）。
    pub detail_actions: Vec<(Rect, SettingsPart)>,
    /// 右侧详情区原生分段子标签（`segment_track`）的底槽矩形；无子标签时宽高为 0。
    pub sub_tab_track: Rect,
    /// 右侧详情区内的原生分段子标签（市场：详情/包含插件；已安装：概览/设置/快捷键/运行记录）。
    pub sub_tabs: Vec<(Rect, SettingsPart)>,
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
    /// 构造非分栏或空状态时的占位分栏布局（左侧列表为空，详情区按 `detail` 决定）。
    fn empty(
        tab: PluginTab,
        tab_bar: Rect,
        tab_track: Rect,
        tabs: [(PluginTab, Rect); 3],
        content: Rect,
        detail: Rect,
    ) -> Self {
        Self {
            tab,
            tab_bar,
            tab_track,
            tabs,
            content,
            list: Rect::default(),
            detail,
            selected: None,
            detail_actions: Vec::new(),
            sub_tab_track: Rect::default(),
            sub_tabs: Vec::new(),
            installed_tab: InstalledDetailTab::Overview,
            detail_groups: Vec::new(),
            detail_headings: Vec::new(),
            detail_separators: Vec::new(),
            detail_rows: Vec::new(),
            detail_content_h: 0.0,
        }
    }
}

/// 插件页分栏布局计算结果。
pub(crate) struct SplitResult {
    pub(crate) split: PluginSplit,
    /// 是否已完整布好分栏正文（`false` 表示下方继续走常规设置卡片流，例如「设置」页或空「已安装」页）。
    pub(crate) handles_body: bool,
    pub(crate) rows: Vec<SettingRow>,
    pub(crate) content_h: f32,
}

impl PluginTab {
    /// 返回标签上显示的文字。
    pub(crate) fn label(self, installed_count: usize) -> std::borrow::Cow<'static, str> {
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

/// 计算插件列表页的顶部标签栏与左右分栏几何。
#[allow(clippy::too_many_arguments)]
pub(crate) fn compute_plugin_split(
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

    let content = Rect::new(
        body.x,
        tab_bar.bottom(),
        body.w,
        (body.bottom() - tab_bar.bottom()).max(0.0),
    );
    let drawn = super::super::super::drawn_scroll(scroll);
    let drawn_detail = super::super::super::drawn_scroll(detail_scroll);

    match tab {
        PluginTab::Marketplace => layout_marketplace(
            tab_bar, tab_track, tabs, content, listed, drawn, rows, measure,
        ),
        PluginTab::Installed => layout_installed(
            tab_bar,
            tab_track,
            tabs,
            content,
            listed,
            drawn,
            drawn_detail,
            editing,
            themes,
            rows,
            measure,
        ),
        PluginTab::Settings => SplitResult {
            split: PluginSplit::empty(tab, tab_bar, tab_track, tabs, content, Rect::default()),
            handles_body: false,
            rows,
            content_h: PLUGIN_TAB_BAR_H,
        },
    }
}

/// 在右侧详情区 `(x, y)` 处布排一组原生分段子标签，返回底槽矩形并将各子标签写入 `sub_tabs`
/// 与 `detail_actions`。
fn layout_sub_tabs(
    (x, y): (f32, f32),
    items: &[(&str, SettingsPart)],
    (pad, min_w): (f32, f32),
    sub_tabs: &mut Vec<(Rect, SettingsPart)>,
    detail_actions: &mut Vec<(Rect, SettingsPart)>,
    measure: &mut dyn FnMut(&str, SettingsText) -> f32,
) -> Rect {
    let mut sx = x + DETAIL_SUBTAB_INSET;
    let pill_h = DETAIL_SUBTAB_TRACK_H - DETAIL_SUBTAB_INSET * 2.0;
    for &(label_text, part) in items {
        let w = (measure(label_text, SettingsText::Description).ceil() + pad).max(min_w);
        let rect = Rect::new(sx, y + DETAIL_SUBTAB_INSET, w, pill_h);
        sub_tabs.push((rect, part));
        detail_actions.push((rect, part));
        sx = rect.right() + SEGMENT_SPACING;
    }
    Rect::new(
        x,
        y,
        (sx - SEGMENT_SPACING - x) + DETAIL_SUBTAB_INSET,
        DETAIL_SUBTAB_TRACK_H,
    )
}

#[allow(clippy::too_many_arguments)]
fn layout_marketplace(
    tab_bar: Rect,
    tab_track: Rect,
    tabs: [(PluginTab, Rect); 3],
    content: Rect,
    listed: &Listed,
    drawn: f32,
    mut rows: Vec<SettingRow>,
    measure: &mut dyn FnMut(&str, SettingsText) -> f32,
) -> SplitResult {
    let visible: Vec<usize> = match &listed.community {
        CommunityView::Loaded(items) => {
            if listed.plugin_filter.is_empty() {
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
        let list_w = (content.w * 0.41).clamp(220.0, 300.0).round();
        let list = Rect::new(content.x, content.y, list_w, content.h);
        let detail = Rect::new(
            list.right() + 1.0,
            content.y,
            (content.w - list_w - 1.0).max(0.0),
            content.h,
        );
        let selected = if visible.contains(&listed.selected_community) {
            listed.selected_community
        } else {
            visible[0]
        };

        let mut detail_actions = Vec::new();
        let mut sub_tab_track = Rect::default();
        let mut sub_tabs = Vec::new();
        let primary = if let Some(item) = items.get(selected) {
            let repo_label = format!("{} ↗", item.full_name);
            let repo_w = measure(&repo_label, SettingsText::Description)
                .ceil()
                .min((detail.w - DETAIL_PAD_X * 2.0).max(0.0));
            let repo_rect = Rect::new(
                detail.x + DETAIL_PAD_X,
                detail.y + DETAIL_PAD_Y + 28.0,
                repo_w,
                18.0,
            );
            detail_actions.push((repo_rect, SettingsPart::CommunityUrl(selected)));

            let label = match (item.installed, item.update) {
                (None, _) => t!("settings-plugin-community-install"),
                (Some(_), true) => t!("settings-plugin-update"),
                (Some(_), false) => t!("common-open"),
            };
            let btn_w = (measure(label, SettingsText::Label).ceil() + 24.0).max(68.0);
            let ty = detail.y + DETAIL_TOOLBAR_TOP;
            let right = detail.right() - DETAIL_PAD_X;

            // 合并为单行工具栏：右侧「主操作 + ⋯」，左侧原生分段标签「详情 | 包含插件」。
            let menu = Rect::new(
                right - SETTINGS_CONTROL_H,
                ty,
                SETTINGS_CONTROL_H,
                SETTINGS_CONTROL_H,
            );
            let primary = Rect::new(menu.x - 6.0 - btn_w, ty, btn_w, SETTINGS_CONTROL_H);
            detail_actions.push((
                primary,
                SettingsPart::Action(Setting::CommunityPlugin(selected)),
            ));
            detail_actions.push((menu, SettingsPart::CommunityMenu(selected)));

            sub_tab_track = layout_sub_tabs(
                (detail.x + DETAIL_PAD_X, ty),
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
                (20.0, 56.0),
                &mut sub_tabs,
                &mut detail_actions,
                measure,
            );
            primary
        } else {
            Rect::default()
        };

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
            split: PluginSplit {
                tab: PluginTab::Marketplace,
                tab_bar,
                tab_track,
                tabs,
                content,
                list,
                detail,
                selected: Some(selected),
                detail_actions,
                sub_tab_track,
                sub_tabs,
                installed_tab: InstalledDetailTab::Overview,
                detail_groups: Vec::new(),
                detail_headings: Vec::new(),
                detail_separators: Vec::new(),
                detail_rows: Vec::new(),
                detail_content_h: 0.0,
            },
            handles_body: true,
            rows,
            content_h: PLUGIN_TAB_BAR_H + list_h,
        };
    }

    // 未加载 / 加载中 / 错误 / 搜索无结果：在 content 中居中呈现状态与操作按钮。
    let cx = content.x + content.w / 2.0;
    let cy = (content.y + (content.h * 0.38).max(72.0)).round();
    match &listed.community {
        CommunityView::NotLoaded => {
            let label = Setting::CommunityLoad.label();
            let w = (measure(label, SettingsText::Label).ceil() + 28.0).clamp(120.0, 220.0);
            let control = Rect::new((cx - w / 2.0).round(), cy, w, SETTINGS_CONTROL_H);
            let row = Rect::new(
                content.x + SETTINGS_PAD,
                cy - 32.0,
                (content.w - SETTINGS_PAD * 2.0).max(0.0),
                64.0,
            );
            rows.push(SettingRow {
                setting: Setting::CommunityLoad,
                row,
                control,
            });
        }
        CommunityView::Loading | CommunityView::Loaded(_) => {
            let row = Rect::new(
                content.x + SETTINGS_PAD,
                cy - 16.0,
                (content.w - SETTINGS_PAD * 2.0).max(0.0),
                32.0,
            );
            rows.push(SettingRow {
                setting: Setting::CommunityStatus,
                row,
                control: row,
            });
        }
        CommunityView::Error(_) => {
            let label = t!("settings-plugin-community-retry");
            let w = (measure(label, SettingsText::Label).ceil() + 28.0).clamp(88.0, 160.0);
            let control = Rect::new((cx - w / 2.0).round(), cy + 32.0, w, SETTINGS_CONTROL_H);
            let row = Rect::new(
                content.x + SETTINGS_PAD,
                cy - 24.0,
                (content.w - SETTINGS_PAD * 2.0).max(0.0),
                86.0,
            );
            rows.push(SettingRow {
                setting: Setting::CommunityRetry,
                row,
                control,
            });
        }
    }

    SplitResult {
        split: PluginSplit::empty(
            PluginTab::Marketplace,
            tab_bar,
            tab_track,
            tabs,
            content,
            content,
        ),
        handles_body: true,
        rows,
        content_h: PLUGIN_TAB_BAR_H + content.h,
    }
}

#[allow(clippy::too_many_arguments)]
fn layout_installed(
    tab_bar: Rect,
    tab_track: Rect,
    tabs: [(PluginTab, Rect); 3],
    content: Rect,
    listed: &Listed,
    drawn: f32,
    drawn_detail: f32,
    editing: Option<Setting>,
    themes: &Themes,
    mut rows: Vec<SettingRow>,
    measure: &mut dyn FnMut(&str, SettingsText) -> f32,
) -> SplitResult {
    let visible: Vec<usize> = if listed.plugin_filter.is_empty() {
        listed.installed_order.clone()
    } else {
        listed.installed_matches.clone()
    };

    if visible.is_empty() {
        return SplitResult {
            split: PluginSplit::empty(
                PluginTab::Installed,
                tab_bar,
                tab_track,
                tabs,
                content,
                Rect::default(),
            ),
            handles_body: false,
            rows,
            content_h: PLUGIN_TAB_BAR_H,
        };
    }

    let list_w = (content.w * 0.41).clamp(220.0, 300.0).round();
    let list = Rect::new(content.x, content.y, list_w, content.h);
    let detail = Rect::new(
        list.right() + 1.0,
        content.y,
        (content.w - list_w - 1.0).max(0.0),
        content.h,
    );
    let selected = if visible.contains(&listed.selected_installed) {
        listed.selected_installed
    } else {
        visible[0]
    };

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

    // 头部工具栏：当存在多个子标签时，左侧原生分段标签与右侧「更新 + ⋯」合并在一行；
    // 仅有「概览」时不显示单标签，「更新 + ⋯」右对齐在标题行。
    let mut detail_actions = Vec::new();
    let mut sub_tab_track = Rect::default();
    let mut sub_tabs = Vec::new();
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
        let has_tabs = available.len() > 1;
        let ay = if has_tabs {
            detail.y + DETAIL_TOOLBAR_TOP
        } else {
            detail.y + DETAIL_PAD_Y
        };
        let mut right = detail.right() - DETAIL_PAD_X;
        let menu_rect = Rect::new(
            right - SETTINGS_CONTROL_H,
            ay,
            SETTINGS_CONTROL_H,
            SETTINGS_CONTROL_H,
        );
        detail_actions.push((menu_rect, SettingsPart::PluginMenu(selected)));
        right = menu_rect.x - 6.0;

        if info.update {
            let w = (measure(t!("settings-plugin-update"), SettingsText::Label).ceil() + 24.0)
                .max(68.0);
            let rect = Rect::new(right - w, ay, w, SETTINGS_CONTROL_H);
            detail_actions.push((rect, SettingsPart::PluginUpdate(selected)));
        }

        if has_tabs {
            let items: Vec<(&str, SettingsPart)> = available
                .into_iter()
                .map(|tab_kind| (tab_kind.label(), SettingsPart::InstalledDetailTab(tab_kind)))
                .collect();
            sub_tab_track = layout_sub_tabs(
                (detail.x + DETAIL_PAD_X, ay),
                &items,
                (18.0, 50.0),
                &mut sub_tabs,
                &mut detail_actions,
                measure,
            );
        }
    }

    // 非「概览」子标签（设置 / 快捷键 / 运行记录）：直接在右侧详情区内布排原生设置分组。
    let mut detail_groups = Vec::new();
    let mut detail_headings = Vec::new();
    let mut detail_separators = Vec::new();
    let mut detail_rows = Vec::new();
    let mut detail_content_h = 0.0;

    if active_tab != InstalledDetailTab::Overview {
        let div_y = sub_tab_track.bottom() + 10.0;
        let start_y = div_y + 15.0 - drawn_detail;
        let x = detail.x + DETAIL_PAD_X;
        let group_w = (detail.w - DETAIL_PAD_X * 2.0).max(0.0);
        let mut y = start_y;
        let mut placed = false;
        for section in listed.plugin_tab_sections(selected, active_tab) {
            if std::mem::replace(&mut placed, true) {
                y += SETTINGS_GROUP_GAP;
            }
            let mut items = section.items.into_iter().peekable();
            if let Some(title) = section.title {
                let mut line = Rect::new(x, y, group_w, SETTINGS_TITLE);
                detail_rows.extend(super::take_heading_action(
                    &mut items, &mut line, listed, measure,
                ));
                detail_headings.push((line, listed.section_heading(title)));
                y += SETTINGS_TITLE;
            }
            let (in_group, below): (Vec<Setting>, Vec<Setting>) =
                items.partition(|&s| s.control() != SettingControl::Action || editing == Some(s));
            let described = in_group.iter().all(|s| s.description().is_some());
            let top = y;
            for (n, setting) in in_group.into_iter().enumerate() {
                if n > 0 {
                    let inner = group_w - SETTINGS_INSET * 2.0;
                    detail_separators.push(Rect::new(x + SETTINGS_INSET, y, inner.max(0.0), 1.0));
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
                detail_rows.push(SettingRow {
                    setting,
                    row,
                    control,
                });
                y += h;
            }
            if y > top {
                detail_groups.push(Rect::new(x, top, group_w, y - top));
            }
            for setting in below {
                y += 8.0;
                let action = ActionButton::new(setting, listed);
                let w = action.width(measure(action.label, SettingsText::Label), group_w);
                let row = Rect::new(x, y, w, SETTINGS_LINK_H);
                detail_rows.push(SettingRow {
                    setting,
                    row,
                    control: row,
                });
                y += SETTINGS_LINK_H;
            }
        }
        detail_content_h = (y - start_y) + 15.0 + DETAIL_PAD_Y;
        rows.extend(detail_rows.iter().copied());
    }

    let list_h = LIST_PAD_Y * 2.0
        + visible.len() as f32 * INSTALLED_ITEM_H
        + visible.len().saturating_sub(1) as f32 * LIST_GAP;
    SplitResult {
        split: PluginSplit {
            tab: PluginTab::Installed,
            tab_bar,
            tab_track,
            tabs,
            content,
            list,
            detail,
            selected: Some(selected),
            detail_actions,
            sub_tab_track,
            sub_tabs,
            installed_tab: active_tab,
            detail_groups,
            detail_headings,
            detail_separators,
            detail_rows,
            detail_content_h,
        },
        handles_body: true,
        rows,
        content_h: PLUGIN_TAB_BAR_H + list_h,
    }
}
