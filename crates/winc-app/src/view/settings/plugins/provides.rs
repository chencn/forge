//! 插件设置页「提供」一组的绘制：左列为贡献的种类，右列为各项名称，一行放不下时分列排开。

use super::*;
use crate::layout::{PROVIDES_GAP, ProvidesValue, provides_layout};

/// 绘制插件 `plugin` 的「提供」一行，排版与布局计算行高时相同。
pub(super) fn draw_provides(
    app: &App,
    frame: &mut Frame<'_>,
    row: &SettingRow,
    plugin: usize,
    clip: Rect,
) {
    let Some(lines) = app.settings.listed.plugin_provides.get(plugin) else {
        return;
    };
    let p = &*app.palette;
    let size = app.fonts.ui_small;
    let layout = provides_layout(row.row, lines, |text| frame.measure(Font::ui(size), text));
    let x = row.row.x + SETTINGS_INSET;
    let value_x = x + layout.value_dx;
    let mut line = Rect::new(x, row.row.y + 8.0, layout.label_w, SETTINGS_DESC_LINE);
    for (item, value) in lines.iter().zip(&layout.values) {
        let label = ellipsize(frame, &item.label, size, layout.label_w);
        ui_text_small(frame, app, x, line, &label, p.text, line.intersect(clip));
        match value {
            ProvidesValue::Line(text) => {
                let text = ellipsize(frame, text, size, layout.value_w);
                ui_text_small(frame, app, value_x, line, &text, p.text_muted, clip);
            }
            ProvidesValue::Columns { rows, step } => {
                let width = ProvidesValue::item_width(*step);
                for (index, name) in item.items.iter().enumerate() {
                    let cell = Rect {
                        y: line.y + (index % rows) as f32 * SETTINGS_DESC_LINE,
                        ..line
                    };
                    let cell_x = value_x + (index / rows) as f32 * step;
                    let name = ellipsize(frame, name, size, width);
                    ui_text_small(frame, app, cell_x, cell, &name, p.text_muted, clip);
                }
            }
        }
        line.y += value.rows() as f32 * SETTINGS_DESC_LINE + PROVIDES_GAP;
    }
}
