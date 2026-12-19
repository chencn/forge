//! 编辑区行为的测试：剪贴板、自动保存、`.editorconfig`、状态栏的缩进与编码、滚动条标记、
//! 书签、CSV 列对齐、自动换行。

use super::*;

#[test]
fn auto_save_writes_on_switching_tabs_and_leaving_the_window() {
    let dir = winc_config::files::canonicalize(sample_folder("auto-save")).unwrap();
    let mut app = app_with(&dir, false);
    let (a, b) = (dir.join("a.txt"), dir.join("short.rs"));
    let read = |path: &Path| std::fs::read_to_string(path).unwrap();
    let original = read(&a);

    // 未开启自动保存：切换标签不保存。
    app.open_path(&a);
    app.run(Command::Insert("x".into()));
    app.open_path(&b);
    assert_eq!(read(&a), original);
    let a_index = app
        .editor
        .documents
        .iter()
        .position(|d| d.path.as_deref() == Some(&*a));

    // 开启自动保存：切换离开时保存，且不在状态栏提示。
    app.config.auto_save = Some(winc_config::AutoSave::OnFocusChange);
    app.status.message = None;
    app.activate_tab(a_index.unwrap());
    app.run(Command::Insert("y".into()));
    app.open_path(&b);
    assert!(read(&a).starts_with("xy"), "{}", read(&a));
    assert!(app.status.message.is_none());
    assert!(
        app.editor
            .documents
            .iter()
            .all(|d| !d.is_dirty() || d.path.as_deref() == Some(&*b))
    );

    // 窗口失去焦点：保存所有有修改的文档。
    app.run(Command::Insert("z".into()));
    let ids: Vec<DocumentId> = app.editor.documents.iter().map(|d| d.id).collect();
    app.auto_save(&ids);
    assert!(read(&b).starts_with('z'));

    // 磁盘文件已被其他程序修改（修改时间设为当前时间之后 5 秒，保证晚于文档记录的时间）：
    // 自动保存不覆盖，留待用户决定。
    app.open_path(&b);
    app.run(Command::Insert("w".into()));
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
    std::fs::write(&b, "theirs\n").unwrap();
    std::fs::File::options()
        .write(true)
        .open(&b)
        .unwrap()
        .set_modified(later)
        .unwrap();
    let ids: Vec<DocumentId> = app.editor.documents.iter().map(|d| d.id).collect();
    app.auto_save(&ids);
    assert_eq!(read(&b), "theirs\n");
    assert!(app.editor.active().unwrap().is_dirty());

    // 磁盘上的文件被其他程序删除后，自动保存不写回文件，只提示一次如何重新创建；再次失去焦点
    // 不再提示。用户手动保存时仍然新建文件。
    std::fs::remove_file(&b).unwrap();
    let ids: Vec<DocumentId> = app.editor.documents.iter().map(|d| d.id).collect();
    app.auto_save(&ids);
    assert!(!b.exists());
    assert!(app.editor.active().unwrap().is_dirty());
    let notice = app.notices.take_text().unwrap();
    assert!(notice.contains("已从磁盘上删除"), "{notice}");
    app.auto_save(&ids);
    assert!(app.notices.is_empty());
    assert!(app.run_action(crate::keymap::Action::Save));
    assert!(b.exists());

    // 从未保存的新文档不自动保存：该文档没有路径，且自动保存不会弹出「另存为」。
    app.new_file();
    app.run(Command::Insert("new".into()));
    let ids: Vec<DocumentId> = app.editor.documents.iter().map(|d| d.id).collect();
    app.auto_save(&ids);
    assert!(app.editor.active().unwrap().is_dirty());

    let _ = std::fs::remove_dir_all(&dir);
}

/// 正在询问要不要保存时不自动保存：否则选「不保存」之前修改已经写入磁盘。
#[test]
fn auto_save_waits_while_the_close_prompt_is_open() {
    use std::time::Instant;
    use winc_config::AutoSave;
    let dir = winc_config::files::canonicalize(sample_folder("auto-save-prompt")).unwrap();
    let mut app = app_with(&dir, false);
    let a = dir.join("a.txt");
    let before = std::fs::read_to_string(&a).unwrap();
    app.config.auto_save = Some(AutoSave::OnFocusChange);
    app.open_path(&a);
    app.focus = Focus::Editor;
    app.run(Command::Insert("x".into()));
    let now = Instant::now();
    app.auto_save_tick(now);
    app.close_tab(0);
    assert!(app.closing_pending());
    app.focus = Focus::Terminal;
    app.auto_save_tick(now);
    assert_eq!(std::fs::read_to_string(&a).unwrap(), before);
    let _ = std::fs::remove_dir_all(&dir);
}

/// 以管理员身份保存之前同样检查外部修改：文件已被其他程序改过时不写，提示冲突。
#[test]
fn saving_as_administrator_keeps_outside_changes() {
    let dir = sample_folder("save-as-admin-conflict");
    let file = dir.join("notes.txt");
    std::fs::write(&file, "old\n").unwrap();
    let mut app = app_with(&file, false);
    let id = app.editor.active().unwrap().id;
    app.run(Command::Insert("mine ".into()));
    std::fs::write(&file, "theirs, and longer\n").unwrap();
    app.save_as_admin(id);
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        "theirs, and longer\n"
    );
    assert!(app.editor.document(id).unwrap().is_dirty());
    let notice = app.notices.text().map(str::to_owned).unwrap_or_default();
    assert!(notice.contains("文件已被其他程序修改"), "{notice}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn other_encodings_can_be_reopened_and_saved_from_the_status_bar() {
    use winc_editor::Encoding;
    use winc_editor::encoding::{CHOICES, label};

    let dir = std::env::temp_dir().join(format!("winc-encoding-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("readme.txt");
    let text = "这是一份用 GBK 写的说明文件，里面都是中文。\n";
    let gbk_encoding = CHOICES
        .iter()
        .find(|(_, label)| label.contains("GBK"))
        .unwrap()
        .0;
    let gbk = gbk_encoding.encode(text).unwrap();
    std::fs::write(&file, &gbk).unwrap();
    let mut app = app_with(&file, false);
    let index = |e: Encoding| CHOICES.iter().position(|(c, _)| *c == e).unwrap();
    let id = app.editor.active().unwrap().id;

    // 检测为简体中文，状态栏显示 GB18030：猜测为 GBK 时按其超集 GB18030 记录，
    // 保存时四字节的字符也能写回；该项可点击。
    paint(&mut app);
    assert_eq!(label(app.editor.active().unwrap().encoding), "GB18030");
    assert!(
        app.hits
            .status
            .iter()
            .any(|&(_, i)| i == StatusItem::Encoding)
    );

    // 按 Big5 重新打开：解码结果与原文不同；再按 GBK 重新打开：恢复原文，且文档可编辑。
    let big5 = CHOICES
        .iter()
        .position(|(_, l)| l.contains("Big5"))
        .unwrap();
    app.run_status_command(MenuCommand::ReopenEncoding(big5), id);
    let doc = app.editor.active().unwrap();
    assert_ne!(doc.text().rope().unwrap().to_string(), text);
    let gbk_index = index(gbk_encoding);
    app.run_status_command(MenuCommand::ReopenEncoding(gbk_index), id);
    let doc = app.editor.active().unwrap();
    assert_eq!(doc.text().rope().unwrap().to_string(), text);
    assert!(!doc.readonly);

    // 文档有未保存的修改时，重新打开需要先确认；测试中没有确认框，因此文档保持不变。
    app.run(Command::Insert("x".into()));
    app.run_status_command(MenuCommand::ReopenEncoding(gbk_index), id);
    assert!(app.editor.active().unwrap().is_dirty());

    // 以 UTF-8 编码保存：立即写入，文件变为 UTF-8。
    app.run_status_command(MenuCommand::SaveEncoding(index(Encoding::Utf8)), id);
    let doc = app.editor.active().unwrap();
    assert_eq!(doc.encoding, Encoding::Utf8);
    assert!(!doc.is_dirty());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), format!("x{text}"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn zero_width_find_advances_after_replace_and_selects_carets() {
    let dir = sample_folder("zero-width-find");
    let path = dir.join("anchors.txt");
    std::fs::write(&path, "test\n1231\nsafas").unwrap();
    let mut app = app_with(&path, false);
    app.open_search(true);
    app.bars.search.query = "$".into();
    app.bars.search.regex = true;
    app.bars.search.replacement = "!".into();
    app.search_changed();
    assert_eq!(app.bars.search.current, Some(0));
    app.find_next(false);
    assert_eq!(app.bars.search.current, Some(1));
    app.find_next(true);
    assert_eq!(app.bars.search.current, Some(0));

    app.replace_current();
    assert_eq!(app.bars.search.current, Some(1));
    assert!(app.select_all_matches());
    let doc = app.editor.active().unwrap();
    assert_eq!(doc.text().substring(0, 100), "test!\n1231\nsafas");
    let (points, _) = doc.selections();
    assert_eq!(points, [5, 10, 16].map(winc_core::Selection::point));
    std::fs::remove_dir_all(&dir).unwrap();
}
