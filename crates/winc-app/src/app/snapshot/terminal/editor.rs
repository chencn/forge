//! 终端与编辑器配合的测试：按住 ⌘ 的链接、在终端中打开、拖入路径、把选中的代码发送到终端，
//! 以及 shell 退出、伪终端断开与辅助进程退出之后的重启、关闭仍在运行的标签前的确认。

use super::*;
use super::{click, show_terminal};
use crate::app::terminal::{HeaderHit, TabEnd};

/// 未打开目录时，终端输出里的文件位置仍属于该终端连接的主机。
#[test]
fn standalone_ssh_links_resolve_on_the_terminal_host() {
    use crate::app::terminal::link::Target;
    let mut app = blank_app(false);
    show_terminal(&mut app, "src/main.rs:12:3 /opt/app.rs:4");
    let host = winc_backend::Target::new("terminal-links").unwrap();
    let tab = &mut app.terminal.tabs[0];
    tab.set_remote_target(Some(host.clone()));
    tab.cwd = winc_backend::virtual_path(&host, b"/home/me")
        .as_os_str()
        .as_encoded_bytes()
        .to_vec();
    let grid = app.terminal_grid();
    for (cell, file, line) in [(2., "/home/me/src/main.rs", 12), (20., "/opt/app.rs", 4)] {
        app.pointer.mouse = (grid.x + cell * app.metrics.terminal_cell, grid.y + 1.);
        app.update_terminal_link();
        let Target::File { path, line: at, .. } = &app.terminal.pointed.as_ref().unwrap().target
        else {
            panic!("expected a file link");
        };
        assert_eq!(*path, winc_backend::virtual_path(&host, file.as_bytes()));
        assert_eq!(*at, Some(line));
    }
}

/// 当前终端忙或没有显示时，预览中的命令不发送到其他主机上的空闲终端。
#[test]
fn preview_commands_stay_on_the_host_of_the_folder() {
    let mut app = blank_app(false);
    show_terminal(&mut app, "$ ");
    super::add_tab(&mut app, "zsh", "$ ");
    let host = winc_backend::Target::new("other-host").unwrap();
    app.terminal.tabs[1].set_remote_target(Some(host));
    app.terminal.tabs[0].process = "node".into();
    app.terminal.active = 0;
    app.run_shell_in_terminal("ls");
    assert_eq!(app.terminal.active, 0);
    assert_eq!(app.terminal.want.len(), 1);
    app.terminal.active = 1;
    app.terminal.primary.open = false;
    app.run_shell_in_terminal("ls");
    assert_eq!(app.terminal.want.len(), 2);
}

#[test]
fn exited_shells_and_a_crashed_helper_restart() {
    let dir = sample_folder("terminal-restart");
    let mut app = app_with(&dir.join("short.rs"), false);
    show_terminal(&mut app, "$ last screen");

    // 辅助进程没了：标签和最后一屏还在，标签栏上有「重新启动」。
    app.terminal_helper_gone();
    assert!(app.terminal.crashed);
    assert_eq!(app.terminal.tabs.len(), 1);
    app.terminal.tabs[0].cwd = b"/usr".to_vec();
    paint(&mut app);
    let button = app
        .hits
        .terminal
        .iter()
        .find(|(_, hit)| *hit == HeaderHit::Restart)
        .map(|(rect, _)| *rect)
        .expect("有重新启动按钮");
    click(&mut app, (button.x + 4.0, button.y + 4.0));
    // 每个标签在自己最后的目录里重开（测试里找不到辅助进程，停在等它的这一步）。
    assert!(!app.terminal.crashed);
    assert!(app.terminal.tabs.is_empty());
    assert_eq!(app.terminal.want, [b"/usr".to_vec()]);

    // shell 退出了：↩ 只重开这一个。
    app.terminal = Default::default();
    show_terminal(&mut app, "$ exit");
    app.terminal.tabs[0].ended = Some(TabEnd::Exited(1));
    app.terminal.tabs[0].cwd = b"/tmp".to_vec();
    app.terminal.tabs[0].name = "server".into();
    paint(&mut app);
    app.restart_terminal_tab();
    assert_eq!(app.terminal.want, [b"/tmp".to_vec()]);
    // 起的名字跟着等着重开的标签走。
    assert_eq!(
        app.terminal_session_with_tabs(&[]).unwrap().names,
        ["server"]
    );

    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn terminal_tabs_come_back_with_the_folder() {
    use super::add_tab;

    let dir = sample_folder("terminal-session");
    let mut app = app_with(&dir.join("short.rs"), false);
    show_terminal(&mut app, "$ ");
    add_tab(&mut app, "zsh", "$ ");
    app.terminal.tabs[0].cwd = b"/tmp/a".to_vec();
    app.terminal.tabs[1].cwd = b"/tmp/b".to_vec();
    app.terminal.tabs[1].name = "server".into();
    app.terminal.active = 1;
    app.remember_session();
    let root = app.editor.root().unwrap().to_path_buf();
    let session = app.state.session_for(&root).unwrap();
    let saved = session.terminal.clone().unwrap();
    assert_eq!(saved.tabs, [Path::new("/tmp/a"), Path::new("/tmp/b")]);
    assert_eq!((saved.active, saved.open), (1, true));
    assert_eq!(saved.names, ["", "server"]);

    // 重新打开该目录：两个标签在各自的目录中重开，仍显示第二个。
    let mut app = blank_app(false);
    app.config.terminal_enabled = Some(true);
    app.attach_idle_helper();
    app.restore_terminal(&saved);
    assert_eq!(app.terminal.want, [b"/tmp/a".to_vec(), b"/tmp/b".to_vec()]);
    assert!(app.terminal.primary.open);
    app.relayout();
    assert_eq!(app.terminal.tabs.len(), 2);
    assert_eq!(app.terminal.active, 1);
    assert_eq!(app.terminal.tabs[1].label(), "server");
    // 终端里已经有标签了：不再加。
    app.restore_terminal(&saved);
    assert!(app.terminal.want.is_empty());

    // 上次面板保存：等打开面板时才建，也不多开一个空的。
    let mut app = blank_app(false);
    app.config.terminal_enabled = Some(true);
    app.attach_idle_helper();
    app.restore_terminal(&winc_config::TerminalSession {
        open: false,
        ..saved.clone()
    });
    assert!(!app.terminal.primary.open && app.terminal.tabs.is_empty());
    app.toggle_terminal();
    app.relayout();
    assert_eq!(app.terminal.tabs.len(), 2);

    // 面板保存时按 ⌘T（或「在终端中打开」）：恢复的两个标签仍然创建，新的加在后面。
    let mut app = blank_app(false);
    app.config.terminal_enabled = Some(true);
    app.attach_idle_helper();
    app.restore_terminal(&winc_config::TerminalSession {
        open: false,
        ..saved.clone()
    });
    app.new_terminal_tab_in(b"/tmp/c".to_vec());
    app.relayout();
    assert_eq!(app.terminal.tabs.len(), 3);
    assert_eq!(app.terminal.tabs[1].label(), "server");
    assert_eq!(app.terminal.active, 2, "看的是新建的那一个");

    // 辅助进程崩了、重新开始：还看着原来看的那一个；正在改的名字定下来，跟着重开的标签走。
    app.activate_terminal_tab(1);
    let mut field = crate::field::TextField::default();
    field.set_text("web");
    app.terminal.rename = Some((app.terminal.tabs[1].id, field));
    app.focus = Focus::TerminalRename;
    app.terminal_helper_gone();
    app.attach_idle_helper();
    app.restart_terminal_tab();
    assert_eq!(app.terminal.tabs.len(), 3);
    assert_eq!(app.terminal.active, 1);
    assert_eq!(app.terminal.tabs[1].label(), "web");
    assert!(app.terminal.rename.is_none());
    assert_eq!(app.focus, Focus::Terminal);

    // 终端模块关着时不恢复。
    let mut app = blank_app(false);
    app.restore_terminal(&saved);
    assert!(app.terminal.want.is_empty());

    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_enter_after_pasted_python_code_is_sent_once_it_is_due() {
    let dir = sample_folder("terminal-held-input");
    let mut app = app_with(&dir.join("short.rs"), false);
    show_terminal(&mut app, "\x1b[?2004h>>> ");
    let log = app.attach_recording_helper(&dir);

    let start = Instant::now();
    app.run_in_terminal("x = 1", true);
    let due = app.terminal_held_input_tick(start).unwrap();
    assert_eq!(app.input_sent_to(&log, 1), b"\x1b[200~x = 1\x1b[201~");
    assert_eq!(app.terminal_held_input_tick(due), None);
    assert_eq!(app.input_sent_to(&log, 1), b"\x1b[200~x = 1\x1b[201~\r");

    // 到期前若向同一终端继续写入输入，先冲刷待写入的回车以保持顺序。
    app.run_in_terminal("y = 2", true);
    app.terminal_input(b"z\r".to_vec());
    assert_eq!(
        app.input_sent_to(&log, 1),
        b"\x1b[200~x = 1\x1b[201~\r\x1b[200~y = 2\x1b[201~\rz\r"
    );

    std::fs::remove_dir_all(&dir).unwrap();
}
