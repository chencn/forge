//! 功能对话框（新建工作树、新建分支）和 Git 询问对话框的绘制。
//!
//! 淡遮罩上方是编辑区底色的卡片：标题行与关闭按钮，表单（标签、输入框、勾选框），右下角「取消」
//! 「创建」。输入框与按钮使用提交视图的样式（[`field_box`]）；名称不可用时外圈为错误色、「创建」
//! 置灰，原因显示在输入框右端（[`FormPlan`]）。`Tab` 焦点在名称以外的部件上时绘制强调色细线，
//! `git` 执行期间主按钮显示「正在创建…」，`git` 拒绝时原因显示在表单和操作按钮之间。

mod branches;

use std::f32::consts::{FRAC_PI_2, PI};

use cpui_render::{Font, Frame, Rect, Stroke};
use winc_i18n::t;

use super::*;
use crate::app::git::form::{Direction, FormKind, FormPlan, PushSource};
use winc_layout::{
    DIALOG_LINK_PAD, DialogLayout, DialogPart, QUESTION_LINE_H, REBASE_PILL_W, REBASE_ROW_H,
};

/// 绘制对话框：遮罩，再绘制卡片（淡入途中按 [`draw_moving_card`] 整张叠上去）。
pub(super) fn draw(app: &mut App, frame: &mut Frame<'_>) {
    // 连接、克隆对话框的主按钮随进度换字，按字定宽：宽度变了在这里开始过渡。克隆中按进度最长
    // 的字定宽，百分比变化时按钮不跟着伸缩。
    let confirm = (app.overlays.form_dialog.as_ref()).and_then(|dialog| match dialog.kind {
        FormKind::Connect => Some(match app.remote_download_progress() {
            Some(percent) => t!("workspace-remote-dialog-downloading", percent = percent),
            None => app.form_plan(dialog).confirm.to_owned(),
        }),
        FormKind::PluginGit(ref form) if form.is_registry() && dialog.running.is_some() => {
            Some(t!("settings-plugin-registry-downloading").to_owned())
        }
        FormKind::Clone(_) | FormKind::PluginGit(_) if dialog.running.is_some() => {
            Some(t!("git-clone-progress", percent = 100))
        }
        FormKind::Clone(_) => Some(t!("git-clone-button").to_owned()),
        FormKind::PluginGit(_) => Some(app.form_plan(dialog).confirm.to_owned()),
        _ => None,
    });
    if let Some(text) = confirm {
        let spinner = app.overlays.form_dialog.as_ref().is_some_and(|dialog| {
            dialog.running.is_some()
                && matches!(&dialog.kind, FormKind::PluginGit(form) if form.is_registry())
        });
        let w = fitted_button_w(frame, app.fonts.ui, &text) + if spinner { 18.0 } else { 0.0 };
        app.track_confirm_width(w.ceil());
    }
    let layout = app.dialog_layout();
    let p = &*app.palette;
    match app.motion.dialog_card.motion {
        // 换页时遮罩一直在，不随新的一页重新淡入。
        Some(_) if app.motion.dialog_card.turning.is_some() => {
            frame.rect(app.layout.window, p.scrim)
        }
        Some((true, clock)) => {
            let fade = dialog_curve(true, clock).0;
            frame.rect(app.layout.window, p.scrim.alpha(p.scrim.a * fade));
        }
        // 卡片遮住的地方不用再铺遮罩。
        _ => {
            let covered = frame.covered(layout.card, RADIUS_CARD);
            frame.rect_except(app.layout.window, 0.0, p.scrim, covered);
        }
    }
    let card = layout.card;
    draw_moving_card(app, frame, Card::Dialog, card, |app, frame| {
        draw_card_frame(frame, &app.palette, card, RADIUS_CARD);
        draw_card(app, frame, &layout);
        draw_error(app, frame, &layout);
    });
    branches::draw(app, frame, layout.branch);
}

/// 关闭后淡出期间绘制：遮罩和卡片一起淡出。
pub(super) fn draw_ghost(app: &mut App, frame: &mut Frame<'_>) {
    let p = &*app.palette;
    if let Some((clock, _, _)) = app.motion.dialog_card.closing() {
        let fade = dialog_curve(false, clock).0;
        frame.rect(app.layout.window, p.scrim.alpha(p.scrim.a * fade));
    }
    draw_card_ghost(app, frame, Card::Dialog);
}

/// 各表单的标签与标题共用卡片左边距，输入框按列对齐。
fn draw_labels<'a>(
    app: &App,
    frame: &mut Frame<'_>,
    layout: &DialogLayout,
    labels: impl IntoIterator<Item = &'a str>,
) {
    for (&rect, text) in layout.labels.iter().zip(labels) {
        ui_text(
            frame,
            app,
            rect.x,
            rect,
            text,
            app.palette.text_muted,
            layout.card,
        );
    }
}

/// 绘制卡片内部：标题行、几行表单、选项和底部按钮。
fn draw_card(app: &mut App, frame: &mut Frame<'_>, layout: &DialogLayout) {
    let palette = std::sync::Arc::clone(&app.palette);
    let p = &*palette;
    let Some(dialog) = &app.overlays.form_dialog else {
        return;
    };
    let plan = app.form_plan(dialog);
    let hover = dialog.hover;
    let (copy, new_window, checkout, track) = (
        dialog.copy,
        dialog.new_window,
        dialog.checkout,
        dialog.track,
    );
    let remote_base = app.branch_remote_base(dialog).map(str::to_owned);
    let (running, focus, keyboard) = (dialog.running.is_some(), dialog.focus, dialog.keyboard);
    let empty = dialog.name.text().trim().is_empty();
    let transfer = matches!(dialog.kind, FormKind::Transfer(_));
    let pull = matches!(&dialog.kind, FormKind::Transfer(f) if f.direction == Direction::Pull);
    let (title, labels, placeholder) = match &dialog.kind {
        FormKind::Transfer(form) if form.is_multi_push() => {
            return draw_multi_push(app, frame, layout);
        }
        FormKind::Transfer(form) => {
            let branch = form.branch.as_str();
            let title = match &form.source {
                _ if pull => t!("git-pull-form-title", branch = branch),
                PushSource::Commit(oid) => t!(
                    "git-push-form-title-upto",
                    branch = branch,
                    commit = crate::app::git::log::short(oid)
                ),
                _ => t!("git-push-form-title", branch = branch),
            };
            (
                title,
                [
                    t!("git-push-form-remote"),
                    t!("git-push-form-branch"),
                    t!("git-push-form-commits"),
                ],
                Cow::Owned(form.branch.clone()),
            )
        }
        FormKind::Worktree => (
            t!("common-dialog-new-worktree").to_owned(),
            [
                t!("common-dialog-branch"),
                t!("common-dialog-base"),
                t!("common-dialog-location"),
            ],
            Cow::Borrowed(t!("common-dialog-worktree-placeholder")),
        ),
        FormKind::Branch { .. } => (
            t!("common-dialog-new-branch").to_owned(),
            [t!("common-dialog-name"), t!("common-dialog-base"), ""],
            Cow::Borrowed(t!("common-dialog-branch-placeholder")),
        ),
        FormKind::Question(..)
        | FormKind::Remote { .. }
        | FormKind::Tag { .. }
        | FormKind::Connect
        | FormKind::ForwardPort(_)
        | FormKind::GoToRevision
        | FormKind::CompareRevision { .. }
        | FormKind::RenameGroup(_)
        | FormKind::AddRepository => {
            return draw_question(app, frame, layout);
        }
        FormKind::Clone(_) | FormKind::PluginGit(_) | FormKind::NewPlugin { .. } => {
            return draw_clone(app, frame, layout);
        }
        FormKind::Rebase(form) if form.message_only() => {
            return draw_reword(app, frame, layout);
        }
        FormKind::Rebase(_) => return draw_rebase(app, frame, layout),
    };
    let card = layout.card;
    frame.rounded(card, RADIUS_CARD, p.editor_bg);

    let header = layout.header;
    let x = header.x + SETTINGS_PAD;
    ui_text(frame, app, x, header, &title, p.text, card);
    let close = layout.close;
    draw_button(
        frame,
        p,
        close,
        card,
        hover == Some(DialogPart::Close),
        false,
    );
    icons::close(frame, center(close), 7.0, p.text_muted, close);

    draw_labels(app, frame, layout, labels);

    draw_field(
        app,
        frame,
        layout.branch,
        DialogPart::Branch,
        layout.choose,
        &plan,
        &placeholder,
    );
    if let Some(choose) = layout.choose {
        if hover == Some(DialogPart::Change) {
            frame.rounded(choose, RADIUS_ROW - 2.0, p.hover);
        }
        icons::up_down(frame, center(choose), p.text_dim, card);
    }

    // 基于：能选时右端一对上下小箭头，悬停铺浅色；签出已有的分支时没有起点可选，字是淡的。
    let base = layout.base;
    field_box(app, frame, base, p.editor_bg, false, false);
    let area = base.inset(DIALOG_FIELD_INSET, 0.0);
    let color = if plan.base_enabled {
        if hover == Some(DialogPart::Base) {
            frame.rounded(base, RADIUS_ROW, p.hover);
        }
        let arrows = (area.right() - 3.0, base.y + base.h / 2.0);
        icons::up_down(frame, arrows, p.text_dim, card);
        p.text
    } else {
        p.text_dim
    };
    let text = truncate_end(frame, &plan.base, app.fonts.ui, (area.w - 20.0).max(0.0));
    ui_text(frame, app, area.x, base, &text, color, card);

    if let Some((rect, change)) = layout.location {
        draw_location(app, frame, layout, rect, change, &plan, empty);
    }

    for &(part, row) in &layout.options {
        let (text, on, hint) = match (part, transfer) {
            (DialogPart::Copy, true) if pull => (
                t!("git-pull-form-rebase"),
                copy,
                Some(Cow::Borrowed(t!("git-pull-form-rebase-hint"))),
            ),
            (DialogPart::Copy, true) => (
                t!("git-push-form-tags"),
                copy,
                Some(Cow::Borrowed(t!("git-push-form-tags-hint"))),
            ),
            (DialogPart::Track, true) => (
                t!("git-push-form-force"),
                track,
                Some(Cow::Borrowed(t!("git-push-form-force-hint"))),
            ),
            (DialogPart::NewWindow, true) => (t!("common-dont-ask"), new_window, None),
            (DialogPart::Copy, false) => (
                t!("common-dialog-copy-ignored"),
                copy,
                Some(Cow::Owned(
                    app.config
                        .git_worktree_copy
                        .join(t!("common-list-separator")),
                )),
            ),
            (DialogPart::NewWindow, false) => {
                (t!("common-dialog-open-in-new-window"), new_window, None)
            }
            (DialogPart::Track, false) => {
                let hint = remote_base.as_deref().map(|upstream| {
                    if track {
                        Cow::Owned(t!("common-dialog-upstream-hint", upstream = upstream))
                    } else {
                        Cow::Borrowed(t!("common-dialog-no-upstream-hint"))
                    }
                });
                (t!("common-dialog-track-remote"), track, hint)
            }
            _ => (t!("common-dialog-checkout-after-create"), checkout, None),
        };
        let end = draw_check_option(app, frame, row, text, on);
        if let Some(hint) = hint {
            let x = end + 8.0;
            let hint = ellipsize(frame, &hint, app.fonts.ui_small, (row.right() - x).max(0.0));
            ui_text_small(frame, app, x, row, &hint, p.text_dim, row);
        }
    }

    // 按下「创建」后 git 仍在执行时，主按钮显示「正在创建…」且不可再按；完成后才关闭对话框。
    draw_action(
        app,
        frame,
        layout.cancel,
        t!("common-cancel"),
        false,
        true,
        hover,
    );
    // 会送出或带来的提交：每个标题一行，没有列出的写明个数。
    if let Some(FormKind::Transfer(form)) = app.overlays.form_dialog.as_ref().map(|d| &d.kind) {
        let block = layout.message;
        let line = |i: usize| {
            let y = block.y + i as f32 * winc_layout::QUESTION_LINE_H;
            Rect::new(block.x, y, block.w, winc_layout::QUESTION_LINE_H)
        };
        let preview = form.commits.as_ref();
        let subjects = preview.map_or(&[][..], |p| p.subjects.as_slice());
        for (i, subject) in subjects.iter().enumerate() {
            let text = ellipsize(frame, subject, app.fonts.ui_small, block.w);
            ui_text_small(frame, app, block.x, line(i), &text, p.text_muted, card);
        }
        let rest = match preview {
            None => Some(Cow::Borrowed(t!("git-log-loading-commits"))),
            Some(p) if p.expected.is_none() => Some(Cow::Borrowed(t!("git-log-error"))),
            Some(p) if p.total > subjects.len() => Some(Cow::Owned(t!(
                "git-push-confirm-more",
                count = p.total - subjects.len()
            ))),
            Some(_) if subjects.is_empty() => Some(Cow::Borrowed(t!("git-push-form-nothing"))),
            _ => None,
        };
        if let Some(rest) = rest {
            let row = line(subjects.len());
            ui_text_small(frame, app, block.x, row, &rest, p.text_dim, card);
        }
    }

    let (confirm, enabled) = match running {
        true if pull => (t!("git-pull-form-pulling"), false),
        true if transfer => (t!("git-push-form-pushing"), false),
        true => (t!("common-dialog-creating"), false),
        false => (plan.confirm, plan.enabled),
    };
    draw_action(app, frame, layout.confirm, confirm, true, enabled, hover);

    // 键盘焦点（经 `Tab` 移入）在名称以外的部件上时，部件外绘制一圈强调色细线；
    // 名称框有焦点时由输入框自行绘制外圈。
    let ring = match focus {
        DialogPart::Branch | DialogPart::Close => None,
        DialogPart::Base => Some(layout.base),
        DialogPart::Change => layout.change(),
        DialogPart::Cancel => Some(layout.cancel),
        DialogPart::Confirm => Some(layout.confirm),
        part => (layout.options.iter())
            .find(|(p, _)| *p == part)
            .map(|&(_, row)| Rect::new(row.x - 1.0, row.y + row.h / 2.0 - 7.0, 14.0, 14.0)),
    };
    draw_focus_ring(frame, keyboard, ring, p.accent, card);
}

/// 绘制多仓库「推送提交」对话框：统一的仓库与提交树列表（参考 IDEA Push Commits），
/// 底部左侧为「推送标签 / 强制推送」，右侧为「取消 / 推送 (N)」。
fn draw_multi_push(app: &mut App, frame: &mut Frame<'_>, layout: &DialogLayout) {
    let palette = std::sync::Arc::clone(&app.palette);
    let p = &*palette;
    let Some(dialog) = &app.overlays.form_dialog else {
        return;
    };
    let FormKind::Transfer(form) = &dialog.kind else {
        return;
    };
    let plan = app.form_plan(dialog);
    let (hover, focus, keyboard, running, copy, track) = (
        dialog.hover,
        dialog.focus,
        dialog.keyboard,
        dialog.running.is_some(),
        dialog.copy,
        dialog.track,
    );
    let card = layout.card;
    frame.rounded(card, RADIUS_CARD, p.editor_bg);

    let header = layout.header;
    ui_text(
        frame,
        app,
        header.x + SETTINGS_PAD,
        header,
        t!("git-push-multi-title"),
        p.text,
        card,
    );
    let close = layout.close;
    draw_button(
        frame,
        p,
        close,
        card,
        hover == Some(DialogPart::Close),
        false,
    );
    icons::close(frame, center(close), 7.0, p.text_muted, close);

    // 统一的仓库与待推提交树容器：浅底 + 细描边，各仓库平权展示。
    let list = layout.list;
    field_box(app, frame, list, p.sidebar_bg, false, false);

    for &(part, row) in &layout.options {
        if let DialogPart::PushRepo(i) = part {
            let Some(repo) = form.repos.get(i) else {
                continue;
            };
            let block = layout.values.get(i).map_or(row.h, |sub| row.h + sub.h);
            if row.y - 3.0 >= list.bottom() || row.y + block <= list.y {
                continue;
            }
            if i > 0 {
                let div = Rect::new(list.x + 10.0, row.y - 3.0, (list.w - 20.0).max(0.0), 1.0);
                frame.rect_clipped(div, 0.0, p.border.alpha(0.45), list);
            }
            if hover == Some(part) {
                frame.rect_clipped(row.inset(-4.0, 0.0), RADIUS_ROW, p.hover, list);
            }
            // 复选框紧接仓库色圆点、仓库名、分支去向和右侧提交数状态。
            icons::checkbox(
                frame,
                (row.x + 6.0, row.y + row.h / 2.0),
                repo.checked.then_some(true),
                p.accent,
                p.text_dim,
                p.text_on_accent,
                row.intersect(list),
            );
            let check_end = row.x + 20.0;
            let dot_size = 6.0;
            let dot = Rect::new(
                check_end,
                (row.y + (row.h - dot_size) / 2.0).round(),
                dot_size,
                dot_size,
            );
            frame.rect_clipped(
                dot,
                dot_size / 2.0,
                p.git_lane(repo.color_index as u8),
                list,
            );

            // 右端状态：有待推提交或待发布时用强调色，已是最新用弱化文字。
            let (status, status_color): (Cow<'_, str>, Color) = if repo.commits.total > 0 {
                (
                    Cow::Owned(t!("git-push-form-repo-commits", count = repo.commits.total)),
                    if repo.checked { p.accent } else { p.text_dim },
                )
            } else if repo.publish {
                (
                    Cow::Borrowed(t!("git-push-form-repo-publish")),
                    if repo.checked { p.accent } else { p.text_dim },
                )
            } else {
                (
                    Cow::Borrowed(t!("git-push-form-repo-up-to-date")),
                    p.text_dim,
                )
            };
            let status_w = frame.measure(Font::ui(app.fonts.ui_small), &status);
            let status_x = row.right() - status_w;
            ui_text_small(frame, app, status_x, row, &status, status_color, list);

            let name_x = dot.right() + 8.0;
            let max_left = (status_x - 12.0 - name_x).max(0.0);
            let name_color = if repo.checked || repo.commits.total > 0 {
                p.text
            } else {
                p.text_muted
            };
            let name = ellipsize(frame, &repo.name, app.fonts.ui, (max_left * 0.45).max(60.0));
            let name_end = ui_text(frame, app, name_x, row, &name, name_color, list);

            let route = format!("{} → {}/{}", repo.branch, repo.remote, repo.target);
            let route_x = name_end + 8.0;
            let route_w = (status_x - 12.0 - route_x).max(0.0);
            if route_w > 16.0 {
                let route = ellipsize(frame, &route, app.fonts.ui_small, route_w);
                ui_text_small(frame, app, route_x, row, &route, p.text_muted, list);
            }

            // 仓库下方的待推提交预览（最多 3 条 + 超出条数提示）。
            if let Some(&sub) = layout.values.get(i)
                && sub.w > 0.0
            {
                let shown = repo
                    .commits
                    .subjects
                    .len()
                    .min(crate::app::git::form::MULTI_PUSH_SUBJECTS);
                let line = |j: usize| {
                    Rect::new(
                        sub.x,
                        sub.y + j as f32 * winc_layout::QUESTION_LINE_H,
                        sub.w,
                        winc_layout::QUESTION_LINE_H,
                    )
                };
                for (j, subject) in repo.commits.subjects.iter().take(shown).enumerate() {
                    let text = ellipsize(frame, subject, app.fonts.ui_small, sub.w);
                    ui_text_small(frame, app, sub.x, line(j), &text, p.text_muted, list);
                }
                if repo.commits.total > shown {
                    let more = t!("git-push-confirm-more", count = repo.commits.total - shown);
                    ui_text_small(frame, app, sub.x, line(shown), &more, p.text_dim, list);
                }
            }
            continue;
        }
        let (text, on, hint) = match part {
            DialogPart::Copy => (
                t!("git-push-form-tags"),
                copy,
                t!("git-push-form-tags-hint"),
            ),
            DialogPart::Track => (
                t!("git-push-form-force"),
                track,
                t!("git-push-form-force-hint"),
            ),
            _ => continue,
        };
        let end = draw_check_option(app, frame, row, text, on);
        let hint_x = end + 8.0;
        let hint = ellipsize(
            frame,
            hint,
            app.fonts.ui_small,
            (row.right() - hint_x).max(0.0),
        );
        ui_text_small(frame, app, hint_x, row, &hint, p.text_dim, row);
    }

    draw_action(
        app,
        frame,
        layout.cancel,
        t!("common-cancel"),
        false,
        true,
        hover,
    );
    let checked = form.checked_repo_count();
    let (confirm, enabled): (Cow<'_, str>, bool) = match running {
        true => (Cow::Borrowed(t!("git-push-form-pushing")), false),
        false if checked > 0 => (
            Cow::Owned(t!("git-push-form-push-count", count = checked)),
            plan.enabled,
        ),
        false => (Cow::Borrowed(plan.confirm), plan.enabled),
    };
    draw_action(app, frame, layout.confirm, &confirm, true, enabled, hover);

    let ring = match focus {
        DialogPart::Cancel => Some(layout.cancel),
        DialogPart::Confirm => Some(layout.confirm),
        part => (layout.options.iter())
            .find(|(p, _)| *p == part)
            .map(|&(_, row)| Rect::new(row.x - 1.0, row.y + row.h / 2.0 - 7.0, 14.0, 14.0)),
    };
    let clip = match focus {
        DialogPart::PushRepo(_) => list,
        _ => card,
    };
    draw_focus_ring(frame, keyboard, ring, p.accent, clip);
}

/// 绘制 `git`、`ssh` 的输入请求：标题行、说明文字、只读信息、输入框和底部按钮。
fn draw_question(app: &mut App, frame: &mut Frame<'_>, layout: &DialogLayout) {
    let palette = std::sync::Arc::clone(&app.palette);
    let p = &*palette;
    let Some(dialog) = &app.overlays.form_dialog else {
        return;
    };
    let Some(view) = dialog.kind.view() else {
        return;
    };
    let (hover, focus, keyboard, plan) = (
        dialog.hover,
        dialog.focus,
        dialog.keyboard,
        app.form_plan(dialog),
    );
    let running = dialog.running.is_some();
    let remember = dialog.checkout;
    let card = layout.card;
    frame.rounded(card, RADIUS_CARD, p.editor_bg);

    let header = layout.header;
    ui_text(
        frame,
        app,
        header.x + SETTINGS_PAD,
        header,
        &view.title,
        p.text,
        card,
    );
    let close = layout.close;
    let closing = hover == Some(DialogPart::Close);
    draw_button(frame, p, close, card, closing, false);
    icons::close(frame, center(close), 7.0, p.text_muted, close);

    if let Some(message) = &view.message {
        let area = layout.message;
        let lines: Vec<&str> = (message.lines())
            .flat_map(|line| super::git::log::wrap(frame, app.fonts.ui, line, area.w))
            .take(view.message_lines)
            .collect();
        for (i, line) in lines.into_iter().enumerate() {
            let y = area.y + i as f32 * QUESTION_LINE_H;
            let row = Rect::new(area.x, y, area.w, QUESTION_LINE_H);
            ui_text(frame, app, area.x, row, line, p.text_muted, area);
        }
    }

    let labels = (view.values.iter().map(|v| v.label)).chain(view.inputs.iter().map(|i| i.label));
    draw_labels(app, frame, layout, labels);
    for (rect, value) in layout.values.iter().zip(&view.values) {
        let area = rect.inset(DIALOG_FIELD_INSET, 0.0);
        if value.mono {
            super::git::log::mono(app, frame, (area.x, area), &value.text, p.text, area);
        } else {
            let text = ellipsize(frame, &value.text, app.fonts.ui, area.w);
            ui_text(frame, app, area.x, area, &text, p.text, area);
        }
    }

    let fields = [
        (layout.branch, DialogPart::Branch, None),
        (layout.second, DialogPart::Second, None),
        (layout.third, DialogPart::Third, layout.choose),
    ];
    for (input, (rect, part, button)) in view.inputs.iter().zip(fields) {
        draw_field(app, frame, rect, part, button, &plan, input.placeholder);
    }
    for &(_, row) in &layout.options {
        draw_check_option(app, frame, row, view.remember, remember);
    }
    // 密钥文件右端选文件的按钮，样子同「位置」右端的目录按钮。
    if let Some(choose) = layout.choose {
        if hover == Some(DialogPart::Change) {
            frame.rounded(choose, RADIUS_ROW - 2.0, p.hover);
        }
        let (cx, cy) = center(choose);
        let at = ((cx - 7.5).round(), (cy - 6.0).round());
        icons::folder(frame, at, false, p.text_dim, card);
    }
    draw_action(
        app,
        frame,
        layout.cancel,
        t!("common-cancel"),
        false,
        true,
        hover,
    );
    let enabled = plan.enabled && !running;
    match app.remote_download_progress().filter(|_| running) {
        Some(percent) => {
            let text = t!("workspace-remote-dialog-downloading", percent = percent);
            draw_progress_button(
                app,
                frame,
                layout.confirm,
                &text,
                f32::from(percent) / 100.0,
            );
        }
        None => {
            draw_action(
                app,
                frame,
                layout.confirm,
                plan.confirm,
                true,
                enabled,
                hover,
            );
        }
    }
    let ring = match focus {
        DialogPart::Change => layout.choose,
        DialogPart::Cancel => Some(layout.cancel),
        DialogPart::Confirm => Some(layout.confirm),
        DialogPart::Checkout => (layout.options.first())
            .map(|&(_, row)| Rect::new(row.x - 1.0, row.y + row.h / 2.0 - 7.0, 14.0, 14.0)),
        _ => None,
    };
    draw_focus_ring(frame, keyboard, ring, p.accent, card);
}

/// 绘制编辑提交说明的对话框：标题行，名称列右边是提交和信息框；底部按钮左边是不能保存的原因，
/// 或者已推送提交的提醒。
fn draw_reword(app: &mut App, frame: &mut Frame<'_>, layout: &DialogLayout) {
    let p = &*app.palette;
    let Some(dialog) = app.overlays.form_dialog.as_ref() else {
        return;
    };
    let FormKind::Rebase(form) = &dialog.kind else {
        return;
    };
    let Some(row) = form.rows.first() else {
        return;
    };
    // 压缩时提交一栏写最早、最晚的两个提交号和提交数。不用 `a..b`：它在 Git 中不含 `a`。
    use crate::app::git::log::short;
    let squash = match form.mode {
        crate::app::git::rebase::RebaseMode::Squash(count) => {
            (form.rows.get(count.saturating_sub(1))).map(|last| (count, last.commit.oid.clone()))
        }
        _ => None,
    };
    let (oid, subject) = match &squash {
        Some((count, last)) => (
            format!("{} – {}", short(&row.commit.oid), short(last)),
            t!("git-squash-count", count = count).to_owned(),
        ),
        None => (
            short(&row.commit.oid).to_owned(),
            row.commit.subject.clone(),
        ),
    };
    let pushed = form.pushed > 0;
    let (hover, focus, keyboard, plan) = (
        dialog.hover,
        dialog.focus,
        dialog.keyboard,
        app.form_plan(dialog),
    );
    let card = layout.card;
    frame.rounded(card, RADIUS_CARD, p.editor_bg);
    let header = layout.header;
    let title = match squash {
        Some(_) => t!("git-squash-title"),
        None => t!("git-reword-title"),
    };
    ui_text(
        frame,
        app,
        header.x + SETTINGS_PAD,
        header,
        title,
        p.text,
        card,
    );
    let close = layout.close;
    draw_button(
        frame,
        p,
        close,
        card,
        hover == Some(DialogPart::Close),
        false,
    );
    icons::close(frame, center(close), 7.0, p.text_muted, close);

    let labels = [t!("git-reword-commit"), t!("git-reword-message")];
    draw_labels(app, frame, layout, labels);
    // 提交：短提交号和说明的第一行，与日志里的写法相同。
    if let Some(&rect) = layout.values.first() {
        let area = rect.inset(DIALOG_FIELD_INSET, 0.0);
        let end = super::git::log::mono(app, frame, (area.x, area), &oid, p.text_muted, area);
        let room = (area.right() - end - 10.0).max(0.0);
        let subject = ellipsize(frame, &subject, app.fonts.ui, room);
        ui_text(frame, app, end + 10.0, area, &subject, p.text, area);
    }

    let field_focused = app.focus == crate::app::Focus::Dialog && focus == DialogPart::Branch;
    let rect = layout.branch;
    field_box(app, frame, rect, p.editor_bg, field_focused, false);
    let area = rect.inset(DIALOG_FIELD_INSET, 6.0);
    if let Some(mut dialog) = app.overlays.form_dialog.take() {
        let wrap = super::fields::wrap_ui_area(app, frame, area.w, &mut dialog.name, field_focused);
        let caret = super::fields::draw_ui_area(
            app,
            frame,
            area,
            &mut dialog.name,
            wrap,
            "",
            field_focused,
        );
        app.overlays.form_dialog = Some(dialog);
        if caret.is_some() {
            app.ime.cursor = caret;
        }
    }

    let note = match &plan.problem {
        Some(problem) => Some((problem.as_str(), p.error)),
        None => pushed.then(|| match squash {
            Some(_) => (t!("git-squash-pushed-warning"), p.warning),
            None => (t!("git-reword-pushed-warning"), p.warning),
        }),
    };
    if let Some((note, color)) = note {
        let left = card.x + SETTINGS_PAD;
        let row = Rect::new(
            left,
            layout.cancel.y,
            (layout.cancel.x - 16.0 - left).max(0.0),
            layout.cancel.h,
        );
        let note = ellipsize(frame, note, app.fonts.ui_small, row.w);
        ui_text_small(frame, app, left, row, &note, color, card);
    }
    let cancel = t!("common-cancel");
    draw_action(app, frame, layout.cancel, cancel, false, true, hover);
    draw_action(
        app,
        frame,
        layout.confirm,
        plan.confirm,
        true,
        plan.enabled,
        hover,
    );
    let ring = match focus {
        DialogPart::Cancel => Some(layout.cancel),
        DialogPart::Confirm => Some(layout.confirm),
        _ => None,
    };
    draw_focus_ring(frame, keyboard, ring, p.accent, card);
}

/// 绘制交互式变基的对话框：标题行、已推送提交的提醒、提交列表、信息框和底部按钮。
fn draw_rebase(app: &mut App, frame: &mut Frame<'_>, layout: &DialogLayout) {
    let p = &*app.palette;
    let Some(dialog) = app.overlays.form_dialog.as_ref() else {
        return;
    };
    let FormKind::Rebase(form) = &dialog.kind else {
        return;
    };
    let form = form.clone();
    let (hover, focus, keyboard, plan) = (
        dialog.hover,
        dialog.focus,
        dialog.keyboard,
        app.form_plan(dialog),
    );
    let card = layout.card;
    frame.rounded(card, RADIUS_CARD, p.editor_bg);
    let header = layout.header;
    let title = t!("git-rebase-title");
    ui_text(
        frame,
        app,
        header.x + SETTINGS_PAD,
        header,
        title,
        p.text,
        card,
    );
    let close = layout.close;
    let closing = hover == Some(DialogPart::Close);
    draw_button(frame, p, close, card, closing, false);
    icons::close(frame, center(close), 7.0, p.text_muted, close);
    if form.pushed > 0 {
        let warning = t!("git-rebase-pushed-warning", count = form.pushed);
        ui_text_small(
            frame,
            app,
            layout.message.x,
            layout.message,
            &warning,
            p.warning,
            card,
        );
    }

    // 列表：处理方式、短提交号、说明；选中的行铺底色，丢弃的行文字变淡。
    let list = layout.list;
    let focused_list = focus == DialogPart::RebaseList;
    for (i, row) in form.rows.iter().enumerate() {
        let y = list.y + i as f32 * REBASE_ROW_H - drawn_scroll(form.scroll);
        let band = Rect::new(list.x, y, list.w, REBASE_ROW_H);
        if band.bottom() < list.y || band.y > list.bottom() {
            continue;
        }
        if i == form.selected {
            let fill = if focused_list { p.selection } else { p.hover };
            frame.rect_clipped(band, RADIUS_ROW, fill, list);
        } else if hover == Some(DialogPart::RebaseRow(i)) {
            frame.rect_clipped(band, RADIUS_ROW, p.hover, list);
        }
        let dropped = row.action == winc_editor::git::RebaseAction::Drop;
        let color = if dropped { p.text_dim } else { p.text };
        let pill = Rect::new(band.x, band.y, REBASE_PILL_W, band.h);
        if hover == Some(DialogPart::RebaseAction(i)) {
            frame.rect_clipped(pill, RADIUS_ROW, p.hover, list);
        }
        let label = crate::app::git::rebase::action_label(row.action);
        let accent = row.action != winc_editor::git::RebaseAction::Pick && !dropped;
        let label_color = if accent { p.accent } else { color };
        ui_text(frame, app, pill.x + 8.0, pill, label, label_color, list);
        let arrow = (pill.right() - 12.0, pill.y + pill.h / 2.0);
        icons::chevron(frame, arrow, 7.0, icons::Direction::Down, p.text_dim, list);
        let oid_x = pill.right() + 8.0;
        let oid: String = row.commit.oid.chars().take(7).collect();
        let end = super::git::log::mono(app, frame, (oid_x, band), &oid, p.text_muted, list);
        let text_x = end + 10.0;
        let subject = match (&row.message, row.action) {
            (Some(message), winc_editor::git::RebaseAction::Reword) => {
                message.lines().next().unwrap_or_default()
            }
            _ => row.commit.subject.as_str(),
        };
        let room = (band.right() - 8.0 - text_x).max(0.0);
        let subject = ellipsize(frame, subject, app.fonts.ui, room);
        // 压缩、修正的提交并入上一行，说明的颜色淡一层；丢弃的提交加删除线。
        let merged = matches!(
            row.action,
            winc_editor::git::RebaseAction::Squash | winc_editor::git::RebaseAction::Fixup
        );
        let subject_color = if merged { p.text_muted } else { color };
        let end = ui_text(frame, app, text_x, band, &subject, subject_color, list);
        if dropped {
            let strike = Rect::new(text_x, band.y + band.h / 2.0, (end - text_x).max(0.0), 1.0);
            frame.rect_clipped(strike, 0.0, p.text_dim, list);
        }
    }

    // 信息框：只在改写时可以编辑。
    let rewording = form.rewording();
    let field_focused = app.focus == crate::app::Focus::Dialog && focus == DialogPart::Branch;
    let rect = layout.branch;
    field_box(
        app,
        frame,
        rect,
        p.editor_bg,
        field_focused && rewording,
        false,
    );
    let area = rect.inset(DIALOG_FIELD_INSET, 6.0);
    if let Some(mut dialog) = app.overlays.form_dialog.take() {
        let focused = field_focused && rewording;
        let wrap = super::fields::wrap_ui_area(app, frame, area.w, &mut dialog.name, focused);
        let placeholder = t!("git-rebase-message-placeholder");
        let caret = super::fields::draw_ui_area(
            app,
            frame,
            area,
            &mut dialog.name,
            wrap,
            placeholder,
            focused,
        );
        app.overlays.form_dialog = Some(dialog);
        if caret.is_some() {
            app.ime.cursor = caret;
        }
    }

    // 行数超过列表高度时右边缘一条滑块，表示还有未显示的提交。
    let content = form.rows.len() as f32 * REBASE_ROW_H;
    if content > list.h && list.h > 0.0 {
        let h = (list.h * list.h / content).max(16.0);
        let y = list.y + (list.h - h) * (form.scroll / (content - list.h)).clamp(0.0, 1.0);
        let thumb = Rect::new(list.right() - 3.0, y, 3.0, h);
        frame.rect_clipped(thumb, 1.5, p.text_dim.alpha(0.5), list);
    }

    // 上移、下移：选中的行已在首尾时变淡。
    let last = form.rows.len().saturating_sub(1);
    for (rect, direction, part, enabled) in [
        (
            layout.values[0],
            icons::Direction::Up,
            DialogPart::RebaseUp,
            form.selected > 0,
        ),
        (
            layout.values[1],
            icons::Direction::Down,
            DialogPart::RebaseDown,
            form.selected < last,
        ),
    ] {
        draw_button(frame, p, rect, card, enabled && hover == Some(part), false);
        let color = if enabled {
            p.text_muted
        } else {
            p.text_dim.alpha(0.4)
        };
        icons::chevron(frame, center(rect), 9.0, direction, color, rect);
    }
    // 上移、下移按钮和底部按钮之间：不能开始的原因，否则是键盘操作的说明。
    let left = layout.values[1].right() + 12.0;
    let row = Rect::new(
        left,
        layout.cancel.y,
        (layout.cancel.x - 12.0 - left).max(0.0),
        layout.cancel.h,
    );
    let (note, color) = match &plan.problem {
        Some(problem) => (problem.clone(), p.error),
        None => {
            let alt = if cfg!(target_os = "macos") {
                "⌥"
            } else {
                "Alt+"
            };
            (t!("git-rebase-hint", alt = alt), p.text_dim)
        }
    };
    let note = ellipsize(frame, &note, app.fonts.ui_small, row.w);
    ui_text_small(frame, app, left, row, &note, color, card);
    draw_action(
        app,
        frame,
        layout.cancel,
        t!("common-cancel"),
        false,
        true,
        hover,
    );
    draw_action(
        app,
        frame,
        layout.confirm,
        plan.confirm,
        true,
        plan.enabled,
        hover,
    );
    let ring = match focus {
        DialogPart::Cancel => Some(layout.cancel),
        DialogPart::Confirm => Some(layout.confirm),
        _ => None,
    };
    draw_focus_ring(frame, keyboard, ring, p.accent, card);
}

/// 绘制克隆仓库的对话框：标题行、地址、位置和底部按钮。
fn draw_clone(app: &mut App, frame: &mut Frame<'_>, layout: &DialogLayout) {
    let palette = std::sync::Arc::clone(&app.palette);
    let p = &*palette;
    let Some(dialog) = &app.overlays.form_dialog else {
        return;
    };
    let (hover, focus, keyboard, plan) = (
        dialog.hover,
        dialog.focus,
        dialog.keyboard,
        app.form_plan(dialog),
    );
    let running = dialog.running.is_some();
    let (title, placeholder, first) = match &dialog.kind {
        FormKind::PluginGit(form) if form.is_registry() => (
            if form.update.is_empty() {
                t!("settings-plugin-registry-install")
            } else {
                t!("settings-plugin-registry-update")
            },
            "",
            t!("settings-plugin-registry-selection"),
        ),
        FormKind::PluginGit(form) => (
            if !form.update.is_empty() {
                t!("settings-plugin-git-update-title")
            } else {
                t!("settings-plugin-git-title")
            },
            t!("settings-plugin-git-url-placeholder"),
            t!("git-clone-url"),
        ),
        FormKind::NewPlugin { code } => (
            if *code {
                t!("settings-plugin-new-code-title")
            } else {
                t!("settings-plugin-new-title")
            },
            t!("settings-plugin-new-id-placeholder"),
            t!("settings-plugin-new-id"),
        ),
        _ => (
            t!("git-clone-title"),
            t!("git-clone-url-placeholder"),
            t!("git-clone-url"),
        ),
    };
    let plugin_git = matches!(dialog.kind, FormKind::PluginGit(_));
    let new_plugin = matches!(dialog.kind, FormKind::NewPlugin { .. });
    let card = layout.card;
    frame.rounded(card, RADIUS_CARD, p.editor_bg);
    let header = layout.header;
    ui_text(
        frame,
        app,
        header.x + SETTINGS_PAD,
        header,
        title,
        p.text,
        card,
    );
    let close = layout.close;
    let closing = hover == Some(DialogPart::Close);
    draw_button(frame, p, close, card, closing, false);
    icons::close(frame, center(close), 7.0, p.text_muted, close);
    let labels = [
        first,
        t!("common-dialog-name"),
        t!("common-dialog-location"),
    ];
    if plugin_git {
        let label = layout.labels[0];
        ui_text_small(frame, app, label.x, label, first, p.text_muted, card);
    } else {
        draw_labels(app, frame, layout, labels);
    }
    let registry_label = match &dialog.kind {
        FormKind::PluginGit(form) => form.registry_label(),
        _ => None,
    };
    if let Some(label) = &registry_label {
        ui_text(
            frame,
            app,
            layout.branch.x,
            layout.branch,
            label,
            p.text,
            layout.branch,
        );
    } else {
        draw_field(
            app,
            frame,
            layout.branch,
            DialogPart::Branch,
            None,
            &plan,
            placeholder,
        );
    }
    if layout.second.w > 0.0 {
        let hint = if new_plugin {
            t!("settings-plugin-new-name-placeholder").to_owned()
        } else {
            app.clone_name_hint()
        };
        draw_field(
            app,
            frame,
            layout.second,
            DialogPart::Second,
            None,
            &plan,
            &hint,
        );
    }
    if let Some((rect, change)) = layout.location {
        draw_location(app, frame, layout, rect, change, &plan, false);
    }
    draw_action(
        app,
        frame,
        layout.cancel,
        t!("common-cancel"),
        false,
        true,
        hover,
    );
    // 克隆中主按钮显示总进度：按比例铺强调色；进度还没开始（远端计数、压缩）时写「正在克隆…」。
    // 新建插件没有进度，生成期间主按钮置灰。
    let progress = if new_plugin {
        None
    } else if plugin_git {
        app.plugin_git_progress()
    } else {
        app.clone_progress()
    };
    match progress.filter(|_| running) {
        Some(percent) => {
            let text = t!("git-clone-progress", percent = percent);
            let fraction = f32::from(percent) / 100.0;
            draw_progress_button(app, frame, layout.confirm, &text, fraction);
        }
        None if running && !new_plugin => {
            let confirm = if registry_label.is_some() {
                t!("settings-plugin-registry-downloading")
            } else {
                t!("git-clone-running")
            };
            draw_busy_pill(app, frame, layout.confirm, confirm);
        }
        None => {
            let enabled = plan.enabled && !running;
            draw_action(
                app,
                frame,
                layout.confirm,
                plan.confirm,
                true,
                enabled,
                hover,
            );
        }
    }
    let ring = match focus {
        DialogPart::Change => layout.location.map(|(_, change)| change),
        DialogPart::Cancel => Some(layout.cancel),
        DialogPart::Confirm if !running => Some(layout.confirm),
        _ => None,
    };
    draw_focus_ring(frame, keyboard, ring, p.accent, card);
}

/// 仅在键盘导航时沿 `ring` 外侧绘制焦点环。
fn draw_focus_ring(
    frame: &mut Frame<'_>,
    keyboard: bool,
    ring: Option<Rect>,
    color: Color,
    clip: Rect,
) {
    if keyboard && let Some(rect) = ring {
        focus_outline(frame, rect.inset(-2.0, -2.0), RADIUS_ROW + 2.0, color, clip);
    }
}

/// 沿 `rect` 绘制圆角半径为 `r` 的细线，用于表示键盘焦点。
pub(super) fn focus_outline(frame: &mut Frame<'_>, rect: Rect, r: f32, color: Color, clip: Rect) {
    let r = r.min(rect.w / 2.0).min(rect.h / 2.0);
    let (x0, y0, x1, y1) = (rect.x, rect.y, rect.right(), rect.bottom());
    let edges = [
        Stroke::Line(x0 + r, y0, x1 - r, y0),
        Stroke::Arc(x1 - r, y0 + r, r, -FRAC_PI_2, 0.0),
        Stroke::Line(x1, y0 + r, x1, y1 - r),
        Stroke::Arc(x1 - r, y1 - r, r, 0.0, FRAC_PI_2),
        Stroke::Line(x1 - r, y1, x0 + r, y1),
        Stroke::Arc(x0 + r, y1 - r, r, FRAC_PI_2, PI),
        Stroke::Line(x0, y1 - r, x0, y0 + r),
        Stroke::Arc(x0 + r, y0 + r, r, -PI, -FRAC_PI_2),
    ];
    frame.stroke(&edges, 1.5, color, clip);
}

/// 表单提交失败时显示简短原因，详细输出由右侧的「详情」链接打开。
fn draw_error(app: &App, frame: &mut Frame<'_>, layout: &DialogLayout) {
    let (Some(dialog), Some((area, link))) = (&app.overlays.form_dialog, layout.error) else {
        return;
    };
    let Some(error) = dialog.error.as_deref() else {
        return;
    };
    let summary = match dialog.kind {
        FormKind::Connect => crate::app::remote::connection_summary(error),
        _ => error
            .lines()
            .map(str::trim)
            .find(|s| !s.is_empty())
            .unwrap_or(error),
    };
    let p = &*app.palette;
    let x = area.x + 20.0;
    let width = (area.right() - x).max(0.0);
    let size = app.fonts.ui_small;
    let lines = winc_layout::wrap_text(summary, width, |s| frame.measure(Font::ui(size), s));
    let cy = center(link).1;
    let top = cy - QUESTION_LINE_H * lines.len().min(2) as f32 / 2.0;
    icons::error(
        frame,
        (area.x + 6.0, top + QUESTION_LINE_H / 2.0),
        p.error,
        layout.card,
    );
    for (i, &line) in lines.iter().take(2).enumerate() {
        let row = Rect::new(x, top + i as f32 * QUESTION_LINE_H, width, QUESTION_LINE_H);
        let text = if i == 1 && lines.len() > 2 {
            truncate_end(frame, summary[lines[0].len()..].trim_start(), size, width)
        } else {
            Cow::Borrowed(line)
        };
        ui_text_small(frame, app, x, row, &text, p.text, layout.card);
    }
    if dialog.hover == Some(DialogPart::ErrorDetails) {
        frame.rounded(link, RADIUS_ROW, p.hover);
    }
    let label = t!("common-dialog-error-details");
    let w = frame.measure(Font::ui(size), label);
    ui_text_small(
        frame,
        app,
        link.right() - w - DIALOG_LINK_PAD,
        link,
        label,
        p.accent,
        layout.card,
    );
    if dialog.keyboard && dialog.focus == DialogPart::ErrorDetails {
        focus_outline(frame, link, RADIUS_ROW, p.accent, layout.card);
    }
}

/// 绘制 `part` 对应的输入框：有焦点时与设置中正在编辑的输入框相同，编辑区底色、外圈强调色。
///
/// 名字不可用时外圈是错误色，原因用错误色小字写在框的右端（最多占框的六成，输入的字在它左边）。
fn draw_field(
    app: &mut App,
    frame: &mut Frame<'_>,
    rect: Rect,
    part: DialogPart,
    button: Option<Rect>,
    plan: &FormPlan,
    placeholder: &str,
) {
    let p = &*app.palette;
    let problem_in = plan.problem_in.unwrap_or(DialogPart::Branch);
    let focused = app.focus == crate::app::Focus::Dialog
        && app
            .overlays
            .form_dialog
            .as_ref()
            .is_some_and(|d| d.focus == part);
    field_box(
        app,
        frame,
        rect,
        p.editor_bg,
        focused,
        part == problem_in && plan.problem.is_some(),
    );
    let Some(mut dialog) = app.overlays.form_dialog.take() else {
        return;
    };
    // 输入文字和错误提示均为右端的选择按钮留出空间。
    let mut area = rect.inset(DIALOG_FIELD_INSET, 0.0);
    if let Some(button) = button {
        area.w = (button.x - 8.0 - area.x).max(0.0);
    }
    // 原因只写在一个输入框里（默认第一个），其余输入框留给输入的内容。
    if let Some(problem) = plan.problem.as_ref().filter(|_| part == problem_in) {
        let size = app.fonts.ui_small;
        let text = ellipsize(frame, problem, size, (area.w * 0.6).round());
        let w = frame.measure(Font::ui(size), &text);
        ui_text_small(frame, app, area.right() - w, rect, &text, p.error, rect);
        area.w = (area.w - w - 12.0).max(0.0);
    }
    let field = match part {
        DialogPart::Second => &mut dialog.second,
        DialogPart::Third => &mut dialog.third,
        _ => &mut dialog.name,
    };
    let caret = draw_bar_field(app, frame, area, field, placeholder, focused);
    app.overlays.form_dialog = Some(dialog);
    if caret.is_some() {
        app.ime.cursor = caret;
    }
}

/// 绘制「位置」：目录从中间截短（开头在哪、最后的分支名都保留），还没输入名字时最后一级淡淡地
/// 写「分支名称」；右端一个目录图标（选择其他目录），与「基于」右端的上下箭头颜色相同，悬停时
/// 铺浅色。
fn draw_location(
    app: &App,
    frame: &mut Frame<'_>,
    layout: &DialogLayout,
    rect: Rect,
    change: Rect,
    plan: &FormPlan,
    empty: bool,
) {
    let p = &*app.palette;
    field_box(app, frame, rect, p.editor_bg, false, false);
    let x = rect.x + DIALOG_FIELD_INSET;
    let area = Rect::new(x, rect.y, (change.x - 8.0 - x).max(0.0), rect.h);
    let size = app.fonts.ui;
    match &plan.dir {
        Some(dir) if empty => {
            let parent = dir.parent().unwrap_or(dir);
            let head = crate::app::git::worktree::worktree_location_prefix(parent);
            let tail = t!("common-dialog-branch-name");
            let room = area.w - frame.measure(Font::ui(size), tail);
            let head = ellipsize(frame, &head, size, room.max(0.0));
            let end = ui_text(frame, app, area.x, rect, &head, p.text_muted, area);
            ui_text(frame, app, end, rect, tail, p.text_dim, area);
        }
        Some(dir) => {
            let text = crate::app::git::worktree::worktree_display_path(dir, None);
            let text = ellipsize(frame, &text, size, area.w);
            ui_text(frame, app, area.x, rect, &text, p.text_muted, area);
        }
        None => {
            ui_text(frame, app, area.x, rect, "—", p.text_dim, area);
        }
    }

    let hovered = app
        .overlays
        .form_dialog
        .as_ref()
        .is_some_and(|d| d.hover == Some(DialogPart::Change));
    if hovered {
        frame.rounded(change, RADIUS_ROW - 2.0, p.hover);
    }
    let (cx, cy) = center(change);
    let at = ((cx - 7.5).round(), (cy - 6.0).round());
    icons::folder(frame, at, false, p.text_dim, layout.card);
}

/// 绘制底部的一个按钮（见 [`draw_action_button`]）。
fn draw_action(
    app: &App,
    frame: &mut Frame<'_>,
    rect: Rect,
    text: &str,
    primary: bool,
    enabled: bool,
    hover: Option<DialogPart>,
) {
    let part = if primary {
        DialogPart::Confirm
    } else {
        DialogPart::Cancel
    };
    let role = if primary {
        ButtonRole::Primary
    } else {
        ButtonRole::Normal
    };
    let hovered = hover == Some(part);
    draw_action_button(app, frame, rect, text, role, enabled, hovered);
}
