//! 插件设置页「后台命令」一组的绘制：正在运行的命令带「停止」按钮，输出记录带「查看」按钮。

use super::*;

/// 绘制名称、下方的说明和右侧的按钮，按钮在 `enabled` 为假时变淡。
fn draw_row(
    app: &App,
    frame: &mut Frame<'_>,
    row: &SettingRow,
    (name, detail): (&str, &str),
    (button, enabled): (&str, bool),
    clip: Rect,
) {
    let p = &*app.palette;
    let x = row.row.x + SETTINGS_INSET;
    let (top, bottom) = two_lines(Rect {
        h: SETTINGS_ROW_TALL,
        ..row.row
    });
    let room = description_room(row.row, row.control);
    let name = ellipsize(frame, name, app.fonts.ui, room);
    ui_text(frame, app, x, top, &name, p.text, clip);
    let detail = ellipsize(frame, detail, app.fonts.ui_small, room);
    ui_text_small(frame, app, x, bottom, &detail, p.text_muted, clip);
    let hovered = enabled && app.settings.hover == Some(SettingsPart::Action(row.setting));
    let role = ButtonRole::Normal;
    draw_action_button(app, frame, row.control, button, role, enabled, hovered);
}

/// 绘制插件 `plugin` 正在运行的运行 `run` 及其「停止」按钮。声明在终端中运行的命令说明它因终端
/// 模块关闭而在后台运行。
pub(super) fn draw_run(
    app: &App,
    frame: &mut Frame<'_>,
    row: &SettingRow,
    (plugin, run): (usize, u64),
    clip: Rect,
) {
    if let Some((_, title, terminal)) = app.settings.listed.plugin_run(plugin, run) {
        let detail = match terminal {
            true => t!("settings-plugin-run-terminal-off"),
            false => t!("settings-plugin-run-running"),
        };
        let text = (title.as_str(), detail);
        let button = (t!("settings-plugin-run-stop"), true);
        draw_row(app, frame, row, text, button, clip);
    }
}

/// 绘制插件 `plugin` 的输出记录一行：本窗口记录了几次运行，以及「查看」按钮。
pub(super) fn draw_log(
    app: &App,
    frame: &mut Frame<'_>,
    row: &SettingRow,
    plugin: usize,
    clip: Rect,
) {
    let count = app.settings.listed.plugin_logged(plugin);
    let detail = match count {
        0 => t!("settings-plugin-log-empty").to_owned(),
        count => t!("settings-plugin-log-runs", count = count),
    };
    let text = (t!("settings-plugin-log"), detail.as_str());
    let button = (t!("settings-plugin-log-show"), count > 0);
    draw_row(app, frame, row, text, button, clip);
}
