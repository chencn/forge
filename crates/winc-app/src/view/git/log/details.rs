//! 详情栏：选中提交的说明、比较、底部的提示，以及可以选中的文字。
//!
//! [`draw_details`] 从选中提交的内容自上而下画出说明、引用徽章、作者与时间、提交号与父提交、
//! 改动的文件；选中与取回不同步时（`held_details`）先继续显示上一个提交。可选中复制的文字
//! 记进 `runs`，由 `App::log_text_at` 反查。

use std::ops::Range;
use std::rc::Rc;

use winc_i18n::t;

use super::*;
use crate::app::git::log::{AUTHOR_BLOCK, DETAILS_FOOTER, Wrapped};

/// 提示中「单击多选」所按修饰键的写法（见 `App::command_held`）。
const COMMAND: &str = if cfg!(target_os = "macos") {
    "⌘"
} else {
    "Ctrl"
};

/// 说明 `message` 按宽度 `width`（逻辑像素）折好的行；与上次的结果相同时直接复用缓存。
fn wrapped(app: &App, frame: &mut Frame<'_>, message: &str, width: f32) -> Rc<Wrapped> {
    let (ui, small) = (app.fonts.ui, app.fonts.ui_small);
    let key = (width.to_bits(), ui.to_bits(), small.to_bits());
    let mut cache = app.git.log.wrapped.borrow_mut();
    if let Some(w) = cache.as_ref()
        && w.key.0 == message
        && (w.key.1, w.key.2, w.key.3) == key
    {
        return Rc::clone(w);
    }
    let (subject, body) = message.split_once('\n').unwrap_or((message, ""));
    let (subject, body) = (subject.trim(), body.trim());
    let ranges = |base: &str, lines: Vec<&str>| -> Vec<Range<usize>> {
        let at = |s: &str| s.as_ptr() as usize - base.as_ptr() as usize;
        lines.into_iter().map(|l| at(l)..at(l) + l.len()).collect()
    };
    let wrapped = Rc::new(Wrapped {
        key: (message.to_owned(), key.0, key.1, key.2),
        subject: ranges(subject, wrap(frame, ui, subject, width)),
        body: if body.is_empty() {
            Vec::new()
        } else {
            (body.lines())
                .map(|paragraph| ranges(paragraph, wrap(frame, small, paragraph, width)))
                .collect()
        },
    });
    *cache = Some(Rc::clone(&wrapped));
    wrapped
}

/// 提交说明正文折叠时显示的行数；只多出一行时直接写全。
const BODY_LINES: usize = 6;

/// 绘制详情标题栏左端的提交号与复制按钮（并排显示且未处于比较模式时）。
///
/// 与右侧的详情折叠开关共用 `parts.details_header` 一条标题栏，省去详情正文中单独的一行
/// 提交号；上下排列（`parts.details_header.w == 0`）时不画，由 [`draw_details`] 在正文里画。
pub(super) fn draw_details_header(
    app: &App,
    frame: &mut Frame<'_>,
    view: &LogView,
    parts: &LogParts,
    hits: &mut Vec<(Rect, LogTarget)>,
) {
    let header = parts.details_header;
    if header.w <= 0.0 || view.compare.is_some() || view.commits.is_empty() {
        return;
    }
    let Some(selected) = view.selected.and_then(|i| view.commits.get(i)) else {
        return;
    };
    let held = held_details(app, view, selected);
    let (commit, interactive) = match held {
        Some((commit, _)) => (commit, false),
        None => (selected, true),
    };
    let clip = Rect::new(header.x, header.y, (header.w - 8.0).max(0.0), header.h);
    if clip.w <= 0.0 {
        return;
    }
    let p = &*app.palette;
    let label_end = ui_text_small(
        frame,
        app,
        header.x + PAD,
        header,
        t!("git-log-details-commit"),
        p.text_dim,
        clip,
    );
    let oid = short(&commit.oid);
    let size = app.fonts.ui_small;
    let oid_w = frame.measure(Font::mono(size), oid);
    let pill_h = 22.0;
    let pill = Rect::new(
        label_end + 4.0,
        header.y + (header.h - pill_h) / 2.0,
        6.0 + oid_w + 8.0 + 14.0 + 4.0,
        pill_h,
    );
    let hovered = interactive && app.pointer.hover == Hover::Log(LogTarget::CopyOid);
    if hovered {
        frame.rect_clipped(pill, RADIUS_ROW, p.hover, clip);
    }
    let baseline = ui_baseline(app, header, size);
    frame.text(
        Font::mono(size),
        (pill.x + 6.0, baseline),
        oid,
        link(p, hovered),
        clip,
    );
    let icon_ink = if hovered { p.accent } else { p.text_dim };
    icons::copy(
        frame,
        (pill.x + 6.0 + oid_w + 8.0 + 7.0, header.y + header.h / 2.0),
        icon_ink,
        clip,
    );
    if let Some(root) = commit.repository.as_deref() {
        let name = app.log_repository_name(root);
        let x = pill.right() + 10.0;
        repository_dot(app, frame, root, x + 3.0, header, clip);
        ui_text_small(frame, app, x + 12.0, header, &name, p.text_dim, clip);
    }
    if interactive {
        let hit = pill.intersect(clip);
        if hit.w > 0.0 && hit.h > 0.0 {
            hits.push((hit, LogTarget::CopyOid));
        }
    }
}

/// 绘制详情一栏：选中提交的说明、引用徽章、作者与时间、提交号与父提交、改动的文件。
///
/// 返回内容底部的位置（逻辑像素）。
pub(super) fn draw_details(
    app: &App,
    frame: &mut Frame<'_>,
    view: &LogView,
    parts: &LogParts,
    (hits, long_files, runs): (
        &mut Vec<(Rect, LogTarget)>,
        &mut Vec<usize>,
        &mut Vec<TextRun>,
    ),
) -> f32 {
    let p = &*app.palette;
    let area = parts.details;
    if area.w <= 0.0 || area.h <= 0.0 {
        return area.y;
    }
    // 内容的上沿（随滚动往上走）：没有内容时返回它，内容高度就是 0。
    let top = area.y - drawn_scroll(view.details_scroll);
    // 列表空着（筛完没有、还在读、出错）：提示在 `draw_list` 里整个标签居中写，这里不画。
    if view.commits.is_empty() {
        return top;
    }
    if let Some(compare) = &view.compare {
        return draw_compare(app, frame, view, compare, area, (hits, long_files));
    }
    // 最下面一行快捷键提示在 `draw_details_footer` 里画（不跟着内容淡入）；留 2px 呼吸间距避免裁切文字紧贴底线。
    let area = Rect::new(
        area.x,
        area.y,
        area.w,
        (area.h - DETAILS_FOOTER - 2.0).max(0.0),
    );
    let Some(selected) = view.selected.and_then(|i| view.commits.get(i)) else {
        // 和其他空列表共用 `draw_empty_state`。
        draw_empty_state(
            app,
            frame,
            (area, area),
            t!("git-log-no-selection"),
            Some(t!("git-log-no-selection-detail")),
        );
        return top;
    };
    // 新选的提交的详情还没取齐、又刚开始取：继续显示上一个提交的详情（`previous`），取回来
    // 一次换掉。画着的提交与选中的提交不同时，它的文件、提交号点击无效，命中范围先收集到
    // 一边再丢弃。
    let current = view.details.as_ref().filter(|d| d.matches(selected));
    let held = held_details(app, view, selected);
    let mut ignored = Vec::new();
    let (commit, details, hits) = match held {
        Some((commit, d)) => (commit, Some(d), &mut ignored),
        None => (selected, current, hits),
    };
    let x = area.x + PAD;
    let width = area.w - 2.0 * PAD;
    let mut y = area.y + details_top(app.fonts.line_height) - drawn_scroll(view.details_scroll);

    // 说明：第一行用正文字号，其余淡色小字，按宽度折行。
    let message = details
        .and_then(|d| d.message.as_deref())
        .unwrap_or(&commit.subject);
    let (subject, body) = message.split_once('\n').unwrap_or((message, ""));
    let (subject, body) = (subject.trim(), body.trim());
    let wrapped = wrapped(app, frame, message, width);
    // 说明、作者、邮箱、时间都可以用鼠标选中、⌘C 复制（`selectable`）。
    for (i, line) in wrapped.subject.iter().enumerate() {
        let row = Rect::new(x, y, width, 24.0);
        let style = (app.fonts.ui, p.text, i > 0, None);
        let start = subject[..line.start].chars().count();
        let text = (&subject[line.clone()], 0, start);
        selectable(app, frame, runs, (x, row), text, style, area);
        y += 24.0;
    }
    if !body.is_empty() {
        y += 4.0;
        // 长说明先折叠，改动的文件才不会被挤到屏幕之外；展开后写全，可以再收起。
        let total: usize = wrapped.body.iter().map(Vec::len).sum();
        let foldable = total > BODY_LINES + 1;
        let expanded = app.git.log.expanded.as_deref() == Some(commit.oid.as_str());
        let shown = match foldable && !expanded {
            true => BODY_LINES,
            false => total,
        };
        let paragraphs = body.lines().zip(&wrapped.body).enumerate();
        let lines = paragraphs.flat_map(|(at, (paragraph, lines))| {
            lines.iter().enumerate().map(move |(i, line)| {
                let start = paragraph[..line.start].chars().count();
                ((&paragraph[line.clone()], at + 1, start), i > 0)
            })
        });
        for (text, soft) in lines.take(shown) {
            let row = Rect::new(x, y, width, 20.0);
            let style = (app.fonts.ui_small, p.text_muted, soft, None);
            selectable(app, frame, runs, (x, row), text, style, area);
            y += 20.0;
        }
        if foldable {
            let row = Rect::new(x, y, width, 20.0);
            let label = match expanded {
                true => t!("git-log-details-collapse").into(),
                false => t!("git-log-details-expand", count = total - shown),
            };
            let hovered = app.pointer.hover == Hover::Log(LogTarget::ToggleMessage);
            let color = link(p, hovered);
            let end = ui_text_small(frame, app, x, row, &label, color, area);
            let hit = Rect::new(x, y, end - x, 20.0).intersect(area);
            hits.push((hit, LogTarget::ToggleMessage));
            y += 20.0;
        }
    }

    // 指向这个提交的分支、标签：列表里放不下时截短、收成「+N」，这里写全名，放不下换行；
    // 点击复制名称。
    let refs = badges(p, commit, false);
    if !refs.is_empty() {
        y += 6.0;
        let mut bx = x;
        for (i, (badge, (r, _))) in refs.iter().zip(commit.labels()).enumerate() {
            let size = app.fonts.ui_small;
            let w = badge.total_width(frame, size);
            if bx > x && bx + w > x + width {
                bx = x;
                y += 22.0;
            }
            let row = Rect::new(x, y, width, 22.0);
            let avail = (width - badge.pad()).max(0.0);
            let badge = if badge.total_width(frame, size) > width {
                let full = match &badge.prefix {
                    Some(pfx) => format!("{pfx}{}", badge.text),
                    None => badge.text.clone(),
                };
                Badge {
                    prefix: None,
                    text: ellipsize(frame, &full, size, avail).into_owned(),
                    truncated: true,
                    ..badge.clone()
                }
            } else {
                badge.clone()
            };
            let end = draw_badge(app, frame, (bx, row), &badge, area).right();
            if r.name().is_some() {
                let rect = Rect::new(bx, y + 3.0, end - bx, 16.0);
                // 以徽章自身的字色叠加，在实色和淡色的底上都能看出悬停。
                if app.pointer.hover == Hover::Log(LogTarget::CopyRef(i)) {
                    frame.rect_clipped(rect, 4.0, badge.ink.alpha(badge.ink.a * 0.16), area);
                }
                hits.push((rect.intersect(area), LogTarget::CopyRef(i)));
            }
            bx = end + 6.0;
        }
        y += 22.0;
    }

    // 作者与邮箱一行，时间单独一行（附相对时间提示）。
    y += 10.0;
    let size = app.fonts.ui_small;
    let row = Rect::new(x, y, width, 22.0);
    draw_avatar(app, frame, commit, (x + 7.0, y + 11.0), area);
    let style = (size, p.text, false, None);
    let text = (commit.author.as_str(), AUTHOR_BLOCK, 0);
    let author_end = selectable(app, frame, runs, (x + 22.0, row), text, style, area);
    // 邮箱很长（自动生成的长地址）时从末尾截短，不伸出详情一栏。
    let email_room = (x + width - author_end - 6.0).max(0.0);
    if email_room >= 24.0 && !commit.email.is_empty() {
        let email = truncate_end(frame, &commit.email, size, email_room);
        let full = (email != commit.email).then_some(commit.email.as_str());
        let style = (size, p.text_dim, false, full);
        let text = (&*email, AUTHOR_BLOCK + 1, 0);
        selectable(app, frame, runs, (author_end + 6.0, row), text, style, area);
    }
    y += 22.0;
    let row = Rect::new(x, y, width, 22.0);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let time_style = (size, p.text_muted, false, None);
    let time_text = (commit.local.as_str(), AUTHOR_BLOCK + 2, 0);
    let mut end = selectable(app, frame, runs, (x, row), time_text, time_style, area);
    // 「今天」「昨天」「N 分钟前」比日期多给出信息时才写；只有日期就不重复。
    if is_relative_time(commit, now) {
        let relative = display_time(commit, now);
        end = ui_text_small(frame, app, end + 8.0, row, &relative, p.text_dim, area);
    }
    // 上面是作者时间，提交者时间与它不同（拣选、变基或修改过的提交）时另外注明。
    if let Some(time) = &commit.committed_local {
        let committed = t!("git-log-details-committed", time = time.as_str());
        ui_text_small(frame, app, end + 8.0, row, &committed, p.text_dim, area);
    }
    y += 22.0;

    // 提交号（仅上下排列时写在这里；并排时已在详情标题栏左端）、父提交、子提交与所在分支：
    // 左侧标签统一按最长标签对齐，让各行首个内容从同一横坐标开始。
    let oid_in_header = parts.details_header.w > 0.0;
    let children = app.log_child_oids(view, commit);
    let branches_failed = details.is_some_and(|d| d.branches_failed);
    let parents_label = (!commit.parents.is_empty())
        .then(|| t!("git-log-details-parents", count = commit.parents.len()));
    let children_label =
        (!children.is_empty()).then(|| t!("git-log-details-children", count = children.len()));
    let mut label_w = 0.0_f32;
    for label in [
        (!oid_in_header).then(|| t!("git-log-details-commit")),
        parents_label.as_deref(),
        children_label.as_deref(),
        (!branches_failed).then(|| t!("git-log-details-branches")),
    ]
    .into_iter()
    .flatten()
    {
        label_w = label_w.max(frame.measure(Font::ui(size), label));
    }
    let value_x = x + label_w + 10.0;

    let has_oid_row = !oid_in_header || parents_label.is_some() || children_label.is_some();
    if has_oid_row {
        let mut px = x;
        if !oid_in_header {
            let row = Rect::new(x, y, width, 22.0);
            ui_text_small(
                frame,
                app,
                px,
                row,
                t!("git-log-details-commit"),
                p.text_dim,
                area,
            );
            let hovered = app.pointer.hover == Hover::Log(LogTarget::CopyOid);
            let oid_end = mono(
                app,
                frame,
                (value_x, row),
                short(&commit.oid),
                link(p, hovered),
                area,
            );
            hits.push((
                Rect::new(value_x - 2.0, y, oid_end - value_x + 4.0, 22.0).intersect(area),
                LogTarget::CopyOid,
            ));
            px = oid_end + 14.0;
        }
        if let Some(label) = &parents_label {
            draw_oid_group(
                app,
                frame,
                (label, &commit.parents, LogTarget::Parent),
                (x, value_x, &mut px, &mut y, width),
                (area, hits),
            );
        }
        if let Some(label) = &children_label {
            draw_oid_group(
                app,
                frame,
                (label, &children, LogTarget::Child),
                (x, value_x, &mut px, &mut y, width),
                (area, hits),
            );
        }
        y += 22.0;
    }
    if !branches_failed {
        y = draw_branches(app, frame, details, (x, value_x, y, width), area, hits);
    }

    // 改动的文件。
    y += 8.0;
    frame.rect_clipped(Rect::new(x, y, width, 1.0), 0.0, p.separator, area);
    y += 8.0;
    let Some(details) = details else {
        return y;
    };
    if let Some(error) = &details.error {
        let row = Rect::new(x, y, width, 22.0);
        ui_text_small(frame, app, x, row, error, p.warning, area);
        y += 26.0;
    }
    let Some(files) = &details.files else {
        // 刚开始取时先空着（`log_quiet`），一般马上就有，不会先显示提示再换掉。
        if !app.log_quiet() {
            let row = Rect::new(x, y, width, 22.0);
            let text = t!("git-log-details-loading-files");
            ui_text_small(frame, app, x, row, text, p.text_dim, area);
        }
        return y + 22.0;
    };
    draw_files(
        app,
        frame,
        files,
        (x, y, width),
        area,
        (hits, long_files),
        app.log_details_shown_file(view),
    )
}

/// 绘制一组带标签的提交号（父提交或子提交）：在行首时值从 `value_x` 对齐开始，同行跟在
/// 前一组后面时紧接标签画；放不下自动换行，并将 `px` 推进到下一组可开始的横坐标。
fn draw_oid_group(
    app: &App,
    frame: &mut Frame<'_>,
    (label, oids, target): (&str, &[String], impl Fn(usize) -> LogTarget),
    (x, value_x, px, y, width): (f32, f32, &mut f32, &mut f32, f32),
    (area, hits): (Rect, &mut Vec<(Rect, LogTarget)>),
) {
    let p = &*app.palette;
    let size = app.fonts.ui_small;
    let label_w = frame.measure(Font::ui(size), label);
    let first_w = frame.measure(Font::mono(size), short(&oids[0]));
    if *px > x && *px + label_w + 8.0 + first_w > x + width {
        *px = x;
        *y += 20.0;
    }
    let row = Rect::new(x, *y, width, 22.0);
    let label_end = ui_text_small(frame, app, *px, row, label, p.text_dim, area);
    let start = if *px == x { value_x } else { label_end + 8.0 };
    let mut cx = start;
    for (i, oid) in oids.iter().enumerate() {
        let text = short(oid);
        let w = frame.measure(Font::mono(size), text);
        if cx > start && cx + w > x + width {
            cx = start;
            *y += 20.0;
        }
        let row = Rect::new(x, *y, width, 22.0);
        let t = target(i);
        let hovered = app.pointer.hover == Hover::Log(t);
        let end = mono(app, frame, (cx, row), text, link(p, hovered), area);
        hits.push((
            Rect::new(cx - 2.0, *y, end - cx + 4.0, 22.0).intersect(area),
            t,
        ));
        cx = end + 8.0;
    }
    *px = cx + 6.0;
}

/// 详情里「所在分支」一项最多写几行，其余的收成「+N」。
const BRANCH_LINES: usize = 3;

/// 在 (`x`, `y`) 画包含这个提交的分支：标签「所在分支」，值从 `value_x` 开始依次写分支名，本地
/// 分支用正文色、远程分支用淡色，放不下换行，最多 [`BRANCH_LINES`] 行。还在查时写「正在查找…」，
/// 占着同样的一行，查到以后下面的文件列表不跳。返回下一行的位置。
fn draw_branches(
    app: &App,
    frame: &mut Frame<'_>,
    details: Option<&winc_editor::git::log::Details>,
    (x, value_x, mut y, width): (f32, f32, f32, f32),
    area: Rect,
    hits: &mut Vec<(Rect, LogTarget)>,
) -> f32 {
    let p = &*app.palette;
    let size = app.fonts.ui_small;
    let row = Rect::new(x, y, width, 22.0);
    let label = t!("git-log-details-branches");
    ui_text_small(frame, app, x, row, label, p.text_dim, area);
    let start = value_x;
    let Some(branches) = details.and_then(|d| d.branches.as_ref()) else {
        let text = t!("git-log-details-branches-loading");
        ui_text_small(frame, app, start, row, text, p.text_dim, area);
        return y + 22.0;
    };
    if branches.is_empty() {
        let text = t!("git-log-details-branches-none");
        ui_text_small(frame, app, start, row, text, p.text_muted, area);
        return y + 22.0;
    }
    let expanded =
        details.is_some_and(|d| app.git.log.branches_expanded.as_deref() == Some(d.oid.as_str()));
    let local = |name: &str| (app.git.branches.iter()).any(|b| !b.remote && b.name == name);
    let gap = frame.measure(Font::ui(size), "  ");
    let (mut bx, mut line) = (start, 1);
    let mut overflowed = false;
    for (i, name) in branches.iter().enumerate() {
        let w = frame.measure(Font::ui(size), name);
        if bx > start && bx + w > x + width {
            // 未展开且最后一行放不下：剩下的收成可点击的「等另外 N 个」。
            if !expanded && line == BRANCH_LINES {
                let more = t!("git-log-details-branches-more", count = branches.len() - i);
                let row = Rect::new(x, y, width, 22.0);
                let hovered = app.pointer.hover == Hover::Log(LogTarget::ToggleBranches);
                let end = ui_text_small(frame, app, bx, row, &more, link(p, hovered), area);
                let hit = Rect::new(bx, y, end - bx, 22.0).intersect(area);
                hits.push((hit, LogTarget::ToggleBranches));
                overflowed = true;
                break;
            }
            (bx, line) = (start, line + 1);
            y += 20.0;
        }
        let row = Rect::new(x, y, width, 22.0);
        let ink = if local(name) {
            p.text_muted
        } else {
            p.text_dim
        };
        let shown = truncate_end(frame, name, size, x + width - bx);
        bx = ui_text_small(frame, app, bx, row, &shown, ink, area) + gap;
    }
    if expanded && line > BRANCH_LINES && !overflowed {
        let collapse = t!("git-log-details-collapse");
        let w = frame.measure(Font::ui(size), collapse);
        if bx > start && bx + w > x + width {
            bx = start;
            y += 20.0;
        }
        let row = Rect::new(x, y, width, 22.0);
        let hovered = app.pointer.hover == Hover::Log(LogTarget::ToggleBranches);
        let end = ui_text_small(frame, app, bx, row, collapse, link(p, hovered), area);
        let hit = Rect::new(bx, y, end - bx, 22.0).intersect(area);
        hits.push((hit, LogTarget::ToggleBranches));
    }
    y + 22.0
}

/// 绘制比较两个版本时旧、新两行（提交号或分支名，后面是说明），返回其下的位置。
fn draw_compare_versions(
    app: &App,
    frame: &mut Frame<'_>,
    view: &LogView,
    compare: &winc_editor::git::log::Compare,
    (x, mut y, width): (f32, f32, f32),
    area: Rect,
) -> f32 {
    let p = &*app.palette;
    let sides = [
        (t!("git-compare-old"), &compare.from, &compare.from_name),
        (t!("git-compare-new"), &compare.to, &compare.to_name),
    ];
    for (label, rev, name) in sides {
        let row = Rect::new(x, y, width, 22.0);
        let end = ui_text_small(frame, app, x, row, label, p.text_dim, area) + 10.0;
        let commit = view.commits.iter().find(|c| rev_matches(c, rev));
        // 输入的分支名或标签名代替解析出的提交号显示。
        let shown = name.as_deref().unwrap_or(rev);
        let is_oid = matches!(shown.len(), 40 | 64) && shown.bytes().all(|b| b.is_ascii_hexdigit());
        let end = if is_oid {
            mono(app, frame, (end, row), short(shown), p.accent, area)
        } else {
            let badge = Badge {
                prefix: None,
                text: shown.to_owned(),
                fill: p.accent.alpha(p.accent.a * 0.16),
                ink: p.accent,
                prefix_ink: p.accent,
                mark: None,
                label_index: None,
                truncated: false,
            };
            draw_badge(app, frame, (end, row), &badge, area).right()
        };
        if let Some(commit) = commit {
            // 放不下的从末尾截短，不把半个字切在栏的右边缘。
            let clip = Rect::new(x, y, width, 22.0).intersect(area);
            let room = (x + width - end - 8.0).max(0.0);
            let subject = truncate_end(frame, &commit.subject, app.fonts.ui_small, room);
            ui_text_small(frame, app, end + 8.0, row, &subject, p.text_muted, clip);
        }
        y += 24.0;
    }
    y
}

/// 绘制分支比较的「甲 相对 乙」和右端的「交换两方」，返回其下的位置。看的是甲自分叉以来的
/// 改动；另一方的名称可以点击更换。
///
/// 名称写全：一行放不下时「相对 乙」换到下一行，单个名称仍放不下时在徽章内折行。
fn draw_branch_sides(
    app: &App,
    frame: &mut Frame<'_>,
    sides: &winc_editor::git::log::BranchSides,
    (x, y, width): (f32, f32, f32),
    area: Rect,
    hits: &mut Vec<(Rect, LogTarget)>,
) -> f32 {
    /// 徽章中一行文字的高度（逻辑像素）。
    const LINE: f32 = 18.0;
    let p = &*app.palette;
    let font = app.fonts.ui_small;
    let swap = Rect::new(x + width - 22.0, y, 22.0, 22.0);
    let against = t!("git-compare-against");
    // 另一方的徽章另有下拉箭头的位置。
    let named = [sides.reversed, !sides.reversed].map(|other| {
        let name = if other { &sides.label } else { &sides.current };
        (name, other, if other { 28.0 } else { 12.0 })
    });
    let names: f32 = (named.iter())
        .map(|(name, _, pad)| frame.measure(Font::ui(font), name) + pad)
        .sum();
    let one_line = names + frame.measure(Font::ui(font), against) + 16.0 <= swap.x - 8.0 - x;
    let (mut at, mut top, mut bottom) = (x, y, y);
    for (i, (name, other, pad)) in named.into_iter().enumerate() {
        if i == 1 {
            if !one_line {
                (at, top) = (x, bottom + 2.0);
            }
            let row = Rect::new(x, top, width, 22.0);
            at = ui_text_small(frame, app, at, row, against, p.text_dim, area) + 8.0;
        }
        // 与「交换两方」同一行时止于它的左侧。
        let right = if top == y { swap.x - 8.0 } else { x + width };
        let lines = wrap(frame, font, name, (right - at - pad).max(0.0));
        let widest = (lines.iter())
            .map(|line| frame.measure(Font::ui(font), line))
            .fold(0.0, f32::max);
        let pill = Rect::new(at, top + 2.0, widest + pad, LINE * lines.len() as f32);
        let hovered = other && app.pointer.hover == Hover::Log(LogTarget::CompareTarget);
        let fill = p
            .accent
            .alpha(p.accent.a * if hovered { 0.28 } else { 0.16 });
        frame.rect_clipped(pill, 4.0, fill, area);
        for (n, line) in lines.iter().enumerate() {
            let row = Rect::new(at, pill.y + LINE * n as f32, pill.w, LINE);
            ui_text_small(frame, app, at + 6.0, row, line, p.accent, area);
        }
        if other {
            let chevron = (pill.right() - 10.0, pill.y + pill.h / 2.0);
            icons::chevron(frame, chevron, 6.0, Direction::Down, p.accent, area);
            hits.push((pill.intersect(area), LogTarget::CompareTarget));
        }
        (at, bottom) = (pill.right() + 8.0, pill.bottom());
    }
    let hovered = app.pointer.hover == Hover::Log(LogTarget::CompareSwap);
    draw_button(frame, p, swap, area, hovered, false);
    icons::swap(frame, center(swap), p.text_muted, area);
    hits.push((swap.intersect(area), LogTarget::CompareSwap));
    bottom + 4.0
}

/// 绘制比较时的详情：比较两个版本时是旧、新两边，分支比较时是两方和分叉点；下面是改了的文件。
///
/// 返回内容底部的位置（逻辑像素）。
fn draw_compare(
    app: &App,
    frame: &mut Frame<'_>,
    view: &LogView,
    compare: &winc_editor::git::log::Compare,
    area: Rect,
    (hits, long_files): (&mut Vec<(Rect, LogTarget)>, &mut Vec<usize>),
) -> f32 {
    let p = &*app.palette;
    let x = area.x + PAD;
    let width = area.w - 2.0 * PAD;
    let mut y = area.y + details_top(app.fonts.line_height) - drawn_scroll(view.details_scroll);
    let row = Rect::new(x, y, width, 24.0);
    match &compare.branches {
        Some(sides) => {
            let title = t!("git-compare-branches-title");
            ui_text(frame, app, x, row, title, p.text, area);
            y += 30.0;
            y = draw_branch_sides(app, frame, sides, (x, y, width), area, hits);
            let row = Rect::new(x, y, width, 22.0);
            let forked = t!("git-compare-forked", commit = short(&compare.from));
            ui_text_small(frame, app, x, row, &forked, p.text_dim, area);
            y += 24.0;
        }
        None => match compare.commits {
            Some(count) => {
                let title = t!("git-compare-range-title", count = count);
                ui_text(frame, app, x, row, &title, p.text, area);
                y += 30.0;
            }
            None => {
                ui_text(frame, app, x, row, t!("git-compare-title"), p.text, area);
                y += 30.0;
                y = draw_compare_versions(app, frame, view, compare, (x, y, width), area);
            }
        },
    }
    let row = Rect::new(x, y, width, 20.0);
    // 选中几个提交时 `Esc` 只留下当前的提交，不是退出一个比较。
    let esc = match compare.commits {
        Some(_) => t!("git-log-hint-exit-multi"),
        None => t!("git-log-hint-exit-compare"),
    };
    let items: [(String, &str); 3] = if app.git.log.file.is_some() {
        [
            ("↑↓".into(), t!("git-log-hint-select-file")),
            (t!("common-key-enter").into(), t!("git-log-hint-open-diff")),
            ("←".into(), t!("git-log-hint-return")),
        ]
    } else {
        [
            ("Tab".into(), t!("git-log-hint-file-list")),
            ("Esc".into(), esc),
            (
                t!("git-log-hint-click").into(),
                t!("git-log-hint-view-commit"),
            ),
        ]
    };
    draw_hints(app, frame, row, &items, area);
    y += 30.0;
    frame.rect_clipped(Rect::new(x, y, width, 1.0), 0.0, p.separator, area);
    y += 10.0;
    if let Some(error) = &compare.error {
        let row = Rect::new(x, y, width, 22.0);
        ui_text_small(frame, app, x, row, error, p.warning, area);
        return y + 22.0;
    }
    match &compare.files {
        Some(files) if files.is_empty() => {
            let row = Rect::new(x, y, width, 22.0);
            // 分支比较只看一方的改动：它没有改动时两个版本仍可以不同。
            let note = match compare.branches {
                Some(_) => t!("git-compare-branches-unchanged"),
                None => t!("git-compare-no-differences"),
            };
            ui_text_small(frame, app, x, row, note, p.text_dim, area);
            y + 22.0
        }
        Some(files) => draw_files(
            app,
            frame,
            files,
            (x, y, width),
            area,
            (hits, long_files),
            app.log_details_shown_file(view),
        ),
        None if app.log_quiet() => y,
        None => {
            let row = Rect::new(x, y, width, 22.0);
            ui_text_small(
                frame,
                app,
                x,
                row,
                t!("git-compare-comparing"),
                p.text_dim,
                area,
            );
            y + 22.0
        }
    }
}

/// 绘制详情一栏最下面一行快捷键提示：如何用键盘进入文件列表，以及 `⌘` 单击逐个选中几个
/// 提交。
///
/// 不画在 `draw_details` 里：换选中的提交时详情的内容淡入（`DETAILS_FADE`），这一行和提交
/// 无关，跟着淡入会使每次点击都闪烁一次。比较、合并查看时提示在比较的内容里，这里不画。
pub(super) fn draw_details_footer(
    app: &App,
    frame: &mut Frame<'_>,
    view: &LogView,
    parts: &LogParts,
) {
    let p = &*app.palette;
    let area = parts.details;
    if area.w <= 0.0
        || area.h < DETAILS_FOOTER
        || view.commits.is_empty()
        || view.compare.is_some()
        || view.selected.is_none()
    {
        return;
    }
    let row = Rect::new(
        area.x,
        area.bottom() - DETAILS_FOOTER,
        area.w,
        DETAILS_FOOTER,
    );
    frame.rect(Rect::new(area.x, row.y, area.w, 1.0), p.separator);
    let mut items: Vec<(String, &str)> = if app.git.log.file.is_some() {
        vec![
            ("↑↓".into(), t!("git-log-hint-select-file")),
            (t!("common-key-enter").into(), t!("git-log-hint-open-diff")),
            ("←".into(), t!("git-log-hint-return")),
        ]
    } else {
        vec![
            ("Tab".into(), t!("git-log-hint-file-list")),
            (
                t!("git-log-hint-double-click").into(),
                t!("git-log-hint-open-diff"),
            ),
            (
                t!("git-log-hint-cmd-click", key = COMMAND),
                t!("git-log-hint-multi-select"),
            ),
        ]
    };
    // 顺着线、父提交跳过以后：显示如何返回。
    if !app.git.log.back.is_empty()
        && let Some(key) = winc_keymap::shortcut(Action::GoBack)
    {
        items.insert(0, (key, t!("git-log-hint-go-back")));
    }
    let hints = Rect::new(area.x + PAD, row.y, area.w - 2.0 * PAD, row.h);
    draw_hints(app, frame, hints, &items, row);
}

/// 绘制一行快捷键提示：每一项是一个键帽加淡色的动作，项与项之间隔开 `GAP` 逻辑像素；放不下
/// 时从后往前去掉整项，不截半句。
///
/// 键和说明分开画：键在键帽里，说明在右侧，扫视时容易找到按键。
pub(super) fn draw_hints(
    app: &App,
    frame: &mut Frame<'_>,
    row: Rect,
    items: &[(String, &str)],
    clip: Rect,
) {
    /// 键帽的高度（逻辑像素，取自调参）。
    const CAP_H: f32 = 18.0;
    /// 键帽里文字左右的留白（逻辑像素，取自调参）。
    const CAP_PAD: f32 = 6.0;
    /// 相邻两项之间的间隔（逻辑像素，取自调参）。
    const GAP: f32 = 14.0;
    let p = &*app.palette;
    let size = app.fonts.ui_small;
    let widths: Vec<(f32, f32)> = items
        .iter()
        .map(|(key, label)| {
            let cap = frame.measure(Font::ui(size), key) + 2.0 * CAP_PAD;
            (cap, frame.measure(Font::ui(size), label))
        })
        .collect();
    let mut count = items.len();
    let total = |n: usize| -> f32 {
        widths[..n].iter().map(|(c, l)| c + 5.0 + l).sum::<f32>() + GAP * n.saturating_sub(1) as f32
    };
    while count > 0 && total(count) > row.w {
        count -= 1;
    }
    let mut x = row.x;
    for ((key, label), (cap_w, _)) in items.iter().zip(&widths).take(count) {
        let cap = Rect::new(x, (row.y + (row.h - CAP_H) / 2.0).round(), *cap_w, CAP_H);
        frame.rect_clipped(cap, 4.0, p.selected_inactive, clip);
        ui_text_small(frame, app, cap.x + CAP_PAD, cap, key, p.text_muted, clip);
        x = ui_text_small(frame, app, cap.right() + 5.0, row, label, p.text_dim, clip) + GAP;
    }
}

/// 新选的提交的详情还没取齐、又刚开始取（`log_quiet`）时继续显示上一个提交和它的详情。
fn held_details<'a>(
    app: &App,
    view: &'a LogView,
    selected: &Commit,
) -> Option<(&'a Commit, &'a winc_editor::git::log::Details)> {
    let current = view.details.as_ref().filter(|d| d.matches(selected));
    let ready = current.is_some_and(|d| d.files.is_some() || d.error.is_some());
    view.previous
        .as_ref()
        .filter(|_| !ready && app.log_quiet())
        .and_then(|d| Some((view.commits.iter().find(|c| d.matches(c))?, d)))
}

/// 详情一栏这一帧画的是哪个提交：比较两个版本时、没选中时为 `None`。
///
/// 返回值与上一帧不同时，详情内容淡入。
pub(super) fn shown_oid(app: &App, view: &LogView) -> Option<String> {
    if view.compare.is_some() {
        return None;
    }
    let selected = view.selected.and_then(|i| view.commits.get(i))?;
    let commit = held_details(app, view, selected).map_or(selected, |(c, _)| c);
    Some(commit.oid.clone())
}

/// 在详情里画一行可以选中复制的字，记进 `runs`（`App::log_text_at` 按它找字）。
///
/// 这一行有选中的部分时先铺上选区的底色（与编辑区的选区同一个颜色）。坐标是逻辑像素，
/// 返回字的右端 x。`text` 是（这一行的字，段号，段内起点，见 [`TextRun`]），`style` 是
/// （字号，颜色，是不是上一行折下来的，截短时完整的原文）。
fn selectable(
    app: &App,
    frame: &mut Frame<'_>,
    runs: &mut Vec<TextRun>,
    (x, row): (f32, Rect),
    (text, block, start): (&str, usize, usize),
    (size, color, soft, full): (f32, Color, bool, Option<&str>),
    clip: Rect,
) -> f32 {
    let mut edges = Vec::with_capacity(text.len());
    let (mut right, mut buf) = (x, [0u8; 4]);
    for c in text.chars() {
        right += frame.measure(Font::ui(size), c.encode_utf8(&mut buf));
        edges.push(right);
    }
    let run = TextRun {
        row,
        x,
        text: text.to_owned(),
        edges,
        full: full.map(str::to_owned),
        soft,
        block,
        start,
    };
    if let Some((from, to)) = app.log_selected_chars(&run) {
        let left = if from == 0 { x } else { run.edges[from - 1] };
        let band = Rect::new(left, row.y + 1.0, run.edges[to - 1] - left, row.h - 2.0);
        frame.rect_clipped(band, 2.0, app.palette.selection, clip);
    }
    runs.push(run);
    if size == app.fonts.ui {
        ui_text(frame, app, x, row, text, color, clip)
    } else {
        ui_text_small(frame, app, x, row, text, color, clip)
    }
}

/// 提交 `commit` 是不是版本 `rev`：提交号相同，或者 `rev` 是指着它的分支、标签、`HEAD`。
pub(super) fn rev_matches(commit: &Commit, rev: &str) -> bool {
    commit.oid == rev
        || commit.refs.iter().any(|r| match r {
            Ref::Head(name) | Ref::Branch(name) | Ref::Remote(name) | Ref::Tag(name) => name == rev,
            Ref::Detached => rev == "HEAD",
        })
        || (rev == "HEAD" && commit.refs.iter().any(|r| matches!(r, Ref::Head(_))))
}
