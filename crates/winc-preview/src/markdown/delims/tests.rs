//! `delims` 的测试：LaTeX 定界符换成 `$$`、跳过的地方，以及解析出的公式。

use super::*;

#[test]
fn unclosed_openers_only_search_their_paragraph() {
    // 很多没有收尾的 `\[`：每个只在自己那一段里找，不扫到文末。
    let line = "\\[1] 参考文献\n\n";
    let text = line.repeat(20_000);
    let started = std::time::Instant::now();
    assert!(matches!(mask(&text), Cow::Borrowed(_)));
    assert!(
        started.elapsed() < std::time::Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );
    // 收尾在下一段的不算。
    assert_eq!(mask("\\(x\n\ny\\)"), "\\(x\n\ny\\)");
    assert_eq!(mask("\\begin{equation"), "\\begin{equation");
}
