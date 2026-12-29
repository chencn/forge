//! 协议中文件的位置：本机路径 `path` 与远端位置 `remote` 两个并列的字段。
//!
//! 本机文件的 `path` 是本机的绝对路径，`remote` 为 `null`。SSH 主机上的文件 `path` 为 `null`，
//! `remote` 是连接目标和主机上的路径，只认得 `path` 的插件因此不会碰到别处的同名文件。

use std::path::{Path, PathBuf};

use winc_backend::Target;
use winc_backend::remote;

use super::messages::Reason;
use super::*;

/// 插件给出的文件位置，尚未换算为编辑器中的路径。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum FileRef {
    /// 本机路径，可能是相对路径。
    Local(String),
    /// SSH 主机上的文件。
    Remote {
        /// Winc 显示的连接目标。
        host: String,
        /// 主机上的路径，以 `/` 开头。
        path: String,
    },
}

/// 无法换算插件给出的位置的原因。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Unreachable {
    /// 不是本机的绝对路径，值为插件给出的路径。
    NotLocal(String),
    /// 主机不是本窗口工作区所在的主机，或连接不可用，值为插件给出的连接目标。
    Host(String),
}

impl Unreachable {
    /// 写入输出记录和应答的说明。
    pub(super) fn text(&self) -> String {
        match self {
            Self::NotLocal(path) => t!("plugin-log-code-not-local", target = path.as_str()),
            Self::Host(host) => t!("plugin-log-code-host-unavailable", host = host.as_str()),
        }
    }
}

/// 返回路径 `path` 在说明中的写法。
pub(in crate::app::plugins) fn shown(path: &Path) -> String {
    winc_backend::display(path).unwrap_or_else(|| path.to_string_lossy().into_owned())
}

/// 返回位置 `path` 对应的 `path` 与 `remote` 两个字段的值，没有位置时都为 `null`。
pub(super) fn file_fields(path: Option<&Path>) -> (Json, Json) {
    let Some(path) = path else {
        return (Json::Null, Json::Null);
    };
    let absent = (Json::Null, Json::Null);
    if !winc_backend::is_remote(path) {
        return path
            .to_str()
            .map_or(absent, |text| (Json::String(text.into()), Json::Null));
    }
    let Some(at) = winc_backend::locate(path) else {
        return absent;
    };
    if winc_backend::virtual_path(&at.target, &at.path) != path {
        return absent;
    }
    let Ok(text) = String::from_utf8(at.path) else {
        return absent;
    };
    let remote = Json::object([
        ("host", Json::String(at.target.as_str().to_owned())),
        ("path", Json::String(text)),
    ]);
    (Json::Null, remote)
}

/// 返回位置 `path` 的 `{path, remote}` 对象，没有位置时为 `null`。
pub(super) fn place(path: Option<&Path>) -> Json {
    match path {
        None => Json::Null,
        Some(path) => {
            let (path, remote) = file_fields(Some(path));
            Json::object([("path", path), ("remote", remote)])
        }
    }
}

/// 本机路径字符串的长度上限（字节）。
const MAX_PATH_BYTES: usize = 4096;

/// 路径字符串是否非空、长度合规且不含空字符。
pub(super) fn valid_local_path(path: &str) -> bool {
    !path.is_empty() && path.len() <= MAX_PATH_BYTES && !path.contains('\0')
}

/// 读取对象 `object` 中的位置：非空的 `path` 字符串，或 `remote` 对象（`host` 与以 `/` 开头的
/// `path`），恰好给出其中一个，`null` 视为没有给出。`field` 为出错时报告的字段，为 `None` 时
/// 报告出错的那个字段。
pub(super) fn read_file_ref(
    object: &Json,
    method: &'static str,
    field: Option<&'static str>,
) -> Result<FileRef, Reason> {
    let bad = |own| Reason::BadParams {
        method,
        field: field.unwrap_or(own),
    };
    let path = match object.get("path") {
        None | Some(Json::Null) => None,
        Some(Json::String(path)) if valid_local_path(path) => Some(path.clone()),
        Some(_) => return Err(bad("path")),
    };
    let remote = match object.get("remote") {
        None | Some(Json::Null) => None,
        Some(remote) => {
            let text = |key| remote.get(key).and_then(Json::as_str);
            let host = text("host").filter(|host| Target::new(host).is_some());
            let at = text("path").filter(|path| {
                path.starts_with('/')
                    && valid_local_path(path)
                    && !path.split('/').any(|part| part == "..")
            });
            let (host, at) = host.zip(at).ok_or_else(|| bad("remote"))?;
            Some(FileRef::Remote {
                host: host.to_owned(),
                path: at.to_owned(),
            })
        }
    };
    match (path, remote) {
        (Some(path), None) => Ok(FileRef::Local(path)),
        (None, Some(remote)) => Ok(remote),
        (Some(_), Some(_)) => Err(bad("remote")),
        (None, None) => Err(bad("path")),
    }
}

/// 文件操作与文件标记共用主机的盘符表示。
pub(super) fn remote_path(target: &Target, path: &str) -> Option<PathBuf> {
    if remote::host(target).is_some_and(remote::Host::is_windows) {
        if path.contains('\\') {
            return None;
        }
        if let Some(wire) = winc_backend::host_path::windows_text(path.as_bytes())
            .as_deref()
            .and_then(winc_backend::host_path::from_windows_text)
        {
            return Some(winc_backend::virtual_path(target, &wire));
        }
    }
    Some(winc_backend::virtual_path(target, path.as_bytes()))
}

impl App {
    /// 本窗口工作区所在的远端主机，连接可用时才返回。工作区在本机或没有工作区时为 `None`。
    pub(super) fn code_connected_host(&self) -> Option<Target> {
        let at = winc_backend::locate(self.editor.root()?)?;
        (remote::is_connected(&at.target) && !remote::is_stalled(&at.target)).then_some(at.target)
    }

    /// 把插件给出的位置 `file` 换算为编辑器中的路径。本机路径须为绝对路径，远端的位置须在本窗口
    /// 工作区所在、连接可用的主机上。
    pub(super) fn code_reach(&self, file: &FileRef) -> Result<PathBuf, Unreachable> {
        match file {
            FileRef::Local(path) => Some(PathBuf::from(path))
                .filter(|local| local.is_absolute() && !winc_backend::is_remote(local))
                .ok_or_else(|| Unreachable::NotLocal(path.clone())),
            FileRef::Remote { host, path } => {
                let target = Target::new(host)
                    .filter(|target| self.code_connected_host().as_ref() == Some(target));
                let target = target.ok_or_else(|| Unreachable::Host(host.clone()))?;
                remote_path(&target, path).ok_or_else(|| Unreachable::Host(host.clone()))
            }
        }
    }
}
