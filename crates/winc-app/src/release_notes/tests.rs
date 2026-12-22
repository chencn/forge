//! 更新日志的测试：按版本取舍，以及图片和 HTML 的失效。

use super::*;

#[test]
fn images_and_html_are_made_inert_outside_code() {
    let made = |text: &str| inert(text);
    assert_eq!(
        made("- ![图](https://a.example/x.png)\n"),
        "- \\![图](https://a.example/x.png)\n"
    );
    assert_eq!(
        made("<img src=\"https://a.example/x\">\n"),
        "&lt;img src=\"https://a.example/x\">\n"
    );
    // 行内代码和围栏代码块中的内容不变。
    assert_eq!(
        made("输入 `- [ ` 和 `<kbd>`！\n"),
        "输入 `- [ ` 和 `<kbd>`！\n"
    );
    assert_eq!(made("``a ` <b>`` <i>\n"), "``a ` <b>`` &lt;i>\n");
    assert_eq!(
        made("```\n<b> ![x](y)\n```\n<b>\n"),
        "```\n<b> ![x](y)\n```\n&lt;b>\n"
    );
    // 没有结束的反引号是普通文字，其后的内容仍然处理。
    assert_eq!(made("a ` <b>\n"), "a ` &lt;b>\n");
    // 链接、加粗和感叹号不受影响。
    let plain = "- **加粗**、[链接](https://github.com/chencn/forge/releases)，完成！\n";
    assert_eq!(made(plain), plain);
}

/// GitHub releases 列表整理成按版 Markdown：跳过草稿和预发布，标签去掉 `v`。
#[test]
fn github_releases_become_versioned_markdown() {
    let json = r#"[
      {"tag_name":"v2.0.3","draft":true,"prerelease":false,"published_at":"2026-12-22T00:00:00Z","body":"草稿"},
      {"tag_name":"v2.0.2","draft":false,"prerelease":false,"published_at":"2026-12-20T00:00:00Z","body":"- 修复甲"},
      {"tag_name":"2.0.1","draft":false,"prerelease":true,"published_at":"2026-12-19T00:00:00Z","body":"预发布"},
      {"tag_name":"v2.0.0","draft":false,"prerelease":false,"published_at":null,"body":""}
    ]"#;
    let text = from_github_releases(json.as_bytes()).unwrap();
    assert!(text.contains("## 2.0.2 \u{b7} 2026-12-20"), "{text}");
    assert!(text.contains("- 修复甲"), "{text}");
    assert!(text.contains("## 2.0.0"), "{text}");
    assert!(!text.contains("草稿") && !text.contains("预发布"), "{text}");
    // 取舍逻辑在整理后的文本上照常工作。
    let chosen = select(&text, &Scope::Since(Some("2.0.0".into())), "2.0.2", "缺").unwrap();
    assert!(
        chosen.contains("2.0.2") && !chosen.contains("## 2.0.0"),
        "{chosen}"
    );
    assert_eq!(from_github_releases(b"{}"), None);
    assert_eq!(from_github_releases(b"[]"), None);
}
