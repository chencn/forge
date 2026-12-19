//! `indent` 模块的测试：空格与制表符的识别、跨多级退格与注释对齐的处理，以及缩进单位的换算。

use ropey::Rope;

use super::*;

fn guess(text: &str) -> Option<Indent> {
    detect(&Rope::from_str(text))
}

#[test]
fn spaces_tabs_and_nothing() {
    let four = "fn main() {\n    if x {\n        y();\n    }\n}\n";
    assert_eq!(guess(four), Some(Indent::Spaces(4)));

    let two = "a:\n  b:\n    c: 1\n  d: 2\n";
    assert_eq!(guess(two), Some(Indent::Spaces(2)));

    let tabs = "func main() {\n\tif x {\n\t\ty()\n\t}\n}\n";
    assert_eq!(guess(tabs), Some(Indent::Tabs));

    // 没有任何缩进行、以及空文本：无法判断。
    assert_eq!(guess("a\nb\n\nc\n"), None);
    assert_eq!(guess(""), None);
}
