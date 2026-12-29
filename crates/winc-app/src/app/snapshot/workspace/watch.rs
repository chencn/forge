//! 文件监视的测试：外部修改如何反映到文件树、文件表、已打开的文档和搜索结果。

use std::time::{Duration, SystemTime};

use winc_editor::Changes;

use crate::app::workspace::watch::DiskBack;

use super::*;

/// 将 `path` 的修改时间设为当前时间之后 1 秒。
///
/// 测试中写入过快，修改时间可能与打开时相同，无法判断文件被改过。
fn touch_later(path: &Path) {
    let file = std::fs::File::options().write(true).open(path).unwrap();
    file.set_modified(SystemTime::now() + Duration::from_secs(1))
        .unwrap();
}

fn changes(dir: &Path, paths: &[&str]) -> Changes {
    Changes {
        paths: paths.iter().map(|p| dir.join(p)).collect(),
        ..Default::default()
    }
}

fn tree_names(app: &App) -> Vec<String> {
    let ws = app.editor.workspace.as_ref().unwrap();
    ws.rows().iter().map(|e| e.name.clone()).collect()
}

#[test]
fn outside_changes_reach_the_tree_the_index_and_open_files() {
    let dir = sample_folder("watch-outside");
    let dir = winc_config::files::canonicalize(&dir).unwrap();
    let mut app = app_with(&dir, false);
    app.open_path(&dir.join("short.rs"));
    app.open_path(&dir.join("a.txt"));
    app.open_picker();
    app.close_picker();
    let indexed = app.overlays.picker.index.len();

    // 其他程序新建了一个文件；修改了已打开且没有未保存修改的 `short.rs`（直接重新读取）；
    // 修改了已打开且有未保存修改的 `a.txt`（提示冲突，不覆盖）。
    std::fs::write(dir.join("new.rs"), "fn new() {}\n").unwrap();
    std::fs::write(dir.join("short.rs"), "fn changed() {}\n").unwrap();
    touch_later(&dir.join("short.rs"));
    let a = app.editor.active.unwrap();
    app.run(Command::Insert("mine ".into()));
    std::fs::write(dir.join("a.txt"), "theirs\n").unwrap();
    touch_later(&dir.join("a.txt"));
    app.apply_changes(changes(&dir, &["new.rs", "short.rs", "a.txt"]));

    assert!(tree_names(&app).contains(&"new.rs".to_owned()));
    let short = app
        .editor
        .documents
        .iter()
        .find(|d| d.name() == "short.rs")
        .unwrap();
    assert_eq!(
        short.text().rope().unwrap().to_string(),
        "fn changed() {}\n"
    );
    let a = &app.editor.documents[a];
    assert!(a.text().rope().unwrap().to_string().starts_with("mine "));
    assert!(!a.can_save_quietly());
    // 冲突的是当前文档：由冲突卡片提示，不另弹提示条。
    assert_eq!(app.active_conflict().as_deref(), Some("a.txt"));
    assert!(app.notices.is_empty(), "{:?}", app.notices.text());

    // ⌘P 的文件表在后台更新：测试中没有事件循环，需要等待更新完成后手动取回。
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while !app.overlays.picker.index.is_ready() || app.overlays.picker.index.len() == indexed {
        assert!(std::time::Instant::now() < deadline, "⌘P 的文件表没改好");
        std::thread::sleep(Duration::from_millis(5));
        app.picker_indexed();
    }
    assert_eq!(app.overlays.picker.index.len(), indexed + 1);
    assert!(
        app.overlays
            .picker
            .index
            .position_of(&dir.join("new.rs"))
            .is_some()
    );

    // 删除文件后：文件树和文件表中都不再有该文件。
    std::fs::remove_file(dir.join("new.rs")).unwrap();
    app.apply_changes(changes(&dir, &["new.rs"]));
    assert!(!tree_names(&app).contains(&"new.rs".to_owned()));
    while !app.overlays.picker.index.is_ready() || app.overlays.picker.index.len() != indexed {
        assert!(std::time::Instant::now() < deadline, "⌘P 的文件表没改好");
        std::thread::sleep(Duration::from_millis(5));
        app.picker_indexed();
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn no_save_path_overwrites_a_conflict() {
    let dir = sample_folder("watch-no-overwrite");
    let dir = winc_config::files::canonicalize(&dir).unwrap();
    let mut app = app_with(&dir.join("a.txt"), false);
    app.open_path(&dir.join("short.rs"));
    let id = app.editor.documents[0].id;

    // a.txt 有未保存的修改；其他程序修改了该文件，文件监视尚未发出通知。
    app.open_path(&dir.join("a.txt"));
    app.run(Command::Insert("mine ".into()));
    std::fs::write(dir.join("a.txt"), "theirs\n").unwrap();
    touch_later(&dir.join("a.txt"));
    app.open_path(&dir.join("short.rs"));

    // 关闭时选择「保存」与保存时格式化都经过同一个保存入口：不写入，切回 a.txt 等待用户选择。
    assert!(!app.save_document(id, None));
    assert_eq!(
        std::fs::read_to_string(dir.join("a.txt")).unwrap(),
        "theirs\n"
    );
    assert_eq!(app.editor.active().unwrap().id, id);
    assert_eq!(app.active_conflict().as_deref(), Some("a.txt"));

    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn background_rereads_keep_only_the_latest_and_skip_edited_documents() {
    let dir = sample_folder("watch-reread");
    let dir = winc_config::files::canonicalize(&dir).unwrap();
    let mut app = app_with(&dir, false);
    let path = dir.join("short.rs");
    app.open_path(&path);
    let index = app.editor.active.unwrap();
    let id = app.editor.documents[index].id;
    // 按 `sync_documents` 的方式发出一次重新读取，但不立即接收结果：先取得读取的内容，
    // 再按给定的顺序交回。
    let reread = |app: &mut App, text: &str, later: u64| {
        std::fs::write(&path, text).unwrap();
        let file = std::fs::File::options().write(true).open(&path).unwrap();
        file.set_modified(SystemTime::now() + Duration::from_secs(later))
            .unwrap();
        let winc_editor::DiskSync::Reread(reread) = app.editor.documents[index].check_disk() else {
            panic!("干净的文档被改了应该要重读");
        };
        (
            app.disk.rereads.tickets.issue(id),
            DiskBack::Read(reread.read()),
        )
    };
    let text = |app: &App| {
        app.editor.documents[index]
            .text()
            .rope()
            .unwrap()
            .to_string()
    };

    // 文件连续修改两次，先发出的读取后到达：采用后发出的结果，后到达的旧内容不覆盖新内容。
    let (first, old) = reread(&mut app, "fn first() {}\n", 1);
    let (second, new) = reread(&mut app, "fn second() {}\n", 2);
    let sender = app.disk.rereads.results.0.clone();
    sender.send((id, second, new)).unwrap();
    sender.send((id, first, old)).unwrap();
    app.poll_rereads();
    assert_eq!(text(&app), "fn second() {}\n");
    assert!(app.editor.documents[index].can_save_quietly());

    // 读取期间用户修改了文档：不采用读取的内容，改为冲突，用户的修改保留。
    let (third, theirs) = reread(&mut app, "fn theirs() {}\n", 3);
    app.run(Command::Insert("mine ".into()));
    sender.send((id, third, theirs)).unwrap();
    app.poll_rereads();
    assert!(text(&app).starts_with("mine fn second"));
    assert_eq!(app.active_conflict().as_deref(), Some("short.rs"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn keeping_mine_drops_a_disk_version_still_being_read() {
    let dir = sample_folder("watch-keep-mine");
    let dir = winc_config::files::canonicalize(&dir).unwrap();
    let mut app = app_with(&dir, false);
    app.open_path(&dir.join("short.rs"));
    let index = app.editor.active.unwrap();
    let id = app.editor.documents[index].id;
    app.run(Command::Insert("mine ".into()));

    let ticket = app.disk.rereads.reencodes.issue(id);
    let take = app.editor.documents[index].begin_take_disk_version();
    let taken = DiskBack::Taken(take.unwrap().read());
    app.resolve_conflict(crate::app::ConflictAction::KeepMine);
    let sender = app.disk.rereads.results.0.clone();
    sender.send((id, ticket, taken)).unwrap();
    app.poll_rereads();
    let text = app.editor.documents[index].text().rope().unwrap();
    assert!(text.to_string().starts_with("mine "));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn large_files_save_in_the_background_and_skip_their_own_write() {
    let dir = sample_folder("watch-large-save");
    let dir = winc_config::files::canonicalize(&dir).unwrap();
    let path = dir.join("big.log");
    let line = "2026-10-29 ok\n";
    let count = winc_editor::LARGE_FILE as usize / line.len() + 10;
    std::fs::write(&path, line.repeat(count)).unwrap();
    let mut app = app_with(&dir, false);
    app.open_path(&path);
    let index = app.editor.active.unwrap();
    let id = app.editor.documents[index].id;
    assert!(app.editor.documents[index].is_large());

    // ⌘S 在后台保存（测试中没有事件循环，保存就地完成并立即接收结果）。
    app.run(Command::Insert("A".into()));
    app.save_active();
    assert!(!app.saving(id));
    assert!(!app.editor.documents[index].is_dirty());
    let head = std::fs::read(&path).unwrap()[..line.len() + 1].to_vec();
    assert_eq!(head, format!("A{line}").into_bytes());

    // 正在后台保存的文档不随磁盘同步：本程序写出的文件不会被视为外部修改而报告冲突。
    app.run(Command::Insert("B".into()));
    app.disk.saves.running.insert(id);
    touch_later(&path);
    app.apply_changes(changes(&dir, &["big.log"]));
    assert!(app.active_conflict().is_none());
    app.disk.saves.running.remove(&id);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_rescan_picks_up_missed_project_excludes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    std::fs::create_dir(root.join(".winc")).unwrap();
    std::fs::create_dir(root.join("build")).unwrap();
    let mut app = app_with(&root, false);
    let visible = |app: &App| tree_names(app).iter().any(|name| name == "build");
    assert!(visible(&app));
    let config = root.join(".winc/config.json");
    std::fs::write(&config, r#"{"files":{"exclude":["build/"]}}"#).unwrap();
    app.reload_from_disk();
    assert!(!visible(&app));
    std::fs::remove_file(config).unwrap();
    app.apply_changes(changes(&root, &[".winc/config.json"]));
    assert!(visible(&app));
}
