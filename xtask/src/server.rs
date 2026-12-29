//! 构建远端服务进程（`winc-server`）。
//!
//! 服务进程与安装包所在的系统无关：连接时按远端主机的系统上传对应的一个。发布时它们不放进
//! 安装包，而是作为单独的发布文件，应用按需下载（见 `release/common/servers.mjs`）；自己构建的
//! 应用包带上它们（见 `dmg.rs`）。
//!
//! Linux 的目标静态链接 musl，不依赖远端的系统库；没有 C 代码，用 Rust 自带的链接器即可在任何
//! 系统上构建。macOS 的两个目标要 Apple 的 SDK 才能链接，在 macOS 上可直接构建，在 Linux 等
//! 系统上配置好对应的交叉链接器（`CARGO_TARGET_*_APPLE_DARWIN_LINKER`）时也可构建；Windows
//! 的两个目标要 MSVC 的链接器，只能在 Windows 上构建；不满足条件的目标会跳过。发布时由 Linux
//! 和 Windows 的构建机分别产出。

use std::path::PathBuf;
use std::process::Command;

use crate::{root, run};

/// 各个架构的构建目标，以及程序的文件名。
///
/// 文件名的后缀是该系统上 `uname -s` 与 `uname -m` 的输出以 `-` 相连，连接时按它选取；Windows
/// 主机上是 `Windows-` 加上架构（`x86_64`、`aarch64`），与 `uname` 无关。文件名不带 `.exe`：
/// 上传到 Windows 主机时才加上。
pub const PROGRAMS: [(&str, &str); 6] = [
    ("x86_64-unknown-linux-musl", "winc-server-Linux-x86_64"),
    ("aarch64-unknown-linux-musl", "winc-server-Linux-aarch64"),
    ("aarch64-apple-darwin", "winc-server-Darwin-arm64"),
    ("x86_64-apple-darwin", "winc-server-Darwin-x86_64"),
    ("x86_64-pc-windows-msvc", "winc-server-Windows-x86_64"),
    ("aarch64-pc-windows-msvc", "winc-server-Windows-aarch64"),
];

/// 构建好的程序所在的目录，打包脚本从这里取用。
pub fn dir() -> PathBuf {
    root().join("target/remote-server")
}

/// 返回链接 `target` 是否只能在 macOS 上进行：链出 Mach-O 要用 Apple 的 SDK。
fn needs_macos(target: &str) -> bool {
    target.ends_with("-apple-darwin")
}

/// 返回链接 `target` 是否只能在 Windows 上进行：要用 MSVC 的链接器和 Windows SDK。
fn needs_windows(target: &str) -> bool {
    target.ends_with("-windows-msvc")
}

/// 返回目标是静态链接的 musl：这类目标不经过系统的链接器，用 Rust 自带的那个。
fn static_musl(target: &str) -> bool {
    target.ends_with("-linux-musl")
}

/// 返回 `cargo` 用 `linker` 链接 `target` 时读取的环境变量名。
fn linker_env(target: &str) -> String {
    format!(
        "CARGO_TARGET_{}_LINKER",
        target.to_uppercase().replace('-', "_")
    )
}

/// 返回当前主机是否已配置 `target` 的交叉链接器（如通过 `macos-cross-action` 导出的变量）。
fn has_cross_linker(target: &str) -> bool {
    std::env::var_os(linker_env(target)).is_some_and(|value| !value.is_empty())
}

/// 返回是否要构建这个目标：`only` 为空时全部构建，否则只构建目标或文件名中含有其中一项的（如
/// `cargo xtask server darwin`），不分大小写。
fn wanted(target: &str, name: &str, only: &[String]) -> bool {
    only.is_empty()
        || only.iter().any(|word| {
            let word = word.to_lowercase();
            target.to_lowercase().contains(&word) || name.to_lowercase().contains(&word)
        })
}

/// 构建各个架构的服务进程，放进 [`dir`]，返回该目录。
///
/// `only` 为空时构建 [`PROGRAMS`] 中的全部目标；只能在 macOS 上构建的目标在其他系统上跳过。
///
/// # Errors
///
/// 无法安装构建目标、构建失败、复制失败，或 `only` 没有选中任何可以在这里构建的目标时返回错误
/// 描述。
pub fn build(only: &[String]) -> Result<PathBuf, String> {
    let out = dir();
    std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    let mut built = 0;
    for (target, name) in PROGRAMS {
        if !wanted(target, name, only) {
            continue;
        }
        if needs_macos(target) && !cfg!(target_os = "macos") && !has_cross_linker(target) {
            println!(
                "跳过 {name}：链接 Mach-O 需要 Apple 的 SDK（在 macOS 上构建，或配置 {}）",
                linker_env(target)
            );
            continue;
        }
        if needs_windows(target) && !cfg!(windows) {
            println!("跳过 {name}：链接需要 MSVC，只能在 Windows 上构建");
            continue;
        }
        run(Command::new("rustup").args(["target", "add", target]))?;
        let mut command = Command::new(env!("CARGO"));
        command
            .args(["build", "--release", "--locked", "-p", "winc-server"])
            .args(["--target", target])
            .current_dir(root());
        if static_musl(target) {
            command.env(linker_env(target), "rust-lld");
        }
        run(&mut command)?;
        let file = match needs_windows(target) {
            true => "winc-server.exe",
            false => "winc-server",
        };
        let program = root()
            .join("target")
            .join(target)
            .join("release")
            .join(file);
        std::fs::copy(&program, out.join(name))
            .map_err(|e| format!("无法复制 {}：{e}", program.display()))?;
        built += 1;
    }
    if built == 0 {
        return Err("没有构建任何服务进程：目标都被跳过了".into());
    }
    Ok(out)
}
