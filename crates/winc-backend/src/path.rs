//! 虚拟路径：远端主机上的文件在本机的表示，及其与连接目标、远端路径之间的换算。
//!
//! 虚拟路径位于一个本机上不存在、也无法创建的根之下，根由固定前缀和连接目标组成：
//!
//! - Unix：`/dev/null/winc-remote:<目标>/…`。`/dev/null` 是字符设备而不是目录，其下的任何路径
//!   对包括 root 在内的所有用户都以「不是目录」失败，也无法被创建。
//! - Windows：设备命名空间中的 `\\.\winc-remote-<目标>\…`，没有同名的设备。
//!
//! `join`、`parent`、`strip_prefix` 等 `Path` 操作在虚拟路径上与本机路径行为相同。

#[cfg(test)]
mod tests;

use std::borrow::Cow;
use std::io;
use std::path::{Component, Path, PathBuf};

use crate::Target;
use crate::host_path::windows_text;
use crate::remote::{self, Host, Shell};

/// 虚拟根所在的位置（Unix）：一个不是目录的设备文件，见模块说明。
#[cfg(unix)]
const BASE: [&str; 2] = ["dev", "null"];
/// 虚拟根的固定前缀，其后是连接目标。Unix 上以 `:` 结尾：远端路径写作 `主机:/路径`。
#[cfg(unix)]
const PREFIX: &str = "winc-remote:";
/// 虚拟根的固定前缀，其后是连接目标。Windows 的设备名不能含 `:`，以 `-` 结尾。
#[cfg(windows)]
const PREFIX: &str = "winc-remote-";

/// 虚拟路径指向的位置：连接目标和远端主机上的路径。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Location {
    /// 连接目标。
    pub target: Target,
    /// 远端主机上的绝对路径（字节，以 `/` 开头，不含 `.`、`..` 和重复的 `/`；根目录是 `/`）。
    pub path: Vec<u8>,
}

impl Location {
    /// 返回最后一段的名字；根目录没有名字，返回空。
    pub fn name(&self) -> &[u8] {
        let start = self
            .path
            .iter()
            .rposition(|&b| b == b'/')
            .map_or(0, |at| at + 1);
        &self.path[start..]
    }

    /// 返回相对于目录 `root` 的路径（不以 `/` 开头，就是 `root` 本身时为空）；不在同一连接上
    /// 或不在 `root` 之下时返回 `None`。
    pub fn relative_to(&self, root: &Location) -> Option<&[u8]> {
        if self.target != root.target {
            return None;
        }
        let rest = self.path.strip_prefix(root.path.as_slice())?;
        match rest {
            [] => Some(rest),
            [b'/', rest @ ..] => Some(rest),
            // 根目录以 `/` 结尾，其下的路径去掉它之后直接就是相对路径。
            _ if root.path == b"/" => Some(rest),
            // 只是名字的前缀相同（`/a/bc` 与 `/a/b`），不在其下。
            _ => None,
        }
    }
}

/// 返回连接 `target` 上的远端路径 `remote` 对应的虚拟路径。
///
/// `remote` 按 `/` 分段，空段和 `.` 忽略，因此相对路径按相对于根目录处理。
pub fn virtual_path(target: &Target, remote: &[u8]) -> PathBuf {
    let mut path = root(target);
    let segments = remote.split(|&b| b == b'/');
    for segment in segments.filter(|s| !s.is_empty() && *s != b".") {
        path.push(segment_text(segment));
    }
    path
}

/// 返回从虚拟路径 `dir` 出发按 `path` 走到的同一主机上的路径；`dir` 不是虚拟路径时返回 `None`。
///
/// `path` 按 POSIX 的写法：以 `/` 开头的是绝对路径，其余相对于 `dir`；`.` 忽略，`..` 回到上级，
/// 按字面处理，不经过符号链接。
pub fn resolve(dir: &Path, path: &str) -> Option<PathBuf> {
    let at = locate(dir)?;
    let base: &[u8] = if path.starts_with('/') { b"" } else { &at.path };
    let mut parts: Vec<&[u8]> = Vec::new();
    for segment in base
        .split(|&b| b == b'/')
        .chain(path.as_bytes().split(|&b| b == b'/'))
    {
        match segment {
            b"" | b"." => {}
            b".." => _ = parts.pop(),
            name => parts.push(name),
        }
    }
    Some(virtual_path(&at.target, &parts.join(&b'/')))
}

/// 返回目录 `dir` 下的相对路径 `relative`（以 `/` 分段，例如用户输入的 `a/b.rs`）。
///
/// `dir` 是本机路径时与 `Path::join` 相同。`dir` 是虚拟路径时 `relative` 按远端的名字处理：
/// 在需要转义的系统上，其中的字符转义后才成为虚拟路径的一段，直接 `join` 会得到指向别处或无法
/// 解析的路径。
pub fn join(dir: &Path, relative: &str) -> PathBuf {
    match locate(dir) {
        None => dir.join(relative),
        Some(at) => {
            let mut remote = at.path;
            remote.push(b'/');
            remote.extend_from_slice(relative.as_bytes());
            virtual_path(&at.target, &remote)
        }
    }
}

/// 解析虚拟路径 `path`；`path` 是本机路径时返回 `None`。
///
/// `..` 在远端的根目录处不再上移，结果不会落在该连接的虚拟根之外。
pub fn locate(path: &Path) -> Option<Location> {
    let mut components = path.components();
    let target = leading_target(&mut components)?;
    let mut segments: Vec<Vec<u8>> = Vec::new();
    for component in components {
        match component {
            Component::Normal(name) => segments.push(segment_bytes(name)?),
            Component::ParentDir => _ = segments.pop(),
            Component::CurDir | Component::RootDir | Component::Prefix(_) => {}
        }
    }
    let mut path = Vec::new();
    for segment in &segments {
        path.push(b'/');
        path.extend_from_slice(segment);
    }
    if path.is_empty() {
        path.push(b'/');
    }
    Some(Location { target, path })
}

/// 是否 `path` 以两个路径分隔符开头：Windows 的网络路径（`\\主机\共享`）和设备路径（`\\?\…`）。
///
/// 来自链接、文档内容的路径是这种形式时不应访问：Windows 上查看它是否存在就会向那台主机发起
/// 连接和身份验证。
pub fn names_host(path: &str) -> bool {
    let separator = |c: char| c == '/' || c == '\\';
    path.chars().take(2).filter(|c| separator(*c)).count() == 2
}

/// 是否为虚拟路径，即指向远端主机上的文件。
pub fn is_remote(path: &Path) -> bool {
    leading_target(&mut path.components()).is_some()
}

/// 确认 `path` 是本机路径。
///
/// # Errors
///
/// `path` 是虚拟路径时返回 [`io::ErrorKind::Unsupported`]。只能访问本机文件的操作（例如写入
/// 配置文件）据此拒绝远端路径，避免把虚拟路径交给本机的文件系统。
pub fn ensure_local(path: &Path) -> io::Result<()> {
    if is_remote(path) {
        return Err(io::ErrorKind::Unsupported.into());
    }
    Ok(())
}

/// 返回虚拟路径 `path` 的显示写法 `目标:/路径`；`path` 是本机路径时返回 `None`。
///
/// 远端路径中不构成有效 UTF-8 的字节显示为替换字符，结果只用于显示。
pub fn display(path: &Path) -> Option<String> {
    let location = locate(path)?;
    let remote = String::from_utf8_lossy(&location.path);
    Some(format!("{}:{remote}", location.target.as_str()))
}

/// 本机路径原样返回，虚拟路径返回其中远端的路径，Windows 主机上也以 `/` 开头（`/C:/…`）。
///
/// 交给用户或在远端执行的程序时用 [`host_text`]。不构成有效 UTF-8 的字节换成替换字符，结果
/// 不能再换算回原路径。
pub fn native_lossy(path: &Path) -> Cow<'_, str> {
    match locate(path) {
        None => path.to_string_lossy(),
        Some(location) => String::from_utf8_lossy(&location.path).into_owned().into(),
    }
}

/// 返回 `path` 在文件所在的机器上的写法，交给用户（复制路径）或那里的程序：Windows 主机上是
/// `C:\…`（用 Git Bash 等登录时是 `C:/…`），其余同 [`native_lossy`]。
///
/// 没有到该主机的连接时不知道它的系统，按 [`native_lossy`] 返回。不等待网络，可以在界面线程上
/// 调用。
pub fn host_text(path: &Path) -> String {
    let windows = locate(path).and_then(|at| {
        let text = windows_text(&at.path)?;
        Some(match remote::host(&at.target)? {
            Host::Windows(Shell::Posix) => text,
            Host::Windows(_) => text.replace('/', "\\"),
            Host::Unix | Host::Macos | Host::Linux => return None,
        })
    });
    windows.unwrap_or_else(|| native_lossy(path).into_owned())
}

/// 返回 `path` 相对于目录 `root` 的写法；不在 `root` 之下、两者不在同一台机器上时返回 `None`，
/// 就是 `root` 本身时为空字符串。
///
/// 远端路径一律以 `/` 分隔；本机路径使用本机的分隔符。
pub fn relative_lossy(path: &Path, root: &Path) -> Option<String> {
    match (locate(path), locate(root)) {
        (None, None) => {
            let relative = path.strip_prefix(root).ok()?;
            Some(relative.to_string_lossy().into_owned())
        }
        (Some(path), Some(root)) => {
            let relative = path.relative_to(&root)?;
            Some(String::from_utf8_lossy(relative).into_owned())
        }
        _ => None,
    }
}

/// 返回连接 `target` 的虚拟根。
fn root(target: &Target) -> PathBuf {
    #[cfg(unix)]
    let text = format!("/{}/{}/{PREFIX}{}", BASE[0], BASE[1], target.as_str());
    // Windows 的设备名中不能有 `:`：连接目标中的 `:` 写成 `+`（连接目标中没有这个字符）。
    #[cfg(windows)]
    let text = format!(r"\\.\{PREFIX}{}\", target.as_str().replace(':', "+"));
    PathBuf::from(text)
}

/// 消耗 `components` 开头属于虚拟根的部分并返回连接目标；不是虚拟路径时返回 `None`。
#[cfg(unix)]
fn leading_target(components: &mut std::path::Components<'_>) -> Option<Target> {
    if components.next() != Some(Component::RootDir) {
        return None;
    }
    for base in BASE {
        if components.next() != Some(Component::Normal(base.as_ref())) {
            return None;
        }
    }
    let Component::Normal(first) = components.next()? else {
        return None;
    };
    Target::new(first.to_str()?.strip_prefix(PREFIX)?)
}

/// 消耗 `components` 开头属于虚拟根的部分并返回连接目标；不是虚拟路径时返回 `None`。
#[cfg(windows)]
fn leading_target(components: &mut std::path::Components<'_>) -> Option<Target> {
    let Component::Prefix(prefix) = components.next()? else {
        return None;
    };
    let std::path::Prefix::DeviceNS(device) = prefix.kind() else {
        return None;
    };
    Target::new(&device.to_str()?.strip_prefix(PREFIX)?.replace('+', ":"))
}

/// 返回 `from` 一项复制到目录 `to` 之下时用的名字 `name`。
///
/// 本机与远端之间换算一次（见 `escape::carry`）：Windows 上远端的文件名在虚拟路径中经过转义，
/// 复制到本机时还原，本机不允许的部分写成 `%XX`（`50%25.txt` 为 `50%.txt`，`a?.md` 为
/// `a%3F.md`）。复制到远端 Windows 主机时也先换成该系统可用的名字，再按本机需要转义。
pub fn carry_name(name: &std::ffi::OsStr, from: &Path, to: &Path) -> std::ffi::OsString {
    if let Some(dest) = locate(to)
        && remote::host(&dest.target).is_some_and(Host::is_windows)
        && locate(from).is_none_or(|src| src.target != dest.target)
    {
        let bytes = if is_remote(from) {
            segment_bytes(name)
        } else {
            Some(crate::host_path::bytes(name))
        };
        if let Some(bytes) = bytes {
            return segment_name(crate::escape::windows_name(&bytes).as_bytes());
        }
    }
    #[cfg(windows)]
    if let Some(carried) =
        (name.to_str()).and_then(|text| crate::escape::carry(text, is_remote(from), is_remote(to)))
    {
        return carried.into();
    }
    name.to_owned()
}

/// 把远端的文件名 `name` 换算为虚拟路径中的名字，与 [`virtual_path`] 对各段的换算相同。
pub(crate) fn segment_name(name: &[u8]) -> std::ffi::OsString {
    segment_text(name).into()
}

/// 把远端路径的一段换算为虚拟路径的一段。Unix 的路径分段可以是任意字节，原样使用。
#[cfg(unix)]
fn segment_text(segment: &[u8]) -> &std::ffi::OsStr {
    std::os::unix::ffi::OsStrExt::from_bytes(segment)
}

/// 把远端路径的一段换算为虚拟路径的一段，见 [`escape::encode`](crate::escape::encode)。
#[cfg(windows)]
fn segment_text(segment: &[u8]) -> String {
    crate::escape::encode(segment)
}

/// 把虚拟路径的一段还原为远端路径的一段。
#[cfg(unix)]
#[expect(
    clippy::unnecessary_wraps,
    reason = "与 Windows 上可能失败的实现保持相同的签名"
)]
fn segment_bytes(name: &std::ffi::OsStr) -> Option<Vec<u8>> {
    Some(std::os::unix::ffi::OsStrExt::as_bytes(name).to_vec())
}

/// 把虚拟路径的一段还原为远端路径的一段；不是 [`escape::encode`](crate::escape::encode) 的
/// 结果时返回 `None`。
#[cfg(windows)]
fn segment_bytes(name: &std::ffi::OsStr) -> Option<Vec<u8>> {
    crate::escape::decode(name.to_str()?)
}
