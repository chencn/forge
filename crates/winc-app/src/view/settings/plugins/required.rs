//! 插件设置页「需要的程序」一组的绘制。

use cpui_render::{Font, Frame, Rect};
use winc_i18n::t;

use crate::app::App;
use crate::layout::{RequiredParts, RequiredStatus, SettingRow, SettingsPart, plugin_detail_lines};
use crate::theme::*;
use crate::view::{ellipsize, ui_text, ui_text_small};

/// 绘制「需要的程序」一行：左侧是程序名或路径，右侧是查找结果，找不到时结果左侧依次是
/// 「安装」（有可运行的安装命令）和「安装方法…」链接（有地址），悬停时加下划线。有说明时写在
/// 名称下方，按行宽折行。
pub(super) fn draw_required(app: &App, frame: &mut Frame<'_>, row: &SettingRow, clip: Rect) {
    let Some(item) = app.settings.listed.plugin_required_row(row.setting) else {
        return;
    };
    let p = &*app.palette;
    let small = Font::ui(app.fonts.ui_small);
    let parts = RequiredParts::new(row.row, item, |text| frame.measure(small, text));
    let color = match item.status {
        RequiredStatus::Found => p.git_added,
        RequiredStatus::Missing => p.warning,
        RequiredStatus::Checking | RequiredStatus::Unknown => p.text_dim,
    };
    let status = item.status.label();
    if item.status == RequiredStatus::Found {
        let dot = Rect::new(
            parts.status.x - 10.0,
            parts.line.y + (parts.line.h - 5.0) / 2.0,
            5.0,
            5.0,
        );
        frame.rect_clipped(dot, 2.5, color, clip);
    }
    ui_text_small(frame, app, parts.status.x, parts.line, status, color, clip);
    if let Some(install) = parts.install {
        let label = t!("settings-plugin-required-install");
        let end = ui_text_small(frame, app, install.x, install, label, p.accent, clip);
        if app.settings.hover == Some(SettingsPart::RequiredInstall(row.setting)) {
            let underline = Rect::new(
                install.x,
                (install.bottom() - 4.0).round(),
                end - install.x,
                1.0,
            );
            frame.rect_clipped(underline, 0.0, p.accent, clip);
        }
    }
    if let Some(link) = parts.link {
        let label = t!("format-install-link");
        let end = ui_text_small(frame, app, link.x, link, label, p.accent, clip);
        if app.settings.hover == Some(SettingsPart::Link(row.setting)) {
            let underline = Rect::new(link.x, (link.bottom() - 4.0).round(), end - link.x, 1.0);
            frame.rect_clipped(underline, 0.0, p.accent, clip);
        }
    }
    let left = row.row.x + SETTINGS_INSET;
    let status_pad = if item.status == RequiredStatus::Found {
        16.0
    } else {
        10.0
    };
    let right = parts.link.or(parts.install).unwrap_or(parts.status).x - status_pad;
    let name = ellipsize(frame, &item.name, app.fonts.ui, (right - left).max(0.0));
    ui_text(frame, app, left, parts.line, &name, p.text, clip);
    let Some(message) = item.description() else {
        return;
    };
    let lines = plugin_detail_lines(row.row, &message, |text| frame.measure(small, text));
    let mut line = parts.message;
    for text in lines {
        ui_text_small(
            frame,
            app,
            line.x,
            line,
            text,
            p.text_muted,
            line.intersect(clip),
        );
        line.y += SETTINGS_DESC_LINE;
    }
}
