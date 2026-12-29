//! 单进程多窗口（`crate::winc`）的测试：关闭单个窗口、⌘Q 退出全部、切换到开着目录的窗口、
//! 窗口之间同步设置与被剪切的文件。
//!
//! 测试没有事件循环，每步之后手动执行一次应用层收尾
//! （`settle_for_test`）。

use super::*;
use crate::winc::{Request, Winc};

/// 两个窗口：第一个开着 `name` 目录里的 `src/main.rs`，第二个在开始页。
fn two_windows(
    name: &str,
) -> (
    Winc,
    crate::winc::WindowKey,
    crate::winc::WindowKey,
    PathBuf,
) {
    let dir = search_folder(name);
    let mut winc = Winc::new(None, None);
    let a = winc.add_detached(app_with(&dir.join("src/main.rs"), false));
    let b = winc.add_detached(blank_app(false));
    (winc, a, b, dir)
}

#[test]
fn closing_a_window_without_a_folder_asks_about_unsaved_files() {
    let (mut winc, a, b, dir) = two_windows("windows-close-untitled");
    let root = super::workspace::session::backup_root("windows-close-untitled");
    for key in [a, b] {
        winc.app(key).backup.root = Some(root.clone());
    }
    // 没开目录的窗口中有未保存的笔记：备份没有之后恢复的时机，关闭前必须询问。
    winc.app(b).new_file();
    winc.app(b).run(Command::Insert("笔记".into()));
    winc.app(b).request_close_window();
    assert!(winc.app(b).closing.prompt.is_some() && !winc.app(b).window.hidden);
    winc.app(b).answer_save_prompt(SaveChoice::Cancel);
    winc.settle_for_test();
    assert_eq!(winc.keys(), [a, b], "取消了就留着");

    // 开着目录的窗口仍然不询问：内容写入备份，以后打开该目录时恢复。
    winc.app(a).run(Command::Insert("// 还没存\n".into()));
    winc.app(a).request_close_window();
    assert!(winc.app(a).closing.prompt.is_none() && winc.app(a).window.hidden);
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn reopening_a_hidden_window_shows_the_startup_view() {
    let (mut winc, _a, b, dir) = two_windows("windows-reopen-startup");
    winc.app(b).config.startup_view = Some(winc_config::StartupView::NewFile);
    winc.app(b).show_startup_view();
    assert!(winc.app(b).startup_file_index().is_some());

    // 窗口被隐藏时标签已清空，点击程序坞图标时换上启动页面再显示。
    winc.app(b).request_close_window();
    assert!(winc.app(b).window.hidden && winc.app(b).editor.tab_count() == 0);
    winc.app(b).reopen_window();
    assert!(!winc.app(b).window.hidden);
    assert_eq!(winc.app(b).editor.tab_count(), 1);
    assert!(winc.app(b).startup_file_index().is_some());

    // 已显示的窗口不受影响。
    winc.app(b).new_file();
    winc.app(b).reopen_window();
    assert_eq!(winc.app(b).editor.tab_count(), 2);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cancelling_in_one_window_calls_the_whole_quit_off() {
    let (mut winc, a, b, dir) = two_windows("windows-quit-cancel");
    // 第二个窗口有不能热退出的修改：退出时要问。
    winc.app(b).config.hot_exit = Some(false);
    winc.app(b).new_file();
    winc.app(b).run(Command::Insert("x".into()));
    winc.set_active(b);

    winc.app(a).request_quit();
    let (_, exit) = winc.settle_for_test();
    assert!(
        !exit && winc.app(b).closing.prompt.is_some(),
        "第二个窗口在问"
    );
    assert!(winc.app(a).closing.quit_requested);

    winc.app(b).answer_save_prompt(SaveChoice::Cancel);
    let (_, exit) = winc.settle_for_test();
    assert!(!exit);
    assert!(
        !winc.app(a).closing.quit_requested,
        "取消了：已经同意退出的窗口照常开着"
    );
    assert!(!winc.app(b).closing.quit_requested);

    // 再退一次，这次不保存：都退了。
    winc.app(a).request_quit();
    winc.settle_for_test();
    winc.app(b).answer_save_prompt(SaveChoice::Discard);
    let (_, exit) = winc.settle_for_test();
    assert!(exit);
    let _ = std::fs::remove_dir_all(&dir);
}

/// 一个窗口同意退出以后、另一个窗口还在询问时又做了修改：全部同意后重新询问它，不直接退出。
#[test]
fn a_window_edited_after_agreeing_to_quit_is_asked_again() {
    let (mut winc, a, b, dir) = two_windows("windows-quit-edited");
    for key in [a, b] {
        winc.app(key).config.hot_exit = Some(false);
    }
    winc.app(b).new_file();
    winc.app(b).run(Command::Insert("x".into()));
    winc.set_active(b);

    winc.app(a).request_quit();
    let (_, exit) = winc.settle_for_test();
    assert!(!exit && winc.app(a).closing.quit_requested);
    assert!(winc.app(b).closing.prompt.is_some());

    // 第二个窗口的询问是窗口内的，第一个窗口仍可编辑。
    winc.app(a).new_file();
    winc.app(a).run(Command::Insert("后来写的".into()));
    winc.app(b).answer_save_prompt(SaveChoice::Discard);
    let (_, exit) = winc.settle_for_test();
    assert!(!exit, "第一个窗口有了新的修改，不能直接退出");
    assert!(winc.app(a).closing.prompt.is_some());

    // 选了不保存、之后没有再修改：这次退出。
    winc.app(a).answer_save_prompt(SaveChoice::Discard);
    let (_, exit) = winc.settle_for_test();
    assert!(exit);
    let _ = std::fs::remove_dir_all(&dir);
}

/// 退出询问期间新开的窗口也要询问，其中未保存的内容不随退出丢失。
#[test]
fn a_window_opened_while_quitting_is_asked_too() {
    let (mut winc, a, b, dir) = two_windows("windows-quit-opened");
    winc.app(b).config.hot_exit = Some(false);
    winc.app(b).new_file();
    winc.app(b).run(Command::Insert("x".into()));
    winc.app(a).request_quit();
    winc.settle_for_test();
    assert!(winc.app(b).closing.prompt.is_some());

    let c = winc.add_detached(blank_app(false));
    winc.app(c).config.hot_exit = Some(false);
    winc.app(c).new_file();
    winc.app(c).run(Command::Insert("后来写的".into()));
    winc.app(b).answer_save_prompt(SaveChoice::Discard);
    let (_, exit) = winc.settle_for_test();
    assert!(!exit && winc.app(c).closing.prompt.is_some());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn settings_written_back_keep_what_was_edited_in_the_file_meanwhile() {
    let (mut winc, a, b, dir) = two_windows("windows-config-edits");
    let path = dir.join("config.json");
    for key in [a, b] {
        winc.app(key).store.config_path = Some(path.clone());
    }
    // 程序运行期间，用户在 winc 之外手动修改了配置文件，之后在设置页中修改了另一项。
    std::fs::write(&path, r#"{"editor": {"size": 16}}"#).unwrap();
    winc.app(a).settings_toggle(Setting::WordWrap);
    winc.settle_for_test();

    let (config, _) = Config::load_from(&path);
    assert_eq!(
        (config.editor_size, config.word_wrap),
        (Some(16.0), Some(true))
    );
    // 手动修改的字号没有被覆盖，两个窗口都已应用。
    for key in [a, b] {
        assert_eq!(winc.app(key).config, config);
        assert_eq!(winc.app(key).fonts.code, 16.0);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn standalone_tabs_reopen_in_order_and_keep_the_requested_file_active() {
    let dir = search_folder("windows-restore-standalone");
    let state_path = dir.join("state.json");
    let a = dir.join("a.txt");
    let b = dir.join("src/main.rs");
    let new = dir.join("new.txt");
    std::fs::write(&a, "a").unwrap();
    std::fs::write(&new, "new").unwrap();
    let mut app = blank_app(false);
    app.open_path(&a);
    app.open_path(&b);
    assert!(app.editor.root().is_none());
    app.activate_tab(0);
    let template = crate::winc::Template {
        config_path: None,
        state_path: Some(state_path.clone()),
        backup_root: None,
        themes: Arc::new(Themes::built_in()),
    };
    let mut winc = Winc::new(None, Some(template));
    let window = winc.add_detached(app);
    winc.set_active(window);
    winc.remember_windows_for_test();
    let state = State::load_from(&state_path);
    assert!(state.last.is_none() && state.sessions.is_empty());

    let launch = |args: &crate::cli::Args, config: &Config| {
        let mut editor = Editor::default();
        let opened = crate::open_targets(&mut editor, args);
        assert!(opened.problems.is_empty());
        let session = crate::standalone_at_launch(&state, config, args, &editor, &opened);
        crate::app::restore_at_launch(&mut editor, session, None);
        editor
    };
    let config = Config::default();
    let args = crate::cli::Args::default();
    let editor = launch(&args, &config);
    assert_eq!(editor.active().unwrap().name(), "a.txt");

    let mut args = crate::cli::Args {
        targets: vec![crate::cli::Target::path(new)],
        ..Default::default()
    };
    let editor = launch(&args, &config);
    let names: Vec<_> = editor.documents.iter().map(|doc| doc.name()).collect();
    assert_eq!(names, ["a.txt", "main.rs", "new.txt"]);
    assert_eq!(editor.active().unwrap().name(), "new.txt");
    assert!(editor.root().is_none());

    args.targets[0] = crate::cli::Target::path(a);
    let editor = launch(&args, &config);
    // 打开的文件已在恢复的标签中：留在原来的位置，成为当前标签。
    let names: Vec<_> = editor.documents.iter().map(|doc| doc.name()).collect();
    assert_eq!(names, ["a.txt", "main.rs"]);
    assert_eq!(editor.active().unwrap().name(), "a.txt");

    args.wait = true;
    assert_eq!(launch(&args, &config).documents.len(), 1);
    args.wait = false;
    let disabled = Config {
        restore_folder: Some(false),
        ..Default::default()
    };
    assert_eq!(launch(&args, &disabled).documents.len(), 1);

    args.targets[0] = crate::cli::Target::path(dir.clone());
    let editor = launch(&args, &config);
    assert!(editor.root().is_some() && editor.documents.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

/// 「移到新窗口」把选中的标签整个交出去：本窗口不再有它们，也不记入最近关闭的标签；新窗口里
/// 是同一份内容，未保存的修改、撤销记录和光标都在，未命名的文档同样移过去。
#[test]
fn tabs_moved_to_a_new_window_keep_unsaved_changes_and_undo() {
    let (mut winc, a, _, dir) = two_windows("windows-tab-move");
    let app = winc.app(a);
    let main = app.editor.active().unwrap().id;
    app.select(0, 0);
    app.run(Command::Insert("// 还没存\n".into()));
    app.new_file();
    app.run(Command::Insert("草稿".into()));
    let draft = app.editor.active().unwrap().id;
    app.tabs.marked = vec![main, draft];
    app.open_context_menu(MenuTarget::Tab(draft), (0.0, 0.0));
    assert!(menu_commands(app).contains(&(MenuCommand::MoveToNewWindow, true)));
    app.run_menu_command(MenuCommand::MoveToNewWindow);

    let (requests, _) = winc.settle_for_test();
    let [Request::MoveToNewWindow(from, handoff)] = requests.as_slice() else {
        panic!("{requests:?}");
    };
    assert_eq!(*from, a);
    let source = winc.app(a);
    assert!(source.editor.document(main).is_none() && source.editor.document(draft).is_none());
    assert!(source.history.closed.is_empty());

    let c = winc.add_detached(blank_app(false));
    winc.app(c).adopt_documents(handoff.take());
    let app = winc.app(c);
    let texts: Vec<String> = (app.editor.tabs().iter())
        .map(|d| d.text_range(0, usize::MAX).unwrap())
        .collect();
    assert!(texts[0].starts_with("// 还没存\nfn main"), "{texts:?}");
    assert_eq!(texts[1], "草稿");
    assert_eq!(
        app.editor.tabs()[0].path.as_deref(),
        Some(dir.join("src/main.rs").as_path())
    );
    assert!(app.editor.tabs().iter().all(|d| d.is_dirty()));
    assert_eq!(
        app.editor
            .active()
            .map(|d| d.text_range(0, usize::MAX).unwrap()),
        Some("草稿".into())
    );
    app.run(Command::Undo);
    assert_eq!(
        app.editor
            .active()
            .unwrap()
            .text_range(0, usize::MAX)
            .unwrap(),
        ""
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// 「复制到新窗口」在新窗口中打开所选标签的副本（含未保存内容与未命名文档），同时保留原窗口中的标签。
#[test]
fn tabs_copied_to_a_new_window_keep_source_and_unsaved_content() {
    let (mut winc, a, _, dir) = two_windows("windows-tab-copy");
    let app = winc.app(a);
    let main = app.editor.active().unwrap().id;
    app.select(0, 0);
    app.run(Command::Insert("// 副本测试\n".into()));
    app.new_file();
    app.run(Command::Insert("未保存草稿".into()));
    let draft = app.editor.active().unwrap().id;
    app.tabs.marked = vec![main, draft];
    app.open_context_menu(MenuTarget::Tab(draft), (0.0, 0.0));
    assert!(menu_commands(app).contains(&(MenuCommand::CopyToNewWindow, true)));
    app.run_menu_command(MenuCommand::CopyToNewWindow);

    let (requests, _) = winc.settle_for_test();
    let [Request::CopyToNewWindow(handoff)] = requests.as_slice() else {
        panic!("{requests:?}");
    };
    let source = winc.app(a);
    assert!(source.editor.document(main).is_some() && source.editor.document(draft).is_some());

    let c = winc.add_detached(blank_app(false));
    winc.app(c).adopt_documents(handoff.take());
    let copied = winc.app(c);
    let texts: Vec<String> = (copied.editor.tabs().iter())
        .map(|d| d.text_range(0, usize::MAX).unwrap())
        .collect();
    assert!(texts[0].starts_with("// 副本测试\nfn main"), "{texts:?}");
    assert_eq!(texts[1], "未保存草稿");
    assert_eq!(
        copied.editor.tabs()[0].path.as_deref(),
        Some(dir.join("src/main.rs").as_path())
    );
    assert!(copied.editor.tabs().iter().all(|d| d.is_dirty()));
    let _ = std::fs::remove_dir_all(&dir);
}

/// 选定目标之后目标窗口才打开同一文件时，原文档留在来源窗口，草稿仍可移入。
#[test]
fn moving_tabs_checks_the_live_target_and_keeps_duplicates() {
    let (mut winc, a, b, dir) = two_windows("windows-tab-target");
    let source = winc.app(a);
    let file = source.editor.active().unwrap().id;
    source.run(Command::Insert("修改".into()));
    source.new_file();
    source.run(Command::Insert("草稿".into()));
    let draft = source.editor.active().unwrap().id;
    source.tabs.marked = vec![file, draft];
    source.open_context_menu(MenuTarget::Tab(draft), (0.0, 0.0));
    assert!(menu_commands(source).contains(&(MenuCommand::MoveToOtherWindow, true)));
    source.run_menu_command(MenuCommand::MoveToOtherWindow);
    let (mut requests, _) = winc.settle_for_test();
    let Some(Request::PickTabWindow(from, ids)) = requests.pop() else {
        panic!("{requests:?}");
    };
    winc.pick_tab_window(from, ids);
    winc.app(a).tabs.marked.clear();
    winc.app(a).picker_accept();
    let (mut requests, _) = winc.settle_for_test();
    let Some(Request::MoveTabs(from, to, tabs)) = requests.pop() else {
        panic!("{requests:?}");
    };
    assert_eq!((from, to), (a, b));
    let closed = winc.add_detached(blank_app(false));
    winc.app(closed).request_close_window();
    winc.settle_for_test();
    winc.move_tabs(from, closed, tabs.clone());
    assert!(winc.app(a).editor.document(draft).is_some());
    winc.app(b).editor.open_tab(&dir.join("src/main.rs"));
    winc.move_tabs(from, to, tabs);
    let source = winc.app(a);
    assert!(source.editor.document(file).unwrap().is_dirty());
    assert!(source.editor.document(draft).is_none());
    let target = winc.app(b);
    assert_eq!(target.editor.documents.len(), 2);
    let moved = target.editor.active().unwrap();
    assert_eq!(moved.text_range(0, usize::MAX).unwrap(), "草稿");
    delete_for_test(&dir).unwrap();
}

#[test]
fn move_tabs_skips_closing_or_busy_target_and_provisional_docs() {
    let mut winc = Winc::new(None, None);
    let a = winc.add_detached(blank_app(false));
    let b = winc.add_detached(blank_app(false));

    // 来源窗口 A 有未保存草稿。
    winc.app(a).press_new_tab();
    winc.app(a).run(Command::Insert("未保存内容".into()));
    let draft = winc.app(a).editor.active().unwrap().id;
    let tabs = vec![crate::winc::MovingTab {
        id: draft,
        path: None,
        real: None,
    }];

    // 目标窗口 B 进入关闭确认流程（P1）：不能作为目标窗口，草稿必须保留在 A。
    winc.app(b).press_new_tab();
    winc.app(b).run(Command::Insert("B修改".into()));
    winc.app(b).request_close_window();
    assert!(winc.app(b).closing_pending());
    assert!(!winc.app(b).accepts_moved_tabs());
    winc.move_tabs(a, b, tabs.clone());
    assert!(winc.app(a).editor.document(draft).is_some());

    // 目标窗口 B 打开「在文件中查找」对话框（P2）：不能抢夺焦点接收标签。
    let c = winc.add_detached(blank_app(false));
    winc.app(c).search_dialog.open = true;
    assert!(!winc.app(c).accepts_moved_tabs());
    winc.move_tabs(a, c, tabs.clone());
    assert!(winc.app(a).editor.document(draft).is_some());

    // 正在进行 LSP 临时重命名的文档（P2）不可移动。
    winc.app(a).editor.active_mut().unwrap().begin_provisional();
    assert!(!crate::app::workspace::tab_windows::movable(
        winc.app(a).editor.active().unwrap()
    ));
    winc.app(a).editor.active_mut().unwrap().end_provisional();
    assert!(crate::app::workspace::tab_windows::movable(
        winc.app(a).editor.active().unwrap()
    ));

    // 目标窗口恢复空闲后正常接收标签（P2）。
    winc.app(c).search_dialog.open = false;
    winc.app(c).config.git_enabled = Some(true);
    winc.app(c).git.panel.open = true;
    winc.move_tabs(a, c, tabs);
    assert!(winc.app(a).editor.document(draft).is_none());
    assert_eq!(
        winc.app(c)
            .editor
            .active()
            .unwrap()
            .text_range(0, usize::MAX)
            .unwrap(),
        "未保存内容"
    );
}
