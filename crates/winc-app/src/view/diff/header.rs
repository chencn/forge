//! 差异视图的提交说明条与两侧标题栏。

use super::*;

/// 绘制标题栏上方的提交说明条：左边是文件栏的开关、提交号、说明和作者、时间，右边是
/// 「返回日志」。不是从日志打开的差异时没有。
pub(super) fn draw_banner(
    app: &App,
    frame: &mut Frame<'_>,
    view: &DiffView,
    parts: &DiffParts,
    hits: &mut Vec<(Rect, DiffTarget)>,
) {
    let Some(banner) = &view.banner else {
        return;
    };
    let p = &*app.palette;
    let bar = parts.banner;
    frame.surface(bar, p.sidebar_bg);
    frame.rect(
        Rect::new(bar.x, bar.bottom() - 1.0, bar.w, 1.0),
        p.separator,
    );
    let size = app.fonts.ui_small;
    let y = bar.y + (bar.h - BUTTON) / 2.0;
    // 这一行字号不同的几段文字（提交号、说明、作者和时间、「返回日志」）共用说明的基线。
    let baseline = ui_baseline(app, bar, app.fonts.ui);

    // 右端是「返回日志」：日志已在底部面板展开可见时省略，避免冗余并留出更多说明宽度。
    let lit = |target| app.pointer.hover == Hover::Diff(target);
    let show_back = !(app.git.panel.docked && app.git.panel.open);
    let right_limit = if show_back {
        let back_text = t!("git-log-diff-back");
        let back_w = frame.measure(Font::ui(size), back_text) + 30.0;
        let back = Rect::new(bar.right() - 10.0 - back_w, y, back_w, BUTTON);
        draw_button(frame, p, back, bar, lit(DiffTarget::BannerBack), false);
        let ink = if lit(DiffTarget::BannerBack) {
            p.text
        } else {
            p.text_muted
        };
        icons::chevron(
            frame,
            (back.x + 11.0, back.y + back.h / 2.0),
            7.0,
            Direction::Left,
            ink,
            back,
        );
        frame.text(
            Font::ui(size),
            (back.x + 20.0, baseline),
            back_text,
            ink,
            back,
        );
        hits.push((back, DiffTarget::BannerBack));
        back.x - 14.0
    } else {
        bar.right() - 12.0
    };
    // 左端是文件栏的开关，在文件栏正上方：位置、画法与日志的分支面板开关相同，展开时按下。
    let toggle = Rect::new(bar.x + 8.0, y, BUTTON, BUTTON);
    // 按要切换到的状态画：收起途中按钮已经弹起，展开途中已经按下。
    let on = app.log_files_open() && parts.files_w > 0.0;
    let hovered = lit(DiffTarget::FilesToggle);
    draw_button(frame, p, toggle, bar, hovered, on);
    let ink = if hovered || on { p.text } else { p.text_muted };
    icons::sidebar(frame, center(toggle), on, ink, toggle);
    hits.push((toggle, DiffTarget::FilesToggle));

    // 左边：图标、提交号、说明、作者和时间；放不下时从说明往后截短。
    let clip = Rect::new(bar.x, bar.y, (right_limit - bar.x).max(0.0), bar.h);
    let x = toggle.right() + 10.0;
    icons::history(frame, (x + 6.0, bar.y + bar.h / 2.0), p.text_muted, clip);
    let x = x + 20.0;
    let version = &banner.version;
    let end = frame.text(Font::mono(size), (x, baseline), version, p.text_muted, clip);
    let mut x = end + 10.0;
    if !banner.subject.is_empty() {
        let room = (clip.right() - x).max(0.0);
        let subject = ellipsize(frame, &banner.subject, app.fonts.ui, room);
        x = frame.text(
            Font::ui(app.fonts.ui),
            (x, baseline),
            &subject,
            p.text,
            clip,
        ) + 10.0;
    }
    if !banner.detail.is_empty() {
        let room = (clip.right() - x).max(0.0);
        let detail = ellipsize(frame, &banner.detail, size, room);
        frame.text(Font::ui(size), (x, baseline), &detail, p.text_dim, clip);
    }
}

/// 标题栏里一侧的标题至少要有的宽度（逻辑像素，含锁图标）；更窄时不写这一侧的标题。
const TITLE_MIN: f32 = 64.0;

/// 绘制标题栏：两侧标题、改动处数与增删行数，右端是布局切换、折叠开关和导航按钮。
pub(super) fn draw_header(
    app: &App,
    frame: &mut Frame<'_>,
    view: &DiffView,
    parts: &DiffParts,
    scroll: f64,
    hits: &mut Vec<(Rect, DiffTarget)>,
) {
    let p = &*app.palette;
    let header = parts.header;
    frame.surface(header, p.editor_bg);
    frame.rect(
        Rect::new(header.x, header.bottom() - 1.0, header.w, 1.0),
        p.separator,
    );

    // 右端从右往左依次为：合并差异视图（提交视图中的文件）、布局切换、折叠开关、下一个文件与
    // 上一个文件（可跨文件导航时）、下一处、上一处、打开文件（有对应的文件时）。布局切换和折叠
    // 开关按状态更换图标，不绘制按下状态；合并差异视图是设置的开关，开着时绘制按下状态。
    let y = header.y + (header.h - BUTTON) / 2.0;
    let mut right = header.right() - 10.0;
    let files = [DiffTarget::NextFile, DiffTarget::PreviousFile];
    let files = files.iter().copied().filter(|_| app.diff_steps_files());
    let open = view.file_path().map(|_| DiffTarget::OpenFile);
    // 提交视图中文件的差异：最右端是「合并差异视图」开关，打开后换成「未提交的更改」。
    let combined = app.diff_combinable().then_some(DiffTarget::Combined);
    let combined_on = app.config.git_combined_diff == Some(true);
    let text_only = |targets: [DiffTarget; 2]| targets.into_iter().filter(|_| view.image.is_none());
    let targets = combined
        .into_iter()
        .chain(text_only([DiffTarget::Layout, DiffTarget::Collapse]))
        .chain(files)
        .chain(text_only([DiffTarget::Next, DiffTarget::Previous]))
        .chain(open);
    for target in targets {
        let rect = Rect::new(right - BUTTON, y, BUTTON, BUTTON);
        right = rect.x - 2.0;
        draw_button(
            frame,
            p,
            rect,
            header,
            app.pointer.hover == Hover::Diff(target),
            target == DiffTarget::Combined && combined_on,
        );
        let c = center(rect);
        match target {
            DiffTarget::Previous => {
                icons::chevron(frame, c, 8.0, Direction::Up, p.text_muted, rect)
            }
            DiffTarget::Next => icons::chevron(frame, c, 8.0, Direction::Down, p.text_muted, rect),
            DiffTarget::PreviousFile => {
                icons::chevron(frame, c, 8.0, Direction::Left, p.text_muted, rect)
            }
            DiffTarget::NextFile => {
                icons::chevron(frame, c, 8.0, Direction::Right, p.text_muted, rect)
            }
            // 同提交视图文件行上的「打开文件」。
            DiffTarget::OpenFile => icons::open_file(frame, c, p.text_muted, rect),
            // 图标表示点击后切换到的布局。
            DiffTarget::Layout if view.is_unified() => {
                icons::split(frame, c, p.text_muted, rect);
            }
            DiffTarget::Layout => icons::single_column(frame, c, p.text_muted, rect),
            DiffTarget::Combined if combined_on => icons::files(frame, c, 1.0, p.text, rect),
            DiffTarget::Combined => icons::files(frame, c, 1.0, p.text_muted, rect),
            _ if view.shows_folds() => icons::expand_all(frame, c, p.text_muted, rect),
            _ => icons::collapse_all(frame, c, p.text_muted, rect),
        }
        hits.push((rect, target));
    }

    // 按钮左侧为增删行数，再往左为当前处序号和总处数；图片差异显示图片尺寸的变化。
    right -= 10.0;
    if view.is_identical() {
        let text = t!("editor-diff-identical");
        let w = frame.measure(Font::ui(app.fonts.ui_small), text);
        right -= w;
        ui_text_small(frame, app, right, header, text, p.text_muted, header);
    } else if view.image.is_none() {
        let (added, removed) = view.stats();
        let at = view.current_hunk(scroll).unwrap_or(0);
        let parts_text = [
            (format!("−{removed}"), p.git_deleted),
            (format!("+{added}"), p.git_added),
            (format!("{} / {}", at + 1, view.hunks.len()), p.text_muted),
        ];
        for (text, color) in &parts_text {
            let w = frame.measure(Font::ui(app.fonts.ui_small), text);
            right -= w;
            ui_text_small(frame, app, right, header, text, *color, header);
            right -= 8.0;
        }
    }
    let stats_left = right - 8.0;

    // 两侧的标题分别从各自文字区的左边开始，右侧标题不遮挡统计；只读一侧的标题前显示锁图标。
    // 单栏只有一个文字区，两个标题依次排列，中间以箭头分隔。
    let mut after = None;
    for (side, pane) in parts.panes.iter().enumerate() {
        let title = if side == LEFT { &view.old } else { &view.new };
        let end = pane.text.right().min(stats_left);
        // 开着逐行追溯时右侧的文字区往右移了：标题从右半边（追溯一栏）的左边开始。
        let start = match (view.is_unified(), side) {
            (false, RIGHT) if pane.blame.w > 0.0 => pane.blame.x,
            _ => pane.text.x,
        };
        let clip = Rect::new(start, header.y, (end - start).max(0.0), header.h);
        let mut x = match after {
            Some(end) => ui_text(frame, app, end + 8.0, header, "→", p.text_dim, clip) + 8.0,
            None => start + DIFF_TEXT_PAD,
        };
        // 差异很窄、标题挤在统计前面写不下几个字时不写，不画出被截掉一半的字。
        if clip.right() - x < TITLE_MIN {
            continue;
        }
        let source = view
            .editable_path(side)
            .and_then(|path| app.file_compare_document(path));
        if view.editable_path(side).is_none() || source.is_some_and(|doc| !doc.text_editable()) {
            icons::lock(
                frame,
                (x + 4.0, header.y + header.h / 2.0),
                p.text_dim,
                clip,
            );
            x += 15.0;
        }
        // 「HEAD · 7ca683c」「工作区 · 未保存」：前半部分表示版本，用正常字色；
        // 后半部分为补充说明，用淡色。
        if view.file_pair.is_some() && source.is_some_and(|doc| doc.is_dirty()) {
            x = ui_text(frame, app, x, header, "●", p.text_muted, clip) + 6.0;
        }
        let (main, rest) = match title.title.split_once(" · ") {
            Some((main, rest)) => (main, Some(rest)),
            None => (title.title.as_str(), None),
        };
        let main = ellipsize(frame, main, app.fonts.ui, (clip.right() - x).max(0.0));
        let mut end = ui_text(frame, app, x, header, &main, p.text, clip);
        if let Some(rest) = rest {
            let rest = format!(" · {rest}");
            end = ui_text(frame, app, end, header, &rest, p.text_dim, clip);
        }
        // 文件路径显示在第一个标题之后（单栏显示在最后），过长时从中间截短。
        if side == if view.is_unified() { RIGHT } else { LEFT } {
            let path = view.repo_path.as_deref().map(|path| {
                let root = app.git.root.as_deref();
                let relative = root
                    .and_then(|root| path.strip_prefix(root).ok())
                    .unwrap_or(path);
                relative.display().to_string()
            });
            if let Some(path) = path {
                let x = end + 12.0;
                let path = ellipsize(
                    frame,
                    &path,
                    app.fonts.ui_small,
                    (clip.right() - x).max(0.0),
                );
                ui_text_small(frame, app, x, header, &path, p.text_dim, clip);
            }
        }
        after = view.is_unified().then_some(end);
    }
}
