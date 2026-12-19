//! JSON 编解码测试，覆盖转义、数组遍历和格式校验。

use super::*;

/// 验证普通字符串借用原文，带转义的 Unicode 字符串可往返编解码。
#[test]
fn borrowed_strings_and_escaped_unicode_round_trip() {
    assert!(matches!(
        Value::parse(r#""汉字🙂""#).unwrap().string(),
        Some(Cow::Borrowed("汉字🙂"))
    ));
    let value = Value::parse(r#""\ud83d\ude42\u4e2d\"\\\/\b\f\n\r\t\u0000""#).unwrap();
    let expected = "🙂中\"\\/\u{8}\u{c}\n\r\t\0";
    assert_eq!(value.string().as_deref(), Some(expected));
    let mut output = String::new();
    string(&mut output, expected);
    assert_eq!(
        Value::parse(&output).unwrap().string().as_deref(),
        Some(expected)
    );
}

/// 验证未配对的 UTF-16 代理项解码为替代字符，其后的转义仍按原样解码。
#[test]
fn lone_surrogate_escapes_decode_as_replacement_characters() {
    for (input, expected) in [
        (r#""\uD83D""#, "\u{fffd}"),
        (r#""a\uD83Db""#, "a\u{fffd}b"),
        (r#""\uD83D\u0041""#, "\u{fffd}A"),
        (r#""\uD83D\uD83D\uDE42""#, "\u{fffd}🙂"),
        (r#""\uDE42\uD83D""#, "\u{fffd}\u{fffd}"),
        (r#""\uD83D\n""#, "\u{fffd}\n"),
    ] {
        let value = Value::parse(input).unwrap_or_else(|| panic!("{input:?}"));
        assert_eq!(value.string().as_deref(), Some(expected), "{input:?}");
    }
}

/// 验证非法数值、字符串和容器被拒绝，嵌套过深时停止解析。
#[test]
fn rejects_invalid_json_and_excessive_nesting() {
    for input in [
        "01",
        "-.7",
        "1.",
        "1e+",
        "[1,]",
        "{\"a\":1,}",
        "{1:2}",
        r#""\uD83D\uZZZZ""#,
        r#""\🙂""#,
        "\"\n\"",
        "true false",
        "\u{c}1",
    ] {
        assert!(Value::parse(input).is_none(), "{input:?}");
    }
    let deep = format!("{}0{}", "[".repeat(129), "]".repeat(129));
    assert!(Value::parse(&deep).is_none());
}
