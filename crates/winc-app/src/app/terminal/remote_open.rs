//! SSH 终端中 `winc` 命令发出的打开请求：在请求来源终端所连的主机上打开目录或文件；以及
//! 终端所连的主机。
//!
//! 请求由集成脚本经 OSC 777 发出，辅助进程核对会话随机数和路径后转为 [`Event::Open`]。

use super::*;
use crate::app::NoticeKind;

impl App {
    /// 终端 `id`（可以是拆分出的）启动时连接的 SSH 主机；本机、WSL 的终端为 `None`。
    ///
    /// 取来源终端的连接，不取活动终端或工作区：两者可能在另一台主机上。
    pub(super) fn terminal_remote_target(&self, id: u16) -> Option<winc_backend::Target> {
        (self.terminal.all_tabs())
            .flat_map(TermTab::panes)
            .find(|pane| pane.id == id)
            .and_then(|pane| pane.remote_target.clone())
    }

    /// 在终端 `id` 所连的主机上打开 `path`：目录按窗口设置打开，文件在本窗口打开并转到
    /// `line` 行 `col` 列（从 1 起，0 表示未指定）。
    ///
    /// 来源终端不是 Unix 主机上的 SSH 终端或路径不合法时忽略请求，主机已断开时提示错误。
    pub(super) fn terminal_open(
        &mut self,
        id: u16,
        path: &[u8],
        directory: bool,
        line: u64,
        col: u64,
    ) {
        let Some(target) = self.terminal_remote_target(id) else {
            return;
        };
        // 辅助进程已校验路径；主程序仍逐项核对，不依赖对端的实现。
        if !winc_pty::protocol::is_remote_open_path(path)
            || winc_backend::remote::host(&target)
                .is_some_and(winc_backend::remote::Host::is_windows)
        {
            return;
        }
        // 连接已断开时不打开：否则会留下一个无法读取的空标签页。
        if !winc_backend::remote::is_connected(&target) {
            self.notify(
                NoticeKind::Error,
                t!("workspace-remote-lost", host = target.as_str()),
            );
            return;
        }

        let path = winc_backend::virtual_path(&target, path);
        if directory {
            self.open_folder(&path);
            return;
        }
        self.open_path_or_new(&path);
        self.note_opened_file(&path);
        if line > 0 {
            let line = usize::try_from(line - 1).unwrap_or(usize::MAX);
            let col = usize::try_from(col.saturating_sub(1)).unwrap_or(usize::MAX);
            self.jump_to(line, col, 0);
        }
        self.raise();
    }
}
