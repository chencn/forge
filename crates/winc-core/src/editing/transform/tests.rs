//! `transform` 模块的测试：大小写、排序、合并行、行尾空白、缩进与换行的转换，以及括号跳转与
//! 选区扩大。

use ropey::Rope;

use super::*;
use crate::editing::edit::History;

/// 执行一次操作并撤销，返回操作后的文本和选区。
///
/// 撤销后必须还原为原文，否则断言失败，因此每个用例同时验证撤销。
fn run(
    text: &str,
    selection: Selection,
    f: impl Fn(&Rope, Selection) -> Option<Transaction>,
) -> Option<(String, Selection)> {
    let mut rope = Rope::from_str(text);
    let transaction = f(&rope, selection)?;
    transaction.apply(&mut rope);
    let after = rope.to_string();
    let mut history = History::default();
    history.push(transaction.clone());
    history.undo(&mut rope).unwrap();
    assert_eq!(rope.to_string(), text, "撤销后应恢复原文");
    Some((after, transaction.after))
}

#[test]
fn toggle_case_switches_selection_or_word_between_upper_and_lower() {
    let toggle = |t: &Rope, s| change_case(t, s, Case::Toggle);
    // 选中含小写字母的文本 -> 全大写；再切换 -> 全小写。
    let (out, sel) = run("hello World!", Selection::new(0, 11), toggle).unwrap();
    assert_eq!(out, "HELLO WORLD!");
    assert_eq!(sel, Selection::new(0, 11));
    let (out, _) = run(&out, sel, toggle).unwrap();
    assert_eq!(out, "hello world!");
    // 未选中时切换光标所在的词，光标留在原位。
    let (out, sel) = run("let camelCase = 1;", Selection::point(7), toggle).unwrap();
    assert_eq!(out, "let CAMELCASE = 1;");
    assert_eq!(sel, Selection::point(7));
    let (out, sel) = run(&out, sel, toggle).unwrap();
    assert_eq!(out, "let camelcase = 1;");
    assert_eq!(sel, Selection::point(7));
    // 无大小写区分的文本不产生事务。
    assert!(run("12345", Selection::point(2), toggle).is_none());
}

#[test]
fn sorting_sorts_the_selected_lines_or_the_whole_file() {
    let sort = |t: &Rope, s| sort_lines(t, s, false);
    // 选区在一行之内：排整个文件，末尾的空行不动；比较时忽略大小写，相同时小写在前。
    let (out, sel) = run("pear\nBanana\napple\nbanana\n", Selection::point(1), sort).unwrap();
    assert_eq!(out, "apple\nbanana\nBanana\npear\n");
    assert_eq!(sel, Selection::point(1));
    // 只排选中的行；选区结束在下一行行首时该行不计入，换行符留在原处。
    let (out, _) = run("z\r\nc\r\nb\r\na\r\n", Selection::new(3, 9), sort).unwrap();
    assert_eq!(out, "z\r\nb\r\nc\r\na\r\n");
    let (out, _) = run("b\na\nc", Selection::point(0), |t, s| {
        sort_lines(t, s, true)
    })
    .unwrap();
    assert_eq!(out, "c\nb\na");
    // 已经有序、只有一行：不产生事务。
    assert!(run("a\nb\n", Selection::point(0), sort).is_none());
    assert!(run("only", Selection::point(0), sort).is_none());
    assert!(sorts_whole_file(
        &Rope::from_str("a\nb"),
        Selection::point(0)
    ));
    // 各行长短变了：光标留在原来的行和列上，不落进 CRLF 的两个字符之间。
    let (out, sel) = run("b\r\naa\r\n", Selection::point(3), sort).unwrap();
    assert_eq!(out, "aa\r\nb\r\n");
    assert_eq!(sel, Selection::point(4));
    let (_, sel) = run("bbb\na\n", Selection::point(3), sort).unwrap();
    assert_eq!(sel, Selection::point(1), "列超过新行的长度时停在行尾");
}

#[test]
fn removing_lines_keeps_line_endings_and_the_final_newline_state() {
    let dups = remove_duplicate_lines;
    let blanks = remove_blank_lines;
    // 选区在一行之内：处理整个文件，CRLF 保留，末尾的换行符不是空行。
    let (out, sel) = run("a\r\nb\r\na\r\nb\r\n", Selection::point(1), dups).unwrap();
    assert_eq!(out, "a\r\nb\r\n");
    assert_eq!(sel, Selection::point(1));
    let (out, _) = run(" \r\na\r\n\t\r\nb\r\n\r\n", Selection::point(0), blanks).unwrap();
    assert_eq!(out, "a\r\nb\r\n");
    assert!(run("a\nb\n", Selection::point(0), blanks).is_none());
    // 最后一行没有换行符：删掉它时前一行的换行符一并删去，文件末尾仍没有换行符。
    let (out, _) = run("a\nb\na", Selection::point(0), dups).unwrap();
    assert_eq!(out, "a\nb");
    let (out, _) = run("a\n\n  ", Selection::point(0), blanks).unwrap();
    assert_eq!(out, "a");
    // 选区覆盖多行：只处理选中的行，选区端点落在有效位置。
    let (out, sel) = run("x\nx\n\n\nx\n", Selection::new(2, 6), dups).unwrap();
    assert_eq!(out, "x\nx\n\nx\n");
    assert_eq!(sel, Selection::new(2, 5));
    let (out, sel) = run("x\nx\n\n\nx\n", Selection::new(2, 6), blanks).unwrap();
    assert_eq!(out, "x\nx\nx\n");
    assert_eq!(sel, Selection::new(2, 4));
}

#[test]
fn joining_lines_drops_indentation_and_keeps_one_space() {
    let (out, sel) = run("if x {\n    a();\n}", Selection::point(2), join_lines).unwrap();
    assert_eq!(out, "if x { a();\n}");
    assert_eq!(sel, Selection::point(6));
    // 前一行末尾有空白时替换为一个空格；空行丢弃；并入全是空白的行时不加空格。
    let (out, _) = run("a  \n  \n\tb\nc", Selection::new(0, 8), join_lines).unwrap();
    assert_eq!(out, "a b\nc");
    let (out, _) = run("\nx", Selection::point(0), join_lines).unwrap();
    assert_eq!(out, "x");
    // 第一行的缩进保留，只去掉并入行开头的空白。
    let (out, _) = run("    a\n      b", Selection::point(0), join_lines).unwrap();
    assert_eq!(out, "    a b");
    // 并入的全是空行：光标停在第一行末尾，不回到行首。
    let (out, sel) = run("ab  \n  \nc", Selection::point(0), join_lines).unwrap();
    assert_eq!((out.as_str(), sel), ("ab\nc", Selection::point(2)));
    // 最后一行没有下一行可并入。
    assert!(run("a\nb", Selection::point(3), join_lines).is_none());
    // 光标停在最后一次并入的段落之前（空格之前）；选中多行时一次合并完。
    let (out, sel) = run("a\n  b\n  c", Selection::point(0), join_lines).unwrap();
    assert_eq!((out.as_str(), sel), ("a b\n  c", Selection::point(1)));
    let (out, sel) = run("a\n  b\n  c", Selection::new(0, 8), join_lines).unwrap();
    assert_eq!((out.as_str(), sel), ("a b c", Selection::new(0, 5)));
    // 选区起点落在第一行行尾被移除的空白里：退到去掉空白后的行尾，不越界、不落进 CRLF 中间。
    let (out, sel) = run("ab   \r\nc\r\nz", Selection::new(5, 8), join_lines).unwrap();
    assert_eq!((out.as_str(), sel), ("ab c\r\nz", Selection::new(2, 4)));
    let (out, sel) = run("          \n\n", Selection::new(9, 2), join_lines).unwrap();
    assert_eq!((out.as_str(), sel), ("\n", Selection::new(0, 0)));
}

#[test]
fn line_endings_change_everywhere() {
    let crlf = |t: &Rope, s| change_line_endings(t, s, "\r\n");
    let (out, sel) = run("a\nb\r\nc\rd\n", Selection::point(6), crlf).unwrap();
    assert_eq!(out, "a\r\nb\r\nc\r\nd\r\n");
    // 光标在 `c` 的行尾；其之前第一个 `\n` 变成 `\r\n`，多了 1 个字符。
    assert_eq!(sel, Selection::point(7));
    let (out, _) = run("a\r\nb", Selection::point(0), |t, s| {
        change_line_endings(t, s, "\n")
    })
    .unwrap();
    assert_eq!(out, "a\nb");
    assert!(run("a\r\nb", Selection::point(0), crlf).is_none());
    // 目标换行符都是一个字符时，仍需分清 LF 和 CR。
    let cr = |t: &Rope, s| change_line_endings(t, s, "\r");
    let (out, _) = run("a\nb\rc\r\n", Selection::point(0), cr).unwrap();
    assert_eq!(out, "a\rb\rc\r");
    assert!(run("a\rb\r", Selection::point(0), cr).is_none());
}

/// 回归：选区超出内层括号对时，每向外一层都从新的左括号重新扫描，嵌套很深时总扫描量随层数
/// 平方增长。
///
/// 各层共用 `SCAN_LIMIT` 个字符的预算，用完以后不再向外找。
#[test]
fn expanding_through_deep_nesting_shares_one_budget() {
    let n = 1100;
    let text = Rope::from_str(&format!("({}{}Z)", "(".repeat(n), ")".repeat(n)));
    // 选区从最内层括号之间到 `Z` 之后：内层的每一对都在选区里结束，要一层层向外找。
    let sel = Selection::new(n + 1, 2 * n + 2);
    let grown = expand_selection(&text, sel, |_, _| false).unwrap();
    // 预算在找到最外层之前耗尽：直接扩大到整行，不选最外层括号内的内容。
    assert_eq!((grown.from(), grown.to()), (0, 2 * n + 3));
    // 层数少时找得到最外层，选中其中的内容。
    let text = Rope::from_str("(((()))Z)");
    let wider = expand_selection(&text, Selection::new(4, 8), |_, _| false).unwrap();
    assert_eq!((wider.from(), wider.to()), (1, 8));
}

/// 内层有未闭合的左括号时，跳过它继续找到外层配对的括号。
#[test]
fn expand_selection_skips_unmatched_inner_opener() {
    let text = Rope::from_str("outer(a + [b)");
    let word = expand_selection(&text, Selection::point(11), |_, _| false).unwrap();
    assert_eq!((word.from(), word.to()), (11, 12));
    let inner = expand_selection(&text, word, |_, _| false).unwrap();
    assert_eq!((inner.from(), inner.to()), (6, 12));
    let outer = expand_selection(&text, inner, |_, _| false).unwrap();
    assert_eq!((outer.from(), outer.to()), (5, 13));
}

/// 字符串内的括号不与外面的括号配对，生命周期的单引号不算字符串。
#[test]
fn expand_selection_ignores_brackets_inside_strings() {
    let steps = |line: &str, at| {
        let text = Rope::from_str(line);
        let mut sel = Selection::point(at);
        let mut seen = Vec::new();
        while let Some(wider) = expand_selection(&text, sel, |_, _| false) {
            seen.push(text.slice(wider.range()).to_string());
            sel = wider;
        }
        seen
    };
    let want = ["a", "a)b", "\"a)b\"", "(\"a)b\")", "fn(\"a)b\")"];
    assert_eq!(steps("fn(\"a)b\")", 4), want);
    assert_eq!(steps("call('x)y', c)", 12)[1], "'x)y', c");
    assert_eq!(steps("\"f(a)\"", 3)[..3], ["a", "(a)", "f(a)"]);
    let lifetimes = steps("f(x: &'a str, y: &'a str)", 9);
    assert_eq!(lifetimes[1], "x: &'a str, y: &'a str");
    let anon = steps("f(x: &'_ str, y: &'_ str)", 9);
    assert_eq!(anon[1], "x: &'_ str, y: &'_ str");
    // 单个生命周期后的双引号串与字符字面量仍正确识别。
    let after_lifetime = steps("fn f(x: &'a str) { bar(\"a)b\"); }", 25);
    assert_eq!(after_lifetime[..3], ["a", "a)b", "\"a)b\""]);
    let with_char = steps("fn f<'a>(c: char) { if c == '\"' { call(); } }", 35);
    assert!(with_char.iter().any(|s| s == " call(); "));
}

/// 按 `java.util.Properties` 读出的值（UTF-16 码元）；转义残缺或末尾是反斜杠时返回 `None`。
fn java_value(raw: &str) -> Option<Vec<u16>> {
    let chars: Vec<char> = raw.chars().collect();
    let (mut out, mut units, mut i) = (Vec::new(), [0; 2], 0);
    while i < chars.len() {
        let mut c = chars[i];
        i += 1;
        if c == '\\' {
            c = *chars.get(i)?;
            i += 1;
            let control = match c {
                'u' => {
                    let hex = chars.get(i..i + 4)?;
                    i += 4;
                    hex.iter()
                        .try_fold(0, |v, c| Some(v * 16 + c.to_digit(16)? as u16))
                }
                't' => Some(9),
                'n' => Some(10),
                'r' => Some(13),
                'f' => Some(12),
                _ => None,
            };
            if let Some(unit) = control {
                out.push(unit);
                continue;
            }
            if c == 'u' {
                return None;
            }
        }
        out.extend_from_slice(c.encode_utf16(&mut units));
    }
    Some(out)
}

/// 换成字符再写回转义后，`.properties` 读出的值不变；只有 ASCII、没有可换转义的文字原样写回。
#[test]
fn unicode_escape_text_keeps_properties_values() {
    let tokens = [
        "\\", "u", "t", "a", "\\u4F60", "\\u0041", "\\u00E9", "\\u005C", "\\u200B", "\\uD83D",
        "\\uDE00", "你", "\u{e9}", "\u{200B}", "😀",
    ];
    let mut sources = vec![String::new()];
    for _ in 0..4 {
        let longer: Vec<String> = (sources.iter())
            .flat_map(|s| tokens.iter().map(move |t| format!("{s}{t}")))
            .collect();
        sources.extend(longer);
        sources.dedup();
    }
    for raw in &sources {
        let Some(value) = java_value(raw) else {
            continue;
        };
        let shown = unescape_unicode_text(raw);
        for latin1 in [false, true] {
            if latin1 && raw.chars().any(|c| u32::from(c) > 0xFF) {
                continue;
            }
            let written = escape_unicode_text(&shown, false, latin1);
            assert_eq!(
                java_value(&written).as_ref(),
                Some(&value),
                "{raw:?} → {written:?}"
            );
            if raw.is_ascii() && shown == *raw {
                assert_eq!(&written, raw);
            }
        }
    }
}
