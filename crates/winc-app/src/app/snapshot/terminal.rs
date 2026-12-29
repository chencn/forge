//! 终端面板的测试：与编辑区分配空间、焦点、拖动改高度、终端里生效的快捷键、多个标签、翻回滚、
//! 选字和复制、查找、绘制结果，以及（手动运行的）连上真实的辅助进程执行命令。

mod editor;
mod groups;
mod outputs;
mod run;
mod tabs;

use super::*;
use crate::app::terminal::{self, TermTab};
use winc_pty::protocol::FromHelper;

/// 本地仿真按开启 shell 集成处理时，集成脚本在 OSC 133 标记中带回的随机数。
///
/// 取 16 位十六进制字符：协议要求命令行带回集成脚本启动时收到的值，长度不影响解析，用固定值即可。
const NONCE: &str = "0123456789abcdef";

/// 打开终端面板，屏幕内容是本地终端仿真读入 `bytes` 之后的结果（不启动辅助进程）。
pub(super) fn show_terminal(app: &mut App, bytes: &str) -> winc_pty::Terminal {
    app.config.terminal_enabled = Some(true);
    app.terminal.primary.open = true;
    app.terminal.height = terminal::DEFAULT_HEIGHT;
    app.relayout();
    let term = add_tab(app, "zsh", bytes);
    app.focus = Focus::Terminal;
    term
}

/// 新开一个本地仿真的标签并切换到它，返回该仿真。
///
/// 测试用返回的仿真响应取历史行的请求，见 [`serve`]。
pub(super) fn add_tab(app: &mut App, process: &str, bytes: &str) -> winc_pty::Terminal {
    let size = app.terminal_size();
    let mut term = winc_pty::Terminal::new(usize::from(size.cols), usize::from(size.rows), 1000);
    term.resize(size);
    term.set_nonce(NONCE.into());
    term.feed(bytes.as_bytes());
    let id = app.terminal.tabs.len() as u16 + 1;
    let mut tab = TermTab::new(id, size);
    for event in term.take_events() {
        if let winc_pty::protocol::Event::Graphics(gfx) = event {
            tab.images.apply(gfx);
        }
    }
    tab.apply(term.take_frame().unwrap());
    tab.process = process.into();
    app.terminal.tabs.push(tab);
    app.terminal.active = app.terminal.tabs.len() - 1;
    term
}

pub(super) use super::click;

/// 回归：远端主机的集成脚本和 shell 列表尚未准备完时恢复终端标签。
#[cfg(unix)]
#[test]
fn restored_remote_tabs_wait_for_the_shell_setup() {
    use super::remote::{loopback_connection, remote_test};
    use crate::app::remote;
    use std::os::unix::ffi::OsStrExt;
    use std::time::Duration;
    use winc_pty::protocol::ToHelper;
    let _connections = remote_test();
    let dir = sample_folder("terminal-remote-setup");
    let mut app = app_with(&dir.join("short.rs"), true);
    app.config.terminal_enabled = Some(true);
    app.terminal.primary.open = true;
    app.terminal.height = terminal::DEFAULT_HEIGHT;
    let log = app.attach_recording_helper(&dir);
    let started = |app: &App| -> Vec<String> {
        let sent = app.sent_to_helper(&log);
        let commands = sent.iter().filter_map(|m| match m {
            ToHelper::Spawn { args, .. } => args.last(),
            _ => None,
        });
        commands
            .map(|command| String::from_utf8_lossy(command).into_owned())
            .collect()
    };
    let restore = |app: &mut App, target: &winc_backend::Target, shell: &str| {
        let folder = winc_backend::virtual_path(target, b"/srv");
        app.terminal
            .want
            .push(folder.as_os_str().as_bytes().to_vec());
        app.terminal.want_shells = vec![Some(shell.to_owned())];
        let setup = remote::Setup::begin(target, None);
        app.relayout();
        setup
    };

    // 关闭集成时只探测 shell。开启后首次新建终端才写脚本。
    let host = winc_backend::Target::new("me@setup-host").unwrap();
    let root = dir.join("custom server");
    let (tx, rx) = std::sync::mpsc::channel();
    let done = Box::new(move || tx.send(()).unwrap());
    remote::Setup::begin(&host, Some(done)).start(
        loopback_connection(),
        root.to_str().unwrap().into(),
        false,
    );
    rx.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(!root.exists());
    let shell = remote::shells(&host)
        .into_iter()
        .next()
        .expect("检测到登录 shell")
        .command;
    let setup = restore(&mut app, &host, &shell);
    assert!(started(&app).is_empty());
    assert_eq!(app.terminal_awaited_host().as_ref(), Some(&host));
    drop(setup);
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while remote::shell_pending(&host) && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(app.terminal_awaited_host().is_none());
    assert!(root.join("shell/wsl.sh").is_file());
    app.relayout();
    let commands = started(&app);
    assert_eq!(commands.len(), 1);
    assert!(
        commands[0].contains(root.join("shell").to_str().unwrap()),
        "{commands:?}"
    );
    assert!(commands[0].contains(&shell), "{commands:?}");
    assert_eq!(app.terminal.tab().unwrap().shell.as_ref(), Some(&shell));
    winc_backend::remote::disconnect(&host);

    let failed = winc_backend::Target::new("me@setup-failed").unwrap();
    let setup = restore(&mut app, &failed, &shell);
    assert_eq!(started(&app).len(), 1);
    drop(setup);
    app.relayout();
    assert_eq!(
        started(&app)[1],
        "cd '/srv' && exec env 'COLORTERM=truecolor' $SHELL -l"
    );
    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}

/// 回归 #2825：终端内 TUI 开启鼠标上报时，连续按住 Shift 拖选每次都应从新起点建立选区，
/// 而不是沿用上一次的起点；普通 shell 下 Shift 单击仍照常扩展已有选区。
#[test]
fn shift_drag_starts_fresh_selection_when_tui_reports_mouse() {
    use winc_pty::protocol::{Modes, Size};
    use winit::event::MouseButton;
    use winit::keyboard::ModifiersState;

    let dir = sample_folder("term-shift-mouse");
    let mut app = app_with(&dir, false);
    app.terminal.primary.open = true;
    app.relayout();
    let mut term = winc_pty::Terminal::new(80, 10, 0);
    term.feed(b"alpha beta gamma delta epsilon\r\nsecond line here\r\n");
    let frame = term.take_frame().unwrap();
    let mut tab = crate::app::terminal::TermTab::new(
        1,
        Size {
            cols: frame.cols,
            rows: frame.rows,
            ..Default::default()
        },
    );
    tab.apply(frame);
    tab.modes = Modes(Modes::MOUSE_MOTION);
    app.terminal.tabs.push(tab);
    app.terminal.active = 0;
    app.relayout();

    let (_, origin_y) = app.terminal_origin();
    let origin_x = app.terminal_grid().x;
    let cell = app.metrics.terminal_cell;
    let lh = app.fonts.terminal_line_height;
    let pos = |col: usize, row: usize| {
        (
            origin_x + (col as f32 + 0.25) * cell,
            origin_y + (row as f32 + 0.5) * lh,
        )
    };

    app.pointer.modifiers = ModifiersState::SHIFT;
    // 第一次 Shift 拖选：第 0 行 col 0 -> col 5。
    let (ax, ay) = pos(0, 0);
    let (a_end_x, a_end_y) = pos(5, 0);
    app.terminal_mouse_down(ax, ay, MouseButton::Left);
    app.terminal_mouse_drag(a_end_x, a_end_y);
    let first = app.terminal.tab().unwrap().selection.unwrap();
    assert_eq!(first.anchor.line, 0);
    assert_eq!(first.anchor.col, 0);

    // 第二次 Shift 拖选：第 1 行 col 7 -> col 12，TUI 鼠标上报开启时起点必须是新位置而非 (0, 0)。
    let (bx, by) = pos(7, 1);
    let (b_end_x, b_end_y) = pos(12, 1);
    app.terminal_mouse_down(bx, by, MouseButton::Left);
    app.terminal_mouse_drag(b_end_x, b_end_y);
    let second = app.terminal.tab().unwrap().selection.unwrap();
    assert_eq!(
        second.anchor.line, 1,
        "TUI 鼠标上报模式下 Shift 拖选不应沿用旧起点"
    );
    assert!(second.anchor.col >= 7);

    // 关闭鼠标上报后，普通 shell 中 Shift 单击仍扩展已有选区。
    app.terminal.tab_mut().unwrap().modes = Modes::default();
    let (cx, cy) = pos(15, 1);
    app.terminal_mouse_down(cx, cy, MouseButton::Left);
    let extended = app.terminal.tab().unwrap().selection.unwrap();
    assert_eq!(extended.anchor, second.anchor);
    assert!(extended.head.col >= 15);

    std::fs::remove_dir_all(dir).unwrap();
}

/// 回归 #2813：终端链接指向工作区内目录时在文件树定位，指向工作区外目录时打开为文件夹。
#[test]
fn terminal_directory_links_reveal_in_workspace_and_open_outside() {
    let dir = sample_folder("term-dir-link");
    let inside = dir.join("sub");
    let outside = sample_folder("term-dir-link-outside");
    std::fs::create_dir_all(&inside).unwrap();
    let mut app = app_with(&dir, false);
    app.panels.sidebar.visible = false;

    app.open_terminal_resolved(inside.clone(), true);
    assert!(app.panels.sidebar.visible, "工作区内目录应展开侧栏文件树");
    assert_eq!(
        app.editor.workspace.as_ref().and_then(|w| w.current_path()),
        Some(winc_editor::canonical_path(&inside).as_path())
    );

    app.open_terminal_resolved(outside.clone(), true);
    assert_eq!(
        app.editor.root(),
        Some(winc_editor::canonical_path(&outside).as_path()),
        "工作区外目录应作为文件夹打开"
    );

    std::fs::remove_dir_all(dir).unwrap();
    std::fs::remove_dir_all(outside).unwrap();
}
