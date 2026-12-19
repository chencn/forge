//! 改动列表中一行的绘制：分组标题、目录和文件三类行，以及各行共用的几何。

use super::*;

/// 改动列表中一行的几何和各类行共用的状态。
struct RowBox<'a> {
    /// 列表各行共用的状态。
    cx: &'a ListContext<'a>,
    /// 行在列表中的下标。
    i: usize,
    /// 行的上沿（逻辑像素）。
    y: f32,
    /// 行的范围：左右各比列表窄 8 逻辑像素。
    band: Rect,
    /// 行底色的范围：上下各比 `band` 少 1 逻辑像素，相邻两行都有底色时中间留一道缝。
    shade: Rect,
    /// 名字截短时的裁剪范围。
    text_clip: Rect,
    /// 这一行正在显示全名时的状态；鼠标不在这一行或名字放得下时为 `None`。
    full: Option<CommitOverflow>,
    /// 全名伸出侧栏的那一段；没有伸出时为 `None`。
    spill: Option<Rect>,
    /// 这一行的名字是否显示全名。按行判断，不看位置：固定在顶部的行与列表中被它遮住的
    /// 那一行相同。
    wanted: bool,
    /// 名字的显示方式变化的原因，交给名字的过渡状态。
    cause: LabelCause,
    /// 键盘焦点是否在改动列表上。
    focused: bool,
    /// 是否在暂存区视图中：此时没有勾选框，行尾是暂存、取消暂存的按钮。
    staging: bool,
    /// 整个改动列表多缩进的层数（见 [`App::commit_base_level`]）。
    base: usize,
}

impl RowBox<'_> {
    /// 返回第 `level` 层箭头的横坐标：每深一层向右缩进 `INDENT`；多仓库时整个改动列表在当前
    /// 仓库的标题下面，再多缩进 `base` 层。
    fn arrow_x(&self, level: usize) -> f32 {
        self.band.x + ARROW + (level + self.base) as f32 * INDENT
    }

    /// 返回按钮实际的位置：写全名时从原位 `home` 移到名字末尾 `name_end` 之后。
    fn strip(&self, app: &App, home: ActionStrip, name_end: f32) -> ActionStrip {
        match self.wanted {
            true => actions_after(app, home, name_end),
            false => home,
        }
    }

    /// 返回按钮的裁剪范围：写全名的行连同伸出侧栏的那一段。
    fn action_clip(&self) -> Rect {
        let list = self.cx.list;
        let right = self.spill.map_or(list.right(), |spill| spill.right());
        Rect::new(list.x, list.y, right - list.x, list.h)
    }

    /// 返回第 `level` 层勾选框中心的横坐标：目录的箭头在勾选框左边。
    fn check_x(&self, app: &App, level: usize) -> f32 {
        self.arrow_x(level) + check_gap(app)
    }

    /// 在 `(x, cy)` 画勾选框；暂存区视图中不画。
    fn checkbox(&self, app: &App, frame: &mut Frame<'_>, x: f32, cy: f32, state: Option<bool>) {
        if self.staging {
            return;
        }
        let p = &*app.palette;
        let border = p.text_dim.alpha(0.55);
        let list = self.cx.list;
        icons::checkbox(
            frame,
            (x, cy),
            state,
            p.accent,
            border,
            p.text_on_accent,
            list,
        );
    }

    /// 记下勾选框的命中区域；暂存区视图中没有勾选框，不记录。
    fn check_hit(&self, hits: &mut Vec<(Rect, CommitTarget)>, rect: Rect, target: CommitTarget) {
        if !self.staging {
            hits.push((rect.intersect(self.cx.list), target));
        }
    }

    /// 铺行的底色。名字伸出侧栏或 `wide` 为真时铺到侧栏边缘、右边是直角，与伸出去的那一段
    /// 连成一条。
    fn fill(&self, frame: &mut Frame<'_>, color: Color, wide: bool) {
        let (shade, list) = (self.shade, self.cx.list);
        if self.spill.is_some() || wide {
            let r = RADIUS_ROW;
            let wide = Rect::new(shade.x, shade.y, list.right() - shade.x, shade.h);
            frame.rect_clipped(wide, [r, 0.0, 0.0, r], color, list);
        } else {
            frame.rect_clipped(shade, RADIUS_ROW, color, list);
        }
    }
}

/// 画改动列表里的第 `i` 行，上沿在 `y`（逻辑像素）；记下可点击的位置。
pub(super) fn draw_row(
    app: &App,
    frame: &mut Frame<'_>,
    cx: &ListContext<'_>,
    i: usize,
    y: f32,
    hits: &mut Vec<(Rect, CommitTarget)>,
) {
    let list = cx.list;
    let band = Rect::new(list.x + 8.0, y, list.w - 16.0, COMMIT_ROW);
    // 展开名称时隐藏按钮、状态字母和增删行数，伸出侧栏时底色铺到侧栏边缘。
    let full = (app.git.commit.overflow).filter(|o| o.row == i && (o.y - y).abs() < 0.5);
    let wanted = app.git.commit.overflow.is_some_and(|o| o.row == i);
    let r = RowBox {
        cx,
        i,
        y,
        band,
        shade: Rect::new(band.x, band.y + 1.0, band.w, band.h - 2.0),
        text_clip: Rect::new(list.x, y, band.right() - 6.0 - list.x, COMMIT_ROW).intersect(list),
        full,
        spill: full.and_then(|o| o.spill),
        wanted,
        cause: LabelCause {
            hovered: wanted,
            levels: 0,
            current: 0,
        },
        focused: app.focus == Focus::CommitList,
        staging: app.git.commit.staging(),
        base: app.commit_base_level(),
    };
    let row = &cx.rows[i];
    // 缩进参考线：每一层上级目录一条，位于该目录的箭头正下方，相邻行连成一条竖线，
    // 目录层级深时能看出每个文件属于哪个目录。
    if let CommitRow::Dir { depth, .. } | CommitRow::File { depth, .. } = row {
        for level in 1..=*depth {
            let x = r.arrow_x(level).round();
            let guide = Rect::new(x, y, 1.0, COMMIT_ROW);
            frame.rect_clipped(guide, 0.0, app.palette.indent_guide, list);
        }
    }
    match row {
        CommitRow::Group(group) => draw_group_row(app, frame, &r, *group, hits),
        CommitRow::Dir {
            group,
            dir,
            label,
            depth,
        } => draw_dir_row(app, frame, &r, (*group, dir, label, *depth), hits),
        CommitRow::File { index, depth } => draw_file_row(app, frame, &r, (*index, *depth), hits),
    }
}

/// 画分组的标题行：箭头、勾选框、标题和文件数；悬停时文件数左边是按钮（见
/// [`group_row_actions`]）。
fn draw_group_row(
    app: &App,
    frame: &mut Frame<'_>,
    r: &RowBox<'_>,
    group: CommitGroup,
    hits: &mut Vec<(Rect, CommitTarget)>,
) {
    let p = &*app.palette;
    let ListContext {
        list, status, rows, ..
    } = *r.cx;
    let RowBox {
        i, y, band, shade, ..
    } = *r;
    let cy = y + COMMIT_ROW / 2.0;
    let hovered = matches!(
        app.pointer.hover,
        Hover::Commit(
            CommitTarget::Group(g)
                | CommitTarget::GroupCheck(g)
                | CommitTarget::GroupRevert(g)
                | CommitTarget::GroupStage(g)
        ) if g == group
    );
    if app.commit_drag_target() == Some(group) {
        frame.rect_clipped(shade, RADIUS_ROW, p.selection, list);
    } else if hovered {
        frame.rect_clipped(shade, RADIUS_ROW, p.hover, list);
    }
    let open = !app.git.commit.group_collapsed(group);
    chevron(app, frame, (r.arrow_x(0), cy), (i, open), p.text_dim, list);
    let group_check = r.check_x(app, 0);
    let members = rows.group(group);
    let checks = app.git.commit.checks();
    let state = rows.members_state(members, checks, || {
        app.git.commit.members_state(status, members)
    });
    r.checkbox(app, frame, group_check, cy, state);
    // 组标题：小一号的次要色字，右端一个写文件数的小圆角徽标；常态下徽标左侧汇总该组的 `+A −D`。
    // 存在自定义变更列表时，活动列表标题用主色并在末尾轻标「· 活动」。
    let root = app.git.root.as_deref();
    let active = root.is_some_and(|r| app.git.commit.is_active_group(r, group));
    let title = app.git.commit.group_title(root, group);
    let title_x = group_check + ICON;
    let title_color = if active { p.text } else { p.text_muted };
    label(
        frame,
        app,
        app.fonts.ui_small,
        (title_x, band),
        &title,
        title_color,
        list,
    );
    let mut title_w = frame.measure(Font::ui(app.fonts.ui_small), &title);
    if active {
        let tag = format!(" · {}", t!("git-changelist-active"));
        label(
            frame,
            app,
            app.fonts.ui_small,
            (title_x + title_w, band),
            &tag,
            p.text_dim,
            list,
        );
        title_w += frame.measure(Font::ui(app.fonts.ui_small), &tag);
    }
    let count = members.len().to_string();
    let tail = count_tail(app, frame, &count);
    draw_count_pill(app, frame, band, &count, list);
    if let Some(actions) =
        group_row_actions(group, r.staging).filter(|_| hovered && !members.is_empty())
    {
        let strip = actions_home(band, actions.len(), tail);
        draw_row_actions(app, frame, (strip, actions), list, hits);
    } else if group != CommitGroup::Conflicts {
        let entries = members.iter().filter_map(|&idx| status.entries.get(idx));
        let stats = group_line_stats(status, entries, r.staging, group == CommitGroup::Staged);
        if let Some(stat) = LineStatLayout::place(
            app,
            frame,
            stats,
            (title_x, title_w, stat_right(band, tail)),
        ) {
            stat.draw(app, frame, band, 1.0, list);
        }
    }
    let check = Rect::new(group_check - 8.0, y + 4.0, 16.0, 16.0);
    r.check_hit(hits, check, CommitTarget::GroupCheck(group));
    hits.push((band.intersect(list), CommitTarget::Group(group)));
}

/// 画目录行：`(所在的组, 目录, 显示的名字, 缩进的层数)`。
fn draw_dir_row(
    app: &App,
    frame: &mut Frame<'_>,
    r: &RowBox<'_>,
    (group, dir, name, depth): (CommitGroup, &Path, &str, usize),
    hits: &mut Vec<(Rect, CommitTarget)>,
) {
    let p = &*app.palette;
    let ListContext {
        list,
        status,
        rows,
        multi,
        ..
    } = *r.cx;
    let RowBox {
        i,
        y,
        band,
        text_clip,
        full,
        spill,
        wanted,
        cause,
        focused,
        ..
    } = *r;
    let cy = y + COMMIT_ROW / 2.0;
    // 组标题已经写了文件数，展开后每个文件都看得见，每层再写一遍是重复信息。
    let level = depth + 1;
    let hovered = (y..y + COMMIT_ROW).contains(&app.mouse().1)
        && matches!(
            app.pointer.hover,
            Hover::Commit(
                CommitTarget::Dir(r)
                    | CommitTarget::DirCheck(r)
                    | CommitTarget::DirStage(r, _)
                    | CommitTarget::DirRevert(r)
                    | CommitTarget::Sticky(r, _)
            ) if r == i
        );
    let targets = dir_row_actions(app, group, i);
    let actions = targets
        .filter(|_| hovered)
        .map(|t| actions_home(band, t.len(), 0.0));
    // 多选时下面的文件都选中了：画成选中状态。
    let members = rows.dir(group, dir);
    // 选中的文件比目录下面的少时不可能都选中，不必逐个查。
    let is_selected = multi
        && !members.is_empty()
        && app.commit_marked_count() >= members.len()
        && members
            .iter()
            .all(|&m| app.commit_dir_member_selected(rows, group, m, &status.entries[m]));
    let icon_x = r.check_x(app, level) + ICON;
    let text_x = icon_x + icons::FOLDER_WIDTH + LABEL_GAP;
    let text_end = actions.map_or(text_clip.right(), |strip| {
        (strip.first.x - 4.0).min(text_clip.right())
    });
    let room = (!wanted).then(|| (text_end - text_x).max(0.0));
    let parts = dir_parts(app, frame, name, room);
    let width = parts_width(app, frame, &parts, true);
    let key = CommitName::Dir(group, dir.to_path_buf());
    let view = app.git.commit.names.sync_with_motion(
        &key,
        cause,
        &parts,
        shown_width(width, room),
        wanted || actions.is_none(),
    );
    let retracting = !wanted && view.progress < 1.0 && text_x + view.width > text_end;
    let color = if retracting {
        retracting_color(p, is_selected, focused, view.progress)
    } else {
        row_color(p, is_selected, focused, hovered || full.is_some())
    };
    if let Some(color) = color {
        r.fill(frame, color, retracting);
    }
    let open = !app.git.commit.dir_collapsed(group, dir);
    chevron(
        app,
        frame,
        (r.arrow_x(level), cy),
        (i, open),
        p.text_dim,
        list,
    );
    let dir_check = r.check_x(app, level);
    let checks = app.git.commit.checks();
    let state = rows.members_state(members, checks, || {
        app.git.commit.members_state(status, members)
    });
    r.checkbox(app, frame, dir_check, cy, state);
    // 目录和文件的图标在同一列（宽 `FOLDER_WIDTH`）里居中，名字从同一处开始，
    // 两种行排得整齐。
    icons::folder(frame, (icon_x, (cy - 6.0).round()), open, p.folder, list);
    // 写全名、收回途中名字画到过渡中的宽度为止，侧栏外的部分由 `draw_commit_overflow`
    // 继续画。
    let name_end = if wanted || retracting {
        text_x + view.width
    } else {
        text_end
    };
    let name_clip = Rect::new(list.x, y, (name_end - list.x).max(0.0), COMMIT_ROW).intersect(list);
    draw_name(
        app,
        frame,
        (text_x, band, true, p.text),
        (&parts, &view),
        "",
        name_clip,
    );
    if let (Some(home), Some(targets)) = (actions, targets) {
        let strip = r.strip(app, home, text_x + view.width);
        draw_row_actions(app, frame, (strip, targets), r.action_clip(), hits);
    }
    if let Some(spill) = spill {
        // 显示全名的这一行覆盖列表右边的滚动条（见 `draw_commit_overflow`）：行底色右边到
        // 侧栏边缘的区域同样属于这一行，鼠标移入时全名保持显示。
        let edge = Rect::new(band.right(), y, list.right() - band.right(), COMMIT_ROW);
        hits.push((edge, CommitTarget::Dir(i)));
        hits.push((spill, CommitTarget::Dir(i)));
    }
    let check = Rect::new(dir_check - 8.0, y + 4.0, 16.0, 16.0);
    r.check_hit(hits, check, CommitTarget::DirCheck(i));
    hits.push((band.intersect(list), CommitTarget::Dir(i)));
}

/// 画文件行：`(文件在状态中的下标, 缩进的层数)`。
fn draw_file_row(
    app: &App,
    frame: &mut Frame<'_>,
    r: &RowBox<'_>,
    (index, depth): (usize, usize),
    hits: &mut Vec<(Rect, CommitTarget)>,
) {
    let p = &*app.palette;
    let ListContext {
        list, status, root, ..
    } = *r.cx;
    let RowBox {
        i,
        y,
        band,
        text_clip,
        full,
        spill,
        wanted,
        cause,
        focused,
        ..
    } = *r;
    let cy = y + COMMIT_ROW / 2.0;
    let entry = &status.entries[index];
    let is_selected = app.commit_file_row_selected(r.cx.rows, i, index, entry);
    let hovered = (y..y + COMMIT_ROW).contains(&app.mouse().1)
        && matches!(
            app.pointer.hover,
            Hover::Commit(
                CommitTarget::File(i)
                    | CommitTarget::Check(i)
                    | CommitTarget::OpenFile(i)
                    | CommitTarget::RevertFile(i)
                    | CommitTarget::StageFile(i, _)
            ) if i == index
        );
    let group = r.cx.rows.group_of(i);
    let targets = file_row_actions(app, group, index);
    let actions = hovered.then(|| actions_home(band, targets.len(), 0.0));
    // 文件没有箭头：勾选框和同一层目录的勾选框对齐；平铺时没有层级，和组标题的勾选框
    // 对齐。
    let file_check = r.check_x(app, file_column(app, depth));
    let name = entry
        .path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let icon_x = file_check + ICON;
    let text_x = icon_x + icons::FOLDER_WIDTH + LABEL_GAP;
    let dir = (app.git.commit.flat())
        .then(|| entry.path.parent().and_then(|p| p.strip_prefix(root).ok()))
        .flatten()
        .filter(|p| !p.as_os_str().is_empty())
        .map(|p| p.to_string_lossy());
    // 名字用正文色（删除的文件用次要色），状态是右端一个上色的字母（M、U、D 等）；
    // 整行名字上色后颜色过多，不易分辨。
    let change = match (r.staging, group) {
        (true, Some(CommitGroup::Staged)) => entry.staged.unwrap_or_else(|| entry.shown()),
        (true, Some(CommitGroup::Changes)) => entry.unstaged.unwrap_or_else(|| entry.shown()),
        _ => entry.shown(),
    };
    let letter = change.letter().to_string();
    let letter_w = frame.measure(Font::ui(app.fonts.ui_small), &letter);
    let letter_x = band.right() - END_CENTER - letter_w / 2.0;
    let stat = (actions.is_none() && !wanted)
        .then(|| {
            let stats =
                file_line_stats(status, entry, r.staging, group == Some(CommitGroup::Staged));
            let min_room = frame
                .measure(Font::ui(app.fonts.ui), &name)
                .min(STAT_NAME_MIN);
            LineStatLayout::place(app, frame, stats, (text_x, min_room, stat_right(band, 0.0)))
        })
        .flatten();
    // 截短时，文件名和平铺的目录路径都绘制到 `text_end` 为止。
    let text_end = match (actions, &stat) {
        (Some(strip), _) => strip.first.x - 4.0,
        (None, Some(stat)) => stat.text_end(),
        (None, None) => letter_x - 8.0,
    };
    let room = (!wanted).then(|| (text_end - text_x).max(0.0));
    let parts = file_parts(app, frame, (&name, dir.as_deref()), room);
    let width = parts_width(app, frame, &parts, false);
    let key = CommitName::File(group, entry.path.clone());
    let view = app.git.commit.names.sync_with_motion(
        &key,
        cause,
        &parts,
        shown_width(width, room),
        wanted || actions.is_none(),
    );
    let retracting = !wanted && view.progress < 1.0 && text_x + view.width > text_end;
    let shade_color = if retracting {
        retracting_color(p, is_selected, focused, view.progress)
    } else {
        row_color(p, is_selected, focused, hovered || full.is_some())
    };
    if let Some(color) = shade_color {
        r.fill(
            frame,
            color,
            retracting && text_x + view.width > text_clip.right(),
        );
    }
    r.checkbox(app, frame, file_check, cy, app.git.commit.file_state(entry));
    // 未跟踪的整个目录在 Git 的输出里只有一项，画目录图标。文件图标在图标那一列里居中。
    if entry.is_dir {
        icons::folder(frame, (icon_x, (cy - 6.0).round()), false, p.folder, list);
    } else {
        let inset = (icons::FOLDER_WIDTH - icons::FILE_WIDTH) / 2.0;
        draw_file_icon(frame, p, (icon_x + inset, cy), &name, list);
    }
    if let Some(home) = actions {
        let strip = r.strip(app, home, text_x + view.width);
        draw_row_actions(app, frame, (strip, targets), r.action_clip(), hits);
    }
    if full.is_none() {
        // 收回途中名字还盖着状态字母和行数那一块：随过渡淡入，不和名字叠在一起。
        let opacity = if retracting { view.progress } else { 1.0 };
        if let Some(stat) = &stat {
            stat.draw(app, frame, band, opacity, list);
        }
        let ink = git_color(p, change);
        let ink = ink.alpha(ink.a * opacity);
        ui_text_small(frame, app, letter_x, band, &letter, ink, list);
    }
    let color = file_color(change, p);
    let name_end = if wanted || retracting {
        text_x + view.width
    } else {
        text_end
    };
    let name_clip = Rect::new(list.x, y, (name_end - list.x).max(0.0), COMMIT_ROW).intersect(list);
    draw_name(
        app,
        frame,
        (text_x, band, false, color),
        (&parts, &view),
        "",
        name_clip,
    );
    // 含 Error / Warning 诊断的文件在文件名下方绘制波浪线，不挤占右侧增删行数与 Git 状态列。
    if !entry.is_dir && change != Change::Deleted {
        let diag_end = text_x + frame.measure(Font::ui(app.fonts.ui), &name);
        draw_diag_wave(
            p,
            frame,
            app.file_diagnostics(&entry.path).severity(),
            (text_x, diag_end),
            band,
            name_clip,
        );
    }
    // 放不下的名字和文件树一样在截断处淡出，不在半个字处直接切断；收回途中名字还连着侧栏
    // 外面那一段，到最后才淡出。
    let content = parts_width(app, frame, &parts, false);
    let reach = NAME_FADE * stage(view.progress, FADE_FROM, 1.0);
    if !wanted && text_x + content > name_end + 0.5 && reach > 0.0 {
        let mut solid = p.sidebar_bg;
        if app.commit_shows_others() {
            solid = crate::view::workspace::panel::over(solid, others::current_fill(app));
        }
        if let Some(color) = shade_color {
            solid = crate::view::workspace::panel::over(solid, color);
        }
        let edge = Rect::new(name_end - reach, y, reach, COMMIT_ROW);
        frame.within(name_clip, |frame| fade(app, frame, edge, solid, false));
    }
    if let Some(spill) = spill {
        // 显示全名的这一行覆盖列表右边的滚动条（见 `draw_commit_overflow`）：行底色右边到
        // 侧栏边缘的区域同样属于这一行，鼠标移入时全名保持显示。
        let edge = Rect::new(band.right(), y, list.right() - band.right(), COMMIT_ROW);
        hits.push((edge, CommitTarget::File(index)));
        hits.push((spill, CommitTarget::File(index)));
    }
    let check = Rect::new(file_check - 8.0, y + 4.0, 16.0, 16.0);
    r.check_hit(hits, check, CommitTarget::Check(index));
    hits.push((band.intersect(list), CommitTarget::File(index)));
}
