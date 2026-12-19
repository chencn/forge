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
    // 声明没有写完：没有可以展开的值。
    assert!(!declares_markup("<!DOCTYPE html [<!ENTITY a "));
}
