//! Forge 保留项的回归测试：同步上游时被覆盖过的自有改动，逐条断言还在。
//!
//! 对应 `forge-sync/BASELINE.md` 的「Forge 保留项清单」：底部工具窗口全宽与互斥、
//! 主窗口窗口按钮规格、右上角整排对齐、Git 面板标题行按钮、运行配置下拉结构。

use super::*;
use crate::app::PopupRow;
use crate::app::terminal::Dock;

/// 主窗口窗口按钮恰 3 个、56×40、紧挨贴右边缘；与工具栏整排垂直中心差不超过 0.5。
#[test]
fn main_window_controls_keep_forge_metrics_and_toolbar_alignment() {
    let mut app = blank_app(false);
    app.config.terminal_enabled = Some(true);
    app.window.controls = true;
    app.set_window_controls(WindowControls::default());
    app.relayout();
    paint(&mut app);

    let rects: Vec<Rect> = app.window_control_rects().map(|(rect, _)| rect).collect();
    assert_eq!(rects.len(), 3, "窗口按钮应恰为最小化/最大化/关闭 3 个");
    for rect in &rects {
        assert_eq!((rect.y, rect.w, rect.h), (0.0, 56.0, 40.0), "{rect:?}");
    }
    assert_eq!(rects[1].x, rects[0].right(), "按钮应彼此紧挨");
    assert_eq!(rects[2].x, rects[1].right(), "按钮应彼此紧挨");
    assert_eq!(
        rects[2].right(),
        app.layout.window.right(),
        "关闭应贴右边缘"
    );
    let minimize = app
        .window_control_rects()
        .filter(|(_, c)| *c == WindowControl::Minimize)
        .count();
    assert_eq!(minimize, 1, "最小化应恰 1 个");

    // 右上角整排：运行下拉/Run/搜索/设置与窗口按钮同属 40px 工具栏行。
    let control_center = rects[0].y + rects[0].h / 2.0;
    for button in [
        ToolbarButton::RunConfig,
        ToolbarButton::Run,
        ToolbarButton::Search,
        ToolbarButton::Settings,
    ] {
        let rect = app
            .hits
            .toolbar
            .iter()
            .find(|(_, b)| *b == button)
            .map(|(rect, _)| *rect)
            .unwrap_or_else(|| panic!("工具栏应有 {button:?}"));
        let center = rect.y + rect.h / 2.0;
        assert!(
            (center - control_center).abs() <= 0.5,
            "{button:?} 中心 {center} 与窗口按钮中心 {control_center} 不对齐"
        );
    }
}

/// 底部终端与 Git 面板同 x 同宽（全宽）；展开终端收起 Git，反之亦然。
#[test]
fn bottom_dock_is_full_width_and_mutually_exclusive_with_git_panel() {
    let mut app = blank_app(false);
    app.config.terminal_enabled = Some(true);
    app.git.panel.docked = true;
    app.git.panel.open = true;
    app.set_dock_open(Dock::Primary, true);
    assert!(!app.git.panel.open, "展开终端应收起 Git 面板");
    app.relayout();
    app.settle_animations();
    paint(&mut app);
    let terminal = app.layout.terminal;
    assert!(terminal.w > 0.0, "终端面板应已展开：{terminal:?}");
    // 全宽：左起活动栏右侧留白，右到窗口右边缘留白，与 Git 面板同宽。
    assert_eq!(terminal.x, crate::theme::RAIL_W + ISLAND_MARGIN);
    assert_eq!(terminal.right(), app.layout.window.right() - ISLAND_MARGIN);
    assert!(
        app.layout.sidebar.bottom() <= terminal.y + 0.5,
        "侧栏底边应在终端上方收口"
    );

    app.dismiss_terminal_for_git();
    assert!(
        !app.terminal.primary.open && !app.run.pane_open,
        "展开 Git 前应收起终端/运行"
    );
}

/// 运行配置下拉是定制菜单：筛选框、底部动作条、限高与最小宽度都在。
#[test]
fn run_configs_menu_keeps_custom_structure() {
    let mut app = blank_app(false);
    paint(&mut app);
    app.open_context_menu(MenuTarget::RunConfigs, (900.0, 40.0));
    let menu = app
        .overlays
        .context_menu
        .as_ref()
        .expect("运行配置菜单应已打开");
    let popup = menu.popup.as_ref().expect("应走窗口内自绘菜单");
    assert!(popup.search_box, "顶部应有常驻筛选框");
    assert_eq!(popup.run_footer.len(), 2, "底部动作条应有编辑/重新识别两条");
    assert_eq!(popup.max_height, Some(410.0));
    assert_eq!(popup.min_width, 280.0);
    // 没有运行配置时列表可以为空，但行构造必须走定制路径（不出现通用命令行的
    // 编辑/重新识别普通行）。
    let rows = &popup.levels[0].rows;
    assert!(
        rows.iter().all(|row| !matches!(row, PopupRow::Item { .. })),
        "运行配置下拉不应走通用 popup_rows：{} 行",
        rows.len()
    );
}
