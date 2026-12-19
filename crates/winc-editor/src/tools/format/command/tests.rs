//! 格式化命令拆分的测试：按空白与引号拆参数、`~/` 展开，以及占位符展开后仍是同一个参数。

use super::*;

#[test]
fn placeholders_stay_one_argument() {
    let file = Path::new("/tmp/有 空格/it's $(x).rs");
    assert_eq!(
        expand("--stdin-filepath={file}", file, None, None),
        OsString::from("--stdin-filepath=/tmp/有 空格/it's $(x).rs")
    );
    assert_eq!(expand("{rust-edition}", file, None, Some("2024")), "2024");
    assert_eq!(expand("{rust-edition}", file, None, None), "2021");
    assert_eq!(expand("{a: .b}", file, None, None), "{a: .b}");
    assert_eq!(
        expand("{file}:{file}", Path::new("a"), None, None),
        OsString::from("a:a")
    );
    let temp = Path::new("/tmp/.winc 1.fs");
    assert_eq!(
        expand("--out={temp-file}", file, Some(temp), None),
        OsString::from("--out=/tmp/.winc 1.fs")
    );
    assert_eq!(expand("{temp-file}", file, None, None), "{temp-file}");
}
