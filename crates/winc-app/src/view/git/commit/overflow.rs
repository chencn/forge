//! 改动行全名的溢出范围与绘制。

use super::*;

/// 计算鼠标停着的改动行写全名所需的溢出区域（见 [`CommitOverflow`]）。
///
/// 显示全名时隐藏状态字母和增删行数，行尾的按钮移到全名之后。名字放得下或正在拖动时返回
/// `None`。
/// 展开收起的动画途中，被展开、收起的行及其上方各行位置不变，仍显示全名；下方正在移动的行
/// 返回 `None`。
pub(in crate::view) fn commit_overflow(app: &App, frame: &mut Frame<'_>) -> Option<CommitOverflow> {
    // 刷新以后各行还在移动（见 `draw_shift`），按行号对不上。
    if !app.commit_shown() || !app.idle_pointer() || app.git.commit.shift.is_some() {
        return None;
    }
    let status = app.git.status.as_ref()?;
    let root = app.git.root.as_deref()?;
    let rows = app.commit_rows();
    let row = match app.pointer.hover {
        // 鼠标经过分隔条移向全名时保持展开；在分隔条上按下仍由分隔条开始拖拽。
        Hover::Splitter if app.over_commit_overflow_row(app.mouse().1) => {
            app.active_commit_overflow()?.row
        }
        Hover::Commit(
            CommitTarget::Dir(r)
            | CommitTarget::DirCheck(r)
            | CommitTarget::Sticky(r, _)
            | CommitTarget::DirStage(r, _)
            | CommitTarget::DirRevert(r),
        ) => r,
        Hover::Commit(
            CommitTarget::File(f)
            | CommitTarget::Check(f)
            | CommitTarget::OpenFile(f)
            | CommitTarget::RevertFile(f)
            | CommitTarget::StageFile(f, _),
        ) => app.commit_file_row_at(app.mouse().1, f)?,
        _ => return None,
    };
    if app
        .git
        .commit
        .motion
        .as_ref()
        .is_some_and(|m| row > m.parent)
    {
        return None;
    }
    let list = app.commit_parts().list;
    let y = row_top(app, &rows, row, list);
    let mouse_y = app.mouse().1;
    // 只在列表内完整露出的行才伸出侧栏，避免边缘只露半截时浮层被横腰裁断并与底部淡出层割裂。
    if y < list.y || y + COMMIT_ROW > list.bottom() || !(y..y + COMMIT_ROW).contains(&mouse_y) {
        return None;
    }
    let band = Rect::new(list.x + 8.0, y, list.w - 16.0, COMMIT_ROW);
    let home = row_actions(app, &rows, row).map(|t| actions_home(band, t.len(), 0.0));
    let text_end = home.map_or(band.right() - 6.0, |home| home.first.x - 4.0);
    let text = row_text(app, status, root, (&rows, row))?;
    let end = name_end(app, frame, &text, band);
    if end <= text_end {
        return None;
    }
    let right = match home {
        Some(home) => actions_after(app, home, end).right() + 4.0,
        None => end + 8.0,
    };
    let right = right.min(app.layout.window.right() - 8.0);
    let spill = (right > list.right()).then(|| {
        Rect::new(
            list.right(),
            y + 1.0,
            right - list.right(),
            COMMIT_ROW - 2.0,
        )
    });
    Some(CommitOverflow {
        row,
        version: app.commit_rows_version(),
        y,
        spill,
    })
}

/// 返回改动列表第 `row` 行（`rows` 的下标）行尾的按钮；组标题和没有按钮的行返回 `None`。
pub(super) fn row_actions(app: &App, rows: &CommitRows, row: usize) -> Option<RowActions> {
    match rows.get(row)? {
        CommitRow::File { index, .. } => Some(file_row_actions(app, rows.group_of(row), *index)),
        CommitRow::Dir { group, .. } => dir_row_actions(app, *group, row),
        CommitRow::Group(_) => None,
    }
}

/// 返回名字显示出的宽度：内容宽 `width`，截短时可用宽度为 `room`（写全名时为 `None`）。
///
/// 截短后仍然放不下的名字（不能再缩短的文件名、目录名）在 `room` 处淡出，显示出的宽度为
/// `room`。写全名时从截断处逐渐增加显示宽度，内容不变时也可过渡。
pub(in crate::view::git) fn shown_width(width: f32, room: Option<f32>) -> f32 {
    room.map_or(width, |room| width.min(room))
}

/// 返回 `band` 一行中名字（平铺时连同其后的目录）完整绘制时末尾的 x 坐标（逻辑像素）。
pub(super) fn name_end(app: &App, frame: &mut Frame<'_>, text: &RowText, band: Rect) -> f32 {
    let name_w = if text.folder {
        dir_label_width(app, frame, &text.name)
    } else {
        frame.measure(Font::ui(app.fonts.ui), &text.name)
    };
    let mut end = band.x + text.offset + name_w;
    if let Some(dir) = &text.dir {
        end += 8.0 + frame.measure(Font::ui(app.fonts.ui_small), dir);
    }
    end
}

/// 在编辑区上面继续绘制放不下的改动行名字：底色、文字和列表里的那一行连成一条。
///
/// 命中范围按全名算（见 [`commit_overflow`]），画的时候按名字展开到的宽度露出，和文件树相同：
/// 过渡途中鼠标移过去不会落空。
pub(in crate::view) fn draw_commit_overflow(app: &App, frame: &mut Frame<'_>) {
    let Some(CommitOverflow {
        row,
        y,
        spill: Some(spill),
        ..
    }) = app.git.commit.overflow
    else {
        return;
    };
    let (Some(status), Some(root)) = (app.git.status.as_ref(), app.git.root.as_deref()) else {
        return;
    };
    let rows = app.commit_rows();
    let Some(text) = row_text(app, status, root, (&rows, row)) else {
        return;
    };
    let Some(view) = app.git.commit.names.peek(&name_key(status, &rows, row)) else {
        return;
    };
    let list = app.commit_parts().list;
    if y < list.y || y + COMMIT_ROW > list.bottom() {
        return;
    }
    let band = Rect::new(list.x + 8.0, y, list.w - 16.0, COMMIT_ROW);
    let x = band.x + text.offset;
    let actions = row_actions(app, &rows, row).map(|targets| {
        let home = actions_home(band, targets.len(), 0.0);
        (actions_after(app, home, x + view.width), targets)
    });
    let right = match actions {
        Some((strip, _)) => strip.right() + 4.0,
        None => x + view.width + 8.0,
    };
    let right = right.min(spill.right());
    if right <= spill.x {
        return;
    }
    // 这一行绘制在最上层：底色从滚动条的可点击范围开始，覆盖这一行高度内的滚动条，滚动条不会
    // 穿过全名；滚动条在这一行上下的部分正常显示。
    let left = list.right() - SCROLLBAR_HIT;
    let spill = Rect::new(left, y + 1.0, right - left, COMMIT_ROW - 2.0);
    let radii = [0.0, RADIUS_ROW, RADIUS_ROW, 0.0];
    // 先垫一层侧栏底色，再叠当前仓库一节的底色（多仓库时）和半透明的悬停色，与列表里那一行的
    // 底色相同。
    frame.rect_clipped(spill, radii, row_base(app), spill);
    if let Some(color) = text.shade {
        frame.rect_clipped(spill, radii, color, spill);
    }
    let clip = Rect::new(spill.x, y, spill.w, COMMIT_ROW);
    // 名字超出窗口时按钮停在窗口右边缘，名字画到按钮之前。
    let name_end = actions.map_or(spill.right(), |(strip, _)| strip.first.x - 4.0);
    let name_clip = Rect::new(spill.x, y, (name_end - spill.x).max(0.0), COMMIT_ROW);
    let parts = full_parts(&text);
    let style = (x, band, text.folder, text.color);
    draw_name(app, frame, style, (&parts, &view), "", name_clip);
    if let Some(actions) = actions {
        // 点击范围已由列表中的那一行登记。
        draw_row_actions(app, frame, actions, clip, &mut Vec::new());
    }
}

/// 绘制鼠标移开后正在收回、还伸在侧栏外面的改动行名字：不响应点击，收回到侧栏边缘时消失。
///
/// 底色和列表里的那一段一起淡出（`retracting_color`），写的是收回前的全名，与文件树相同。
pub(in crate::view) fn draw_commit_overflow_closing(app: &App, frame: &mut Frame<'_>) {
    if !app.commit_shown() || !app.idle_pointer() || !app.git.commit.names.moving() {
        return;
    }
    let (Some(status), Some(root)) = (app.git.status.as_ref(), app.git.root.as_deref()) else {
        return;
    };
    let p = &*app.palette;
    let rows = app.commit_rows();
    let list = app.commit_parts().list;
    let open = app.git.commit.overflow.map(|o| o.row);
    let window = app.layout.window.right() - 8.0;
    let focused = app.focus == Focus::CommitList;
    for (key, view) in app.git.commit.names.moving_rows() {
        let Some(row) = (0..rows.len()).find(|&i| name_key(status, &rows, i) == key) else {
            continue;
        };
        if Some(row) == open
            || app
                .git
                .commit
                .motion
                .as_ref()
                .is_some_and(|m| row > m.parent)
        {
            continue;
        }
        let Some(text) = row_text(app, status, root, (&rows, row)) else {
            continue;
        };
        let y = row_top(app, &rows, row, list);
        if y < list.y || y + COMMIT_ROW > list.bottom() {
            continue;
        }
        let band = Rect::new(list.x + 8.0, y, list.w - 16.0, COMMIT_ROW);
        let x = band.x + text.offset;
        let right = (x + view.width + 8.0).min(window);
        if right <= list.right() {
            continue;
        }
        let left = list.right() - SCROLLBAR_HIT;
        let rect = Rect::new(left, y + 1.0, right - left, COMMIT_ROW - 2.0);
        let radii = [0.0, RADIUS_ROW, RADIUS_ROW, 0.0];
        frame.rect_clipped(rect, radii, row_base(app), rect);
        let selected = match &rows[row] {
            CommitRow::File { index, .. } => {
                app.commit_file_row_selected(&rows, row, *index, &status.entries[*index])
            }
            _ => false,
        };
        if let Some(color) = retracting_color(p, selected, focused, view.progress) {
            frame.rect_clipped(rect, radii, color, rect);
        }
        let clip = Rect::new(rect.x, y, rect.w, COMMIT_ROW);
        // 收回前的全名：相同的前缀不淡，其余随过渡淡出。内容没变（只是宽度在收）时照写全名。
        let parts: Vec<Cow<'_, str>> = if view.old.is_empty() {
            full_parts(&text)
        } else {
            view.old.iter().map(|s| Cow::Borrowed(s.as_str())).collect()
        };
        let alpha = |k: usize| {
            if view.old.is_empty() || k < view.common {
                1.0
            } else {
                crossfade(&view).0
            }
        };
        if text.folder {
            draw_dir_parts(app, frame, (x, band), &parts, alpha, "", clip);
        } else {
            draw_file_parts(app, frame, (x, band), &parts, (text.color, alpha), "", clip);
        }
    }
}

/// 当前仓库改动行底下的颜色：侧栏底色，多仓库时叠上当前仓库一节的底色（见
/// `others::current_fill`）。伸出侧栏的全名先垫这一层，与列表里那一行连成一色。
fn row_base(app: &App) -> Color {
    let p = &*app.palette;
    match app.commit_shows_others() {
        true => crate::view::workspace::panel::over(p.sidebar_bg, others::current_fill(app)),
        false => p.sidebar_bg,
    }
}
