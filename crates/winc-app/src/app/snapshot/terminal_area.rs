//! 编辑器终端：移动时保留会话，复用文件标签的拖放和窗格，并可移回面板。

use super::*;
use crate::app::terminal::TermTab;
use crate::app::workspace::panes::TabDrop;
use winc_editor::panes::Axis;
use winc_pty::protocol::Line;

fn terminal_app(name: &str) -> (App, PathBuf, DocumentId) {
    let dir = sample_folder(name);
    let mut app = app_with(&dir.join("short.rs"), false);
    let file = app.editor.active().unwrap().id;
    app.config.terminal_enabled = Some(true);
    app.terminal.primary.open = true;
    app.terminal.height = crate::app::terminal::DEFAULT_HEIGHT;
    app.relayout();
    let mut tab = TermTab::new(1, app.terminal_size());
    tab.name = "session".into();
    tab.rows[0] = Line {
        text: "retained output".into(),
        ..Line::default()
    };
    app.terminal.tabs.push(tab);
    app.focus = Focus::Terminal;
    paint(&mut app);
    (app, dir, file)
}

#[test]
fn terminal_editor_alt_drag_moves_a_single_live_session_instead_of_duplicating_it() {
    let (mut app, dir, file) = terminal_app("terminal-editor-alt");
    app.move_terminal_to_editor();
    paint(&mut app);
    let terminal = app.editor.active().unwrap().id;
    let source = app.editor.panes.focused;
    app.pointer.modifiers = winit::keyboard::ModifiersState::ALT;
    app.drop_tabs(
        &[terminal],
        terminal,
        TabDrop::Split {
            pane: source,
            axis: Axis::Row,
            before: false,
        },
        true,
    );
    paint(&mut app);
    assert_eq!(
        app.editor
            .tabs()
            .iter()
            .map(|doc| doc.id)
            .collect::<Vec<_>>(),
        [terminal]
    );
    let other = app
        .editor
        .panes
        .others
        .iter()
        .find(|pane| pane.id == source)
        .unwrap();
    assert_eq!(other.tabs, [file]);
    assert_eq!(
        app.terminal
            .all_tabs()
            .map(|tab| tab.id)
            .collect::<Vec<_>>(),
        [1]
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn renaming_a_split_terminal_survives_repainting_the_other_pane() {
    let (mut app, dir, _) = terminal_app("terminal-editor-rename");
    app.terminal.tabs.push(TermTab::new(2, app.terminal_size()));
    app.move_terminal_to_editor();
    let left = app.editor.active().unwrap().id;
    app.move_terminal_tab_to_editor(
        2,
        TabDrop::Split {
            pane: app.editor.panes.focused,
            axis: Axis::Row,
            before: false,
        },
    );
    let right = app.editor.active().unwrap().id;
    paint(&mut app);
    let tab = app.hits.tabs[0].tab;
    right_click(&mut app, (tab.x + tab.w / 2.0, tab.y + tab.h / 2.0));
    app.run_menu_command(MenuCommand::RenameTerminal);
    paint(&mut app);
    app.on_ime(winit::event::Ime::Commit("server".into()));
    app.finish_terminal_rename(true);
    let titles = [left, right].map(|id| app.editor.document(id).unwrap().title.as_deref());
    assert_eq!(titles, [Some("session"), Some("server")]);
    std::fs::remove_dir_all(dir).unwrap();
}

/// Forge 保留项：终端（运行同走终端标题栏）作为编辑区标签时，「移至面板」与收起
/// 只在它自己的标题栏出现一组，标签栏右端不再重复放恢复图标。
#[test]
fn terminal_editor_tab_has_single_return_button_in_its_header() {
    use crate::app::terminal::HeaderHit;

    let (mut app, dir, _file) = terminal_app("terminal-editor-single-return");
    app.move_terminal_to_editor();
    paint(&mut app);
    assert!(
        app.editor.active().is_some_and(|doc| doc.terminal),
        "当前编辑区标签应是终端"
    );
    assert_eq!(
        (app.layout.terminal_return.w, app.layout.terminal_return.h),
        (0.0, 0.0),
        "标签栏右端不应再有移至面板按钮"
    );
    for hit in [HeaderHit::Panel, HeaderHit::Hide] {
        let count = app.hits.terminal.iter().filter(|(_, h)| *h == hit).count();
        assert_eq!(count, 1, "{hit:?} 应恰出现一次，不重复");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn double_clicking_an_editor_terminal_tab_renames_it() {
    let (mut app, dir, _) = terminal_app("terminal-editor-double-click-rename");
    app.move_terminal_to_editor();
    paint(&mut app);
    let index = app.editor.active.unwrap();
    let tab = app
        .hits
        .tabs
        .iter()
        .find(|hit| hit.index == index)
        .unwrap()
        .tab;
    let at = (tab.x + tab.w / 2.0, tab.y + tab.h / 2.0);
    click(&mut app, at);
    app.on_mouse_down(MouseButton::Left);
    assert!(app.terminal.rename.is_none());
    app.on_mouse_up(MouseButton::Left);
    assert_eq!(app.focus, Focus::TerminalRename);
    assert!(app.terminal.rename.is_some());
    paint(&mut app);
    app.on_ime(winit::event::Ime::Commit("server".into()));
    app.finish_terminal_rename(true);
    assert_eq!(app.terminal.tab().unwrap().name, "server");
    assert_eq!(
        app.editor.active().unwrap().title.as_deref(),
        Some("server")
    );
    std::fs::remove_dir_all(dir).unwrap();
}
