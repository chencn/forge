//! 位置识别的测试：常见编译器的 `文件:行:列` 写法、不误认时间与端口、格数而非字数。

use super::*;

fn found(text: &str) -> Vec<(String, usize, Option<usize>, &str)> {
    let line = Line {
        text: text.into(),
        ..Line::default()
    };
    locations(&line, false)
        .into_iter()
        .map(|l| {
            let cells: String = text.chars().skip(l.start).take(l.end - l.start).collect();
            (l.path, l.line.unwrap(), l.col, &*cells.leak())
        })
        .collect()
}

/// Windows 的盘符路径连同盘符一起认，`\` 也是路径的分隔符。
#[test]
fn windows_paths_keep_the_drive_in_the_target_and_link_span() {
    for (text, path, line, col) in [
        (
            r"D:\work\src\main.rs:10:5",
            r"D:\work\src\main.rs",
            10,
            Some(5),
        ),
        ("C:/work/src/main.rs:10", "C:/work/src/main.rs", 10, None),
        (r"C:\work\Foo.cs(12,3)", r"C:\work\Foo.cs", 12, Some(3)),
        (r"C:\work\Makefile:12", r"C:\work\Makefile", 12, None),
    ] {
        assert_eq!(found(text), [(path.to_owned(), line, col, text)], "{text}");
    }
}

/// 网址在未配对的右括号与全角/中文标点处停止，同时保留网址内部成对的括号。
#[test]
fn urls_stop_at_unmatched_closers_and_cjk_punctuation() {
    let urls = |text: &str| -> Vec<String> {
        let chars: Vec<char> = text.chars().collect();
        scan_urls(&chars).into_iter().map(|(_, _, u)| u).collect()
    };
    assert_eq!(
        urls("[docs](https://example.org/a_(b))see also"),
        ["https://example.org/a_(b)"]
    );
    assert_eq!(
        urls("Docs (https://example.org/guide)。下一步"),
        ["https://example.org/guide"]
    );
    assert_eq!(
        urls("https://example.org/a，https://example.org/b"),
        ["https://example.org/a", "https://example.org/b"]
    );
    assert_eq!(
        urls("http://[::1]:8080/a[0] and {https://example.org/x}y"),
        ["http://[::1]:8080/a[0]", "https://example.org/x"]
    );
}

/// 终端里的纯文本路径识别 `#L行`、`#L行C列` 与行范围锚点，右括号留在链接外；非行号锚点不误认。
#[test]
fn plain_paths_include_line_anchors_and_keep_closers_outside() {
    assert_eq!(
        found("Source (crates/winc-app/src/app/terminal/link.rs#L74)"),
        [(
            "crates/winc-app/src/app/terminal/link.rs".to_owned(),
            74,
            None,
            "crates/winc-app/src/app/terminal/link.rs#L74",
        )]
    );
    assert_eq!(
        found("see src/a.rs#L12C5-L20C9."),
        [("src/a.rs".to_owned(), 12, Some(5), "src/a.rs#L12C5-L20C9")]
    );
    assert!(found("README.md#heading-1").is_empty());
    assert!(found("README.md#1_intro").is_empty());
}
