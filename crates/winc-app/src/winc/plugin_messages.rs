//! 插件跨窗口的消息，以及告知插件的窗口编号和各窗口开着的项目。

use std::path::PathBuf;
use std::sync::Arc;

use super::{Shared, Winc, WindowKey};

/// 插件发给它在其他窗口中的进程的消息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PluginMessage {
    /// 发出消息的窗口。
    pub(crate) from: Option<WindowKey>,
    /// 接收窗口的编号（见 [`WindowKey::number`]），`None` 时为其他所有窗口。
    pub(crate) to: Option<u32>,
    /// 插件标识。
    pub(crate) plugin: String,
    /// 消息内容的 JSON 文字。
    pub(crate) message: Arc<str>,
}

impl WindowKey {
    /// 告知插件的窗口编号，本次运行中不重复。
    pub(crate) fn number(self) -> u32 {
        self.0
    }
}

impl Shared {
    /// 开着目录的各窗口及其现场的键（见 `App::session_key`）。
    pub(crate) fn open_project_windows(&self) -> Vec<(WindowKey, PathBuf)> {
        let projects = self.projects.borrow();
        let open = |(key, root): &(WindowKey, PathBuf)| {
            let project = projects.iter().find(|(window, _)| window == key);
            (*key, project.map_or(root, |(_, file)| file).clone())
        };
        self.roots.borrow().iter().map(open).collect()
    }
}

impl Winc {
    /// 刷新共用的状态里各窗口打开的项目文件，没有变化时不分配内存。
    pub(super) fn refresh_projects(&self) {
        let projects = || {
            (self.windows.iter())
                .filter_map(|slot| Some((slot.key, slot.app.editor.workspace.as_ref()?.project()?)))
        };
        let same = {
            let known = self.shared.projects.borrow();
            known.len() == projects().count()
                && (known.iter().zip(projects()))
                    .all(|((k, p), (key, project))| *k == key && p == project)
        };
        if !same {
            let fresh = projects().map(|(key, project)| (key, project.to_path_buf()));
            *self.shared.projects.borrow_mut() = fresh.collect();
        }
    }

    /// 把 `post` 交给除发出窗口以外的接收窗口。设置窗口不运行插件的进程，不接收消息。
    pub(super) fn deliver_plugin_message(&mut self, post: &PluginMessage) {
        for slot in &mut self.windows {
            if Some(slot.key) != post.from
                && !slot.app.is_settings_window()
                && post.to.is_none_or(|to| slot.key.number() == to)
            {
                slot.app
                    .receive_plugin_message(&post.plugin, post.from, &post.message);
            }
        }
    }
}
