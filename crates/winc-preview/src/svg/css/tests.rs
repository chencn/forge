//! `<style>` 中 CSS 的测试：规则索引与层叠顺序、各种选择器的匹配、非法选择器不 panic。

use super::*;

fn matching<'s>(sheet: &'s Sheet, node: Node) -> Vec<(&'s str, &'s str)> {
    sheet.matching(node).collect()
}

#[test]
fn descendant_selectors_do_not_backtrack_forever() {
    // 最近的 `.b` 的父元素不是 `.a`，更上层的 `.b` 的父元素是：需要继续向上查找。
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg"><g class="a"><g class="b"><g class="c"><g class="b"><path/></g></g></g></g></svg>"#;
    let doc = roxmltree::Document::parse(svg).unwrap();
    let path = doc.descendants().find(|n| n.has_tag_name("path")).unwrap();
    let mut sheet = Sheet::default();
    sheet.add(".a > .b path { fill: red } .c > .a path { fill: blue }");
    assert_eq!(matching(&sheet, path), vec![("fill", "red")]);

    // 300 层 `<g>`；选择器含 20 个 `g` 和一个文档中不存在的 `x`。若逐个祖先组合着尝试，
    // 次数会极大，因此必须快速得出不匹配的结论（断言要求 5 秒内）。
    let depth = 300;
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg">{}<path/>{}</svg>"#,
        "<g>".repeat(depth),
        "</g>".repeat(depth)
    );
    let doc = roxmltree::Document::parse(&svg).unwrap();
    let path = doc.descendants().find(|n| n.has_tag_name("path")).unwrap();
    let mut sheet = Sheet::default();
    sheet.add(&format!("x {} path {{ fill: red }}", "g ".repeat(20)));
    let start = std::time::Instant::now();
    assert!(matching(&sheet, path).is_empty());
    assert!(start.elapsed().as_secs() < 5);
}

#[test]
fn malformed_selectors_do_not_panic() {
    // 非 ASCII 类名若按字节切分会切在字符中间；中文类名应原样保留。
    assert_eq!(
        compound("rect.中文").map(|c| c.classes),
        Some(vec!["中文".into()])
    );
    // 无法识别的非 ASCII 字符按一个字符处理并返回 `None`，不 panic。
    assert!(compound("rect[x]é").is_none());
    // `b` 可以是 `i32::MIN`，用 i32 算 `position - b` 会溢出。
    assert_eq!(nth("-1n-2147483648"), Some((-1, i32::MIN)));
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg"><path/><path/></svg>"##;
    let doc = roxmltree::Document::parse(svg).unwrap();
    let mut sheet = Sheet::default();
    sheet.add("path:nth-child(-1n-2147483648) { fill: red }");
    assert!(matching(&sheet, doc.descendants().nth(1).unwrap()).is_empty());
}
