//! 工具自动选择的测试：总是使用的预设、最近的迹象优先、只按声明的依赖判断、项目内程序的查找，
//! 以及 Rust 版次的判定。

use super::*;
use crate::test_util::scratch;
use crate::tools::format::tests::fake_tool;

#[test]
fn plugin_folders_replace_the_default_ones_and_find_windows_scripts() {
    let root = scratch("find-local-bin");
    let deep = root.join("a/b");
    std::fs::create_dir_all(&deep).unwrap();
    let script = |dir: &str, name: &str| fake_tool(&root.join(dir), name, "cat");
    let bins = ["tools/bin".to_owned()];
    let find = |name| search_project(&mut Files::default(), name, &deep, true, Some(&bins));
    script("node_modules/.bin", "fmt.exe");
    assert_eq!(find("fmt.exe"), None);
    // Windows 上 `bin` 也按 `Scripts` 查找，`.exe` 之外也试 `.cmd`、`.bat`。
    let scripts = script("a/tools/Scripts", "fmt.cmd");
    assert_eq!(find("fmt.exe"), Some((scripts, root.join("a"))));
    let bin = script("a/tools/bin", "fmt.bat");
    assert_eq!(find("fmt.exe"), Some((bin, root.join("a"))));
}

#[test]
fn finds_an_extensionless_formatter_on_a_unix_ssh_host() {
    let target = crate::test_util::loopback("unix-project-formatter");
    let root = scratch("remote-project-bin");
    let project = root.join("project");
    let src = project.join("src");
    fake_tool(&src.join("node_modules/.bin"), "prettier.cmd", "exit 1");
    let tool = fake_tool(&project.join("node_modules/.bin"), "prettier", "cat");
    let remote =
        |path: &Path| winc_backend::virtual_path(&target, &winc_backend::host_path::wire(path));
    assert_eq!(
        find_in_project("prettier", &remote(&src)),
        Some(remote(&tool))
    );
    winc_backend::remote::disconnect(&target);
}
