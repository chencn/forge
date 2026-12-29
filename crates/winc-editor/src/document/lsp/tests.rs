//! 文档增量同步、全文重载及诊断位置跟踪的测试。

use super::*;
use crate::{Command, DocumentId, Encoding};
use winc_core::Selection;
use winc_core::text::EditBuffer;
use winc_lsp::{Position, Severity};

/// 测试中服务器的标识。
const SERVER: u64 = 1;

/// 创建含给定文本和本机路径的测试文档。
fn document(text: &str) -> Document {
    let mut doc = Document::from_text(DocumentId(1), text);
    doc.path = Some(std::env::current_dir().unwrap().join("test.rs"));
    doc
}

/// 取走并重放增量改动，确认独立的文本副本与文档一致。
fn apply_changes(doc: &mut Document, shadow: &mut Rope, encoding: PositionEncoding) -> Vec<Change> {
    let Some(DocumentChanges::Incremental(changes)) = doc.drain_lsp_changes(SERVER) else {
        panic!("expected incremental changes");
    };
    for change in &changes {
        let range = encoding.char_range(shadow, change.range).unwrap();
        shadow.replace(range.start, range.len(), &change.text);
    }
    assert_eq!(doc.text.rope(), Some(&*shadow));
    assert!(doc.drain_lsp_changes(SERVER).is_none());
    changes
}

/// 验证多光标替换及撤销、重做均可按 UTF-16 在副本上重放。
#[test]
fn multi_cursor_edits_undo_and_redo_keep_a_utf16_shadow_in_sync() {
    let initial = "中🙂a\r\n文🦀b\r\n尾";
    let mut doc = document(initial);
    let encoding = PositionEncoding::Utf16;
    let mut shadow = doc
        .attach_lsp(SERVER, encoding, SyncKind::Incremental)
        .unwrap();
    doc.set_selections(vec![Selection::new(1, 2), Selection::new(6, 7)], 1);
    doc.execute(Command::Insert("新🙂".into()), 10, 4);
    let changes = apply_changes(&mut doc, &mut shadow, encoding);
    assert_eq!(changes.len(), 2);
    for change in changes {
        assert_eq!(change.range.start.character, 1);
        assert_eq!(change.range.end.character, 3);
    }
    assert_eq!(shadow, "中新🙂a\r\n文新🙂b\r\n尾");
    doc.execute(Command::Undo, 10, 4);
    apply_changes(&mut doc, &mut shadow, encoding);
    assert_eq!(shadow, initial);
    doc.execute(Command::Redo, 10, 4);
    apply_changes(&mut doc, &mut shadow, encoding);
    assert_eq!(shadow, "中新🙂a\r\n文新🙂b\r\n尾");
}

/// 验证全文同步和跨 CRLF 内部边界的编辑均返回当前快照。
#[test]
fn full_sync_and_crlf_boundary_fallback_use_current_snapshot() {
    let mut doc = document("a\r\nb");
    let encoding = PositionEncoding::Utf16;
    let original = doc
        .attach_lsp(SERVER, encoding, SyncKind::Incremental)
        .unwrap();
    let selection = Selection::point(2);
    let change = winc_core::Change {
        start: 2,
        removed: String::new(),
        inserted: "新".into(),
    };
    doc.apply(winc_core::Transaction::new(
        vec![change],
        selection,
        selection,
        winc_core::EditKind::Typing,
    ));
    let Some(DocumentChanges::Full(text)) = doc.drain_lsp_changes(SERVER) else {
        panic!("expected a full snapshot");
    };
    assert_eq!(text, "a\r新\nb");
    assert_eq!(original, "a\r\nb");

    doc.attach_lsp(SERVER, encoding, SyncKind::Full).unwrap();
    doc.selection = Selection::point(0);
    doc.execute(Command::Insert("头".into()), 10, 4);
    let Some(DocumentChanges::Full(text)) = doc.drain_lsp_changes(SERVER) else {
        panic!("expected full synchronisation");
    };
    assert_eq!(text, "头a\r新\nb");
    assert!(doc.drain_lsp_changes(SERVER).is_none());
    doc.detach_lsp(SERVER);
    doc.execute(Command::Insert("x".into()), 10, 4);
    assert!(doc.drain_lsp_changes(SERVER).is_none());
}

/// 验证重读磁盘内容后以全文替换待发送的改动，并清除旧版本的诊断。
#[test]
fn reload_supersedes_pending_edits_and_diagnostics() {
    let dir = crate::test_util::scratch("lsp-reload");
    let path = dir.join("test.rs");
    std::fs::write(&path, "🙂old\r\n").unwrap();
    let mut doc = document("🙂old\r\n");
    doc.path = Some(path.clone());
    doc.attach_lsp(SERVER, PositionEncoding::Utf16, SyncKind::Incremental)
        .unwrap();
    doc.execute(Command::Insert("edit".into()), 10, 4);
    let previous = doc.revision;
    assert!(doc.set_lsp_diagnostics(SERVER, previous, vec![item(0, 0, 0, 4, "old")]));
    std::fs::write(&path, "新🙂\r\n").unwrap();
    doc.reopen_with_encoding(Encoding::Utf8).unwrap();
    let Some(DocumentChanges::Full(text)) = doc.drain_lsp_changes(SERVER) else {
        panic!("expected a reload snapshot");
    };
    assert_eq!(text, "新🙂\r\n");
    assert_eq!(doc.lsp_diagnostics(0..3).count(), 0);
    assert!(!doc.set_lsp_diagnostics(SERVER, previous, Vec::new()));
    std::fs::remove_dir_all(dir).unwrap();
}

/// 构造带指定范围和说明的警告。
fn item(line: usize, start: usize, last: usize, end: usize, message: &str) -> Diagnostic {
    Diagnostic {
        range: winc_lsp::Range {
            start: Position {
                line,
                character: start,
            },
            end: Position {
                line: last,
                character: end,
            },
        },
        severity: Some(Severity::Warning),
        message: message.into(),
        source: None,
        code: None,
        tags: Default::default(),
        data: None,
    }
}

/// 验证两个服务器各按自己的编码收到改动，诊断合并查询，替换或解除一个服务器不影响另一个。
#[test]
fn servers_sync_and_publish_diagnostics_independently() {
    let mut doc = document("🙂a\nb");
    let other = SERVER + 1;
    let mut utf16 = doc
        .attach_lsp(SERVER, PositionEncoding::Utf16, SyncKind::Incremental)
        .unwrap();
    doc.attach_lsp(other, PositionEncoding::Utf32, SyncKind::Full)
        .unwrap();
    doc.selection = Selection::point(1);
    doc.execute(Command::Insert("文".into()), 10, 4);
    let changes = apply_changes(&mut doc, &mut utf16, PositionEncoding::Utf16);
    assert_eq!(changes[0].range.start.character, 2);
    let Some(DocumentChanges::Full(text)) = doc.drain_lsp_changes(other) else {
        panic!("expected full synchronisation for the second server");
    };
    assert_eq!(text, "🙂文a\nb");

    let messages = |doc: &Document| {
        let items = doc
            .lsp_diagnostics(0..2)
            .map(|(range, item)| (range, item.message.clone()));
        items.collect::<Vec<_>>()
    };
    let rev = doc.revision;
    assert!(doc.set_lsp_diagnostics(SERVER, rev, vec![item(0, 2, 0, 3, "a")]));
    assert!(doc.set_lsp_diagnostics(other, rev, vec![item(1, 0, 1, 1, "b")]));
    assert_eq!(messages(&doc), [(1..2, "a".into()), (4..5, "b".into())]);
    assert!(doc.set_lsp_diagnostics(other, rev, vec![item(0, 0, 0, 1, "c")]));
    assert_eq!(messages(&doc), [(0..1, "c".into()), (1..2, "a".into())]);

    doc.detach_lsp(other);
    assert!(doc.lsp_attached() && !doc.lsp_attached_to(other));
    assert_eq!(messages(&doc), [(1..2, "a".into())]);
    doc.detach_lsp(SERVER);
    assert!(!doc.lsp_attached());
}

/// 代码插件的跟踪不算作接入了语言服务器：未命名的文档也能跟踪，改动按字符位置增量给出，解除全部
/// 服务器时保留，移交到其他窗口时解除。
#[test]
fn plugin_links_track_edits_apart_from_language_servers() {
    let plugin = 3;
    let mut doc = Document::from_text(DocumentId(1), "🙂a\n中");
    let mut shadow = doc.attach_plugin(plugin).unwrap();
    assert!(doc.plugin_attached(plugin) && !doc.lsp_attached());
    doc.selection = Selection::point(1);
    doc.execute(Command::Insert("语".into()), 10, 4);
    let Some(DocumentChanges::Incremental(changes)) = doc.drain_plugin_changes(plugin) else {
        panic!("expected incremental changes");
    };
    for change in &changes {
        let range = PositionEncoding::Utf32
            .char_range(&shadow, change.range)
            .unwrap();
        shadow.replace(range.start, range.len(), &change.text);
    }
    assert_eq!(shadow, "🙂语a\n中");

    doc.path = Some(std::env::current_dir().unwrap().join("test.rs"));
    doc.attach_lsp(SERVER, PositionEncoding::Utf16, SyncKind::Incremental);
    doc.detach_all_lsp();
    assert!(doc.plugin_attached(plugin) && !doc.lsp_attached());
    doc.detach_plugins();
    assert!(!doc.plugin_attached(plugin) && doc.lsp.is_none());
}
