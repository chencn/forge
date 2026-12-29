//! 插件路径输入的解析、相对路径转换与浏览起点计算。

use std::path::{Component, Path, PathBuf};

use winc_backend::fs;
use winc_config::plugin::InputType;

/// 返回当前目标主机上是否提供该路径类型的浏览选择器。
pub(crate) fn browse_supported(kind: InputType, base: Option<&Path>) -> bool {
    if !matches!(
        kind,
        InputType::File | InputType::Folder | InputType::SaveFile
    ) {
        return false;
    }
    if base.is_some_and(winc_backend::is_remote) {
        return kind == InputType::Folder;
    }
    true
}

/// 将用户输入的路径解析为后端访问路径与目标主机原生绝对路径文字。
pub(crate) fn resolve_input_path(typed: &str, base: Option<&Path>) -> Option<(PathBuf, String)> {
    let trimmed = typed.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(base) = base
        && let Some(at) = winc_backend::locate(base)
    {
        return resolve_remote_path(trimmed, &at);
    }
    let home = std::env::home_dir();
    let expanded = match home.as_deref().and_then(Path::to_str) {
        Some(home) => winc_config::plugin::expand_home(trimmed, home),
        None => trimmed.to_owned(),
    };
    let path = Path::new(&expanded);
    let resolved = if path.is_absolute() {
        normalize_local(path)
    } else {
        normalize_local(&base?.join(path))
    };
    let native = resolved.to_str()?.to_owned();
    Some((resolved, native))
}

/// 将选择器返回的绝对路径转为显示文字，位于项目根目录以内时显示相对路径。
pub(crate) fn display_picked_path(picked: &Path, project: Option<&Path>) -> String {
    if let Some(root) = project {
        if let (Some(p_at), Some(r_at)) = (winc_backend::locate(picked), winc_backend::locate(root))
            && p_at.target == r_at.target
            && let (Ok(p_str), Ok(r_str)) = (
                std::str::from_utf8(&p_at.path),
                std::str::from_utf8(&r_at.path),
            )
        {
            return strip_posix_prefix(p_str, r_str)
                .or_else(|| native_path(picked))
                .unwrap_or_else(|| p_str.to_owned());
        }
        if let Ok(rel) = picked.strip_prefix(root) {
            return relative_slash(rel);
        }
        if let (Ok(canon_picked), Ok(canon_root)) = (
            winc_config::files::canonicalize(picked),
            winc_config::files::canonicalize(root),
        ) && let Ok(rel) = canon_picked.strip_prefix(&canon_root)
        {
            return relative_slash(rel);
        }
    }
    native_path(picked).unwrap_or_else(|| picked.to_string_lossy().into_owned())
}

/// 返回浏览对话框的起始目录与默认文件名（仅保存文件时非空）。
pub(crate) fn browse_start(
    kind: InputType,
    typed: &str,
    base: Option<&Path>,
    project: Option<&Path>,
) -> (Option<PathBuf>, String) {
    let trimmed = typed.trim();
    let name =
        if kind == InputType::SaveFile && !trimmed.is_empty() && !trimmed.ends_with(['/', '\\']) {
            trimmed
                .rsplit(['/', '\\'])
                .next()
                .filter(|part| !part.is_empty() && *part != "." && *part != "..")
                .unwrap_or_default()
                .to_owned()
        } else {
            String::new()
        };
    let from_value = resolve_input_path(trimmed, base).and_then(|(fs_path, _)| {
        if kind == InputType::Folder {
            if fs::is_dir(&fs_path) {
                Some(fs_path)
            } else {
                fs_path
                    .parent()
                    .filter(|parent| fs::is_dir(parent))
                    .map(Path::to_path_buf)
            }
        } else {
            fs_path
                .parent()
                .filter(|parent| fs::is_dir(parent))
                .map(Path::to_path_buf)
        }
    });
    let dir = from_value.or_else(|| project.or(base).map(Path::to_path_buf));
    (dir, name)
}

fn resolve_remote_path(typed: &str, at: &winc_backend::Location) -> Option<(PathBuf, String)> {
    let windows = winc_backend::remote::host(&at.target).is_some_and(|host| host.is_windows());
    if windows {
        let base_text = winc_backend::host_path::windows_text(&at.path)?;
        let is_abs = typed.starts_with(r"\\")
            || typed.starts_with("//")
            || (typed.len() >= 3
                && typed.as_bytes()[0].is_ascii_alphabetic()
                && typed.as_bytes()[1] == b':'
                && matches!(typed.as_bytes()[2], b'\\' | b'/'));
        let raw = if is_abs {
            typed.to_owned()
        } else {
            format!("{}/{typed}", base_text.trim_end_matches(['\\', '/']))
        };
        let normalized = normalize_windows_path(&raw)?;
        let remote_bytes = winc_backend::host_path::from_windows_text(&normalized)?;
        let displayed = winc_backend::host_path::windows_text(&remote_bytes)?.replace('/', "\\");
        return Some((
            winc_backend::virtual_path(&at.target, &remote_bytes),
            displayed,
        ));
    }
    let base_text = std::str::from_utf8(&at.path).ok()?;
    let joined = if typed.starts_with('/') {
        normalize_posix(typed)
    } else {
        normalize_posix(&format!("{}/{typed}", base_text.trim_end_matches('/')))
    };
    Some((
        winc_backend::virtual_path(&at.target, joined.as_bytes()),
        joined,
    ))
}

fn normalize_local(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => match out.components().next_back() {
                Some(Component::Normal(_)) => {
                    out.pop();
                }
                Some(Component::RootDir | Component::Prefix(_)) => {}
                None | Some(Component::ParentDir | Component::CurDir) => out.push(component),
            },
            other => out.push(other),
        }
    }
    out
}

fn normalize_windows_path(text: &str) -> Option<String> {
    let text = text.replace('\\', "/");
    let (prefix, rest) = if let Some(after) = text.strip_prefix("//") {
        let mut parts = after.splitn(3, '/');
        let (server, share) = (parts.next()?, parts.next()?);
        if server.is_empty()
            || share.is_empty()
            || matches!(server, "." | ".." | "?")
            || matches!(share, "." | "..")
        {
            return None;
        }
        (format!("//{server}/{share}"), parts.next().unwrap_or(""))
    } else {
        let drive = text.get(..2)?;
        let bytes = drive.as_bytes();
        if !bytes[0].is_ascii_alphabetic() || bytes[1] != b':' {
            return None;
        }
        let rest = text[2..].strip_prefix('/').unwrap_or(&text[2..]);
        (drive.to_ascii_uppercase(), rest)
    };
    let mut parts = Vec::new();
    for part in rest.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    if parts.is_empty() {
        Some(if prefix.starts_with("//") {
            prefix
        } else {
            format!("{prefix}/")
        })
    } else {
        Some(format!("{prefix}/{}", parts.join("/")))
    }
}

fn normalize_posix(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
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

fn strip_posix_prefix(path: &str, root: &str) -> Option<String> {
    let root = root.trim_end_matches('/');
    if path == root {
        return Some(".".to_owned());
    }
    if root.is_empty() {
        return path.strip_prefix('/').map(str::to_owned);
    }
    path.strip_prefix(root)
        .and_then(|rest| rest.strip_prefix('/'))
        .map(str::to_owned)
}

fn relative_slash(rel: &Path) -> String {
    let text = (rel.to_string_lossy()).replace(std::path::MAIN_SEPARATOR, "/");
    if text.is_empty() {
        ".".to_owned()
    } else {
        text
    }
}

fn native_path(path: &Path) -> Option<String> {
    if let Some(at) = winc_backend::locate(path) {
        if winc_backend::remote::host(&at.target).is_some_and(|host| host.is_windows()) {
            return winc_backend::host_path::windows_text(&at.path);
        }
        return String::from_utf8(at.path).ok();
    }
    path.to_str().map(str::to_owned)
}

#[cfg(test)]
#[test]
fn normalizes_local_root_and_remote_windows_paths() {
    assert_eq!(normalize_local(Path::new("/a/../../b")), Path::new("/b"));
    assert_eq!(normalize_local(Path::new("a/../../b")), Path::new("../b"));
    assert_eq!(
        normalize_windows_path(r"c:\ws\..\sub\file.txt").as_deref(),
        Some("C:/sub/file.txt")
    );
    assert_eq!(
        normalize_windows_path(r"\\server\share\a\..\..\b").as_deref(),
        Some("//server/share/b")
    );
    assert_eq!(normalize_windows_path(r"\\.\PIPE\foo"), None);
}
