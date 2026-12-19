use super::*;

const fn range(line: i64, col: Option<usize>, end: (usize, Option<usize>)) -> TargetPos {
    TargetPos {
        line,
        col,
        end: Some(end),
    }
}

#[test]
fn positions_after_a_path_are_split_off() {
    let cases: &[(&str, &str, Option<TargetPos>)] = &[
        ("src/a.rs:42", "src/a.rs", Some(TargetPos::line(42))),
        (
            "src/a.rs:42:7",
            "src/a.rs",
            Some(TargetPos::point(42, Some(7))),
        ),
        (
            "src/a.rs:10-20",
            "src/a.rs",
            Some(range(10, None, (20, None))),
        ),
        (
            "a.rs:10:5-12:8",
            "a.rs",
            Some(range(10, Some(5), (12, Some(8)))),
        ),
        ("a.rs#L10", "a.rs", Some(TargetPos::line(10))),
        ("a.rs#10", "a.rs", Some(TargetPos::line(10))),
        ("a.rs#L10-L20", "a.rs", Some(range(10, None, (20, None)))),
        (
            "a.rs#L10C5-L20C3",
            "a.rs",
            Some(range(10, Some(5), (20, Some(3)))),
        ),
        ("a.ts(3,15)", "a.ts", Some(TargetPos::point(3, Some(15)))),
        ("a.ts (3, 15)", "a.ts", Some(TargetPos::point(3, Some(15)))),
        ("A.cs:line 42", "A.cs", Some(TargetPos::line(42))),
        (
            r"C:\src\a.rs:10:5",
            r"C:\src\a.rs",
            Some(TargetPos::point(10, Some(5))),
        ),
        // 不是位置的写法保持原样。
        ("README.md#overview", "README.md", None),
        ("C:10", "C:10", None),
        (":10", ":10", None),
        ("a.rs:", "a.rs:", None),
        ("a.rs:x", "a.rs:x", None),
    ];
    for &(text, path, pos) in cases {
        let expected = (if pos.is_some() { path } else { text }, pos);
        assert_eq!(split_position(text), expected, "{text:?}");
    }
}

#[test]
fn targets_resolve_to_ranges_within_the_text() {
    let text = ropey::Rope::from_str("first\nsecond line\nthird\n");
    let cases: &[(TargetPos, (usize, usize))] = &[
        (TargetPos::line(2), (6, 6)),
        (TargetPos::point(2, Some(3)), (8, 8)),
        // 超出的行号、列号取到末尾，负数行号从末尾倒数（末尾的空行算一行）。
        (TargetPos::line(99), (24, 24)),
        (TargetPos::point(1, Some(99)), (5, 5)),
        (TargetPos::line(-2), (18, 18)),
        (range(1, None, (2, None)), (0, 17)),
        (range(2, Some(1), (2, Some(7))), (6, 12)),
        (range(3, None, (1, None)), (18, 18)),
    ];
    for &(target, expected) in cases {
        assert_eq!(target.resolve(&text), expected, "{target:?}");
    }
}
