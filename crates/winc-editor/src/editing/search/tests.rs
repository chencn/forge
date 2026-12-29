//! 文件内查找与替换的测试：大小写折叠、字符偏移、跨行匹配、整词、回退到 `fancy-regex`，
//! 以及文档改动与结果达到上限之后继续搜索。

use super::*;
use crate::Command;

fn query(text: &str) -> Search {
    Search {
        query: text.into(),
        ..Default::default()
    }
}

#[test]
fn replacing_zero_width_anchors_inserts_and_can_be_undone() {
    let original = "甲\r\n\r\ny\n";
    for (pattern, pos, one, all) in [
        ("^", 0, ">甲\r\n\r\ny\n", ">甲\r\n>\r\n>y\n>"),
        ("$", 1, "甲>\r\n\r\ny\n", "甲>\r\n>\r\ny>\n>"),
    ] {
        let mut doc = Document::from_text(DocumentId(1), original);
        let mut search = query(pattern);
        search.regex = true;
        search.replacement = ">".into();
        search.update(&doc);
        let (start, end) = search.next_from(pos, false).unwrap();
        doc.selection = Selection::new(start, end);
        assert_eq!(search.replace_current(&mut doc), Ok(true));
        assert_eq!(doc.text().substring(0, 100), one);
        assert_eq!(doc.selection, Selection::point(pos + 1));
        doc.execute(Command::Undo, 10, 4);
        assert_eq!(doc.text().substring(0, 100), original);

        assert_eq!(search.replace_all(&mut doc), Ok(4));
        assert_eq!(doc.text().substring(0, 100), all);
        doc.execute(Command::Undo, 10, 4);
        assert_eq!(doc.text().substring(0, 100), original);
    }
}

/// 一直搜索到底（每次 `update` 只搜一个时间片）。
fn search_all(search: &mut Search, doc: &Document) {
    search.update(doc);
    while !search.is_complete() {
        search.update(doc);
    }
}

#[test]
fn joined_matches_count_and_replace_beyond_the_cap() {
    let text = "中\r\nx\n".repeat(MAX_MATCHES * 2);
    let mut doc = Document::from_text(DocumentId(1), &text);
    let mut search = query("中\nx");
    search_all(&mut search, &doc);
    assert_eq!(search.total_matches(), MAX_MATCHES * 2);
    assert_eq!(search.matches().len(), MAX_MATCHES);
    assert_eq!(search.matches()[MAX_MATCHES - 1], (49_995, 49_999));
    assert_eq!(search.searched_lines(), MAX_MATCHES * 2);
    search.replacement = "-".into();
    assert_eq!(search.replace_all(&mut doc), Ok(MAX_MATCHES * 2));
    assert_eq!(
        doc.text().substring(0, usize::MAX),
        "-\n".repeat(MAX_MATCHES * 2)
    );
    doc.execute(Command::Undo, 10, 4);
    assert_eq!(doc.text().substring(0, usize::MAX), text);
}

#[test]
fn replace_all_stops_beyond_the_replace_limit() {
    let text = "a\n".repeat(MAX_REPLACE_ALL + 1);
    let mut doc = Document::from_text(DocumentId(1), &text);
    let mut search = query("a");
    search_all(&mut search, &doc);
    assert_eq!(
        search.replace_all(&mut doc),
        Err(t!("editor-replace-all-too-many"))
    );
    assert_eq!(doc.text().substring(0, usize::MAX), text);
}

/// 回归：正则回溯超过上限时，那一行按没有匹配处理，计数和「全部替换」都当作结果完整。
#[test]
fn regex_backtracking_limits_are_reported() {
    let mut doc = Document::from_text(DocumentId(1), &format!("{}bc\naac", "a".repeat(40)));
    // 反向引用把它交给 `fancy-regex`；第一行有 `c`，整块预查放行，`(a|aa)+` 在那一行上的
    // 回溯次数随长度指数增长。
    let mut search = query(r"(a|aa)+\1c");
    search.regex = true;
    search.update(&doc);
    assert!(search.is_complete());
    assert_eq!(search.matches(), &[(43, 46)]);
    assert!(search.gave_up() && !search.exceeds_match_limit());
    search.replacement = "x".into();
    assert_eq!(
        search.replace_all(&mut doc),
        Err(t!("editor-replace-all-gave-up"))
    );
    // 查询变了，从头查找，标记随之清除。
    search.query = "aac".into();
    search.regex = false;
    search.update(&doc);
    assert!(!search.gave_up());
    assert_eq!(search.matches(), &[(43, 46)]);
}

/// 回归：大文件按 128 KiB 整块预筛跳过无候选块后，跨块半行、多字节字符偏移和含独立 `\r` 的正则
/// 匹配结果仍与逐行 `Rope` 完全一致。
#[test]
fn large_text_filtered_scan_matches_rope_across_chunks_and_lone_cr() {
    use crate::document::large::LargeText;

    let filler = "中文填充文本_0123456789_abcdefghijklmnopqrstuvwxyz\n";
    let mut raw = String::new();
    // 先铺满超过一整块（> 128 KiB），让块跳过路径与跨块 carry 同时命中。
    while raw.len() < 131_050 {
        raw.push_str(filler);
    }
    // 故意让 `NEEDLE` 横跨 128 KiB 块边界（131_072）。
    raw.push_str("prefix_NEEDLE_suffix\n");
    // 再跳过一整块无命中区，核对跳过后的行号与字符偏移。
    let mark = raw.len();
    while raw.len() - mark < 150_000 {
        raw.push_str(filler);
    }
    raw.push_str("tail_needle_end\n");
    raw.push_str("lone_cr_a\rb_end\n");

    let path = std::env::temp_dir().join(format!(
        "winc-search-large-filtered-{}.txt",
        std::process::id()
    ));
    std::fs::write(&path, raw.as_bytes()).unwrap();
    let large = LargeText::open(std::fs::File::open(&path).unwrap()).unwrap();
    let _ = std::fs::remove_file(&path);
    let rope = ropey::Rope::from_str(&raw);

    let make = |q: &str, regex: bool| {
        let mut search = query(q);
        search.regex = regex;
        search.ensure_matcher();
        search
    };

    let mut large_lit = make("needle", false);
    large_lit.scan_lines(&large, Resume::default(), Duration::MAX);
    let mut rope_lit = make("needle", false);
    rope_lit.scan_lines(&rope, Resume::default(), Duration::MAX);
    assert_eq!(large_lit.total_matches(), 2);
    assert_eq!(large_lit.matches(), rope_lit.matches());
    assert_eq!(large_lit.lines(), rope_lit.lines());

    // 独立 `\r` 行：大文件按 `\n` 分行（不像 `Rope` 把 `\r` 也当换行），整块预筛必须退回逐行匹配，
    // `.` 仍能匹配独立 `\r` 且字符偏移准确。
    let mut large_cr = make(r"a.b", true);
    large_cr.scan_lines(&large, Resume::default(), Duration::MAX);
    let cr_byte = raw.find("a\rb").unwrap();
    let cr_char = raw[..cr_byte].chars().count();
    let cr_line = raw[..cr_byte].bytes().filter(|&b| b == b'\n').count();
    assert_eq!(large_cr.total_matches(), 1);
    assert_eq!(large_cr.matches(), &[(cr_char, cr_char + 3)]);
    assert_eq!(large_cr.lines(), &[cr_line]);
}
