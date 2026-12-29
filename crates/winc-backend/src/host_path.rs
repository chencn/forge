//! 服务进程所在主机上的路径与协议中路径之间的换算。
//!
//! 协议中的路径一律以 `/` 开头、以 `/` 分隔（见 [`Location`](crate::Location)），本机按 Unix 的
//! 规则拼接和取上级。Unix 主机上协议中的路径就是主机的路径。Windows 主机上盘符作为第一段：
//! `C:\Users\me` 写作 `/C:/Users/me`，网络共享 `\\server\share\dir` 写作 `/UNC/server/share/dir`，
//! 根 `/` 之下是各个盘（见 [`Wire::Root`]）。服务进程、远端搜索和目录监视在主机一侧换算。

#[cfg(test)]
mod tests;

use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};

/// 协议中一条路径在主机上对应的位置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wire {
    /// Windows 主机的根 `/`：之下是各个盘，本身不是主机上的目录。Unix 主机上没有这一项。
    Root,
    /// 主机上的绝对路径。
    Path(PathBuf),
}

/// 把协议中的绝对路径换算为主机上的位置。
///
/// # Errors
///
/// 不以 `/` 开头、含 NUL，或在 Windows 主机上不是 UTF-8、第一段既不是盘符也不是 `UNC` 时返回
/// [`io::ErrorKind::InvalidInput`]。
pub fn parse(wire: &[u8]) -> io::Result<Wire> {
    if wire.first() != Some(&b'/') || wire.contains(&0) {
        return Err(invalid("path must be absolute"));
    }
    #[cfg(unix)]
    return Ok(Wire::Path(PathBuf::from(os_string(wire)?)));
    #[cfg(windows)]
    return windows::parse(wire);
}

/// 同 [`parse`]，但要求是主机上实际存在的路径：Windows 主机的根不是目录，返回错误。
///
/// # Errors
///
/// 同 [`parse`]；路径是 Windows 主机的根时返回 [`io::ErrorKind::InvalidInput`]。
pub fn native(wire: &[u8]) -> io::Result<PathBuf> {
    match parse(wire)? {
        Wire::Path(path) => Ok(path),
        Wire::Root => Err(invalid("the root of a Windows host is not a folder")),
    }
}

/// 把主机上的绝对路径换算为协议中的写法；不是绝对路径时把分隔符换成 `/`，用于符号链接中的相对
/// 目标。
pub fn wire(path: &Path) -> Vec<u8> {
    #[cfg(unix)]
    return bytes(path.as_os_str());
    #[cfg(windows)]
    return windows::wire(path);
}

/// 返回名字或参数在协议中的字节：Unix 上按原样，Windows 上按 UTF-8（无法表示的字符换成
/// U+FFFD）。
pub fn bytes(text: &OsStr) -> Vec<u8> {
    #[cfg(unix)]
    return std::os::unix::ffi::OsStrExt::as_bytes(text).to_vec();
    #[cfg(windows)]
    return text.to_string_lossy().into_owned().into_bytes();
}

/// 把协议中的名字、参数或环境变量换算为主机上的字符串。
///
/// # Errors
///
/// Windows 主机上不是 UTF-8 时返回 [`io::ErrorKind::InvalidInput`]：那里的名字是 UTF-16。
pub fn os_string(bytes: &[u8]) -> io::Result<OsString> {
    #[cfg(unix)]
    return Ok(std::os::unix::ffi::OsStringExt::from_vec(bytes.to_vec()));
    #[cfg(windows)]
    return std::str::from_utf8(bytes)
        .map(OsString::from)
        .map_err(|_| invalid("text is not UTF-8"));
}

/// 返回协议中的路径在 Windows 主机上的写法，分隔符用 `/`（`C:/Users/me`、
/// `//server/share/dir`）：Windows 上的程序都接受，写进命令行也不必转义反斜杠。不是 Windows
/// 主机上的路径（包括根 `/`）时返回 `None`。可以在任何系统上调用：本机不一定是 Windows。
pub fn windows_text(wire: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(wire).ok()?.strip_prefix('/')?;
    let mut segments = text.split('/').filter(|segment| !segment.is_empty());
    let first = segments.next()?;
    let rest: Vec<&str> = segments.collect();
    let mut out = if is_drive(first) {
        format!("{}/", first.to_ascii_uppercase())
    } else if first == "UNC"
        && rest.len() >= 2
        && !matches!(rest[0], "." | ".." | "?")
        && !matches!(rest[1], "." | "..")
    {
        "//".to_owned()
    } else {
        return None;
    };
    out.push_str(&rest.join("/"));
    Some(out)
}

/// 把 Windows 主机上的程序输出的绝对路径（`C:\Users\me`、`C:/Users/me`、`\\server\share`）
/// 换算为协议中的写法；不是这样的绝对路径时返回 `None`。可以在任何系统上调用。
pub fn from_windows_text(text: &str) -> Option<Vec<u8>> {
    let text = text.replace('\\', "/");
    let (head, rest) = if let Some(rest) = text.strip_prefix("//") {
        let mut parts = rest.splitn(3, '/');
        let (server, share) = (parts.next()?, parts.next()?);
        if server.is_empty()
            || share.is_empty()
            || matches!(server, "." | ".." | "?")
            || matches!(share, "." | "..")
        {
            return None;
        }
        (
            format!("/UNC/{server}/{share}"),
            parts.next().unwrap_or_default().to_owned(),
        )
    } else {
        let drive = text.get(..2).filter(|drive| is_drive(drive))?;
        let rest = text[2..].strip_prefix('/')?;
        (format!("/{}", drive.to_ascii_uppercase()), rest.to_owned())
    };
    let mut out = head;
    for segment in rest.split('/').filter(|segment| !segment.is_empty()) {
        out.push('/');
        out.push_str(segment);
    }
    Some(out.into_bytes())
}

/// 是否为盘符：一个 ASCII 字母加冒号。
fn is_drive(segment: &str) -> bool {
    let bytes = segment.as_bytes();
    bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.to_owned())
}

#[cfg(windows)]
mod windows {
    use std::path::{Component, Path, PathBuf, Prefix};

    use super::{Wire, invalid};

    /// Windows 主机上的 [`parse`](super::parse)。
    pub(super) fn parse(wire: &[u8]) -> std::io::Result<Wire> {
        let text = std::str::from_utf8(wire).map_err(|_| invalid("path is not UTF-8"))?;
        if text.split('/').all(str::is_empty) {
            return Ok(Wire::Root);
        }
        let native = super::windows_text(wire)
            .ok_or_else(|| invalid("not a path on a Windows host"))?
            .replace('/', "\\");
        Ok(Wire::Path(PathBuf::from(native)))
    }

    /// Windows 主机上的 [`wire`](super::wire)。
    pub(super) fn wire(path: &Path) -> Vec<u8> {
        let mut out = String::new();
        for component in path.components() {
            match component {
                Component::Prefix(prefix) => match prefix.kind() {
                    Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => {
                        out.push('/');
                        out.push(char::from(letter.to_ascii_uppercase()));
                        out.push(':');
                    }
                    Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) => {
                        out.push_str("/UNC/");
                        out.push_str(&server.to_string_lossy());
                        out.push('/');
                        out.push_str(&share.to_string_lossy());
                    }
                    // 设备路径等没有对应的写法：按原样保留，换算回来时被拒绝。
                    Prefix::Verbatim(text) | Prefix::DeviceNS(text) => {
                        out.push('/');
                        out.push_str(&text.to_string_lossy());
                    }
                },
                // 没有盘符的根（`\dir`）：协议中同样以 `/` 开头。
                Component::RootDir if out.is_empty() => out.push('/'),
                Component::RootDir => {}
                Component::CurDir => push(&mut out, "."),
                Component::ParentDir => push(&mut out, ".."),
                Component::Normal(name) => push(&mut out, &name.to_string_lossy()),
            }
        }
        // 盘的根（`C:\`）只有前缀，协议中写作 `/C:`。
        out.into_bytes()
    }

    /// 在 `out` 之后接上一段：绝对路径的各段前面都有 `/`，相对路径的第一段前面没有。
    fn push(out: &mut String, segment: &str) {
        if !out.is_empty() && !out.ends_with('/') {
            out.push('/');
        }
        out.push_str(segment);
    }
}

#[cfg(test)]
#[test]
fn windows_text_rejects_device_and_verbatim_unc_servers() {
    assert_eq!(windows_text(b"/UNC/./PIPE/foo"), None);
    assert_eq!(windows_text(b"/UNC/?/C:/Windows"), None);
    assert_eq!(windows_text(b"/UNC/../share/dir"), None);
    assert_eq!(from_windows_text(r"\\.\PIPE\foo"), None);
    assert_eq!(from_windows_text(r"\\?\C:\Windows"), None);
    assert_eq!(
        windows_text(b"/UNC/server/share/dir").as_deref(),
        Some("//server/share/dir")
    );
}
