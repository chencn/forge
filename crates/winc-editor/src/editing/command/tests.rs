//! [`Document::execute`] 的测试：缩进跟随文件、括号补全和成对删除、粘贴调整缩进、撤销、选区扩大与
//! 缩小、上下移动保持显示列、只读文档。

use super::*;
use crate::DocumentId;

fn doc(file: &str, text: &str, pos: usize) -> Document {
    let mut doc = Document::from_text(DocumentId(1), text);
    doc.selection = Selection::point(pos);
    doc.set_language(file);
    doc
}

fn text(doc: &Document) -> String {
    doc.text_range(0, usize::MAX).unwrap()
}

fn backspace(file: &str, content: &str, pos: usize) -> (String, usize) {
    let mut d = doc(file, content, pos);
    d.execute(Command::Backspace { word: false }, 10, 4);
    (text(&d), d.selection.head)
}

#[test]
fn backspace_keeps_what_is_not_an_empty_pair() {
    // 括号内有内容，或光标不在左右括号之间。
    assert_eq!(backspace("a.py", "(a)", 1), ("a)".to_owned(), 0));
    assert_eq!(backspace("a.py", "()", 2), ("(".to_owned(), 1));
    // 左右括号不匹配。
    assert_eq!(backspace("a.py", "(]", 1), ("]".to_owned(), 0));
    // 光标两侧的引号分属两个字符串。
    assert_eq!(
        backspace("a.py", "\"a\"\"b\"", 3),
        ("\"a\"b\"".to_owned(), 2)
    );
    // 该引号不是当前语言的字符串定界符。
    assert_eq!(backspace("a.rs", "\'\'", 1), ("\'".to_owned(), 0));
    // 三引号字符串的引号逐个删除。
    assert_eq!(backspace("a.py", "\"\"\"\"", 2), ("\"\"\"".to_owned(), 1));
}

#[test]
fn auto_pair_quotes_cover_code_markdown_and_plain_text_without_breaking_lifetimes() {
    let type_char = |file: &str, content: &str, pos: usize, ch: &str| {
        let mut d = doc(file, content, pos);
        d.execute(Command::Insert(ch.into()), 10, 4);
        text(&d)
    };
    // C / C# / Vue / 纯文本支持单引号配对，Rust 与 Markdown 保持不配对，单词后的撇号不配对。
    assert_eq!(type_char("a.cs", "", 0, "'"), "''");
    assert_eq!(type_char("a.c", "", 0, "'"), "''");
    assert_eq!(type_char("a.vue", "", 0, "'"), "''");
    assert_eq!(type_char("untitled", "", 0, "'"), "''");
    assert_eq!(type_char("untitled", "don", 3, "'"), "don'");
    assert_eq!(type_char("a.rs", "", 0, "'"), "'");
    assert_eq!(type_char("a.md", "", 0, "'"), "'");

    // Markdown / Vue / 纯文本支持反引号配对，退格成对删除。
    assert_eq!(type_char("a.md", "", 0, "`"), "``");
    assert_eq!(type_char("a.vue", "", 0, "`"), "``");
    assert_eq!(type_char("untitled", "", 0, "`"), "``");
    assert_eq!(backspace("a.cs", "''", 1), (String::new(), 0));
    assert_eq!(backspace("a.md", "``", 1), (String::new(), 0));
}

#[test]
fn paste_normalizes_line_endings() {
    let mut d = doc("a.py", "", 0);
    d.line_ending = winc_core::LineEnding::CrLf;
    d.execute(Command::Paste("a\nb\r\nc".into()), 10, 4);
    assert_eq!(text(&d), "a\r\nb\r\nc");

    // 调整缩进后粘贴：一次撤销即可还原。
    let mut d = doc("a.py", "if x:\n    ", 10);
    d.execute(Command::Paste("        a()\n        b()\n".into()), 10, 4);
    assert_eq!(text(&d), "if x:\n    a()\n    b()\n");
    d.execute(Command::Undo, 10, 4);
    assert_eq!(text(&d), "if x:\n    ");
}

#[test]
fn readonly_rejects_edits_but_moves() {
    let mut d = doc("a.py", "abc", 0);
    d.readonly = true;
    d.execute(Command::Insert("x".into()), 10, 4);
    d.execute(
        Command::MoveRight {
            word: false,
            extend: false,
        },
        10,
        4,
    );
    assert_eq!(text(&d), "abc");
    assert_eq!(d.selection, Selection::point(1));
}

/// 完整折叠和行号栏使用同一组边界。缩进、外层括号和注释后的语句不属于导入。
#[test]
fn import_folds_stop_at_the_last_complete_declaration() {
    for (file, source, start, end) in [
        (
            "x.cpp",
            "namespace x {\n#include <a>\n#include <b>\n}\n",
            1,
            2,
        ),
        (
            "x.ts",
            "import {\na,\nb,\n} from 'a';\nimport 'b';\n  run();",
            0,
            4,
        ),
        (
            "x.ts",
            "import 'a';\n/* note */\nimport 'b';\n/* end */ run();\nimport 'c';",
            0,
            2,
        ),
        (
            "x.go",
            "import (\n  \"a\"\n  \"b\"\n)\nimport \"c\"\nimport \"d\"",
            0,
            5,
        ),
    ] {
        let mut doc = doc(file, source, 0);
        let ranges = doc.fold_ranges(4);
        let [range] = ranges.as_ref() else {
            panic!("{source}: {ranges:?}")
        };
        assert_eq!((range.start, range.end), (start, end), "{source}");
        assert_eq!(
            doc.block_starts(0..source.lines().count(), 4),
            [start],
            "{source}"
        );
    }
}

#[test]
fn fold_ranges_include_block_and_consecutive_line_comments() {
    let source = concat!(
        "/*\n",
        " * header\n",
        " */\n",
        "// single\n",
        "fn main() {\n",
        "    // a\n",
        "    // b\n",
        "    let x = 1;\n",
        "}\n",
    );
    let mut doc = doc("x.rs", source, 0);
    let ranges = doc.fold_ranges(4);
    let pairs: Vec<(usize, usize)> = ranges.iter().map(|r| (r.start, r.end)).collect();
    assert_eq!(pairs, vec![(0, 2), (4, 7), (5, 6)]);
    assert_eq!(doc.block_starts(0..source.lines().count(), 4), [0, 4, 5]);
}

#[test]
fn brackets_in_comments_and_strings_do_not_pair_with_code() {
    let text = "fn f() {\n    if a {\n        // if b {\n        g(\"}\");\n    }\n}\n";
    let open = text.find("a {").unwrap() + 2;
    let close = text.find("    }\n").unwrap() + 4;
    let mut doc = doc("a.rs", text, open + 1);
    assert_eq!(doc.matching_bracket(1000), Some((open, close)));
    doc.execute(Command::JumpToBracket, 10, 4);
    assert_eq!(doc.selection.head, close);
}

/// 扩大选区时，注释中的括号只与注释中的括号配对。
#[test]
fn expand_selection_keeps_comment_brackets_apart_from_code() {
    let steps = |text: &str, at| {
        let mut doc = doc("a.rs", text, at);
        let mut seen = Vec::new();
        for _ in 0..3 {
            doc.execute(Command::ExpandSelection, 10, 4);
            seen.push(
                doc.text()
                    .rope()
                    .unwrap()
                    .slice(doc.selection.range())
                    .to_string(),
            );
        }
        seen
    };
    let call = ["/* ) */", "(/* ) */)", "foo(/* ) */)"];
    assert_eq!(steps("foo(/* ) */)", 6), call);
    assert_eq!(steps("f(// )\n)", 4)[..2], ["// )\n", "(// )\n)"]);
    assert_eq!(steps("f(/* (a b) */)", 9), ["b", "a b", "(a b)"]);
}
