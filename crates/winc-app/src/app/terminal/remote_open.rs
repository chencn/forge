//! SSH 终端中 `winc` 命令发出的打开请求：在请求来源终端所连的主机上打开目录或文件；以及
//! 终端所连的主机。
//!
//! 请求由集成脚本经 OSC 777 发出，辅助进程核对会话随机数和路径后转为 [`Event::Open`]。

use std::path::Path;

use super::*;
use crate::app::NoticeKind;

impl App {
    fn terminal_pane(&self, id: u16) -> Option<&TermTab> {
        self.terminal
            .all_tabs()
            .flat_map(TermTab::panes)
            .find(|pane| pane.id == id)
    }

    /// 终端 `id`（可以是拆分出的）启动时连接的 SSH 主机；本机、WSL 的终端为 `None`。
    ///
    /// 取来源终端的连接，不取活动终端或工作区：两者可能在另一台主机上。
    pub(super) fn terminal_remote_target(&self, id: u16) -> Option<winc_backend::Target> {
        self.terminal_pane(id)?.remote_target.clone()
    }

    /// 终端报告的绝对路径属于启动时连接的主机。独立 SSH 终端用自己的目录解析相对路径。
    pub(in crate::app) fn terminal_root(&self, id: u16) -> Option<PathBuf> {
        let pane = self.terminal_pane(id)?;
        let root = self.editor.root();
        if pane.remote_target == self.open_folder_host() {
            return root.map(PathBuf::from);
        }
        let target = pane.remote_target.as_ref()?;
        let cwd = bytes_path(&pane.cwd);
        Some(match winc_backend::locate(&cwd) {
            Some(at) if &at.target == target => cwd,
            _ => winc_backend::virtual_path(target, b"/"),
        })
    }

    /// 只接受来自终端所在主机的路径。远端不在界面线程查询磁盘，明确的路径由打开时异步读取。
    pub(super) fn terminal_target(&self, root: Option<&Path>, path: &Path, explicit: bool) -> bool {
        let Some(at) = winc_backend::locate(path) else {
            return !root.is_some_and(winc_backend::is_remote) && winc_backend::fs::exists(path);
        };
        root.and_then(winc_backend::locate)
            .is_some_and(|dir| dir.target == at.target)
            && (explicit || self.known_folder(path).is_some())
    }

    /// 打开的目录所在的远端主机，没有打开目录或目录在本机时为 `None`。
    pub(super) fn open_folder_host(&self) -> Option<winc_backend::Target> {
        let at = self.editor.root().and_then(winc_backend::locate);
        at.map(|at| at.target)
    }

    /// 按打开的目录所在的主机重新决定各终端标签上是否显示主机，并按当前语言重新生成标签。
    pub(in crate::app) fn sync_terminal_labels(&mut self) {
        let own = self.open_folder_host();
        let t = &mut self.terminal;
        let groups = t.groups.iter_mut().flat_map(|group| group.tabs.iter_mut());
        for tab in t.tabs.iter_mut().chain(groups) {
            let others = tab
                .split
                .iter_mut()
                .flat_map(|split| split.others.iter_mut());
            for pane in others {
                pane.set_host_shown(pane.remote_target.is_some() && pane.remote_target != own);
            }
            tab.set_host_shown(tab.remote_target.is_some() && tab.remote_target != own);
        }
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
                t!("workspace-remote-lost", host = target.display_name()),
            );
            return;
        }

        let path = winc_backend::virtual_path(&target, path);
        if directory {
            self.open_folder(&path);
            return;
        }
        let pos = (line > 0).then(|| {
            let line = i64::try_from(line).unwrap_or(i64::MAX);
            let col = (col > 0).then(|| usize::try_from(col).unwrap_or(usize::MAX));
            winc_editor::goto::TargetPos::point(line, col)
        });
        self.open_path_or_new(&path, pos);
        self.raise();
    }
}
