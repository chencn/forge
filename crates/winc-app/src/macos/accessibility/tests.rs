//! `accessibility` 的测试：添加的方法与 `AppKit` 中的声明签名一致、每个类只添加一次。

use super::*;
use crate::macos::tests::method_encoding;

#[test]
fn added_methods_match_appkit_and_are_added_once() {
    let flag = format!("{}@:", Bool::ENCODING);
    let range = format!("{}@:", NSRange::ENCODING);
    for (selector, encoding) in [
        (sel!(isAccessibilityElement), flag.as_str()),
        (sel!(accessibilityRole), "@@:"),
        (sel!(accessibilitySelectedText), "@@:"),
        (sel!(accessibilitySelectedTextRange), range.as_str()),
    ] {
        assert_eq!(method_encoding(c"NSView", selector, true), encoding);
    }

    let class = objc2::runtime::ClassBuilder::new(c"WincAccessibilityTestView", class!(NSView))
        .unwrap()
        .register();
    add_methods(class);
    let imp = class
        .instance_method(sel!(accessibilitySelectedText))
        .unwrap()
        .implementation();
    // 再次添加不替换已有的实现。
    add_methods(class);
    let again = class
        .instance_method(sel!(accessibilitySelectedText))
        .unwrap()
        .implementation();
    assert_eq!(imp as usize, again as usize);
    let element = class.instance_method(sel!(isAccessibilityElement)).unwrap();
    // SAFETY: 方法是 `add_methods` 添加的 `is_element`，其签名与 `Flag` 一致。
    let element: Flag = unsafe { std::mem::transmute(element.implementation()) };
    assert_eq!(
        element(std::ptr::null_mut(), sel!(isAccessibilityElement)),
        Bool::YES
    );
}
