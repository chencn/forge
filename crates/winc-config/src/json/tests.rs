//! [`Json`] 的测试：解析、嵌套深度上限、转义与序列化。

use super::*;

#[test]
fn nested_values_are_limited_in_depth() {
    // 解析是递归的：一长串 `[` 会耗尽调用栈。
    assert!(Json::parse(&"[".repeat(200)).is_none(), "没闭合的深层嵌套");
    let ok = format!("{}{}", "[".repeat(200), "]".repeat(200));
    assert!(Json::parse(&ok).is_some(), "两百层还行");
    let deep = format!("{}{}", "[".repeat(100_000), "]".repeat(100_000));
    assert!(
        Json::parse(&deep).is_none(),
        "十万层当格式错误，不能把栈用光"
    );
}

#[test]
fn numbers_json_cannot_hold_are_written_as_null() {
    let value = Json::Array(vec![
        Json::Number(f64::NAN),
        Json::Number(f64::INFINITY),
        Json::Number(1.5),
    ]);
    let text = value.write(0);
    assert_eq!(
        Json::parse(&text),
        Some(Json::Array(vec![Json::Null, Json::Null, Json::Number(1.5)]))
    );
}
