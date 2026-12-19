//! 文档内联提示的位置跟踪、显示列换算与自动换行的测试。

use winc_core::Selection;
use winc_lsp::{InlayHint, Position, PositionEncoding, SyncKind};

use crate::{Command, Document, DocumentId};

use super::*;

/// 两个服务器的标识。
const FIRST: u64 = 1;
const SECOND: u64 = 2;

/// 创建接入两个服务器的文档。
fn document(text: &str) -> Document {
    let mut doc = Document::from_text(DocumentId(1), text);
    doc.path = Some(std::env::current_dir().unwrap().join("inlays.rs"));
    for server in [FIRST, SECOND] {
        doc.attach_lsp(server, PositionEncoding::Utf16, SyncKind::Incremental)
            .unwrap();
    }
    doc
}

/// 返回字符偏移 `at` 处、标签为 `label` 的提示。
fn inlay(at: usize, label: &str, server: u64) -> Inlay {
    let position = Position {
        line: 0,
        character: 0,
    };
    let mut hint = InlayHint::new(position, label.into());
    hint.padding_right = true;
    Inlay::new(at, hint, server)
}

/// 返回各提示的（行号，行内列，标签）。
fn spots(doc: &Document) -> Vec<(usize, usize, String)> {
    let all = doc.inlays(0..usize::MAX);
    all.map(|(inlay, (line, col))| (line, col, inlay.hint.text()))
        .collect()
}

/// 提示按服务器和行范围替换；同一位置的宽度合并；插入随其后的字符后移，删去所在的字符时移除；
/// 版本落后或未接入的服务器不能设置。
#[test]
fn inlays_follow_edits_and_replace_per_server_and_range() {
    let mut doc = document("let a = f(1);\nlet b = g(2);\n");
    let rev = doc.revision;
    assert!(doc.set_inlays(
        FIRST,
        rev,
        0..2,
        vec![inlay(5, ": i32", FIRST), inlay(19, ": u8", FIRST)]
    ));
    assert!(doc.set_inlays(
        SECOND,
        rev,
        0..1,
        vec![inlay(10, "x:", SECOND), inlay(5, "!", SECOND)]
    ));
    assert!(!doc.set_inlays(3, rev, 0..1, Vec::new()));
    // 「: i32」宽 5 列加右侧间隔 1 列，与同一位置的「!」（2 列）合并。
    assert_eq!(doc.inlay_gaps(0).0, [(5, 8), (10, 3)]);
    assert_eq!(doc.inlay_gaps(1).0, [(5, 5)]);

    // 新的结果替换该服务器的全部提示：请求范围外的旧提示一并移除，其他服务器的保留。
    assert!(doc.set_inlays(FIRST, rev, 0..1, vec![inlay(5, ": i32", FIRST)]));
    assert_eq!(doc.inlay_gaps(1).0, []);
    assert_eq!(doc.inlay_gaps(0).0, [(5, 8), (10, 3)]);

    doc.selection = Selection::point(5);
    doc.execute(Command::Insert("bc".into()), 10, 4);
    assert_eq!(doc.inlay_gaps(0).0, [(7, 8), (12, 3)]);
    assert!(!doc.set_inlays(FIRST, rev, 0..1, Vec::new()));
    doc.selection = Selection::new(11, 13);
    doc.execute(Command::Backspace { word: false }, 10, 4);
    assert_eq!(spots(&doc), [(0, 7, ": i32".into()), (0, 7, "!".into())]);
    doc.execute(Command::Insert("\n".into()), 10, 4);
    doc.selection = Selection::point(0);
    doc.execute(Command::Insert("\n".into()), 10, 4);
    assert_eq!(doc.inlay_gaps(1).0, [(7, 8)]);

    // 回归：删去最后一条提示所在的字符后，索引随之清空，按行查询不越界。
    let mut single = document("let a = 1;\n");
    let rev = single.revision;
    assert!(single.set_inlays(FIRST, rev, 0..1, vec![inlay(5, ": i32", FIRST)]));
    single.selection = Selection::new(4, 6);
    single.execute(Command::Backspace { word: false }, 10, 4);
    assert!(spots(&single).is_empty());
    assert_eq!(single.inlay_gaps(0).0, []);

    doc.detach_lsp(SECOND);
    assert_eq!(doc.inlay_gaps(1).0, [(7, 6)]);
    doc.clear_inlays(None);
    assert!(spots(&doc).is_empty());
}
