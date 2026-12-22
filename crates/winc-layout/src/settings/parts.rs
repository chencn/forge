//! 设置浮层可点击部件的命中计算。

use super::*;

/// 设置浮层中可以单独悬停和点击的部件。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsPart {
    /// 右上角的关闭按钮。
    Close,
    /// 分类栏顶部的搜索框。
    SearchField,
    /// 分类栏中的一项。
    Page(SettingsPage),
    /// 名称后面的「恢复默认」，改过的项才有：点击后恢复默认。
    Reset(Setting),
    /// 字体名、格式化命令的输入框。
    Field(Setting),
    /// 字体输入框右端的下拉按钮。
    FontMenu(Setting),
    /// 插件文件或文件夹设置输入框右端的「浏览」按钮。
    Browse(Setting),
    /// 开关。
    Switch(Setting),
    /// 插件多选设置中的一个勾选框，参数为所在的设置行和选项的下标。
    Check(Setting, usize),
    /// 插件设置页标题行的菜单。
    PluginMenu(usize),
    /// 插件列表的筛选框。
    PluginSearch,
    /// 插件列表顶部的下划线标签（市场 / 已安装 / 设置）。
    PluginTab(PluginTab),
    /// 「已安装」左侧列表中选中某个插件（在右侧展示详情）。
    PluginSelect(usize),
    /// 「市场」左侧列表中选中某个社区插件（在右侧展示详情）。
    CommunitySelect(usize),
    /// 「市场」右侧详情中的仓库主页链接（`owner/repo ↗`）。
    CommunityUrl(usize),
    /// 「市场」右侧详情区的子标签（详情 / 包含插件）。
    MarketDetailTab(MarketDetailTab),
    /// 「已安装」右侧详情区的子标签（概览 / 设置 / 快捷键 / 运行记录）。
    InstalledDetailTab(InstalledDetailTab),
    /// 插件设置页中返回插件列表的路径段。
    PluginBack,
    /// 插件设置页标题行中查看说明文件或更新日志的按钮，参数为安装列表中的序号。
    PluginDoc(usize, PluginDoc),
    /// 有可用更新的插件行中的「更新」按钮，参数为安装列表中的序号。
    PluginUpdate(usize),
    /// 打开插件设置页并定位到指定设置的搜索结果。
    PluginSearchHit(Setting),
    /// 社区插件行的菜单。
    CommunityMenu(usize),
    /// 整行是按钮的一行，或点击后弹出菜单的值。
    Action(Setting),
    /// 某种语言名称下方的「安装方法…」，参数是所在的设置行。
    Install(Setting),
    /// 点击后复制到剪贴板的值（版本号）。
    Copy(Setting),
    /// 点击后在浏览器中打开的链接。
    Link(Setting),
    /// 「关于」页的「基于 Winc」：点击后打开 Winc 官网。
    WincSite,
    /// 插件页「需要的程序」一行中运行安装命令的「安装」，参数是所在的设置行。
    RequiredInstall(Setting),
    /// 「快捷键」页的搜索框。
    KeySearch,
    /// 搜索框右端的「录制按键」。
    Record,
    /// 「快捷键」页「键位方案」一行的值：点击后弹出方案和导入的菜单。
    Keymap,
    /// 「快捷键」页列表中的一行：点击后修改该行的快捷键，插件指定而不能修改的行除外。
    KeyRow(winc_keymap::RowId),
    /// 悬停在一行上时出现的「编辑」。
    KeyEdit(winc_keymap::RowId),
    /// 悬停在改过的一行上时出现的「恢复默认」。
    KeyReset(winc_keymap::RowId),
    /// 悬停在被 Vim 占用的一行上时出现的「查看冲突」：打开设置中这个 `Ctrl` 键的归属。
    KeyVim(winc_keymap::RowId, char),
    /// 修改快捷键时第几个已有的键上的 ×。
    KeyRemove(usize),
    /// 修改快捷键时的「保存」。
    KeySave,
    /// 修改快捷键时的「取消」。
    KeyCancel,
    /// 数值的减号。
    Decrease(Setting),
    /// 数值的加号。
    Increase(Setting),
    /// 一张主题缩略图（连同下方的名称）。
    Theme(ThemeChoice),
    /// 深色（`true`）或浅色主题列表里的一张缩略图（连同下方的名称）。
    NamedTheme(bool, usize),
    /// 应用图标的一个款式（连同下方的名称）。
    AppIcon(winc_config::AppIcon),
}

impl SettingsLayout {
    /// 返回 `(x, y)` 处可点击的部件。落在控件之外时返回 `None`。
    pub fn part_at(&self, x: f32, y: f32, themes: &Themes) -> Option<SettingsPart> {
        if self.close.contains(x, y) {
            return Some(SettingsPart::Close);
        }
        if self.plugin_back.is_some_and(|rect| rect.contains(x, y)) {
            return Some(SettingsPart::PluginBack);
        }
        if self.search.contains(x, y) {
            return Some(SettingsPart::SearchField);
        }
        if let Some(tools) = self.row(Setting::InstallPlugin) {
            if plugins::plugin_search_rect(tools).contains(x, y) {
                return Some(SettingsPart::PluginSearch);
            }
            if tools.control.contains(x, y) {
                return Some(SettingsPart::Action(tools.setting));
            }
        }

        if self.nav_body.contains(x, y)
            && let Some(&(page, _)) = self.pages.iter().find(|(_, r)| r.contains(x, y))
        {
            return Some(SettingsPart::Page(page));
        }

        if !self.body.contains(x, y) {
            return None;
        }

        let row = self.rows.iter().find(|r| r.control.contains(x, y))?;

        match row.setting.control() {
            SettingControl::Font if font_menu_button(row.control).contains(x, y) => {
                Some(SettingsPart::FontMenu(row.setting))
            }
            SettingControl::Command
                if row.setting.is_plugin_path() && font_menu_button(row.control).contains(x, y) =>
            {
                Some(SettingsPart::Browse(row.setting))
            }
            SettingControl::Font | SettingControl::Command => {
                Some(SettingsPart::Field(row.setting))
            }
            // 「添加请求头…」输入时控件缩成输入框，按输入框处理。
            SettingControl::Action if row.control != row.row => {
                Some(SettingsPart::Field(row.setting))
            }
            SettingControl::Switch => Some(SettingsPart::Switch(row.setting)),
            SettingControl::Checks => Some(SettingsPart::Check(
                row.setting,
                plugins::plugin_check_at(row.control, y),
            )),
            SettingControl::Action | SettingControl::Choice | SettingControl::Button => {
                Some(SettingsPart::Action(row.setting))
            }
            SettingControl::Stepper => {
                let parts = StepperParts::new(row.control);
                if parts.minus.contains(x, y) {
                    Some(SettingsPart::Decrease(row.setting))
                } else if parts.plus.contains(x, y) {
                    Some(SettingsPart::Increase(row.setting))
                } else {
                    None
                }
            }
            SettingControl::Themes => (0..THEME_CHOICES.len())
                .find(|&i| theme_segment(row.control, i).contains(x, y))
                .map(|i| SettingsPart::Theme(THEME_CHOICES[i].0)),
            SettingControl::ThemeList => theme_part(row, themes, x, y),
            SettingControl::AppIcons => icon_part(row, x, y),
            SettingControl::Product => {
                let parts = ProductParts::new(row.row);
                if parts.tagline.contains(x, y) {
                    Some(SettingsPart::WincSite)
                } else {
                    parts
                        .version
                        .contains(x, y)
                        .then_some(SettingsPart::Copy(row.setting))
                }
            }
            SettingControl::Link => Some(SettingsPart::Link(row.setting)),
            SettingControl::Search | SettingControl::Preview => None,
        }
    }
}

/// 设置浮层的滚动条轨道：贴着滚动区域 `area` 的右边，宽 4，上下各让出 4。
pub fn settings_track(area: Rect) -> Rect {
    Rect::new(area.right() - 7.0, area.y + 4.0, 4.0, area.h - 8.0)
}

/// 设置页滚动条的滑块：`area` 为滚动区域，`scroll`、`max` 为滚动量和最大滚动量，内容放得下时
/// 返回 `None`。
///
/// 绘制、点击和拖动都用这份几何。滑块的长度和位置按轨道折算，滚到底时滑块到达轨道末端。
pub fn settings_thumb(area: Rect, scroll: f32, max: f32) -> Option<Rect> {
    if max <= 0.0 {
        return None;
    }
    let track = settings_track(area);
    let thumb = scrollbar_thumb(track, scroll, max + track.h)?;
    Some(Rect::new(track.x, thumb.y, track.w, thumb.h))
}

/// 插件目录中可以在只读的阅读标签中查看的文件。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluginDoc {
    /// 介绍（`OVERVIEW.md`，或与界面语言一致的 `OVERVIEW.zh-CN.md` 这类文件）。
    Overview,
    /// 说明文件（`README.md` 或 `README`）。
    Readme,
    /// 更新日志（`CHANGELOG.md`）。
    Changelog,
}

impl PluginDoc {
    /// 菜单项和按钮上的文字。
    pub fn label(self) -> &'static str {
        match self {
            PluginDoc::Overview => t!("settings-plugin-view-overview"),
            PluginDoc::Readme => t!("settings-plugin-view-readme"),
            PluginDoc::Changelog => t!("settings-plugin-view-changelog"),
        }
    }
}

/// 没有安装插件时「已安装」一组中的入门操作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluginStarter {
    /// 从官方插件仓库选择插件安装。
    Official,
    /// 浏览社区插件列表。
    Community,
}

impl PluginStarter {
    /// 行的名称。
    pub fn label(self) -> &'static str {
        match self {
            PluginStarter::Official => t!("settings-plugin-starter-official"),
            PluginStarter::Community => t!("settings-plugin-starter-community"),
        }
    }

    /// 名称下方的说明。
    pub fn description(self) -> &'static str {
        match self {
            PluginStarter::Official => t!("settings-plugin-starter-official-desc"),
            PluginStarter::Community => t!("settings-plugin-starter-community-desc"),
        }
    }

    /// 右侧按钮上的文字。
    pub fn button(self) -> &'static str {
        match self {
            PluginStarter::Official => t!("settings-plugin-starter-official-button"),
            PluginStarter::Community => t!("settings-plugin-starter-community-button"),
        }
    }
}

/// 说明按钮文字两侧的内边距。
const DOC_BUTTON_PAD: f32 = 12.0;

/// 相邻两个说明按钮之间的距离。
const DOC_BUTTON_GAP: f32 = 8.0;

/// 插件设置页标题行 `row` 中各说明按钮的矩形，按 `docs` 的顺序从左到右排列，右缘对齐 `right`。
///
/// 按钮宽度为 `measure` 量出的文字宽度加两侧内边距，在行中垂直居中。绘制和点击共用这份几何。
pub fn plugin_doc_buttons(
    row: Rect,
    right: f32,
    docs: &[PluginDoc],
    mut measure: impl FnMut(&str) -> f32,
) -> Vec<(PluginDoc, Rect)> {
    let y = (row.y + (row.h - SETTINGS_CONTROL_H) / 2.0).round();
    let mut x = right;
    let mut buttons: Vec<_> = (docs.iter().rev())
        .map(|&doc| {
            let w = (measure(doc.label()) + DOC_BUTTON_PAD * 2.0).ceil();
            x -= w;
            let rect = Rect::new(x, y, w, SETTINGS_CONTROL_H);
            x -= DOC_BUTTON_GAP;
            (doc, rect)
        })
        .collect();
    buttons.reverse();
    buttons
}

/// 插件列表行中「更新」按钮的矩形：右缘对齐 `right`，宽度为文字宽度 `text_w` 加两侧内边距，
/// 与开关所在的 `control` 垂直居中对齐。绘制和点击共用这份几何。
pub fn plugin_update_button(control: Rect, right: f32, text_w: f32) -> Rect {
    let w = (text_w + DOC_BUTTON_PAD * 2.0).ceil();
    let y = (control.y + (control.h - SETTINGS_CONTROL_H) / 2.0).round();
    Rect::new(right - w, y, w, SETTINGS_CONTROL_H)
}
