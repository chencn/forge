//! 按块读文件的测试：每块只有 [`CHUNK`]（7）字节，`\r\n`、多字节字符、BOM 和超长行都落在块的
//! 边界上，搜出的与整个文件一次解码、逐行匹配的结果相同。

use std::sync::atomic::AtomicBool;

use super::*;
use crate::matcher::Options;

#[test]
fn large_gb18030_search_uses_decoded_columns_after_an_ascii_header() {
    let path = std::env::temp_dir().join(format!("winc-search-gb18030-{}.tab", std::process::id()));
    // ASCII 行长于识别样本，编码线索都在其后。匹配前的 emoji 在原文件中占四字节。
    let mut bytes = vec![b'a'; 128 << 10];
    bytes.push(b'\n');
    let text = "模型表文件😀中文名称\r\n";
    let (encoded, _, _) = encoding_rs::GB18030.encode(text);
    bytes.extend_from_slice(&encoded);
    bytes.extend_from_slice(b"END\n");
    bytes.resize(LARGE_FILE as usize + 1, b' ');
    std::fs::write(&path, bytes).unwrap();
    let matcher = Matcher::new(
        "中文名称|END",
        Options {
            case_sensitive: true,
            whole_word: false,
            regex: true,
        },
    )
    .unwrap();
    let (matches, lossy) =
        search_file(&matcher, &mut Vec::new(), &path, 1, &AtomicBool::new(false)).unwrap();
    assert!(!lossy);
    assert_eq!(matches.len(), 1);
    assert_eq!((matches[0].line, matches[0].cols.clone()), (1, 6..10));
    std::fs::remove_file(path).unwrap();
}

/// 同一行多处匹配以及跨不同缩进行的多处匹配，缓存行尾与缩进后仍保持精确的预览与高亮范围。
#[test]
fn cached_line_bounds_and_indent_preserve_previews_across_lines() {
    let source = "    foo bar foo\n  baz foo\n\t\tfoo";
    let multiline = Matcher::new(
        r"foo|\n\z",
        Options {
            case_sensitive: true,
            whole_word: false,
            regex: true,
        },
    )
    .unwrap();
    assert!(multiline.is_multiline());
    let (joined, starts) = joined_text(source);
    let multi = joined_matches(&multiline, &joined, &starts, 10);

    let single = Matcher::new(
        "foo",
        Options {
            case_sensitive: true,
            whole_word: false,
            regex: false,
        },
    )
    .unwrap();
    let mut plain = Vec::new();
    let _ = for_each_line(source, 0, true, |index, line| {
        collect(&single, index, line, &mut plain, 10)
    });

    assert_eq!(multi, plain);
    let previews: Vec<(&str, &str)> = multi
        .iter()
        .map(|m| (m.preview.as_str(), &m.preview[m.highlight.clone()]))
        .collect();
    assert_eq!(
        previews,
        [
            ("foo bar foo", "foo"),
            ("foo bar foo", "foo"),
            ("baz foo", "foo"),
            ("foo", "foo"),
        ]
    );
}
