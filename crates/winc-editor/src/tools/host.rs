//! 路径所在的主机：本机，或经 `winc-server` 连接的远端主机（SSH、Docker、WSL）。
//!
//! 在路径所在的主机上运行的程序（`git` 等）使用该主机上的路径写法，输出的也是该主机上的路径。
//! 本模块在两种写法之间换算，调用方不区分主机的种类；远端主机的换算见 `winc_backend`。

use std::path::{Path, PathBuf};

/// 两个路径是否位于同一系统（都在本机，或都在同一个远端目标上）。
#[must_use]
pub fn same_host(a: &Path, b: &Path) -> bool {
    winc_backend::locate(a).map(|at| at.target) == winc_backend::locate(b).map(|at| at.target)
}

/// 把在 `root` 所在主机上运行的程序输出的路径 `text` 转换为本程序使用的路径。
///
/// 绝对路径按该主机上的路径处理（Windows 主机上是 `C:\…` 等写法）；其余路径相对于 `root`。
#[must_use]
pub fn resolve(root: &Path, text: &str) -> PathBuf {
    if let Some(remote) = winc_backend::locate(root) {
        let absolute = match on_windows(&remote) {
            true => winc_backend::host_path::from_windows_text(text),
            false => text.starts_with('/').then(|| text.as_bytes().to_vec()),
        };
        if let Some(wire) = absolute {
            return winc_backend::virtual_path(&remote.target, &wire);
        }
    }
    let path = Path::new(text);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        root.join(path)
    }
}

/// 返回把 `path` 传给在 `root` 所在主机上运行的程序时使用的写法。
///
/// 两者不在同一主机上时无法换算，返回 `path` 原样的文本；程序找不到该路径并报错。
#[must_use]
pub fn arg(root: &Path, path: &Path) -> String {
    match (winc_backend::locate(root), winc_backend::locate(path)) {
        (Some(root), Some(remote)) if root.target == remote.target => {
            let windows = on_windows(&remote)
                .then(|| winc_backend::host_path::windows_text(&remote.path))
                .flatten();
            windows.unwrap_or_else(|| String::from_utf8_lossy(&remote.path).into_owned())
        }
        _ => path.to_string_lossy().into_owned(),
    }
}

/// 在 Unix 主机（含 WSL 发行版）上按 `PATH` 查找参数中各程序的 `sh` 脚本，参数从 `$1` 起。
///
/// 每个程序输出一行：[`FOUND`] 加上 `command -v` 的结果，找不到时为空。一个进程查完一批，
/// 不必为每个程序各启动一次 shell。
pub(crate) const FIND_PROGRAMS: &str =
    r#"for n do printf 'winc-found:%s\n' "$(command -v -- "$n" 2>/dev/null)"; done"#;

/// [`FIND_PROGRAMS`] 输出的结果行的前缀：登录脚本可能先输出别的内容。
const FOUND: &str = "winc-found:";

/// 从 [`FIND_PROGRAMS`] 的输出中依次取出 `count` 个程序的路径；`accept` 不接受的结果（别名、
/// 函数、内建命令等）按找不到处理。结果行数不符时无法确定各行对应的程序，返回 `None`。
pub(crate) fn found_programs(
    output: &[u8],
    count: usize,
    accept: impl Fn(&str) -> bool,
) -> Option<Vec<Option<PathBuf>>> {
    let text = String::from_utf8_lossy(output);
    let found: Vec<_> = (text.lines())
        .filter_map(|line| line.strip_prefix(FOUND))
        .map(|path| {
            Some(path.trim())
                .filter(|path| accept(path))
                .map(PathBuf::from)
        })
        .collect();
    (found.len() == count).then_some(found)
}

/// 是否 `remote` 在 Windows 主机上：那里的程序使用 `C:/…` 这样的路径。
fn on_windows(remote: &winc_backend::Location) -> bool {
    winc_backend::remote::host(&remote.target).is_some_and(winc_backend::remote::Host::is_windows)
}
