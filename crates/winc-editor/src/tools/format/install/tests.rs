//! 安装说明的测试：每个预设都有安装方式、本机可用的命令排在前面、项目内安装优先、路径引用，
//! 以及缺少已知工具时的处理。

use super::*;

#[test]
fn paths_are_quoted_for_the_shell() {
    assert_eq!(shell_quote("/Users/me/my-app"), "/Users/me/my-app");
    assert_eq!(shell_quote("/Users/me/my app"), "'/Users/me/my app'");
    assert_eq!(shell_quote("/tmp/it's"), r"'/tmp/it'\''s'");
}
