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
