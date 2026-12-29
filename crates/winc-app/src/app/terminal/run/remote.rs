//! 远端主机上的目录的运行配置：在本机的终端里运行 `ssh`，登录那台主机后进入配置的工作目录，由
//! 那里的 shell 执行命令行。配置的环境变量写进远端的命令，在那台主机上设置，不经本机的进程环境
//! 传递。
//!
//! 远端的命令先经用户在那台主机上的登录 shell 解释，写法按登录 shell 的种类选择，与新建终端相同
//! （见 `helper::remote_launch`、`helper::windows_launch`）。

use std::path::{Path, PathBuf};

use winc_backend::Location;
use winc_backend::remote::{Host, Shell};
use winc_config::RunConfig;
use winc_pty::scripts::single_quoted;

use super::super::helper::{Launch, host_env, posix_dir, remote_command_launch};
use super::super::shells::program_path;
use super::{ShellKind, command_line, quote};

/// 返回远端主机上的目录 `root` 中执行命令行的 shell 的类别：登录 shell 为 PowerShell 或 cmd 的
/// Windows 主机是对应的类别，其余是 POSIX shell。`root` 在本机时返回 `None`。不等待网络。
pub(super) fn host_kind(root: &Path) -> Option<ShellKind> {
    let at = winc_backend::locate(root)?;
    Some(match winc_backend::remote::host(&at.target) {
        Some(Host::Windows(Shell::PowerShell)) => ShellKind::PowerShell,
        Some(Host::Windows(Shell::Cmd)) => ShellKind::Cmd,
        _ => ShellKind::Posix,
    })
}

/// 解析远端工作目录：相对路径以 `root` 为起点，以 `/` 开头的和 Windows 主机上带盘符的是那台
/// 主机上的绝对路径。
pub(super) fn working_directory(config: &RunConfig, root: &Path) -> Option<PathBuf> {
    let cwd = config.cwd.as_deref().unwrap_or(".");
    let target = winc_backend::locate(root)?.target;
    if winc_backend::remote::host(&target).is_some_and(Host::is_windows)
        && let Some(path) = winc_backend::host_path::from_windows_text(cwd)
    {
        return Some(winc_backend::virtual_path(&target, &path));
    }
    winc_backend::resolve(root, cwd)
}

/// 返回在远端主机上的目录 `root` 中运行 `config` 的启动方式，`root` 在本机时返回 `None`。
pub(super) fn remote_run(config: &RunConfig, root: &Path) -> Option<Launch> {
    let dir = working_directory(config, root)?;
    let at = winc_backend::locate(&dir)?;
    let command = match host_kind(root)? {
        ShellKind::PowerShell => powershell(&at, config),
        ShellKind::Cmd => cmd(&at, config),
        _ => posix(&at, config),
    };
    Some(remote_command_launch(&at, command, true))
}

/// 登录 shell 为 POSIX 写法（Unix 主机，或 Windows 主机上的 Git Bash 等）时的远端命令：进入目录，
/// 经 `env` 设置变量（见 [`host_env::posix_env_words`]），再换成用户的 shell 以 `-l -i -c` 执行
/// 命令行。与本机的运行配置一样可以使用别名和配置文件设置的 `PATH`。
///
/// 为这台主机设置了 shell 时用它，否则用那里的 `$SHELL`。整条命令只用各种登录 shell 共有的写法，
/// 目录和命令行包在单引号内。
fn posix(at: &Location, config: &RunConfig) -> String {
    let host = winc_backend::remote::host(&at.target);
    let own = crate::app::remote::hosts::shell(&at.target);
    let fallback = if !at.target.is_ssh() {
        "${SHELL:-/bin/sh}"
    } else {
        "$SHELL"
    };
    let shell = (own.as_deref().and_then(program_path))
        .map_or_else(|| fallback.to_owned(), |shell| single_quoted(&shell));
    let words = host_env::posix_env_words(&at.target, &config.env, true);
    let env = match words.is_empty() {
        true => String::new(),
        false => format!("env{words} "),
    };
    let dir = single_quoted(&posix_dir(at, host));
    let line = single_quoted(&command_line(config, ShellKind::Posix));
    format!("cd {dir} && exec {env}{shell} -l -i -c {line}")
}

/// 返回目录 `at` 在 Windows 主机上的写法（`C:\…`），不是 Windows 的路径时返回 `None`。
fn windows_dir(at: &Location) -> Option<String> {
    winc_backend::host_path::windows_text(&at.path).map(|dir| dir.replace('/', "\\"))
}

/// 登录 shell 为 PowerShell 时的远端命令：先设置变量（见 [`host_env::powershell_env`]），再用
/// `Set-Location` 进入目录，最后是命令行，由登录的 PowerShell 直接执行。无法进入目录时不执行。
fn powershell(at: &Location, config: &RunConfig) -> String {
    let env = host_env::powershell_env(&at.target, &config.env, true);
    let line = command_line(config, ShellKind::PowerShell);
    match windows_dir(at) {
        Some(dir) => {
            let dir = quote(&dir, ShellKind::PowerShell);
            format!("{env}Set-Location -ErrorAction Stop -LiteralPath {dir}; {line}")
        }
        None => format!("{env}{line}"),
    }
}

/// 登录 shell 为 cmd 时的远端命令：先用 `set` 设置变量，再用 `cd /d` 进入目录，最后是命令行，
/// 以 `&&` 连接。
///
/// 变量名和值中 cmd 的特殊字符前加 `^`。`%` 前的 `^` 使 `%名%` 不被展开：命令行中 `%` 之间的名字
/// 带上 `^` 后不是已有的变量，原样保留，之后 `^` 被去掉。`set` 与 `&&` 之间不留空格，否则空格成为
/// 值的一部分。cmd 的一条命令不能跨行，名字或值中有换行的变量无法设置，略过。
fn cmd(at: &Location, config: &RunConfig) -> String {
    let escape = |text: &str| {
        let mut escaped = String::new();
        for c in text.chars() {
            if "^&|<>()%\"!".contains(c) {
                escaped.push('^');
            }
            escaped.push(c);
        }
        escaped
    };
    let mut text = String::new();
    for (name, value) in &config.env {
        if name.contains(['\r', '\n']) || value.contains(['\r', '\n']) {
            continue;
        }
        text.push_str(&format!("set {}={}&& ", escape(name), escape(value)));
    }
    let line = command_line(config, ShellKind::Cmd);
    match windows_dir(at) {
        Some(dir) => format!("{text}cd /d \"{dir}\" && {line}"),
        None => format!("{text}{line}"),
    }
}

#[cfg(test)]
mod tests;
