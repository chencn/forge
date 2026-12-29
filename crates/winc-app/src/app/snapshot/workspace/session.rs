//! 开始页与现场的测试：最近目录、现场的保存与恢复、切换目录、未保存内容的备份、
//! 临时打开的文件，以及目录锁在多个实例间的行为。

use super::*;
use winc_config::Tab;

#[test]
fn restoring_a_session_whose_active_tab_is_outside_the_front_pane() {
    let dir = sample_folder("session-panes-missing");
    std::fs::create_dir_all(dir.join("src")).unwrap();
    let mut tabs = Vec::new();
    for i in 0..8 {
        let path = dir.join(format!("f{i}.rs"));
        std::fs::write(&path, "x\n").unwrap();
        tabs.push(Tab::File(path));
    }
    // 最后一个标签的文件已经没了：恢复时只开成 7 个文档，当前标签落在剩下的最后一个上。
    tabs[7] = Tab::File(dir.join("gone.rs"));
    // 前台窗格只有前 3 个标签，其余 4 个在另一个窗格里，恢复后文档 7 不属于任何窗格，
    // 被排到 `documents` 的最后；它就是当时的当前标签。
    let session = Session {
        folder: winc_config::files::canonicalize(&dir).unwrap(),
        tabs,
        active: Some(6),
        panes: Some(winc_config::SessionPanes {
            tree: winc_config::PaneNode::Split {
                column: true,
                share: 0.5,
                first: Box::new(winc_config::PaneNode::Pane(0)),
                second: Box::new(winc_config::PaneNode::Pane(1)),
            },
            panes: vec![
                winc_config::SessionPane {
                    tabs: vec![0, 1, 2],
                    active: Some(1),
                },
                winc_config::SessionPane {
                    tabs: vec![3, 4, 5],
                    active: Some(0),
                },
            ],
            focused: 0,
            expanded: false,
        }),
        ..Session::default()
    };

    let mut editor = Editor::default();
    assert!(crate::open_session_folder(&mut editor, &session));
    crate::app::restore_at_launch(&mut editor, Some(&session), None);
    // 当前标签必须在前台窗格的标签之内：标签栏按它取偏移，越界会 panic。
    let active = editor.active.expect("recovered a tab");
    assert!(
        active < editor.tab_count(),
        "{active} of {}",
        editor.tab_count()
    );
    // 文档 6 不属于任何窗格，被收进前台窗格成为最后一个标签，保持为当前标签。
    assert_eq!(editor.tabs().len(), 4);
    assert_eq!(editor.active().unwrap().name(), "f6.rs");

    let _ = std::fs::remove_dir_all(&dir);
}

/// 回归（#463）：没打开目录的窗口里留着两个未保存的标签，退出后双击另一个文件启动：未保存的
/// 标签照常恢复，双击的文件排在这些标签之后并且是当前标签，与窗口已打开时再双击的结果相同。
#[test]
fn a_file_opened_at_launch_stays_active_after_unsaved_tabs_return() {
    let dir = search_folder("restore-opened-file");
    let root = backup_root("restore-opened-file");
    let (edited, opened) = (dir.join("a.txt"), dir.join("Cargo.toml"));
    let mut app = blank_app(false);
    app.backup.root = Some(root.clone());
    app.open_path(&edited);
    app.run(Command::Insert("未保存 ".into()));
    app.new_file();
    app.run(Command::Insert("草稿".into()));
    back_up_now(&mut app);
    drop(app);

    // 与双击启动相同：先打开命令行给出的文件，没有现场，再按备份恢复未保存的标签。
    let mut editor = Editor::default();
    editor.open(&opened);
    crate::app::restore_at_launch(&mut editor, None, Some(&root));
    let names: Vec<String> = (editor.tabs().iter())
        .map(|d| d.name().into_owned())
        .collect();
    assert_eq!(names, ["a.txt", "草稿", "Cargo.toml"]);
    assert_eq!(editor.active().unwrap().name(), "Cargo.toml");
    assert!(editor.tabs()[..2].iter().all(|doc| doc.is_dirty()));

    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&root);
}

/// 返回存放备份的临时目录路径（名称含 `name` 和进程号），并清除已有的同名目录。
pub(in crate::app::snapshot) fn backup_root(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("winc-backups-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

/// 模拟时间流逝，使所有待写的备份立即写入完成。
///
/// 先清除已排定的到期时刻：上一次调用未能写入（如备份锁被占用）时，重试排在模拟的时刻之后，
/// 不清除则本次调用不会重试。
pub(in crate::app::snapshot) fn back_up_now(app: &mut App) {
    app.forget_backup_due();
    let later = Instant::now() + Duration::from_secs(5);
    app.backup_tick(Instant::now());
    app.backup_tick(later);
    app.collect_backups(true);
    app.backup_tick(later);
    app.collect_backups(true);
}

#[test]
fn quitting_keeps_unsaved_changes_for_next_time() {
    let dir = search_folder("hot-exit");
    let root = backup_root("hot-exit");
    let mut app = app_with(&dir.join("src/main.rs"), false);
    app.backup.root = Some(root.clone());
    app.run(Command::Insert("// 还没存\n".into()));
    app.new_file();
    app.run(Command::Insert("草稿".into()));
    app.open_path(&dir.join("Cargo.toml"));
    let gone = dir.join("gone.txt");
    std::fs::write(&gone, "x").unwrap();
    app.open_path(&gone);
    app.run(Command::Insert("留着 ".into()));
    std::fs::remove_file(&gone).unwrap();
    app.activate_tab(1);

    // 退出：不询问是否保存，直接退出（未保存的内容由备份保留）。
    app.request_quit();
    assert!(app.closing.prompt.is_none() && app.closing.quit_requested);
    app.save_session();
    let session = app.state.last_session().cloned().unwrap();
    assert_eq!(
        session.tabs.len(),
        4,
        "未命名的、磁盘上没有了的也记着：{session:?}"
    );
    assert!(matches!(session.tabs[1], Tab::Untitled(_)));
    assert_eq!(session.active, Some(1));
    let main = std::fs::read_to_string(dir.join("src/main.rs")).unwrap();
    assert!(!main.contains("还没存"), "文件本身没动");

    // 下次启动：标签、顺序、当前标签和未保存的内容都恢复，且仍处于未保存状态。
    drop(app);
    let mut editor = Editor::default();
    assert!(crate::open_session_folder(&mut editor, &session));
    let restored = crate::app::restore_at_launch(&mut editor, Some(&session), Some(&root));
    let mut next = App::for_test(editor, Config::default());
    next.backup.root = Some(root.clone());
    next.adopt_restored(restored);
    let docs: Vec<(String, bool)> = next
        .editor
        .documents
        .iter()
        .map(|d| (d.name().into_owned(), d.is_dirty()))
        .collect();
    assert_eq!(
        docs,
        [
            ("main.rs".into(), true),
            ("草稿".into(), true),
            ("Cargo.toml".into(), false),
            ("gone.txt".into(), true),
        ]
    );
    assert_eq!(next.editor.active, Some(1));
    let text = |app: &App, i: usize| app.editor.documents[i].text().rope().unwrap().to_string();
    assert!(text(&next, 0).starts_with("// 还没存\n"));
    assert_eq!(text(&next, 1), "草稿");
    assert_eq!(text(&next, 3), "留着 x");
    // 刚恢复的内容无需立即重新备份。
    next.backup_tick(Instant::now() + Duration::from_secs(5));
    assert!(next.backup.job.is_none());

    // ⌘Z 撤销回磁盘上的内容后，文档不再有未保存的修改：对应的备份删除；保存后的备份同样删除。
    next.activate_tab(0);
    next.run(Command::Undo);
    assert!(!next.editor.documents[0].is_dirty());
    next.activate_tab(3);
    next.save_active();
    assert_eq!(std::fs::read_to_string(&gone).unwrap(), "留着 x");
    back_up_now(&mut next);
    let left = winc_editor::backup::Backups::new(&root, next.editor.root()).read_all();
    assert_eq!(left.len(), 1, "只剩未命名的那一个：{left:?}");

    // 关闭该标签（不保存）：备份连同备份目录一起删除。
    next.close_tab(1);
    next.answer_save_prompt(SaveChoice::Discard);
    back_up_now(&mut next);
    // 备份根目录下允许剩下锁文件（文件而非目录），其余子目录必须为空。
    assert!(
        !root.exists()
            || std::fs::read_dir(&root).unwrap().all(|e| {
                let path = e.unwrap().path();
                !path.is_dir() || std::fs::read_dir(path).unwrap().next().is_none()
            })
    );

    let _ = std::fs::remove_file(&gone);
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn edits_made_after_agreeing_to_quit_are_backed_up_too() {
    let dir = search_folder("hot-exit-late");
    let root = backup_root("hot-exit-late");
    let mut app = app_with(&dir.join("src/main.rs"), false);
    app.backup.root = Some(root.clone());
    app.run(Command::Insert("先改的\n".into()));
    app.request_quit();
    assert!(app.closing.quit_requested);
    // 同意退出后、其他窗口仍在询问期间，本窗口又修改了一处。
    app.run(Command::Insert("后改的\n".into()));
    app.prepare_exit();

    let session = app.state.last_session().cloned().unwrap();
    drop(app);
    let mut editor = Editor::default();
    assert!(crate::open_session_folder(&mut editor, &session));
    let restored = crate::app::restore_at_launch(&mut editor, Some(&session), Some(&root));
    let mut next = App::for_test(editor, Config::default());
    next.backup.root = Some(root.clone());
    next.adopt_restored(restored);
    let text = next
        .editor
        .active()
        .unwrap()
        .text()
        .rope()
        .unwrap()
        .to_string();
    assert!(text.starts_with("先改的\n后改的\n"), "{text}");

    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn closing_the_window_closes_the_folder_but_keeps_its_tabs_and_changes() {
    let dir = search_folder("close-window");
    let root = backup_root("close-window");
    let mut app = app_with(&dir.join("src/main.rs"), false);
    app.backup.root = Some(root.clone());
    app.run(Command::Insert("// 还没存\n".into()));
    app.open_path(&dir.join("Cargo.toml"));
    let folder = app.editor.root().unwrap().to_path_buf();

    // 关闭窗口：与退出一样不询问，未保存的内容备份。
    app.request_close_window();
    assert!(app.closing.prompt.is_none());
    if !cfg!(target_os = "macos") {
        // 其他平台上关闭窗口就是退出。
        assert!(app.closing.quit_requested);
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&root);
        return;
    }

    // macOS：不退出应用。窗口隐藏，目录和标签关闭，回到开始页；目录的现场和备份都留着，
    // 之后退出时没有打开的目录，下次启动是开始页。
    assert!(!app.closing.quit_requested && app.window.hidden);
    assert!(app.editor.workspace.is_none() && app.editor.documents.is_empty());
    assert!(app.state.last.is_none());
    let session = app
        .state
        .session_for(&folder)
        .cloned()
        .expect("目录的现场记下");
    assert_eq!(session.tabs.len(), 2);
    let backups = winc_editor::backup::Backups::new(&root, Some(&folder));
    assert_eq!(backups.read_all().len(), 1, "未保存的内容留在磁盘上");
    // 标签已经关闭，但后续的备份不会删除该备份文件。
    back_up_now(&mut app);
    assert_eq!(backups.read_all().len(), 1);

    // 在同一个进程里从最近列表重新打开该目录：标签和未保存的内容都回来。
    app.open_folder_now(&folder);
    let names: Vec<_> = app
        .editor
        .documents
        .iter()
        .map(|d| d.name().into_owned())
        .collect();
    assert_eq!(names, ["main.rs", "Cargo.toml"]);
    let main = &app.editor.documents[0];
    assert!(main.is_dirty());
    assert!(
        main.text()
            .rope()
            .unwrap()
            .to_string()
            .starts_with("// 还没存\n")
    );

    // 这时用 ⌘Q 退出：下次启动打开该目录。
    app.request_quit();
    assert!(app.closing.quit_requested);
    app.save_session();
    assert_eq!(app.state.last.as_deref(), Some(folder.as_path()));

    // 设置中关掉「启动时打开上次的目录」：⌘Q 退出后也是开始页，现场仍然记下。
    app.config.restore_folder = Some(false);
    app.save_session();
    assert!(app.state.last.is_none());
    assert!(app.state.session_for(&folder).is_some());

    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn unsaved_changes_survive_a_crash() {
    let dir = search_folder("crash");
    let root = backup_root("crash");
    let mut app = app_with(&dir.join("src/main.rs"), false);
    app.backup.root = Some(root.clone());
    app.save_session();
    let session = app.state.last_session().cloned().unwrap();

    // 修改后不立即写备份，约 1 秒（`BACKUP_DELAY`）后在后台写入。
    app.run(Command::Insert("a".into()));
    let now = Instant::now();
    let due = app.backup_tick(now).expect("一会儿再来写");
    assert!(due > now && due <= now + Duration::from_secs(1));
    assert!(app.backup.job.is_none());
    // 持续输入不会推迟已确定的到期时刻：到点即写。
    app.run(Command::Insert("b".into()));
    assert_eq!(app.backup_tick(now + Duration::from_millis(500)), Some(due));
    app.new_file();
    app.run(Command::Insert("新的".into()));
    back_up_now(&mut app);

    // 程序异常终止：来不及询问，也来不及记录现场。下次启动仍然能恢复，排在现场标签之后。
    drop(app);
    let mut editor = Editor::default();
    assert!(crate::open_session_folder(&mut editor, &session));
    crate::app::restore_at_launch(&mut editor, Some(&session), Some(&root));
    let texts: Vec<String> = editor
        .documents
        .iter()
        .map(|d| d.text().rope().unwrap().chars().take(2).collect())
        .collect();
    assert_eq!(texts, ["ab", "新的"]);
    assert!(editor.documents.iter().all(|d| d.is_dirty()));

    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_second_winc_on_the_same_folder_leaves_the_first_ones_backups_alone() {
    let dir = search_folder("two-wincs");
    let root = backup_root("two-wincs");
    let mut first = app_with(&dir.join("src/main.rs"), false);
    first.backup.root = Some(root.clone());
    first.run(Command::Insert("第一个 ".into()));
    back_up_now(&mut first);
    first.save_session();
    let session = first.state.last_session().cloned().unwrap();

    // 第二个实例打开同一个目录：第一个实例仍在使用的备份不恢复。
    let mut editor = Editor::default();
    assert!(crate::open_session_folder(&mut editor, &session));
    let restored = crate::app::restore_at_launch(&mut editor, Some(&session), Some(&root));
    assert!(editor.documents.iter().all(|d| !d.is_dirty()));
    let mut second = App::for_test(editor, Config::default());
    second.backup.root = Some(root.clone());
    second.adopt_restored(restored);
    assert!(
        second
            .notices
            .text()
            .is_some_and(|n| n.contains("另一个 Winc"))
    );

    // 第二个实例中修改并保存：不触碰第一个实例的备份；第二个实例自己不做备份，退出时仍然询问。
    second.run(Command::Insert("第二个 ".into()));
    let due = second.backup_tick(Instant::now()).unwrap();
    let retry = second.backup_tick(due);
    assert!(retry.is_some_and(|at| at > due));
    second.save_active();
    back_up_now(&mut second);
    let backups = winc_editor::backup::Backups::new(&root, first.editor.root());
    let left = backups.read_all();
    assert_eq!(left.len(), 1);
    assert!(left[0].text().unwrap().starts_with("第一个 "));
    // 第一个退出、放开锁以后，第二个下次备份时接手，未保存的修改从此也有备份。
    drop(first);
    second.run(Command::Insert("接手 ".into()));
    // 锁仍被占用的那一次备份不写，之后的备份重试：这里另开一个句柄占用锁文件，模拟其他测试启动
    // 外部程序时，子进程在 exec 之前短暂继承的锁。
    let inherited = backups.lock_within(Duration::from_secs(5));
    assert!(inherited.is_some(), "第一个实例退出后锁仍被占用");
    back_up_now(&mut second);
    assert!(!second.holds_backup_lock());
    drop(inherited);
    // 真实的子进程随时可能再次短暂占用锁，重试到取到为止；不另开句柄探测锁是否空闲，探测用的
    // 句柄同样会被子进程继承。
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        back_up_now(&mut second);
        if second.holds_backup_lock() || Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    // 同一个文件只有一个备份文件：以第二个实例中打开的内容为准。
    let left = backups.read_all();
    assert_eq!(left.len(), 1);
    let text = left[0].text().unwrap();
    assert!(
        text.starts_with("第二个 接手 "),
        "备份内容：{text:?}；第二个持有锁：{}",
        second.holds_backup_lock(),
    );

    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn with_hot_exit_off_quitting_asks_and_then_drops_the_backups() {
    let dir = search_folder("hot-exit-off");
    let root = backup_root("hot-exit-off");
    let mut app = app_with(&dir.join("src/main.rs"), false);
    app.backup.root = Some(root.clone());
    app.config.hot_exit = Some(false);
    app.run(Command::Insert("x".into()));

    // 关闭热退出（`hot_exit`）时仍然备份：程序异常终止后仍可恢复。
    back_up_now(&mut app);
    let backups = winc_editor::backup::Backups::new(&root, app.editor.root());
    assert_eq!(backups.read_all().len(), 1);

    // 退出时仍然询问；取消则不做任何改动。
    app.request_quit();
    assert!(app.closing.prompt.is_some() && !app.closing.quit_requested);
    app.answer_save_prompt(SaveChoice::Cancel);
    assert_eq!(backups.read_all().len(), 1);
    // 关闭窗口时同样询问；取消则窗口、目录和标签都不动。
    app.request_close_window();
    assert!(app.closing.prompt.is_some());
    app.answer_save_prompt(SaveChoice::Cancel);
    assert!(!app.window.hidden && !app.closing.quit_requested);
    assert!(app.editor.workspace.is_some() && !app.editor.documents.is_empty());

    // 不保存：退出并删除备份，下次启动不恢复。
    app.request_quit();
    app.answer_save_prompt(SaveChoice::Discard);
    assert!(app.closing.quit_requested);
    assert!(backups.read_all().is_empty());
    app.save_session();
    let session = app.state.last_session().cloned().unwrap();
    drop(app);
    let mut editor = Editor::default();
    assert!(crate::open_session_folder(&mut editor, &session));
    crate::app::restore_at_launch(&mut editor, Some(&session), Some(&root));
    assert!(editor.documents.iter().all(|d| !d.is_dirty()));

    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn waiting_asks_about_other_unsaved_files_before_quitting() {
    let dir = search_folder("wait-others");
    let message = dir.join("COMMIT_EDITMSG");
    std::fs::write(&message, "\n").unwrap();
    let args = crate::cli::parse([message.into_os_string()]).unwrap();
    let args = crate::cli::Args { wait: true, ..args };
    let mut editor = Editor::default();
    assert!(crate::open_targets(&mut editor, &args).problems.is_empty());
    let mut app = App::for_test(editor, Config::default());
    app.start_one_off(&args);
    let mut winc = crate::winc::Winc::new(None, None);
    let key = winc.add_detached(app);

    // 等待期间又新建了一个文件并写入内容，没有保存（临时打开时不写备份）。
    winc.app(key).new_file();
    winc.app(key).run(Command::Insert("草稿".into()));
    let message = winc.app(key).editor.documents[0].id;
    // 关闭等待的标签：先询问另一个文档是否保存，不直接退出而丢弃其内容。
    winc.app(key).close_tabs(vec![message]);
    let (_, exit) = winc.settle_for_test();
    assert!(!exit && winc.app(key).closing.prompt.is_some());

    // 取消后窗口保持打开；之后按正常流程退出，选择不保存同样可以退出。
    winc.app(key).answer_save_prompt(SaveChoice::Cancel);
    let (_, exit) = winc.settle_for_test();
    assert!(!exit && winc.app(key).closing.prompt.is_none());
    assert_eq!(winc.app(key).editor.documents.len(), 1);
    winc.app(key).request_quit();
    winc.app(key).answer_save_prompt(SaveChoice::Discard);
    assert!(winc.settle_for_test().1);

    let _ = std::fs::remove_dir_all(&dir);
}

/// 后台写完状态文件后内存中的状态换成文件里的；之后又提交过读写时不换，等最后一次的结果。
#[test]
fn only_the_latest_stored_state_replaces_the_one_in_memory() {
    let mut app = app_with(&sample_folder("state-stored"), false);
    app.store.state_requests = 2;
    let mut stored = app.state.clone();
    stored.commit_reformat = true;
    app.state_stored(1, stored.clone(), None);
    assert!(!app.state.commit_reformat);
    app.state_stored(2, stored, None);
    assert!(app.state.commit_reformat);
}

/// 换目录后上次的标签在后台读好之前：这时记现场不盖掉要恢复的那一份；期间打开的文件在标签
/// 恢复后仍是当前标签。
#[test]
fn a_file_opened_while_tabs_are_restored_stays_current() {
    let dir = sample_folder("restore-gap");
    let mut app = app_with(&dir, false);
    let root = app.editor.root().unwrap().to_path_buf();
    let (first, second) = (root.join("src/main.rs"), root.join("notes.md"));
    std::fs::write(&second, "notes\n").unwrap();
    let ids: Vec<_> = app.editor.documents.iter().map(|doc| doc.id).collect();
    app.close_documents(&ids);
    let session = Session {
        folder: root.clone(),
        tabs: vec![Tab::File(first.clone())],
        active: Some(0),
        ..Session::default()
    };
    let stored = session.clone();
    app.update_state(move |state| state.set_session(stored));

    app.disk.restoring = Some(root.clone());
    assert!(app.restoring_tabs());
    app.open_path(&second);
    app.remember_session();
    assert_eq!(app.state.session_for(&root), Some(&session));

    let prepared = crate::app::prepare_restore(Some(&root), Some(&session), None);
    *app.disk.prepared.lock().unwrap() = vec![(root, Some(session), prepared)];
    app.poll_prepared_tabs();
    assert!(!app.restoring_tabs());
    let paths: Vec<_> = (app.editor.documents.iter())
        .filter_map(|doc| doc.path.clone())
        .collect();
    assert!(
        paths.contains(&first) && paths.contains(&second),
        "{paths:?}"
    );
    assert_eq!(
        app.editor.active().unwrap().path.as_deref(),
        Some(second.as_path())
    );
}

#[test]
fn startup_prunes_missing_recents_but_keeps_the_session_and_remote_paths() {
    let dir = sample_folder("prune-recents");
    let gone = dir.join("gone");
    let file = dir.join("a.txt");
    let target = winc_backend::Target::new("host").unwrap();
    let remote = winc_backend::virtual_path(&target, b"/project");
    let mut app = blank_app(false);
    app.state.recent = vec![gone.clone(), remote.clone(), dir.clone()];
    app.state.recent_files = vec![gone.join("a.txt"), file.clone()];
    app.state.set_session(Session {
        folder: gone.clone(),
        tabs: vec![Tab::File(gone.join("a.txt"))],
        ..Session::default()
    });
    app.state.set_recent_alias(&gone, "Project");
    app.open_recent_folders();
    app.check_recent_paths();

    assert_eq!(app.state.recent, [remote, dir]);
    assert_eq!(app.state.recent_files, [file]);
    assert_eq!(app.overlays.picker.hits, [0, 1, 2]);
    assert_eq!(app.state.session_for(&gone).unwrap().tabs.len(), 1);
    assert_eq!(app.state.recent_alias(&gone), Some("Project"));
}

#[test]
fn workspace_recent_files_survive_closing_tabs_and_restarting() {
    let dir = search_folder("persist-recent-files");
    let first = dir.join("src/main.rs");
    let second = dir.join("Cargo.toml");
    let mut app = app_with(&dir, false);
    app.open_path(&first);
    app.open_path(&second);
    let first_index = app
        .editor
        .documents
        .iter()
        .position(|doc| doc.path.as_deref() == Some(first.as_path()))
        .unwrap();
    app.close_tab(first_index);
    app.remember_session();

    let saved = app.state.session_for(&dir).unwrap().clone();
    assert_eq!(saved.recent_files, vec![second.clone(), first.clone()]);

    let mut restarted = app_with(&dir, false);
    let stored = saved.clone();
    restarted.update_state(move |state| state.set_session(stored));
    restarted.restore_launch_group();
    assert_eq!(restarted.history.files, vec![second, first]);

    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn switching_folders_recovers_file_edits_and_untitled_drafts() {
    let a = search_folder("switch-hot-exit-a");
    let b = sample_folder("switch-hot-exit-b");
    let backup = backup_root("switch-hot-exit");
    let file = a.join("src/main.rs");
    let saved = std::fs::read_to_string(&file).unwrap();
    let mut app = app_with(&a, false);
    app.open_path(&file);
    app.backup.root = Some(backup.clone());
    app.config.open_folder_in_new_window = Some(false);
    app.run(Command::Insert("// 未保存\n".into()));
    app.new_file();
    app.run(Command::Insert("草稿".into()));

    app.open_path(&b);
    assert!(app.closing.prompt.is_none());
    assert_eq!(app.editor.root(), Some(b.as_path()));
    assert!(app.editor.documents.is_empty());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), saved);

    app.open_path(&a);
    assert!(app.closing.prompt.is_none());
    assert_eq!(app.editor.root(), Some(a.as_path()));
    let docs = &app.editor.documents;
    assert_eq!(docs.len(), 2);
    assert_eq!(
        docs[0].text().rope().unwrap().to_string(),
        format!("// 未保存\n{saved}")
    );
    assert_eq!(docs[1].text().rope().unwrap().to_string(), "草稿");
    assert!(docs.iter().all(|doc| doc.is_dirty()));
    assert_eq!(app.editor.active, Some(1));

    app.config.hot_exit = Some(false);
    app.open_path(&b);
    assert!(app.closing.prompt.is_some());
    assert_eq!(app.editor.root(), Some(a.as_path()));
    app.answer_save_prompt(SaveChoice::Discard);
    app.open_path(&a);
    assert!(app.editor.documents.iter().all(|doc| !doc.is_dirty()));

    drop(app);
    for path in [a, b, backup] {
        std::fs::remove_dir_all(path).unwrap();
    }
}

#[test]
fn keeping_untitled_documents_on_closing_a_folder_moves_their_backups_out_with_them() {
    let dir = search_folder("keep-untitled");
    let root = backup_root("keep-untitled");
    let mut app = app_with(&dir.join("src/main.rs"), false);
    app.backup.root = Some(root.clone());
    app.new_file();
    app.run(Command::Insert("草稿".into()));
    back_up_now(&mut app);
    let inside = winc_editor::backup::Backups::new(&root, app.editor.root());
    assert_eq!(inside.read_all().len(), 1);

    // 取消时目录、文档和备份都不动。
    app.close_folder();
    assert!(app.closing.prompt.is_some());
    app.answer_save_prompt(SaveChoice::Cancel);
    assert!(app.editor.workspace.is_some() && inside.read_all().len() == 1);

    // 保留为未命名：目录关闭，文档留在窗口里，备份随之改放到没有目录的窗口名下。
    app.close_folder();
    app.answer_save_prompt(SaveChoice::Keep);
    assert!(app.editor.workspace.is_none() && app.closing.prompt.is_none());
    assert_eq!(app.editor.documents.len(), 1);
    assert_eq!(
        app.editor.documents[0].text().rope().unwrap().to_string(),
        "草稿"
    );
    back_up_now(&mut app);
    let outside = winc_editor::backup::Backups::new(&root, None);
    assert_eq!(outside.read_all().len(), 1);
    assert!(inside.read_all().is_empty());

    drop(app);
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&root);
}
