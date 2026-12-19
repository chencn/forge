use super::*;

/// 返回 `pattern` 转换成的正则。
fn regex(pattern: &str) -> String {
    translate(pattern, false, false).unwrap().regex
}

#[test]
fn lookarounds_and_match_bounds_use_groups() {
    assert_eq!(regex(r"foo\(bar\)\@="), "foo(?=(bar))");
    assert_eq!(regex(r"\(foo\)\@<!bar"), "(?<!(foo))bar");
    assert_eq!(regex(r"foo\zsbar\zebaz"), "(?<=foo)bar(?=baz)");
}
