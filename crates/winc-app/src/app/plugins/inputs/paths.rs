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
    if let Some(base) = base {
        if let Some(at) = winc_backend::locate(base) {
            return resolve_remote_path(trimmed, &at);
        }
        if let Some(at) = winc_editor::wsl::locate_here(base) {
            return resolve_wsl_path(trimmed, base, &at);
        }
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
            return strip_posix_prefix(p_str, r_str).unwrap_or_else(|| p_str.to_owned());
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
            || (typed.len() >= 3
                && typed.as_bytes()[0].is_ascii_alphabetic()
                && typed.as_bytes()[1] == b':'
                && matches!(typed.as_bytes()[2], b'\\' | b'/'));
        let joined = if is_abs {
            typed.replace('/', "\\")
        } else {
            format!(
                "{}\\{}",
                base_text.trim_end_matches(['\\', '/']),
                typed.replace('/', "\\")
            )
        };
        let remote_bytes = format!("/{}", joined.replace('\\', "/"));
        return Some((
            winc_backend::virtual_path(&at.target, remote_bytes.as_bytes()),
            joined,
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

fn resolve_wsl_path(
    typed: &str,
    base: &Path,
    at: &winc_editor::wsl::Location,
) -> Option<(PathBuf, String)> {
    let native = if typed.starts_with('/') {
        normalize_posix(typed)
    } else {
        normalize_posix(&format!("{}/{typed}", at.path.trim_end_matches('/')))
    };
    let mut unc = winc_editor::wsl::distro_root(&at.distro);
    for segment in native
        .trim_start_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
    {
        unc.push(segment);
    }
    if unc.as_os_str().is_empty() {
        return Some((base.to_path_buf(), native));
    }
    Some((unc, native))
}

fn normalize_local(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push(component);
                }
            }
            other => out.push(other),
        }
    }
    out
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
    let text = rel.to_string_lossy().replace('\\', "/");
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
    if let Some(at) = winc_editor::wsl::locate_here(path) {
        return Some(at.path);
    }
    path.to_str().map(str::to_owned)
}
