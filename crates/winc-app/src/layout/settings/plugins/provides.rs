//! 插件设置页「提供」一组的数据与排版：插件提供的各类贡献及插件启动的程序。

use super::*;

/// 名称一列最多占行宽的比例，其余留给内容。
const LABEL_SHARE: f32 = 0.34;

/// 名称一列与内容之间的间距（逻辑像素）。
const LABEL_GAP: f32 = 16.0;

/// 相邻两类贡献之间额外的行距（逻辑像素）。
pub(crate) const PROVIDES_GAP: f32 = 6.0;

/// 分列排开时相邻两列之间的间距（逻辑像素）。
const COLUMN_GAP: f32 = 24.0;

/// 分列排开时最多的列数。
const COLUMNS: usize = 4;

/// 「提供」一组中的一类贡献。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProvidesLine {
    /// 种类，如「命令」。
    pub(crate) label: String,
    /// 这一类的各项名称，不为空。
    pub(crate) items: Vec<String>,
}

/// 一类贡献中各项名称的排法。
pub(crate) enum ProvidesValue {
    /// 各项连成一行。
    Line(String),
    /// 一行放不下时分列排开：各项自上而下、从左到右排列，每列宽 `step`（含列间距）。
    Columns { rows: usize, step: f32 },
}

impl ProvidesValue {
    /// 返回所占的行数。
    pub(crate) fn rows(&self) -> usize {
        match self {
            ProvidesValue::Line(_) => 1,
            ProvidesValue::Columns { rows, .. } => *rows,
        }
    }

    /// 返回分列排开时一项的可用宽度。
    pub(crate) fn item_width(step: f32) -> f32 {
        (step - COLUMN_GAP).max(0.0)
    }
}

/// 「提供」一行的排版：名称一列的宽度与内容的左边缘，以及各类内容的排法。
pub(crate) struct ProvidesLayout {
    /// 名称一列的宽度（逻辑像素）。
    pub(crate) label_w: f32,
    /// 内容的左边缘相对名称一列左边缘的距离（逻辑像素）。
    pub(crate) value_dx: f32,
    /// 内容一列的宽度（逻辑像素）。
    pub(crate) value_w: f32,
    /// 各类内容的排法，与 [`ProvidesLine`] 一一对应。
    pub(crate) values: Vec<ProvidesValue>,
}

impl ProvidesLayout {
    /// 返回整行的高度：相邻两类之间留 [`PROVIDES_GAP`]，上下各留 8 逻辑像素。
    pub(crate) fn height(&self) -> f32 {
        let lines: usize = self.values.iter().map(ProvidesValue::rows).sum();
        let gaps = self.values.len().saturating_sub(1);
        lines as f32 * SETTINGS_DESC_LINE + gaps as f32 * PROVIDES_GAP + 16.0
    }
}

/// 按行 `row` 的宽度排版 `lines`，`measure` 量出小字号文字的宽度，与绘制时相同。
pub(crate) fn provides_layout(
    row: Rect,
    lines: &[ProvidesLine],
    mut measure: impl FnMut(&str) -> f32,
) -> ProvidesLayout {
    let room = (row.w - SETTINGS_INSET * 2.0).max(0.0);
    let widest = (lines.iter())
        .map(|line| measure(&line.label))
        .fold(0.0, f32::max);
    let label_w = widest.min(room * LABEL_SHARE).ceil();
    let value_dx = label_w + LABEL_GAP;
    let value_w = (room - value_dx).max(0.0);
    let values = (lines.iter())
        .map(|line| {
            let joined = line.items.join(t!("settings-list-separator"));
            if line.items.len() < 2 || measure(&joined) <= value_w {
                return ProvidesValue::Line(joined);
            }
            let widest = (line.items.iter())
                .map(|item| measure(item))
                .fold(0.0, f32::max);
            let fit = ((value_w + COLUMN_GAP) / (widest + COLUMN_GAP)).floor() as usize;
            let columns = fit.clamp(1, COLUMNS).min(line.items.len());
            ProvidesValue::Columns {
                rows: line.items.len().div_ceil(columns),
                step: (value_w + COLUMN_GAP) / columns as f32,
            }
        })
        .collect();
    ProvidesLayout {
        label_w,
        value_dx,
        value_w,
        values,
    }
}

impl Listed {
    /// 返回插件设置页的「提供」一组，插件清单无法读取时为 `None`。
    pub(super) fn plugin_provides_section(&self, plugin: usize) -> Option<Section> {
        self.plugin_provides
            .get(plugin)
            .filter(|lines| !lines.is_empty())?;
        Some(Section {
            title: Some(t!("settings-plugin-provides")),
            items: vec![Setting::PluginProvides(plugin)],
        })
    }

    /// 返回「提供」一行的高度。
    pub(super) fn plugin_provides_height(
        &self,
        plugin: usize,
        row: Rect,
        measure: &mut dyn FnMut(&str, SettingsText) -> f32,
    ) -> Option<f32> {
        let lines = self.plugin_provides.get(plugin)?;
        let layout = provides_layout(row, lines, |text| measure(text, SettingsText::Description));
        Some(layout.height())
    }
}
