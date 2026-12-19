//! 已安装插件、插件设置和社区插件列表的绘制。

mod markdown;
mod marketplace;
mod provides;
mod required;
mod runs;
mod shown;

use cpui_render::{Font, Frame, Rect};
use winc_i18n::t;

use super::{center, draw_button, draw_search_box, draw_switch, label, outline, two_lines};
use crate::app::{App, Focus, MenuButton};
use crate::icons;
use crate::layout::{
    CommunityView, PluginStarter, Setting, SettingRow, SettingsLayout, SettingsPart,
    description_room, plugin_check_rect, plugin_detail_lines, plugin_doc_buttons,
    plugin_header_menu_rect, plugin_row_menu_rect, plugin_search_rect,
};
use crate::theme::*;
use crate::view::{ButtonRole, draw_action_button, ellipsize, ui_text, ui_text_small};

pub(crate) use markdown::CachedMdLayout;
pub(super) use marketplace::{draw_split_body, draw_tab_bar};

/// 绘制插件专用行，返回是否已由本函数处理。多选设置只由本函数绘制勾选框，名称与说明仍按普通
/// 设置行绘制，因此返回 `false`。
pub(super) fn draw_plugin_row(
    app: &mut App,
    frame: &mut Frame<'_>,
    row: &SettingRow,
    clip: Rect,
) -> bool {
    match row.setting {
        Setting::Plugin(index) => draw_plugin(app, frame, row, index, clip),
        Setting::PluginHeader(index) => draw_plugin_header(app, frame, row, index, clip),
        Setting::PluginsEmpty => {
            let text = if app.settings.listed.plugin_filter.is_empty() {
                app.plugin_catalog_problem()
                    .unwrap_or_else(|| row.setting.label())
            } else {
                t!("settings-plugin-no-matches")
            };
            draw_muted(app, frame, row.row.inset(SETTINGS_INSET, 0.0), text, clip);
        }
        Setting::PluginGlobalScope
        | Setting::PluginProject
        | Setting::PluginKeysNote(_)
        | Setting::PluginShownNote => {
            if let Some(text) = app.settings.listed.plugin_note(row.setting) {
                draw_details(app, frame, row.row, text, app.palette.text_muted, clip);
            }
        }
        Setting::PluginKey(..) => draw_plugin_key(app, frame, row, clip),
        Setting::PluginProblem(plugin, index) => {
            if let Some(text) = app
                .settings
                .listed
                .plugin_details_page
                .get(plugin)
                .and_then(|info| info.problems.get(index))
            {
                draw_details(app, frame, row.row, text, app.palette.warning, clip);
            }
        }
        Setting::PluginRequired(..) => required::draw_required(app, frame, row, clip),
        Setting::PluginProvides(index) => provides::draw_provides(app, frame, row, index, clip),
        Setting::PluginRun(plugin, run) => runs::draw_run(app, frame, row, (plugin, run), clip),
        Setting::PluginLog(plugin) => runs::draw_log(app, frame, row, plugin, clip),
        Setting::PluginShown(_, index) => shown::draw_shown(app, frame, row, index, clip),
        Setting::PluginDetails(index) => {
            if let Some(text) = app.settings.listed.plugin_detail_text.get(index) {
                draw_details(app, frame, row.row, text, app.palette.text_muted, clip);
            }
        }
        Setting::PluginUpdateAll => draw_update_all_row(app, frame, row, clip),
        Setting::CommunityRefresh => draw_community_refresh(app, frame, row, clip),
        Setting::CommunityStatus => {
            draw_status_row(app, frame, row, clip);
        }
        Setting::CommunityLoad => {
            let x = row.row.x + SETTINGS_INSET;
            let room = description_room(row.row, row.control);
            let prompt = ellipsize(
                frame,
                t!("settings-plugin-starter-community-desc"),
                app.fonts.ui_small,
                room,
            );
            ui_text_small(
                frame,
                app,
                x,
                row.row,
                &prompt,
                app.palette.text_muted,
                clip,
            );
            draw_action_button(
                app,
                frame,
                row.control,
                row.setting.label(),
                ButtonRole::Normal,
                true,
                app.settings.hover == Some(SettingsPart::Action(row.setting)),
            );
        }
        Setting::CommunityRetry => {
            draw_retry_row(app, frame, row, clip);
        }
        Setting::CommunityPlugin(_) => {}
        Setting::PluginStarter(starter) => draw_starter(app, frame, row, starter, clip),
        Setting::PluginRememberedEmpty(_) => {
            draw_remembered_empty(app, frame, row, clip);
        }
        Setting::PluginRememberedValue(plugin, index) => {
            draw_remembered_value(app, frame, row, plugin, index, clip);
        }
        Setting::PluginValue(_, _, winc_config::plugin::SettingType::Flags) => {
            draw_plugin_checks(app, frame, row, clip);
            return false;
        }
        _ => return false,
    }
    true
}

/// 绘制插件多选设置右侧的一列勾选框。用键盘选中这一行时，在焦点所在选项的勾选框外画细线。
fn draw_plugin_checks(app: &App, frame: &mut Frame<'_>, row: &SettingRow, clip: Rect) {
    let checks = app.plugin_checks(row.setting);
    let focused = (app.settings.keyboard
        && app.settings.selected == row.setting
        && matches!(app.focus, Focus::Settings | Focus::Setting))
    .then(|| app.plugin_check_focus());
    let clip = clip.intersect(row.row);
    frame.within(clip, |frame| {
        for (index, (label, on)) in checks.iter().enumerate() {
            let rect = plugin_check_rect(row.control, index);
            let text = ellipsize(frame, label, app.fonts.ui, (rect.w - 20.0).max(0.0));
            crate::view::draw_check_option(app, frame, rect, &text, *on);
            if focused == Some(index) {
                let cy = rect.y + rect.h / 2.0;
                let ring = Rect::new(rect.x - 1.0, cy - 7.0, 14.0, 14.0).inset(-2.0, -2.0);
                outline(frame, app.palette.accent, ring, 5.0, clip);
            }
        }
    });
}

/// 绘制插件筛选框和添加按钮，返回输入框内光标的位置。
pub(super) fn draw_toolbar(
    app: &mut App,
    frame: &mut Frame<'_>,
    row: &SettingRow,
    clip: Rect,
) -> Option<Rect> {
    let focused = app.focus == Focus::PluginSearch;
    let area = draw_search_box(
        app,
        frame,
        plugin_search_rect(row),
        app.palette.editor_bg,
        focused,
    );
    let mut field = std::mem::take(&mut app.settings.plugin_query);
    let caret = crate::view::draw_form_field(
        app,
        frame,
        area,
        &mut field,
        t!("settings-plugin-search"),
        focused,
    );
    app.settings.plugin_query = field;

    let p = &*app.palette;
    let rect = row.control;
    let hovered = app.settings.hover == Some(SettingsPart::Action(row.setting));
    let open = app.overlays.menu_button == Some(MenuButton::AddPlugin);
    let fill = if hovered || open {
        p.selected_inactive
    } else {
        p.hover
    };
    frame.rect_clipped(rect, RADIUS_ROW, fill, clip);
    if app.settings.keyboard && app.settings.selected == row.setting && app.focus == Focus::Settings
    {
        outline(frame, p.accent, rect, RADIUS_ROW, clip);
    }
    let text = ellipsize(
        frame,
        row.setting.label(),
        app.fonts.ui,
        (rect.w - 30.0).max(0.0),
    );
    let text_w = frame.measure(Font::ui(app.fonts.ui), &text);
    let x = (center(rect).0 - (text_w + 14.0) / 2.0).round();
    ui_text(frame, app, x, rect, &text, p.text, clip.intersect(rect));
    icons::chevron(
        frame,
        (x + text_w + 10.0, center(rect).1),
        6.5,
        icons::Direction::Down,
        p.text_muted,
        clip.intersect(rect),
    );
    caret
}

pub(super) fn draw_breadcrumb(
    app: &App,
    frame: &mut Frame<'_>,
    layout: &SettingsLayout,
    back: Rect,
) {
    let p = &*app.palette;
    let header = layout.header;
    let clip = SettingsLayout::breadcrumb_clip(header, layout.close);
    let focused = app.settings.keyboard
        && app.focus == Focus::Settings
        && app.settings.selected == Setting::PluginBreadcrumb;
    let hovered = app.settings.hover == Some(SettingsPart::PluginBack);
    draw_button(frame, p, back, clip, hovered, false);
    if focused {
        outline(frame, p.accent, back, RADIUS_ROW, clip);
    }
    ui_text(
        frame,
        app,
        back.x + 4.0,
        header,
        layout.page.title(),
        p.accent,
        back,
    );
    let arrow = (back.right() + 6.0, header.y + header.h / 2.0);
    icons::chevron(frame, arrow, 6.5, icons::Direction::Right, p.text_dim, clip);
    if let Some((name, _)) = app
        .settings
        .listed
        .plugin_page
        .and_then(|index| app.plugin_row(index))
    {
        let left = arrow.0 + 10.0;
        let text = ellipsize(
            frame,
            name,
            app.fonts.ui,
            (clip.right() - left - 4.0).max(0.0),
        );
        ui_text(frame, app, left, header, &text, p.text, clip);
    }
}

fn draw_plugin(app: &App, frame: &mut Frame<'_>, row: &SettingRow, index: usize, clip: Rect) {
    let Some((name, warning)) = app.plugin_row(index) else {
        return;
    };
    let detail = app
        .settings
        .listed
        .plugin_details
        .get(index)
        .map_or("", String::as_str);
    let p = &app.palette;
    let x = row.row.x + SETTINGS_INSET;
    let (top, bottom) = two_lines(Rect {
        h: SETTINGS_ROW_TALL,
        ..row.row
    });
    let font = Font::ui(app.fonts.ui);
    let update = app.plugin_update_rect(row, index, |text| frame.measure(font, text));
    let room = description_room(row.row, update.unwrap_or(row.control));
    if let Some(rect) = update {
        let hovered = app.settings.hover == Some(SettingsPart::PluginUpdate(index));
        let text = t!("settings-plugin-update");
        let fill = p.accent.alpha(if hovered { 0.22 } else { 0.14 });
        frame.rect_clipped(rect, RADIUS_ROW, fill, clip);
        let tw = frame.measure(Font::ui(app.fonts.ui), text);
        let tx = (center(rect).0 - tw / 2.0).round();
        ui_text(frame, app, tx, rect, text, p.accent, clip.intersect(rect));
    }
    let name = ellipsize(frame, name, app.fonts.ui, room);
    ui_text(frame, app, x, top, &name, p.text, clip);
    let color = if warning { p.warning } else { p.text_muted };
    let lines = crate::layout::wrap_text(detail, room, |s| {
        frame.measure(Font::ui(app.fonts.ui_small), s)
    });
    for (i, line) in lines.into_iter().enumerate() {
        let at = Rect::new(x, bottom.y + i as f32 * SETTINGS_DESC_LINE, room, bottom.h);
        // 单独绘制分隔点，使它不受相邻文字的字形影响；含版本升级箭头（→）的片段用强调色突出。
        let mut left = x;
        for piece in line.split_inclusive('·') {
            if let Some(text) = piece.strip_suffix('·') {
                let ink = if !warning && text.contains('→') {
                    p.accent
                } else {
                    color
                };
                left = ui_text_small(frame, app, left, at, text, ink, clip);
                left = ui_text_small(frame, app, left, at, "·", color, clip);
            } else {
                let ink = if !warning && piece.contains('→') {
                    p.accent
                } else {
                    color
                };
                ui_text_small(frame, app, left, at, piece, ink, clip);
            }
        }
    }
    if app.plugin_has_switch(index) {
        draw_switch(app, frame, row, clip);
    }
    draw_plugin_menu(app, frame, index, plugin_row_menu_rect(row), clip);
}

/// 绘制没有安装插件时的一个入门操作：名称、说明与右侧的按钮。
fn draw_starter(
    app: &App,
    frame: &mut Frame<'_>,
    row: &SettingRow,
    starter: PluginStarter,
    clip: Rect,
) {
    let p = &*app.palette;
    let x = row.row.x + SETTINGS_INSET;
    let (top, bottom) = two_lines(Rect {
        h: SETTINGS_ROW_TALL,
        ..row.row
    });
    let room = description_room(row.row, row.control);
    let name = ellipsize(frame, starter.label(), app.fonts.ui, room);
    ui_text(frame, app, x, top, &name, p.text, clip);
    let small = Font::ui(app.fonts.ui_small);
    let lines = crate::layout::wrap_text(starter.description(), room, |s| frame.measure(small, s));
    for (i, line) in lines.into_iter().enumerate() {
        let at = Rect::new(x, bottom.y + i as f32 * SETTINGS_DESC_LINE, room, bottom.h);
        ui_text_small(frame, app, x, at, line, p.text_muted, clip);
    }
    let hovered = app.settings.hover == Some(SettingsPart::Action(row.setting));
    let role = ButtonRole::Normal;
    draw_action_button(
        app,
        frame,
        row.control,
        starter.button(),
        role,
        true,
        hovered,
    );
}

/// 绘制插件列表顶部的可用更新数与「全部更新」按钮。
fn draw_update_all_row(app: &App, frame: &mut Frame<'_>, row: &SettingRow, clip: Rect) {
    let p = &*app.palette;
    frame.rect_clipped(row.row, RADIUS_CARD, p.accent.alpha(0.08), clip);
    let count = app.settings.listed.plugin_update_count();
    let x = row.row.x + SETTINGS_INSET;
    let dot = Rect::new(x, row.row.y + (row.row.h - 6.0) / 2.0, 6.0, 6.0);
    frame.rect_clipped(dot, 3.0, p.accent, clip);
    let text_x = x + 14.0;
    let room = (row.control.x - 12.0 - text_x).max(0.0);
    let text = t!("settings-plugin-updates-available", count = count);
    let text = ellipsize(frame, &text, app.fonts.ui, room);
    ui_text(frame, app, text_x, row.row, &text, p.text, clip);
    let enabled = !app.plugin_update_all_running();
    let hovered = enabled && app.settings.hover == Some(SettingsPart::Action(row.setting));
    draw_action_button(
        app,
        frame,
        row.control,
        t!("settings-plugin-update-all"),
        ButtonRole::Primary,
        enabled,
        hovered,
    );
}

fn draw_plugin_menu(app: &App, frame: &mut Frame<'_>, index: usize, rect: Rect, clip: Rect) {
    let p = &*app.palette;
    let part = SettingsPart::PluginMenu(index);
    let hovered = app.settings.hover == Some(part);
    let focused = app.settings.keyboard
        && app.focus == Focus::Settings
        && app.settings.selected == Setting::PluginActions(index);
    let open = app.overlays.menu_button == Some(MenuButton::PluginMenu(index));
    let pressed = app.pointer.settings_plugin_pressed == Some(part) && hovered;
    draw_button(frame, p, rect, clip, hovered, pressed || open);
    if focused {
        outline(frame, p.accent, rect, RADIUS_ROW, clip);
    }
    let color = if hovered || focused || open {
        p.text
    } else {
        p.text_muted
    };
    icons::more(frame, center(rect), color, clip);
}

fn draw_plugin_header(
    app: &App,
    frame: &mut Frame<'_>,
    row: &SettingRow,
    index: usize,
    clip: Rect,
) {
    let Some((name, warning)) = app.plugin_row(index) else {
        return;
    };
    let Some(info) = app.settings.listed.plugin_details_page.get(index) else {
        return;
    };
    let p = &*app.palette;
    let x = row.row.x + SETTINGS_INSET;
    let font = Font::ui(app.fonts.ui);
    let right = app.plugin_doc_right(row);
    let buttons = plugin_doc_buttons(row.row, right, &info.docs, |text| frame.measure(font, text));
    for &(kind, rect) in &buttons {
        let hovered = app.settings.hover == Some(SettingsPart::PluginDoc(index, kind));
        let label = kind.label();
        draw_action_button(app, frame, rect, label, ButtonRole::Normal, true, hovered);
    }
    let menu = plugin_header_menu_rect(row);
    let edge = buttons.first().map_or(row.control, |&(_, rect)| rect);
    let room = description_room(row.row, edge);
    let (top, bottom) = two_lines(Rect {
        y: row.row.y + 4.0,
        ..row.row
    });
    let name_size = app.fonts.ui + 3.0;
    let name = ellipsize(frame, name, name_size, room);
    label(frame, app, name_size, (x, top), &name, p.text, clip);

    let font = app.fonts.ui_small;
    let mut left = x;
    for text in [
        Some(info.status.as_str()),
        info.version.as_deref(),
        info.id.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        if left >= x + room {
            break;
        }
        // 分隔与已安装插件行的说明相同：点的两侧各一个空格。
        if left != x {
            for piece in [" ", "·", " "] {
                left = ui_text_small(frame, app, left, bottom, piece, p.text_muted, clip);
            }
        }
        let color = if warning && text == info.status {
            p.warning
        } else {
            p.text_muted
        };
        let text = ellipsize(frame, text, font, (x + room - left).max(0.0));
        left = ui_text_small(frame, app, left, bottom, &text, color, clip);
    }
    if app.plugin_has_switch(index) {
        draw_switch(app, frame, row, clip);
    }
    draw_plugin_menu(app, frame, index, menu, clip);
}

fn draw_muted(app: &App, frame: &mut Frame<'_>, row: Rect, text: &str, clip: Rect) {
    let text = ellipsize(frame, text, app.fonts.ui_small, row.w);
    ui_text_small(frame, app, row.x, row, &text, app.palette.text_muted, clip);
}

fn draw_details(
    app: &App,
    frame: &mut Frame<'_>,
    row: Rect,
    text: &str,
    color: cpui_render::Color,
    clip: Rect,
) {
    let lines = plugin_detail_lines(row, text, |text| {
        frame.measure(Font::ui(app.fonts.ui_small), text)
    });
    let mut line = Rect::new(
        row.x + SETTINGS_INSET,
        row.y + 8.0,
        (row.w - SETTINGS_INSET * 2.0).max(0.0),
        SETTINGS_DESC_LINE,
    );
    for text in lines {
        ui_text_small(frame, app, line.x, line, text, color, line.intersect(clip));
        line.y += SETTINGS_DESC_LINE;
    }
}

fn draw_community_refresh(app: &App, frame: &mut Frame<'_>, row: &SettingRow, clip: Rect) {
    let p = &*app.palette;
    let loading = app.community_loading();
    let enabled = !loading;
    let hovered = enabled && app.settings.hover == Some(SettingsPart::Action(row.setting));
    let color = if enabled { p.text_muted } else { p.text_dim };
    draw_button(frame, p, row.control, clip, hovered, false);
    if loading {
        icons::refresh_turned(frame, center(row.control), icons::spin_turn(), color, clip);
    } else {
        icons::refresh(frame, center(row.control), color, clip);
    }
}

fn draw_status_row(app: &App, frame: &mut Frame<'_>, row: &SettingRow, clip: Rect) {
    let text = match &app.settings.listed.community {
        CommunityView::Loading => t!("settings-plugin-community-loading"),
        _ if !app.settings.listed.plugin_filter.is_empty() => t!("settings-plugin-no-matches"),
        _ => t!("settings-plugin-community-empty"),
    };
    draw_muted(app, frame, row.row.inset(SETTINGS_INSET, 0.0), text, clip);
}

fn draw_retry_row(app: &App, frame: &mut Frame<'_>, row: &SettingRow, clip: Rect) {
    let p = &*app.palette;
    let x = row.row.x + SETTINGS_INSET;
    let (top, bottom) = two_lines(Rect {
        h: SETTINGS_ROW_TALL,
        ..row.row
    });
    let room = crate::layout::description_room(row.row, row.control);
    icons::warning(frame, (x + 6.0, top.y + top.h / 2.0), p.warning, clip);
    let heading = ellipsize(
        frame,
        t!("settings-plugin-error"),
        app.fonts.ui,
        (room - 18.0).max(0.0),
    );
    ui_text(frame, app, x + 18.0, top, &heading, p.warning, clip);
    let message = match &app.settings.listed.community {
        CommunityView::Error(message) => message.as_str(),
        _ => "",
    };
    let lines = crate::layout::wrap_text(message, room, |text| {
        frame.measure(Font::ui(app.fonts.ui_small), text)
    });
    for (i, line) in lines.into_iter().enumerate() {
        let at = Rect::new(x, bottom.y + i as f32 * SETTINGS_DESC_LINE, room, bottom.h);
        ui_text_small(frame, app, x, at, line, p.text_muted, clip);
    }
    let hovered = app.settings.hover == Some(SettingsPart::Action(row.setting));
    draw_action_button(
        app,
        frame,
        row.control,
        t!("settings-plugin-community-retry"),
        ButtonRole::Normal,
        true,
        hovered,
    );
}

fn draw_remembered_empty(app: &App, frame: &mut Frame<'_>, row: &SettingRow, clip: Rect) {
    let p = &*app.palette;
    ui_text_small(
        frame,
        app,
        row.row.x + SETTINGS_INSET,
        row.row,
        t!("settings-plugin-remembered-empty"),
        p.text_muted,
        clip,
    );
}

/// 绘制插件设置页「快捷键」一组中的一行：左侧是标题，插件指定而不能修改的键在标题后注明，
/// 右侧是生效的键。能点击的行在悬停时铺浅色，插件未开启时文字为淡色。
fn draw_plugin_key(app: &App, frame: &mut Frame<'_>, row: &SettingRow, clip: Rect) {
    let Some(line) = app.settings.listed.plugin_key(row.setting) else {
        return;
    };
    let p = &*app.palette;
    if line.row.is_some() && app.settings.hover == Some(SettingsPart::Action(row.setting)) {
        frame.rect_clipped(row.row.inset(4.0, 4.0), RADIUS_ROW, p.hover, clip);
    }
    let hovered = app.settings.hover == Some(SettingsPart::Action(row.setting));
    let right = match line.keys.is_empty() {
        // 没有键的行在键的位置写「未设置」。
        true => {
            let unset = t!("settings-plugin-key-unset");
            let w = frame.measure(Font::ui(app.fonts.ui_small), unset);
            let x = row.row.right() - SETTINGS_INSET - w;
            ui_text_small(frame, app, x, row.row, unset, p.text_dim, clip);
            x
        }
        false => super::keys::draw_keys(app, frame, row.row, &line.keys, hovered, clip),
    };
    let color = if line.row.is_some() {
        p.text
    } else {
        p.text_muted
    };
    let left = row.row.x + SETTINGS_INSET;
    let room = (right - 10.0 - left).max(0.0);
    let title = ellipsize(frame, &line.title, app.fonts.ui, room);
    let end = ui_text(frame, app, left, row.row, &title, color, clip);
    let note_room = (right - 10.0 - end - 8.0).max(0.0);
    if line.fixed && note_room > 24.0 {
        let note = t!("settings-keys-plugin-assigned");
        let note = ellipsize(frame, note, app.fonts.ui_small, note_room);
        ui_text_small(frame, app, end + 8.0, row.row, &note, p.text_dim, clip);
    }
}

fn draw_remembered_value(
    app: &App,
    frame: &mut Frame<'_>,
    row: &SettingRow,
    plugin: usize,
    index: usize,
    clip: Rect,
) {
    let Some((title, value)) = app
        .settings
        .listed
        .plugin_remembered(plugin)
        .and_then(|info| info.remembered.get(index))
    else {
        return;
    };
    let p = &*app.palette;
    let left = row.row.x + SETTINGS_INSET;
    let right = row.row.right() - SETTINGS_INSET;
    let inner = (right - left).max(0.0);
    let max_val_w = (inner * 0.55).max(60.0);
    let value_text = ellipsize(frame, value, app.fonts.ui, max_val_w);
    let value_w = frame.measure(Font::ui(app.fonts.ui), &value_text);
    let title_room = (inner - value_w - 16.0).max(0.0);
    let title_text = ellipsize(frame, title, app.fonts.ui, title_room);
    ui_text(frame, app, left, row.row, &title_text, p.text, clip);
    ui_text(
        frame,
        app,
        right - value_w,
        row.row,
        &value_text,
        p.text_muted,
        clip,
    );
}
