//! 终端归属的测试。

use super::*;

/// 登记插件 `plugin` 的进程，它持有标识为 1、标签为 `tab` 的终端。
fn with_terminal(app: &mut App, plugin: &str, tab: u16) {
    app.code_fake_start(plugin, "test");
    let process = (app.plugins.as_mut())
        .and_then(|p| p.code.running.get_mut(plugin))
        .unwrap();
    process.terminals.last = 1;
    process.terminals.list.push(Entry {
        id: 1,
        tab: Some((tab, 1)),
        exit: None,
        waiting: Vec::new(),
    });
}

/// 插件不能读取、等待、结束或释放别的插件打开的终端，也收不到它们的退出通知；停止终端模块
/// 后，旧句柄解除绑定且不能再命中复用编号的新标签。
#[test]
fn terminals_are_reachable_only_by_their_owner() {
    let mut app = App::for_test(Editor::default(), Config::default());
    app.plugins = Some(Box::default());
    with_terminal(&mut app, "acme.a", 7);
    app.code_fake_start("acme.b", "test");
    let methods = [
        "terminalOutput",
        "waitTerminal",
        "killTerminal",
        "releaseTerminal",
    ];
    for method in methods {
        let body =
            format!(r#"{{"jsonrpc":"2.0","id":1,"method":"winc/{method}","params":{{"id":1}}}}"#);
        app.code_message("acme.b", &body);
    }
    let sent = app.code_fake_sent("acme.b");
    assert_eq!(sent.len(), methods.len());
    assert!(sent.iter().all(|body| body.contains("-32010")));
    app.code_terminal_exited(7, Some(1), Some(3), None);
    assert!(app.code_fake_sent("acme.b").is_empty());
    let sent = app.code_fake_sent("acme.a");
    assert_eq!(sent.len(), 1);
    assert!(sent[0].contains("winc/terminalExited") && sent[0].contains(r#""code":3"#));

    let (id, instance) = (app.terminal.reserve_id(), app.terminal.reserve_instance());
    let process = (app.plugins.as_mut())
        .and_then(|p| p.code.running.get_mut("acme.a"))
        .unwrap();
    process.terminals.list.push(Entry {
        id: 2,
        tab: Some((id, instance)),
        exit: None,
        waiting: Vec::new(),
    });
    app.stop_terminal();
    let (new_id, new_instance) = (app.terminal.reserve_id(), app.terminal.reserve_instance());
    assert_ne!((id, instance), (new_id, new_instance));
    assert!(!app.code_owns_terminal(id, Some(instance)));
    assert!(
        app.plugins.as_ref().unwrap().code.running["acme.a"]
            .terminals
            .list[1]
            .tab
            .is_none()
    );
}

/// 没有 `terminals` 权限的插件不能列出终端，有权限时在用户操作插件之前也不能粘贴。
#[test]
fn pasting_needs_the_permission_and_a_recent_interaction() {
    let mut app = App::for_test(Editor::default(), Config::default());
    app.plugins = Some(Box::default());
    app.code_fake_start("acme.a", "test");
    let size = app.terminal_size();
    let mut tab = crate::app::terminal::TermTab::new(1, size);
    tab.instance = 5;
    app.terminal.tabs.push(tab);
    let list = r#"{"jsonrpc":"2.0","id":1,"method":"winc/listTerminals"}"#;
    app.code_message("acme.a", list);
    assert!(app.code_fake_sent("acme.a")[0].contains("-32010"));
    app.code_fake_grants("acme.a", &[Permission::Terminals]);
    app.code_message("acme.a", list);
    let sent = app.code_fake_sent("acme.a");
    assert!(sent[0].contains(r#""tab":5"#) && sent[0].contains(r#""active":true"#));
    let paste = r#"{"jsonrpc":"2.0","id":2,"method":"winc/pasteTerminalText","params":{"tab":5,"text":"x"}}"#;
    app.code_message("acme.a", paste);
    let refused = super::editor::no_interaction(PASTE).0.to_string();
    assert!(app.code_fake_sent("acme.a")[0].contains(&refused));
}
