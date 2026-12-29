//! Git 日志标签的绘制：顶部标题栏分成与分支面板、提交列表、详情一栏对齐的三段，左侧为提交
//! 列表（提交图、引用徽章、说明、作者、时间），右侧一栏为选中提交的详情（说明、作者、时间、
//! 提交号、父提交、改动的文件和增删行数）。
//!
//! 交互逻辑位于 `crate::app::git::log`。列表每个提交占一行，行高等于编辑区的行高（逻辑像素），
//! 滚动使用文档的通用逻辑；详情一栏单独滚动。

mod badges;
mod branches;
mod details;
pub(in crate::view) mod files;
mod graph;
mod refs_popover;

use badges::*;
pub(in crate::view::git) use badges::{badges, badges_width, draw_badges, fit_badges};
use branches::*;
use details::*;
use files::*;
use graph::*;
pub(in crate::view::git) use graph::{GraphStyle, draw_graph_row};
pub(in crate::view) use refs_popover::draw_refs_popover;

use std::f32::consts::{FRAC_PI_2, PI};
use std::ops::Range;
use std::time::{SystemTime, UNIX_EPOCH};

use cpui_render::{Font, Stroke};
use winc_core::graph::GraphRow;
use winc_editor::git::log::LogView;
use winc_editor::git::{BranchScope, Change, Commit, Ref};
use winc_i18n::t;

use crate::app::Focus;
use crate::app::git::log::{
    AUTHOR_PAD, AVATAR_W, LOG_FILTER_GAP, LOG_LIST_PAD, LogColumn, LogParts, LogPill, LogTarget,
    SUBJECT_MIN, TextRun, details_top, display_time, is_relative_time, list_time, log_author_width,
    short, since_label,
};
use crate::app::{StatusEntry, StatusRow};
use crate::icons::Direction;
use crate::view::workspace::sidebar::git_color;
use crate::view::*;
use winc_editor::DocumentId;
use winc_editor::git::LogQuery;
use winc_keymap::Action;
use winc_layout::editor_content_height;

/// 提交图中相邻两条车道的间距（逻辑像素）。
pub(in crate::view::git) const LANE: f32 = 12.0;
/// 提交图线条的粗细（逻辑像素）。
///
/// 取自调参：多条车道并排时仍可区分，在浅色底上走向清晰，且不比说明文字的笔画更重。
pub(in crate::view::git) const GRAPH_LINE: f32 = 1.5;
/// 换车道的线在拐弯处的圆角半径（逻辑像素）。
const CORNER: f32 = 6.0;
/// 拐弯处圆弧的折线近似段数（段）：段数越多越圆滑，绘制开销也越大。
const CORNER_STEPS: usize = 6;
/// 选中提交时，不在选中提交所在线上的线和圆点保留的不透明度（0 到 1）。
///
/// 取自调参：淡化后仍可辨认走向和颜色，同时选中的线更突出。
const GRAPH_FADED: f32 = 0.55;
/// 提交图最多绘制的车道数（条）：超出的车道压缩在最右侧，避免提交说明的可用宽度被占满。
const MAX_LANES: usize = 10;
/// 时间一列中时间左边的留白（逻辑像素），与作者一列隔开。
const DATE_PAD: f32 = 12.0;
/// 一行徽章放不下全名时单个引用徽章的最小上限（逻辑像素）；列表宽且空间足够时按全名绘制。
const BADGE_MAX: f32 = 160.0;
/// 截短后徽章的最小宽度（逻辑像素）；更窄时无法辨认引用名，改为计入「+N」。
const BADGE_MIN: f32 = 64.0;
/// 一行中引用徽章占说明区宽度的最大比例（0 到 1）。
///
/// 多个分支、远程分支、标签指向同一提交时，说明仍保留足够的宽度；放不下的徽章合并为「+N」。
pub(in crate::view::git) const BADGE_SHARE: f32 = 0.50;
/// 相邻两个徽章之间、徽章与说明之间的间隔（逻辑像素）。
pub(in crate::view::git) const BADGE_GAP: f32 = 6.0;
/// 详情一栏的左右留白（逻辑像素）。
const PAD: f32 = 18.0;
/// 详情中文件列表每行的高度（逻辑像素）。
const FILE_ROW: f32 = crate::app::git::log::LOG_FILE_ROW;

/// 绘制日志文档 `id`：编辑区的日志标签，或 Git 面板中的日志（见 `App::log_area`）。
pub(in crate::view) fn draw_log(app: &mut App, frame: &mut Frame<'_>, id: DocumentId) {
    let parts = app.log_parts();
    if !app.git.panel.docked {
        let title = app
            .log_document(id)
            .and_then(|doc| doc.title.clone())
            .unwrap_or_default();
        let area = app.layout.editor;
        let bg = app.palette.editor_bg;
        frame.surface(area, bg);
        super::panel::draw_editor_header(app, frame, &title);
    }
    let lh = app.fonts.line_height;
    let Some((scroll, rows)) = app
        .log_document(id)
        .map(|doc| (drawn_scroll_line(doc.scroll_line, lh), doc.row_count()))
    else {
        return;
    };
    let first = scroll.floor().max(0.0) as usize;
    let visible = (parts.list.h / lh).ceil() as usize + 1;
    // 可见范围接近已读取的最后一个提交时，继续读取下一批。
    app.log_near_end(id, first + visible);

    let mut hits = Vec::new();
    let mut clipped = None;
    let mut author_room = 0.0;
    let mut refs_room = 0.0;
    let mut long_files = Vec::new();
    let mut long_branches = Vec::new();
    let mut truncated_badges = Vec::new();
    let mut runs = Vec::new();
    let details_bottom;
    let branches_max;
    let rail_max;
    let shown = (app.log_document(id))
        .and_then(|d| d.log.as_deref())
        .and_then(|view| shown_oid(app, view));
    app.note_log_details_shown(shown);
    {
        let p = &*app.palette;
        frame.surface(app.log_area(), p.editor_bg);
    }
    // 筛选输入框需要更新自身的排版状态（供点击、拖选使用），因此先单独绘制。
    app.sync_log_filter();
    let search = draw_search(app, frame, &parts);
    hits.push((search, LogTarget::Search));
    let branch_search = draw_branch_search(app, frame, &parts);
    if branch_search.w > 0.0 {
        hits.push((branch_search, LogTarget::BranchSearch));
    }
    let pills = match app.log_document(id).and_then(|d| d.log.as_deref()) {
        Some(view) => {
            // 放不下时各下拉只写名字（见 `draw_header`）。
            let room = parts.header_limit() - (search.right() + LOG_FILTER_GAP);
            let chip = file_chip(app, frame, &view.query).map_or(0.0, |(_, w)| w + 4.0);
            let full = log_pills(app, frame, view, false);
            let need = full.iter().map(|e| e.width + 4.0).sum::<f32>() + chip;
            if need > room {
                log_pills(app, frame, view, true)
            } else {
                full
            }
        }
        None => Vec::new(),
    };
    let animate = app.animate_status();
    let pills = app.git.log.pills.sync(&LogPill::ALL, pills, animate);
    fit_log_author(app, frame, id);
    fit_log_date(app, frame);
    let names = app.animate_log_names();
    app.git.log.details_names.begin_frame(names);
    app.git.log.branch_names.begin_frame(names);
    {
        let app = &*app;
        let Some(view) = app.log_document(id).and_then(|d| d.log.as_deref()) else {
            return;
        };
        rail_max = draw_rail(app, frame, &parts, &mut hits);
        draw_header(app, frame, view, &parts, (search, &pills), &mut hits);
        let measured = (
            &mut clipped,
            &mut author_room,
            &mut refs_room,
            &mut truncated_badges,
        );
        draw_list(app, frame, view, &parts, scroll, &mut hits, measured);
        // 分支面板放不下的名字可以伸到提交列表上面，后画。
        branches_max = draw_branches(app, frame, view, &parts, (&mut hits, &mut long_branches));
        // 切换到另一个提交时内容淡入（`App::note_log_details_shown`）。
        draw_details_footer(app, frame, view, &parts);
        let opacity = app.git.log.fade.map_or(1.0, |c| 0.4 + 0.6 * c.progress());
        details_bottom = frame.with_opacity(opacity, |frame| {
            draw_details(
                app,
                frame,
                view,
                &parts,
                (&mut hits, &mut long_files, &mut runs),
            )
        });
    }
    app.git.log.details_names.end_frame();
    app.git.log.branch_names.end_frame();
    // 详情一栏的最大滚动位置：内容下方留 16 逻辑像素，使底部的提示行（高 30 逻辑像素）不遮挡
    // 最后一行内容。
    let details = parts.details;
    if let Some(view) =
        (app.git.panel.doc_mut(&mut app.editor, id)).and_then(|d| d.log.as_deref_mut())
    {
        let content = details_bottom + view.details_scroll - details.y + 16.0;
        let max = (content - (details.h - 30.0)).max(0.0);
        app.git.log.details_max = max;
        view.details_scroll = view.details_scroll.min(max);
    }
    app.git.log.branches_max = branches_max;
    app.git.log.branches_scroll = app.git.log.branches_scroll.min(branches_max);
    app.git.log.rail_max = rail_max;
    app.git.log.rail_scroll = app.git.log.rail_scroll.min(rail_max);
    app.git.log.long_branches = long_branches;
    // 分支面板的滚动条贴在面板右边，与侧栏各列表相同。
    let panel = parts.branches;
    if panel.w > 0.0 {
        let track = Rect::new(panel.x, panel.y, panel.w - 1.0, panel.h);
        let scroll = app.git.log.branches_scroll;
        let content = branches_max + panel.h;
        draw_scrollbar(
            app,
            frame,
            ScrollArea::LogBranches,
            0,
            track,
            scroll,
            content,
        );
    }
    app.hits.log = hits;
    app.git.log.clipped = clipped;
    app.git.log.author_room = author_room;
    app.git.log.refs_room = refs_room;
    app.git.log.long_files = long_files;
    app.git.log.truncated_badges = truncated_badges;
    app.git.log.runs = runs;

    // 列表的滚动条紧贴列表右边缘。
    let top = {
        let view = app.log_document(id).and_then(|d| d.log.as_deref());
        let extra = view.is_some_and(|v| app.log_uncommitted(v) > 0);
        LOG_LIST_PAD + if extra { lh } else { 0.0 }
    };
    let content = editor_content_height(rows, parts.list.h, lh) + top;
    // 面板中的日志有自己的滚动条，拖动时不作用于编辑区的文档。
    let area = match app.git.panel.docked {
        true => ScrollArea::GitPanel,
        false => ScrollArea::Editor,
    };
    draw_scrollbar(
        app,
        frame,
        area,
        id.0,
        parts.list,
        (scroll * f64::from(lh)) as f32,
        content,
    );
}

/// 绘制列表标题栏的提交筛选输入框，返回其位置（窗口坐标，逻辑像素）。
fn draw_search(app: &mut App, frame: &mut Frame<'_>, parts: &LogParts) -> Rect {
    let search = parts.search();
    let placeholder = match winc_keymap::shortcut(Action::Find) {
        Some(key) => {
            let with_key = t!("git-log-filter-placeholder-key", key = key);
            let room = (search.w - 32.0).max(0.0);
            if frame.measure(Font::ui(app.fonts.ui), &with_key) <= room {
                with_key
            } else {
                t!("git-log-filter-placeholder").to_owned()
            }
        }
        None => t!("git-log-filter-placeholder").to_owned(),
    };
    let mut field = std::mem::take(&mut app.git.log.filter);
    let base = app.palette.editor_bg;
    let focus = Focus::LogFilter;
    draw_search_field(app, frame, search, base, &mut field, focus, &placeholder);
    app.git.log.filter = field;
    search
}

/// 菜单、分支面板和提交详情中的仓库标记与列表色条使用同一颜色。
pub(super) fn repository_dot(
    app: &App,
    frame: &mut Frame<'_>,
    root: &std::path::Path,
    x: f32,
    row: Rect,
    clip: Rect,
) {
    let ink = app.palette.git_lane(app.log_repository_color(root));
    frame.rect_clipped(
        Rect::new(x - 3.0, center(row).1 - 3.0, 6.0, 6.0),
        3.0,
        ink,
        clip,
    );
}

/// 多仓库时保留分支树所属仓库的名称，输入搜索词时仍可识别来源。
fn draw_branch_search(app: &mut App, frame: &mut Frame<'_>, parts: &LogParts) -> Rect {
    let mut search = parts.branch_search();
    if search.w <= 0.0 {
        return search;
    }
    if app.log_view().is_some_and(|v| !v.repositories.is_empty())
        && let Some(root) = app.git.root.as_deref()
    {
        let size = app.fonts.ui_small;
        let name = app.git_current_repository_name();
        let room = (search.w * 0.42 - 20.0).max(0.0);
        let shown = ellipsize(frame, &name, size, room);
        let width = frame.measure(Font::ui(size), &shown);
        if width > 0.0 {
            repository_dot(app, frame, root, search.x + 5.0, search, search);
            ui_text_small(
                frame,
                app,
                search.x + 14.0,
                search,
                &shown,
                app.palette.text_muted,
                search,
            );
            let taken = width + 22.0;
            search.x += taken;
            search.w = (search.w - taken).max(0.0);
        }
    }
    let mut field = std::mem::take(&mut app.git.log.branch_filter);
    let base = app.palette.editor_bg;
    draw_search_field(
        app,
        frame,
        search,
        base,
        &mut field,
        Focus::LogBranchSearch,
        t!("git-log-branch-search-placeholder"),
    );
    app.git.log.branch_filter = field;
    search
}

/// 绘制标题栏：列表标题栏里筛选输入框右侧是「分支」「作者」「日期」「路径」几个下拉框（已筛
/// 选时铺淡强调色），文件历史另有一个显示文件名的标签，已筛选时最后是「清除筛选」；右端是提交
/// 数、「⋯」和刷新。详情栏开关在详情并排显示时位于右侧标题栏，否则在列表标题栏最右边。
fn draw_header(
    app: &App,
    frame: &mut Frame<'_>,
    view: &LogView,
    parts: &LogParts,
    (search, pills): (Rect, &[StatusRow<LogPill>]),
    hits: &mut Vec<(Rect, LogTarget)>,
) {
    let p = &*app.palette;
    let header = parts.header;
    let query = &view.query;
    let mut x = search.right() + LOG_FILTER_GAP;
    let pill_h = search.h;
    let y = search.y;
    // 刷新和「⋯」总在右端；左边的各项画到它们之前为止，放不下的不画。
    let limit = parts.header_limit();

    // 各个下拉框，宽度和文字随筛选条件过渡（`log_pills`）。
    let open = app.active_log_filter();
    for row in pills {
        let target = LogTarget::Filter(row.key);
        let (name, on) = pill_info(row.key, view);
        let rect = Rect::new(x, y, row.width, pill_h);
        x = rect.right() + 4.0 * row.share;
        if rect.w < 1.0 || rect.right() > limit {
            continue;
        }
        let shown = row.share >= 1.0;
        let hovered = shown && app.pointer.hover == Hover::Log(target);
        let fade = |c: Color| c.alpha(c.a * row.share);
        if on {
            frame.rounded(rect, RADIUS_ROW, fade(p.accent.alpha(p.accent.a * 0.14)));
        } else if hovered || open == Some(row.key) {
            frame.rounded(rect, RADIUS_ROW, p.hover);
        }
        let ink = if on { p.accent } else { p.text_muted };
        let end = ui_text_small(frame, app, rect.x + 10.0, rect, name, fade(ink), rect);
        // 旧的值先淡出、新的值再淡入（与状态栏相同），都截在箭头之前。
        let value_clip = Rect::new(
            end + 6.0,
            rect.y,
            (rect.right() - 20.0 - end - 6.0).max(0.0),
            rect.h,
        );
        if let Some((text, _, alpha)) = &row.previous {
            ui_text_small(
                frame,
                app,
                end + 6.0,
                rect,
                text,
                ink.alpha(ink.a * alpha),
                value_clip,
            );
        }
        let (text, _) = &row.text;
        ui_text_small(
            frame,
            app,
            end + 6.0,
            rect,
            text,
            ink.alpha(ink.a * row.alpha),
            value_clip,
        );
        let chevron = (rect.right() - 10.0, rect.y + rect.h / 2.0);
        icons::chevron(frame, chevron, 6.0, Direction::Down, fade(ink), rect);
        if shown {
            hits.push((rect, target));
        }
    }

    // 文件历史：显示所查看的文件。
    if let Some((text, w)) = file_chip(app, frame, query) {
        let rect = Rect::new(x + 4.0, y, w, pill_h);
        if rect.right() <= limit {
            frame.rounded(rect, RADIUS_ROW, p.hover);
            ui_text_small(frame, app, rect.x + 10.0, rect, &text, p.text_muted, rect);
        }
        x = rect.right() + 4.0;
    }

    draw_details_header(app, frame, view, parts, hits);
    let count = view.commits.len();
    let more = if view.complete { "" } else { "+" };
    // 重新读取时列表仍为旧数据（`stale`），超过 `LOADING_DELAY`（300 ms）仍未返回才显示正在刷新；
    // 多数读取在此之前完成，立即显示提示再恢复提交数会产生一次闪烁。
    let quiet = app.log_list_quiet();
    let note = if app.log_seeking() {
        t!("git-log-loading-target", count = count)
    } else if view.stale && !quiet {
        t!("git-log-refreshing").to_owned()
    } else if view.is_loading() && count == 0 {
        if quiet {
            String::new()
        } else {
            t!("git-log-loading").to_owned()
        }
    } else {
        t!("git-log-commit-count", count = count, more = more)
    };
    let note_w = frame.measure(Font::ui(app.fonts.ui_small), &note);
    let mut note_x = parts.list_header.right() - 10.0 - note_w;
    // 提交数与左边的各项挤在一起时不画。
    if x + 8.0 <= note_x {
        ui_text_small(frame, app, note_x, header, &note, p.text_dim, header);
    } else {
        note_x = limit + 8.0;
    }

    // 已筛选时在左侧绘制「清除筛选」，仅在与右端提交数之间的空间足够时绘制。
    if query.filtered() {
        let text = t!("git-log-clear-filter");
        let w = frame.measure(Font::ui(app.fonts.ui_small), text) + 20.0;
        let rect = Rect::new(x + 4.0, y, w, pill_h);
        if rect.right() < note_x - 8.0 {
            let hovered = app.pointer.hover == Hover::Log(LogTarget::ClearFilters);
            if hovered {
                frame.rounded(rect, RADIUS_ROW, p.hover);
            }
            let ink = if hovered { p.text } else { p.accent };
            ui_text_small(frame, app, rect.x + 10.0, rect, text, ink, rect);
            hits.push((rect, LogTarget::ClearFilters));
        }
    }
}

/// 绘制最左侧贯通全高的竖向工具栏：右侧 `1px` 分隔线，内容超出面板高度时支持滚轮滚动，
/// 返回最大滚动距离（逻辑像素）。
fn draw_rail(
    app: &App,
    frame: &mut Frame<'_>,
    parts: &LogParts,
    hits: &mut Vec<(Rect, LogTarget)>,
) -> f32 {
    let rail = parts.rail;
    if rail.w < 24.0 || rail.h < 24.0 {
        return 0.0;
    }
    let p = &*app.palette;
    frame.rect(
        Rect::new(rail.right() - 1.0, rail.y, 1.0, rail.h),
        p.separator,
    );
    let clip = Rect::new(rail.x, rail.y, (rail.w - 1.0).max(0.0), rail.h);
    const SIZE: f32 = 24.0;
    const GAP: f32 = 4.0;
    const DIV_PAD: f32 = 6.0;
    let pad_top = ((parts.header.h - SIZE) / 2.0).round();
    let bx = rail.x + ((clip.w - SIZE) / 2.0).round();
    let scroll = drawn_scroll(app.git.log.rail_scroll);
    let mut y = rail.y + pad_top - scroll;
    let branches_on = app.state.log_branches.unwrap_or(true) && parts.branches.w > 0.0;
    let details_on =
        app.state.log_details.unwrap_or(true) && parts.details.w > 0.0 && parts.details.h > 0.0;
    let can_fetch = !app.git.remotes.is_empty() && app.git.branch.running.is_none();
    let can_compare = app.log_view().and_then(|v| v.selected_oid()).is_some();
    let can_cherry_pick = app.git.branch.running.is_none()
        && app
            .log_view()
            .filter(|v| {
                v.selected
                    .and_then(|i| v.commits.get(i))
                    .is_some_and(|c| !c.is_head())
            })
            .and_then(|v| v.selected_oid())
            .is_some();
    let columns_open = app.log_columns_open();
    let groups: &[&[LogTarget]] = &[
        &[
            LogTarget::Refresh,
            LogTarget::Fetch,
            LogTarget::CompareWorktree,
            LogTarget::CherryPick,
            LogTarget::Columns,
        ],
        &[LogTarget::BranchesToggle, LogTarget::DetailsToggle],
        &[
            LogTarget::LocateHead,
            LogTarget::BranchesExpandAll,
            LogTarget::BranchesCollapseAll,
        ],
    ];
    for (g, group) in groups.iter().enumerate() {
        if g > 0 {
            let line_y = y + DIV_PAD - GAP;
            frame.rect_clipped(
                Rect::new(bx + 5.0, line_y, SIZE - 10.0, 1.0),
                0.0,
                p.separator,
                clip,
            );
            y = line_y + 1.0 + DIV_PAD;
        }
        for &target in *group {
            let rect = Rect::new(bx, y, SIZE, SIZE);
            let visible = rect.intersect(clip);
            if visible.h > 0.0 {
                let enabled = match target {
                    LogTarget::Fetch => can_fetch,
                    LogTarget::CompareWorktree => can_compare,
                    LogTarget::CherryPick => can_cherry_pick,
                    LogTarget::BranchesExpandAll | LogTarget::BranchesCollapseAll => branches_on,
                    _ => true,
                };
                let hovered = enabled && app.pointer.hover == Hover::Log(target);
                let active = match target {
                    LogTarget::BranchesToggle => branches_on,
                    LogTarget::DetailsToggle => details_on,
                    LogTarget::Columns => columns_open,
                    _ => false,
                };
                draw_button(frame, p, rect, clip, hovered, active);
                let ink = if !enabled {
                    p.text_dim.alpha(p.text_dim.a * 0.5)
                } else if hovered || active {
                    p.text
                } else {
                    p.text_muted
                };
                let c = center(rect);
                match target {
                    LogTarget::Refresh if app.git.log.refreshing.is_some() => {
                        icons::refresh_turned(frame, c, icons::spin_turn(), ink, clip);
                    }
                    LogTarget::Refresh => icons::refresh(frame, c, ink, clip),
                    LogTarget::Fetch => icons::download(frame, c, ink, clip),
                    LogTarget::CompareWorktree => icons::compare(frame, c, ink, clip),
                    LogTarget::CherryPick => {
                        icons::framed(frame, icons::Icon::Cherry, c, ink, clip)
                    }
                    LogTarget::Columns => icons::more(frame, c, ink, clip),
                    LogTarget::BranchesToggle => icons::sidebar(frame, c, branches_on, ink, clip),
                    LogTarget::DetailsToggle => {
                        icons::details_panel(frame, c, parts.stacked, details_on, ink, clip)
                    }
                    LogTarget::LocateHead => icons::locate(frame, c, ink, clip),
                    LogTarget::BranchesExpandAll => icons::fold_files(frame, c, false, ink, clip),
                    LogTarget::BranchesCollapseAll => icons::fold_files(frame, c, true, ink, clip),
                    _ => {}
                }
                hits.push((visible, target));
            }
            y += SIZE + GAP;
        }
    }
    let content = (y - GAP + pad_top) - (rail.y - scroll);
    (content - rail.h).max(0.0)
}

/// 文件历史标题栏中显示所查看文件的标签：文字和宽度；不是文件历史时为 `None`。
fn file_chip(app: &App, frame: &mut Frame<'_>, query: &LogQuery) -> Option<(String, f32)> {
    let path = query.path.as_ref()?;
    let root = app.git.root.as_deref();
    let shown = winc_editor::display_path(path, root);
    let text = t!("git-log-filter-file", path = shown);
    let w = frame
        .measure(Font::ui(app.fonts.ui_small), &text)
        .min(320.0)
        + 20.0;
    Some((text, w))
}

/// 画列表右边缘与详情之间的分隔线，并记下它的命中范围。
///
/// 分隔线可以左右拖动，悬停或拖动时改为较粗的强调色线条。可拖动范围向详情一侧扩展 4 逻辑像素：
/// 分隔线左侧紧邻列表的滚动条。
fn draw_divider(
    app: &App,
    frame: &mut Frame<'_>,
    parts: &LogParts,
    hits: &mut Vec<(Rect, LogTarget)>,
) {
    let p = &*app.palette;
    let list = parts.list;
    let top = parts.header.y;
    let h = list.bottom() - top;
    let divider = Rect::new(list.right() - 1.0, top, 5.0, h);
    let active = app.log_dividing() || app.pointer.hover == Hover::Log(LogTarget::Divider);
    if active {
        frame.rect(Rect::new(list.right() - 1.5, top, 2.0, h), p.accent);
    } else {
        frame.rect(Rect::new(list.right() - 1.0, top, 1.0, h), p.separator);
    }
    // 命中范围放在命中表最前面，先于各行和详情判定；包含标题栏，使三段标题与分隔线一起拖动。
    hits.insert(0, (divider, LogTarget::Divider));
}

/// 筛选下拉 `pill` 的名字，以及是否在按它筛选。
fn pill_info(pill: LogPill, view: &LogView) -> (&'static str, bool) {
    let query = &view.query;
    match pill {
        LogPill::Repo => (t!("git-log-filter-repo"), !view.repositories.is_empty()),
        LogPill::Branch => (
            t!("git-log-filter-branch"),
            !query.branches.is_empty() || query.branch_scope != BranchScope::All,
        ),
        LogPill::Author => (t!("git-log-filter-author"), !query.authors.is_empty()),
        LogPill::Date => (t!("git-log-filter-date"), query.since_days.is_some()),
        LogPill::Path => (t!("git-log-filter-path"), !query.paths.is_empty()),
    }
}

/// 标题栏和紧凑模式下的悬停提示共用同一筛选摘要。
pub(in crate::view) fn pill_value(app: &App, view: &LogView, pill: LogPill) -> String {
    let query = &view.query;
    let all = t!("git-log-filter-all");
    match pill {
        LogPill::Repo => app.log_repository_label(),
        LogPill::Branch => match (query.branches.as_slice(), query.branch_scope) {
            ([], _) if query.lines.is_some() => "HEAD".to_owned(),
            ([], BranchScope::All) => all.to_owned(),
            ([], BranchScope::Local) => t!("git-log-filter-local").to_owned(),
            ([], BranchScope::Remote) => t!("git-log-filter-remote").to_owned(),
            ([one], _) => LogPill::Branch.label(one).to_owned(),
            (many, _) => t!("git-log-filter-branches", count = many.len()),
        },
        // 按自己的邮箱筛选时写「我」。
        LogPill::Author => match query.authors.as_slice() {
            [] => all.to_owned(),
            [me] if !app.git.my_email.is_empty() && *me == app.git.my_email => {
                t!("menu-log-author-me").to_owned()
            }
            [one] => one.clone(),
            many => t!("git-log-filter-authors", count = many.len()),
        },
        LogPill::Date => query.since_days.map_or(all.to_owned(), since_label),
        LogPill::Path => match query.paths.as_slice() {
            [] => all.to_owned(),
            [one] => LogPill::Path.label(one).to_owned(),
            many => t!("git-log-filter-paths", count = many.len()),
        },
    }
}

/// 本帧标题栏的各个筛选下拉：值（例如「全部」「张伟」「最近 7 天」）和按文字量出的宽度，交给
/// 过渡（`LogState::pills`）。文件历史只看那一个文件，没有「路径」和「仓库」；多仓库时在最左
/// 显示「仓库」下拉切换主仓与子仓。`compact` 时只写名字，是否在按它筛选由底色表示。
fn log_pills(
    app: &App,
    frame: &mut Frame<'_>,
    view: &LogView,
    compact: bool,
) -> Vec<StatusEntry<LogPill>> {
    let query = &view.query;
    let size = app.fonts.ui_small;
    let pills = LogPill::ALL.into_iter().filter(|p| match p {
        LogPill::Repo => query.path.is_none() && app.git.repositories.len() >= 2,
        LogPill::Path => query.path.is_none(),
        _ => true,
    });
    pills
        .map(|pill| {
            let text = if compact {
                String::new()
            } else {
                pill_value(app, view, pill)
            };
            let (name, _) = pill_info(pill, view);
            let name_w = frame.measure(Font::ui(size), name);
            // 值最多占 160 逻辑像素，再长截短；只写名字时不留值的位置。
            let value_w = frame.measure(Font::ui(size), &text).min(160.0);
            let gap = if compact { 0.0 } else { 6.0 };
            let width = 10.0 + name_w + gap + value_w + 20.0;
            StatusEntry {
                key: pill,
                text,
                item: None,
                content: width,
                width,
            }
        })
        .collect()
}

/// 返回 `HEAD` 提交在提交图中的车道和颜色；该提交尚未读取（不在列表中）时返回 `None`。
fn head_lane(view: &LogView) -> Option<(usize, u8)> {
    let graph = view.graph.get(view.head_row()?)?;
    Some((graph.lane, graph.color))
}

/// 绘制列表最上方的「未提交的更改（N）」一行；`y` 为该行上沿，文字从 `text_x` 开始。
///
/// 在提交图中 `HEAD` 的车道上绘制空心圆（`lane` 是提交图左边的 x 坐标与 `HEAD` 的车道、
/// 颜色）；`HEAD` 正是下方第一个提交时，以一段淡色线向下连接。点击该行打开提交视图。
fn draw_uncommitted(
    app: &App,
    frame: &mut Frame<'_>,
    (list, y, text_x): (Rect, f32, f32),
    (lane, head_first): (Option<(f32, usize, u8)>, bool),
    count: usize,
    hits: &mut Vec<(Rect, LogTarget)>,
) {
    let p = &*app.palette;
    let lh = app.fonts.line_height;
    let row = Rect::new(list.x, y, list.w, lh);
    if row.bottom() <= list.y {
        return;
    }
    let band = Rect::new(list.x + 4.0, y, list.w - 8.0, lh);
    let hovered = app.pointer.hover == Hover::Log(LogTarget::Uncommitted);
    if let Some(color) = row_color(p, false, false, hovered) {
        frame.rect_clipped(band, RADIUS_ROW, color, list);
    }
    if let Some((x0, lane, color)) = lane {
        let ink = p.git_lane(color);
        let cx = x0 + lane.min(MAX_LANES - 1) as f32 * LANE + LANE / 2.0;
        let cy = y + lh / 2.0;
        if head_first {
            let line = Rect::new(cx - GRAPH_LINE / 2.0, cy, GRAPH_LINE, lh);
            frame.rect_clipped(line, 0.0, ink.alpha(ink.a * GRAPH_FADED), list);
        }
        let r = 3.75; // 空心圆的半径（逻辑像素），与 `HEAD` 的圆点相近
        let dot = Rect::new(cx - r, cy - r, 2.0 * r, 2.0 * r);
        frame.rect_clipped(dot, r, ink, list);
        let inner = r - GRAPH_LINE;
        let hole = Rect::new(cx - inner, cy - inner, 2.0 * inner, 2.0 * inner);
        // 圆内露出编辑区的底面，悬停时再铺上与行相同的高亮。
        frame.surface_clipped(hole, inner, p.editor_bg, list);
        if hovered {
            frame.rect_clipped(hole, inner, p.hover, list);
        }
    }
    let end = ui_text(
        frame,
        app,
        text_x,
        row,
        t!("git-log-uncommitted"),
        p.text_muted,
        list,
    );
    ui_text_small(
        frame,
        app,
        end + 6.0,
        row,
        &t!("git-log-uncommitted-files", count = count),
        p.text_dim,
        list,
    );
    hits.push((band.intersect(list), LogTarget::Uncommitted));
}

/// 相邻选中行共用外轮廓，悬停行和单独选中的行保留四个圆角。
fn row_radii(i: usize, selected: bool, is_selected: impl Fn(usize) -> bool) -> [f32; 4] {
    let up = selected && i.checked_sub(1).is_some_and(&is_selected);
    let down = selected && is_selected(i + 1);
    let upper = if up { 0.0 } else { RADIUS_ROW };
    let lower = if down { 0.0 } else { RADIUS_ROW };
    [upper, upper, lower, lower]
}

fn draw_list(
    app: &App,
    frame: &mut Frame<'_>,
    view: &LogView,
    parts: &LogParts,
    scroll: f64,
    hits: &mut Vec<(Rect, LogTarget)>,
    (clipped, author_room, refs_room, truncated_badges): (
        &mut Option<usize>,
        &mut f32,
        &mut f32,
        &mut Vec<(usize, usize)>,
    ),
) {
    let p = &*app.palette;
    let list = parts.list;
    let lh = app.fonts.line_height;
    if view.commits.is_empty() {
        // 与侧栏的空列表共用 `draw_empty_state`。
        let (title, detail) = match &view.error {
            Some(e) => (t!("git-log-error"), Some(e.as_str())),
            // 开始读取时保持空白，超过 `LOADING_DELAY`（300 ms）仍未返回才显示提示。
            None if view.is_loading() && app.log_list_quiet() => return,
            None if view.is_loading() => (t!("git-log-loading-commits"), None),
            None if view.query.filtered() => (
                t!("git-log-no-matches"),
                Some(t!("git-log-no-matches-detail")),
            ),
            None => (t!("git-log-empty"), Some(t!("git-log-empty-detail"))),
        };
        // 列表为空时详情一栏同样没有内容（`draw_details` 不绘制），提示在整个标签内居中。
        let whole = Rect::new(list.x, list.y, parts.details.right() - list.x, list.h);
        draw_empty_state(app, frame, (whole, whole), title, detail);
        return;
    }

    let first = scroll.floor().max(0.0) as usize;
    let visible = (list.h / lh).ceil() as usize + 1;
    // 从上一行开始绘制：第一行上方有 `LOG_LIST_PAD` 的留白，滚动时上一行的下半部分显示在留白中。
    let rows = first.saturating_sub(1)..(first + visible).min(view.commits.len());
    // 提交图一列的宽度按可见范围上下各扩展一屏计算：车道数随滚动变化时说明文字会左右移动，
    // 扩大范围可以减少移动。
    let around = first.saturating_sub(visible)..first + 2 * visible;
    let lanes = view.graph_width(around).min(MAX_LANES);
    let graph_x = list.x + 12.0;
    // 画不出提交图时（见 `LogQuery::graphless`）说明从左侧开始。
    let graphless = view.query.graphless();
    let text_x = if graphless {
        list.x + 16.0
    } else {
        graph_x + lanes as f32 * LANE + 8.0
    };
    // 作者一列随列表宽度从仅头像连续展宽为头像加名字（见 `App::log_author_show`）。
    let show = app.log_author_show(list.w);
    // 右边几列从右往左排：提交号、时间、作者，隐藏的列不占宽度（见 `LogColumn`）。
    let (date, hash) = (
        app.log_column_shown(LogColumn::Date),
        app.log_column_shown(LogColumn::Hash),
    );
    let hash_w = match hash {
        true => frame.measure(Font::mono(app.fonts.ui_small), "0000000") + 16.0,
        false => 0.0,
    };
    let hash_x = list.right() - SCROLLBAR_HIT - hash_w;
    let date_w = app.git.log.date_fit.map_or(0.0, |(_, w)| w);
    let date_x = hash_x - if date { date_w } else { 0.0 };
    // 作者一列最多占到给说明留下 `SUBJECT_MIN` 为止，放不下时只剩头像。
    *author_room = (date_x - text_x - SUBJECT_MIN).max(AVATAR_W);
    let columns = Columns {
        author: app
            .log_column_shown(LogColumn::Author)
            .then(|| app.log_author_full().min(*author_room)),
        date,
        hash,
    };
    let author_w = columns.author.map_or(0.0, |w| log_author_width(w, show));
    let author_x = date_x - author_w;
    // 独立分支列开启时排在说明与作者之间，左边缘可拖动调整宽度；给说明留出至少 120px，确保三栏同开
    // 时独立分支列仍有充足空间展示长分支名。
    let refs_col = app.log_column_shown(LogColumn::Refs);
    *refs_room = (author_x - text_x - 120.0 - 16.0).max(100.0);
    let refs_col_w = if refs_col {
        app.log_refs_width().min(*refs_room)
    } else {
        0.0
    };
    let refs_x = author_x - 12.0 - refs_col_w;
    let subject_end = if refs_col {
        refs_x - 10.0
    } else {
        author_x - 12.0
    };
    let compact_remote = app.git.remotes.len() <= 1;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    // 键盘焦点位于详情的文件列表时，选中的提交铺无焦点时的底色。
    let focused = app.focus == app.log_focus() && app.git.log.file.is_none();
    // 高亮选中提交所在的线，其他线淡化。比较两个版本时两端不在同一条线上，不高亮。鼠标指向
    // 一条线或其上的圆点时高亮该线，沿连线移动经过圆点时不闪烁。
    let line = match app.pointer.hover {
        Hover::Log(LogTarget::Line(_, l)) => Some(l),
        Hover::Log(LogTarget::Dot(r)) => view.graph.get(r).map(|g| g.line),
        _ => view
            .selected
            .filter(|_| view.compare.is_none())
            .and_then(|i| view.graph.get(i))
            .map(|g| g.line),
    };

    // 工作区有改动时，第一个提交上方增加一行「未提交的更改」。
    let uncommitted = app.log_uncommitted(view);
    let top = LOG_LIST_PAD + if uncommitted > 0 { lh } else { 0.0 };
    if uncommitted > 0 {
        let y = list.y + LOG_LIST_PAD - (scroll * f64::from(lh)) as f32;
        let lane = (!graphless)
            .then(|| head_lane(view).map(|(lane, color)| (graph_x, lane, color)))
            .flatten();
        let head_first = view.head_row() == Some(0);
        let graph = (lane, head_first);
        draw_uncommitted(app, frame, (list, y, text_x), graph, uncommitted, hits);
    }

    let cuts = match graphless {
        true => Vec::new(),
        false => long_cuts(view, rows.clone(), line),
    };
    // 比较两个版本时两端的提交均视为选中；选中一段或几个时其中的提交都选中。
    let range = view.selected_range();
    let is_selected = |i: usize| {
        let Some(commit) = view.commits.get(i) else {
            return false;
        };
        if !view
            .selected
            .is_some_and(|row| view.same_repository(&[row, i]))
        {
            return false;
        }
        // 合并查看几个提交时比较的左端是没有选中的父提交，仍按所选的提交标出。
        match view.compare.as_ref().filter(|c| c.commits.is_none()) {
            Some(c) => rev_matches(commit, &c.from) || rev_matches(commit, &c.to),
            None => {
                view.selected == Some(i)
                    || range.is_some_and(|(a, b)| (a..=b).contains(&i))
                    || view.marked.binary_search(&i).is_ok()
            }
        }
    };
    for i in rows.clone() {
        let commit = &view.commits[i];
        let y = list.y + top + (i as f64 - scroll) as f32 * lh;
        let row = Rect::new(list.x, y, list.w, lh);
        let band = Rect::new(list.x + 4.0, y, list.w - 8.0, lh);
        let selected = is_selected(i);
        let hovered = matches!(
            app.pointer.hover,
            Hover::Log(
                LogTarget::Row(r)
                    | LogTarget::Dot(r)
                    | LogTarget::Avatar(r)
                    | LogTarget::RefBadge(r, _)
                    | LogTarget::RefsMore(r)
            ) if r == i
        );
        let merged_into_head = view
            .unmerged
            .as_ref()
            .is_some_and(|set| !set.contains(&commit.oid));
        let merged_fill = merged_into_head.then(|| p.text.alpha(0.055));
        if let Some(color) = merged_fill {
            frame.rect_clipped(row, 0.0, color, list);
        }
        let fill = row_color(p, selected, focused, hovered);
        if let Some(color) = fill {
            frame.rect_clipped(band, row_radii(i, selected, is_selected), color, list);
        }
        let fill = fill.or(merged_fill);

        if let Some(root) = commit.repository.as_deref() {
            let color = p.git_lane(app.log_repository_color(root));
            frame.rect_clipped(
                Rect::new(list.x + 3.0, y + 1.0, 3.0, lh - 2.0),
                1.5,
                color,
                list,
            );
        }

        if let Some(graph) = view.graph.get(i).filter(|_| !graphless) {
            let cuts = cuts.get(i - rows.start).map_or(&[][..], Vec::as_slice);
            let style = GraphStyle {
                height: lh,
                bg: p.editor_bg,
                lanes: MAX_LANES,
                lane: LANE,
            };
            draw_graph_row(
                app,
                frame,
                (graph, line, cuts),
                (commit, i),
                (style, graph_x, y, fill),
                list,
                hits,
            );
        }

        // 说明从提交图右侧的同一列开始。独立分支列开启时徽章固定排在独立列内；默认内联模式下
        // 徽章靠右排在说明区末尾。悬停行时不左右撑开移动徽章，截断的说明和徽章通过悬停提示与
        // 「+N」引用弹窗查看完整内容。
        let x = text_x;
        let full = frame.measure(Font::ui(app.fonts.ui), &commit.subject);
        let refs = badges(p, commit, compact_remote);
        let merge = commit.parents.len() > 1;
        let color = if merge || (merged_into_head && !selected) {
            p.text_muted
        } else {
            p.text
        };

        let (fitted, badges_x, end, row_end) = if refs_col {
            let col_pad = 8.0;
            let col_room = (refs_col_w - col_pad).max(0.0);
            let fitted = fit_badges(app, frame, &refs, col_room);
            (fitted, refs_x + col_pad, subject_end, author_x - 12.0)
        } else {
            let spare = subject_end - text_x - full - BADGE_GAP * 2.0;
            let room = ((subject_end - text_x) * BADGE_SHARE).max(spare).max(0.0);
            let fitted = fit_badges(app, frame, &refs, room);
            let bw = badges_width(app, frame, &fitted);
            let gap = if fitted.is_empty() {
                0.0
            } else {
                BADGE_GAP * 2.0
            };
            let bx = subject_end - bw;
            (fitted, bx, bx - gap, subject_end)
        };
        if hovered && x + full > end {
            *clipped = Some(i);
        }
        let badge_clip = Rect::new(list.x, y, row_end - list.x, lh).intersect(list);
        for badge in &fitted {
            if badge.truncated
                && let Some(idx) = badge.label_index
            {
                truncated_badges.push((i, idx));
            }
        }
        draw_log_badges(app, frame, (badges_x, row, i), &fitted, badge_clip, hits);
        let clip = Rect::new(list.x, y, end - list.x, lh).intersect(list);
        let room = (end - x).max(0.0);
        let subject = truncate_end(frame, &commit.subject, app.fonts.ui, room);
        // 按说明筛选时，说明中匹配的部分以查找结果的底色标出。
        for range in matches(&subject, view.query.text.trim()) {
            let font = app.fonts.ui;
            let left = x + frame.measure(Font::ui(font), &subject[..range.start]);
            let w = frame.measure(Font::ui(font), &subject[range]);
            let mark = Rect::new(left - 1.0, row.y + 5.0, w + 2.0, row.h - 10.0);
            frame.rect_clipped(mark, 3.0, p.search_match, clip);
        }
        ui_text(frame, app, x, row, &subject, color, clip);

        draw_author_and_time(
            app,
            frame,
            commit,
            (author_x, (date_x, date_w), hash_x, row, show),
            columns,
            now,
            list,
            hits,
            i,
        );
        hits.push((band.intersect(list), LogTarget::Row(i)));
    }
    // 重新读取超过 `LOADING_DELAY` 仍未返回时，重取之前的提交按 `STALE_ALPHA` 淡化（盖一层底色），
    // 与标题栏的「正在刷新」一起表明它们不是新条件下的结果。
    if view.stale && !app.log_list_quiet() {
        frame.rect(list, p.editor_bg.alpha(1.0 - STALE_ALPHA));
    }

    // 详情栏收起时不画分隔线，在列表下方时画一道横线且不可拖动。
    if parts.details.w > 0.0 && parts.details.h > 0.0 {
        if parts.stacked {
            let line = Rect::new(list.x, list.bottom() - 1.0, list.w, 1.0);
            frame.rect(line, p.separator);
        } else if app.log_details_shown() >= 1.0 {
            draw_divider(app, frame, parts, hits);
        } else {
            let top = parts.header.y;
            let h = list.bottom() - top;
            frame.rect(Rect::new(list.right() - 1.0, top, 1.0, h), p.separator);
        }
    }
    // 作者一列的左边缘：放在列间空隙中点（距头像 6px），避免悬停/拖动时高亮线紧贴头像。
    if columns.author.is_some() {
        let divider_x = author_x - 6.0;
        let edge = Rect::new(divider_x - 4.0, list.y, 8.0, list.h);
        let active =
            app.log_column_dragging() || app.pointer.hover == Hover::Log(LogTarget::AuthorEdge);
        if active {
            frame.rect(Rect::new(divider_x - 1.0, list.y, 2.0, list.h), p.accent);
        }
        hits.insert(0, (edge, LogTarget::AuthorEdge));
    }
    // 独立分支列的左边缘：平时绘制淡色细分隔线，悬停或拖动时高亮为强调色，支持拖动调整宽度。
    if refs_col {
        let edge = Rect::new(refs_x - 4.0, list.y, 8.0, list.h);
        let active =
            app.log_refs_dragging() || app.pointer.hover == Hover::Log(LogTarget::RefsEdge);
        if active {
            frame.rect(Rect::new(refs_x - 1.0, list.y, 2.0, list.h), p.accent);
        } else {
            frame.rect(
                Rect::new(refs_x, list.y, 1.0, list.h),
                p.separator.alpha(p.separator.a * 0.6),
            );
        }
        hits.insert(0, (edge, LogTarget::RefsEdge));
    }
}

/// 列表右边显示哪几列（见 `LogColumn`）。
#[derive(Clone, Copy)]
struct Columns {
    /// 作者一列完全展开时的宽度（逻辑像素）；不显示时为 `None`。
    author: Option<f32>,
    /// 是否显示时间。
    date: bool,
    /// 是否显示提交号。
    hash: bool,
}

/// 绘制一行右侧的作者（头像加名字，或仅头像）、时间（右对齐）和提交号，不显示的列不画。
///
/// `show` 是名字的显示程度（0 到 1），名字按该值淡入；为 0 时只绘制头像。
/// 时间、提交号使用等宽字体，各行逐位对齐，便于浏览。
#[allow(clippy::too_many_arguments)]
fn draw_author_and_time(
    app: &App,
    frame: &mut Frame<'_>,
    commit: &Commit,
    (author_x, (date_x, date_w), hash_x, row, show): (f32, (f32, f32), f32, Rect, f32),
    columns: Columns,
    now: i64,
    list: Rect,
    hits: &mut Vec<(Rect, LogTarget)>,
    i: usize,
) {
    let p = &*app.palette;
    let (y, lh) = (row.y, row.h);
    if let Some(author_w) = columns.author {
        let clip = Rect::new(author_x, y, date_x - author_x - 8.0, lh).intersect(list);
        draw_avatar(app, frame, commit, (author_x + 8.0, y + lh / 2.0), clip);
        // 头像的可点击范围：宽 16 逻辑像素、高为整行，略大于头像本身。
        let avatar = Rect::new(author_x, y, 16.0, lh).intersect(list);
        hits.push((avatar, LogTarget::Avatar(i)));
        if show > 0.0 {
            // 按完全展开后的宽度截短，展开过程中由该列裁切，「…」的位置不随展开变化。
            let room = author_w - AUTHOR_PAD;
            let name = truncate_end(frame, &commit.author, app.fonts.ui_small, room);
            let ink = p.text_muted.alpha(p.text_muted.a * show);
            ui_text_small(frame, app, author_x + 22.0, row, &name, ink, clip);
        }
    }
    if columns.hash {
        let clip = Rect::new(hash_x, y, list.right() - hash_x, lh).intersect(list);
        mono(
            app,
            frame,
            (hash_x + 12.0, row),
            short(&commit.oid),
            p.text_dim,
            clip,
        );
    }
    if !columns.date {
        return;
    }
    // 等宽字体、右对齐，使各行的时、分逐位对齐（见 `list_time`）。
    let time = list_time(commit, now);
    // 作者一列在时间左边让出 8：较长的写法（英文的「Yesterday」）可以伸进这一段。
    let clip = Rect::new(date_x - 8.0, y, date_w + 8.0, lh).intersect(list);
    let w = frame.measure(Font::mono(app.fonts.ui_small), &time);
    mono(
        app,
        frame,
        (date_x + date_w - w, row),
        &time,
        p.text_dim,
        clip,
    );
}

/// 算出时间一列的宽度（逻辑像素）：列表中时间各种写法（今天、昨天、今年、往年）里最宽的一种，
/// 加上左边的留白；字号和界面语言都没变时沿用上次的结果。
fn fit_log_date(app: &mut App, frame: &mut Frame<'_>) {
    let size = app.fonts.ui_small;
    let key = (size.to_bits(), winc_i18n::revision());
    if app.git.log.date_fit.is_some_and(|(k, _)| k == key) {
        return;
    }
    let forms = [
        t!("git-time-today", time = "00:00"),
        t!("git-time-yesterday", time = "00:00"),
        "00-00 00:00".to_owned(),
        "0000-00-00".to_owned(),
    ];
    let widest = (forms.iter())
        .map(|form| frame.measure(Font::mono(size), form))
        .fold(0.0, f32::max);
    app.git.log.date_fit = Some((key, (widest + DATE_PAD).ceil()));
}

/// 按日志文档 `id` 已读取的提交中最宽的作者名字算出作者一列的宽度（见
/// [`crate::app::git::log::author_fit`]）；依据（[`crate::app::git::log::AuthorFitKey`]）没变时
/// 沿用上次的结果。
fn fit_log_author(app: &mut App, frame: &mut Frame<'_>, id: DocumentId) {
    let Some(doc) = app.log_document(id) else {
        return;
    };
    let Some(view) = doc.log.as_deref() else {
        return;
    };
    let size = app.fonts.ui_small;
    let key = (
        doc.id,
        view.generation(),
        view.stale,
        view.commits.len(),
        size.to_bits(),
    );
    if app.git.log.author_fit.is_some_and(|(k, _)| k == key) {
        return;
    }
    let mut seen = std::collections::HashSet::new();
    let widest = (view.commits.iter())
        .filter(|c| seen.insert(c.author.as_str()))
        .map(|c| frame.measure(Font::ui(size), &c.author))
        .fold(0.0, f32::max);
    app.git.log.author_fit = Some((key, crate::app::git::log::author_fit(widest)));
}

/// 返回可点击的提交号的颜色：平时为强调色，悬停时为正文色。
fn link(p: &Palette, hovered: bool) -> Color {
    if hovered { p.text } else { p.accent }
}

/// 用等宽字体绘制一段文字（提交号），在 `row` 内垂直居中，返回末尾的 x 坐标（逻辑像素）。
pub(in crate::view) fn mono(
    app: &App,
    frame: &mut Frame<'_>,
    (x, row): (f32, Rect),
    text: &str,
    color: Color,
    clip: Rect,
) -> f32 {
    mono_label(frame, app, app.fonts.ui_small, (x, row), text, color, clip)
}

/// 把一段文字按宽度 `width`（逻辑像素）折行，返回各行的文字；折行规则见
/// [`winc_layout::wrap_text`]。
pub(in crate::view) fn wrap<'a>(
    frame: &mut Frame<'_>,
    size: f32,
    text: &'a str,
    width: f32,
) -> Vec<&'a str> {
    winc_layout::wrap_text(text, width, |s| frame.measure(Font::ui(size), s))
}

/// 返回 `text` 中不区分大小写匹配 `needle` 的各段（字节范围，互不重叠）；`needle` 为空时返回空。
fn matches(text: &str, needle: &str) -> Vec<Range<usize>> {
    let same = |a: char, b: char| a == b || a.to_lowercase().eq(b.to_lowercase());
    // 从 `start` 起匹配时返回匹配段的末尾。
    let match_at = |start: usize| {
        let mut chars = text[start..].chars();
        let mut end = start;
        for n in needle.chars() {
            let c = chars.next().filter(|&c| same(c, n))?;
            end += c.len_utf8();
        }
        Some(end)
    };
    let mut found = Vec::new();
    let mut at = 0;
    while !needle.is_empty() && at < text.len() {
        match match_at(at) {
            Some(end) => {
                found.push(at..end);
                at = end;
            }
            None => at += text[at..].chars().next().map_or(1, char::len_utf8),
        }
    }
    found
}
