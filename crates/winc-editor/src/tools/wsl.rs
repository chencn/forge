//! Windows 上 WSL 发行版共享路径（`\\wsl.localhost\<发行版>\…` 与 `\\wsl$\<发行版>\…`）的识别与
//! 换算。
//!
//! 工作区与工具运行统一走 `winc-server` 远端连接（`wsl=<发行版>`），本模块仅保留入口边界（文件
//! 对话框、资源管理器、命令行 `--wsl` 参数）所需的纯路径解析，不启动 `wsl.exe`。

use std::path::{Path, PathBuf};

/// Windows 用于公开 WSL 发行版文件系统的 UNC 主机名（不区分大小写）。
const HOSTS: [&str; 2] = ["wsl.localhost", "wsl$"];

/// 发行版中的一个位置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Location {
    /// 发行版名称。
    pub distro: String,
    /// 发行版内的绝对路径。
    pub path: String,
}

/// 返回 `path` 对应的发行版位置；不是发行版中的路径时返回 `None`。
///
/// 接受 `\\?\UNC\` 前缀和两种斜杠，主机名不区分大小写。
#[must_use]
pub fn locate(path: &Path) -> Option<Location> {
    let text = path.to_string_lossy().replace('/', "\\");
    let verbatim = r"\\?\UNC\";
    let rest = text
        .strip_prefix(verbatim)
        .or_else(|| text.strip_prefix(r"\\"))?;
    let mut parts = rest.split('\\').filter(|part| !part.is_empty());
    let host = parts.next()?;
    if !HOSTS.iter().any(|h| h.eq_ignore_ascii_case(host)) {
        return None;
    }
    let distro = parts.next()?.to_owned();
    let path = parts.fold(String::new(), |path, part| path + "/" + part);
    Some(Location {
        distro,
        path: if path.is_empty() {
            "/".to_owned()
        } else {
            path
        },
    })
}

/// 同 [`locate`]，但仅在 Windows 上生效：其他平台上这种写法不表示发行版中的路径。
#[must_use]
pub fn locate_here(path: &Path) -> Option<Location> {
    if cfg!(windows) { locate(path) } else { None }
}

/// 返回发行版 `distro` 的根目录：优先使用 `wsl.localhost`，早期系统只有 `wsl$`。
#[must_use]
pub fn distro_root(distro: &str) -> PathBuf {
    let current = Path::new(r"\\wsl.localhost").join(distro);
    if winc_backend::fs::is_dir(&current) {
        current
    } else {
        Path::new(r"\\wsl$").join(distro)
    }
}

/// 把发行版 `distro` 中的命令行参数 `path` 转换为本机路径：`/` 开头的是发行版内的绝对路径，相对
/// 路径由启动进程的工作目录决定，原样返回。
#[must_use]
pub fn from_distro(distro: &str, path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy();
    match text.strip_prefix('/') {
        Some(rest) => rest
            .split('/')
            .fold(distro_root(distro), |dir, part| dir.join(part)),
        None => path,
    }
}

/// 在 Windows 上解析指向 WSL 发行版内符号链接的 `UNC` 路径；非 Windows 平台或非 WSL 路径直接返回原路径。
///
/// Windows 的 9P 重定向器无法直接沿 Linux 绝对路径符号链接（如 `/home/…`）或跨边界链式符号链接打开
/// 单个文件，会返回 `ERROR_PATH_NOT_FOUND`。当目标本身无法直接 `metadata` 访问且是符号链接时，先尝试
/// 沿符号链接目标在发行版内逐跳换算，必要时再调用 `wsl.exe` 的 `realpath` 解析。
#[must_use]
pub fn resolve_symlink_here(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        resolve_symlink_windows(path)
    }
    #[cfg(not(windows))]
    {
        path.to_path_buf()
    }
}

/// 把符号链接目标 `target` 结合当前发行版路径 `current` 规整为发行版内的 POSIX 绝对路径。
#[cfg(any(windows, test))]
fn resolve_posix_target(current: &str, target: &str) -> String {
    let target = target.replace('\\', "/");
    let mut parts: Vec<&str> = if target.starts_with('/') {
        Vec::new()
    } else {
        let parent = current.rsplit_once('/').map_or("", |(dir, _)| dir);
        parent.split('/').filter(|p| !p.is_empty()).collect()
    };
    for part in target.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    if parts.is_empty() {
        "/".to_owned()
    } else {
        format!("/{}", parts.join("/"))
    }
}

#[cfg(windows)]
fn resolve_symlink_windows(path: &Path) -> PathBuf {
    use std::os::windows::process::CommandExt;

    /// 启动 `wsl.exe` 时不弹出控制台窗口（`CREATE_NO_WINDOW`）。
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    /// 符号链接最大解析跳数，防止循环链接导致死循环。
    const MAX_HOPS: usize = 40;

    let Some(loc) = locate(path) else {
        return path.to_path_buf();
    };
    if winc_backend::fs::metadata(path).is_ok() {
        return path.to_path_buf();
    }
    let is_symlink =
        winc_backend::fs::symlink_metadata(path).is_ok_and(|meta| meta.kind.is_symlink());
    if !is_symlink {
        return path.to_path_buf();
    }

    // 优先尝试不启动 `wsl.exe` 的纯路径解析：沿 `read_link` 逐跳规整发行版内路径。
    let mut current_unc = path.to_path_buf();
    let mut current_posix = loc.path.clone();
    for _ in 0..MAX_HOPS {
        let Ok(target) = winc_backend::fs::read_link(&current_unc) else {
            break;
        };
        current_posix = resolve_posix_target(&current_posix, &target.to_string_lossy());
        current_unc = from_distro(&loc.distro, PathBuf::from(&current_posix));
        if winc_backend::fs::metadata(&current_unc).is_ok() {
            return current_unc;
        }
        if !winc_backend::fs::symlink_metadata(&current_unc)
            .is_ok_and(|meta| meta.kind.is_symlink())
        {
            break;
        }
    }

    // 若 9P 重定向器未向 `read_link` 暴露完整目标，退回到发行版内的 `realpath`。
    let output = std::process::Command::new("wsl.exe")
        .args(["-d", &loc.distro, "--", "realpath", "--", &loc.path])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    if let Ok(output) = output
        && output.status.success()
    {
        let resolved = String::from_utf8_lossy(&output.stdout);
        let resolved = resolved.trim();
        if resolved.starts_with('/') {
            let unc = from_distro(&loc.distro, PathBuf::from(resolved));
            if winc_backend::fs::metadata(&unc).is_ok() {
                return unc;
            }
        }
    }

    path.to_path_buf()
}

#[cfg(test)]
mod tests {
    use super::resolve_posix_target;

    #[test]
    fn resolve_posix_target_handles_absolute_and_relative_links() {
        assert_eq!(
            resolve_posix_target("/home/alice/work/link.txt", "/etc/hosts"),
            "/etc/hosts"
        );
        assert_eq!(
            resolve_posix_target("/home/alice/work/link.txt", "../notes/./a.txt"),
            "/home/alice/notes/a.txt"
        );
        assert_eq!(
            resolve_posix_target("/home/alice/link", "../../../../etc/passwd"),
            "/etc/passwd"
        );
    }
}
