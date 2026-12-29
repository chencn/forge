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

    // 首次打开文件页面也会离开当前文本标签。
    let page = dir.join("tool.py");
    std::fs::write(&page, "").unwrap();
    app.plugins = Some(Box::default());
    app.code_fake_start("acme.a", "test");
    app.code_fake_file_page("acme.a", "list", &["*.py"]);
    app.run(Command::Insert("p".into()));
    app.open_path(&page);
    assert!(
        app.plugin_page_file(app.editor.active().unwrap().id)
            .is_some()
    );
    assert!(read(&b).starts_with("zp"));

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
    assert!(app.run_action(winc_keymap::Action::Save));
    assert!(b.exists());

    // 从未保存的新文档不自动保存：该文档没有路径，且自动保存不会弹出「另存为」。
    app.new_file();
    app.run(Command::Insert("new".into()));
    let ids: Vec<DocumentId> = app.editor.documents.iter().map(|d| d.id).collect();
    app.auto_save(&ids);
    assert!(app.editor.active().unwrap().is_dirty());

    let _ = std::fs::remove_dir_all(&dir);
}

/// 同一版本的反复检查不推迟保存，新输入则从最后一次修改重新计时。
#[test]
fn delayed_auto_save_restarts_only_after_a_change() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("note.txt");
    std::fs::write(&path, "").unwrap();
    let mut app = app_with(&path, false);
    app.config.auto_save = Some(winc_config::AutoSave::AfterDelay);
    app.run(Command::Insert("a".into()));
    let now = Instant::now();
    let first = app.auto_save_tick(now).unwrap();
    let later = now + (first - now) / 2;
    assert_eq!(app.auto_save_tick(later), Some(first));
    app.run(Command::Insert("b".into()));
    let second = app.auto_save_tick(later).unwrap();
    assert!(second > first);
    assert_eq!(app.auto_save_tick(first), Some(second));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "");
    assert_eq!(app.auto_save_tick(second), None);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "ab");
    assert_eq!(app.auto_save_tick(second), None);

    // 无法自动保存的文档（如未命名草稿）尝试过一次后不再重复排定；其他文档手动保存回到该集合时
    // 同样取消到期时间。
    app.new_file();
    app.run(Command::Insert("draft".into()));
    let untitled_due = app.auto_save_tick(second).unwrap();
    assert_eq!(app.auto_save_tick(untitled_due), None);
    assert!(app.editor.active().unwrap().is_dirty());
    assert_eq!(app.auto_save_tick(untitled_due + (first - now)), None);

    app.activate_tab(0);
    app.run(Command::Insert("c".into()));
    let after = untitled_due + (first - now);
    assert!(app.auto_save_tick(after).is_some());
    app.save_active();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "abc");
    assert_eq!(app.auto_save_tick(after), None);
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

#[test]
fn ime_replaces_the_selection_only_on_commit() {
    use winit::event::Ime;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("note.txt");
    std::fs::write(&path, "你好，世界").unwrap();
    let mut app = app_with(&path, false);
    app.focus = Focus::Editor;
    app.config.auto_save = Some(winc_config::AutoSave::AfterDelay);
    let selection = Selection::new(5, 3);
    app.editor.active_mut().unwrap().selection = selection;
    let preedit = || Ime::Preedit("zhong".into(), Some((5, 5)));
    app.on_ime(preedit());
    if let Some(due) = app.auto_save_tick(Instant::now()) {
        app.auto_save_tick(due);
    }
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "你好，世界");
    app.on_ime(Ime::Disabled);
    let doc = app.editor.active().unwrap();
    assert!(!doc.is_dirty());
    assert_eq!(doc.selection, selection);

    app.on_ime(preedit());
    app.on_ime(Ime::Preedit(String::new(), None));
    app.on_ime(Ime::Commit("中国".into()));
    assert_eq!(text(&app), "你好，中国");
    app.run(Command::Undo);
    assert_eq!(text(&app), "你好，世界");
}

#[test]
fn modal_alert_suspends_composition_until_dismissed() {
    use winit::event::Ime;
    use winit::keyboard::{Key, NamedKey};

    let mut app = blank_app(false);
    app.new_file();
    app.on_ime(Ime::Preedit("n".into(), Some((1, 1))));
    assert!(app.show_confirm("Discard changes?", "", "Discard", |_| None));
    assert!(!app.takes_text());
    assert!(app.ime.preedit.is_empty());
    app.on_ime(Ime::Commit("你".into()));
    app.alert_key(&Key::Named(NamedKey::Escape), false);
    assert!(app.takes_text());
    app.on_ime(Ime::Commit("好".into()));
    assert_eq!(text(&app), "好");
}

#[test]
fn ime_reveals_the_start_of_an_offscreen_selection() {
    use winit::event::Ime;

    let mut app = blank_app(false);
    app.new_file();
    app.run(Command::Insert("内容\n".repeat(160)));
    app.run(Command::SelectAll);
    assert!(app.editor.active().unwrap().scroll_line > 0.0);
    app.on_ime(Ime::Preedit("zhong".into(), Some((5, 5))));
    paint(&mut app);
    let cursor = app.ime.cursor.unwrap();
    assert!(app.layout.text.contains(cursor.x, cursor.y));
}

#[test]
fn failed_clipboard_writes_keep_the_cut_text() {
    let mut app = blank_app(false);
    app.editor.open_untitled_with("cut", "abc\ndef");
    app.clipboard.unavailable = true;
    app.select(1, 1);
    app.cut_to_line_end();
    assert_eq!(text(&app), "abc\ndef");
    app.select(0, 2);
    app.copy(true);
    assert_eq!(text(&app), "abc\ndef");
    app.editor
        .active_mut()
        .unwrap()
        .set_selections(vec![Selection::new(0, 2), Selection::new(4, 6)], 0);
    app.copy(true);
    assert_eq!(text(&app), "abc\ndef");
}

#[test]
fn copy_writes_syntax_highlighted_html_without_breaking_markdown_paste() {
    let dir = sample_folder("html-copy");
    let rs = dir.join("code.rs");
    std::fs::write(&rs, "fn main() {\n\t// <note>\n\tlet x = 1;\n}\n").unwrap();
    let mut app = blank_app(false);
    app.open_path(&rs);
    app.run(Command::SelectAll);
    app.copy(false);

    let plain = app.clipboard.copied.clone().expect("plain text copied");
    assert_eq!(plain, "fn main() {\n\t// <note>\n\tlet x = 1;\n}\n");
    let html = app.clipboard.copied_html.clone().expect("html copied");
    assert!(html.contains("white-space: pre;"), "{html}");
    assert!(html.contains("<span style=\"color: #"), "{html}");
    assert!(html.contains("&lt;note&gt;"), "{html}");
    assert!(html.contains("font-style: italic;"), "{html}");
    assert!(!html.contains('\t'), "tabs expanded for Word: {html}");

    // 粘贴回 Winc 的 Markdown 文件时不被当成外部富文本网页改写。
    let md = dir.join("notes.md");
    std::fs::write(&md, "").unwrap();
    app.open_path(&md);
    assert!(app.markdown_html_paste(&plain).is_none());
    let _ = std::fs::remove_dir_all(&dir);
}
