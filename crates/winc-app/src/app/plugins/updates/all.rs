//! 「全部更新」与依次安装：逐个仓库运行「从 Git 更新」，再逐个确认或安装准备好的插件。
//!
//! 每个仓库只克隆一次，从它安装的有可用更新的插件都由这次克隆更新。每个插件仍然显示替换
//! 确认。一步结束（已替换、已是最新、失败或被取消）之后才开始下一步。来源中有多个插件时
//! 所选的插件也经同一队列依次安装。

use super::*;

impl App {
    /// 返回正在「全部更新」或依次安装时为 `true`。
    pub(crate) fn plugin_update_all_running(&self) -> bool {
        self.plugins
            .as_ref()
            .is_some_and(|plugins| plugins.updates.current.is_some())
    }

    /// 停止「全部更新」或依次安装，不再开始其余的仓库和插件。
    pub(in crate::app) fn stop_plugin_update_all(&mut self) {
        if let Some(plugins) = &mut self.plugins {
            plugins.updates.queue.clear();
            plugins.updates.pending.clear();
            plugins.updates.current = None;
        }
    }

    /// 依次更新全部有可用更新的插件，同一仓库的插件由一次克隆更新。
    pub(in crate::app) fn update_all_plugins(&mut self) {
        if !self.plugins_enabled()
            || self.plugin_update_all_running()
            || self.overlays.form_dialog.is_some()
            || self.overlays.alert.is_some()
        {
            return;
        }
        let Some(catalog) = self.plugins.as_ref().and_then(|p| p.catalog.clone()) else {
            return;
        };
        let mut repos: Vec<(String, String, Vec<git::PluginGitUpdate>)> = Vec::new();
        for plugin in catalog.plugins.iter() {
            if !self.plugin_update_hint(plugin).0 {
                continue;
            }
            let Some((id, source)) = self.plugin_git_source_at(&plugin.folder) else {
                continue;
            };
            let repository = source.repository();
            let target = git::PluginGitUpdate {
                id,
                commit: source.commit,
                path: source.path,
            };
            match repos.iter_mut().find(|(known, _, _)| *known == repository) {
                Some((_, _, targets)) => targets.push(target),
                None => repos.push((repository, source.url, vec![target])),
            }
        }
        if let Some(plugins) = &mut self.plugins {
            plugins.updates.queue = repos
                .into_iter()
                .map(|(_, url, targets)| (url, targets))
                .collect();
        }
        self.next_plugin_update();
    }

    /// 把准备好的插件排入队列。没有正在进行的步骤时立即开始。
    pub(in crate::app) fn queue_plugin_installs(
        &mut self,
        prepared: impl IntoIterator<Item = InstallPlugin>,
    ) {
        let Some(plugins) = &mut self.plugins else {
            return;
        };
        plugins.updates.pending.extend(prepared);
        if plugins.updates.current.is_none() {
            self.next_plugin_update();
        }
    }

    /// 开始下一步：先处理准备好的插件，再克隆下一个仓库，都没有剩余时结束。
    pub(in crate::app) fn next_plugin_update(&mut self) {
        loop {
            let Some(plugins) = &mut self.plugins else {
                return;
            };
            plugins.updates.current = None;
            if let Some(prepared) = plugins.updates.pending.pop_front() {
                let step = (prepared.id.clone(), Step::Ready);
                plugins.updates.current = Some(step.clone());
                self.plugin_prepared(Ok(prepared));
                // 显示了确认、开始了替换或已进入下一步时等待，否则继续下一个。
                if self.plugin_update_current() != Some(&step) {
                    return;
                }
                continue;
            }
            let Some((url, targets)) = plugins.updates.queue.pop_front() else {
                self.refresh_plugins();
                return;
            };
            let step = (url.clone(), Step::Cloning);
            plugins.updates.current = Some(step.clone());
            self.request_redraw();
            self.update_plugins_from_git(&url, targets);
            // 没有当场完成也没有开始克隆时（例如已有对话框），跳过这个仓库。
            let cloning = self
                .plugins
                .as_ref()
                .is_some_and(|plugins| plugins.git.cloning());
            if cloning || self.plugin_update_current() != Some(&step) {
                return;
            }
        }
    }

    fn plugin_update_current(&self) -> Option<&(String, Step)> {
        self.plugins.as_ref()?.updates.current.as_ref()
    }

    /// 「全部更新」是否正在克隆仓库。
    pub(in crate::app) fn plugin_update_cloning(&self) -> bool {
        matches!(self.plugin_update_current(), Some((_, Step::Cloning)))
    }

    /// 当前仓库的克隆结束时开始下一步：准备好的插件已排入队列，或已是最新、失败、被取消。
    pub(in crate::app) fn plugin_update_clone_ended(&mut self) {
        if self.plugin_update_cloning() {
            self.next_plugin_update();
        }
    }

    /// 插件 `id` 的替换确认将要显示：属于「全部更新」或依次安装时记下并返回 `true`。
    pub(in crate::app) fn plugin_update_confirming(&mut self, id: &str) -> bool {
        self.set_plugin_update_step(id, &[Step::Ready], Step::Confirming)
    }

    /// 插件 `id` 开始替换：属于「全部更新」或依次安装时记下。
    pub(in crate::app) fn plugin_update_installing(&mut self, id: &str) {
        self.set_plugin_update_step(id, &[Step::Ready, Step::Confirming], Step::Installing);
    }

    /// 插件目录操作结束：`id` 为已安装插件的标识，失败时为 `None`。属于「全部更新」或依次
    /// 安装的替换结束后开始下一步。
    pub(in crate::app) fn plugin_update_installed(&mut self, id: Option<&str>) {
        let finished = matches!(self.plugin_update_current(), Some((current, Step::Installing))
            if id.is_none_or(|id| id == current));
        if finished {
            self.next_plugin_update();
        }
    }

    fn set_plugin_update_step(&mut self, id: &str, from: &[Step], to: Step) -> bool {
        let Some(plugins) = &mut self.plugins else {
            return false;
        };
        match &mut plugins.updates.current {
            Some((current, step)) if current == id && from.contains(step) => {
                *step = to;
                true
            }
            _ => false,
        }
    }
}
