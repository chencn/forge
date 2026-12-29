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
    app.terminal_message(FromHelper::Exited {
        tab: 2,
        code: 0,
        signal: None,
    });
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
    app.terminal_message(FromHelper::Exited {
        tab: 2,
        code: 1,
        signal: None,
    });
    assert_eq!(tab_ids(&app), [vec![1]]);

    app.terminal.tabs[0].typed = false;
    app.terminal_message(FromHelper::Exited {
        tab: 1,
        code: 1,
        signal: None,
    });
    assert_eq!(tab_ids(&app), [vec![1]]);
    assert_eq!(
        app.terminal.tabs[0].ended,
        Some(crate::app::terminal::TabEnd::Exited(1))
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn wheel_speed_checks_hovered_terminal_and_exited_alt_screen() {
    use winc_pty::protocol::Modes;
    use winit::event::MouseScrollDelta;

    let (mut app, dir, _log) = grouped("terminal-wheel-speed-groups");
    app.config.mouse_wheel_scroll_sensitivity = Some(2.5);
    move_to_group(&mut app);
    app.focus_terminal_group(0);

    // 另一分组（未聚焦）处于备用屏，当前聚焦分组处于普通屏。
    app.terminal.groups[1].tabs[0].modes = Modes(Modes::ALT_SCREEN);
    let cards = app.terminal_group_cards();
    let normal_body = (cards[0].x + 20.0, cards[0].bottom() - 20.0);
    let alt_body = (cards[1].x + 20.0, cards[1].bottom() - 20.0);
    let alt_header = (cards[1].x + 20.0, cards[1].y + 8.0);
    let delta = MouseScrollDelta::LineDelta(0.0, -1.0);

    // 悬停普通终端内容区：应用 2.5 倍速。
    app.pointer.mouse = normal_body;
    let (_, normal_dy) = app.wheel_distance(delta, false);
    // 悬停另一分组的备用屏内容区：读目标分组而非当前分组，保持 1.0 倍速。
    app.pointer.mouse = alt_body;
    let (_, alt_dy) = app.wheel_distance(delta, false);
    assert!(
        (normal_dy / alt_dy - 2.5).abs() < 1e-3,
        "{normal_dy} vs {alt_dy}"
    );

    // 悬停备用屏终端的标签栏（TerminalStrip）：不是终端内容区，仍应用 2.5 倍速。
    app.pointer.mouse = alt_header;
    let (_, header_dy) = app.wheel_distance(delta, false);
    assert!(
        (header_dy - normal_dy).abs() < 1e-3,
        "{header_dy} vs {normal_dy}"
    );

    // 备用屏进程退出后：恢复 2.5 倍速。
    app.terminal.groups[1].tabs[0].ended = Some(crate::app::terminal::TabEnd::Exited(0));
    app.pointer.mouse = alt_body;
    let (_, ended_dy) = app.wheel_distance(delta, false);
    assert!(
        (ended_dy - normal_dy).abs() < 1e-3,
        "{ended_dy} vs {normal_dy}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}
