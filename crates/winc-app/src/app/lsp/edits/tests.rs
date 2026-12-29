//! 验证协议文本修改的范围和应用顺序。

use winc_lsp::{Position, Range};

use super::*;

/// 在包含代理对的行上换算多个基于同一快照的修改。
#[test]
fn utf16_edits_use_the_original_text_and_reject_overlap() {
    let rope = Rope::from_str("a😀b中\r\n");
    let edit = |from, to, text: &str| TextEdit {
        range: Range {
            start: Position {
                line: 0,
                character: from,
            },
            end: Position {
                line: 0,
                character: to,
            },
        },
        new_text: text.to_owned(),
    };
    let encoding = PositionEncoding::Utf16;
    let edits = vec![edit(1, 3, "hello"), edit(4, 5, "文")];
    let out = changes(&rope, encoding, LineEnding::CrLf, edits.clone()).unwrap();
    assert_eq!((out[0].start, out[0].removed.as_str()), (3, "中"));
    assert_eq!((out[1].start, out[1].removed.as_str()), (1, "😀"));
    assert!(
        changes(
            &rope,
            encoding,
            LineEnding::CrLf,
            vec![edits[0].clone(), edit(1, 4, "x")]
        )
        .is_none()
    );
    assert!(changes(&rope, encoding, LineEnding::CrLf, vec![edit(2, 3, "x")]).is_none());
}
