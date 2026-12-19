//! 贮藏列表及其中文件行的绘制，标题悬停时显示批量删除按钮。

use super::*;

/// 绘制改动列表下面的储藏一组：上沿一条分隔线；标题是箭头、「储藏」和数量；展开时下面每条储藏一行，
/// 右端淡色写储藏时的分支和时间，悬停时换成「应用」和「⋯」；正在预览标签里看的那一条底色同选中。
/// 储藏太多时最后一行是「还有 N 条」。
pub(super) fn draw_stashes(
    app: &App,
    frame: &mut Frame<'_>,
    parts: &CommitParts,
    hits: &mut Vec<(Rect, CommitTarget)>,
) {
    let Some(area) = parts.stashes else {
        return;
    };
    let p = &*app.palette;
    let clip = app.layout.sidebar.intersect(area);
    let active_divider = app.commit_drawer_divider_active(crate::app::CommitDrawer::Stashes);
    frame.rect_clipped(
        Rect::new(
            area.x,
            area.y,
            area.w,
            if active_divider { 2.0 } else { 1.0 },
        ),
        0.0,
        if active_divider {
            p.accent
        } else {
            p.separator
        },
        clip,
    );
    let size = app.fonts.ui_small;
    let band = |row: usize| {
        let y = area.y + crate::app::DRAWER_TOP + row as f32 * COMMIT_ROW;
        Rect::new(area.x + 8.0, y, area.w - 16.0, COMMIT_ROW)
    };
    let shade = |band: Rect| Rect::new(band.x, band.y + 1.0, band.w, band.h - 2.0);

    // 标题：和改动列表的组标题一样，小一号的次要色字，右端一个写数量的徽标。
    let head = band(0);
    let on_title = matches!(
        app.pointer.hover,
        Hover::Commit(CommitTarget::Stashes | CommitTarget::StashDropAll)
    );
    if on_title {
        frame.rect_clipped(shade(head), RADIUS_ROW, p.hover, clip);
    }
    let cy = head.y + head.h / 2.0;
    let turned = app.stash_chevron() * FRAC_PI_2;
    icons::chevron_turned(frame, (head.x + ARROW, cy), 6.0, turned, p.text_dim, clip);
    let title = t!("git-stash-group");
    label(
        frame,
        app,
        size,
        (head.x + STASH_TITLE, head),
        title,
        p.text_muted,
        clip,
    );
    if on_title && !app.git.stashes.is_empty() {
        let button = end_slot(head);
        let enabled = app.git.branch.running.is_none();
        let on = enabled && app.pointer.hover == Hover::Commit(CommitTarget::StashDropAll);
        draw_button(frame, p, button, clip, on, false);
        let color = match (enabled, on) {
            (_, true) => p.text,
            (true, false) => p.text_muted,
            (false, false) => p.text_dim,
        };
        icons::trash(frame, center(button), color, clip);
        hits.push((button.intersect(clip), CommitTarget::StashDropAll));
    } else {
        draw_count_pill(app, frame, head, &app.git.stashes.len().to_string(), clip);
    }
    hits.push((head, CommitTarget::Stashes));
    // 展开、收起的途中各行跟着标题移动，露出多少由一组的范围裁掉；这时行还没停稳，不响应点击。
    let moving = app.git.commit.stashes.motion.is_some();
    if !app.git.commit.stashes.open && !moving {
        return;
    }
    let mut still = Vec::new();
    let hits = if moving { &mut still } else { hits };

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let viewing = app.viewed_peek();
    let listed = app.listed_peek();
    let rows_top = area.y + crate::app::DRAWER_TOP + COMMIT_ROW;
    let rows_clip = clip.intersect(Rect::new(
        area.x,
        rows_top,
        area.w,
        (area.bottom() - rows_top).max(0.0),
    ));
    let scroll = app.git.commit.stashes.scroll;
    for (n, line) in app.stash_lines().into_iter().enumerate() {
        let mut row = band(n + 1);
        row.y -= scroll;
        if row.bottom() <= rows_clip.y || row.y >= rows_clip.bottom() {
            continue;
        }
        let hit_row = row.intersect(rows_clip);
        let i = match line {
            StashLine::Stash(i) => i,
            StashLine::File(at) => {
                if let Some(view) = listed {
                    let hovered = app.pointer.hover == Hover::Commit(CommitTarget::StashFile(at));
                    draw_peek_file(
                        app,
                        frame,
                        (row, row.x + STASH_FILE),
                        view,
                        at,
                        hovered,
                        rows_clip,
                    );
                    hits.push((hit_row, CommitTarget::StashFile(at)));
                }
                continue;
            }
            StashLine::MoreFiles(count) => {
                let text = t!("git-peek-more-files", count = count);
                let x = row.x + STASH_FILE;
                ui_text_small(frame, app, x, row, &text, p.text_dim, rows_clip);
                continue;
            }
            StashLine::MoreStashes(rest) => {
                if app.pointer.hover == Hover::Commit(CommitTarget::StashMore) {
                    frame.rect_clipped(shade(row), RADIUS_ROW, p.hover, rows_clip);
                }
                let text = t!("git-stash-more", count = rest);
                let x = row.x + STASH_TITLE;
                ui_text_small(frame, app, x, row, &text, p.text_muted, rows_clip);
                hits.push((hit_row, CommitTarget::StashMore));
                continue;
            }
        };
        let stash = &app.git.stashes[i];
        let hovered = matches!(
            app.pointer.hover,
            Hover::Commit(
                CommitTarget::Stash(h) | CommitTarget::StashApply(h) | CommitTarget::StashMenu(h)
            ) if h == i
        );
        let selected = viewing == Some(stash.oid.as_str());
        if let Some(color) = row_color(p, selected, false, hovered) {
            frame.rect_clipped(shade(row), RADIUS_ROW, color, rows_clip);
        }
        // 右端：平时是分支和时间，悬停时换成「应用」和「⋯」。
        let mut right = row.right() - END_PAD;
        if hovered {
            let more = end_slot(row);
            let on = app.pointer.hover == Hover::Commit(CommitTarget::StashMenu(i));
            draw_button(frame, p, more, rows_clip, on, false);
            let color = if on { p.text } else { p.text_muted };
            icons::more(frame, center(more), color, rows_clip);
            hits.push((more.intersect(rows_clip), CommitTarget::StashMenu(i)));
            let text = t!("git-stash-apply");
            let w = frame.measure(Font::ui(size), text) + 2.0 * STASH_APPLY_PAD;
            let apply = Rect::new(more.x - BUTTON_GAP - w, more.y, w, more.h);
            let on = app.pointer.hover == Hover::Commit(CommitTarget::StashApply(i));
            draw_button(frame, p, apply, rows_clip, on, false);
            ui_text_small(
                frame,
                app,
                apply.x + STASH_APPLY_PAD,
                apply,
                text,
                p.accent,
                rows_clip,
            );
            hits.push((apply.intersect(rows_clip), CommitTarget::StashApply(i)));
            right = apply.x - 6.0;
        } else {
            let time = display_local(&stash.local, stash.time, now);
            let meta = match stash.branch() {
                Some(branch) => format!("{branch} · {time}"),
                None => time,
            };
            let room = (right - row.x - STASH_TITLE) / 2.0;
            let meta = fit(frame, &meta, size, room.max(0.0), false);
            let w = frame.measure(Font::ui(size), &meta);
            ui_text_small(frame, app, right - w, row, &meta, p.text_dim, rows_clip);
            right -= w + 8.0;
        }
        let x = row.x + STASH_TITLE;
        let name = crate::app::git::branch::stash_title(stash);
        let name = fit(frame, &name, app.fonts.ui, (right - x).max(0.0), false);
        let room = rows_clip.intersect(Rect::new(row.x, row.y, (right - row.x).max(0.0), row.h));
        label(frame, app, app.fonts.ui, (x, row), &name, p.text, room);
        hits.push((hit_row, CommitTarget::Stash(i)));
    }
}

/// 绘制正在查看的储藏或提交下面的一个文件：从 `x` 起依次是文件图标、文件名、淡色的所在目录，
/// 右端是状态字母；正在查看的文件铺选中的底色。
pub(super) fn draw_peek_file(
    app: &App,
    frame: &mut Frame<'_>,
    (row, x): (Rect, f32),
    view: &PeekView,
    at: usize,
    hovered: bool,
    clip: Rect,
) {
    let p = &*app.palette;
    let Some((file, ..)) = view.files.get(at) else {
        return;
    };
    let shade = Rect::new(row.x, row.y + 1.0, row.w, row.h - 2.0);
    if let Some(color) = row_color(p, at == view.at, false, hovered) {
        frame.rect_clipped(shade, RADIUS_ROW, color, clip);
    }
    let size = app.fonts.ui_small;
    let cy = row.y + row.h / 2.0;
    let name = winc_editor::display_name(&file.path).into_owned();
    draw_file_icon(frame, p, (x, cy), &name, clip);
    let letter = file.change.letter().to_string();
    let letter_w = frame.measure(Font::ui(size), &letter);
    let right = row.right() - END_PAD;
    let ink = git_color(p, file.change);
    ui_text_small(frame, app, right - letter_w, row, &letter, ink, clip);
    let text_x = x + icons::FILE_WIDTH + 6.0;
    let room = (right - letter_w - 8.0 - text_x).max(0.0);
    let name_w = frame.measure(Font::ui(app.fonts.ui), &name).min(room);
    let shown = fit(frame, &name, app.fonts.ui, room, false);
    let color = file_color(file.change, p);
    let area = clip.intersect(Rect::new(text_x, row.y, room, row.h));
    label(frame, app, app.fonts.ui, (text_x, row), &shown, color, area);
    // 所在目录相对仓库根目录，写在名字后面，放不下时截短。
    let dir = app.editor.root().and_then(|root| {
        let parent = file.path.parent()?.strip_prefix(root).ok()?;
        let dir = parent.to_string_lossy().into_owned();
        (!dir.is_empty()).then_some(dir)
    });
    if let Some(dir) = dir {
        let dir_x = text_x + name_w + 6.0;
        let dir_room = (text_x + room - dir_x).max(0.0);
        let dir = fit(frame, &dir, size, dir_room, false);
        ui_text_small(frame, app, dir_x, row, &dir, p.text_dim, clip);
    }
}
