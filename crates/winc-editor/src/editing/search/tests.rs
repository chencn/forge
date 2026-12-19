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
