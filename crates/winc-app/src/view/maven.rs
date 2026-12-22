//! Maven 右侧工具窗口。
//!
//! 标题栏、工具栏、自定义目标表单、Profiles、反应堆/模块树、Source Roots、
//! Lifecycle、Dependencies。所有可点击区域写入 `app.hits.maven`，点击后变成
//! `MavenTarget` 交给 [`App::maven_click`]。

use cpui_render::{Color, Font, FontWeight, Frame, Rect};
use winc_i18n::t;

use crate::app::maven::{MavenModule, MavenProject, MavenTarget, PHASES};
use crate::app::{App, Focus};
use crate::icons;
use crate::theme::RADIUS_ISLAND;

use super::{center, label, mono_label};

/// Maven 树一行的高度。
const ROW_H: f32 = 28.0;
/// 只在顶层分组之间留 2px。
const TREE_GAP: f32 = 2.0;
/// 子层级缩进：左边距 16px + 1px 引导线 + 内边距 4px，共 21。
const CHILD_INDENT: f32 = 21.0;

/// 绘制 Maven 工具窗口；面板未打开或没有扫描结果/错误时不画。
pub(super) fn draw_maven(app: &mut App, frame: &mut Frame<'_>) {
    let area = app.layout.maven;
    app.hits.maven.clear();
    app.maven.tools_button = Rect::default();
    if area.w <= 0.0 || area.h <= 0.0 {
        return;
    }
    let project = app.maven.project.clone();
    let error = app.maven.error.clone();
    let p = app.palette.clone();
    frame.rect_clipped(area, RADIUS_ISLAND, p.sidebar_bg, area);

    // Forge 右工具窗是 `.workbench-row > .tool-window`，头部实际命中这组覆盖规则：
    // 高 32、padding `0 8px 0 12px`、gap 4、底边 `color-mix(sidebar-border 72%, transparent)`；
    // 标题 13px/600、字距 0、`--sidebar-fg`；按钮 24×24 圆角 6，`--sidebar-subtle`，
    // hover 时底色 `--sidebar-hover`、图标 `--sidebar-fg`。
    // 右侧动作依次：RefreshCw 14、MoreVertical 16、Maximize2/Minimize2 14、Minus 16。
    let header = Rect::new(area.x, area.y, area.w, 32.0);
    let icon_y = header.y + 4.0;
    let close_btn = Rect::new(area.right() - 8.0 - 24.0, icon_y, 24.0, 24.0);
    let maximize_btn = Rect::new(close_btn.x - 4.0 - 24.0, icon_y, 24.0, 24.0);
    let more_btn = Rect::new(maximize_btn.x - 4.0 - 24.0, icon_y, 24.0, 24.0);
    let refresh = Rect::new(more_btn.x - 4.0 - 24.0, icon_y, 24.0, 24.0);
    app.maven.tools_button = more_btn;

    // `.tool-window-head` 的底边框位于 32px 头部内沿（border-box）。
    let header_border = Rect::new(area.x, header.bottom() - 1.0, area.w, 1.0);
    frame.rect_clipped(
        header_border,
        0.0,
        super::blend_color(maven_border(app), p.sidebar_bg, 0.72),
        area,
    );

    let title_x = area.x + 12.0;
    let title_clip = Rect::new(
        title_x,
        header.y,
        (refresh.x - 4.0 - title_x).max(0.0),
        header.h,
    );
    let mut shown_title = "Maven".to_string();
    if let Some(project) = &project {
        shown_title = format!("Maven · {}", project.artifact_id);
    }
    // 13px/600、字距 0、--sidebar-fg：直接画在头部 32px 行的垂直中线上。
    let title_font = Font::ui(13.0).weight(FontWeight::SEMIBOLD);
    let title_baseline = super::ui_baseline(app, header, 13.0);
    frame.text(
        title_font,
        (title_x, title_baseline),
        &shown_title,
        maven_fg(app),
        title_clip,
    );

    let head_base = maven_subtle(app);
    let head_hover = maven_fg(app);
    let head_bg = maven_accent(app);
    let head_button = |frame: &mut Frame<'_>, rect: Rect, hover: bool| {
        if hover {
            frame.rect_clipped(rect, 6.0, head_bg, area);
        }
        if hover { head_hover } else { head_base }
    };

    let refresh_hover = hovered(app, refresh);
    let refresh_color = head_button(frame, refresh, refresh_hover);
    icons::forge::refresh_cw(frame, center(refresh), 14.0, refresh_color, area);
    app.hits.maven.push((refresh, MavenTarget::Refresh));

    let more_hover = hovered(app, more_btn);
    let more_color = head_button(frame, more_btn, more_hover);
    icons::forge::more_vertical(frame, center(more_btn), 16.0, more_color, area);
    app.hits.maven.push((more_btn, MavenTarget::Options));

    let maximize_hover = hovered(app, maximize_btn);
    let maximize_color = head_button(frame, maximize_btn, maximize_hover);
    if app.maven.maximized {
        icons::forge::minimize_2(frame, center(maximize_btn), 14.0, maximize_color, area);
    } else {
        icons::forge::maximize_2(frame, center(maximize_btn), 14.0, maximize_color, area);
    }
    app.hits.maven.push((maximize_btn, MavenTarget::Maximize));

    let close_hover = hovered(app, close_btn);
    let close_color = head_button(frame, close_btn, close_hover);
    icons::forge::minus(frame, center(close_btn), 16.0, close_color, area);
    app.hits.maven.push((close_btn, MavenTarget::Close));

    let mut y = header.bottom();

    if let Some(project) = &project {
        draw_toolbar(app, frame, area, &mut y, project);
        if app.maven.goal_open {
            draw_goal_form(app, frame, area, &mut y);
        }
        if let Some(notice) = &app.maven.notice {
            let text = match notice.as_str() {
                "MAVEN_INVALID_GOAL" => t!("maven-invalid-goal").to_string(),
                other => other.to_string(),
            };
            y = draw_banner(app, frame, area, y, &text, true);
        }
        let clip_h = (area.bottom() - y - 4.0).max(0.0);
        let clip = Rect::new(area.x, y, area.w, clip_h);
        let scroll = app.maven.scroll;
        let mut cursor = clip.y + 8.0 - scroll;
        let mut root = MavenModule {
            relative_path: project.relative_path.clone(),
            artifact_id: project.artifact_id.clone(),
            group_id: project.group_id.clone(),
            version: project.version.clone(),
            packaging: project.packaging.clone(),
            source_roots: project.source_roots.clone(),
            dependencies: project.dependencies.clone(),
            modules: project.modules.clone(),
        };
        draw_tree(app, frame, area, clip, &mut cursor, project, &mut root);
        let content_bottom = cursor + scroll + 8.0;
        app.maven.max_scroll = (content_bottom - clip.bottom()).max(0.0);
        app.maven.scroll = app.maven.scroll.clamp(0.0, app.maven.max_scroll);
    } else if let Some(error) = &error {
        let message = format!("{} {error}", t!("maven-scan-failed"));
        let _ = draw_banner(app, frame, area, y, &message, true);
    }
}

// ---------------------------------------------------------------------------
// Forge Maven 色板（`themes/tokens.css`）
// ---------------------------------------------------------------------------

fn maven_fg(app: &App) -> Color {
    if app.palette.dark {
        Color::hex(0xD1D3D9)
    } else {
        Color::hex(0x000000)
    }
}

fn maven_primary(_app: &App) -> Color {
    Color::hex(0x3871E1)
}

fn maven_subtle(app: &App) -> Color {
    if app.palette.dark {
        Color::hex(0x8B8E94)
    } else {
        Color::hex(0x73767C)
    }
}

fn maven_success(app: &App) -> Color {
    if app.palette.dark {
        Color::hex(0x57965C)
    } else {
        Color::hex(0x27864F)
    }
}

fn maven_warning(app: &App) -> Color {
    if app.palette.dark {
        Color::hex(0xD6AE58)
    } else {
        Color::hex(0xA86400)
    }
}

fn maven_destructive(app: &App) -> Color {
    if app.palette.dark {
        Color::hex(0xDB5C5C)
    } else {
        Color::hex(0xCF3F4F)
    }
}

fn maven_accent(app: &App) -> Color {
    if app.palette.dark {
        Color::hex(0x33353B)
    } else {
        Color::hex(0xE7E8EC)
    }
}

fn maven_selected(app: &App) -> Color {
    if app.palette.dark {
        Color::hex(0x2A4371)
    } else {
        Color::hex(0xD0DFFE)
    }
}

fn maven_chevron(app: &App) -> Color {
    if app.palette.dark {
        Color::hex(0xB4B8BF)
    } else {
        Color::hex(0x818594)
    }
}

fn maven_border(app: &App) -> Color {
    if app.palette.dark {
        Color::hex(0x33353B)
    } else {
        Color::hex(0xDDDFE4)
    }
}

fn maven_control_border(app: &App) -> Color {
    if app.palette.dark {
        Color::hex(0x40434A)
    } else {
        Color::hex(0xD1D3D9)
    }
}

fn maven_input_bg(app: &App) -> Color {
    if app.palette.dark {
        Color::hex(0x191A1C)
    } else {
        Color::hex(0xFFFFFF)
    }
}

fn maven_checkbox_border(app: &App) -> Color {
    if app.palette.dark {
        Color::hex(0x5F6269)
    } else {
        Color::hex(0xB5B7BD)
    }
}

fn hovered(app: &App, rect: Rect) -> bool {
    app.maven_hover(rect)
}

// ---------------------------------------------------------------------------
// 工具栏 / 表单 / 提示条
// ---------------------------------------------------------------------------

fn draw_toolbar(
    app: &mut App,
    frame: &mut Frame<'_>,
    area: Rect,
    y: &mut f32,
    _project: &MavenProject,
) {
    // 工具栏：高 32、左右内边距 8、图标间距 4、底部分隔线。
    let row = Rect::new(area.x, *y, area.w, 32.0);
    let mut x = area.x + 8.0;
    let icon_y = row.y + 4.0;
    let running = app.maven_running();

    // 运行 / 停止使用描边的 Play（成功绿）与 Square（警告色）。
    let play = Rect::new(x, icon_y, 24.0, 24.0);
    if hovered(app, play) {
        frame.rect_clipped(play, 6.0, maven_accent(app), area);
    }
    if running {
        icons::forge::stop_outline(frame, center(play), 14.0, maven_warning(app), area);
    } else {
        icons::forge::play_outline(frame, center(play), 14.0, maven_success(app), area);
    }
    app.hits.maven.push((play, MavenTarget::PlayStop));
    x += 28.0;

    // 执行自定义目标（SquareTerminal）。
    let goal = Rect::new(x, icon_y, 24.0, 24.0);
    let goal_enabled = !running;
    let goal_hover = hovered(app, goal) && goal_enabled;
    if goal_hover {
        frame.rect_clipped(goal, 6.0, maven_accent(app), area);
    }
    // 图标按钮常态使用弱色，悬停时改用前景色；表单展开不是选中状态；
    // 禁用时整枚图标降到 50% 不透明度。
    let goal_base = if goal_hover {
        maven_fg(app)
    } else {
        maven_subtle(app)
    };
    let goal_color = if goal_enabled {
        goal_base
    } else {
        super::blend_color(goal_base, app.palette.sidebar_bg, 0.5)
    };
    icons::forge::square_terminal(frame, center(goal), 14.0, goal_color, area);
    app.hits.maven.push((goal, MavenTarget::GoalToggle));
    x += 28.0;

    // 全部折叠（Forge 用 Lucide `list-tree`）。
    let collapse = Rect::new(x, icon_y, 24.0, 24.0);
    let collapse_hover = hovered(app, collapse);
    if collapse_hover {
        frame.rect_clipped(collapse, 6.0, maven_accent(app), area);
    }
    let collapse_color = if collapse_hover {
        maven_fg(app)
    } else {
        maven_subtle(app)
    };
    icons::forge::list_tree(frame, center(collapse), 14.0, collapse_color, area);
    app.hits.maven.push((collapse, MavenTarget::CollapseAll));
    x += 28.0;

    // 跳过测试复选框（Forge 只画 16px 复选框，无文字标签）。
    let skip = Rect::new(x, icon_y, 24.0, 24.0);
    let state = app.maven.skip_tests.then_some(true);
    icons::checkbox_sized(
        frame,
        center(skip),
        16.0,
        state,
        maven_primary(app),
        maven_checkbox_border(app),
        Color::hex(0xFFFFFF),
        area,
    );
    app.hits.maven.push((skip, MavenTarget::SkipTests));

    // order-bottom: 1px solid color-mix(in srgb, var(--maven-border) 70%, transparent)。
    let sep = Rect::new(area.x, row.bottom() - 1.0, area.w, 1.0);
    frame.rect_clipped(
        sep,
        0.0,
        super::blend_color(maven_border(app), app.palette.sidebar_bg, 0.7),
        area,
    );
    *y += 32.0;
}

fn draw_goal_form(app: &mut App, frame: &mut Frame<'_>, area: Rect, y: &mut f32) {
    // 表单：上下内边距 6、左右 8，输入框高 28，文字按钮高 24。
    let row = Rect::new(area.x, *y, area.w, 40.0);
    let run_text = t!("maven-run");
    let run_font = Font::ui(app.fonts.ui);
    let run_w = (frame.measure(run_font, run_text) + 12.0).max(34.0);
    let run_btn = Rect::new(area.right() - 8.0 - run_w, row.y + 8.0, run_w, 24.0);
    let field = Rect::new(
        area.x + 8.0,
        row.y + 6.0,
        (run_btn.x - 6.0 - area.x - 8.0).max(0.0),
        28.0,
    );

    let focused = app.focus == Focus::MavenGoal;
    draw_input_box(app, frame, field, area, focused);
    let text = app.maven.goal_field.text().to_string();
    let text_area = field.inset(8.0, 0.0);
    if text.is_empty() {
        label(
            frame,
            app,
            app.fonts.ui,
            (text_area.x, text_area),
            t!("maven-goal-placeholder"),
            maven_subtle(app),
            text_area,
        );
    } else {
        label(
            frame,
            app,
            app.fonts.ui,
            (text_area.x, text_area),
            &text,
            maven_fg(app),
            text_area,
        );
    }
    app.hits.maven.push((field, MavenTarget::GoalInput));

    let enabled = !app.maven.goal_field.text().trim().is_empty() && !app.maven_running();
    let btn_hover = hovered(app, run_btn) && enabled;
    let bg = if !enabled {
        maven_accent(app)
    } else if btn_hover {
        maven_selected(app)
    } else {
        maven_accent(app)
    };
    frame.rect_clipped(run_btn, 4.0, bg, area);
    let fg = if enabled {
        maven_fg(app)
    } else {
        maven_subtle(app)
    };
    let tw = frame.measure(run_font, run_text);
    label(
        frame,
        app,
        app.fonts.ui,
        (run_btn.x + (run_btn.w - tw) / 2.0, run_btn),
        run_text,
        fg,
        run_btn,
    );
    app.hits.maven.push((run_btn, MavenTarget::GoalRun));

    // order-bottom: 1px solid color-mix(in srgb, var(--maven-border) 70%, transparent)。
    let sep = Rect::new(area.x, row.bottom() - 1.0, area.w, 1.0);
    frame.rect_clipped(
        sep,
        0.0,
        super::blend_color(maven_border(app), app.palette.sidebar_bg, 0.7),
        area,
    );
    *y += 40.0;
}

fn draw_banner(
    app: &mut App,
    frame: &mut Frame<'_>,
    area: Rect,
    y: f32,
    text: &str,
    error: bool,
) -> f32 {
    // 提示条：最小高度 36，内边距上下 6、左右 12，底部分隔线。
    let row = Rect::new(area.x, y, area.w, 36.0);
    let bg = if app.palette.dark {
        if error {
            Color::hex(0x2E2022)
        } else {
            Color::hex(0x322B1D)
        }
    } else if error {
        Color::hex(0xFCF3F4)
    } else {
        Color::hex(0xF7F2E6)
    };
    frame.rect_clipped(row, 0.0, bg, area);
    let clip = row.inset(12.0, 6.0);
    label(
        frame,
        app,
        app.fonts.ui,
        (clip.x, clip),
        text,
        maven_fg(app),
        clip,
    );
    // order-bottom: 1px solid color-mix(in srgb, var(--maven-border) 70%, transparent)。
    let sep = Rect::new(area.x, row.bottom() - 1.0, area.w, 1.0);
    frame.rect_clipped(
        sep,
        0.0,
        super::blend_color(maven_border(app), bg, 0.7),
        area,
    );
    y + 36.0
}

fn draw_input_box(app: &App, frame: &mut Frame<'_>, rect: Rect, clip: Rect, focused: bool) {
    // 输入框：边框使用控件边框色，圆角 4；聚焦时边框略深。
    let border = if focused {
        if app.palette.dark {
            Color::hex(0x5E6167)
        } else {
            Color::hex(0x9FA1A4)
        }
    } else {
        maven_control_border(app)
    };
    frame.rect_clipped(rect, 4.0, border, clip);
    frame.rect_clipped(rect.inset(1.0, 1.0), 3.0, maven_input_bg(app), clip);
}

// ---------------------------------------------------------------------------
// 树
// ---------------------------------------------------------------------------

fn draw_tree(
    app: &mut App,
    frame: &mut Frame<'_>,
    area: Rect,
    clip: Rect,
    cursor: &mut f32,
    _project: &MavenProject,
    root: &mut MavenModule,
) {
    let row_x = clip.x + 8.0;
    let row_w = (clip.w - 16.0).max(0.0);

    // Profiles 分组：只有存在 profile 时才显示。
    let profile_ids = app.maven.profile_ids();
    if !profile_ids.is_empty() {
        let expanded_profiles = app.maven.is_expanded("profiles");
        let profiles_row = Rect::new(row_x, *cursor, row_w, ROW_H);
        if visible(profiles_row, clip) {
            draw_branch_row(
                app,
                frame,
                area,
                clip,
                profiles_row,
                0.0,
                expanded_profiles,
                BranchIcon::Folder,
                t!("maven-profiles"),
            );
            app.hits.maven.push((
                profiles_row,
                MavenTarget::ToggleBranch("profiles".to_string()),
            ));
        }
        *cursor += ROW_H;
        if expanded_profiles {
            let top = *cursor;
            let child_x = row_x + CHILD_INDENT;
            let child_w = (row_w - CHILD_INDENT).max(0.0);

            // 添加 profile（Forge 中在列表上方：输入框 + Plus 图标按钮）。
            let add_row = Rect::new(child_x, *cursor, child_w, ROW_H);
            if visible(add_row, clip) {
                let plus = Rect::new(add_row.right() - 4.0 - 24.0, add_row.y + 2.0, 24.0, 24.0);
                let field = Rect::new(
                    child_x + 4.0,
                    add_row.y,
                    (plus.x - 4.0 - child_x - 4.0).max(0.0),
                    28.0,
                );
                let focused = app.focus == Focus::MavenProfile;
                draw_input_box(app, frame, field, clip, focused);
                let text = app.maven.profile_field.text().to_string();
                let inner = field.inset(8.0, 0.0);
                if text.is_empty() {
                    label(
                        frame,
                        app,
                        app.fonts.ui,
                        (inner.x, inner),
                        t!("maven-profile-placeholder"),
                        maven_subtle(app),
                        inner,
                    );
                } else {
                    label(
                        frame,
                        app,
                        app.fonts.ui,
                        (inner.x, inner),
                        &text,
                        maven_fg(app),
                        inner,
                    );
                }
                app.hits.maven.push((field, MavenTarget::ProfileInput));
                if hovered(app, plus) {
                    frame.rect_clipped(plus, 6.0, maven_accent(app), clip);
                }
                icons::forge::plus(frame, center(plus), 14.0, maven_subtle(app), clip);
                app.hits.maven.push((plus, MavenTarget::ProfileAdd));
            }
            *cursor += ROW_H;

            for id in &profile_ids {
                let row = Rect::new(child_x, *cursor, child_w, ROW_H);
                if visible(row, clip) {
                    if hovered(app, row) {
                        frame.rect_clipped(row, 4.0, maven_accent(app), clip);
                    }
                    let checked = app.maven.profiles.contains(id);
                    let box_rect = Rect::new(row.x + 8.0, row.y, 16.0, ROW_H);
                    let state = checked.then_some(true);
                    icons::checkbox_sized(
                        frame,
                        center(box_rect),
                        16.0,
                        state,
                        maven_primary(app),
                        maven_checkbox_border(app),
                        Color::hex(0xFFFFFF),
                        clip,
                    );
                    let label_clip = Rect::new(
                        box_rect.right() + 8.0,
                        row.y,
                        (row.right() - box_rect.right() - 16.0).max(0.0),
                        row.h,
                    );
                    label(
                        frame,
                        app,
                        app.fonts.ui,
                        (label_clip.x, row),
                        id,
                        maven_fg(app),
                        label_clip,
                    );
                    app.hits
                        .maven
                        .push((row, MavenTarget::ToggleProfile(id.clone())));
                }
                *cursor += ROW_H;
            }
            let bottom = *cursor;
            draw_guide(frame, clip, row_x + 16.0, top, bottom, app);
        }
        *cursor += TREE_GAP;
    }

    // 反应堆根本身就是根模块行，不再额外画一行标题。
    draw_module(
        app, frame, area, clip, cursor, root, row_x, row_w, 0.0, None, true,
    );
}

fn draw_guide(frame: &mut Frame<'_>, clip: Rect, x: f32, top: f32, bottom: f32, app: &App) {
    // 子层级左侧的 1px 引导线，使用边框色与背景色按 60% 混合。
    let top = top.max(clip.y);
    let bottom = bottom.min(clip.bottom());
    if bottom > top {
        frame.rect_clipped(
            Rect::new(x, top, 1.0, bottom - top),
            0.0,
            super::blend_color(maven_border(app), app.palette.sidebar_bg, 0.6),
            clip,
        );
    }
}

#[derive(Clone, Copy)]
enum BranchIcon {
    Folder,
    Cog,
    Package,
}

#[allow(clippy::too_many_arguments)]
fn draw_branch_row(
    app: &mut App,
    frame: &mut Frame<'_>,
    area: Rect,
    clip: Rect,
    row: Rect,
    indent: f32,
    expanded: bool,
    icon: BranchIcon,
    title: &str,
) {
    let row = Rect::new(row.x + indent, row.y, (row.w - indent).max(0.0), row.h);
    // 竖线和图标都相对实际行矩形；分支行本身没有悬停底色。
    let chevron = Rect::new(row.x, row.y, 24.0, row.h);
    // 分支展开箭头使用 12 号 lucide `ChevronDown` / `ChevronRight`。
    if expanded {
        icons::forge::chevron_down(frame, center(chevron), 12.0, maven_chevron(app), clip);
    } else {
        icons::forge::chevron_right(frame, center(chevron), 12.0, maven_chevron(app), clip);
    }
    let icon_rect = Rect::new(chevron.right(), row.y, 24.0, row.h);
    let tint = maven_primary(app);
    let c = center(icon_rect);
    match icon {
        BranchIcon::Folder => icons::forge::folder(frame, c, 14.0, tint, clip),
        BranchIcon::Cog => icons::forge::cog(frame, c, 14.0, tint, clip),
        BranchIcon::Package => icons::forge::package(frame, c, 14.0, tint, clip),
    }
    let text_x = icon_rect.right() + 0.0;
    let _ = (area, row);
    let text_clip = Rect::new(text_x, row.y, (row.right() - text_x - 8.0).max(0.0), row.h);
    label(
        frame,
        app,
        app.fonts.ui,
        (text_x, row),
        title,
        maven_fg(app),
        text_clip,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_module(
    app: &mut App,
    frame: &mut Frame<'_>,
    area: Rect,
    clip: Rect,
    cursor: &mut f32,
    module: &MavenModule,
    row_x: f32,
    row_w: f32,
    indent: f32,
    module_key: Option<String>,
    is_root: bool,
) {
    let has_children = !module.modules.is_empty()
        || !module.source_roots.is_empty()
        || !module.dependencies.is_empty();
    let branch_id = if is_root {
        "project".to_string()
    } else {
        format!("module:{}", module.relative_path)
    };
    let expanded = app.maven.is_expanded(&branch_id);
    let row = Rect::new(row_x + indent, *cursor, (row_w - indent).max(0.0), ROW_H);
    let selected = is_root
        .then(|| app.maven.selected_module.is_none())
        .unwrap_or_else(|| {
            app.maven.selected_module.as_deref() == Some(module.relative_path.as_str())
        });
    if visible(row, clip) {
        if selected {
            frame.rect_clipped(row, 4.0, maven_selected(app), clip);
        }
        let chevron = Rect::new(row.x, row.y, 24.0, ROW_H);
        if has_children {
            if expanded {
                icons::forge::chevron_down(frame, center(chevron), 12.0, maven_chevron(app), clip);
            } else {
                icons::forge::chevron_right(frame, center(chevron), 12.0, maven_chevron(app), clip);
            }
            app.hits
                .maven
                .push((chevron, MavenTarget::ToggleBranch(branch_id.clone())));
        }
        let icon_rect = Rect::new(chevron.right(), row.y, 24.0, ROW_H);
        if is_root {
            // 反应堆行的图标使用 14 号 Maven 品牌字形，颜色为主色蓝。
            icons::forge::maven_size(frame, center(icon_rect), 14.0, maven_primary(app), clip);
        } else {
            icons::forge::package(frame, center(icon_rect), 14.0, maven_primary(app), clip);
        }
        let title_x = icon_rect.right();
        let sub = if is_root {
            module.packaging.clone()
        } else {
            module.relative_path.clone()
        };
        let avail = (row.right() - 8.0 - title_x).max(0.0);
        let title_clip = Rect::new(title_x, row.y, avail, row.h);
        let end_x = label(
            frame,
            app,
            app.fonts.ui,
            (title_x, row),
            &module.artifact_id,
            maven_fg(app),
            title_clip,
        );
        if !sub.is_empty() && end_x + 6.0 < row.right() - 8.0 {
            let sub_x = end_x + 6.0;
            let room = (row.right() - 8.0 - sub_x).max(0.0);
            let sub = ellipsize_mono(frame, &sub, app.fonts.ui_small, room);
            let sub_clip = Rect::new(sub_x, row.y, room, row.h);
            mono_label(
                frame,
                app,
                app.fonts.ui_small,
                (sub_x, row),
                &sub,
                maven_subtle(app),
                sub_clip,
            );
        }
        app.hits
            .maven
            .push((row, MavenTarget::ModuleRow(module_key.clone())));
    }
    *cursor += ROW_H;
    if !expanded || !has_children {
        return;
    }

    let children_top = *cursor;
    let branch_indent = indent + CHILD_INDENT;
    let sub_indent = branch_indent + CHILD_INDENT;

    // Source Roots 分支：没有源码根时不显示。
    if !module.source_roots.is_empty() {
        let sources_id = format!("module:{}:sources", module.relative_path);
        draw_branch(
            app,
            frame,
            area,
            clip,
            cursor,
            row_x,
            row_w,
            branch_indent,
            &sources_id,
            BranchIcon::Folder,
            t!("maven-source-roots"),
        );
        if app.maven.is_expanded(&sources_id) {
            for root in &module.source_roots {
                let row = Rect::new(
                    row_x + sub_indent,
                    *cursor,
                    (row_w - sub_indent).max(0.0),
                    ROW_H,
                );
                if visible(row, clip) {
                    let icon_rect = Rect::new(row.x + 8.0, row.y, 24.0, ROW_H);
                    let tone = if root.kind.starts_with("test") {
                        maven_success(app)
                    } else {
                        maven_primary(app)
                    };
                    icons::forge::folder(frame, center(icon_rect), 14.0, tone, clip);
                    let text_x = icon_rect.right();
                    let kind_text = source_kind_label(&root.kind);
                    let kind_w = frame.measure(Font::mono(app.fonts.ui_small), kind_text);
                    let sub_x = (row.right() - 8.0 - kind_w).max(text_x);
                    let text_clip =
                        Rect::new(text_x, row.y, (sub_x - 6.0 - text_x).max(0.0), row.h);
                    label(
                        frame,
                        app,
                        app.fonts.ui,
                        (text_x, row),
                        &root.path,
                        maven_fg(app),
                        text_clip,
                    );
                    let sub_rect = Rect::new(
                        sub_x,
                        row.y,
                        kind_w.min((row.right() - 8.0 - sub_x).max(0.0)),
                        row.h,
                    );
                    mono_label(
                        frame,
                        app,
                        app.fonts.ui_small,
                        (sub_x, row),
                        kind_text,
                        maven_subtle(app),
                        sub_rect,
                    );
                }
                *cursor += ROW_H;
            }
        }
    }

    // Lifecycle 分支。
    let lifecycle_id = format!("module:{}:lifecycle", module.relative_path);
    draw_branch(
        app,
        frame,
        area,
        clip,
        cursor,
        row_x,
        row_w,
        branch_indent,
        &lifecycle_id,
        BranchIcon::Cog,
        t!("maven-lifecycle"),
    );
    if app.maven.is_expanded(&lifecycle_id) {
        for phase in PHASES {
            let row = Rect::new(
                row_x + sub_indent,
                *cursor,
                (row_w - sub_indent).max(0.0),
                ROW_H,
            );
            if visible(row, clip) {
                let phase_selected = selected && app.maven.selected_phase == phase;
                if phase_selected {
                    frame.rect_clipped(row, 4.0, maven_selected(app), clip);
                } else if hovered(app, row) {
                    frame.rect_clipped(row, 4.0, maven_accent(app), clip);
                }
                let icon_rect = Rect::new(row.x + 8.0, row.y, 24.0, ROW_H);
                let tone = if phase_selected {
                    maven_success(app)
                } else {
                    maven_subtle(app)
                };
                icons::forge::play_outline(frame, center(icon_rect), 12.0, tone, clip);
                let text_x = icon_rect.right();
                let color = if phase_selected {
                    maven_fg(app)
                } else {
                    maven_subtle(app)
                };
                let text_clip =
                    Rect::new(text_x, row.y, (row.right() - text_x - 8.0).max(0.0), row.h);
                label(
                    frame,
                    app,
                    app.fonts.ui,
                    (text_x, row),
                    phase,
                    color,
                    text_clip,
                );
                app.hits.maven.push((
                    row,
                    MavenTarget::PhaseRow(module_key.clone(), phase.to_string()),
                ));
            }
            *cursor += ROW_H;
        }
    }

    // Dependencies 分支。
    let deps_id = format!("module:{}:deps", module.relative_path);
    draw_branch(
        app,
        frame,
        area,
        clip,
        cursor,
        row_x,
        row_w,
        branch_indent,
        &deps_id,
        BranchIcon::Package,
        t!("maven-dependencies"),
    );
    if app.maven.is_expanded(&deps_id) {
        if module.dependencies.is_empty() {
            let row = Rect::new(
                row_x + sub_indent,
                *cursor,
                (row_w - sub_indent).max(0.0),
                ROW_H,
            );
            if visible(row, clip) {
                let text_clip = Rect::new(row.x + 8.0, row.y, (row.w - 16.0).max(0.0), row.h);
                label(
                    frame,
                    app,
                    app.fonts.ui,
                    (text_clip.x, row),
                    t!("maven-no-dependencies"),
                    maven_subtle(app),
                    text_clip,
                );
            }
            *cursor += ROW_H;
        } else {
            for dep in &module.dependencies {
                let row = Rect::new(
                    row_x + sub_indent,
                    *cursor,
                    (row_w - sub_indent).max(0.0),
                    ROW_H,
                );
                if visible(row, clip) {
                    let icon_rect = Rect::new(row.x + 24.0, row.y, 24.0, ROW_H);
                    icons::forge::package(frame, center(icon_rect), 14.0, maven_primary(app), clip);
                    let text_x = icon_rect.right();
                    let avail = (row.right() - 8.0 - text_x).max(0.0);
                    let title_clip = Rect::new(text_x, row.y, avail, row.h);
                    let end_x = label(
                        frame,
                        app,
                        app.fonts.ui,
                        (text_x, row),
                        &dep.artifact_id,
                        maven_fg(app),
                        title_clip,
                    );
                    let mut parts = vec![dep.group_id.clone()];
                    if !dep.version.is_empty() {
                        parts.push(dep.version.clone());
                    }
                    if !dep.scope.is_empty() {
                        parts.push(dep.scope.clone());
                    }
                    let sub = parts
                        .into_iter()
                        .filter(|s| !s.is_empty())
                        .collect::<Vec<_>>()
                        .join(" · ");
                    if !sub.is_empty() && end_x + 6.0 < row.right() - 8.0 {
                        let sub_x = end_x + 6.0;
                        let room = (row.right() - 8.0 - sub_x).max(0.0);
                        let sub = ellipsize_mono(frame, &sub, app.fonts.ui_small, room);
                        let sub_clip = Rect::new(sub_x, row.y, room, row.h);
                        mono_label(
                            frame,
                            app,
                            app.fonts.ui_small,
                            (sub_x, row),
                            &sub,
                            maven_subtle(app),
                            sub_clip,
                        );
                    }
                }
                *cursor += ROW_H;
            }
        }
    }

    // 子模块。
    for child in &module.modules {
        draw_module(
            app,
            frame,
            area,
            clip,
            cursor,
            child,
            row_x,
            row_w,
            branch_indent,
            Some(child.relative_path.clone()),
            false,
        );
    }
    let children_bottom = *cursor;
    draw_guide(
        frame,
        clip,
        row_x + indent + 16.0,
        children_top,
        children_bottom,
        app,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_branch(
    app: &mut App,
    frame: &mut Frame<'_>,
    area: Rect,
    clip: Rect,
    cursor: &mut f32,
    row_x: f32,
    row_w: f32,
    indent: f32,
    id: &str,
    icon: BranchIcon,
    title: &str,
) {
    let expanded = app.maven.is_expanded(id);
    let row = Rect::new(row_x, *cursor, row_w, ROW_H);
    if visible(row, clip) {
        draw_branch_row(app, frame, area, clip, row, indent, expanded, icon, title);
        app.hits
            .maven
            .push((row, MavenTarget::ToggleBranch(id.to_string())));
    }
    *cursor += ROW_H;
}

fn source_kind_label(kind: &str) -> &'static str {
    match kind {
        "mainJava" => t!("maven-kind-main-java"),
        "mainResources" => t!("maven-kind-main-resources"),
        "testJava" => t!("maven-kind-test-java"),
        "testResources" => t!("maven-kind-test-resources"),
        _ => "",
    }
}

fn visible(row: Rect, clip: Rect) -> bool {
    row.bottom() > clip.y && row.y < clip.bottom()
}

/// 按等宽字体宽度截断 `text` 到 `max` 内，放不下时末尾加省略号。
fn ellipsize_mono(frame: &mut Frame<'_>, text: &str, size: f32, max: f32) -> String {
    let font = Font::mono(size);
    if frame.measure(font, text) <= max {
        return text.to_string();
    }
    if max <= frame.measure(font, "…") {
        return String::new();
    }
    let mut out = String::new();
    for ch in text.chars() {
        let mut candidate = out.clone();
        candidate.push(ch);
        candidate.push('…');
        if frame.measure(font, &candidate) > max {
            break;
        }
        out.push(ch);
    }
    out.push('…');
    out
}
