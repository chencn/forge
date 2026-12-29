//! 远端会话的询问轮询、断线重连、取消与断开。

use super::*;

impl App {
    /// 处理 `ssh` 送达的输入请求；没有连接在进行时丢弃，askpass 程序按取消处理。
    pub(in crate::app) fn poll_remote_questions(&mut self) {
        while let Ok(question) = self.remote.questions.1.try_recv() {
            if self.remote.connecting.is_some() {
                self.open_question(Asker::Remote, question);
            }
        }
    }

    /// 到 `target` 的连接意外中断：打开的目录在该主机上时自动重新连接一次（不向用户提问）；
    /// 不成功时提示，并提供重新连接的按钮。
    ///
    /// 没有定时的重试：连接中断时、之后窗口每次重新获得焦点时各试一次（见
    /// [`App::check_remote`]），电脑从睡眠中醒来、网络恢复后回到窗口即可接上。
    pub(in crate::app) fn remote_closed(&mut self, target: &Target) {
        self.code_watch_host();
        let root = self.editor.root().map(Path::to_path_buf);
        let Some(root) = root.filter(|root| {
            winc_backend::locate(root).is_some_and(|location| location.target == *target)
        }) else {
            return;
        };
        let Some(location) = winc_backend::locate(&root) else {
            return;
        };
        // 连接对话框开着时不抢它的位置：那里的连接结束后，下一次获得焦点再试。
        let busy = self.remote.connecting.is_some() || self.remote.form.is_some();
        if busy || self.remote.paused || !self.target_allowed(&location.target) {
            return;
        }
        let path = String::from_utf8_lossy(&location.path).into_owned();
        self.remote_open(location.target, path, After::Restore);
    }

    /// 窗口重新获得焦点时调用：打开的目录所在主机的连接已不可用时重新连接（见
    /// [`App::remote_closed`]）。连接是进程内各窗口共用的，中断的通知只送到发起连接的窗口。
    pub(in crate::app) fn check_remote(&mut self) {
        self.code_watch_host();
        let target = (self.editor.root())
            .and_then(winc_backend::locate)
            .map(|location| location.target);
        if let Some(target) = target.filter(|target| !remote::is_connected(target)) {
            self.remote_closed(&target);
        }
    }

    /// 记为正在连接 `devbox`，返回这次连接的中止入口；不启动 `ssh`。用到它的测试只在 Unix 上
    /// 编译。
    #[cfg(all(test, unix))]
    pub(in crate::app) fn begin_connection_for_test(&mut self) -> remote::Abort {
        let abort = remote::Abort::default();
        self.remote.abort = Some(abort.clone());
        self.remote.connecting = Target::new("devbox");
        abort
    }

    /// 取消正在进行的连接（提示上的「取消」）：结束 `ssh`，后台的连接随即以失败返回；服务
    /// 进程已经启动、正在取得目录的路径时同样有效。
    pub(in crate::app) fn cancel_remote(&mut self) {
        if let Some(abort) = &self.remote.abort {
            self.remote.declined = true;
            abort.abort();
        }
    }

    /// 连接对话框填写的主机是否是 `target`。
    pub(super) fn dialog_is_for(&self, target: &Target) -> bool {
        self.remote.form.as_ref().is_some_and(|(host, port)| {
            let port = parse_port(port).ok();
            port.and_then(|port| Target::with_port(host, port)).as_ref() == Some(target)
        })
    }

    /// 正在进行的连接是否是连接对话框的那一个。
    pub(super) fn dialog_connecting(&self) -> bool {
        let connecting = self.remote.connecting.as_ref();
        connecting.is_some_and(|target| self.dialog_is_for(target))
    }

    /// 到 `target` 的连接结束时调用：另一台主机的连接对话框为它的询问让位后还没有恢复时，重新
    /// 显示。已有别的对话框时不再恢复。
    pub(super) fn return_connect_dialog(&mut self, target: &Target) {
        if self.dialog_is_for(target) {
            return;
        }
        let Some((host, port)) = self.remote.form.clone() else {
            return;
        };
        match &self.overlays.form_dialog {
            Some(dialog) if matches!(dialog.kind, FormKind::Connect) => {}
            Some(_) => self.remote.form = None,
            None => self.open_connect_dialog(&host, &port, false),
        }
    }

    /// 结束连接对话框，不触发用户取消时的操作。
    pub(super) fn finish_connect_dialog(&mut self) {
        self.remote.form = None;
        self.connect_dialog_steps_aside();
        if self.remote.stepping {
            self.close_form_dialog();
        }
    }

    /// 是否正在连接远端主机，以打开目录 `folder`。
    pub(crate) fn connecting_to(&self, folder: &Path) -> bool {
        let Some(target) = &self.remote.connecting else {
            return false;
        };
        self.remote.after == After::Open
            && winc_backend::locate(folder).is_some_and(|at| {
                at.target == *target && at.path == self.remote.connecting_folder.as_bytes()
            })
    }

    /// 命令「断开 SSH 连接」：关闭打开的远端目录，并断开到该主机的连接。
    ///
    /// 连接是进程内各窗口共用的：其他窗口打开着同一主机上的目录时，它们会提示连接已断开。
    pub(in crate::app) fn remote_disconnect(&mut self) {
        let target = (self.editor.root())
            .and_then(winc_backend::locate)
            .map(|location| location.target);
        let Some(target) = target else {
            return;
        };
        self.request_folder_close(Some(target));
    }

    /// 关闭 SSH 远程模块时调用：断开全部非 WSL 的远端连接（WSL 为本机子系统，不受该开关影响）。
    pub(in crate::app) fn stop_remote(&mut self) {
        for target in remote::connected() {
            if target.distro().is_none() {
                remote::disconnect(&target);
            }
        }
    }
}
