//! 插件设置页「需要的程序」一组的布局数据和几何。

use super::*;

/// 查找结果与「安装方法…」链接之间的间距（逻辑像素）。
const REQUIRED_GAP: f32 = 12.0;
/// 链接的高度，与设置说明的一行相同（逻辑像素）。
const REQUIRED_LINK_H: f32 = 20.0;

/// 插件设置页「需要的程序」一组列出的行。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct RequiredListed {
    /// 所属插件的序号。
    pub(crate) plugin: usize,
    /// 插件和各命令需要的程序，同一程序只列一次。
    pub(crate) rows: Vec<RequiredRow>,
}

/// 「需要的程序」一组中的一行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RequiredRow {
    /// 查找的程序名或文件路径。
    pub(crate) name: String,
    /// 程序取自插件设置时说明是哪个设置，设置为空时说明查找的是后备程序。
    pub(crate) setting: Option<String>,
    /// 插件清单中的说明，已翻译。
    pub(crate) message: Option<String>,
    /// 安装或帮助页面的 `https://` 地址。
    pub(crate) url: Option<String>,
    /// 安装该程序的命令的完整标识，命令存在时有。
    pub(crate) install: Option<String>,
    /// 查找的结果。
    pub(crate) status: RequiredStatus,
}

/// 查找一项需要的程序的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RequiredStatus {
    /// 正在后台查找。
    Checking,
    /// 找到了程序或文件。
    Found,
    /// 确认找不到。
    Missing,
    /// 无法查询，例如远端主机没有应答。
    Unknown,
}

impl RequiredRow {
    /// 是否找不到程序或无法查找：只在这时显示清单中的说明和「安装方法…」链接。
    fn unresolved(&self) -> bool {
        matches!(
            self.status,
            RequiredStatus::Missing | RequiredStatus::Unknown
        )
    }

    /// 名称下方的说明：程序取自的设置，找不到或无法查找时接上清单中的说明。都没有时为 `None`。
    pub(crate) fn description(&self) -> Option<String> {
        let message = self.message.as_deref().filter(|_| self.unresolved());
        match (self.setting.as_deref(), message) {
            (Some(setting), Some(message)) => Some(format!("{setting} · {message}")),
            (Some(text), None) | (None, Some(text)) => Some(text.to_owned()),
            (None, None) => None,
        }
    }

    /// 「安装方法…」链接打开的地址，只在找不到或无法查找时有。
    pub(crate) fn link(&self) -> Option<&str> {
        self.url.as_deref().filter(|_| self.unresolved())
    }

    /// 「安装」运行的命令的完整标识，只在确认找不到时有。
    pub(crate) fn installable(&self) -> Option<&str> {
        self.install
            .as_deref()
            .filter(|_| self.status == RequiredStatus::Missing)
    }
}

impl RequiredStatus {
    /// 行末显示的文字。
    pub(crate) fn label(self) -> &'static str {
        match self {
            RequiredStatus::Checking => t!("settings-plugin-required-checking"),
            RequiredStatus::Found => t!("settings-plugin-required-found"),
            RequiredStatus::Missing => t!("settings-plugin-required-not-found"),
            RequiredStatus::Unknown => t!("settings-plugin-required-unknown"),
        }
    }
}

/// 「需要的程序」一行各部分的位置，绘制和点击共用。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct RequiredParts {
    /// 程序名所在的一行，右侧是查找结果和链接。
    pub(crate) line: Rect,
    /// 查找结果的文字，靠右。
    pub(crate) status: Rect,
    /// 「安装」，在查找结果左侧，在 `line` 中垂直居中，没有可运行的安装命令时为 `None`。
    pub(crate) install: Option<Rect>,
    /// 「安装方法…」链接，在「安装」或查找结果左侧，在 `line` 中垂直居中，没有地址时为 `None`。
    pub(crate) link: Option<Rect>,
    /// 说明的第一行，其后各行依次下移 [`SETTINGS_DESC_LINE`]。
    pub(crate) message: Rect,
}

impl RequiredParts {
    /// 按行 `row` 和它的内容 `item` 计算各部分的位置，`measure` 量界面小字号文字的宽度。
    pub(crate) fn new(row: Rect, item: &RequiredRow, mut measure: impl FnMut(&str) -> f32) -> Self {
        // 有说明时与其他两行高的设置行相同：名称在上，说明在下。
        let line = if item.description().is_some() {
            Rect::new(row.x, row.y + 5.0, row.w, 26.0)
        } else {
            row
        };
        let right = row.right() - SETTINGS_INSET;
        let status_w = measure(item.status.label());
        let status = Rect::new(right - status_w, line.y, status_w, line.h);
        let y = line.y + (line.h - REQUIRED_LINK_H) / 2.0;
        let install = item.installable().map(|_| {
            let w = measure(t!("settings-plugin-required-install"));
            Rect::new(status.x - REQUIRED_GAP - w, y, w, REQUIRED_LINK_H)
        });
        let link = item.link().map(|_| {
            let w = measure(t!("format-install-link"));
            let left = install.unwrap_or(status).x;
            Rect::new(left - REQUIRED_GAP - w, y, w, REQUIRED_LINK_H)
        });
        let message = Rect::new(
            row.x + SETTINGS_INSET,
            line.bottom() - 2.0,
            (row.w - SETTINGS_INSET * 2.0).max(0.0),
            SETTINGS_DESC_LINE,
        );
        Self {
            line,
            status,
            install,
            link,
            message,
        }
    }
}

impl Listed {
    /// 返回插件 `plugin` 的设置页中「需要的程序」一组，插件不需要程序时返回 `None`。
    pub(super) fn plugin_required_section(&self, plugin: usize) -> Option<Section> {
        let listed = (self.plugin_required.as_ref())
            .filter(|listed| listed.plugin == plugin && !listed.rows.is_empty())?;
        Some(Section {
            title: Some(t!("settings-plugin-required")),
            items: (0..listed.rows.len())
                .map(|index| Setting::PluginRequired(plugin, index))
                .collect(),
        })
    }

    /// 返回「需要的程序」一组中 `setting` 一行的内容。
    pub(crate) fn plugin_required_row(&self, setting: Setting) -> Option<&RequiredRow> {
        let Setting::PluginRequired(plugin, index) = setting else {
            return None;
        };
        let listed = self.plugin_required.as_ref()?;
        (listed.plugin == plugin).then(|| listed.rows.get(index))?
    }

    /// 返回「需要的程序」一组中 `setting` 一行的高度：有说明时按说明折成的行数加高。
    pub(super) fn plugin_required_height(
        &self,
        setting: Setting,
        row: Rect,
        measure: &mut dyn FnMut(&str, SettingsText) -> f32,
    ) -> Option<f32> {
        let item = self.plugin_required_row(setting)?;
        let Some(text) = item.description() else {
            return Some(SETTINGS_ROW);
        };
        let lines =
            plugin_detail_lines(row, &text, |line| measure(line, SettingsText::Description));
        Some(SETTINGS_ROW_TALL + lines.len().saturating_sub(1) as f32 * SETTINGS_DESC_LINE)
    }
}
