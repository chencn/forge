//! `latex` 的测试：转换出的 Markdown 和原文各行对应的结果行。

use super::*;

fn md(text: &str) -> String {
    to_markdown(text).markdown
}

#[test]
fn deep_nesting_and_unclosed_input_do_not_panic() {
    // 超过嵌套上限的一层整个跳过。
    let deep = format!("{}x{}", "{".repeat(5000), "}".repeat(5000));
    assert!(!md(&deep).contains(['{', '}']));
    for text in [
        "\\begin{itemize}\n\\item a",
        "$x",
        "\\textbf{a",
        "\\begin{tabular}{l",
        "\\",
    ] {
        let _ = md(text);
    }
}
