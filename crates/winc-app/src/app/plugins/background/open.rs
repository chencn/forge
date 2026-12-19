//! 检查插件命令生成的文件或输出的文件夹并决定打开方式。

use std::collections::VecDeque;

use super::*;

pub(super) enum OutputFile {
    Editor(PathBuf, Box<winc_editor::Opened>),
    External(PathBuf),
    Error(String),
}

impl OutputFile {
    pub(super) fn read(base: &Path, relative: &str) -> Self {
        let path = winc_backend::join(base, relative);
        let display = || winc_backend::display(&path).unwrap_or_else(|| path.display().to_string());
        let resolved = match output_path(base, relative) {
            Ok(resolved) => resolved,
            Err(error) if fs::is_absent(&error) => {
                return Self::Error(t!(
                    "settings-plugin-command-output-missing",
                    path = display()
                ));
            }
            Err(error) => {
                return Self::Error(t!(
                    "settings-plugin-command-output-open-failed",
                    path = display(),
                    error = error.to_string()
                ));
            }
        };
        let opened = winc_editor::Document::read_any(&resolved);
        if opened.can_open_in_editor() {
            Self::Editor(path, Box::new(opened))
        } else if fs::is_file(&resolved) {
            Self::External(path)
        } else {
            Self::Error(t!(
                "settings-plugin-command-output-missing",
                path = display()
            ))
        }
    }
}

/// 返回命令输出的最后一个非空行所指的文件夹，该文件夹须在工作目录 `dir` 以内。不能打开时返回
/// 通知文字，其中的机密值 `mask` 已遮盖。
pub(super) fn output_folder(dir: &Path, text: &str, mask: &[String]) -> Result<PathBuf, String> {
    let Some(line) = text.lines().map(str::trim).rfind(|line| !line.is_empty()) else {
        return Err(t!("settings-plugin-command-output-folder-empty").to_owned());
    };
    let mut shown = line.to_owned();
    super::super::secrets::mask(&mut shown, mask, false);
    let checked = super::super::inputs::paths::resolve_input_path(line, Some(dir))
        .ok_or_else(outside)
        .and_then(|(path, _)| folder_path(dir, &path).map(|()| path));
    checked.map_err(|error| {
        if is_outside(&error) {
            t!(
                "settings-plugin-command-output-folder-outside",
                path = shown
            )
        } else if fs::is_absent(&error) {
            t!(
                "settings-plugin-command-output-folder-missing",
                path = shown
            )
        } else {
            t!(
                "settings-plugin-command-output-folder-failed",
                path = shown,
                error = error.to_string()
            )
        }
    })
}

/// 检查 `path` 是 `dir` 本身或其中的文件夹，解析符号链接后也不出 `dir`。
fn folder_path(dir: &Path, path: &Path) -> io::Result<()> {
    let relative = match winc_backend::locate(dir) {
        Some(base) => {
            let at = winc_backend::locate(path)
                .filter(|at| at.target == base.target)
                .ok_or_else(outside)?;
            let root = std::str::from_utf8(&base.path).map_err(|_| outside())?;
            let full = std::str::from_utf8(&at.path).map_err(|_| outside())?;
            posix_relative(full, root).ok_or_else(outside)?.to_owned()
        }
        None => String::new(),
    };
    if fs::metadata(&contained(dir, path, &relative)?)?
        .kind
        .is_dir()
    {
        Ok(())
    } else {
        Err(io::ErrorKind::NotFound.into())
    }
}

/// 返回远程路径 `full` 相对于 `root` 的部分，两者相同时为空。
fn posix_relative<'a>(full: &'a str, root: &str) -> Option<&'a str> {
    let root = root.trim_end_matches('/');
    if full == root {
        return Some("");
    }
    full.strip_prefix(root)?.strip_prefix('/')
}

fn output_path(base: &Path, relative: &str) -> io::Result<PathBuf> {
    let resolved = contained(base, &winc_backend::join(base, relative), relative)?;
    if fs::metadata(&resolved)?.kind.is_file() {
        Ok(resolved)
    } else {
        Err(io::ErrorKind::NotFound.into())
    }
}

/// 返回 `path` 解析符号链接后的路径，不在 `base` 以内时返回 [`outside`] 的错误。`relative` 是
/// `path` 相对于 `base` 的写法，远程目录按它逐段解析。
fn contained(base: &Path, path: &Path, relative: &str) -> io::Result<PathBuf> {
    if let Some(at) = winc_backend::locate(base) {
        let root = std::str::from_utf8(&at.path).map_err(|_| outside())?;
        return remote_output_path(base, root, relative);
    }
    let resolved = winc_config::files::canonicalize(path)?;
    let base = winc_config::files::canonicalize(base)?;
    if !resolved.starts_with(base) {
        return Err(outside());
    }
    Ok(resolved)
}

/// 路径解析后不在基准目录以内。
#[derive(Debug)]
struct Outside;

impl std::fmt::Display for Outside {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(t!("settings-plugin-command-output-path"))
    }
}

impl std::error::Error for Outside {}

fn outside() -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, Outside)
}

fn is_outside(error: &io::Error) -> bool {
    error.get_ref().is_some_and(|inner| inner.is::<Outside>())
}

fn remote_output_path(base: &Path, root: &str, relative: &str) -> io::Result<PathBuf> {
    let mut pending: VecDeque<String> = relative.split('/').map(str::to_owned).collect();
    let mut resolved = base.to_path_buf();
    let mut links = 0;
    while let Some(segment) = pending.pop_front() {
        match segment.as_str() {
            "" | "." => continue,
            ".." if resolved != base => {
                resolved.pop();
                continue;
            }
            ".." => return Err(outside()),
            _ => {}
        }
        let child = winc_backend::join(&resolved, &segment);
        if !fs::symlink_metadata(&child)?.is_symlink() {
            resolved = child;
            continue;
        }
        links += 1;
        if links > 40 {
            return Err(outside());
        }
        let target = fs::read_link(&child)?;
        let target = target.to_str().ok_or_else(outside)?;
        let target = if target.starts_with('/') {
            resolved = base.to_path_buf();
            if root == "/" {
                target
            } else {
                let tail = target.strip_prefix(root).ok_or_else(outside)?;
                if tail.is_empty() || tail.starts_with('/') {
                    tail
                } else {
                    return Err(outside());
                }
            }
        } else {
            target
        };
        for part in target.rsplit('/') {
            pending.push_front(part.to_owned());
        }
    }
    Ok(resolved)
}
