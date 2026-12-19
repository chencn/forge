//! 程序坞菜单列出的最近项目，以及跳转列表中最近目录的标题和启动参数的测试。

use super::*;

#[test]
fn windows_arguments_are_quoted_and_keep_a_trailing_backslash_literal() {
    assert_eq!(
        argument(Path::new(r"C:\work\my app")),
        r#""C:\work\my app""#
    );
    // 结尾的反斜杠写两遍，否则其后的引号被当作字面量。
    assert_eq!(argument(Path::new(r"C:\")), r#""C:\\""#);
    assert_eq!(
        argument(Path::new(r"\\server\share\")),
        r#""\\server\share\\""#
    );
}
