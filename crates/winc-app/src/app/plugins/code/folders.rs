//! 插件打开文件夹的请求 `winc/openFolder`，以及 Winc 新建工作树之后的通知
//! `winc/worktreeCreated`。

use std::path::Path;

use super::events::live;
use super::messages::{Reason, Request};
use super::place::{FileRef, place, read_file_ref};
use super::*;
use crate::app::git::worktree::Created;
use crate::app::workspace::project::is_project;

const OPEN_FOLDER: &str = "winc/openFolder";

/// 读取 `winc/openFolder` 的参数。
pub(super) fn open_folder(params: &Json) -> Result<Request, Reason> {
    let folder = read_file_ref(params, OPEN_FOLDER, None)?;
    let new_window = messages::optional_bool(params, OPEN_FOLDER, "newWindow")?.unwrap_or(false);
    Ok(Request::OpenFolder { folder, new_window })
}

impl App {
    /// 处理插件 `plugin` 的 `winc/openFolder` 请求 `id`：先应答，再在本窗口打开 `folder`，
    /// `new_window` 为真时在新窗口打开。
    ///
    /// 在本窗口打开时照常询问未保存的修改和运行中的终端，用户可以取消。
    pub(super) fn code_open_folder(
        &mut self,
        plugin: &str,
        id: Json,
        (folder, new_window): (&FileRef, bool),
        received: Instant,
        receipt: &workspace::Receipt,
    ) {
        let path = self.code_folder_target(plugin, folder, received, receipt);
        let answer = path.as_ref().map(|_| Json::Null).map_err(Clone::clone);
        self.code_answer(plugin, id, OPEN_FOLDER, answer);
        let Ok(path) = path else {
            return;
        };
        if new_window {
            self.open_in_new_window(&path);
        } else if !self.reopen_remote(&path) {
            self.switch_folder(&path);
        }
        self.request_redraw();
    }

    /// 核对权限、位置和用户操作，返回 `winc/openFolder` 要打开的目录。
    ///
    /// 工作区是 `file` 权限的范围，换工作区须有不限目录的文件权限。获准的 `projects` 权限覆盖
    /// 列表中的项目，它们可以是项目文件，也可以在尚未连接的主机上。
    fn code_folder_target(
        &mut self,
        plugin: &str,
        folder: &FileRef,
        received: Instant,
        receipt: &workspace::Receipt,
    ) -> Result<PathBuf, (i32, String)> {
        let listed = self.code_listed_project(plugin, folder);
        if listed.is_none() && self.code_file_root(plugin)?.is_some() {
            return Err(host::denied());
        }
        let known = listed.is_some();
        let path = match listed {
            Some(path) => path,
            None => (self.code_reach(folder)).map_err(|error| (host::UNREACHABLE, error.text()))?,
        };
        receipt.bind((!known).then_some(path.as_path()))?;
        // 远端的目录是否存在在打开时向远端查询，不在界面线程上判断。
        let opens = winc_backend::is_remote(&path) || known && is_project(&path);
        if !opens && !winc_backend::fs::is_dir(&path) {
            let shown = super::place::shown(&path);
            let text = t!("plugin-log-code-not-folder", target = shown);
            return Err((host::FAILED, text));
        }
        self.code_require_interaction(plugin, OPEN_FOLDER, received)?;
        Ok(path)
    }

    /// 记下在仓库 `repository` 中新建了工作树 `created`，由 [`App::code_worktrees_tick`] 通知
    /// 插件。
    pub(in crate::app) fn code_worktree_created(
        &mut self,
        repository: Option<&Path>,
        created: &Created,
    ) {
        let Some(plugins) = &mut self.plugins else {
            return;
        };
        let branch = created.branch.clone().map_or(Json::Null, Json::String);
        plugins.code.worktrees.push(Json::object([
            ("worktree", place(Some(&created.dir))),
            ("repository", place(repository)),
            ("branch", branch),
        ]));
    }

    /// 发出等待中的 `winc/worktreeCreated`，先启动清单中声明 `main.worktrees` 的插件的进程。
    ///
    /// 切换目录会停止进程，等切换完成或取消、新目录的插件设置读好以后才发出。
    pub(super) fn code_worktrees_tick(&mut self, now: Instant) {
        let ready = (self.plugins.as_ref())
            .is_some_and(|plugins| !plugins.code.worktrees.is_empty() && plugins.settled());
        if !ready || self.closing_pending() {
            return;
        }
        let Some(plugins) = &mut self.plugins else {
            return;
        };
        let created = std::mem::take(&mut plugins.code.worktrees);
        let declared: Vec<_> = (plugins.active.code.iter())
            .filter(|(_, code)| code.worktrees)
            .map(|(id, _)| id.clone())
            .collect();
        for plugin in declared {
            // 近期意外退出过多而不能启动的插件收不到通知，其余插件不受影响。
            let _ = self.code_activate(&plugin, false);
        }
        let Some(plugins) = &mut self.plugins else {
            return;
        };
        for params in created {
            let body = messages::notification("winc/worktreeCreated", params);
            for process in plugins.code.running.values_mut().filter(|p| live(p)) {
                process.send(body.clone(), now);
            }
        }
    }
}
