//! 用例文件与录制文件格式的测试。

use super::*;

#[test]
fn malformed_files_are_rejected_with_the_line_number() {
    for (source, line) in [
        ("text \"a\"", 1),
        ("case a\ncase a", 2),
        ("case a b", 1),
        ("case", 1),
        ("case a\nbogus 1", 2),
        ("case a\ntext abc", 2),
        ("case a\ntext \"abc", 2),
        ("case a\ntext \"\\q\"", 2),
        ("case a\ntext \"\\u{110000}\"", 2),
        ("case a\ntext \"\\u{41\"", 2),
        ("case a\ncursor 1", 2),
        ("case a\ncursor 1 2 3", 2),
        ("case a\ncursor -1 0", 2),
        ("case a\nkeys", 2),
        ("case a\nkeys x ", 2),
        ("case a\nkeys x\nkeys y", 3),
        ("case a\nkeys x\ntext \"late\"", 3),
        ("case a\n> text \"early\"", 2),
        ("case a\nkeys x\n> reg a z \"x\"", 3),
        ("case a\nkeys x\n> reg a", 3),
        ("case a\nkeys x\n> reg a v \"x\" y", 3),
        ("case a\nkeys x\n> mode n", 3),
        ("case a\nkeys x\nvim 9.1.0", 3),
    ] {
        let error = parse(source).unwrap_err();
        assert!(
            error.starts_with(&format!("第 {line} 行")),
            "{source:?}：{error}"
        );
    }
    assert_eq!(parse("case a\ntext \"x\"").unwrap_err(), "用例 a 缺少 keys");
}
