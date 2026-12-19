//! 查找 `git` 程序的测试：设置的程序、找不到时的原因、本机没有 `git` 时的仓库。

/// 凭据助手的取值交给 shell 执行：路径加单引号，其中的单引号转义，反斜杠换成斜杠。
#[test]
fn the_credential_helper_value_quotes_the_program_for_the_shell() {
    use crate::git::locate::credential_helper_value;
    assert_eq!(
        credential_helper_value("/Applications/Winc.app/Contents/MacOS/winc"),
        "!'/Applications/Winc.app/Contents/MacOS/winc' git-credential"
    );
    assert_eq!(
        credential_helper_value(r"C:\Program Files\Winc\winc.exe"),
        "!'C:/Program Files/Winc/winc.exe' git-credential"
    );
    assert_eq!(
        credential_helper_value("/home/o'neil/winc"),
        r"!'/home/o'\''neil/winc' git-credential"
    );
}
