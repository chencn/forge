//! 全部更新时，官方列表的插件共用一份索引，手动 Git 安装的插件按仓库分组。
//! 每组下载完成后逐个确认替换，取消某个插件不影响其余插件。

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
        let mut groups: Vec<(Option<String>, Vec<git::PluginGitUpdate>)> = Vec::new();
        for plugin in catalog.plugins.iter() {
            if !self.plugin_update_hint(plugin).0 {
                continue;
            }
            let Some(target) = self.plugin_git_update(plugin) else {
                continue;
            };
            let repository = (target.source.registry.is_none()).then(|| target.source.repository());
            match groups.iter_mut().find(|(known, _)| *known == repository) {
                Some((_, targets)) => targets.push(target),
                None => groups.push((repository, vec![target])),
            }
        }
        if let Some(plugins) = &mut self.plugins {
            plugins.updates.queue = groups.into_iter().map(|(_, targets)| targets).collect();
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
            let Some(targets) = plugins.updates.queue.pop_front() else {
                self.refresh_plugins();
                return;
            };
            let Some(first) = targets.first() else {
                continue;
            };
            let step = (first.id.clone(), Step::Cloning);
            plugins.updates.current = Some(step.clone());
            self.request_redraw();
            self.update_plugin_group(targets);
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

    #[cfg(test)]
    pub(in crate::app::plugins) fn plugin_update_current_id(&self) -> Option<&str> {
        self.plugin_update_current().map(|(id, _)| id.as_str())
    }

    #[cfg(test)]
    pub(in crate::app::plugins) fn set_update_confirming_for_test(
        &mut self,
        current: &str,
        pending: impl IntoIterator<Item = InstallPlugin>,
    ) {
        if let Some(plugins) = &mut self.plugins {
            plugins.updates.current = Some((current.to_owned(), Step::Confirming));
            plugins.updates.pending = pending.into_iter().collect();
        }
    }

    #[cfg(test)]
    pub(in crate::app::plugins) fn plugin_update_pending_len(&self) -> usize {
        self.plugins.as_ref().map_or(0, |p| p.updates.pending.len())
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

    /// 说明插件没有装好的原因 `errors`。独立设置窗口不绘制通知，改用提示框，此时返回 `true`：
    /// 其余插件等提示框关闭后再继续，否则它们的确认框会因已有提示框而无法显示。
    /// `more` 表示调用方在关闭提示框后还有排入队列的插件要继续处理。
    pub(in crate::app) fn plugin_install_failed(
        &mut self,
        errors: Vec<String>,
        more: bool,
    ) -> bool {
        if errors.is_empty() {
            return false;
        }
        if !self.is_settings_window() {
            for error in errors {
                self.notify(NoticeKind::Error, error);
            }
            return false;
        }
        let waiting = matches!(
            self.plugin_update_current(),
            Some((_, Step::Ready | Step::Confirming))
        );
        let advance = !waiting && (more || self.plugin_update_all_running());
        self.show_in_app_alert(
            &errors.join("\n"),
            "",
            vec![AlertButton::cancel(t!("common-close"))],
            None,
            false,
            move |_, _| advance.then_some(UserEvent::PluginUpdateNext),
        )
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
