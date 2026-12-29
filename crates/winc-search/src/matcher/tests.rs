//! 匹配器的测试：哪些正则跨行查找、放宽后的正则、整块查找候选位置。

use super::*;

#[test]
fn replacement_expands_backslash_and_dollar_groups() {
    for pattern in [r"(?<word>Test)\s(\d)", r"(?=Test)(?<word>Test)\s(\d)"] {
        let regex = Pattern::new(pattern, false, false).unwrap();
        for (template, expected) in [
            (r"\1 5", "Test 5"),
            (r"\2 \1", "2 Test"),
            (r"\0 \10 \1x", "Test 2 Test0 Testx"),
            (r"\\1 \\\1 \9 \90", r"\1 \Test \9 \90"),
            (r"$2 ${word} <$9> $$\1 $\1", "2 Test <> $Test $Test"),
            (r"$1_id $2级 $$1x", "Test_id 2级 $1x"),
            (r"甲\n\1\t\q\", "甲\r\nTest\t\\q\\"),
        ] {
            let template = Replacement::new(template, "\r\n", &regex);
            assert_eq!(
                regex.expand_first("Test 2", &template).as_deref(),
                Some(expected)
            );
        }
    }

    let regex = Pattern::new("(a)(b)(c)(d)(e)(f)(g)(h)(i)(j)", false, false).unwrap();
    let template = Replacement::new(r"\10 \9 $10", "\n", &regex);
    assert_eq!(
        regex.expand_first("abcdefghij", &template).as_deref(),
        Some("a0 i j")
    );
}

#[test]
fn replacement_distinguishes_missing_and_unmatched_groups() {
    for pattern in [r"(a)?b", r"(?=b)(a)?b"] {
        let regex = Pattern::new(pattern, false, false).unwrap();
        let template = Replacement::new(r"<\1><\2><$2>", "\n", &regex);
        assert_eq!(
            regex.expand_first("b", &template).as_deref(),
            Some(r"<><\2><>")
        );
    }
}

#[test]
fn empty_matches_follow_regex_iteration() {
    let options = Options {
        case_sensitive: true,
        whole_word: false,
        regex: true,
    };
    let find = |pattern, text| {
        let matcher = Matcher::new(pattern, options).unwrap().with_empty_matches();
        let mut actual = Vec::new();
        let _ = matcher.find_all(text, |start, end| {
            actual.push((start, end));
            ControlFlow::Continue(())
        });
        actual
    };
    for (pattern, text) in [
        ("a*", "aa中a🙂b"),
        ("a*?", "🙂aa中"),
        (r"\b", "éx 中"),
        ("^$", ""),
    ] {
        let regex = Regex::new(pattern).unwrap();
        let expected: Vec<_> = regex
            .find_iter(text)
            .map(|m| (m.start(), m.end()))
            .collect();
        assert_eq!(find(pattern, text), expected, "{pattern}");
    }
    assert_eq!(find("a|(?=x)", "ax中x"), [(0, 1), (5, 5)]);
}

#[test]
fn joined_empty_matches_use_document_offsets_without_duplicates() {
    let options = Options {
        case_sensitive: true,
        whole_word: false,
        regex: true,
    };
    let (text, starts) = crate::lines::joined_text("中a\r\n\r\nx\n");
    let matcher = Matcher::new(r"a\n|^|$", options)
        .unwrap()
        .with_empty_matches();
    let mut actual = Vec::new();
    matcher.scan_joined(&text, &starts, |m| {
        actual.push((m.line, m.last, m.range));
        ControlFlow::Continue(())
    });
    assert_eq!(
        actual,
        [
            (0, 0, (0, 0)),
            (0, 0, (1, 4)),
            (2, 2, (6, 6)),
            (2, 2, (7, 7)),
            (3, 3, (8, 8))
        ]
    );
}
