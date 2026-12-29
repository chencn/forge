//! 热退出备份的测试：备份间隔随内容大小放大，超过上限时封顶。

use super::*;

impl App {
    /// 测试用：本窗口是否持有备份锁。
    pub(in crate::app) fn holds_backup_lock(&self) -> bool {
        self.backup.lock.as_ref().is_some_and(|l| l.1.is_some())
    }

    /// 测试用：清除已排定的备份到期时刻，下一次 [`App::backup_tick`] 重新排定。
    pub(in crate::app) fn forget_backup_due(&mut self) {
        self.backup.due = None;
    }
}

/// 回归：先写新备份再删旧备份，路径变化的文档在两步之间中止时仍保留旧备份；删除时跳过刚
/// 写好的文件和这次写失败的文档的旧备份。
#[test]
fn stale_backups_are_removed_only_when_safe() {
    let dir = std::env::temp_dir().join(format!("winc-stale-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = |name: &str| {
        let path = dir.join(name);
        std::fs::write(&path, "x").unwrap();
        path
    };
    let (reused, kept, gone) = (file("reused"), file("kept"), file("gone"));
    let removes = vec![
        // 关闭的标签的旧备份，与新打开的标签刚写的备份同名。
        (DocumentId(1), reused.clone()),
        // 改了路径、新备份没写成的文档：旧备份是该文档仅有的备份。
        (DocumentId(2), kept.clone()),
        (DocumentId(3), gone.clone()),
    ];
    let failed = vec![(DocumentId(2), "磁盘已满".to_owned())];
    remove_stale(removes, &[reused.as_path()], &failed);
    assert!(reused.exists() && kept.exists());
    assert!(!gone.exists());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn renaming_over_a_deleted_file_keeps_both_drafts() {
    use winc_backend::fs;

    let root = std::env::temp_dir().join(backup::untitled_name());
    fs::create_dir(&root).unwrap();
    let (a, b) = (root.join("a.txt"), root.join("b.txt"));
    let mut editor = Editor::default();
    for (path, draft) in [(&a, "first"), (&b, "second")] {
        fs::write(path, "disk").unwrap();
        let index = editor.open(path);
        let doc = &mut editor.documents[index];
        doc.restore_draft(draft, doc.selection, false).unwrap();
    }
    let mut app = App::for_test(editor, winc_config::Config::default());
    app.backup.root = Some(root.clone());
    app.back_up_for_quit();
    fs::remove_file(&a).unwrap();
    fs::rename(&b, &a).unwrap();
    app.editor.moved(&b, &a);
    assert_eq!(app.editor.documents[0].path, None);
    assert_eq!(
        app.editor.documents[1].path,
        Some(app.editor.document_path(&a))
    );
    app.back_up_for_quit();
    drop(app);

    let mut next = Editor::default();
    let restored = restore_at_launch(&mut next, None, Some(&root));
    assert_eq!(next.tabs().len(), 2);
    assert_eq!(next.tabs()[0].text().rope().unwrap(), "first");
    assert_eq!(next.tabs()[1].text().rope().unwrap(), "second");
    drop(restored);
    fs::remove_all(root).unwrap();
}

#[test]
fn restoring_a_dirty_file_keeps_both_drafts_on_the_next_quit() {
    use winc_backend::fs;

    let root = std::env::temp_dir().join(backup::untitled_name());
    fs::create_dir(&root).unwrap();
    let path = root.join("a.txt");
    fs::write(&path, "disk").unwrap();
    let backups = Backups::new(&root, None);
    let mut editor = Editor::default();
    let index = editor.open(&path);
    let doc = &mut editor.documents[index];
    doc.restore_draft("older", doc.selection, false).unwrap();
    backups.snapshot(doc, "", index).unwrap().write().unwrap();
    doc.restore_draft("live", doc.selection, false).unwrap();

    let restored = restore_at_launch(&mut editor, None, Some(&root));
    let mut app = App::for_test(editor, winc_config::Config::default());
    app.backup.root = Some(root.clone());
    app.adopt_restored(restored);
    app.back_up_for_quit();
    let drafts = backups.read_all();
    assert_eq!(drafts.len(), 2);
    let named = drafts.iter().find(|d| d.path.is_some()).unwrap();
    let untitled = drafts.iter().find(|d| d.path.is_none()).unwrap();
    assert_eq!(named.text().unwrap(), "live");
    assert_eq!(untitled.text().unwrap(), "older");
    drop(app);
    fs::remove_all(root).unwrap();
}

#[test]
fn session_and_backup_keep_the_exact_non_unicode_save_target() {
    #[cfg(unix)]
    let name: std::ffi::OsString = std::os::unix::ffi::OsStringExt::from_vec(vec![0xff]);
    #[cfg(windows)]
    let name: std::ffi::OsString = std::os::windows::ffi::OsStringExt::from_wide(&[0xd800]);
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join(name);
    let mut doc = Document::missing(DocumentId(1), path.clone(), None);
    doc.restore_draft("draft", doc.selection, false).unwrap();
    let backups = Backups::new(root.path(), None);
    backups.snapshot(&doc, "", 0).unwrap().write().unwrap();
    assert_eq!(backups.read_all()[0].path.as_deref(), Some(path.as_path()));

    let mut state = winc_config::State::default();
    state.set_session(Session {
        folder: root.path().to_owned(),
        tabs: vec![Tab::File(path.clone())],
        ..Session::default()
    });
    let loaded = winc_config::State::parse(&state.to_json());
    assert_eq!(loaded.sessions[0].tabs, [Tab::File(path)]);
}

fn editor_group(pane: usize, tab: usize, active: bool) -> winc_config::TerminalGroup {
    winc_config::TerminalGroup {
        other_dock: false,
        tabs: 1,
        share: 1.0,
        editor: Some(winc_config::TerminalEditor { pane, tab, active }),
    }
}

fn terminal_session(
    groups: Vec<winc_config::TerminalGroup>,
    names: &[&str],
) -> winc_config::TerminalSession {
    winc_config::TerminalSession {
        tabs: vec![PathBuf::from("/p"); groups.iter().map(|g| g.tabs).sum()],
        groups,
        names: names.iter().map(|name| (*name).to_owned()).collect(),
        ..winc_config::TerminalSession::default()
    }
}

fn restored_session(session: &Session, present: &[usize]) -> (Editor, Restored) {
    let mut editor = Editor::default();
    let files = present
        .iter()
        .filter_map(|&at| match &session.tabs[at] {
            Tab::File(path) => Some(path.clone()),
            Tab::Untitled(_) => None,
        })
        .collect();
    let restored = restore_prepared(
        &mut editor,
        Some(session),
        Prepared {
            files,
            ..Prepared::default()
        },
        true,
    );
    (editor, restored)
}

#[test]
fn missing_files_do_not_shift_interleaved_or_adjacent_terminal_markers() {
    // 保存顺序：缺失文件、first、a、second、third、缺失文件、b。
    // 终端的原始存储栏顺序则是 third、first、second。
    let session = Session {
        tabs: ["gone-before.rs", "a.rs", "gone-between.rs", "b.rs"]
            .into_iter()
            .map(|name| Tab::File(Path::new("/p").join(name)))
            .collect(),
        active: Some(3),
        terminal: Some(terminal_session(
            vec![
                editor_group(0, 4, false),
                editor_group(0, 1, false),
                editor_group(0, 3, true),
            ],
            &["third", "first", "second"],
        )),
        ..Session::default()
    };
    let (editor, restored) = restored_session(&session, &[1, 3]);
    let names: Vec<_> = editor
        .tabs()
        .iter()
        .map(|doc| doc.name().into_owned())
        .collect();
    assert_eq!(names, ["first", "a.rs", "second", "third", "b.rs"]);
    assert_eq!(
        editor.active().unwrap().name(),
        "second",
        "file-active fallback must not override it"
    );
    for (at, name) in ["third", "first", "second"].into_iter().enumerate() {
        let id = restored.terminal_groups[at].1.unwrap();
        assert_eq!(editor.document(id).unwrap().name(), name);
    }
}

#[test]
fn terminal_only_split_panes_keep_the_tree_focus_and_each_active_marker() {
    use winc_config::{PaneNode, SessionPane, SessionPanes};
    use winc_editor::panes::PaneId;
    let tree = PaneNode::Split {
        column: true,
        share: 0.3,
        first: Box::new(PaneNode::Pane(0)),
        second: Box::new(PaneNode::Split {
            column: false,
            share: 0.6,
            first: Box::new(PaneNode::Pane(1)),
            second: Box::new(PaneNode::Pane(2)),
        }),
    };
    let mut split_group = editor_group(1, 0, true);
    split_group.tabs = 2;
    split_group.share = 0.4;
    let session = Session {
        panes: Some(SessionPanes {
            tree: tree.clone(),
            panes: vec![
                SessionPane {
                    tabs: Vec::new(),
                    active: None
                };
                3
            ],
            focused: 2,
            expanded: false,
        }),
        terminal: Some(terminal_session(
            vec![
                editor_group(2, 0, true),
                split_group,
                editor_group(0, 0, true),
            ],
            &["bottom", "split", "split-member", "left"],
        )),
        ..Session::default()
    };
    let (editor, restored) = restored_session(&session, &[]);
    assert_eq!(
        editor.documents.len(),
        3,
        "split shells share one editor marker"
    );
    assert_eq!(
        editor.panes.tree,
        crate::app::workspace::panes::pane_tree(&tree)
    );
    assert_eq!(editor.panes.focused, PaneId(2));
    assert_eq!(editor.active().unwrap().name(), "bottom");
    for (pane, name) in [(0, "left"), (1, "split"), (2, "bottom")] {
        let (tabs, active) = editor.pane_tabs(PaneId(pane));
        assert_eq!(tabs.len(), 1);
        assert_eq!(active, Some(tabs[0]));
        assert_eq!(editor.document(tabs[0]).unwrap().name(), name);
    }
    assert_eq!(restored.terminal_groups[1].0, 0.4);
}

#[test]
fn an_inactive_marker_does_not_override_the_active_file_fallback() {
    let session = Session {
        tabs: vec![Tab::File(PathBuf::from("/p/a.rs"))],
        active: Some(0),
        panes: Some(winc_config::SessionPanes {
            tree: winc_config::PaneNode::Pane(0),
            panes: vec![winc_config::SessionPane {
                tabs: vec![0],
                active: None,
            }],
            focused: 0,
            expanded: false,
        }),
        terminal: Some(terminal_session(
            vec![editor_group(0, 0, false)],
            &["terminal"],
        )),
        ..Session::default()
    };
    let (editor, _) = restored_session(&session, &[0]);
    assert_eq!(editor.active().unwrap().name(), "a.rs");
    assert_eq!(editor.tabs()[0].name(), "terminal");
}

#[test]
fn first_edit_goes_to_the_requested_file_in_its_saved_encoding() {
    use winc_backend::fs;
    use winc_config::{PaneNode, SessionPane, SessionPanes};

    let dir = std::env::temp_dir().join(backup::untitled_name());
    fs::create_dir(&dir).unwrap();
    let dir = winc_config::files::canonicalize(&dir).unwrap();
    let (a, b) = (dir.join("a.txt"), dir.join("b.txt"));
    fs::write(&a, "a").unwrap();
    fs::write(&b, "b").unwrap();
    let pane = |i| SessionPane {
        tabs: vec![i],
        active: Some(i),
    };
    let session = Session {
        folder: dir.clone(),
        tabs: vec![Tab::File(a.clone()), Tab::File(b.clone())],
        active: Some(1),
        encodings: vec![(a.clone(), "GBK".to_owned())],
        panes: Some(SessionPanes {
            tree: PaneNode::Split {
                column: false,
                share: 0.5,
                first: Box::new(PaneNode::Pane(0)),
                second: Box::new(PaneNode::Pane(1)),
            },
            panes: vec![pane(0), pane(1)],
            focused: 1,
            expanded: false,
        }),
        ..Session::default()
    };
    let mut editor = Editor::default();
    let args = crate::cli::parse([a.clone(), b.clone()].map(PathBuf::into_os_string)).unwrap();
    crate::open_targets(&mut editor, &args);
    assert!(crate::open_session_folder(&mut editor, &session));
    restore_at_launch(&mut editor, Some(&session), None);
    assert!(editor.documents[1].is_pending());
    let doc = editor.active_mut().unwrap();
    doc.execute(winc_editor::Command::Insert("中".into()), 20, 4);
    doc.save().unwrap();
    let gbk = winc_editor::Encoding::from_key("GBK").unwrap();
    assert_eq!(fs::read(&a).unwrap(), gbk.encode("中a").unwrap());
    assert_eq!(fs::read(&b).unwrap(), b"b");
    fs::remove_all(dir).unwrap();
}
