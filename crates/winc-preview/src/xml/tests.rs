//! `xml` 的测试：嵌套层数的统计、带标签的实体，以及实体的还原。

use super::*;

#[test]
fn entities_that_expand_to_tags_are_found() {
    assert!(!declares_markup("<p>a &amp; b</p>"));
    assert!(!declares_markup(
        r#"<!DOCTYPE html [<!ENTITY nbsp "&#160;"><!ENTITY name 'Winc'>]><html/>"#
    ));
    assert!(declares_markup(
        r#"<!DOCTYPE html [<!ENTITY a "<b>&a0;</b>">]><html/>"#
    ));
    assert!(declares_markup(
        r#"<!DOCTYPE html [<!ENTITY ok "x"><!ENTITY a '&#60;b>&#x3c;/b>'>]><html/>"#
    ));
    assert!(declares_markup(
        "<!DOCTYPE html [<!-- <!ENTITY \" --><!ENTITY a '<b></b>'>]><html/>"
    ));
    // 声明没有写完：没有可以展开的值。
    assert!(!declares_markup("<!DOCTYPE html [<!ENTITY a "));
}

/// 少算层数的文件会让按层递归的解析器耗尽栈，进程随之中止。
#[test]
fn a_doctype_or_comment_does_not_hide_nested_elements() {
    let deep = "<b>".repeat(MAX_NESTING + 1);
    for prefix in [
        "<!DOCTYPE b [<!-- [ -->]>",
        "<!DOCTYPE b [<!ENTITY a \"[\">]>",
        "<!DOCTYPE b [<!ELEMENT ' >]>",
        "<!DOCTYPE b SYSTEM \"[\">",
        "<!--><![CDATA[-->",
    ] {
        for tail in ["", "]>"] {
            let text = format!("{prefix}{deep}{tail}");
            assert!(nesting_exceeds(&text, MAX_NESTING), "{prefix}{tail}");
        }
        let shallow = format!("{prefix}<b></b>");
        assert!(!nesting_exceeds(&shallow, MAX_NESTING), "{prefix}");
    }
}
