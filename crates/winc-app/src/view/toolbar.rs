//! 窗口最上方的 IDE 标题栏（1:1 仿 Forge 的 TitleBar）：
//! 返回最左的应用标记，其右是工程名和当前分支；右端依次是运行配置选择器、运行/停止、
//! 查找、设置，最右端的窗口按钮由 [`super::workspace::top_bar::draw_window_controls`] 绘制。
//! 侧栏开关由 [`super::workspace::sidebar::draw_sidebar_button`] 画在这一行里。
//! 按钮的命中范围在这里记下（`hits.toolbar`），点击和悬停由输入层按 `Target::Toolbar` /
//! `Hover::Toolbar` 处理。

use super::*;
use crate::app::ToolbarButton;

/// 左侧应用标记所在格子的宽度（与左侧活动栏同宽）。
const APP_CELL_W: f32 = RAIL_W;
/// 标题栏左侧内容离活动栏右缘的留白（Forge `.titlebar-drag` 的 `padding-left: 10px`）。
const LEAD_PAD: f32 = 10.0;
/// 工具按钮（工程、分支、运行配置）的高度。
const CHIP_H: f32 = 30.0;
/// 工具按钮的左右内边距。
const CHIP_PAD_L: f32 = 10.0;
const CHIP_PAD_R: f32 = 6.0;
/// 图标与文字之间的距离。
const CHIP_GAP: f32 = 6.0;
/// 相邻按钮之间的距离。
const CHIP_SPACE: f32 = 4.0;
/// 分支名最长显示的宽度（逻辑像素）；放不下时截短。
const BRANCH_MAX: f32 = 180.0;
/// 运行配置选择器的最大宽度（Forge `.run-selector { max-width: 240px }`）。
const RUN_SELECTOR_MAX: f32 = 240.0;
/// 工具栏上图标按钮的边长（Forge `.icon-button.is-toolbar { 25px }`）。
const TOOL_BTN: f32 = crate::theme::TOOLBAR_BUTTON;
/// 标题栏右端到窗口按钮之间的留白。
const EDGE: f32 = 10.0;

/// 绘制窗口最上方的 IDE 标题栏。
pub(in crate::view) fn draw_toolbar(app: &mut App, frame: &mut Frame<'_>) {
    let area = app.layout.toolbar;
    if area.w <= 0.0 || area.h <= 0.0 {
        return;
    }
    let palette = app.palette.clone();
    let p = &*palette;
    let clip = Rect::new(area.x, area.y, area.w, (area.h - 1.0).max(0.0));
    // 整行底色由窗口背景（项目晕染或窗框底色）提供，这里只画底边的分隔线，使工具栏与下方的卡片分开。
    let line = Rect::new(area.x, area.bottom() - 1.0, area.w, 1.0);
    frame.rect_clipped(line, 0.0, p.border, area);

    // 右端留给窗口按钮。
    let controls = app.layout.controls;
    let right = if controls.w > 0.0 {
        (controls.x - 6.0).min(area.right() - EDGE)
    } else {
        area.right() - EDGE
    };

    let btn_y = area.y + ((area.h - TOOL_BTN) / 2.0).round();

    // ---- 右侧工具组：从右往左排 设置、查找；开启终端模块时才排运行/停止和运行配置选择器 ----
    let settings = Rect::new(right - TOOL_BTN, btn_y, TOOL_BTN, TOOL_BTN);
    let search = Rect::new(settings.x - 2.0 - TOOL_BTN, btn_y, TOOL_BTN, TOOL_BTN);
    let terminal = app.terminal_enabled();
    // 与 Forge RunControls 一致：绿点与「重跑」跟着选中的配置走，停止按钮则
    // 只要任意运行会话（含 Maven 启动的临时会话）在跑就出现。
    let selected_running = terminal && app.run_config_running();
    let any_running = terminal && app.any_run_running();
    // Forge `.run-controls`：配置选择器、运行/重跑、停止横向排在一起，间距 4；
    // 整组与右侧查找按钮之间留 6。没有终端权限时整组不占位置也不绘制。
    let mut cluster_left = search.x - 6.0;
    let (stop, run) = if terminal {
        let run_group_right = search.x - 6.0;
        let stop = if any_running {
            Rect::new(run_group_right - TOOL_BTN, btn_y, TOOL_BTN, TOOL_BTN)
        } else {
            Rect::default()
        };
        let run = if any_running {
            Rect::new(stop.x - 4.0 - TOOL_BTN, btn_y, TOOL_BTN, TOOL_BTN)
        } else {
            Rect::new(run_group_right - TOOL_BTN, btn_y, TOOL_BTN, TOOL_BTN)
        };
        cluster_left = run.x - 4.0;
        (stop, run)
    } else {
        (Rect::default(), Rect::default())
    };

    let selected = if terminal { app.run.current() } else { None };
    let run_label = match selected {
        Some(entry) => app.run.label(entry),
        None => t!("run-config-none").to_owned(),
    };
    // Forge `.run-selector`：1px 边框 + 左 7 右 5 内边距 + 13px 图标（无选中配置时 Forge
    // 不画图标也不占间距）+ 两处 6px 间距 + 12px 箭头；选中的配置在跑时图标和名字之间多一颗
    // 7px 的绿点（两边各多一个 6px 间距）。
    let selector = if terminal {
        let selector_fixed = 2.0
            + 7.0
            + if selected.is_some() { 13.0 + 6.0 } else { 0.0 }
            + 6.0
            + 12.0
            + 5.0
            + if selected_running { 7.0 + 6.0 } else { 0.0 };
        let selector_room = (cluster_left - (RAIL_W + LEAD_PAD + 200.0)).min(RUN_SELECTOR_MAX);
        if selector_room >= selector_fixed + 24.0 {
            let text_max = selector_room - selector_fixed;
            let text = truncate_end(frame, &run_label, app.fonts.ui, text_max);
            let text_w = frame.measure(Font::ui(app.fonts.ui), &text);
            let w = (selector_fixed + text_w).min(selector_room);
            let rect =
                Rect::new(cluster_left - w, area.y + ((area.h - 25.0) / 2.0).round(), w, 25.0);
            cluster_left = rect.x - 6.0;
            Some((rect, text))
        } else {
            None
        }
    } else {
        None
    };

    // ---- 左端：应用标记（侧栏展开时显示；收起时这里换成侧栏开关） ----
    let sidebar_open = app.sidebar_open();
    if sidebar_open {
        let mark = Rect::new(
            area.x + (APP_CELL_W - 18.0) / 2.0,
            area.y + ((area.h - 18.0) / 2.0).round(),
            18.0,
            18.0,
        );
        frame.rect_clipped(mark, 4.5, p.accent, clip);
        // 与 Forge 图标一致：圆角蓝色方块里是白色的 F（左边一条圆角竖条，右边上下两条横条）。
        let ink = p.text_on_accent;
        let bar = |x: f32, y: f32, w: f32, h: f32| Rect::new(mark.x + x, mark.y + y, w, h);
        frame.rect_clipped(bar(4.95, 3.6, 3.06, 10.8), 1.4, ink, clip);
        frame.rect_clipped(bar(9.09, 3.6, 4.86, 2.79), 1.1, ink, clip);
        frame.rect_clipped(bar(9.09, 8.01, 3.78, 2.79), 1.1, ink, clip);
    }

    // ---- 左侧工程与分支：侧栏收起时与 Forge 一样整段隐藏，只留最左的侧栏开关 ----
    let lead_x = area.x + APP_CELL_W + LEAD_PAD;
    if sidebar_open {
        let chips_right = {
            let band = (app.layout.sidebar.right() - 36.0).min(area.right());
            band.min(cluster_left)
        };
        let mut x = lead_x;
        let chip_y = area.y + ((area.h - CHIP_H) / 2.0).round();

        // ---- 工程按钮（Forge ProjectPicker 芯片）：项目头像、项目名、运行绿点、多项目数量角标、
        // 下拉箭头。点击弹出项目切换器。 ----
        let opened = app.editor.workspace.is_some();
        let project = app
            .project_name()
            .unwrap_or_else(|| t!("workspace-sidebar-no-folder").to_owned());
        let root_text = app
            .editor
            .root()
            .map(|root| root.to_string_lossy().into_owned())
            .unwrap_or_default();
        let open_projects = app.link.shared.open_projects();
        let open_count = open_projects.len();
        let running = open_projects
            .iter()
            .any(|item| Some(item.key) == app.link.key && item.running);
        // Forge `.ws-count`：min-width 17、高 16、左右 4 内边距、10.5 号粗体数字 + 1px 边框。
        let badge_font = app.fonts.ui * (10.5 / 13.0);
        let count_text = open_count.to_string();
        let count_w = if open_count > 1 {
            let text = frame.measure(Font::ui(badge_font), &count_text);
            Some((text + 8.0 + 2.0).max(17.0).ceil())
        } else {
            None
        };
        // 头像/图标（20 或 16）+ 间隔 6；运行绿点前 6 + 6；数量角标前 6 + 角标宽；箭头前 6 + 13；右 6。
        let lead_room = if opened { 20.0 } else { 16.0 } + CHIP_GAP;
        let running_room = if opened && running { CHIP_GAP + 6.0 } else { 0.0 };
        let count_room = count_w.map_or(0.0, |w| CHIP_GAP + w);
        let fixed = CHIP_PAD_L + lead_room + running_room + count_room + CHIP_GAP + 13.0 + CHIP_PAD_R;
        let max_w = (chips_right - x).max(0.0);
        if max_w >= 56.0 {
            let chip_max = max_w.min(260.0);
            let name_max = (chip_max - fixed).max(24.0);
            let name = truncate_end(frame, &project, app.fonts.ui, name_max);
            let name_w = frame.measure(Font::ui(app.fonts.ui), &name);
            let w = (fixed + name_w).min(chip_max);
            let rect = Rect::new(x, chip_y, w, CHIP_H);
            let hovered = app.pointer.hover == Hover::Toolbar(ToolbarButton::Project);
            let open = app.overlays.menu_button == Some(MenuButton::Project);
            if hovered || open {
                frame.rect_clipped(rect, RADIUS_ROW, p.hover, clip);
            }
            let cy = rect.y + CHIP_H / 2.0;
            if opened {
                let avatar = Rect::new(
                    rect.x + CHIP_PAD_L,
                    (cy - 10.0).round(),
                    20.0,
                    20.0,
                );
                super::avatar::draw_avatar(app, frame, avatar, &project, &root_text, clip);
            } else {
                icons::forge::folder(
                    frame,
                    (rect.x + CHIP_PAD_L + 8.0, cy),
                    16.0,
                    p.text_muted,
                    clip,
                );
            }
            let color = if opened { p.text } else { p.text_muted };
            let tx = ui_text(
                frame,
                app,
                rect.x + CHIP_PAD_L + lead_room,
                rect,
                &name,
                color,
                clip,
            );
            let mut cx = tx;
            if opened && running {
                cx += CHIP_GAP;
                let dot = Rect::new((cx + 0.0).round(), (cy - 3.0).round(), 6.0, 6.0);
                frame.rect_clipped(dot, 3.0, p.git_added, clip);
                cx += 6.0;
            }
            if let Some(bw) = count_w {
                cx += CHIP_GAP;
                let badge = Rect::new(cx, (cy - 8.0).round(), bw, 16.0);
                frame.rect_clipped(badge, 8.0, p.border, clip);
                frame.rect_clipped(badge.inset(1.0, 1.0), 7.0, p.editor_bg, clip);
                let tw = frame.measure(Font::ui(badge_font), &count_text);
                label(
                    frame,
                    app,
                    badge_font,
                    (badge.x + (badge.w - tw) / 2.0, badge),
                    &count_text,
                    p.text_muted,
                    clip,
                );
                cx += bw;
            }
            icons::forge::chevron_down(
                frame,
                (cx + CHIP_GAP + 6.5, cy),
                13.0,
                p.text_muted,
                clip,
            );
            app.hits.toolbar.push((rect, ToolbarButton::Project));
            x = rect.right() + CHIP_SPACE;
        }

        // ---- 分支按钮：与状态栏的分支项共用同一份绘制（图标、分支名、领先落后计数、下拉箭头） ----
        if let Some(label) = git::track::current_label(app) {
            let avail = (chips_right - x).max(0.0);
            if avail >= 64.0 {
                let size = app.fonts.ui_small;
                let (name, counts, rest) = git::track::parts(&label);
                let space = frame.measure(Font::ui(size), " ");
                let counts_w = if counts.is_empty() {
                    0.0
                } else {
                    space + git::track::width(frame, size, &counts)
                };
                let rest_w = frame.measure(Font::ui(size), rest);
                let chrome = CHIP_PAD_L
                    + git::track::BRANCH_ICON
                    + git::track::BRANCH_ARROW
                    + CHIP_PAD_R;
                let text_max = (avail.min(BRANCH_MAX) - chrome - counts_w - rest_w).max(24.0);
                let name = truncate_end(frame, name, size, text_max);
                let name_w = frame.measure(Font::ui(size), &name);
                let w = chrome + name_w + counts_w + rest_w;
                let rect = Rect::new(x, chip_y, w, CHIP_H);
                let hovered = app.pointer.hover == Hover::Toolbar(ToolbarButton::Branch);
                let open = app.branch_picker_from(crate::app::GitAnchor::Toolbar);
                draw_button(frame, p, rect, clip, hovered, open);
                let mut shown = name.into_owned();
                for count in &counts {
                    shown.push(' ');
                    shown.push_str(&count.text);
                }
                shown.push_str(rest);
                git::track::draw_branch(
                    frame,
                    app,
                    (rect.x + CHIP_PAD_L, rect),
                    &shown,
                    clip,
                    1.0,
                );
                app.hits.toolbar.push((rect, ToolbarButton::Branch));
            }
        }
    }

    // ---- 运行配置选择器（1px 细边 + 深色底，内容为图标、配置名和下拉箭头） ----
    if let Some((rect, text)) = selector {
        let hovered = app.pointer.hover == Hover::Toolbar(ToolbarButton::RunConfig);
        let open = app.overlays.menu_button == Some(MenuButton::RunConfigs);
        frame.rect_clipped(rect, RADIUS_ROW, p.border, clip);
        let fill = if hovered || open { p.hover } else { p.tab_fill };
        frame.rect_clipped(rect.inset(1.0, 1.0), RADIUS_ROW - 1.0, fill, clip);
        let cy = rect.y + rect.h / 2.0;
        // Forge `RunConfigIcon`：有选中配置才画图标（Java 配置优先画主类源文件图标）。
        if let Some(entry) = selected {
            draw_run_config_icon(
                app,
                frame,
                entry,
                (rect.x + 1.0 + 7.0 + 6.5, cy),
                13.0,
                clip,
            );
        }
        let after_icon = rect.x + 1.0 + 7.0 + if selected.is_some() { 13.0 + 6.0 } else { 0.0 };
        let text_x = if selected_running {
            // 运行中：图标（13）后隔 6 放 7px 绿点，再隔 6 到配置名。
            let dot_cx = after_icon + 3.5;
            frame.rect_clipped(
                Rect::new(dot_cx - 3.5, cy - 3.5, 7.0, 7.0),
                3.5,
                forge_run_dot(p, false),
                clip,
            );
            after_icon + 7.0 + 6.0
        } else {
            after_icon
        };
        ui_text(frame, app, text_x, rect, &text, p.text, clip);
        icons::forge::chevron_down(
            frame,
            (rect.right() - 1.0 - 5.0 - 6.0, cy),
            12.0,
            if hovered || open { p.text } else { forge_secondary(p) },
            clip,
        );
        app.hits.toolbar.push((rect, ToolbarButton::RunConfig));
    }

    // ---- 运行 / 重跑按钮：只有开启终端模块时才显示；空闲时是绿色播放三角，
    // 运行中换成绿底白色重跑图标 ----
    // 颜色随深浅主题取 Forge `--run-solid` / `--stop-solid`；悬停是 color-mix(black 10%, 该色)。
    if terminal {
        let (run_bg, run_hover) = if p.dark {
            (0x338555u32, 0x2E784Du32)
        } else {
            (0x369650, 0x318748)
        };
        let hovered = app.pointer.hover == Hover::Toolbar(ToolbarButton::Run);
        if selected_running {
            let bg = Color::hex(if hovered { run_hover } else { run_bg });
            frame.rect_clipped(run, RADIUS_ROW, bg, clip);
            icons::forge::rerun_solid(frame, center(run), 14.0, p.text_on_accent, clip);
        } else {
            if hovered {
                frame.rect_clipped(run, RADIUS_ROW, p.hover, clip);
            }
            icons::forge::run_solid(frame, center(run), 14.0, Color::hex(run_bg), clip);
        }
        app.hits.toolbar.push((run, ToolbarButton::Run));

        // ---- 停止按钮：有运行会话就出现，Forge 的红底白方块 ----
        if any_running {
            let (stop_bg, stop_hover) = if p.dark {
                (0xC54E58u32, 0xB1464Fu32)
            } else {
                (0xE55765, 0xCE4E5B)
            };
            let hovered = app.pointer.hover == Hover::Toolbar(ToolbarButton::Stop);
            let bg = Color::hex(if hovered { stop_hover } else { stop_bg });
            frame.rect_clipped(stop, RADIUS_ROW, bg, clip);
            icons::forge::stop_solid(frame, center(stop), 12.0, p.text_on_accent, clip);
            app.hits.toolbar.push((stop, ToolbarButton::Stop));
        }
    }

    // ---- 查找与设置 ----
    for (rect, button, tip) in [
        (search, ToolbarButton::Search, "workspace-sidebar-search"),
        (settings, ToolbarButton::Settings, "cmd-settings"),
    ] {
        let hovered = app.pointer.hover == Hover::Toolbar(button);
        if hovered {
            frame.rect_clipped(rect, RADIUS_ROW, p.hover, clip);
        }
        let color = if hovered { p.text } else { forge_secondary(p) };
        if button == ToolbarButton::Search {
            icons::forge::search(frame, center(rect), 17.0, color, clip);
        } else {
            let _ = tip;
            icons::forge::settings(frame, center(rect), 17.0, color, clip);
        }
        app.hits.toolbar.push((rect, button));
    }
}

