//! 新终端的启动目录：打开的目录，没有打开目录时按设置（`terminal.startFolder`）。

use std::path::{Path, PathBuf};

use super::*;

impl App {
    /// 从终端启动时沿用进程环境。图形界面启动时由登录 shell 提供 SSH 代理套接字。
    pub(super) fn waiting_for_agent(&self) -> bool {
        cfg!(unix)
            && !self.format.formatter.is_ready()
            && !winc_editor::shell::started_from_terminal()
    }

    /// 在远端主机的主目录 `home`（虚拟路径）新建终端标签，不打开目录。
    pub(in crate::app) fn new_terminal_on_host(&mut self, home: &Path) {
        self.new_terminal_tab_in(os_bytes(home.as_os_str()));
    }

    /// 这一批待启动的终端使用的远端主机。
    fn terminal_hosts(&self) -> impl Iterator<Item = winc_backend::Target> + '_ {
        let cwd = self.terminal_cwd();
        self.terminal.want.iter().filter_map(move |want| {
            let dir = if want.is_empty() { &cwd } else { want };
            Some(winc_backend::locate(&helper::bytes_path(dir))?.target)
        })
    }

    /// 远端连接建立后才打开集成时，补写脚本并在完成后唤醒等待的窗口。
    pub(super) fn prepare_terminal_scripts(&self) {
        for host in self.terminal_hosts() {
            let proxy = self.link.proxy.clone();
            crate::app::remote::prepare_scripts(&host, move || {
                if let Some(proxy) = &proxy {
                    let _ = proxy.send_event(UserEvent::RemoteShells);
                }
            });
        }
    }

    /// 返回待建标签中还在准备脚本或 shell 列表的主机。
    pub(crate) fn terminal_awaited_host(&self) -> Option<winc_backend::Target> {
        self.terminal_hosts()
            .find(crate::app::remote::shell_pending)
    }

    /// 是否开着终端，且都没有输入过内容、没有运行配置。
    pub(in crate::app) fn terminals_untouched(&self) -> bool {
        let t = &self.terminal;
        let mut panes = t.all_tabs().flat_map(TermTab::panes);
        t.tab_count() > 0 && panes.all(|tab| !tab.typed && tab.run.is_none())
    }

    /// 打开的目录。没有打开目录时为空，表示用户主目录（辅助进程按空路径处理）。
    pub(super) fn terminal_cwd(&self) -> Vec<u8> {
        self.editor
            .root()
            .map(|root| os_bytes(root.as_os_str()))
            .unwrap_or_default()
    }

    /// 没有指定目录的新终端从哪里启动：有工作区时取当前活动编辑器文件所属的工作区目录
    /// （取不到时回退到打开的主目录）；没有打开目录时是设置中的启动目录。设置为空、写法不符
    /// 或目录不存在时为空，从用户主目录启动。
    pub(super) fn terminal_start_dir(&self) -> Vec<u8> {
        if let Some(workspace) = &self.editor.workspace {
            let folder = self
                .editor
                .active()
                .and_then(|doc| self.document_file_target(doc.id))
                .and_then(|path| workspace.folder_of(path))
                .unwrap_or(&workspace.root);
            return os_bytes(folder.as_os_str());
        }
        let home = crate::app::workspace::picker::home_dir();
        (self.config.terminal_start_folder.as_deref())
            .and_then(|text| start_folder(text, home.as_deref()))
            .filter(|dir| winc_backend::fs::is_dir(dir))
            .map(|dir| os_bytes(dir.as_os_str()))
            .unwrap_or_default()
    }
}

/// 展开设置中的启动目录 `text`：`~` 和 `~/` 开头的路径相对于用户主目录 `home`（Windows 上也接受
/// `~\`），其余须是绝对路径。写法不符或需要主目录而 `home` 为 `None` 时返回 `None`。
fn start_folder(text: &str, home: Option<&Path>) -> Option<PathBuf> {
    let text = text.trim();
    if let Some(rest) = text.strip_prefix('~') {
        let separator = |c: char| c == '/' || (cfg!(windows) && c == '\\');
        if !rest.is_empty() && !rest.starts_with(separator) {
            return None;
        }
        let rest = rest.trim_start_matches(separator);
        return home.map(|home| match rest.is_empty() {
            true => home.to_path_buf(),
            false => home.join(rest),
        });
    }
    let path = PathBuf::from(text);
    path.is_absolute().then_some(path)
}
