//! Git 面板的测试：面板模式下日志在编辑区下方的面板中，与编辑区的标签之间整体移动。

use super::*;
use crate::app::git::log::LogTarget;
use crate::app::git::panel::PanelHit;

/// 打开一个有历史的仓库，切到面板模式（测试默认是编辑区模式），按 ⌘9 显示面板。
fn panel_app(name: &str, dark: bool) -> Option<(App, PathBuf)> {
    let dir = search_folder(name);
    let made = use_template(&dir, Template::Panel, |dir| {
        if !build_repo(dir) {
            return false;
        }
        git_in(dir, &["add", "-A"]);
        git_in(dir, &["commit", "-q", "-m", "base"]);
        build_log_history(dir, 6);
        true
    });
    if !made {
        skip_without_git("无法用 git 建测试仓库");
        return None;
    }
    let (mut app, root) = open_git_app(&dir, dark)?;
    app.config.git_log_placement = Some(winc_config::LogPlacement::Panel);
    app.git.panel.docked = true;
    app.git_refresh();
    app.run_action(Action::GitShowLog);
    paint(&mut app);
    Some((app, root))
}

/// 截图：窗口底部的 Git 面板（`git-panel`、`git-panel-dark`），选中一个提交，打开着一个
/// 文件历史的标签；状态栏的面板开关（`git-panel-status`）；设置中的「日志位置」
/// （`git-panel-settings`）。
///
/// 运行：`WINC_SNAPSHOT_DIR=… cargo test -p winc-app shoot_git_panel -- --ignored`。
#[test]
#[ignore = "截图，手动运行"]
fn shoot_git_panel() {
    for dark in [false, true] {
        let name = if dark { "git-panel-dark" } else { "git-panel" };
        let Some((mut app, root)) = panel_app(name, dark) else {
            return;
        };
        app.open_path(&root.join("src/main.rs"));
        app.git_file_history(&root.join("src/main.rs"));
        app.press_git_panel(PanelHit::Tab(0));
        app.change_log_query(|q| q.branches.clear());
        paint(&mut app);
        app.press_log(LogTarget::Row(2));
        paint(&mut app);
        shoot(&mut app, name);
        if !dark {
            // 状态栏右端的 Git 面板开关和它的提示。
            let button = crate::app::BarButtonId::Builtin(winc_keymap::Action::GitShowLog);
            let pill = app.bar_button_rect(button).unwrap();
            app.on_mouse_move(pill.x + 4.0, pill.y + 4.0);
            app.overlays.tooltip.since = Some(
                std::time::Instant::now()
                    - winc_theme::TOOLTIP_DELAY
                    - crate::app::animation::TOOLTIP_FADE,
            );
            shoot(&mut app, "git-panel-status");
            // 设置 → Git 中的「日志位置」。
            app.open_settings();
            app.settings_show_page(winc_layout::SettingsPage::Git);
            app.settle_animations();
            shoot(&mut app, "git-panel-settings");
        }
        let _ = std::fs::remove_dir_all(&root);
    }
}

/// 从工具栏打开的分支选择器盖在面板模式的 Git 面板上方，滚轮落在选择器上时滚动选择器的列表。
#[test]
fn the_wheel_over_the_toolbar_branch_picker_scrolls_the_picker() {
    use crate::app::scroll::ScrollTarget;

    let Some((mut app, root)) = panel_app("git-panel-picker-wheel", false) else {
        return;
    };
    // Forge 的分支入口在顶栏工具栏，状态栏没有分支名一项。
    app.open_branch_picker(crate::app::GitAnchor::Toolbar);
    paint(&mut app);
    let picker = app.layout.picker;
    let (x, y) = (picker.x + picker.w / 2.0, picker.y + picker.h / 2.0);
    assert_eq!(app.scroll_target_at(x, y), ScrollTarget::Picker);
    let _ = std::fs::remove_dir_all(&root);
}

/// Forge 保留项：Git 面板标题行只有「收起、移至编辑区」两个按钮（图标与终端/运行
/// 一致：Minus、Maximize2）；「最大化」=作为编辑区标签显示，不是面板全局铺满，
/// 编辑区模式下可移回面板。不引入上游的面板内铺满按钮。
#[test]
fn git_panel_header_has_only_hide_and_to_editor() {
    let Some((mut app, root)) = panel_app("git-panel-header-buttons", false) else {
        return;
    };
    paint(&mut app);
    let mut hits: Vec<PanelHit> = app
        .hits
        .git_panel
        .iter()
        .map(|(_, hit)| *hit)
        .filter(|hit| matches!(hit, PanelHit::Hide | PanelHit::ToEditor | PanelHit::ToPanel))
        .collect();
    hits.sort_by_key(|hit| format!("{hit:?}"));
    assert_eq!(
        hits,
        vec![PanelHit::Hide, PanelHit::ToEditor],
        "Git 面板标题行按钮应恰为收起与移至编辑区"
    );

    // 「最大化」：日志成为编辑区标签（像代码文件一样是标签页中的一项），面板关闭。
    app.press_git_panel(PanelHit::ToEditor);
    paint(&mut app);
    assert!(!app.git.panel.docked, "最大化后应是编辑区模式");
    assert!(!app.git.panel.open, "最大化后底部面板应关闭");
    assert!(
        app.editor.active().is_some_and(|doc| doc.log.is_some()),
        "当前编辑区标签应是 Git 日志"
    );
    // 编辑区模式标题栏：收起与移至面板（与终端/运行页签一致）。
    let mut hits: Vec<PanelHit> = app
        .hits
        .git_panel
        .iter()
        .map(|(_, hit)| *hit)
        .filter(|hit| matches!(hit, PanelHit::Hide | PanelHit::ToEditor | PanelHit::ToPanel))
        .collect();
    hits.sort_by_key(|hit| format!("{hit:?}"));
    assert_eq!(
        hits,
        vec![PanelHit::Hide, PanelHit::ToPanel],
        "编辑区模式标题栏按钮应恰为收起与移至面板，各一个不重复"
    );
    // 标签栏右端不再重复放「移至面板」：恢复图标只在标题栏出现一处。
    assert_eq!(
        (app.layout.terminal_return.w, app.layout.terminal_return.h),
        (0.0, 0.0),
        "标签栏右端不应再有移至面板按钮"
    );

    // 还原：移回底部面板。
    app.press_git_panel(PanelHit::ToPanel);
    paint(&mut app);
    assert!(app.git.panel.docked, "还原后应回到面板模式");
    assert!(app.git.panel.open, "还原后底部面板应显示");
    let _ = std::fs::remove_dir_all(&root);
}
