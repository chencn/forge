//! `winc` 的测试辅助：测试中没有事件循环，直接加入窗口、执行处理完一个事件后的那一步（见
//! `app/snapshot/windows.rs`）。

use super::*;

impl Winc {
    /// 加入一个窗口，返回分到的编号（测试没有事件循环，用不到代理）。
    pub(crate) fn add_detached(&mut self, app: App) -> WindowKey {
        let (key, _) = self.reserve();
        self.add(key, app);
        key
    }

    /// 编号为 `key` 的窗口。
    ///
    /// # Panics
    ///
    /// 没有这个窗口时 panic。
    pub(crate) fn app(&mut self, key: WindowKey) -> &mut App {
        self.by_key(key).expect("没有这个窗口")
    }

    /// 测试用：按加入顺序返回所有窗口的编号。
    pub(crate) fn keys(&self) -> Vec<WindowKey> {
        self.windows.iter().map(|slot| slot.key).collect()
    }

    /// 测试用：把当前窗口设为 `key`，与窗口获得焦点时相同。
    pub(crate) fn set_active(&mut self, key: WindowKey) {
        self.activate(key);
    }

    /// 测试用：跑一遍处理完事件后的那一步，返回窗口的请求和是否该结束事件循环。
    pub(crate) fn settle_for_test(&mut self) -> (Vec<Request>, bool) {
        self.settle()
    }

    /// 测试用：记下其他窗口开着的目录。
    pub(crate) fn remember_windows_for_test(&mut self) {
        self.remember_windows();
    }

    /// 测试用：在当前窗口里打开一个项目会话并切过去（无事件循环，目录同步打开）。
    pub(crate) fn open_project_for_test(&mut self, folder: &Path) -> Option<WindowKey> {
        let key = self.new_project_session(None, folder, None)?;
        self.activate(key);
        Some(key)
    }

    /// 测试用：当前激活窗口编号。
    pub(crate) fn active_key_for_test(&self) -> Option<WindowKey> {
        self.active_key()
    }

    /// 测试用：模拟界面发起关闭项目请求。
    pub(crate) fn request_close_project_for_test(&mut self, key: WindowKey) {
        self.shared.request(Request::CloseProject(key));
    }

    /// 测试用：模拟界面发起打开项目请求。
    pub(crate) fn request_open_project_for_test(&mut self, folder: &Path) {
        self.shared.request(Request::OpenProject(folder.to_path_buf()));
    }

    /// 测试用：执行窗口记录里排队的请求（启动恢复场景没有事件循环）。
    pub(crate) fn process_requests_for_test(&mut self) {
        loop {
            let (requests, exit) = self.settle();
            if exit || requests.is_empty() {
                break;
            }
            for request in requests {
                match request {
                    Request::OpenProject(folder) => {
                        if let Some(key) = self.open_project_for_test(&folder) {
                            let _ = key;
                        }
                    }
                    Request::Focus(key, _) => self.activate(key),
                    Request::CloseProject(key) => match self.slot_of(key) {
                        Some((i, true)) => {
                            if let Some(app) = self.by_key(key) {
                                app.close_project_session();
                            }
                            let next = self.windows[i]
                                .parked
                                .iter()
                                .filter(|p| p.app.editor.root().is_some())
                                .max_by_key(|p| p.active_at)
                                .map(|p| p.key);
                            if let Some(next) = next {
                                self.activate(next);
                                if let Some((i, true)) = self.slot_of(next) {
                                    self.windows[i].parked.retain(|p| p.key != key);
                                }
                            }
                        }
                        Some((i, false)) => {
                            if let Some(pos) =
                                self.windows[i].parked.iter().position(|p| p.key == key)
                            {
                                let mut parked = self.windows[i].parked.remove(pos);
                                parked.app.close_project_session();
                            }
                        }
                        None => {}
                    },
                    _ => {}
                }
            }
        }
    }

    /// 测试用：走退出时记录现场的流程。
    pub(crate) fn record_exit_for_test(&mut self) {
        self.record_exit();
    }

    /// 测试用：所有会话（前台与后台）的窗口编号与目录。
    pub(crate) fn session_roots_for_test(&self) -> Vec<(WindowKey, PathBuf)> {
        self.windows
            .iter()
            .flat_map(|slot| {
                std::iter::once((slot.key, &slot.app)).chain(
                    slot.parked
                        .iter()
                        .map(|p| (p.key, &p.app)),
                )
            })
            .filter_map(|(key, app)| Some((key, app.editor.root()?.to_path_buf())))
            .collect()
    }

    /// 测试用：取出各语言服务器进程的事件并交给各窗口，与唤醒事件到达后相同。
    #[cfg(unix)]
    pub(crate) fn poll_lsp_for_test(&mut self) {
        self.shared.lsp.borrow_mut().drain(None);
        self.deliver_lsp();
    }

    /// 测试用：是否有语言服务器进程在运行或进行关闭握手。
    #[cfg(unix)]
    pub(crate) fn lsp_running_for_test(&self) -> bool {
        self.shared.lsp.borrow().running()
    }
}
