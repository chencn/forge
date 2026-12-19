//! 插件设置页「按钮与命令」一组的绘制：标题与右侧的显示状态，下方是种类和原因。

use super::*;
use crate::layout::shown_lines;

/// 绘制「按钮与命令」第 `index` 行。插件未开启时不画右侧的状态。
pub(super) fn draw_shown(
    app: &App,
    frame: &mut Frame<'_>,
    row: &SettingRow,
    index: usize,
    clip: Rect,
) {
    let Some(line) = app.settings.listed.plugin_shown_line(index) else {
        return;
    };
    let p = &*app.palette;
    let x = row.row.x + SETTINGS_INSET;
    let right = row.row.right() - SETTINGS_INSET;
    let (top, bottom) = two_lines(Rect {
        h: SETTINGS_ROW_TALL,
        ..row.row
    });
    let small = Font::ui(app.fonts.ui_small);
    let mut title_right = right;
    if let Some(shown) = line.shown {
        let (state, color) = match shown {
            true => (t!("settings-plugin-shown-yes"), p.text_muted),
            false => (t!("settings-plugin-shown-no"), p.text_dim),
        };
        title_right = right - frame.measure(small, state);
        ui_text_small(frame, app, title_right, top, state, color, clip);
        title_right -= 16.0;
    }
    let title = ellipsize(frame, &line.title, app.fonts.ui, (title_right - x).max(0.0));
    ui_text(frame, app, x, top, &title, p.text, clip);
    let subtitle = line.subtitle();
    let lines = shown_lines(row.row, &subtitle, |text| frame.measure(small, text));
    for (i, text) in lines.into_iter().enumerate() {
        let at = Rect::new(
            x,
            bottom.y + i as f32 * SETTINGS_DESC_LINE,
            right - x,
            bottom.h,
        );
        ui_text_small(frame, app, x, at, text, p.text_muted, clip);
    }
}
