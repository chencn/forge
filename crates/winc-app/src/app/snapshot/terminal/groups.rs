//! 终端分栏：标签移到新的一栏，各栏有自己的标签栏和标签，点哪一栏用哪一栏，标签拖到别的栏或
//! 拖到一栏的边上拆出新的一栏，分隔线调整大小，随现场保存。

use super::*;

/// 面板开着、接着记录消息的辅助进程，有两个标签（编号 1、2），看着第 2 个；返回应用、目录和
/// 记录的文件。
fn grouped(name: &str) -> (App, std::path::PathBuf, std::path::PathBuf) {
    let dir = sample_folder(name);
    let mut app = app_with(&dir.join("short.rs"), false);
    let _term = show_terminal(&mut app, "left\r\n");
    let _ = add_tab(&mut app, "cargo", "right\r\n");
    let log = app.attach_recording_helper(&dir);
    paint(&mut app);
    (app, dir, log)
}

/// 把正在看的标签移到新的一栏，再画一帧。
fn move_to_group(app: &mut App) {
    app.move_terminal_to_new_group();
    paint(app);
}

/// 各栏的标签编号，按排列顺序。
fn tab_ids(app: &App) -> Vec<Vec<u16>> {
    let t = &app.terminal;
    (0..t.group_count())
        .map(|at| t.group_tabs(at).iter().map(|tab| tab.id).collect())
        .collect()
}

/// 不在用的一栏里的 shell 退出了：在那一栏关掉它，那一栏空了就去掉，正在用的一栏不变。
#[test]
fn a_shell_exiting_in_another_group_closes_it_there() {
    let (mut app, dir, _log) = grouped("terminal-groups-exit");
    move_to_group(&mut app);
    app.focus_terminal_group(0);
    app.terminal_message(FromHelper::Exited { tab: 2, code: 0 });
    assert_eq!(tab_ids(&app), [vec![1]]);
    assert_eq!(app.terminal.tab().map(|t| t.id), Some(1));
    assert!(app.terminal.primary.open);
    let _ = std::fs::remove_dir_all(&dir);
}

/// 用户已交互过的 shell（如执行失败命令或空配置下按 Ctrl+D）非零退出时关闭标签；
/// 尚未输入就非零退出（启动崩溃/配置错误）的标签保留以显示退出码。
#[test]
fn typed_shell_closes_on_nonzero_exit_while_untyped_crash_stays_open() {
    let (mut app, dir, _log) = grouped("terminal-nonzero-exit");
    app.terminal.tabs[1].typed = true;
    app.terminal_message(FromHelper::Exited { tab: 2, code: 1 });
    assert_eq!(tab_ids(&app), [vec![1]]);

    app.terminal.tabs[0].typed = false;
    app.terminal_message(FromHelper::Exited { tab: 1, code: 1 });
    assert_eq!(tab_ids(&app), [vec![1]]);
    assert_eq!(
        app.terminal.tabs[0].ended,
        Some(crate::app::terminal::TabEnd::Exited(1))
    );
    let _ = std::fs::remove_dir_all(&dir);
}
