//! 编辑器状态的测试：标签的打开、移动与关闭，占位标签与尚未读取的标签，书签在改名和重试后的
//! 归属。

use super::*;

#[cfg(unix)]
#[test]
fn documents_under_a_symlinked_folder_follow_a_rename_in_the_tree() {
    let base = crate::test_util::scratch("moved-link");
    std::fs::create_dir_all(base.join("shared/docs")).unwrap();
    std::fs::create_dir_all(base.join("ws")).unwrap();
    std::fs::write(base.join("shared/docs/a.md"), "x").unwrap();
    std::os::unix::fs::symlink(base.join("shared/docs"), base.join("ws/docs")).unwrap();

    // 经文件树打开：树中的路径经过符号链接，文档的路径是链接指向的规范路径。
    let mut editor = Editor::default();
    editor.open(&base.join("ws/docs/a.md"));
    std::fs::rename(base.join("ws/docs/a.md"), base.join("ws/docs/b.md")).unwrap();
    editor.moved(&base.join("ws/docs/a.md"), &base.join("ws/docs/b.md"));

    let real = winc_config::files::canonicalize(base.join("shared/docs/b.md")).unwrap();
    assert_eq!(
        editor.active().unwrap().path.as_deref(),
        Some(real.as_path())
    );

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn moving_a_tab_keeps_the_active_document() {
    let mut editor = Editor::default();
    for _ in 0..4 {
        editor.new_untitled();
    }
    let ids: Vec<_> = editor.documents.iter().map(|d| d.id).collect();
    let order = |e: &Editor| e.documents.iter().map(|d| d.id).collect::<Vec<_>>();

    // 活动标签是第 2 个；把第 0 个移到末尾后，活动标签前移一位，仍指向同一个文档。
    editor.active = Some(2);
    editor.move_document(0, 3);
    assert_eq!(order(&editor), [ids[1], ids[2], ids[3], ids[0]]);
    assert_eq!(editor.active().unwrap().id, ids[2]);

    // 移动活动标签本身。
    editor.move_document(1, 0);
    assert_eq!(order(&editor), [ids[2], ids[1], ids[3], ids[0]]);
    assert_eq!(editor.active().unwrap().id, ids[2]);

    // 目标位置越界时不移动。
    editor.move_document(0, 9);
    assert_eq!(order(&editor), [ids[2], ids[1], ids[3], ids[0]]);
}

#[test]
fn new_untitled_inserts_to_the_right_of_active_tab() {
    let mut editor = Editor::default();
    let new_id = |e: &mut Editor| {
        let i = e.new_untitled();
        e.documents[i].id
    };
    let a = new_id(&mut editor);
    let b = new_id(&mut editor);
    let c = new_id(&mut editor);
    let order = |e: &Editor| e.tabs().iter().map(|d| d.id).collect::<Vec<_>>();
    assert_eq!(order(&editor), [a, b, c]);

    // 活动标签在中间时，新建的未命名标签插到其右侧并成为活动标签。
    editor.active = Some(0);
    let inserted = new_id(&mut editor);
    assert_eq!(editor.active, Some(1));
    assert_eq!(order(&editor), [a, inserted, b, c]);

    // 活动标签已固定时，新建的未命名标签排在固定分组之后，不破坏固定标签分组。
    editor.documents[0].set_pinned(true);
    editor.documents[1].set_pinned(true);
    editor.active = Some(0);
    let after_pinned = new_id(&mut editor);
    assert_eq!(editor.active, Some(2));
    assert_eq!(order(&editor), [a, inserted, after_pinned, b, c]);

    // 活动标签在最右侧时，继续插到末尾。
    editor.active = Some(4);
    let tail = new_id(&mut editor);
    assert_eq!(editor.active, Some(5));
    assert_eq!(order(&editor), [a, inserted, after_pinned, b, c, tail]);
}

/// 输出标签通过独立的文档标识更新，同名页面的修改不能被替换。
#[test]
fn output_refresh_preserves_a_dirty_page_with_the_same_title() {
    let mut editor = Editor::default();
    let title = "Git 输出";
    let index = editor.open_page(title);
    let page = editor.documents[index].id;
    editor.documents[index].history.mark_unsaved();
    assert!(!editor.refresh_output_at(page, title, None, "first"));
    let output = editor.show_output_at(Some(page), title, "second");
    assert_ne!(output, page);
    assert!(editor.refresh_output_at(output, "Git Output", Some("more"), ""));
    assert!(editor.document(page).unwrap().is_dirty());
    assert_eq!(editor.document(page).unwrap().reading, Some(Reading::Page));
}

/// 远端改名和移动目录保留文件身份，另存为及后续保存采用实际写入的位置。
#[cfg(unix)]
#[test]
fn remote_source_follows_moves_and_save_as() {
    use std::os::unix::ffi::OsStrExt;
    let dir = crate::test_util::scratch("remote-source");
    let target = crate::test_util::loopback("remote-source");
    let remote =
        |name: &str| winc_backend::virtual_path(&target, dir.join(name).as_os_str().as_bytes());
    winc_backend::fs::create_dir_all(remote("src")).unwrap();
    winc_backend::fs::write(remote("src/a.py"), b"pass").unwrap();
    let mut editor = Editor::default();
    editor.open(&remote("src/a.py"));
    let (_, inode) = editor.active().unwrap().file_source().unwrap();
    assert!(inode.is_some());
    for (from, to, file) in [
        ("src/a.py", "src/b.py", "src/b.py"),
        ("src", "lib", "lib/b.py"),
    ] {
        winc_backend::fs::rename(remote(from), remote(to)).unwrap();
        editor.moved(&remote(from), &remote(to));
        assert_eq!(
            editor.active().unwrap().file_source(),
            Some((remote(file).as_path(), inode))
        );
    }
    let doc = editor.active_mut().unwrap();
    std::os::unix::fs::symlink("lib", dir.join("alias")).unwrap();
    doc.save_as(remote("alias/c.py")).unwrap();
    assert_eq!(doc.file_source().unwrap().0, remote("lib/c.py"));
    let original = doc.file_source().unwrap().1;
    let owner = std::sync::Arc::new(());
    doc.follow_plugin(1, &owner);
    assert!(crate::document::lsp::followed_under(&remote("alias")));
    assert!(!crate::document::lsp::followed_under(&remote("lib")));
    let moved = rename_at(&remote("alias"), &remote("alias/c.py"), "d.py").unwrap();
    editor.moved_to(&remote("alias/c.py"), &moved);
    let doc = editor.active_mut().unwrap();
    assert_eq!(
        doc.file_source(),
        Some((remote("lib/d.py").as_path(), original))
    );
    drop(owner);
    assert!(!crate::document::lsp::followed_under(&remote("alias")));
    let job = doc.begin_save().unwrap().unwrap();
    doc.finish_save(job.run()).unwrap();
    let written = winc_backend::fs::metadata(remote("lib/d.py"))
        .unwrap()
        .unix
        .unwrap();
    assert_eq!(
        doc.file_source(),
        Some((
            remote("lib/d.py").as_path(),
            Some((written.dev, written.ino))
        ))
    );
    winc_backend::remote::disconnect(&target);
    winc_backend::fs::remove_all(&dir).unwrap();
}

#[test]
fn terminal_tabs_are_not_replaced_by_same_named_tool_output() {
    let mut editor = Editor::default();
    let first = editor.new_terminal("build");
    let terminal = editor.documents[first].id;
    let second = editor.new_terminal("build");
    let other = editor.documents[second].id;
    assert_ne!(terminal, other);

    let output = editor.show_output("build", "compiler output");
    assert_ne!(editor.documents[output].id, terminal);
    assert_ne!(editor.documents[output].id, other);
    let output_id = editor.documents[output].id;
    editor.refresh_output_at(output_id, "build", Some("\nfinished"), "");
    assert_eq!(
        editor.documents[output].text().rope().unwrap().to_string(),
        "compiler output\nfinished"
    );
    assert!(editor.document(terminal).unwrap().terminal);
    assert!(editor.document(other).unwrap().terminal);
    editor.document_mut(terminal).unwrap().make_untitled();
    assert!(!editor.document(terminal).unwrap().edits_text());
    assert!(
        editor
            .document(terminal)
            .unwrap()
            .unwritable_reason()
            .is_some()
    );
}

#[cfg(unix)]
#[test]
fn reopening_a_file_keeps_the_spelling_it_was_opened_through() {
    let dir = crate::test_util::scratch("open-file-link");
    let target = dir.join("a.txt");
    let link = dir.join("b.txt");
    std::fs::write(&target, "x").unwrap();
    std::os::unix::fs::symlink(&target, &link).unwrap();

    let mut editor = Editor::default();
    let index = editor.open_tab(&link);
    assert_eq!(editor.documents[index].path.as_ref(), Some(&target));
    assert_eq!(editor.documents[index].opened_path.as_ref(), Some(&link));
    assert!(editor.load(index));
    assert_eq!(editor.documents[index].path.as_ref(), Some(&target));
    assert_eq!(editor.documents[index].opened_path.as_ref(), Some(&link));
    let id = editor.documents[index].id;

    // 文件内的跳转以文档路径重新打开：仍是同一个标签，选用的写法不变。
    assert_eq!(editor.open_tab(&target), index);
    assert_eq!(editor.documents[index].opened_path.as_ref(), Some(&link));
    assert_eq!(editor.documents[index].id, id);
    assert_eq!(editor.documents.len(), 1);

    // 用户选择了文档路径本身的那一项：改用文档路径；再选链接时改回链接。
    editor.choose_spelling(&target);
    assert_eq!(editor.documents[index].opened_path, None);
    editor.choose_spelling(&link);
    assert_eq!(editor.documents[index].opened_path.as_ref(), Some(&link));
    editor.choose_spelling(&target);
    assert_eq!(editor.open_tab(&link), index);
    assert_eq!(editor.documents[index].opened_path.as_ref(), Some(&link));

    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(unix)]
#[test]
fn renaming_the_link_a_file_was_opened_through_follows_it() {
    let dir = crate::test_util::scratch("moved-file-link");
    let target = dir.join("a.txt");
    std::fs::create_dir_all(dir.join("links")).unwrap();
    let link = dir.join("links/b.txt");
    std::fs::write(&target, "x").unwrap();
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let mut editor = Editor::default();
    let index = editor.open(&link);

    let renamed = dir.join("links/c.txt");
    std::fs::rename(&link, &renamed).unwrap();
    editor.moved(&link, &renamed);
    assert_eq!(editor.documents[index].path.as_ref(), Some(&target));
    assert_eq!(editor.documents[index].opened_path.as_ref(), Some(&renamed));

    // 所在的目录改名：写法位于该目录之下，同样跟随。
    let moved = dir.join("moved");
    std::fs::rename(dir.join("links"), &moved).unwrap();
    editor.moved(&dir.join("links"), &moved);
    assert_eq!(
        editor.documents[index].opened_path,
        Some(moved.join("c.txt"))
    );

    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(unix)]
#[test]
fn saving_as_forgets_the_spelling_a_file_was_opened_through() {
    let dir = crate::test_util::scratch("save-as-file-link");
    let target = dir.join("a.txt");
    let link = dir.join("b.txt");
    std::fs::write(&target, "x").unwrap();
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let mut editor = Editor::default();
    let index = editor.open(&link);

    let copy = dir.join("copy.txt");
    editor.documents[index].save_as(copy.clone()).unwrap();
    assert_eq!(editor.documents[index].path.as_ref(), Some(&copy));
    assert_eq!(editor.documents[index].opened_path, None);

    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn external_reload_switches_between_text_and_binary() {
    let dir = crate::test_util::scratch("reload-text-binary");
    let file = dir.join("secret.yaml");
    std::fs::write(&file, "key: value\n").unwrap();

    let mut doc = Document::open(DocumentId(1), file.clone()).unwrap();
    assert_eq!(doc.unsupported, None);
    assert!(!doc.readonly);

    // 文本被外部替换为二进制内容：切到二进制占位视图。
    std::fs::write(&file, [0u8, 1, 2, 3, 4]).unwrap();
    assert_eq!(doc.sync_with_disk().unwrap(), DiskChange::Reloaded);
    assert_eq!(doc.unsupported, Some(Unsupported::Binary(5)));
    assert!(doc.readonly);
    assert_eq!(winc_core::Lines::end_pos(doc.text()), 0);

    // 二进制内容再次变化（大小改变）：更新占位视图大小。
    std::fs::write(&file, [0u8, 1, 2, 3, 4, 5, 6, 7]).unwrap();
    assert_eq!(doc.sync_with_disk().unwrap(), DiskChange::Reloaded);
    assert_eq!(doc.unsupported, Some(Unsupported::Binary(8)));

    // 外部解密还原回文本：恢复为可编辑文本视图。
    std::fs::write(&file, "key: restored\n").unwrap();
    assert_eq!(doc.sync_with_disk().unwrap(), DiskChange::Reloaded);
    assert_eq!(doc.unsupported, None);
    assert!(!doc.readonly);
    assert_eq!(doc.text().rope().unwrap().to_string(), "key: restored\n");

    // 显式以文本方式打开的二进制文件，在外部改写为新二进制后仍保持文本模式。
    std::fs::write(&file, [0u8, 9, 8]).unwrap();
    let mut as_text = Document::open_binary(DocumentId(2), file.clone()).unwrap();
    assert_eq!(as_text.encoding, Encoding::Binary);
    std::fs::write(&file, [0u8, 7, 6, 5, 4]).unwrap();
    assert_eq!(as_text.sync_with_disk().unwrap(), DiskChange::Reloaded);
    assert_eq!(as_text.unsupported, None);
    assert_eq!(as_text.encoding, Encoding::Binary);

    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn unopenable_files_get_a_placeholder_tab() {
    let dir = crate::test_util::scratch("placeholder");
    let binary = dir.join("a.bin");
    std::fs::write(&binary, [1u8, 0, 2]).unwrap();

    let mut editor = Editor::default();
    let index = editor.open(&binary);
    let doc = &mut editor.documents[index];
    assert_eq!(doc.unsupported, Some(Unsupported::Binary(3)));
    assert_eq!(
        doc.unsupported.as_ref().unwrap().to_string(),
        "二进制文件或不支持的文本编码（3 字节），无法显示预览"
    );
    assert_eq!(winc_core::Lines::end_pos(doc.text()), 0);

    // 占位标签不能保存，原文件不会被空内容覆盖。
    assert!(doc.save().is_err());
    assert_eq!(std::fs::read(&binary).unwrap(), [1, 0, 2]);

    // 以文本方式打开后成为只读的普通文档：标签和 `DocumentId` 不变，`revision` 大于占位标签的。
    let (id, revision) = (doc.id, doc.revision);
    assert!(editor.reopen(index, true) && editor.load(index));
    let doc = &editor.documents[index];
    assert_eq!((doc.id, doc.unsupported.clone()), (id, None));
    assert!(doc.revision > revision);
    assert_eq!(doc.encoding, Encoding::Binary);
    assert!(doc.readonly);

    // 文件不存在：占位标签记录原因；重试仍然失败时原因不变。
    let missing = editor.open(&dir.join("missing.txt"));
    let reason = Some(Unsupported::Unreadable("文件不存在".into()));
    assert_eq!(editor.documents[missing].unsupported, reason);
    // 不存在的文件，路径由规范化后的所在目录与文件名拼成。
    let expected = winc_config::files::canonicalize(&dir)
        .unwrap()
        .join("missing.txt");
    assert_eq!(editor.documents[missing].path, Some(expected));
    assert!(editor.reopen(missing, false) && editor.load(missing));
    assert_eq!(editor.documents[missing].unsupported, reason);

    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn pending_tabs_read_the_file_only_when_loaded() {
    let dir = crate::test_util::scratch("pending");
    let path = canonical_path(&dir).join("a.txt");
    std::fs::write(&path, "a\nb\nc\n").unwrap();
    let marks = Bookmarks::from_lines(vec![1]);

    let mut editor = Editor::default();
    editor.bookmarks.insert(path.clone(), marks.clone());
    let index = editor.open_pending(&path);
    assert_eq!(editor.open_pending(&dir.join(".").join("a.txt")), index);
    assert_eq!(editor.active, None);

    // 尚未读取：文本为空、只读，不能保存，不随磁盘同步，书签仍留在编辑器里。
    let doc = &mut editor.documents[index];
    assert!(doc.is_pending() && doc.readonly);
    assert_eq!(winc_core::Lines::end_pos(doc.text()), 0);
    assert!(doc.save().is_err());
    std::fs::write(&path, "a\nb\nc\nd\n").unwrap();
    assert_eq!(doc.sync_with_disk().unwrap(), DiskChange::Unchanged);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "a\nb\nc\nd\n");
    assert_eq!(editor.all_bookmarks().get(&path), Some(&marks));

    // 读入后是普通文档：标识不变、版本递增，书签移进文档。
    let (id, revision) = (editor.documents[index].id, editor.documents[index].revision);
    assert!(editor.load(index));
    assert!(!editor.load(index));
    let doc = &editor.documents[index];
    assert!(!doc.is_pending() && !doc.readonly);
    assert_eq!((doc.id, winc_core::Lines::line_count(doc.text())), (id, 5));
    assert!(doc.revision > revision);
    assert_eq!(doc.bookmarks(), &marks);

    // 用 `open` 切换到尚未读取的标签时同样读入。
    let other = canonical_path(&dir).join("b.txt");
    std::fs::write(&other, "x").unwrap();
    let pending = editor.open_pending(&other);
    assert_eq!(editor.open(&other), pending);
    assert!(!editor.documents[pending].is_pending());

    std::fs::remove_dir_all(&dir).unwrap();
}

/// 恢复现场时记下选过编码的尚未读取的标签，读取时按该编码解码，读好后仍记着该编码；选 UTF-8 的
/// `.properties` 显示原文的转义。
#[test]
fn pending_tabs_read_with_a_restored_encoding() {
    let dir = crate::test_util::scratch("pending-encoding");
    let gbk = Encoding::Legacy(encoding_rs::GBK);
    let short = dir.join("short.txt");
    std::fs::write(&short, gbk.encode("中文").unwrap()).unwrap();
    let properties = dir.join("app.properties");
    std::fs::write(&properties, "hi=\\u4F60\n").unwrap();

    let mut editor = Editor::default();
    for (path, encoding, text) in [
        (&short, gbk, "中文"),
        (&properties, Encoding::Utf8, "hi=\\u4F60\n"),
    ] {
        let index = editor.open_pending(path);
        editor.documents[index].restore_chosen_encoding(encoding);
        assert!(editor.load(index));
        let doc = &editor.documents[index];
        assert_eq!(
            (doc.encoding, doc.chosen_encoding()),
            (encoding, Some(encoding))
        );
        assert_eq!(doc.text_range(0, usize::MAX).unwrap(), text);
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// 远端文件的十六进制视图不在调用的线程上等待远端：缺的块交给后台读取，取回后唤醒；文件变化后
/// 重新取回。选中的字节交给后台线程读取。
#[cfg(unix)]
#[test]
fn a_remote_hex_view_fetches_blocks_in_the_background() {
    use std::os::unix::ffi::OsStrExt;
    use std::time::Duration;

    let dir = crate::test_util::scratch("hex-remote");
    let local = dir.join("data.bin");
    std::fs::write(&local, b"MZ\x90\x00").unwrap();
    let target = crate::test_util::loopback("hex-remote");
    let far = winc_backend::virtual_path(&target, local.as_os_str().as_bytes());
    let mut editor = Editor::default();
    let index = editor.open(&far);
    assert!(editor.show_hex(index) && editor.load(index));
    let doc = &mut editor.documents[index];
    let (woke, wakes) = std::sync::mpsc::channel();
    doc.hex.as_ref().unwrap().set_wake(move || {
        let _ = woke.send(());
    });
    let fetched = |doc: &Document, expected: &[u8]| {
        let view = doc.hex.as_ref().unwrap();
        assert!(view.bytes(0, 16).is_empty());
        wakes.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(view.bytes(0, 16), expected);
    };
    fetched(doc, b"MZ\x90\x00");

    std::fs::write(&local, b"PK\x03\x04more").unwrap();
    assert!(matches!(
        doc.check_disk(),
        crate::DiskSync::Done(DiskChange::Reloaded)
    ));
    winc_backend::remote::forbid_blocking();
    fetched(doc, b"PK\x03\x04more");

    let view = doc.hex.as_mut().unwrap();
    view.select_all();
    let read = view.fetch_bytes(view.selection()).unwrap();
    let copied = std::thread::spawn(read).join().unwrap().unwrap();
    assert_eq!(copied, b"PK\x03\x04more");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// 命令行给出的不存在的文件打开为新文件：空白、可以编辑、按文件名识别语言、沿用
/// `.editorconfig` 的换行风格，磁盘上没有文件；保存时连同不存在的目录一起建出。
#[test]
fn missing_files_from_the_command_line_open_as_new_files() {
    let base = crate::test_util::scratch("new-file");
    std::fs::write(base.join(".editorconfig"), "[*]\nend_of_line = crlf\n").unwrap();
    let path = canonical_path(&base).join("sub/new.rs");

    let mut editor = Editor::default();
    let index = editor.open_tab_or_new(&path);
    assert!(editor.load(index));
    let doc = &mut editor.documents[index];
    assert!(doc.is_new_file() && doc.unsupported.is_none() && !doc.readonly);
    assert!(!doc.is_dirty() && doc.text().rope().is_some_and(|r| r.len_chars() == 0));
    assert_eq!(doc.highlighter.language().id, "rust");
    assert_eq!(doc.line_ending, winc_core::text::LineEnding::CrLf);
    assert!(!doc.deleted_on_disk() && !path.exists());

    doc.execute(Command::Insert("fn main() {}".into()), 10, 4);
    doc.save().unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "fn main() {}");
    assert!(!editor.documents[index].is_new_file());

    // 其他入口打开不存在的文件仍是说明原因的占位标签。
    let other = editor.open(&base.join("other.txt"));
    assert!(editor.documents[other].unsupported.is_some());
    // 命令行再给出同一个文件时改为新文件。
    let again = editor.open_tab_or_new(&base.join("other.txt"));
    assert_eq!(again, other);
    assert!(editor.load(again) && editor.documents[again].is_new_file());

    let _ = std::fs::remove_dir_all(&base);
}
