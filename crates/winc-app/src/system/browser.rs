//! 通过桌面环境登记的浏览器打开本地网页。

use std::env;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

/// 用 `https` 链接的桌面条目打开本地网页 `path`；找不到或启动失败时退回文件的默认应用。
///
/// 会等待桌面工具查询与启动，应在后台线程调用。
///
/// # Errors
///
/// 无法启动应用，或者只能退回的默认应用正是本程序时返回 `io::Error`。
pub(super) fn open(path: &Path) -> io::Result<()> {
    let path = std::path::absolute(path)?;
    let browser = mime_default("x-scheme-handler/https")
        .or_else(|| output(Command::new("xdg-settings").args(["get", "default-web-browser"])));
    if let Some(id) = browser
        .as_deref()
        .filter(|id| id.ends_with(".desktop") && !id.contains(['/', '\n', '\r', '\0']))
        .filter(|id| !is_winc(id))
        && launch(id, &path)
    {
        return Ok(());
    }

    let fallback = output(
        Command::new("xdg-mime")
            .args(["query", "filetype"])
            .arg(&path),
    )
    .and_then(|mime| mime_default(&mime));
    if fallback.as_deref().is_some_and(is_winc) {
        return Err(super::no_browser());
    }
    super::open_with_default_app(&path)
}

fn mime_default(mime: &str) -> Option<String> {
    output(Command::new("xdg-mime").args(["query", "default", mime]))
}

fn output(command: &mut Command) -> Option<String> {
    let output = command.output().ok()?;
    let text = std::str::from_utf8(&output.stdout).ok()?.trim();
    (output.status.success() && !text.is_empty()).then(|| text.to_owned())
}

fn is_winc(id: &str) -> bool {
    matches!(id, "winc.desktop" | "winc-url-handler.desktop")
}

fn launch(id: &str, path: &Path) -> bool {
    // 由桌面工具展开 `Exec` 字段并处理 D-Bus 激活。
    desktop_file(id).is_some_and(|entry| {
        Command::new("gio")
            .args(["launch", "--"])
            .arg(entry)
            .arg(path)
            .status()
            .is_ok_and(|status| status.success())
    }) || Command::new("gtk-launch")
        .args(["--", id])
        .arg(path)
        .status()
        .is_ok_and(|status| status.success())
}

fn desktop_file(id: &str) -> Option<PathBuf> {
    let user = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")));
    let dirs = env::var_os("XDG_DATA_DIRS")
        .filter(|dirs| !dirs.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    user.into_iter()
        .chain(env::split_paths(&dirs))
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join("applications").join(id))
        .find(|entry| winc_backend::fs::is_file(entry))
}
