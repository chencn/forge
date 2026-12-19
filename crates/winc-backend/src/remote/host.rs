//! 远端主机的系统和登录 shell：连接时由引导脚本得知，在主机上运行命令、启动终端时按它选择写法。

use std::sync::PoisonError;

use crate::Target;

/// 远端主机的系统和登录 shell 的种类：在主机上运行命令、启动终端时按它选择写法。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Host {
    /// 未识别操作系统的 Unix 主机。
    Unix,
    /// macOS 主机。
    Macos,
    /// Linux 主机。
    Linux,
    /// Windows 主机；路径的写法见 [`host_path`](crate::host_path)。
    Windows(Shell),
}

/// Windows 主机上 `ssh` 交给命令行的登录 shell。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shell {
    /// cmd（OpenSSH 服务的默认值）。
    Cmd,
    /// Windows PowerShell 或 PowerShell。
    PowerShell,
    /// Git Bash、MSYS2、Cygwin 等 POSIX shell。
    Posix,
}

impl Host {
    /// 是否为 Windows 主机。
    pub fn is_windows(self) -> bool {
        matches!(self, Self::Windows(_))
    }

    /// 登录 shell 是否为 POSIX shell：Unix 主机，或在 Windows 主机上用 Git Bash 等登录。
    pub fn posix_shell(self) -> bool {
        matches!(
            self,
            Self::Unix | Self::Macos | Self::Linux | Self::Windows(Shell::Posix)
        )
    }
}

/// 返回 `target` 上的系统和登录 shell；没有登记连接时返回 `None`。不等待网络，可以在界面线程
/// 上调用。
pub fn host(target: &Target) -> Option<Host> {
    let connections = super::CONNECTIONS
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    (connections.as_ref())
        .and_then(|all| all.get(target))
        .map(|connection| connection.host)
}

/// 返回 `target` 上的处理器架构，写法与 `std::env::consts::ARCH` 相同，只有 `x86_64` 与
/// `aarch64` 两种。没有登记连接或架构未识别时返回 `None`。不等待网络，可以在界面线程上调用。
pub fn arch(target: &Target) -> Option<&'static str> {
    let connections = super::CONNECTIONS
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    (connections.as_ref())
        .and_then(|all| all.get(target))
        .and_then(|connection| connection.arch)
}
