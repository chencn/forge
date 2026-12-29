//! 插件运行时输入与声明式模态对话框的绘制。

use cpui_render::{Frame, Rect};
use winc_config::plugin::InputType;
use winc_i18n::t;

use super::*;
use crate::app::plugins::dialogs::DialogFooterAction;
use crate::app::plugins::inputs::{PluginFieldKind, PluginInputMode};
use crate::app::plugins::requires::missing_text;
use winc_layout::{PluginInputLayout, PluginInputPart};
use winc_theme::{SETTINGS_SWITCH_H, SETTINGS_SWITCH_W};

/// 控件外环与键盘焦点细线向字段视口外侧扩出的裁剪余量（逻辑像素）。
const FIELD_RING_OUTSET: f32 = 4.0;

fn switch_rect(control: Rect) -> Rect {
    Rect::new(
        control.x,
        control.y + (control.h - SETTINGS_SWITCH_H) / 2.0,
        SETTINGS_SWITCH_W,
        SETTINGS_SWITCH_H,
    )
}

/// 绘制插件运行时输入或声明式对话框：淡遮罩与居中卡片。
pub(super) fn draw(app: &mut App, frame: &mut Frame<'_>) {
    let ui_size = app.fonts.ui;
    let layout = app.plugin_input_layout_with(|text| frame.measure(Font::ui(ui_size), text));
    let p = &*app.palette;
    let card = layout.card;
    match app.motion.plugin_card.motion {
        Some((true, clock)) => {
            let fade = dialog_curve(true, clock).0;
            frame.rect(app.layout.window, p.scrim.alpha(p.scrim.a * fade));
        }
        _ => {
            let covered = frame.covered(card, RADIUS_CARD);
            frame.rect_except(app.layout.window, 0.0, p.scrim, covered);
        }
    }
    let origin = (card.x + card.w / 2.0, card.y + card.h / 2.0);
    draw_pop_in(app, frame, Card::Plugin, (card, origin), |app, frame| {
        draw_card_frame(frame, &app.palette, card, RADIUS_CARD);
        draw_card(app, frame, &layout);
    });
}

fn draw_card(app: &mut App, frame: &mut Frame<'_>, layout: &PluginInputLayout) {
    let palette = std::sync::Arc::clone(&app.palette);
    let p = &*palette;
    let Some(dialog) = app.overlays.plugin_input.as_ref() else {
        return;
    };
    let title = dialog.title.clone();
    let subtitle = dialog.plugin_name.clone();
    let hover = dialog.hover;
    let focus = dialog.focus;
    let keyboard = dialog.keyboard;
    let remember = dialog.remember;
    let chosen = matches!(dialog.mode, PluginInputMode::Choose(_)).then(|| dialog.chosen_state());
    let choose_description = dialog.choose_description();
    let preview = dialog.command_preview();
    let context = dialog.context_preview();
    let confirm_label = dialog.confirm_label();
    let confirm_enabled = dialog.all_valid();
    let scroll = dialog.scroll;
    let dialog_view = match &dialog.mode {
        PluginInputMode::Dialog(state) => Some((
            state.description.clone(),
            state.target.clone(),
            state.groups.clone(),
            state.footer.clone(),
        )),
        _ => None,
    };

    let card = layout.card;
    frame.rounded(card, RADIUS_CARD, p.editor_bg);

    // 标题行、副标题行与可选说明行。
    let title_text = ellipsize(frame, &title, app.fonts.ui, layout.title.w);
    ui_text(
        frame,
        app,
        layout.title.x,
        layout.title,
        &title_text,
        p.text,
        card,
    );
    let subtitle_text = ellipsize(frame, &subtitle, app.fonts.ui_small, layout.subtitle.w);
    ui_text_small(
        frame,
        app,
        layout.subtitle.x,
        layout.subtitle,
        &subtitle_text,
        p.text_muted,
        card,
    );
    let description = (dialog_view.as_ref().map(|view| &view.0)).or(choose_description.as_ref());
    if let (Some(rect), Some(description)) = (layout.description, description) {
        let desc_text = ellipsize(frame, description, app.fonts.ui_small, rect.w);
        ui_text_small(frame, app, rect.x, rect, &desc_text, p.text_muted, card);
    }
    draw_button(
        frame,
        p,
        layout.close,
        card,
        hover == Some(PluginInputPart::Close),
        false,
    );
    icons::close(frame, center(layout.close), 7.0, p.text_muted, layout.close);

    // 字段区，超出可视上限时在视口内裁剪并绘制滚动滑块，裁剪范围留出外环余量。
    let viewport = layout.viewport;
    let field_clip = viewport
        .inset(-FIELD_RING_OUTSET, -FIELD_RING_OUTSET)
        .intersect(card);
    if let Some((_, _, groups, _)) = &dialog_view {
        for (group, group_layout) in groups.iter().zip(&layout.groups) {
            if group_layout.card.h <= 0.0
                || group_layout.card.bottom() < viewport.y
                || group_layout.heading.y > viewport.bottom()
            {
                continue;
            }
            let heading = ellipsize(
                frame,
                &group.title,
                app.fonts.ui_small,
                group_layout.heading.w,
            );
            ui_text_small(
                frame,
                app,
                group_layout.heading.x,
                group_layout.heading,
                &heading,
                p.text,
                viewport,
            );
            let sub = ellipsize(
                frame,
                &group.subtitle,
                app.fonts.ui_small,
                group_layout.subtitle.w,
            );
            ui_text_small(
                frame,
                app,
                group_layout.subtitle.x,
                group_layout.subtitle,
                &sub,
                p.text_muted,
                viewport,
            );
            frame.rect_clipped(group_layout.card, RADIUS_CARD, p.group_bg, viewport);
        }
    }

    if chosen.is_some() && viewport.h > 0.0 {
        let box_top = layout.remember.map_or(viewport.y, |r| r.y);
        let list_box = Rect::new(viewport.x, box_top, viewport.w, viewport.bottom() - box_top);
        frame.rect_clipped(list_box, RADIUS_CARD, p.group_bg, card);
        if let Some(header_row) = layout.remember {
            frame.rect_clipped(
                Rect::new(viewport.x, viewport.y - 1.0, viewport.w, 1.0),
                0.0,
                p.separator,
                card,
            );
            let col_right = t!("settings-plugin-choose-id-version");
            let col_w = frame.measure(Font::ui(app.fonts.ui_small), col_right);
            let col_x = (header_row.right() - col_w).round();
            ui_text_small(frame, app, col_x, header_row, col_right, p.text_dim, card);
        }
    }

    let field_count = layout.rows.len();
    for index in 0..field_count {
        let row = &layout.rows[index];
        if row.bounds.bottom() + FIELD_RING_OUTSET < field_clip.y
            || row.bounds.y - FIELD_RING_OUTSET > field_clip.bottom()
        {
            continue;
        }
        if chosen.is_some() && index > 0 && row.bounds.y > viewport.y + 0.5 {
            frame.rect_clipped(
                Rect::new(
                    row.bounds.x + 10.0,
                    row.bounds.y,
                    (row.bounds.w - 20.0).max(0.0),
                    1.0,
                ),
                0.0,
                p.separator,
                viewport,
            );
        }
        draw_field_row(
            app,
            frame,
            index,
            row,
            field_clip,
            hover,
            focus,
            confirm_enabled,
        );
    }
    if layout.max_scroll > 0.0 && viewport.h > 0.0 {
        let thumb = winc_layout::settings_thumb(viewport, scroll, layout.max_scroll);
        let look = app.scrollbar_look(ScrollArea::PluginInput, 0, scroll, thumb.map(|_| viewport));
        if let Some(thumb) = thumb
            && look.opacity > 0.0
        {
            frame.rounded(thumb, 2.0, look.color(p.scrollbar, p.scrollbar_active));
        }
        if chosen.is_none() {
            let sep_y = (viewport.bottom() + 8.0).round();
            frame.rect_clipped(
                Rect::new(card.x + SETTINGS_PAD, sep_y, viewport.w, 1.0),
                0.0,
                p.separator,
                card,
            );
        }
    }

    // 底部区域：声明式对话框绘制左侧关闭与自定义按钮，输入模式绘制记住勾选框、取消与主按钮。
    if let Some((_, target, _, footer)) = &dialog_view {
        let close_label = ellipsize(
            frame,
            t!("common-close"),
            app.fonts.ui,
            (layout.cancel.w - 8.0).max(0.0),
        );
        draw_action_button(
            app,
            frame,
            layout.cancel,
            &close_label,
            ButtonRole::Normal,
            true,
            hover == Some(PluginInputPart::Cancel),
        );
        for (index, (item, &rect)) in footer.iter().zip(&layout.footer_buttons).enumerate() {
            let role = if item.primary {
                ButtonRole::Primary
            } else {
                ButtonRole::Normal
            };
            let enabled = match &item.action {
                DialogFooterAction::Apply => confirm_enabled,
                DialogFooterAction::Command(command_target) => {
                    confirm_enabled && app.dialog_target_available(command_target, target)
                }
            };
            let text = ellipsize(frame, &item.title, app.fonts.ui, (rect.w - 8.0).max(0.0));
            draw_action_button(
                app,
                frame,
                rect,
                &text,
                role,
                enabled,
                hover == Some(PluginInputPart::FooterButton(index)),
            );
        }
    } else {
        if let (Some(rect), Some(command)) = (layout.preview, preview.as_deref()) {
            // 命令行一行，有运行环境时下方再写一行。
            let text = t!("settings-plugin-input-preview", command = command);
            let lines: Vec<String> = std::iter::once(text).chain(context.clone()).collect();
            let h = rect.h / lines.len() as f32;
            for (i, text) in lines.iter().enumerate() {
                let line = Rect::new(rect.x, rect.y + i as f32 * h, rect.w, h);
                let text = ellipsize(frame, text, app.fonts.ui_small, rect.w);
                ui_text_small(frame, app, rect.x, line, &text, p.text_muted, card);
            }
        }
        if let Some(rect) = layout.remember {
            if let Some(state) = chosen {
                let col_w = frame.measure(
                    Font::ui(app.fonts.ui_small),
                    t!("settings-plugin-choose-id-version"),
                );
                let room = (rect.w - 22.0 - col_w - 12.0).max(0.0);
                let label = ellipsize(
                    frame,
                    t!("settings-plugin-choose-all"),
                    app.fonts.ui_small,
                    room,
                );
                draw_partial_check(app, frame, rect, &label, state);
            } else {
                let room = (rect.w - 22.0).max(0.0);
                let label = ellipsize(
                    frame,
                    t!("settings-plugin-input-remember"),
                    app.fonts.ui,
                    room,
                );
                draw_check_option(app, frame, rect, &label, remember);
            }
        }
        draw_action_button(
            app,
            frame,
            layout.cancel,
            t!("settings-plugin-input-cancel"),
            ButtonRole::Normal,
            true,
            hover == Some(PluginInputPart::Cancel),
        );
        draw_action_button(
            app,
            frame,
            layout.confirm,
            &confirm_label,
            ButtonRole::Primary,
            confirm_enabled,
            hover == Some(PluginInputPart::Confirm),
        );
    }

    // 非文本控件上的键盘焦点细线，与已有功能对话框保持一致。
    let (ring, clip, radius) = match focus {
        PluginInputPart::Field(index) => {
            let info = app
                .overlays
                .plugin_input
                .as_ref()
                .and_then(|d| d.fields.get(index))
                .map(|f| {
                    (
                        matches!(f.kind, PluginFieldKind::Button { .. }),
                        matches!(f.kind, PluginFieldKind::Setting),
                        f.spec.kind,
                    )
                });
            match (info, layout.rows.get(index)) {
                (Some((true, _, _)), Some(row)) => {
                    (Some(row.control), field_clip, RADIUS_ROW + 2.0)
                }
                (Some((false, true, InputType::Boolean)), Some(row)) => (
                    Some(switch_rect(row.control)),
                    field_clip,
                    SETTINGS_SWITCH_H / 2.0 + 2.0,
                ),
                (Some((false, false, InputType::Boolean)), Some(row)) => {
                    if chosen.is_some() {
                        (None, field_clip, 5.0)
                    } else {
                        (
                            Some(Rect::new(
                                row.control.x - 1.0,
                                row.control.y + row.control.h / 2.0 - 7.0,
                                14.0,
                                14.0,
                            )),
                            field_clip,
                            5.0,
                        )
                    }
                }
                (Some((false, _, InputType::Choice)), Some(row)) => {
                    (Some(row.control), field_clip, RADIUS_ROW + 2.0)
                }
                (Some((false, _, InputType::Flags)), Some(row)) => {
                    let at = dialog_option(app, index);
                    let option = winc_layout::plugin_input_option(row.control, at);
                    let ring =
                        Rect::new(option.x - 1.0, option.y + option.h / 2.0 - 7.0, 14.0, 14.0);
                    (Some(ring), field_clip, 5.0)
                }
                _ => (None, card, RADIUS_ROW + 2.0),
            }
        }
        PluginInputPart::Browse(index) => (
            layout.rows.get(index).and_then(|row| row.browse),
            field_clip,
            RADIUS_ROW + 2.0,
        ),
        PluginInputPart::Remember => {
            if chosen.is_some() {
                (None, card, 5.0)
            } else {
                (
                    layout
                        .remember
                        .map(|row| Rect::new(row.x - 1.0, row.y + row.h / 2.0 - 7.0, 14.0, 14.0)),
                    card,
                    5.0,
                )
            }
        }
        PluginInputPart::Link(_) => (None, card, RADIUS_ROW + 2.0),
        PluginInputPart::Cancel => (Some(layout.cancel), card, RADIUS_ROW + 2.0),
        PluginInputPart::Confirm => (Some(layout.confirm), card, RADIUS_ROW + 2.0),
        PluginInputPart::FooterButton(index) => (
            layout.footer_buttons.get(index).copied(),
            card,
            RADIUS_ROW + 2.0,
        ),
        PluginInputPart::Close => (None, card, RADIUS_ROW + 2.0),
    };
    if keyboard && let Some(rect) = ring {
        super::dialog::focus_outline(frame, rect.inset(-2.0, -2.0), radius, p.accent, clip);
    }
}

/// 返回对话框第 `index` 个字段中键盘焦点所在选项的下标。
fn dialog_option(app: &App, index: usize) -> usize {
    let fields = app
        .overlays
        .plugin_input
        .as_ref()
        .map(|d| d.fields.as_slice());
    fields
        .and_then(|f| f.get(index))
        .map_or(0, |field| field.option)
}

/// 绘制带文字的三态勾选框：`state` 为 `Some(true)` 时全部勾选，`Some(false)` 时只勾选了一部分，
/// `None` 时都没有勾选。勾选框与文字的位置同 [`draw_check_option`]。
fn draw_partial_check(
    app: &App,
    frame: &mut Frame<'_>,
    row: Rect,
    text: &str,
    state: Option<bool>,
) {
    let p = &*app.palette;
    let at = (row.x + 6.0, row.y + row.h / 2.0);
    icons::checkbox(
        frame,
        at,
        state,
        p.accent,
        p.text_dim,
        p.text_on_accent,
        row,
    );
    ui_text_small(frame, app, row.x + 20.0, row, text, p.text_muted, row);
}

#[allow(clippy::too_many_arguments)]
fn draw_field_row(
    app: &mut App,
    frame: &mut Frame<'_>,
    index: usize,
    row: &winc_layout::PluginInputRowLayout,
    clip: Rect,
    hover: Option<PluginInputPart>,
    focus: PluginInputPart,
    all_valid: bool,
) {
    let palette = std::sync::Arc::clone(&app.palette);
    let p = &*palette;
    let Some(dialog) = app.overlays.plugin_input.as_ref() else {
        return;
    };
    let Some(field) = dialog.fields.get(index) else {
        return;
    };
    if field.hidden {
        return;
    }
    let multiline = field.text.is_multiline();
    let title = field.spec.title.clone();
    let description = field.spec.description.clone();
    let placeholder = app.plugin_field_placeholder(&dialog.plugin_id, field);
    let kind = field.spec.kind;
    let field_kind = field.kind.clone();
    let dialog_target = match &dialog.mode {
        PluginInputMode::Dialog(state) => Some(state.target.clone()),
        _ => None,
    };
    let checked = field.checked;
    let label = field.spec.label_for(&field.choice);
    let (places, platform) = match &field.spec.discover {
        Some(_) => (app.discover_places(), app.discover_platform()),
        None => Default::default(),
    };
    let choice = crate::app::plugins::choice_text(&field.spec, label, &places, platform);
    let choice = choice.into_owned();
    let flags: Vec<(String, bool)> = (field.spec.options.iter().enumerate())
        .filter(|_| kind == InputType::Flags)
        .map(|(i, option)| {
            let label = field.spec.option_label(i).unwrap_or(option).to_owned();
            (label, field.picked.contains(option))
        })
        .collect();
    let error = field.visible_error().map(str::to_owned);
    let has_error = error.is_some();
    let missing = (field.missing.as_ref()).map(|need| (missing_text(need), need.url.is_some()));
    let focused = app.focus == crate::app::Focus::PluginInput
        && focus == PluginInputPart::Field(index)
        && !field.disabled;
    let check_left = row.control.x < row.label.x;
    if check_left && !field.disabled && hover == Some(PluginInputPart::Field(index)) {
        frame.rect_clipped(row.bounds.inset(4.0, 2.0), RADIUS_ROW, p.hover, clip);
    }

    // 左侧标题（紧凑列表模式下将描述右对齐在同一行，避免右侧大片空白）。
    if check_left && !description.is_empty() {
        let desc_max = (row.label.w * 0.52).max(0.0);
        let desc = ellipsize(frame, &description, app.fonts.ui_small, desc_max);
        let desc_w = frame.measure(Font::ui(app.fonts.ui_small), &desc);
        let title_room = (row.label.w - desc_w - 12.0).max(0.0);
        let label = ellipsize(frame, &title, app.fonts.ui, title_room);
        ui_text(frame, app, row.label.x, row.label, &label, p.text, clip);
        let desc_x = (row.label.right() - desc_w).round();
        ui_text_small(frame, app, desc_x, row.label, &desc, p.text_muted, clip);
    } else {
        let label = ellipsize(frame, &title, app.fonts.ui, row.label.w);
        ui_text(frame, app, row.label.x, row.label, &label, p.text, clip);
    }

    // 右侧控件，裁剪到包含外环余量的字段视口内部。
    frame.within(clip, |frame| {
        if let PluginFieldKind::Button { label, target } = &field_kind {
            let available = dialog_target
                .as_ref()
                .is_some_and(|at| app.dialog_target_available(target, at));
            let text = ellipsize(frame, label, app.fonts.ui, (row.control.w - 8.0).max(0.0));
            draw_action_button(
                app,
                frame,
                row.control,
                &text,
                ButtonRole::Normal,
                all_valid && available,
                hover == Some(PluginInputPart::Field(index)),
            );
        } else {
            match kind {
                InputType::Boolean => {
                    if matches!(field_kind, PluginFieldKind::Setting) {
                        let t = if checked { 1.0 } else { 0.0 };
                        super::controls::switch(frame, p, switch_rect(row.control), t, clip);
                    } else {
                        draw_check_option(app, frame, row.control, "", checked);
                    }
                }
                InputType::Flags => {
                    for (i, (label, on)) in flags.iter().enumerate() {
                        let option = winc_layout::plugin_input_option(row.control, i);
                        let text =
                            ellipsize(frame, label, app.fonts.ui, (option.w - 20.0).max(0.0));
                        draw_check_option(app, frame, option, &text, *on);
                    }
                }
                InputType::Choice => {
                    field_box(app, frame, row.control, p.editor_bg, false, has_error);
                    if hover == Some(PluginInputPart::Field(index)) {
                        frame.rounded(row.control, RADIUS_ROW, p.hover);
                    }
                    let area = row.control.inset(DIALOG_FIELD_INSET, 0.0);
                    let arrows = (area.right() - 3.0, row.control.y + row.control.h / 2.0);
                    icons::up_down(frame, arrows, p.text_dim, clip);
                    let text = truncate_end(frame, &choice, app.fonts.ui, (area.w - 20.0).max(0.0));
                    let color = if has_error { p.error } else { p.text };
                    ui_text(frame, app, area.x, row.control, &text, color, clip);
                }
                InputType::Text
                | InputType::Number
                | InputType::File
                | InputType::Folder
                | InputType::SaveFile
                | InputType::Secret => {
                    field_box(app, frame, row.control, p.editor_bg, focused, has_error);
                    let area = if multiline {
                        row.control.inset(DIALOG_FIELD_INSET, 2.0)
                    } else {
                        row.control.inset(DIALOG_FIELD_INSET, 0.0)
                    };
                    if let Some(mut dialog) = app.overlays.plugin_input.take() {
                        let caret = if let Some(field) = dialog.fields.get_mut(index) {
                            if multiline {
                                let wrap = super::fields::wrap_ui_area(
                                    app,
                                    frame,
                                    area.w,
                                    &mut field.text,
                                    focused,
                                );
                                super::fields::draw_ui_area(
                                    app,
                                    frame,
                                    area,
                                    &mut field.text,
                                    wrap,
                                    &placeholder,
                                    focused,
                                )
                            } else {
                                draw_form_field(
                                    app,
                                    frame,
                                    area,
                                    &mut field.text,
                                    &placeholder,
                                    focused,
                                )
                            }
                        } else {
                            None
                        };
                        app.overlays.plugin_input = Some(dialog);
                        if caret.is_some() {
                            app.ime.cursor = caret;
                        }
                    }
                    if let Some(browse) = row.browse {
                        draw_action_button(
                            app,
                            frame,
                            browse,
                            t!("settings-plugin-input-browse"),
                            ButtonRole::Normal,
                            true,
                            hover == Some(PluginInputPart::Browse(index)),
                        );
                    }
                }
            }
        }
        if let (Some(rect), Some(message)) = (row.error, error.as_deref()) {
            let text = ellipsize(frame, message, app.fonts.ui_small, rect.w);
            ui_text_small(frame, app, rect.x, rect, &text, p.error, clip);
        } else if let (Some(rect), Some((message, link))) = (row.error, missing) {
            let link = if link { t!("format-install-link") } else { "" };
            let room = rect.w - frame.measure(cpui_render::Font::ui(app.fonts.ui_small), link);
            let text = ellipsize(frame, &message, app.fonts.ui_small, (room - 8.0).max(0.0));
            let end = ui_text_small(frame, app, rect.x, rect, &text, p.warning, clip);
            ui_text_small(frame, app, end + 8.0, rect, link, p.accent, clip);
        }
        if let Some(rect) = row.description {
            let text = ellipsize(frame, &description, app.fonts.ui_small, rect.w);
            ui_text_small(frame, app, rect.x, rect, &text, p.text_muted, clip);
        }
    });
}
