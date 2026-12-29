//! WSL 发行版连接：经 `wsl.exe` 在发行版内启动 `winc-server` 引导脚本。

use std::process::Command;

use super::hide_console;

/// 返回在发行版 `distro` 内运行引导命令 `words`（`sh -s -- …`）的命令，从用户的主目录开始。
///
/// 主目录以最前面的 `~` 指定，不支持 `--cd` 的 `wsl.exe` 也接受这种写法。`--exec` 不经用户的
/// shell，参数原样传递。`WSL_UTF8` 使 `wsl.exe` 自身的错误说明以 UTF-8 输出。
pub(super) fn deploy_command(distro: &str, words: &[String]) -> Command {
    let mut command = Command::new("wsl.exe");
    hide_console(&mut command);
    command
        .args(["~", "-d", distro, "--exec"])
        .args(words)
        .env("WSL_UTF8", "1");
    command
}
