//! `Document` 的测试：状态栏上的缩进与换行风格、打开与保存的编码、磁盘冲突与同步、
//! 末尾追加、大文件的后台保存、列对齐与粘滞滚动的缓存。

#[cfg(unix)]
use super::disk::write_atomic;
use super::*;
use crate::test_util::scratch;

use std::fs;
use std::time::SystemTime;

mod large_encodings;
mod unicode_escapes;

#[cfg(unix)]
#[test]
fn atomic_writes_use_a_fresh_private_temporary_file() {
    use std::os::unix::fs::PermissionsExt;

    let dir = scratch("atomic");
    let path = dir.join(".env");
    fs::write(&path, "old").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();

    // 临时文件新建时只有所有者可读写，写入完成后改为原文件的权限。
    write_atomic(&path, false, true, false, |out| {
        let tmp = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .find(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .unwrap();
        assert_eq!(tmp.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        out.write_all(b"new")
    })
    .unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "new");
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o640
    );
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1, "没有留下临时文件");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn indentation_and_line_endings_chosen_in_the_status_bar() {
    let mut doc = Document::from_text(DocumentId(1), "fn a() {\n    b();\n}\n");
    doc.detected_indent = indent::detect(&doc.text);
    doc.set_language("a.rs");
    assert_eq!(doc.indent(), Indent::Spaces(4));

    // 改用 Tab 缩进：宽度不变，一个 Tab 显示为 4 列；此时修改宽度即修改 Tab 的显示宽度。
    doc.use_indent(true, 8);
    assert_eq!(doc.indent(), Indent::Tabs);
    assert_eq!(doc.tab_width(8), 4);
    doc.set_indent_size(2);
    assert_eq!(doc.indent_size(8), 2);
    doc.detect_indentation();
    assert_eq!(doc.indent(), Indent::Spaces(4));
    assert_eq!(doc.tab_width(8), 8);

    // 转换缩进：文本中的缩进随之转换，一次撤销即可还原。
    doc.convert_indentation(true, 8).unwrap();
    assert_eq!(doc.text_range(0, 100).unwrap(), "fn a() {\n\tb();\n}\n");
    assert_eq!(doc.indent(), Indent::Tabs);
    doc.execute(Command::Undo, 10, 8);
    assert_eq!(doc.text_range(0, 100).unwrap(), "fn a() {\n    b();\n}\n");

    // 转换换行符：撤销后换行风格也恢复。
    doc.change_line_ending(LineEnding::CrLf).unwrap();
    assert_eq!(doc.line_ending, LineEnding::CrLf);
    assert_eq!(
        doc.text_range(0, 100).unwrap(),
        "fn a() {\r\n    b();\r\n}\r\n"
    );
    doc.execute(Command::Undo, 10, 8);
    assert_eq!(doc.line_ending, LineEnding::Lf);
    doc.execute(Command::Redo, 10, 8);
    assert_eq!(doc.line_ending, LineEnding::CrLf);

    // 只读文档不能修改文本，但可以更改之后使用的缩进。
    doc.readonly = true;
    assert!(doc.change_line_ending(LineEnding::Lf).is_err());
    assert!(doc.convert_indentation(false, 8).is_err());
    doc.use_indent(false, 8);
    assert_eq!(doc.indent(), Indent::Spaces(4));
}

#[test]
fn user_indent_defaults_control_spaces_and_width_for_new_documents() {
    let mut editor = crate::Editor::default();
    editor.set_indent_defaults(Some(true), Some(2));
    editor.new_untitled();
    assert_eq!(editor.active().unwrap().indent(), Indent::Spaces(2));
    editor.active_mut().unwrap().execute(Command::Indent, 10, 2);
    assert_eq!(editor.active().unwrap().text_range(0, 10).unwrap(), "  ");

    editor.set_indent_defaults(Some(false), Some(2));
    assert_eq!(editor.active().unwrap().indent(), Indent::Tabs);
    editor.active_mut().unwrap().execute(Command::Indent, 10, 2);
    assert_eq!(editor.active().unwrap().text_range(0, 10).unwrap(), "  \t");

    // 已有文件检测到的缩进仍优先于全局默认设置。
    let mut detected = Document::from_text(DocumentId(9), "fn a() {\n    b();\n    c();\n}\n");
    detected.detect_indentation();
    detected.set_indent_defaults(Some(true), Some(2));
    assert_eq!(detected.indent(), Indent::Spaces(4));
}

#[test]
fn save_round_trip_preserves_bytes() {
    let dir = scratch("save");
    let path = dir.join("a.py");
    let original = "\u{feff}x = 1\r\ny = 2\r\n";
    fs::write(&path, original).unwrap();

    let mut doc = Document::open(DocumentId(1), path.clone()).unwrap();
    assert_eq!(doc.encoding, Encoding::Utf8Bom);
    assert_eq!(doc.line_ending, LineEnding::CrLf);
    assert_eq!(doc.highlighter.language().id, "python");
    assert_eq!(doc.text.rope().unwrap().char(0), 'x');

    doc.save().unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), original);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn rejects_binary_and_marks_invalid_utf8_readonly() {
    let dir = scratch("bin");
    let binary = dir.join("a.bin");
    fs::write(&binary, [0u8, 1, 2, 3]).unwrap();
    assert!(matches!(
        Document::open(DocumentId(1), binary),
        Err(OpenError::Binary(4))
    ));

    // 以文本方式打开：只读，编码记为 `Binary`。
    let forced = Document::open_binary(DocumentId(3), dir.join("a.bin")).unwrap();
    assert_eq!(forced.encoding, Encoding::Binary);
    assert_eq!(
        forced.readonly_reason(),
        Some("二进制文件，已以只读方式打开")
    );

    // UTF-8 中有一个非法字节：仍按 UTF-8 显示，非法字节显示为 U+FFFD，文档只读。
    let damaged = dir.join("b.txt");
    let mut bytes = "中文中文中文中文中文".as_bytes().to_vec();
    bytes.push(0xFF);
    fs::write(&damaged, &bytes).unwrap();
    let doc = Document::open(DocumentId(2), damaged).unwrap();
    assert_eq!(doc.encoding, Encoding::Lossy);
    assert!(doc.readonly);
    assert_eq!(
        doc.text_range(0, usize::MAX).unwrap(),
        "中文中文中文中文中文\u{fffd}"
    );
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn other_encodings_open_edit_and_save_back() {
    let dir = scratch("encodings");

    // GBK：可以识别和编辑，按原编码写回（编码记为 GB18030，与 GBK 使用同一解码器）。
    let path = dir.join("gbk.txt");
    let (bytes, _, _) = encoding_rs::GBK.encode("你好，世界。这是一段用 GBK 写的中文。\n");
    fs::write(&path, &bytes).unwrap();
    let mut doc = Document::open(DocumentId(1), path.clone()).unwrap();
    assert_eq!(doc.encoding, Encoding::Legacy(encoding_rs::GB18030));
    assert!(!doc.readonly);
    doc.selection = Selection::point(0);
    doc.apply(winc_core::edit::replace_selection(
        doc.text.rope().unwrap(),
        Selection::point(0),
        "改：",
        winc_core::EditKind::Other,
    ));
    doc.save().unwrap();
    let (expected, _, _) = encoding_rs::GBK.encode("改：你好，世界。这是一段用 GBK 写的中文。\n");
    assert_eq!(fs::read(&path).unwrap(), expected.as_ref());

    // GB18030 可以表示所有 Unicode 字符：emoji 同样可以保存（用四字节序列表示）。
    doc.apply(winc_core::edit::replace_selection(
        doc.text.rope().unwrap(),
        Selection::point(0),
        "😀",
        winc_core::EditKind::Other,
    ));
    doc.save().unwrap();
    let (expected, _, _) =
        encoding_rs::GB18030.encode("😀改：你好，世界。这是一段用 GBK 写的中文。\n");
    assert_eq!(fs::read(&path).unwrap(), expected.as_ref());

    // Big5 无法表示的字符：不写入，错误信息指出该字符，磁盘文件保持原样。
    let path = dir.join("big5.txt");
    let (bytes, _, _) = encoding_rs::BIG5.encode("繁體中文的檔案，用來測試編碼寫不進去的字。\n");
    fs::write(&path, &bytes).unwrap();
    let mut doc = Document::open(DocumentId(3), path.clone()).unwrap();
    assert_eq!(doc.encoding, Encoding::Legacy(encoding_rs::BIG5));
    doc.apply(winc_core::edit::replace_selection(
        doc.text.rope().unwrap(),
        Selection::point(0),
        "😀",
        winc_core::EditKind::Other,
    ));
    let error = doc.save().unwrap_err().to_string();
    assert!(
        error.contains("「😀」") && error.contains("Big5"),
        "{error}"
    );
    assert_eq!(fs::read(&path).unwrap(), bytes.as_ref());
    assert!(doc.is_dirty());

    // 带 BOM 的 UTF-16：不视为二进制文件，可以编辑，写回时仍用 UTF-16。
    let path = dir.join("utf16.txt");
    let mut bytes = vec![0xFF, 0xFE];
    for unit in "Hello 中文\r\n".encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    fs::write(&path, &bytes).unwrap();
    let mut doc = Document::open(DocumentId(2), path.clone()).unwrap();
    assert_eq!(doc.encoding, Encoding::Utf16Le);
    assert_eq!(doc.text_range(0, usize::MAX).unwrap(), "Hello 中文\r\n");
    assert_eq!(doc.line_ending, LineEnding::CrLf);
    doc.save().unwrap();
    assert_eq!(fs::read(&path).unwrap(), bytes);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn switching_to_utf16_uses_a_bom() {
    let dir = scratch("utf16-selection");
    let path = dir.join("text.txt");
    fs::write(&path, "Hello 中文\n").unwrap();
    let mut doc = Document::open(DocumentId(1), path.clone()).unwrap();
    assert!(doc.set_save_encoding(Encoding::Utf16Le));
    doc.save().unwrap();
    let bytes = fs::read(&path).unwrap();
    assert!(bytes.starts_with(&[0xff, 0xfe]));
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_file_deleted_on_disk_is_not_saved_quietly() {
    let dir = scratch("deleted");
    let path = dir.join("a.txt");
    fs::write(&path, "one\n").unwrap();
    let mut doc = Document::open(DocumentId(1), path.clone()).unwrap();
    assert!(!doc.deleted_on_disk() && !doc.is_deleted_on_disk() && doc.can_save_quietly());

    // 其他程序删除了文件：不视为修改，文档保留；自动保存不写入，用户手动保存时重新创建。
    fs::remove_file(&path).unwrap();
    assert_eq!(doc.sync_with_disk().unwrap(), DiskChange::Unchanged);
    assert!(doc.deleted_on_disk() && doc.is_deleted_on_disk() && !doc.can_save_quietly());
    assert!(!doc.check_overwrite());
    doc.save().unwrap();
    assert!(path.exists());
    assert!(!doc.deleted_on_disk() && !doc.is_deleted_on_disk() && doc.can_save_quietly());
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn conflicts_can_take_the_disk_version_or_keep_mine() {
    let dir = scratch("conflict-choice");
    let path = dir.join("a.py");
    fs::write(&path, "one\ntwo\nthree\n").unwrap();
    let touch = |text: &str, secs: u64| {
        fs::write(&path, text).unwrap();
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(SystemTime::now() + std::time::Duration::from_secs(secs))
            .unwrap();
    };
    let mut doc = Document::open(DocumentId(1), path.clone()).unwrap();
    let edit = |doc: &mut Document, at: usize, text: &str| {
        doc.apply(winc_core::edit::replace_selection(
            doc.text.rope().unwrap(),
            Selection::point(at),
            text,
            winc_core::EditKind::Other,
        ));
    };

    // 有一处未保存的修改时，磁盘上的文件被其他程序修改：保存前检测到变化并标记为冲突。
    edit(&mut doc, 4, "TWO ");
    doc.selection = Selection::point(12);
    touch("one\ntwo\nthree\nfour\n", 5);
    assert!(!doc.in_conflict());
    assert!(doc.check_overwrite());
    assert!(doc.in_conflict());
    assert_eq!(
        crate::saved_text(&path, doc.encoding).unwrap(),
        "one\ntwo\nthree\nfour\n"
    );

    // 后台读取期间文档又被编辑：读取结果与文档不再对应，不替换内容，冲突仍然保留。
    let take = doc.begin_take_disk_version().unwrap();
    edit(&mut doc, 0, "x");
    assert_eq!(doc.finish_take_disk_version(take.read()).unwrap(), None);
    assert!(doc.in_conflict());
    doc.execute(Command::Undo, 10, 4);
    doc.selection = Selection::point(12);

    // 采用磁盘上的版本：内容被替换，没有未保存的修改，光标仍在 three 上；⌘Z 恢复本地的修改。
    assert!(doc.take_disk_version().unwrap());
    assert!(!doc.in_conflict() && !doc.is_dirty());
    assert_eq!(
        doc.text_range(0, usize::MAX).unwrap(),
        "one\ntwo\nthree\nfour\n"
    );
    assert_eq!(doc.selection.head, 8);
    assert!(doc.can_save_quietly());
    doc.execute(Command::Undo, 10, 4);
    assert_eq!(
        doc.text_range(0, usize::MAX).unwrap(),
        "one\nTWO two\nthree\n"
    );
    assert!(doc.is_dirty());

    // 再次冲突时保留本地版本：冲突解除，之后的保存覆盖磁盘内容。
    touch("changed again\n", 10);
    assert_eq!(doc.sync_with_disk().unwrap(), DiskChange::Conflict);
    doc.keep_mine();
    assert!(!doc.in_conflict() && doc.is_dirty());
    assert!(doc.can_save_quietly());
    assert!(!doc.check_overwrite());
    doc.save().unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "one\nTWO two\nthree\n");
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn tidying_keeps_every_cursor_and_its_line() {
    let dir = scratch("tidy-cursors");
    fs::write(
        dir.join(".editorconfig"),
        "root = true\n[*]\ntrim_trailing_whitespace = true\n",
    )
    .unwrap();
    let path = dir.join("a.py");
    fs::write(&path, "a = \nb = \nc = \n").unwrap();
    let mut doc = Document::open(DocumentId(1), path).unwrap();
    let cursors = vec![Selection::point(4), Selection::point(14)];
    doc.set_selections(cursors.clone(), 1);

    // 自动保存：两个光标所在的行都保留行尾空白，只清理中间一行；两个光标都保留。
    assert!(doc.tidy_for_save(None, true, Default::default()));
    assert_eq!(doc.text_range(0, 100).unwrap(), "a = \nb =\nc = \n");
    assert_eq!(
        doc.selections(),
        (vec![Selection::point(4), Selection::point(13)], 1)
    );
    doc.execute(Command::Undo, 10, 4);
    assert_eq!(doc.text_range(0, 100).unwrap(), "a = \nb = \nc = \n");
    assert_eq!(doc.selections(), (cursors, 1));

    // 手动保存：全部清理，光标随之移动。
    assert!(doc.tidy_for_save(None, false, Default::default()));
    assert_eq!(doc.text_range(0, 100).unwrap(), "a =\nb =\nc =\n");
    assert_eq!(
        doc.selections(),
        (vec![Selection::point(3), Selection::point(11)], 1)
    );
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_failed_save_as_keeps_the_old_path() {
    let dir = scratch("save-as-fails");
    let path = dir.join("gbk.txt");
    fs::write(&path, b"\xC4\xE3\xBA\xC3\n").unwrap();
    let mut doc = Document::open(DocumentId(1), path.clone()).unwrap();
    doc.reopen_with_encoding(Encoding::Legacy(encoding_rs::GB18030))
        .unwrap();
    doc.set_save_encoding(Encoding::Legacy(encoding_rs::GBK));
    doc.apply(winc_core::edit::replace_selection(
        doc.text.rope().unwrap(),
        Selection::point(0),
        "😀",
        winc_core::EditKind::Other,
    ));

    // GBK 无法表示 emoji：另存为失败，文档仍对应原来的文件，新文件没有创建。
    let target = dir.join("copy.md");
    assert!(doc.save_as(target.clone()).is_err());
    assert_eq!(doc.path.as_deref(), Some(path.as_path()));
    assert_eq!(doc.highlighter.language().id, "text");
    assert!(!target.exists());
    assert!(doc.is_dirty());
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn taking_a_damaged_disk_version_makes_the_document_read_only() {
    let dir = scratch("take-damaged");
    let path = dir.join("gbk.txt");
    // 按 GBK 打开的文件，未保存的修改与其他程序写入的内容冲突。
    fs::write(&path, b"\xC4\xE3\xBA\xC3\n").unwrap();
    let mut doc = Document::open(DocumentId(1), path.clone()).unwrap();
    doc.reopen_with_encoding(Encoding::Legacy(encoding_rs::GBK))
        .unwrap();
    doc.apply(winc_core::edit::replace_selection(
        doc.text.rope().unwrap(),
        Selection::point(0),
        "mine ",
        winc_core::EditKind::Other,
    ));
    // 写入的内容含 GBK 无法解码的字节：采用磁盘版本后文档必须只读，否则保存会把这些字节
    // 改写为替换字符。
    let damaged = b"\xC4\xE3\x81\x20\n";
    fs::write(&path, damaged).unwrap();
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(SystemTime::now() + std::time::Duration::from_secs(5))
        .unwrap();
    assert_eq!(doc.sync_with_disk().unwrap(), DiskChange::Conflict);
    assert!(!doc.take_disk_version().unwrap(), "整个重读，不能撤回");
    assert_eq!(doc.encoding, Encoding::Lossy);
    assert!(doc.readonly && !doc.is_dirty() && !doc.in_conflict());
    assert!(doc.save().is_err());
    assert_eq!(fs::read(&path).unwrap(), damaged);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn changes_within_the_same_timestamp_are_still_noticed() {
    let dir = scratch("same-mtime");
    let path = dir.join("a.txt");
    fs::write(&path, "one\n").unwrap();
    let mut doc = Document::open(DocumentId(1), path.clone()).unwrap();
    let known = doc.disk_mtime().unwrap();
    let known = std::time::UNIX_EPOCH + std::time::Duration::new(known.secs as u64, known.nanos);

    // 时间只精确到秒的文件系统：其他程序在同一秒内改写，修改时间没有变化而大小改变了。
    let rewrite = |text: &str| {
        fs::write(&path, text).unwrap();
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(known)
            .unwrap();
    };
    rewrite("one two\n");
    assert!(!doc.can_save_quietly());
    assert_eq!(doc.sync_with_disk().unwrap(), DiskChange::Reloaded);
    assert_eq!(doc.text_range(0, usize::MAX).unwrap(), "one two\n");

    // 有未保存的修改时同样视为冲突，按 ⌘S 之前也能检测到。
    doc.apply(winc_core::edit::replace_selection(
        doc.text.rope().unwrap(),
        Selection::point(0),
        "x",
        winc_core::EditKind::Other,
    ));
    rewrite("theirs\n");
    assert!(doc.check_overwrite());
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn growing_files_only_read_what_was_added() {
    use std::io::Write as _;

    let dir = scratch("append");
    let path = dir.join("app.log");
    fs::write(&path, "\u{feff}第一行\n").unwrap();
    let mut doc = Document::open(DocumentId(1), path.clone()).unwrap();
    doc.selection = Selection::point(2);
    let later = |n: u64| SystemTime::now() + std::time::Duration::from_secs(5 * n);
    let append = |text: &[u8], n: u64| {
        let mut file = fs::File::options().append(true).open(&path).unwrap();
        file.write_all(text).unwrap();
        file.set_modified(later(n)).unwrap();
    };

    // 末尾追加了两行：追加到文档末尾，光标不动，文档仍是未修改状态。
    append("第二行\nthird\n".as_bytes(), 1);
    assert_eq!(doc.sync_with_disk().unwrap(), DiskChange::Appended);
    assert_eq!(
        doc.text_range(0, usize::MAX).unwrap(),
        "第一行\n第二行\nthird\n"
    );
    assert_eq!(doc.selection, Selection::point(2));
    assert!(!doc.is_dirty());

    // 写入未完成，最后一个字符只写入了第一个字节：先追加之前完整的部分，写入完成后再追加其余部分。
    append(&"4 四".as_bytes()[..3], 2);
    assert_eq!(doc.sync_with_disk().unwrap(), DiskChange::Appended);
    assert!(
        doc.text_range(0, usize::MAX)
            .unwrap()
            .ends_with("third\n4 ")
    );
    append(&"4 四".as_bytes()[3..], 3);
    assert_eq!(doc.sync_with_disk().unwrap(), DiskChange::Appended);
    assert!(
        doc.text_range(0, usize::MAX)
            .unwrap()
            .ends_with("third\n4 四")
    );
    assert!(!doc.readonly);

    // 末尾之前的内容被修改（不只是末尾追加）：整个重新读取。
    fs::write(&path, "换掉了\n还多了一行\n很多字\n").unwrap();
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(later(4))
        .unwrap();
    assert_eq!(doc.sync_with_disk().unwrap(), DiskChange::Reloaded);
    assert_eq!(
        doc.text_range(0, usize::MAX).unwrap(),
        "换掉了\n还多了一行\n很多字\n"
    );

    // 保存之后，从保存时的文件末尾继续追加。
    doc.save().unwrap();
    append(b"after save\n", 5);
    assert_eq!(doc.sync_with_disk().unwrap(), DiskChange::Appended);
    assert!(
        doc.text_range(0, usize::MAX)
            .unwrap()
            .ends_with("很多字\nafter save\n")
    );
    fs::remove_dir_all(&dir).unwrap();
}

/// 文件被重命名替换且新内容只是在原内容后追加时，文档记录的文件来源随之更新。
#[cfg(unix)]
#[test]
fn appended_replacement_file_updates_the_recorded_source() {
    use std::os::unix::fs::MetadataExt;

    let dir = scratch("append-replaced");
    let path = dir.join("a.txt");
    fs::write(&path, "first\n").unwrap();
    let mut doc = Document::open(DocumentId(1), path.clone()).unwrap();
    let temporary = dir.join("a.txt.tmp");
    fs::write(&temporary, "first\nsecond\n").unwrap();
    fs::File::options()
        .write(true)
        .open(&temporary)
        .unwrap()
        .set_modified(SystemTime::now() + std::time::Duration::from_secs(5))
        .unwrap();
    fs::rename(&temporary, &path).unwrap();
    assert_eq!(doc.sync_with_disk().unwrap(), DiskChange::Appended);
    assert_eq!(doc.text_range(0, usize::MAX).unwrap(), "first\nsecond\n");
    let current = fs::metadata(&path).unwrap();
    assert_eq!(
        doc.file_source(),
        Some((path.as_path(), Some((current.dev(), current.ino()))))
    );
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn large_file_refuses_to_save_after_external_change() {
    let dir = scratch("large-ext");
    let path = dir.join("big.log");
    fs::write(&path, "x".repeat(LARGE_FILE as usize + 1)).unwrap();

    let mut doc = Document::open(DocumentId(1), path.clone()).unwrap();
    doc.execute(Command::Insert("a".into()), 10, 4);
    fs::write(&path, "changed").unwrap();
    assert!(doc.save().is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), "changed");
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_background_save_does_not_mark_a_later_conversion_as_saved() {
    use winc_backend::fs;

    let dir = scratch("save-conversion");
    let path = dir.join("lines.txt");
    fs::write(&path, "a\nb\n").unwrap();
    let mut doc = Document::open(DocumentId(1), path.clone()).unwrap();
    let file = fs::open(&path, 0).unwrap().into_handle();
    doc.text = Content::Large(Box::new(LargeText::open(file).unwrap()));
    let job = doc.begin_save().unwrap().unwrap();
    let converted = doc
        .large_format_source()
        .unwrap()
        .convert_line_endings(LineEnding::CrLf, &Default::default())
        .unwrap()
        .unwrap();
    assert!(doc.apply_formatted_large(doc.revision, converted, LineEnding::CrLf));
    doc.finish_save(job.run()).unwrap();
    assert!(doc.is_dirty());
    fs::remove_all(&dir).unwrap();
}

#[test]
fn large_files_save_in_the_background_while_editing() {
    let dir = scratch("large-background");
    let path = dir.join("big.log");
    let line = "2026-10-29 ok\n";
    let count = LARGE_FILE as usize / line.len() + 10;
    fs::write(&path, line.repeat(count)).unwrap();
    let mut doc = Document::open(DocumentId(1), path.clone()).unwrap();
    assert!(doc.is_large());
    // 普通文件不经过后台：返回 `None`，调用方按正常流程保存。
    let small = dir.join("small.txt");
    fs::write(&small, "x").unwrap();
    let mut plain = Document::open(DocumentId(2), small).unwrap();
    assert!(plain.begin_save().unwrap().is_none());

    // 修改一处后发起保存，写入期间再修改一处。
    doc.selection = Selection::point(0);
    doc.execute(Command::Insert("A".into()), 10, 4);
    let job = doc.begin_save().unwrap().unwrap();
    doc.execute(Command::Insert("B".into()), 10, 4);
    let saved = job.run();
    doc.finish_save(saved).unwrap();

    // 磁盘上是发起保存时的内容；文档保留两处修改，仍为未保存状态，
    // 撤销到发起保存时的状态后视为已保存。
    let disk = fs::read_to_string(&path).unwrap();
    assert!(disk.starts_with(&format!("A{line}")));
    assert_eq!(
        doc.text().line_content(0).slice(),
        format!("AB{}", line.trim_end())
    );
    assert!(doc.is_dirty() && doc.can_save_quietly());
    doc.execute(Command::Undo, 10, 4);
    assert!(!doc.is_dirty());
    doc.execute(Command::Redo, 10, 4);

    // 被替换的原文件仍处于打开状态，文档仍可读取、可再次保存；写入期间没有新的修改时，
    // 保存完成后即为已保存状态。
    assert_eq!(doc.text().line_content(count).slice(), "");
    let job = doc.begin_save().unwrap().unwrap();
    doc.finish_save(job.run()).unwrap();
    assert!(!doc.is_dirty() && doc.is_large());
    let disk = fs::read_to_string(&path).unwrap();
    assert!(disk.starts_with(&format!("AB{line}")));
    assert_eq!(disk.len(), line.len() * count + 2);

    // 写入期间文档的路径改变：新路径上没有保存，返回错误，文档仍有未保存的修改。
    doc.execute(Command::Insert("C".into()), 10, 4);
    let job = doc.begin_save().unwrap().unwrap();
    doc.moved_to(dir.join("moved.log"));
    assert!(doc.finish_save(job.run()).is_err());
    assert!(doc.is_dirty());

    let _ = fs::remove_dir_all(&dir);
}

/// 回归：改名替换后文件的属组变为当前用户的默认组；当前用户只属于一个组时跳过该测试。
#[cfg(unix)]
#[test]
fn saving_keeps_the_group() {
    use std::os::unix::fs::MetadataExt;
    let dir = scratch("group");
    let path = dir.join("shared.txt");
    fs::write(&path, "old\n").unwrap();
    let current = fs::metadata(&path).unwrap().gid();
    let groups = std::process::Command::new("id").arg("-G").output().unwrap();
    let other = String::from_utf8_lossy(&groups.stdout)
        .split_whitespace()
        .filter_map(|g| g.parse::<u32>().ok())
        .find(|&g| g != current);
    let Some(other) = other else {
        fs::remove_dir_all(&dir).unwrap();
        return;
    };
    std::os::unix::fs::chown(&path, None, Some(other)).unwrap();

    let mut doc = Document::open(DocumentId(1), path.clone()).unwrap();
    doc.execute(Command::Insert("new ".into()), 10, 4);
    doc.save().unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "new old\n");
    assert_eq!(fs::metadata(&path).unwrap().gid(), other);
    fs::remove_dir_all(&dir).unwrap();
}

/// 远端的大文件复制到本机后按需读取：读取都在本机的副本上进行，断开连接、不允许等待远端的
/// 线程（界面线程）上同样读得到（回归 #830：曾显示为只有行号的空白）。远端的文件只在末尾追加
/// 时只取回追加的部分；编辑后保存写回远端，再次保存不把自己写入的修改当作原文被改写。
#[cfg(unix)]
#[test]
fn a_large_remote_file_reads_from_a_local_copy() {
    use std::io::Write as _;
    use std::os::unix::ffi::OsStrExt;

    let dir = scratch("remote-large");
    let local = dir.join("events.jsonl");
    let line = "{\"event\":\"中文\"}\n";
    let count = LARGE_FILE as usize / line.len() + 1;
    fs::write(&local, line.repeat(count)).unwrap();
    let target = crate::test_util::loopback("document-remote-large");
    let far = winc_backend::virtual_path(&target, local.as_os_str().as_bytes());

    let mut doc = Document::open(DocumentId(1), far).unwrap();
    assert!(doc.is_large() && !doc.readonly);
    assert_eq!(doc.text().line_count(), count + 1);

    let mut file = fs::File::options().append(true).open(&local).unwrap();
    file.write_all("尾部\n".as_bytes()).unwrap();
    file.set_modified(SystemTime::now() + std::time::Duration::from_secs(5))
        .unwrap();
    assert_eq!(doc.sync_with_disk().unwrap(), DiskChange::Appended);
    assert_eq!(doc.text().line_content(count).slice(), "尾部");

    for round in ["x", "y"] {
        doc.selection = Selection::point(0);
        doc.execute(Command::Insert(round.into()), 10, 4);
        doc.save().unwrap();
        assert!(!doc.is_dirty(), "{round}");
    }
    // 副本分块并行取回，写回的内容逐字节与原文相同。
    let saved = fs::read_to_string(&local).unwrap();
    assert!(saved == format!("yx{}尾部\n", line.repeat(count)));

    // 远端的文件被其他程序修改后，后台保存不覆盖它，文档标记为冲突。
    doc.execute(Command::Insert("z".into()), 10, 4);
    fs::write(&local, "theirs\n").unwrap();
    let job = doc.begin_save().unwrap().unwrap();
    assert!(doc.finish_save(job.run()).is_err());
    assert!(doc.is_dirty() && doc.in_conflict());
    assert_eq!(fs::read_to_string(&local).unwrap(), "theirs\n");

    winc_backend::remote::disconnect(&target);
    winc_backend::remote::forbid_blocking();
    assert_eq!(doc.text().line_content(count - 1).slice(), line.trim_end());
    fs::remove_dir_all(&dir).unwrap();
}

/// 远端主机上的文档：打开、编辑、保存和外部修改的检测都经连接进行，行为与本机的文档相同。
#[cfg(unix)]
#[test]
fn a_document_on_a_remote_host_opens_saves_and_notices_changes() {
    use std::os::unix::ffi::OsStrExt;

    let dir = scratch("remote");
    let local = dir.join("notes.py");
    fs::write(&local, "\u{feff}x = 1\r\ny = 2\r\n").unwrap();
    let target = crate::test_util::loopback("document-remote");
    let far = winc_backend::virtual_path(&target, local.as_os_str().as_bytes());

    let mut doc = Document::open(DocumentId(1), far.clone()).unwrap();
    assert_eq!(doc.encoding, Encoding::Utf8Bom);
    assert_eq!(doc.line_ending, LineEnding::CrLf);
    assert_eq!(doc.highlighter.language().id, "python");
    assert_eq!(doc.name(), "notes.py");
    assert!(!doc.readonly && !doc.is_dirty());

    // 编辑后保存：按原来的编码和换行写回远端，记录的磁盘状态是写入后的状态。
    doc.apply(winc_core::edit::replace_selection(
        doc.text.rope().unwrap(),
        Selection::point(0),
        "# 改\r\n",
        winc_core::EditKind::Other,
    ));
    assert!(doc.is_dirty());
    doc.save().unwrap();
    assert_eq!(
        fs::read_to_string(&local).unwrap(),
        "\u{feff}# 改\r\nx = 1\r\ny = 2\r\n"
    );
    assert!(!doc.is_dirty() && !doc.check_overwrite());
    assert_eq!(doc.sync_with_disk().unwrap(), DiskChange::Unchanged);

    // 其他程序修改了远端的文件：没有未保存的修改时重新读取。
    fs::write(&local, "print('agent')\n").unwrap();
    let later = SystemTime::now() + std::time::Duration::from_secs(5);
    fs::File::options()
        .write(true)
        .open(&local)
        .unwrap()
        .set_modified(later)
        .unwrap();
    assert_eq!(doc.sync_with_disk().unwrap(), DiskChange::Reloaded);
    assert_eq!(doc.text.rope().unwrap().to_string(), "print('agent')\n");

    // 后台保存：远端的文档总能发起，写出前确认远端的文件没有被其他程序修改。
    doc.apply(winc_core::edit::replace_selection(
        doc.text.rope().unwrap(),
        Selection::point(0),
        "# bg\n",
        winc_core::EditKind::Other,
    ));
    let job = doc.begin_save().unwrap().unwrap();
    doc.finish_save(job.run()).unwrap();
    assert!(!doc.is_dirty() && !doc.in_conflict());
    assert_eq!(
        fs::read_to_string(&local).unwrap(),
        "# bg\nprint('agent')\n"
    );
    doc.apply(winc_core::edit::replace_selection(
        doc.text.rope().unwrap(),
        Selection::point(0),
        "# mine\n",
        winc_core::EditKind::Other,
    ));
    fs::write(&local, "theirs, and longer than before\n").unwrap();
    let job = doc.begin_save().unwrap().unwrap();
    assert!(doc.finish_save(job.run()).is_err());
    assert!(doc.is_dirty() && doc.in_conflict());
    assert_eq!(
        fs::read_to_string(&local).unwrap(),
        "theirs, and longer than before\n"
    );

    // 连接断开：文件不算被删除，保存报错，文档的内容保留。
    winc_backend::remote::disconnect(&target);
    assert!(!doc.deleted_on_disk());
    assert!(doc.save().is_err());
    assert_eq!(
        doc.text.rope().unwrap().to_string(),
        "# mine\n# bg\nprint('agent')\n"
    );
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn restoring_an_untitled_backup_keeps_an_empty_baseline() {
    let mut doc = Document::empty(DocumentId(1));
    assert_eq!(
        doc.restore_draft("草稿", Selection::default(), false),
        Some(false)
    );
    assert!(doc.is_dirty());
    // 刚恢复的未命名文档没有磁盘基线，撤销不应清空内容。
    doc.execute(Command::Undo, 10, 4);
    assert_eq!(doc.text().rope().unwrap().to_string(), "草稿");
    assert!(doc.is_dirty());
    doc.execute(Command::SelectAll, 10, 4);
    doc.execute(Command::Backspace { word: false }, 10, 4);
    assert!(!doc.is_dirty());

    let mut output = Document::output(DocumentId(2), "输出", "");
    output.append_output("草稿");
    output.make_untitled();
    output.execute(Command::SelectAll, 10, 4);
    output.execute(Command::Backspace { word: false }, 10, 4);
    assert!(output.is_dirty());
}

/// 大文件全选后粘贴、删除超过一次编辑的上限：不读出删去的文字，按整体替换执行，撤销、重做和
/// 未保存的标记照常。
#[test]
fn oversized_edits_of_a_large_file_can_be_undone() {
    let dir = scratch("large-replace");
    let path = dir.join("big.log");
    let content = "x\n".repeat(EDIT_LIMIT as usize / 2 + 1);
    fs::write(&path, &content).unwrap();
    let mut doc = Document::open(DocumentId(1), path).unwrap();
    let all = Selection::new(0, content.len());
    doc.execute(Command::SelectAll, 10, 4);
    doc.execute(Command::Paste("new\n".into()), 10, 4);
    assert_eq!(doc.text_range(0, usize::MAX).unwrap(), "new\n");
    assert_eq!(doc.selection, Selection::point(4));
    assert!(doc.is_dirty());
    doc.execute(Command::Undo, 10, 4);
    assert_eq!((doc.text().end_pos(), doc.selection), (content.len(), all));
    assert!(!doc.is_dirty());
    doc.execute(Command::Redo, 10, 4);
    assert_eq!(doc.text_range(0, usize::MAX).unwrap(), "new\n");

    // 之后的普通编辑照常撤销，撤到底回到原文；再全选删除也能撤回。
    doc.execute(Command::Insert("a".into()), 10, 4);
    doc.execute(Command::Undo, 10, 4);
    doc.execute(Command::Undo, 10, 4);
    assert_eq!(doc.text().end_pos(), content.len());
    doc.execute(Command::SelectAll, 10, 4);
    doc.execute(Command::Backspace { word: false }, 10, 4);
    assert_eq!(doc.text().end_pos(), 0);
    doc.execute(Command::Undo, 10, 4);
    assert_eq!(doc.text().end_pos(), content.len());
    fs::remove_dir_all(&dir).unwrap();
}

/// 联动范围内的输入与粘贴同步到另一处，连续键入合并为一次撤销且撤销后不残留多光标。
#[test]
fn linked_edit_mirrors_and_undoes_together() {
    let mut doc = Document::from_text(DocumentId(1), "<div>a</div>\n");
    doc.set_selections(vec![winc_core::Selection::point(4)], 0);
    assert!(doc.set_linked(vec![1..4, 8..11], Some("[a-z]+")));
    doc.execute(Command::Insert("x".into()), 10, 4);
    doc.execute(Command::Insert("y".into()), 10, 4);
    doc.execute(Command::Insert("w".into()), 10, 4);
    assert_eq!(
        doc.text().rope().unwrap().to_string(),
        "<divxyw>a</divxyw>\n"
    );
    assert_eq!(doc.linked_ranges(), [1..7, 11..17]);
    assert!(!doc.has_cursors());
    doc.execute(Command::Paste("z".into()), 10, 4);
    assert_eq!(
        doc.text().rope().unwrap().to_string(),
        "<divxywz>a</divxywz>\n"
    );
    assert!(!doc.has_cursors());
    doc.execute(Command::Undo, 10, 4);
    assert_eq!(
        doc.text().rope().unwrap().to_string(),
        "<divxyw>a</divxyw>\n"
    );
    assert!(!doc.has_cursors());
    doc.execute(Command::Undo, 10, 4);
    assert_eq!(doc.text().rope().unwrap().to_string(), "<div>a</div>\n");
    assert!(!doc.has_cursors());
    assert!(doc.set_linked(vec![1..4, 8..11], Some("[a-z]+")));
    doc.execute(Command::Insert("1".into()), 10, 4);
    assert!(doc.linked_ranges().is_empty());
    doc.execute(Command::Undo, 10, 4);
    assert_eq!(doc.text().rope().unwrap().to_string(), "<div>a</div>\n");
    assert!(!doc.has_cursors());
}

/// 文件标签读入后原地恢复为插件页面时，此前移入文档的书签、断点和折叠块仍保留在编辑器状态中。
#[test]
fn restore_page_after_load_preserves_adopted_bookmarks_breakpoints_and_folds() {
    let dir = scratch("restore-page-annotations");
    let raw = dir.join("main.rs");
    fs::write(&raw, "fn f() {\n    let a = 1;\n    let b = 2;\n}\n").unwrap();

    let mut editor = crate::Editor::default();
    let path = editor.document_path(&raw);
    let mut marks = crate::Bookmarks::from_lines(vec![1]);
    marks.set_breakpoints(vec![2]);
    let folds = vec![(0, 2)];
    editor.bookmarks.insert(path.clone(), marks.clone());
    editor.folds.insert(path.clone(), folds.clone());

    let index = editor.open(&path);
    assert!(editor.bookmarks.is_empty() && editor.folds.is_empty());
    assert_eq!(editor.documents[index].bookmarks(), &marks);
    assert_eq!(editor.documents[index].folded(), folds);

    assert!(editor.restore_page(index, "插件页面"));
    assert_eq!(editor.all_bookmarks().get(&path), Some(&marks));
    assert_eq!(editor.all_folds().get(&path), Some(&folds));

    fs::remove_dir_all(&dir).unwrap();
}

/// 保存后磁盘 `mtime` 被透明加密驱动推进但解码出的内容、编码与换行均未变时，不触发重载，保留撤销历史。
#[test]
fn post_save_mtime_bump_with_identical_content_preserves_undo_history() {
    let dir = scratch("post-save-mtime");
    let path = dir.join("encrypted.c");
    fs::write(&path, "int x = 1;\n").unwrap();

    let mut doc = Document::open(DocumentId(1), path.clone()).unwrap();
    doc.execute(Command::Insert("// header\n".into()), 10, 4);
    doc.save().unwrap();

    let later = SystemTime::now() + std::time::Duration::from_secs(10);
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(later)
        .unwrap();

    assert_eq!(doc.sync_with_disk().unwrap(), DiskChange::Unchanged);
    doc.execute(Command::Undo, 10, 4);
    assert_eq!(doc.text().rope().unwrap().to_string(), "int x = 1;\n");

    fs::remove_dir_all(&dir).unwrap();
}
