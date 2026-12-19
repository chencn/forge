//! 界面绘制。
//!
//! [`draw`] 规定一帧的绘制顺序；各区域的绘制在子模块中，本模块还提供各子模块共用的绘制辅助函数。
//!
//! 几何量一律以逻辑像素为单位（缩放倍数由 [`Frame`] 换算到物理像素），原点在窗口左上角，
//! x 向右、y 向下；各区域的位置由 `crate::layout` 计算。

use std::borrow::Cow;
use std::ops::Range;

use cpui_render::{Color, ColorStop, Corners, Font, Frame, GradientShape, Rect, Stroke};
use unicode_segmentation::UnicodeSegmentation;
use winc_editor::EntryKind;
use winc_i18n::t;

use crate::app::animation::{Card, dialog_curve, reveal};
use crate::app::workspace::picker::picker_parts;
use crate::app::workspace::tab_names::{tab_folder, tab_icon_name};
use crate::app::{
    App, DropZone, Hover, MenuButton, Parent, ScrollArea, ThumbLook, WORD_HIGHLIGHT_COUNT,
};
use crate::field::{FieldView, TextField};
use crate::icons;
use crate::keymap::{self, Action};
use crate::layout::{drawn_scroll, drawn_scroll_line, scrollbar_thumb};
use crate::theme::*;

mod alert;
mod avatar;
mod controls;
mod dialog;
mod diff;
mod editor;
mod fields;
mod find_bar;
mod git;
mod maven;
mod overlays;
mod plugin_buttons;
mod plugin_input;
mod popover;
mod popup_menu;
pub(crate) mod preview;
mod rail;
mod settings;
pub(crate) use settings::CachedMdLayout;
mod shaped;
mod status;
mod suggest;
mod terminal;
mod toolbar;
mod tooltip;
mod workspace;

pub(crate) use editor::{MinimapCache, RulerCache};
use fields::*;
use find_bar::draw_search;
use overlays::{draw_conflict, draw_goto, draw_notice_stack, draw_picker};
use status::draw_status;
use workspace::sidebar::{
    draw_sidebar, draw_sidebar_button, draw_tree_overflow, draw_tree_overflow_closing,
    tree_overflow,
};
use workspace::top_bar::{draw_top_bar, draw_window_controls};

/// 新的结果还没有到达时，上一次的结果（搜索对话框的各处匹配、重新读取的日志）的不透明度。
const STALE_ALPHA: f32 = 0.45;

/// 返回本帧的底色矩形：侧栏、顶栏、编辑区的底色，由 [`draw`] 最先绘制。
///
/// `App::declare_base` 事先向渲染器声明，使其随窗口背景色一趟绘制（见 [`Frame::base`]）。
/// 侧栏收起时其矩形位于窗口之外。
pub(crate) fn base(app: &App) -> [(Rect, Color); 3] {
    let (l, p) = (&app.layout, &*app.palette);
    let content = app.panes.card.unwrap_or_else(|| {
        let editor = l.editor;
        let h = l.plugin_toolbar.h;
        Rect::new(editor.x, editor.y - h, editor.w, editor.h + h)
    });
    [
        (l.sidebar, p.sidebar_bg),
        (l.top_bar, p.editor_bg),
        // 拆分后编辑区只是前台窗格的那一块：底色铺满整个卡片。
        (content, p.editor_bg),
    ]
}

/// Forge 顶栏项目晕染色（浅色），下标为工程路径的 FNV-1a 哈希取模 9。
const PROJECT_GRADIENT_LIGHT: [u32; 9] = [
    0xF7D7CB, 0xF5E6B8, 0xE2F2C9, 0xCBE4F7, 0xD4D2FC, 0xECD3F5, 0xE4D3F5, 0xCEF0E9, 0xCEEDD4,
];
/// Forge 顶栏项目晕染色（深色）。
const PROJECT_GRADIENT_DARK: [u32; 9] = [
    0x664832, 0x5E4724, 0x45522F, 0x335661, 0x394773, 0x613861, 0x503D70, 0x325959, 0x365439,
];
/// 晕染从工程徽章中心向右淡回底色的距离（Forge CSS `--project-gradient-x + 600px`）。
const PROJECT_GRADIENT_REACH_X: f32 = 600.0;
/// 晕染从顶边向下淡回底色的距离（Forge CSS `300px`）。
const PROJECT_GRADIENT_REACH_Y: f32 = 300.0;

/// 按 Forge 的 FNV-1a 64 规则把工程路径映射到 0..9。
pub(in crate::view) fn project_gradient_index(path: &str) -> usize {
    let normalized = path.replace('\\', "/");
    let normalized = normalized.trim_end_matches('/').to_lowercase();
    let mut hash: u64 = 14_695_981_039_346_656_037;
    for byte in normalized.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(1_099_511_628_211);
    }
    (hash % 9) as usize
}

/// 两个颜色按 `t` 混合；`t=1` 取 `fg`，`t=0` 取 `bg`。
fn blend_color(fg: Color, bg: Color, t: f32) -> Color {
    Color {
        r: bg.r + (fg.r - bg.r) * t,
        g: bg.g + (fg.g - bg.g) * t,
        b: bg.b + (fg.b - bg.b) * t,
        a: 1.0,
    }
}

/// 工程晕染的高点 x：顶栏工程徽章中心（与 Forge `--project-gradient-x` 一致）。
fn project_gradient_x() -> f32 {
    // 活动栏 38 + 工具栏左留白 10 + 芯片左内边距 10 + 徽章半宽 10。
    RAIL_W + 10.0 + 10.0 + 10.0
}

/// 当前是否应显示项目晕染，以及峰值的混色。
///
/// 对齐 Forge：只有工程已打开、侧栏展开（顶栏工程徽章可见）时才有晕染；有壁纸时保留壁纸。
fn project_gradient_peak(app: &App) -> Option<Color> {
    if !app.sidebar_open() || app.has_wallpaper() {
        return None;
    }
    let root = app.editor.root()?;
    let path = root.to_string_lossy();
    let index = project_gradient_index(&path);
    let hex = if app.palette.dark {
        PROJECT_GRADIENT_DARK[index]
    } else {
        PROJECT_GRADIENT_LIGHT[index]
    };
    // --project-gradient-peak: color-mix(in srgb, var(--project-gradient-color) 85%, var(--app-bg))
    Some(blend_color(Color::hex(hex), app.palette.frame_bg, 0.85))
}

/// 把项目晕染铺到窗口左上角，再把基础卡片（侧栏、顶栏、编辑区）盖回上面。
///
/// 等效 Forge 的固定背景图：横向从窗口左边底色升到工程徽章处的峰值，再向右 600px 淡回底色；
/// 纵向从顶边 0 到 300px 渐隐回窗口底色。白卡片不吃这层，只有顶栏、活动栏和卡片四周的缝露出来。
fn draw_project_gradient(app: &App, frame: &mut Frame<'_>, bases: &[(Rect, Color)]) {
    let Some(peak) = project_gradient_peak(app) else {
        return;
    };
    let window = app.layout.window;
    if window.w <= 0.0 || window.h <= 0.0 {
        return;
    }
    let bg = app.palette.frame_bg;
    let area = Rect::new(
        window.x,
        window.y,
        window.w,
        window.h.min(PROJECT_GRADIENT_REACH_Y),
    );
    let x = project_gradient_x().clamp(0.0, window.w.max(1.0));
    let end_x = x + PROJECT_GRADIENT_REACH_X;
    let right = if end_x <= window.w {
        bg
    } else {
        // 窗口不够宽时，右边缘停在峰到底色之间（与 CSS 渐变的截断一致）。
        let t = ((window.w - x) / PROJECT_GRADIENT_REACH_X).clamp(0.0, 1.0);
        blend_color(bg, peak, t)
    };
    let left_at = if window.w > 0.0 { x / window.w } else { 0.0 };
    let end_at = if window.w > 0.0 {
        (end_x / window.w).min(1.0)
    } else {
        1.0
    };
    let horizontal = [
        ColorStop::new(bg, 0.0),
        ColorStop::new(peak, left_at),
        ColorStop::new(right, end_at.max(left_at)),
    ];
    frame.fill_gradient(
        area,
        0.0,
        GradientShape::Linear(90.0),
        &horizontal,
        area,
    );
    // 上层：纵向透明 -> 窗口底色，300px 处完全盖回底色。
    let vertical = [
        ColorStop::new(bg.alpha(0.0), 0.0),
        ColorStop::new(bg, 1.0),
    ];
    frame.fill_gradient(area, 0.0, GradientShape::Linear(180.0), &vertical, area);
    // 再画回基础卡片，避免晕染盖到白卡片上（基础底色可能因渲染器缓存而不再重绘）。
    for &(rect, color) in bases {
        frame.surface(rect, color);
    }
}

/// 晕染在任意点的实际底色；用于给卡片圆角外侧补色，使圆角与渐变背景衔接。
/// 运行配置类型图标颜色（逐条对齐 Forge `styles.css` 的 `.run-kind.is-*`）。
///
/// Forge 那边取的是 IDEA 主题 token：`--danger`（npm / Elixir / Ruby / Scala）、
/// `--warning`（Rust / Swift / Zig）、`--success`（Spring / Julia）、`--link`（Gradle /
/// Python / Lua）、青（Go / Wails / Dart / Deno）、紫（.NET / Clojure / PHP）、
/// `--text-tertiary`（Java / Haskell）、`--text-secondary`（C++ / Haskell 之外的灰度）、
/// `--text-muted`（命令行），Maven 单独用 `--maven-primary` 那档蓝。
pub(crate) fn run_icon_color(app: &App, kind: crate::app::terminal::run::RunIconKind) -> cpui_render::Color {
    use crate::app::terminal::run::RunIconKind;
    use cpui_render::Color;
    let p = &app.palette;
    match kind {
        // --danger / --warning：取 Forge 的 ideaTokens 值，两套主题各一档。
        RunIconKind::Npm | RunIconKind::Elixir | RunIconKind::Ruby | RunIconKind::Scala => {
            Color::hex(if p.dark { 0xF57E84 } else { 0xC54E58 })
        }
        RunIconKind::Rust | RunIconKind::Swift | RunIconKind::Zig => {
            Color::hex(if p.dark { 0xD59637 } else { 0xA56906 })
        }
        // --success
        RunIconKind::Spring | RunIconKind::Julia => Color::hex(if p.dark { 0x6DB083 } else { 0x338555 }),
        // --link
        RunIconKind::Gradle | RunIconKind::Python | RunIconKind::Lua => {
            Color::hex(if p.dark { 0x71A1FE } else { 0x2F5EB9 })
        }
        RunIconKind::Go | RunIconKind::Wails | RunIconKind::Dart | RunIconKind::Deno => {
            Color::hex(if p.dark { 0x67E8F9 } else { 0x0E7490 })
        }
        RunIconKind::DotNet | RunIconKind::Clojure | RunIconKind::Php => {
            Color::hex(if p.dark { 0xC4B5FD } else { 0x6D28D9 })
        }
        // --text-tertiary（深浅两套同一档）
        RunIconKind::Java | RunIconKind::Haskell => Color::hex(0x73767C),
        // --text-secondary
        RunIconKind::Cpp => Color::hex(if p.dark { 0x9FA2A8 } else { 0x5F6269 }),
        // --maven-primary（深浅两套同一档蓝）
        RunIconKind::Maven => Color::hex(0x3871E1),
        // --text-muted
        RunIconKind::Shell => Color::hex(if p.dark { 0x8C8F95 } else { 0x6C707E }),
    }
}

/// 绘制 Forge 风格的运行配置类型图标（24 种类型：Spring 叶、npm 包、Java 咖啡、Maven M 等）。
pub(crate) fn draw_run_icon(
    app: &App,
    frame: &mut Frame<'_>,
    kind: crate::app::terminal::run::RunIconKind,
    center: (f32, f32),
    size: f32,
    clip: Rect,
) {
    let color = run_icon_color(app, kind);
    icons::forge::run_kind(frame, center, size, kind, color, clip);
}

/// Forge `styles.css` 里 `.icon-button` 的基础文字色 `--text-secondary`（ideaTokens 两套主题值）。
pub(crate) fn forge_secondary(p: &Palette) -> Color {
    Color::hex(if p.dark { 0x9FA2A8 } else { 0x5F6269 })
}

/// Forge `--text-tertiary`（重跑图标的灰色外圈，深浅同一档）。
pub(crate) fn forge_tertiary(_p: &Palette) -> Color {
    Color::hex(0x73767C)
}

/// Forge `--text-muted`（重跑/停止按钮禁用时的底色，ideaTokens 两套主题值）。
pub(crate) fn forge_muted(p: &Palette) -> Color {
    Color::hex(if p.dark { 0x8C8F95 } else { 0x6C707E })
}

/// Forge `--run-icon` / `--run-solid` 的绿色（浅色 #369650，深色 #338555）。
pub(crate) fn forge_run_color(p: &Palette) -> Color {
    Color::hex(if p.dark { 0x338555 } else { 0x369650 })
}

/// Forge `--stop-solid` 的红色（浅色 #e55765，深色 #c54e58）。
pub(crate) fn forge_stop_color(p: &Palette) -> Color {
    Color::hex(if p.dark { 0xC54E58 } else { 0xE55765 })
}

/// Forge 运行会话状态点（`--run-badge-running` / `--run-badge-error`）的颜色。
pub(crate) fn forge_run_dot(p: &Palette, failed: bool) -> Color {
    if failed {
        Color::hex(if p.dark { 0xDB5C5C } else { 0xE55765 })
    } else {
        Color::hex(if p.dark { 0x5FAD65 } else { 0x55A76A })
    }
}

/// 绘制运行配置图标：Forge `RunConfigIcon` 对 Java 配置优先用主类源文件（`.java`）的 Java
/// 类型图标，其它类型仍按 `RunKindIcon` 绘制。
pub(crate) fn draw_run_config_icon(
    app: &App,
    frame: &mut Frame<'_>,
    entry: &crate::app::terminal::run::RunEntry,
    center: (f32, f32),
    size: f32,
    clip: Rect,
) {
    if entry.icon_kind() == crate::app::terminal::run::RunIconKind::Java {
        if let Some(path) = entry.java_source_file() {
            if icons::draw_java_file_icon(frame, center, size, &path, app.palette.dark, clip) {
                return;
            }
        }
    }
    draw_run_icon(app, frame, entry.icon_kind(), center, size, clip);
}

fn frame_bg_at(app: &App, x: f32, y: f32) -> Color {
    let bg = app.palette.frame_bg;
    let Some(peak) = project_gradient_peak(app) else {
        return bg;
    };
    if y >= PROJECT_GRADIENT_REACH_Y {
        return bg;
    }
    let gx = project_gradient_x();
    let horizontal = if x <= gx {
        if gx > 0.0 {
            blend_color(peak, bg, (x / gx).clamp(0.0, 1.0))
        } else {
            peak
        }
    } else {
        blend_color(bg, peak, ((x - gx) / PROJECT_GRADIENT_REACH_X).clamp(0.0, 1.0))
    };
    let fade = (1.0 - (y.max(0.0) / PROJECT_GRADIENT_REACH_Y)).clamp(0.0, 1.0);
    blend_color(horizontal, bg, fade)
}

/// 绘制编辑区；差异和日志的点击区域裁剪在编辑区内，包括终端最大化后的零宽、零高区域。
fn draw_editor(app: &mut App, frame: &mut Frame<'_>) {
    if app.editor.active().is_some_and(|doc| doc.terminal) {
        terminal::draw_editor_terminal(app, frame);
    } else {
        editor::draw_editor(app, frame);
    }
    for (rect, _) in &mut app.hits.diff {
        *rect = rect.intersect(app.layout.editor);
    }
    for (rect, _) in &mut app.hits.log {
        *rect = rect.intersect(app.layout.editor);
    }
}

/// 绘制一个窗格：标签栏和编辑区，以及分栏预览、合并的两侧等随标签变化的部分。`front` 为假
/// 时是前台以外的窗格：合并的冲突只由前台窗格折叠、展开。
fn draw_pane(app: &mut App, frame: &mut Frame<'_>, front: bool) {
    draw_top_bar(app, frame);
    if front {
        plugin_buttons::draw_toolbar(app, frame);
        app.sync_merge_panes();
    }
    draw_editor(app, frame);
    editor::draw_split(app, frame);
    preview::markdown::draw_diagram_view(app, frame);
    git::merge::draw_side_panes(app, frame);
}

/// 绘制窗格之间的分隔线；悬停或拖动时加深。
fn draw_pane_dividers(app: &App, frame: &mut Frame<'_>) {
    let p = &*app.palette;
    for divider in &app.panes.dividers {
        let active = app.active_pane_divider() == Some(divider.index);
        let color = if active { p.accent } else { p.border };
        frame.rect(divider.line, color);
    }
}

/// 拖动标签时标出松开后放进的窗格或拆出的那一半，底色同拖入文件的放置目标；拖到另一个窗格的
/// 标签栏上时画出插入处的竖线。
fn draw_tab_drop(app: &App, frame: &mut Frame<'_>) {
    use crate::app::workspace::panes::TabDrop;
    if let Some((drop, area)) = app.editor_terminal_panel_drop(&app.tabs_dragged_out()) {
        if matches!(
            drop,
            crate::app::terminal::groups::GroupDrop::Into { at: Some(_), .. }
        ) {
            frame.rect(area, app.palette.accent);
        } else {
            let area = area.inset(6.0, 6.0);
            frame.rect_clipped(area, RADIUS_ISLAND - 4.0, app.palette.drop_target, area);
        }
        return;
    }
    match app.panes.drop {
        Some((TabDrop::Into { at: Some(_), .. }, line)) => {
            frame.rect(line, app.palette.accent);
        }
        Some((_, area)) => {
            let area = area.inset(6.0, 6.0);
            frame.rect_clipped(area, RADIUS_ISLAND - 4.0, app.palette.drop_target, area);
        }
        None => {}
    }
}

/// 绘制一帧界面，并重置、重新收集本帧的命中区域（文件树工具栏、项目名等）。
///
/// 绘制顺序为：先绘制底色（[`base`]）和侧栏、顶栏、编辑区、状态栏，再绘制查找条、跳转条、
/// 快速打开卡片、提示条等浮层；设置浮层打开时覆盖整个窗口并直接返回，其余情况最后绘制悬停提示。
pub fn draw(app: &mut App, frame: &mut Frame<'_>) {
    app.overlays.swatch_hits.borrow_mut().clear();
    // 设置浮层出现、消失的动画期间，下方的窗口和卡片内容不变，用动画开始时保存的快照绘制。
    if settings::draw_cached(app, frame) {
        return;
    }
    if app.is_settings_window() {
        app.hits.clear();
        app.begin_scrollbars();
        settings::draw_standalone(app, frame);
        draw_window_controls(app, frame);
        // Git 下载表单位于设置页上方，下载完成后的插件选择框和确认框仍在最上层。
        let dialog_open = app.overlays.form_dialog.is_some();
        app.track_card(Card::Dialog, dialog_open);
        dialog::draw_ghost(app, frame);
        if dialog_open {
            dialog::draw(app, frame);
        }
        draw_over_settings(app, frame);
        return;
    }
    // 滚动期间只重绘卡片，卡片之上的输入对话框与窗口内菜单仍需每帧绘制。
    if settings::draw_scrolling(app, frame) {
        draw_over_settings(app, frame);
        return;
    }
    // 上一帧没有绘制或内容已改变的语言提示卡片回到顶部，其中的选区清除。
    app.lsp_tips_settle();
    app.hits.clear();
    let bases = base(app);
    frame.base(&bases);
    draw_project_gradient(app, frame, &bases);
    toolbar::draw_toolbar(app, frame);
    let layout = app.layout;
    app.panels.tree.overflow = tree_overflow(app, frame);
    app.panels.global.overflow = workspace::panel::result_overflow(app, frame);
    app.git.commit.overflow = git::commit::commit_overflow(app, frame);
    tooltip::keep_long_names_in_place(app, frame);

    // 鼠标停在名称展开的行上并滚动文件树后，该位置对应的行可能不再展开名称；鼠标位于文件树
    // 范围之外时需要清除悬停状态。
    let (x, y) = app.mouse();
    if app.panels.tree.overflow.is_none()
        && matches!(app.pointer.hover, Hover::TreeRow(_))
        && !layout.tree.contains(x, y)
    {
        app.set_hover(Hover::None);
    }

    app.begin_scrollbars();

    if layout.sidebar.right() > 0.0 {
        draw_sidebar(app, frame);
    }
    rail::draw_rail(app, frame);
    // 本帧没有绘制工具栏（侧栏收起或处于搜索视图）时，收起动画直接结束，不需要额外一帧。
    if app.hits.tree_tools.is_empty() && app.hits.tree_more.is_none() {
        app.motion.tool_fold.settle();
    }

    // 拆分后最后画前台窗格：浮层和各区域记下的位置都是它的。
    app.draw_panes(|app, front| draw_pane(app, frame, front));
    draw_pane_dividers(app, frame);
    // 窗格增减后，变化之前的画面在新布局上淡出。
    app.draw_pane_motion(frame);
    draw_tab_drop(app, frame);
    // 最大化、还原途中面板盖在编辑区上面：编辑区的圆角先修整好，面板再画在上面。
    let covered = app.terminal.primary.grow.is_some() || app.terminal.other.grow.is_some();
    if covered {
        round_editor_corners(app, frame);
    }
    terminal::draw_terminal(app, frame);
    // 最大化的 Git 面板盖在侧栏和编辑区上面：两者的圆角先修整好，面板再画在上面。
    let git_full = app.git.panel.full && app.git_panel_shown();
    if git_full {
        round_editor_corners(app, frame);
        if layout.sidebar.right() > 0.0 {
            round_island(app, frame, layout.sidebar);
        }
    }
    git::panel::draw_git_panel(app, frame);
    maven::draw_maven(app, frame);
    // 侧栏开关和窗口按钮画在终端之上：面板在右边、最大化且侧栏收起时伸到它们下面。
    draw_sidebar_button(app, frame);
    draw_window_controls(app, frame);
    draw_status(app, frame);
    draw_island_corners(app, frame, !covered && !git_full, !git_full);
    draw_file_drop(app, frame);
    draw_tree_overflow_closing(app, frame);
    draw_tree_overflow(app, frame);
    git::commit::draw_commit_overflow_closing(app, frame);
    git::commit::draw_commit_overflow(app, frame);
    workspace::panel::draw_result_overflow_closing(app, frame);
    workspace::panel::draw_result_overflow(app, frame);
    git::changes::draw_change_popup(app, frame);
    git::log::draw_refs_popover(app, frame);
    editor::color_picker::draw_color_picker(app, frame);

    if layout.search.h > 0.0 {
        draw_search(app, frame);
    }
    workspace::search_dialog::draw(app, frame);

    // 位置浮窗显示在名称旁边，有独立的动画（滑出、淡出）。
    let bar_open = app.bars.goto_input.is_some() && !app.bars.prompt_kind.is_vim();
    app.hits.prompt_bar = app.bars.goto_input.is_some().then(|| app.prompt_bar());
    let picker_open = app.overlays.picker.open && app.overlays.picker.places.is_none();
    app.track_card(Card::Bar, bar_open);
    app.track_card(Card::Picker, picker_open);
    // 先绘制正在淡出的卡片：在 ⌘P 面板中按 ⌃G 时，跳转条绘制在淡出的面板之上。
    draw_card_ghost(app, frame, Card::Bar);
    draw_card_ghost(app, frame, Card::Picker);
    if bar_open {
        let rect = app.prompt_bar();
        draw_moving_card(app, frame, Card::Bar, rect, draw_goto);
    }
    let form_picker = app.picker_chooses_form_base();
    if picker_open && !form_picker {
        let rect = app.layout.picker;
        draw_moving_card(app, frame, Card::Picker, rect, draw_picker);
    } else if app.overlays.picker.open && !form_picker {
        draw_picker(app, frame);
    } else if let Some(ghost) = &app.overlays.picker.places_out {
        editor::places::draw_ghost(app, frame, ghost);
    }

    editor::hint::draw_name_hint(app, frame);
    workspace::tab_switch::draw(app, frame);

    draw_notices(app, frame);

    suggest::draw_suggest(app, frame);
    draw_tree_drag(app, frame);
    draw_commit_drag(app, frame);
    draw_tab_drag(app, frame);

    // 新建工作树对话框覆盖整个窗口，打开时同样不绘制悬停提示。
    let dialog_open = app.overlays.form_dialog.is_some();
    app.track_card(Card::Dialog, dialog_open);
    dialog::draw_ghost(app, frame);
    if dialog_open {
        dialog::draw(app, frame);
        if form_picker {
            let rect = app.layout.picker;
            draw_moving_card(app, frame, Card::Picker, rect, draw_picker);
        }
        draw_modal(app, frame);
        return;
    }

    // 设置浮层遮住整个窗口（侧栏、编辑区、状态栏）；绘制后直接返回，不再绘制主界面的悬停提示。
    // 关闭后淡出期间仍继续绘制（`SettingsState::motion`）。
    if app.settings.open {
        settings::draw(app, frame);
        draw_over_settings(app, frame);
        return;
    }
    if app.overlays.plugin_input.is_some() {
        plugin_input::draw(app, frame);
        draw_modal(app, frame);
        return;
    }
    if app.settings.motion.is_some() {
        settings::draw(app, frame);
    }

    // 窗口内的菜单、提示框绘制在所有内容之上；打开期间不显示悬停提示。提示框关闭后仍需要
    // 若干帧完成淡出，因此每帧都调用绘制。
    let modal = app.popup().is_some() || app.overlays.alert.is_some();
    draw_modal(app, frame);
    if modal {
        return;
    }
    // 鼠标在其他窗格上时，提示按那个窗格的标签和按钮写。
    app.in_hovered_pane(|app| tooltip::draw_tooltip(app, frame));
}

/// 提示和冲突卡片留在所属区域内，终端最大化时随区域移到终端内容上。
fn draw_notices(app: &mut App, frame: &mut Frame<'_>) {
    let area = app.overlay_area();
    let merge_start = app.hits.merge.len();
    frame.within(area, |frame| {
        app.hits.conflict_card = draw_conflict(app, frame);
        // 合并冲突的卡片排在磁盘冲突卡片下面。
        let top = match &app.hits.conflict_card {
            Some((card, _)) => card.bottom(),
            None => app.overlay_top(),
        } + 8.0;
        let mut hits = std::mem::take(&mut app.hits.merge);
        app.hits.merge_card = git::merge::draw_merge_card(app, frame, top, &mut hits);
        app.hits.merge = hits;
        app.hits.notices = draw_notice_stack(app, frame);
    });
    // 被裁掉的按钮和卡片不再遮挡侧栏或相邻窗格；冲突标记行已有的按钮保持各自范围。
    for (rect, _) in &mut app.hits.merge[merge_start..] {
        *rect = rect.intersect(area);
    }
    if let Some((card, buttons)) = &mut app.hits.conflict_card {
        *card = card.intersect(area);
        for (rect, _) in buttons {
            *rect = rect.intersect(area);
        }
    }
    app.hits.merge_card = app.hits.merge_card.map(|r| r.intersect(area));
    for hit in &mut app.hits.notices {
        hit.card = hit.card.intersect(area);
        hit.button = hit.button.map(|r| r.intersect(area));
        hit.close = hit.close.map(|r| r.intersect(area));
    }
}

/// 绘制设置浮层之上的输入对话框、窗口内菜单和提示框。
fn draw_over_settings(app: &mut App, frame: &mut Frame<'_>) {
    if app.overlays.plugin_input.is_some() {
        plugin_input::draw(app, frame);
    }
    draw_modal(app, frame);
}

/// 绘制已打开的窗口内菜单和提示框；提示框覆盖在菜单之上。
fn draw_modal(app: &mut App, frame: &mut Frame<'_>) {
    popup_menu::draw(app, frame);
    alert::draw(app, frame);
}

/// 把侧栏、编辑区（以及终端面板）的四角改为圆角。
///
/// 卡片内容按直角矩形绘制，最后用窗口底色覆盖四角圆弧外侧的部分；之后绘制的浮层不受影响。
/// `editor`、`sidebar` 为假时不修整编辑区、侧栏：最大化的面板正盖在它上面，它的圆角已在面板
/// 之前修整过。
fn draw_island_corners(app: &App, frame: &mut Frame<'_>, editor: bool, sidebar: bool) {
    let l = &app.layout;

    if sidebar && l.sidebar.right() > 0.0 {
        round_island(app, frame, l.sidebar);
    }
    if editor {
        round_editor_corners(app, frame);
    }
    for card in [l.terminal, l.other_terminal] {
        if card.h > 0.0 && card.w > 0.0 {
            round_island(app, frame, card);
        }
    }
    if l.git_panel.h > 0.0 {
        round_island(app, frame, l.git_panel);
    }
}

/// 修整编辑区卡片（顶栏那一行连同下面的编辑区）的四角，见 [`draw_island_corners`]。
fn round_editor_corners(app: &App, frame: &mut Frame<'_>) {
    round_island(app, frame, app.editor_card());
}

/// 修整卡片 `rect` 的四角，各角的半径见 [`App::island_corners`]。
fn round_island(app: &App, frame: &mut Frame<'_>, rect: Rect) {
    let radii = app.island_corners(rect);
    let corners = [
        (radii[0], RectCorner::TopLeft, rect.x, rect.y),
        (radii[1], RectCorner::TopRight, rect.right(), rect.y),
        (radii[2], RectCorner::BottomRight, rect.right(), rect.bottom()),
        (radii[3], RectCorner::BottomLeft, rect.x, rect.bottom()),
    ];
    for (radius, corner, x, y) in corners {
        if radius <= 0.0 {
            continue;
        }
        let mut one = Corners::default();
        match corner {
            RectCorner::TopLeft => one.top_left = radius,
            RectCorner::TopRight => one.top_right = radius,
            RectCorner::BottomRight => one.bottom_right = radius,
            RectCorner::BottomLeft => one.bottom_left = radius,
        }
        frame.round_surface_corners(rect, one, frame_bg_at(app, x, y));
    }
}

/// 卡片四角，用于逐个补上圆角外侧的实际底色。
enum RectCorner {
    TopLeft,
    TopRight,
    BottomRight,
    BottomLeft,
}

/// 拖动文件经过窗口时，为松手后接收该文件的终端面板或编辑区（含标签栏）绘制放置目标底色。
///
/// 底色与文件树中放置目标的颜色相同；拖到文件树上时由文件树标出目标目录。
fn draw_file_drop(app: &App, frame: &mut Frame<'_>) {
    let area = match app.file_hover() {
        Some(DropZone::Terminal(group)) => app.terminal_dock_card(app.terminal.group_dock(*group)),
        Some(DropZone::Open(Some(drop))) => {
            let Some(area) = app.drop_area(drop.pane, drop.edge) else {
                return;
            };
            area
        }
        Some(DropZone::Open(None)) => app.editor_card(),
        Some(DropZone::Tree(_)) | None => return,
    };
    let area = area.inset(6.0, 6.0);
    frame.rect_clipped(area, RADIUS_ISLAND - 4.0, app.palette.drop_target, area);
}

/// 绘制拖动文件树条目时跟随鼠标的小卡片，位于鼠标右下方，内容为被拖动条目的图标和名称。
///
/// 拖动多项时名称显示为「N 项」，图标取按下的那一项的图标。名称最多占 240 逻辑像素，超出时
/// 从中间截短；该上限取自调参：常见的文件名在 240 逻辑像素内可以完整显示，更长的名称已难以
/// 辨认。卡片宽度按图标与内边距（逻辑像素）算出。
fn draw_tree_drag(app: &App, frame: &mut Frame<'_>) {
    let Some(drag) = app.tree_dragging() else {
        return;
    };
    let name = match drag.paths.len() {
        1 => ellipsize(frame, &drag.name, app.fonts.ui, 240.0),
        n => Cow::Owned(t!("workspace-tree-drag-items", count = n)),
    };
    let (card, icon_x, cy) = draw_drag_card(app, frame, name);
    let p = &*app.palette;
    if drag.kind == EntryKind::Dir {
        icons::folder(frame, (icon_x, (cy - 6.0).round()), false, p.folder, card);
    } else {
        draw_file_icon(frame, p, (icon_x + 1.5, cy), &drag.name, card);
    }
}

/// 绘制变更列表中正在拖动的文件跟随鼠标的小卡片，复用 [`draw_move_card`] 与文件树拖动一致。
fn draw_commit_drag(app: &App, frame: &mut Frame<'_>) {
    let Some(drag) = app.commit_dragging() else {
        return;
    };
    let name = match drag.paths.len() {
        1 => ellipsize(frame, &drag.name, app.fonts.ui, 240.0),
        n => Cow::Owned(t!("workspace-tree-drag-items", count = n)),
    };
    let (card, icon_x, cy) = draw_move_card(app, frame, &name);
    draw_file_icon(frame, &app.palette, (icon_x + 1.5, cy), &drag.name, card);
}

/// 绘制拖出标签栏的标签跟随鼠标的小卡片，样式同拖动文件树条目时的卡片。
fn draw_tab_drag(app: &App, frame: &mut Frame<'_>) {
    let docs = app.tabs_dragged_out();
    let Some(doc) = docs.first().and_then(|id| app.editor.document(*id)) else {
        return;
    };
    let file = doc.name();
    let name = match docs.len() {
        1 => ellipsize(frame, &file, app.fonts.ui, 240.0),
        n => Cow::Owned(t!("workspace-tree-drag-items", count = n)),
    };
    let (card, icon_x, cy) = if doc.terminal {
        draw_move_card(app, frame, &name)
    } else {
        draw_drag_card(app, frame, name)
    };
    if doc.run_pane {
        icons::forge::play_outline(frame, (icon_x + 6.0, cy), 13.0, forge_tertiary(&app.palette), card);
    } else if doc.terminal {
        icons::terminal(frame, (icon_x + 6.0, cy), app.palette.text_muted, card);
    } else {
        draw_file_icon(frame, &app.palette, (icon_x + 1.5, cy), &file, card);
    }
}

/// 在鼠标右下方画拖动时的卡片和名称 `name`（按住 `⌥` 时注明复制），返回卡片、图标的横坐标和
/// 中线。
fn draw_drag_card(app: &App, frame: &mut Frame<'_>, name: Cow<'_, str>) -> (Rect, f32, f32) {
    // 按住 ⌥ 松开时执行复制。
    let name = if app.pointer.modifiers.alt_key() {
        Cow::Owned(t!("workspace-tree-drag-copy", name = name.as_ref()))
    } else {
        name
    };
    draw_move_card(app, frame, &name)
}

/// 在鼠标右下方画拖动时的卡片和名称 `name`，不注明复制；返回值同 [`draw_drag_card`]。
fn draw_move_card(app: &App, frame: &mut Frame<'_>, name: &str) -> (Rect, f32, f32) {
    let p = &*app.palette;
    let window = app.layout.window;
    let (x, y) = app.mouse();
    let w = frame.measure(Font::ui(app.fonts.ui), name) + 40.0;
    let card = Rect::new(
        (x + 14.0).min(window.right() - w - 4.0),
        (y + 10.0).min(window.bottom() - TREE_ROW - 4.0),
        w,
        TREE_ROW,
    );
    draw_card(frame, p, card, RADIUS_ROW, p.popup_bg);
    let cy = icon_center_y(app, card, app.fonts.ui);
    let icon_x = card.x + 12.0;
    ui_text(frame, app, icon_x + 18.0, card, name, p.text, card);
    (card, icon_x, cy)
}

/// 返回文本在 `rect` 内垂直居中时的基线 y 坐标（逻辑像素，取整）。
fn baseline_in(rect: Rect, ascent: f32, descent: f32) -> f32 {
    (rect.y + (rect.h - (ascent + descent)) / 2.0 + ascent).round()
}

/// 返回字号为 `size` 的界面文本的视觉中心在基线上方的高度（逻辑像素）。
///
/// 视觉中心取小写字母中心与大写字母中心的中点，即（x 高度 + 大写高度）÷ 4。按字体的升降部
/// 高度居中时，界面字体的下沿比上沿短，小写字母比行的中心低约 1 像素，与按几何中心放置的
/// 关闭按钮、行底色不对齐；按视觉中心居中后，文字、图标和按钮的垂直位置一致。
fn optical_center(app: &App, size: f32) -> f32 {
    let k = size / app.fonts.ui;
    (app.metrics.ui.x_height + app.metrics.ui.cap_height) * k / 4.0
}

/// 返回字号为 `size` 的界面文本在 `row` 内垂直居中时的基线 y 坐标（逻辑像素，取整）。
fn ui_baseline(app: &App, row: Rect, size: f32) -> f32 {
    (row.y + row.h / 2.0 + optical_center(app, size)).round()
}

/// 返回与 `row` 内字号为 `size` 的界面文本对齐的图标中心 y 坐标（逻辑像素）：文本的视觉中心，
/// 与行的垂直中心只差基线取整的不到半个像素。
///
/// 结果取整到 0.5 逻辑像素：缩放倍数为 2 时，结果落在整数物理像素上，线条边缘清晰。
fn icon_center_y(app: &App, row: Rect, size: f32) -> f32 {
    let center = ui_baseline(app, row, size) - optical_center(app, size);
    (center * 2.0).round() / 2.0
}

/// 返回与 `row` 内界面文本 `text` 对齐的图标中心 y 坐标（逻辑像素）：含全角字符时对齐汉字的
/// 视觉中心，即大写字母高度的一半；否则与 [`icon_center_y`] 相同。
fn text_icon_center_y(app: &App, row: Rect, size: f32, text: &str) -> f32 {
    let wide = |c: char| winc_core::text::char_cells(c, 0, 1) > 1;
    if !text.chars().any(wide) {
        return icon_center_y(app, row, size);
    }
    let k = size / app.fonts.ui;
    let center = ui_baseline(app, row, size) - app.metrics.ui.cap_height * k / 2.0;
    (center * 2.0).round() / 2.0
}

/// 在 `row` 内垂直居中绘制一段字号为 `size` 的界面文本，返回文本末尾的 x 坐标。
///
/// `(x, row)` 为文本起点的 x 和所在的行；超出 `clip` 的部分不绘制。
fn label(
    frame: &mut Frame<'_>,
    app: &App,
    size: f32,
    (x, row): (f32, Rect),
    text: &str,
    color: Color,
    clip: Rect,
) -> f32 {
    let baseline = ui_baseline(app, row, size);
    frame.text(Font::ui(size), (x, baseline), text, color, clip)
}

/// 在 `row` 内垂直居中绘制一段字号为 `size` 的编辑区字体（等宽）文本，返回文本末尾的 x 坐标。
///
/// 用于界面里的代码和标识符：提交号、语言服务器的补全候选。
fn mono_label(
    frame: &mut Frame<'_>,
    app: &App,
    size: f32,
    (x, row): (f32, Rect),
    text: &str,
    color: Color,
    clip: Rect,
) -> f32 {
    let scale = size / app.fonts.code;
    let (ascent, descent) = (
        app.metrics.mono.ascent * scale,
        app.metrics.mono.descent * scale,
    );
    let baseline = baseline_in(row, ascent, descent);
    frame.text(Font::mono(size), (x, baseline), text, color, clip)
}

/// 与 [`label`] 相同，但把 `marked` 中的字符（字符下标，升序）用强调色绘制。
///
/// 用于在快速打开和命令面板中标出查询命中的字符。文本按是否命中分成若干段依次绘制；界面
/// 字体不做字距调整，段与段之间没有可见间隙。
#[allow(clippy::too_many_arguments)]
fn marked_label(
    frame: &mut Frame<'_>,
    app: &App,
    size: f32,
    (x, row): (f32, Rect),
    text: &str,
    marked: &[usize],
    color: Color,
    clip: Rect,
) -> f32 {
    let inks = (color, app.palette.accent);
    tinted_label(frame, app, size, (x, row), text, marked, inks, clip)
}

/// 同 [`marked_label`]，匹配与其余文字的颜色（`inks` 的第二、第一项）都由调用方给出，用于正在
/// 淡入淡出的文字。
#[allow(clippy::too_many_arguments)]
fn tinted_label(
    frame: &mut Frame<'_>,
    app: &App,
    size: f32,
    (x, row): (f32, Rect),
    text: &str,
    marked: &[usize],
    (color, accent): (Color, Color),
    clip: Rect,
) -> f32 {
    let (mut x, mut start, mut on) = (x, 0, false);
    for (i, (at, _)) in text.char_indices().enumerate() {
        let hit = marked.binary_search(&i).is_ok();
        if hit != on {
            if at > start {
                let c = if on { accent } else { color };
                x = label(frame, app, size, (x, row), &text[start..at], c, clip);
            }
            (start, on) = (at, hit);
        }
    }
    let c = if on { accent } else { color };
    label(frame, app, size, (x, row), &text[start..], c, clip)
}

/// 绘制输入框的外框：平时没有边框，只在底色 `base` 上铺一层略深的中性色。
///
/// 有焦点时改为编辑区底色并加一圈强调色外环，出错时外环为错误色。侧栏的搜索框、提交信息框和日志标签
/// 的筛选框共用该函数。外环宽度为整数个物理像素（缩放倍数四舍五入，至少为 1）：输入框四边先对齐到
/// 物理像素，再向外扩出外环，缩放倍数不是整数时四边的宽度才一致。
fn field_box(
    app: &App,
    frame: &mut Frame<'_>,
    rect: Rect,
    base: Color,
    focused: bool,
    error: bool,
) {
    let p = &*app.palette;
    let ring = if error {
        Some(p.error)
    } else if focused {
        Some(p.accent)
    } else {
        None
    };
    match ring {
        Some(color) => {
            let scale = frame.scale();
            let snap = |v: f32| (v * scale).round() / scale;
            let (x, y) = (snap(rect.x), snap(rect.y));
            let inner = Rect::new(x, y, snap(rect.right()) - x, snap(rect.bottom()) - y);
            let ring = scale.round().max(1.0) / scale;
            frame.rounded(inner.inset(-ring, -ring), RADIUS_ROW + ring, color);
            frame.rounded(inner, RADIUS_ROW, p.editor_bg);
        }
        None => frame.rounded(rect, RADIUS_ROW, workspace::panel::over(base, p.hover)),
    }
}

/// 在 `rect` 中绘制带放大镜的输入框 `field`（外框见 [`field_box`]，`base` 是它所在处的底色），
/// 焦点为 `focus` 时记下输入法的光标位置。日志标签的筛选框和文件树的过滤框共用。
fn draw_search_field(
    app: &mut App,
    frame: &mut Frame<'_>,
    rect: Rect,
    base: Color,
    field: &mut TextField,
    focus: crate::app::Focus,
    placeholder: &str,
) {
    let p = &*app.palette;
    let focused = app.focus == focus;
    field_box(app, frame, rect, base, focused, false);
    icons::magnifier(
        frame,
        (rect.x + 14.0, rect.y + rect.h / 2.0),
        p.text_dim,
        rect,
    );
    let area = Rect::new(rect.x + 26.0, rect.y, (rect.w - 32.0).max(0.0), rect.h);
    let caret = draw_bar_field(app, frame, area, field, placeholder, focused);
    if focused {
        app.ime.cursor = caret;
    }
}

/// 侧栏中空列表说明的居中范围（逻辑像素）：顶栏以下的整个侧栏。
fn sidebar_span(app: &App) -> Rect {
    let s = app.layout.sidebar;
    let top = app.layout.sidebar_header.y;
    Rect::new(s.x, top, s.w, (s.bottom() - top).max(0.0))
}

/// 空状态说明和下面按钮之间的距离（逻辑像素）：比说明的两行之间宽，看得出按钮不是说明的一部分。
const EMPTY_ACTION_GAP: f32 = 14.0;
/// 空状态按钮文字两侧的留白（逻辑像素），和三栏合并底部操作栏的按钮一样。
const EMPTY_ACTION_PAD: f32 = 12.0;

/// 返回空状态说明下方一个按钮的位置：在 `top` 之下隔 [`EMPTY_ACTION_GAP`]，在 `area` 中水平
/// 居中，宽度按文字加两侧留白且不超过 `area`；超出 `area` 的底部时返回 `None`。
fn empty_action_rect(
    app: &App,
    frame: &mut Frame<'_>,
    area: Rect,
    top: f32,
    label: &str,
) -> Option<Rect> {
    let w = (frame.measure(Font::ui(app.fonts.ui), label) + 2.0 * EMPTY_ACTION_PAD).min(area.w);
    let x = (area.x + (area.w - w) / 2.0).round();
    let rect = Rect::new(x, top + EMPTY_ACTION_GAP, w, SETTINGS_CONTROL_H);
    (w > 0.0 && rect.bottom() <= area.bottom()).then_some(rect)
}

/// 绘制列表为空时（没有结果、没有更改、尚无提交）的说明文字。
///
/// 标题一行使用正文字号和次要色，下方可附一行淡色小字作补充，放不下时按宽度折行。整块在 `span`（纵
/// 向范围）内上下居中，中线位于 `span` 高度的 45% 处，列表很矮时顶部至少留 16 逻辑像素。
///
/// 居中参照 `span` 而非各自的列表：各视图的列表起始高度不同，按列表居中会使切换视图时说明文字上下跳
/// 动。返回最后一行的下沿，供调用方在说明下方继续排列按钮。
fn draw_empty_state(
    app: &App,
    frame: &mut Frame<'_>,
    (area, span): (Rect, Rect),
    title: &str,
    detail: Option<&str>,
) -> f32 {
    // 每行高 22 逻辑像素：正文一行 20，两行之间留 2。
    const ROW: f32 = 22.0;
    let p = &*app.palette;
    let room = (area.w - 32.0).max(40.0);
    let mut lines = vec![(title, app.fonts.ui, p.text_muted)];
    if let Some(detail) = detail {
        let size = app.fonts.ui_small;
        // 逐字累加宽度（界面字体不做字距调整），超出可用宽度时换行；每行至少一个字。
        let (mut start, mut width) = (0, 0.0);
        for (i, c) in detail.char_indices() {
            let w = frame.measure(Font::ui(size), c.encode_utf8(&mut [0; 4]));
            if width + w > room && i > start {
                lines.push((&detail[start..i], size, p.text_dim));
                (start, width) = (i, 0.0);
            }
            width += w;
        }
        lines.push((&detail[start..], size, p.text_dim));
    }
    let block = lines.len() as f32 * ROW;
    let top = (span.y + span.h * 0.45 - block / 2.0).max(area.y + 16.0);
    for (i, (text, size, color)) in lines.iter().enumerate() {
        let row = Rect::new(area.x, top + i as f32 * ROW, area.w, ROW);
        let w = frame.measure(Font::ui(*size), text);
        let x = area.x + ((area.w - w) / 2.0).max(16.0);
        label(frame, app, *size, (x, row), text, *color, area);
    }
    top + block
}

/// 在 `rect` 内垂直居中绘制一段字号为 `size`、由纯大写字母或数字组成的界面文本，返回文本末尾的
/// x 坐标。
///
/// 仅对纯 ASCII 大写字母/数字（项目首字母 `WI`、纯数字计数徽标等）按大写字母高度居中；含小写
/// 字母、快捷键符号（`⌘`、`⇧`、`↑`）、标点或中日韩文字时统一走 [`ui_baseline`]，按视觉中心居中，
/// 避免带下伸部的符号或文字在键帽/徽标内偏下。
fn caps_label(
    frame: &mut Frame<'_>,
    app: &App,
    size: f32,
    (x, rect): (f32, Rect),
    text: &str,
    color: Color,
    clip: Rect,
) -> f32 {
    let pure_caps = !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit());
    let baseline = if pure_caps {
        let cap = app.metrics.ui.cap_height * size / app.fonts.ui;
        (rect.y + rect.h / 2.0 + cap / 2.0).round()
    } else {
        ui_baseline(app, rect, size)
    };
    frame.text(Font::ui(size), (x, baseline), text, color, clip)
}

/// 在 `row` 内按正文字号垂直居中绘制一段界面文本，返回文本末尾的 x 坐标。
fn ui_text(
    frame: &mut Frame<'_>,
    app: &App,
    x: f32,
    row: Rect,
    text: &str,
    color: Color,
    clip: Rect,
) -> f32 {
    label(frame, app, app.fonts.ui, (x, row), text, color, clip)
}

/// 与 [`ui_text`] 相同，文字倾斜；用于预览标签的名称。
fn ui_text_italic(
    frame: &mut Frame<'_>,
    app: &App,
    x: f32,
    row: Rect,
    text: &str,
    color: Color,
    clip: Rect,
) -> f32 {
    let size = app.fonts.ui;
    let baseline = ui_baseline(app, row, size);
    frame.text(Font::ui(size).italic(), (x, baseline), text, color, clip)
}

/// 在 `row` 内按小字号垂直居中绘制一段界面文本，返回文本末尾的 x 坐标。
fn ui_text_small(
    frame: &mut Frame<'_>,
    app: &App,
    x: f32,
    row: Rect,
    text: &str,
    color: Color,
    clip: Rect,
) -> f32 {
    label(frame, app, app.fonts.ui_small, (x, row), text, color, clip)
}

/// 返回列表行（文件树、搜索结果）的底色；不需要底色时返回 `None`。
///
/// 选中的行在有焦点时用强调的选中色，没有焦点时用不透明度减半的选中色，以便与悬停时的浅灰
/// 区分。未选中但悬停的行用浅色，其余行没有底色。
fn row_color(p: &Palette, selected: bool, focused: bool, hovered: bool) -> Option<Color> {
    match (selected, hovered) {
        (true, _) if focused => Some(p.selected),
        (true, _) => Some(p.selected_unfocused),
        (false, true) => Some(p.hover),
        (false, false) => None,
    }
}

/// 绘制文件图标，垂直中心在 `cy`，返回图标右边缘的 x 坐标。
fn draw_file_icon(
    frame: &mut Frame<'_>,
    p: &Palette,
    (x, cy): (f32, f32),
    file_name: &str,
    clip: Rect,
) -> f32 {
    let (glyph, color) = p.file_icon(file_name);
    // 不取整：文件图标均由线条构成，`cy` 本身落在半像素上（[`icon_center_y`]）；取整上沿会使图标
    // 比同一行的侧栏开关、修改圆点、加号低约半个像素。
    icons::file(frame, (x, cy - 7.5), glyph, color, clip);
    x + icons::FILE_WIDTH
}

fn center(rect: Rect) -> (f32, f32) {
    (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0)
}

/// 对话框、提示框底部按钮的种类。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ButtonRole {
    /// 主按钮：强调色实底、白色文字，按回车等同于点击该按钮。
    Primary,
    /// 默认的危险主按钮（如「移到废纸篓」「删除分支」）：实心错误色配亮字。
    PrimaryDestructive,
    /// 其他按钮：浅灰底。
    Normal,
    /// 非默认的危险操作（如「不保存」）：浅灰底，文字用错误色。
    Destructive,
}

/// 按文字定宽的对话框、提示框按钮的宽度（逻辑像素）：文字（字号 `size`）加两边的留白，不窄于
/// [`DIALOG_BUTTON_W`]。
fn fitted_button_w(frame: &mut Frame<'_>, size: f32, text: &str) -> f32 {
    (frame.measure(Font::ui(size), text) + 2.0 * DIALOG_BUTTON_PAD).max(DIALOG_BUTTON_W)
}

/// 绘制对话框、提示框底部的一个按钮，文字居中。
///
/// `enabled` 为假时按钮不响应悬停。主按钮不可用时改为灰底淡字，而不用减淡的强调色填充：
/// 减淡后的强调色与可用状态不易区分。
fn draw_action_button(
    app: &App,
    frame: &mut Frame<'_>,
    rect: Rect,
    text: &str,
    role: ButtonRole,
    enabled: bool,
    hovered: bool,
) {
    let p = &*app.palette;
    let hovered = enabled && hovered;
    let (fill, color) = match (role, enabled, hovered) {
        (_, false, _) => (p.hover, p.text_dim),
        (ButtonRole::Primary, true, false) => (p.accent_fill, p.text_on_accent),
        (ButtonRole::Primary, true, true) => (p.accent_fill.alpha(0.85), p.text_on_accent),
        (ButtonRole::PrimaryDestructive, true, false) => (p.error, p.text_on_accent),
        (ButtonRole::PrimaryDestructive, true, true) => (p.error.alpha(0.85), p.text_on_accent),
        (ButtonRole::Normal, true, false) => (p.hover, p.text),
        (ButtonRole::Normal, true, true) => (p.selected_inactive, p.text),
        (ButtonRole::Destructive, true, false) => (p.hover, p.error),
        (ButtonRole::Destructive, true, true) => (p.selected_inactive, p.error),
    };
    frame.rounded(rect, RADIUS_ROW, fill);
    let w = frame.measure(Font::ui(app.fonts.ui), text);
    let at = (center(rect).0 - w / 2.0).round();
    ui_text(frame, app, at, rect, text, color, rect);
}

/// 绘制显示进度的主按钮，文字居中：灰底上从左向右铺强调色，宽度占按钮的 `fraction`（0 到 1）。
///
/// 强调色上的文字用白色，其余部分用正文色，文字跨过进度的边界时两侧各自清晰。进行中的按钮不可按，
/// 不响应悬停。
fn draw_progress_button(app: &App, frame: &mut Frame<'_>, rect: Rect, text: &str, fraction: f32) {
    let p = &*app.palette;
    frame.rounded(rect, RADIUS_ROW, p.hover);
    let split = (rect.x + rect.w * fraction.clamp(0.0, 1.0)).round();
    let filled = Rect::new(rect.x, rect.y, split - rect.x, rect.h);
    let rest = Rect::new(split, rect.y, rect.right() - split, rect.h);
    frame.rect_clipped(rect, RADIUS_ROW, p.accent_fill, filled);
    let w = frame.measure(Font::ui(app.fonts.ui), text);
    let at = (center(rect).0 - w / 2.0).round();
    ui_text(frame, app, at, rect, text, p.text_on_accent, filled);
    ui_text(frame, app, at, rect, text, p.text, rest);
}

/// 在 `row` 中绘制一行勾选项，返回名称右端的 x 坐标。
///
/// 勾选框的左边与 `row` 的左边对齐，名称跟在勾选框之后。
fn draw_check_option(app: &App, frame: &mut Frame<'_>, row: Rect, text: &str, on: bool) -> f32 {
    let p = &*app.palette;
    let at = (row.x + 6.0, row.y + row.h / 2.0);
    let state = on.then_some(true);
    icons::checkbox(
        frame,
        at,
        state,
        p.accent,
        p.text_dim,
        p.text_on_accent,
        row,
    );
    ui_text(frame, app, row.x + 20.0, row, text, p.text, row)
}

/// 绘制按钮底色：按下（`on`）时用中性的选中色，悬停时再叠加一层浅色；超出 `clip` 的部分不绘制。
fn draw_button(
    frame: &mut Frame<'_>,
    p: &Palette,
    rect: Rect,
    clip: Rect,
    hovered: bool,
    on: bool,
) {
    if on {
        frame.rect_clipped(rect, RADIUS_ROW, p.selected_inactive, clip);
    }
    if hovered {
        frame.rect_clipped(rect, RADIUS_ROW, p.hover, clip);
    }
}

/// 绘制选项开关（`Aa`、`ab`、`.*`）的底色：打开时用淡强调色，悬停时再叠加一层浅色。
fn draw_toggle(
    frame: &mut Frame<'_>,
    p: &Palette,
    rect: Rect,
    clip: Rect,
    hovered: bool,
    on: bool,
) {
    if on {
        frame.rect_clipped(rect, RADIUS_ROW, p.selected, clip);
    }
    draw_button(frame, p, rect, clip, hovered, false);
}

/// 绘制查找选项的三个开关：区分大小写 `Aa`、全字匹配 `ab`、正则 `.*`。
///
/// 查找条和搜索面板共用这一控件。`toggles` 的每一项依次为：位置、是否开启、鼠标是否悬停。
fn draw_search_options(
    app: &App,
    frame: &mut Frame<'_>,
    toggles: [(Rect, bool, bool); 3],
    clip: Rect,
) {
    let p = &*app.palette;

    for (i, (rect, on, hovered)) in toggles.into_iter().enumerate() {
        draw_toggle(frame, p, rect, clip, hovered, on);
        let color = if on { p.accent } else { p.text_muted };
        let (cx, cy) = center(rect);

        match i {
            0 => {
                let w = frame.measure(Font::ui(app.fonts.ui_small), "Aa");
                ui_text_small(frame, app, cx - w / 2.0, rect, "Aa", color, clip);
            }
            1 => {
                let w = frame.measure(Font::ui(app.fonts.ui_small), "ab");
                let raised = Rect::new(rect.x, rect.y - 2.0, rect.w, rect.h);
                ui_text_small(frame, app, cx - w / 2.0, raised, "ab", color, clip);
                icons::word_bracket(frame, (cx, cy + 6.0), 13.0, color, clip);
            }
            _ => icons::regex(frame, (cx, cy), color, clip),
        }
    }
}

/// 绘制浮动卡片：柔和阴影、细边框和圆角底色。
///
/// `background` 必须不透明：卡片覆盖的区域不绘制阴影和边框，二者只显示在卡片外侧。
///
/// # Panics
///
/// 调试构建中 `background` 的不透明度小于 1 时触发断言。
fn draw_card(frame: &mut Frame<'_>, p: &Palette, rect: Rect, radius: f32, background: Color) {
    debug_assert!(background.a >= 1.0, "卡片的底色要不透明");
    draw_card_frame(frame, p, rect, radius);
    frame.rounded(rect, radius, background);
}

/// 绘制卡片外侧的阴影与细边框（`rect` 内部不绘制）；细边框画在一圈卡片底色上，不透出下方的
/// 内容。
fn draw_card_frame(frame: &mut Frame<'_>, p: &Palette, rect: Rect, radius: f32) {
    let covered = frame.covered(rect, radius);
    frame.shadow(rect, radius, 16.0, 4.0, p.shadow, Some(covered));
    let edge = rect.inset(-1.0, -1.0);
    frame.rect_except(edge, radius + 1.0, p.popup_bg, covered);
    frame.rect_except(edge, radius + 1.0, p.popup_border, covered);
}

/// 绘制浮在预览内容上的工具栏或卡片 `rect`（含细边框）：阴影、细边框和底色，裁剪到 `clip`；
/// 细边框画在卡片底色上，不透出下方的内容。
fn draw_floating_bar(frame: &mut Frame<'_>, p: &Palette, rect: Rect, clip: Rect) {
    frame.within(clip, |frame| {
        let covered = frame.covered(rect, RADIUS_POPUP);
        frame.shadow(rect, RADIUS_POPUP, 12.0, 4.0, p.shadow, Some(covered));
        frame.rect_clipped(rect, RADIUS_POPUP, p.popup_bg, clip);
        frame.rect_clipped(rect, RADIUS_POPUP, p.popup_border, clip);
        let inner = rect.inset(1.0, 1.0);
        frame.rect_clipped(inner, RADIUS_POPUP - 1.0, p.popup_bg, clip);
    });
}

/// 卡片阴影超出卡片矩形的范围（逻辑像素）。
///
/// 由阴影参数决定：模糊半径 16、向下偏移 4、细边框 1 像素，合计 24。
const CARD_SHADOW: f32 = 24.0;

/// 把存下的卡片快照 `shot`（原位于 `rect`）作为一个图层叠加绘制。
///
/// 整张快照按 `fade` 调整不透明度、以中心缩放 `scale`，阴影和细边绘制在缩放后的位置上，与
/// 快照一同淡入淡出。设置浮层、`⌘P` 面板、输入条的出现和消失都用这种方式：逐个图形分别
/// 叠加不透明度时，半透明卡片会透出下层内容和自身边框，边缘模糊。
fn blend_card(
    frame: &mut Frame<'_>,
    p: &Palette,
    (rect, shot): (Rect, &cpui_render::Capture),
    radius: f32,
    (fade, scale): (f32, f32),
) {
    let shown = Rect::new(
        rect.x + rect.w * (1.0 - scale) / 2.0,
        rect.y + rect.h * (1.0 - scale) / 2.0,
        rect.w * scale,
        rect.h * scale,
    );
    frame.with_opacity(fade, |frame| {
        draw_card_frame(frame, p, shown, radius * scale)
    });
    frame.blend(shot, radius, fade, scale);
}

/// 绘制一张带出现、消失动画的浮层卡片（`⌘P` 面板、输入条）。
///
/// `draw` 绘制卡片内容，卡片位于 `rect`。淡入期间先绘制并保存卡片快照，再恢复卡片下方
/// （含阴影范围）的画面，之后整张淡入并放大；其余时间每帧也保存一份快照，关闭后由
/// [`draw_card_ghost`] 用最后一份快照淡出。开着换页（[`App::turn_card`]）时，换页之前的快照
/// 先在原处淡出，新的一页叠在其上淡入。
fn draw_moving_card(
    app: &mut App,
    frame: &mut Frame<'_>,
    card: Card,
    rect: Rect,
    draw: impl FnOnce(&mut App, &mut Frame<'_>),
) {
    // 两份快照复用上一帧的缓冲区：面板打开期间每帧都要保存快照，若每帧新分配数 MB，
    // macOS 的分配器会保留已释放的大块内存，物理内存占用增加数十 MB。
    let mut shot = app
        .card_fx(card)
        .shot
        .take()
        .map(|(_, s)| s)
        .unwrap_or_default();
    let Some((true, clock)) = app.card_fx(card).motion else {
        draw(app, frame);
        frame.capture_into(rect, &mut shot);
        app.card_fx(card).shot = Some((rect, shot));
        return;
    };
    // 换页时旧的一页在新的一页之下淡出。
    let palette = std::sync::Arc::clone(&app.palette);
    let p = &*palette;
    let scale = frame.scale();
    if let Some((clock, at, old)) = &app.card_fx(card).turning
        && !clock.done()
        && old.covers(*at, scale)
    {
        let curve = dialog_curve(false, *clock);
        blend_card(frame, p, (*at, old), card.radius(), curve);
    }
    let mut base = app.card_fx(card).base.take().unwrap_or_default();
    frame.capture_into(rect.inset(-CARD_SHADOW, -CARD_SHADOW), &mut base);
    draw(app, frame);
    frame.capture_into(rect, &mut shot);
    frame.restore(&base, Color::hex(0).alpha(0.0));
    let curve = dialog_curve(true, clock);
    blend_card(frame, &app.palette, (rect, &shot), card.radius(), curve);
    let fx = app.card_fx(card);
    fx.shot = Some((rect, shot));
    fx.base = Some(base);
}

/// 在关闭后的淡出期间绘制卡片，使用最后一帧保存的快照。
///
/// 窗口尺寸或缩放倍数变化后快照与当前画面不再对应，此时不绘制。
fn draw_card_ghost(app: &mut App, frame: &mut Frame<'_>, card: Card) {
    let palette = std::sync::Arc::clone(&app.palette);
    let p = &*palette;
    let scale = frame.scale();
    if let Some((clock, rect, shot)) = app.card_fx(card).closing()
        && shot.covers(rect, scale)
    {
        let curve = dialog_curve(false, clock);
        blend_card(frame, p, (rect, shot), card.radius(), curve);
    }
}

/// 绘制区域 `area` 的竖直滚动条，返回本帧滑块的显示状态。
///
/// 滚动条平时隐藏，按 [`App::scrollbar_look`] 淡入、淡出和变色，`owner` 的含义见该方法。
/// 内容高度不超过 `track` 时没有滑块，不绘制。
fn draw_scrollbar(
    app: &mut App,
    frame: &mut Frame<'_>,
    area: ScrollArea,
    owner: u64,
    track: Rect,
    scroll: f32,
    content: f32,
) -> ThumbLook {
    let thumb = scrollbar_thumb(track, scroll, content);
    let look = app.scrollbar_look(area, owner, scroll, thumb.map(|_| track));

    if let Some(thumb) = thumb {
        draw_thumb(frame, &app.palette, thumb, look);
    }
    look
}

/// 绘制滚动条的滑块：宽 6 逻辑像素（`SCROLLBAR_THUMB`）的细条，颜色和不透明度按 `look`。
///
/// 鼠标位于滑块的可点击区域内或滑块正在被拖动时颜色加深；宽度不随颜色变化，鼠标进出时
/// 滑块宽度保持一致。
fn draw_thumb(frame: &mut Frame<'_>, p: &Palette, thumb: Rect, look: ThumbLook) {
    if look.opacity > 0.0 {
        frame.rounded(thumb, 3.0, look.color(p.scrollbar, p.scrollbar_active));
    }
}

/// 把字号为 `size` 的界面文本截短到 `max`（逻辑像素）以内，超出时从末尾截断并接上「…」。
///
/// 保留开头部分，「…」前不留空白。项目名、分支名、提交说明按开头辨认，保留开头即可识别条目。
fn truncate_end<'a>(frame: &mut Frame<'_>, text: &'a str, size: f32, max: f32) -> Cow<'a, str> {
    fit(frame, text, size, max, false)
}

/// 把字号为 `size` 的界面文本截短到 `max`（逻辑像素）以内，超出时从中间截断，保留开头和
/// 结尾（例如文件扩展名）。
pub(crate) fn ellipsize<'a>(
    frame: &mut Frame<'_>,
    text: &'a str,
    size: f32,
    max: f32,
) -> Cow<'a, str> {
    fit(frame, text, size, max, true)
}

/// 为需要区分的路径预留最多一半行宽。
fn recent_parent_space(frame: &mut Frame<'_>, parent: &Parent, size: f32, width: f32) -> f32 {
    parent.keep.map_or(0.0, |keep| {
        (frame.measure(Font::ui(size), &parent.text[keep..]) + 16.0).min(width.max(0.0) / 2.0)
    })
}

/// 把最近目录的上级目录 `parent` 截短到 `max`（逻辑像素）宽以内，字号为 `size`。
///
/// 另有同名目录时从开头逐级截去，至少保留区分各同名目录的末尾一段（见 [`Parent::keep`]），
/// 写成 `…/a/src`；这一段也放不下时截去它的末尾。其余情况从中间截短。
fn fit_parent<'a>(frame: &mut Frame<'_>, parent: &'a Parent, size: f32, max: f32) -> Cow<'a, str> {
    let text = parent.text.as_str();
    if frame.measure(Font::ui(size), text) <= max {
        return Cow::Borrowed(text);
    }
    let Some(keep) = parent.keep.filter(|&keep| keep > 0) else {
        return ellipsize(frame, text, size, max);
    };
    let cuts = text.match_indices(['/', '\\']).map(|(i, _)| i);
    for cut in cuts.take_while(|&cut| cut < keep) {
        let short = format!("…{}", &text[cut..]);
        if frame.measure(Font::ui(size), &short) <= max {
            return Cow::Owned(short);
        }
    }
    let short = format!("…{}", &text[keep - 1..]);
    Cow::Owned(truncate_end(frame, &short, size, max).into_owned())
}

/// 把路径 `path` 截短到 `max`（逻辑像素）宽以内，返回截短后的文本。
///
/// 先截短目录部分（从中间截），文件名保持完整；文件名本身放不下时对整个路径从中间截短。
fn shorten_path<'a>(frame: &mut Frame<'_>, path: &'a str, size: f32, max: f32) -> Cow<'a, str> {
    if frame.measure(Font::ui(size), path) <= max {
        return Cow::Borrowed(path);
    }
    let Some(slash) = path.rfind('/') else {
        return ellipsize(frame, path, size, max);
    };
    let (dir, file) = path.split_at(slash + 1);
    let room = max - frame.measure(Font::ui(size), file);
    // 目录部分至少需要显示开头两个字和「…」；可用宽度更小时无法辨认目录，改为截短整个路径。
    if room < frame.measure(Font::ui(size), "/…") * 2.0 {
        return ellipsize(frame, path, size, max);
    }
    Cow::Owned(format!("{}{file}", ellipsize(frame, dir, size, room)))
}

/// 把文本截短到 `max`（逻辑像素）宽以内并接上「…」；[`truncate_end`] 与 [`ellipsize`] 的实现。
///
/// `middle` 为真时从中间截短（开头比结尾多留一个字素），否则从末尾截短。截短按字素进行
/// （带肤色修饰或组合字符的 emoji、带声调的字母各算一个字素），不会切开字素。先按各字素的宽度
/// 之和估出保留几个，再量整段结果校正：整段排版有字距调整，与逐个相加略有出入。从中间截短时
/// 至少截掉一个字素，避免原文完整却多出「…」。
fn fit<'a>(
    frame: &mut Frame<'_>,
    text: &'a str,
    size: f32,
    max: f32,
    middle: bool,
) -> Cow<'a, str> {
    fit_with(frame, text, size, Font::ui, max, middle)
}

/// 与 [`fit`] 相同，文本的字体为 `font(size)`：界面里的等宽文本用 `Font::mono`。
fn fit_with<'a>(
    frame: &mut Frame<'_>,
    text: &'a str,
    size: f32,
    font: fn(f32) -> Font,
    max: f32,
    middle: bool,
) -> Cow<'a, str> {
    if text.is_empty() || frame.measure(font(size), text) <= max {
        return Cow::Borrowed(text);
    }
    // 每个字素在 `text` 里的字节偏移和宽度。
    let chars: Vec<(usize, f32)> = text
        .grapheme_indices(true)
        .map(|(i, g)| (i, frame.measure(font(size), g)))
        .collect();
    let n = chars.len();
    // 保留 `keep` 个字素时，开头留 `keep - keep / 2` 个、结尾留 `keep / 2` 个；`keep` 每增加 1，
    // 偶数时开头多一个，奇数时结尾多一个，宽度随 `keep` 单调不减。
    let added = |keep: usize| match (middle, keep % 2) {
        (true, 1) => chars[n - 1 - keep / 2].1,
        (true, _) => chars[keep / 2].1,
        (false, _) => chars[keep].1,
    };
    let limit = if middle { n - 1 } else { n };
    let (mut keep, mut width) = (0, frame.measure(font(size), "…"));
    while keep < limit && width + added(keep) <= max {
        width += added(keep);
        keep += 1;
    }
    let byte = |i: usize| chars.get(i).map_or(text.len(), |c| c.0);
    let shortened = |keep: usize| {
        let (head, tail) = if middle {
            (keep - keep / 2, keep / 2)
        } else {
            (keep, 0)
        };
        // 「…」前面不留空白（截在两个词之间时开头会以空格结尾）。
        let (head, tail) = (text[..byte(head)].trim_end(), &text[byte(n - tail)..]);
        format!("{head}…{tail}")
    };
    let mut out = shortened(keep);
    while keep > 0 && frame.measure(font(size), &out) > max {
        keep -= 1;
        out = shortened(keep);
    }
    while keep < limit {
        let longer = shortened(keep + 1);
        if frame.measure(font(size), &longer) > max {
            break;
        }
        (keep, out) = (keep + 1, longer);
    }
    Cow::Owned(out)
}

/// 渐隐的不透明度曲线上取点的位置：5 个点之间线性插值，近似平方曲线，中段变化更快。
const FADE_STOPS: [f32; 5] = [0.0, 0.25, 0.5, 0.75, 1.0];

/// 沿 `angle` 方向（度数，0 向上，顺时针，见 [`GradientShape::Linear`]）绘制渐隐：从 `rect`
/// 起点一端的 `color` 渐变到另一端的透明，不透明度按平方曲线变化。
///
/// 有背景图时跳过纯色渐隐，避免在截断边缘叠出不透明底色光斑；文字由裁剪区域干净截断。
fn fade_along(wallpaper: bool, frame: &mut Frame<'_>, rect: Rect, color: Color, angle: f32) {
    if wallpaper {
        return;
    }
    let stops = FADE_STOPS.map(|at| {
        let left = 1.0 - at;
        ColorStop::new(color.alpha(color.a * left * left), at)
    });
    frame.fill_gradient(rect, 0.0, GradientShape::Linear(angle), &stops, rect);
}

/// 绘制横向渐隐：从 `rect` 一端的 `color` 渐变到另一端的透明。
///
/// `opaque_left` 为真时左端不透明、右端透明，否则相反。
fn fade(app: &App, frame: &mut Frame<'_>, rect: Rect, color: Color, opaque_left: bool) {
    fade_along(
        app.has_wallpaper(),
        frame,
        rect,
        color,
        if opaque_left { 90.0 } else { 270.0 },
    );
}

/// 绘制纵向渐隐：从 `rect` 下端的 `color` 渐变到上端的透明，曲线与 [`fade`] 相同。
fn fade_up(app: &App, frame: &mut Frame<'_>, rect: Rect, color: Color) {
    fade_along(app.has_wallpaper(), frame, rect, color, 0.0);
}

/// 绘制纵向渐隐：从 `rect` 上端的 `color` 渐变到下端的透明，与 [`fade_up`] 方向相反。
fn fade_down(app: &App, frame: &mut Frame<'_>, rect: Rect, color: Color) {
    fade_along(app.has_wallpaper(), frame, rect, color, 180.0);
}

/// 文字装饰线（波浪下划线、删除线）的线宽（逻辑像素，1）。
const TEXT_LINE_WIDTH: f32 = 1.0;

/// 波浪下划线每一笔的水平跨度（逻辑像素，2），即半个周期。
///
/// 每笔在上下两个高度之间斜行，相邻两笔方向相反，连成周期 4、高 2 的折线，在常见字号下起伏清楚。
const CURLY_STEP: f32 = 2.0;

/// 在 `x0..x1`（逻辑像素）、上沿为 `y` 处绘制波浪下划线，线宽 [`TEXT_LINE_WIDTH`]，折线在
/// `y - 0.5` 与 `y + 1.5` 之间起伏，中线与同一位置 1 像素高的直线下划线重合。
///
/// 只为落在 `clip` 左右范围内的部分生成线段，一行很宽时不按整段分配。波形的相位从 `x0` 起算，
/// 裁剪位置变化时波形不错动。
fn draw_curly_underline(
    frame: &mut Frame<'_>,
    (x0, x1): (f32, f32),
    y: f32,
    color: Color,
    clip: Rect,
) {
    let start = x0.max(clip.x);
    let end = x1.min(clip.right());
    let first = x0 + ((start - x0) / CURLY_STEP).floor() * CURLY_STEP;
    let wave: Vec<Stroke> = (0..)
        .map(|i| first + i as f32 * CURLY_STEP)
        .take_while(|&x| x < end)
        .map(|x| {
            let up = ((x - x0) / CURLY_STEP).round() as i64 % 2 == 0;
            let (a, b) = if up {
                (y + 1.5, y - 0.5)
            } else {
                (y - 0.5, y + 1.5)
            };
            Stroke::Line(x, a, (x + CURLY_STEP).min(x1), b)
        })
        .collect();
    frame.stroke(&wave, TEXT_LINE_WIDTH, color, clip);
}

/// 在 `row` 的右端垂直居中绘制快捷键的圆角键帽。
fn draw_keycap(app: &App, frame: &mut Frame<'_>, row: Rect, key: &str, clip: Rect) {
    let p = &*app.palette;
    let key_w = frame.measure(Font::ui(app.fonts.ui_small), key);
    let h = 20.0;
    let chip = Rect::new(
        row.right() - key_w - 14.0,
        (row.y + (row.h - h) / 2.0).round(),
        key_w + 14.0,
        h,
    );
    frame.rect_clipped(chip, RADIUS_ROW, p.selected_inactive, clip);
    let size = app.fonts.ui_small;
    label(
        frame,
        app,
        size,
        (chip.x + 7.0, chip),
        key,
        p.text_muted,
        clip,
    );
}

/// 固定高亮的调色板：琥珀、蓝、紫、青、粉、绿，按色相错开。
///
/// 不透明度 0.38 取自调参：深浅两套主题下文字仍清晰可读，叠在选区底色上时仍能区分颜色。
const WORD_HIGHLIGHT_COLORS: [Color; WORD_HIGHLIGHT_COUNT] = [
    Color::hex(0xF3B325).alpha(0.38),
    Color::hex(0x418FF6).alpha(0.38),
    Color::hex(0xC47BFA).alpha(0.38),
    Color::hex(0x19BCA9).alpha(0.38),
    Color::hex(0xF9759D).alpha(0.38),
    Color::hex(0x83B83D).alpha(0.38),
];

/// 是否为组成词的字符：字母、数字或下划线。
pub(crate) fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// 返回行内的字面匹配，范围以字符列计。
fn line_occurrences<'a>(
    chars: &'a [char],
    needle: &'a [char],
    whole_word: bool,
) -> impl Iterator<Item = (usize, usize)> + 'a {
    let n = needle.len();
    let mut at = 0;
    std::iter::from_fn(move || {
        while at + n <= chars.len() {
            let start = at;
            at += 1;
            if chars[start..start + n] != *needle {
                continue;
            }
            if whole_word {
                let before = start.checked_sub(1).map(|i| chars[i]);
                let after = chars.get(start + n).copied();
                if before.is_some_and(is_word_char) || after.is_some_and(is_word_char) {
                    continue;
                }
            }
            at = start + n;
            return Some((start, start + n));
        }
        None
    })
}

/// 返回一行 `chars` 中固定高亮的各处（列范围与颜色），只取与可见列 `shown` 相交的部分。
///
/// 只扫描可见列及其两侧各一个查找内容长度的范围，供普通编辑器和差异两栏共用。
fn marked_occurrences<'a>(
    app: &'a App,
    chars: &'a [char],
    shown: Range<usize>,
) -> impl Iterator<Item = (usize, usize, Color)> + 'a {
    app.word_highlights.iter().flat_map(move |(color, mark)| {
        let color = WORD_HIGHLIGHT_COLORS[*color];
        let from = shown.start.saturating_sub(mark.chars.len());
        let to = (shown.end + mark.chars.len()).min(chars.len());
        let (start, end) = (shown.start, shown.end);
        line_occurrences(&chars[from..to], &mark.chars, mark.whole_word)
            .map(move |(a, b)| (from + a, from + b, color))
            .filter(move |&(a, b, _)| a < end && b > start)
    })
}
