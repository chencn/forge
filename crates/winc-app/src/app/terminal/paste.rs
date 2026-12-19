//! 粘贴到终端：把剪贴板里的内容变成程序读得到的文字。
//!
//! 终端与程序之间只有字节流，无法传递剪贴板里的图片和复制的文件。各个命令行程序读取剪贴板图片
//! 的按键各不相同，程序在远端主机或 WSL 中时也读不到本机的剪贴板，但都接受粘贴进来的文件路径。
//! 因此文字原样粘贴，图片和文件换成程序所在的文件系统中的路径再粘贴。
//!
//! | 程序所在的位置 | 复制的文件 | 只有图片 |
//! |---|---|---|
//! | 本机 | 文件的路径 | 存为 PNG 文件，粘贴其路径（`local_paste`） |
//! | 远端主机 | 传到该主机，粘贴那里的路径（`upload`） | 同左 |
//! | 无法访问本机文件 | 按文字粘贴 | 按文字粘贴 |

use winc_backend::Target;

use super::editor::path_text;
use super::*;

/// 标签中的程序所在的位置，决定剪贴板里的文件和图片怎样交给它。
enum Destination {
    /// 本机：程序能打开本机的文件。
    Local,
    /// 远端主机：文件需要先传到该主机。
    Remote(Target),
    /// 无法访问本机的文件：标签在 WSL 中，或在标签里又 `ssh` 到了其他主机（Windows 上当前目录
    /// 是 Unix 路径）。
    Unreachable,
}

impl Destination {
    /// 返回当前目录为 `cwd` 的标签中的程序所在的位置。
    fn of(cwd: &[u8]) -> Destination {
        let path = bytes_path(cwd);
        if let Some(at) = winc_backend::locate(&path) {
            return Destination::Remote(at.target);
        }
        let nested = cfg!(windows) && cwd.starts_with(b"/");
        if nested || winc_editor::wsl::locate(&path).is_some() {
            return Destination::Unreachable;
        }
        Destination::Local
    }
}

impl App {
    /// 粘贴到标签 `id`（当前目录为 `cwd`）时，剪贴板里有复制的文件、或没有文字（`text_empty` 为
    /// 真）而有图片时，换成程序所在位置的路径粘贴（见模块文档）。返回是否这样处理了；否则按文字
    /// 粘贴。
    ///
    /// 文件先于文字：从文件管理器复制文件时，剪贴板里同时有文件名的文字。
    pub(super) fn paste_files_or_image(&mut self, id: u16, cwd: &[u8], text_empty: bool) -> bool {
        match Destination::of(cwd) {
            Destination::Remote(target) => self.upload_paste(id, target, text_empty),
            Destination::Local => self.paste_local(id, text_empty),
            Destination::Unreachable => false,
        }
    }

    /// 在本机的标签 `id` 中粘贴复制的文件的路径（包括目录），没有文件而有图片时存为文件后粘贴
    /// 其路径（[`App::save_clipboard_image`]）。返回是否这样处理了。
    fn paste_local(&mut self, id: u16, text_empty: bool) -> bool {
        let files = self.clipboard.files();
        if !files.is_empty() {
            let paths: Vec<String> = files.iter().map(|file| path_text(file)).collect();
            self.confirmed_terminal_paste(id, paths.join(" "));
            return true;
        }
        text_empty && self.save_clipboard_image(id)
    }
}
