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
