//! 运行记录、文档订阅和后台任务随进程一起释放。

use super::*;
use crate::app::plugins::logs::stamped;
use crate::app::plugins::pages::Editing;

pub(super) const MAX_CRASHES: usize = 256;

impl Process {
    /// 同步撤销授权并发出终止信号，容器交给后台回收。
    fn stop(&mut self) {
        self.phase = Phase::Failed;
        if let Some(peer) = &self.peer {
            peer.terminate();
        }
        self.launch.take();
        self.revoke();
    }
}

impl App {
    /// 退出前需要统一停止的插件，包括仍在查找程序的启动任务。
    pub(in crate::app) fn has_code_processes(&self) -> bool {
        self.plugins
            .as_ref()
            .is_some_and(|p| !p.code.running.is_empty())
    }

    /// 插件 `plugin` 的进程是否仍是启动序号为 `generation` 的那一次并在运行。
    pub(in crate::app) fn code_process_live(&self, plugin: &str, generation: u64) -> bool {
        self.plugins
            .as_ref()
            .and_then(|p| p.code.running.get(plugin))
            .is_some_and(|p| p.running() && p.generation == generation)
    }

    /// 列出本窗口中尚未保存、正在组字或仍有在途保存请求的文件页面所属插件。
    pub(crate) fn dirty_plugin_pages(&self) -> impl Iterator<Item = &str> {
        let composing = self.composing_page();
        self.plugins
            .iter()
            .flat_map(|plugins| plugins.pages.iter())
            .filter(|page| page.file.is_some() && !page.detached())
            .filter(move |page| {
                self.editor
                    .page_index(page.doc)
                    .is_some_and(|i| self.editor.documents[i].is_dirty())
                    || composing == Some(page.doc)
                    || self.page_request_pending(page.doc)
            })
            .map(|page| page.plugin.as_str())
    }

    /// 仅检查当前窗口是否有未保存的文件页面（用于打开目录、重启本窗口进程等本地操作）。
    pub(in crate::app) fn keep_editing_pages(&mut self, plugin: Option<&str>) -> bool {
        self.keep_editing_pages_scoped(plugin, false)
    }

    /// 检查所有窗口是否有未保存的文件页面（用于停用/更新/卸载/撤权等全局变更）。
    pub(in crate::app) fn keep_editing_pages_anywhere(&mut self, plugin: Option<&str>) -> bool {
        self.keep_editing_pages_scoped(plugin, true)
    }

    fn keep_editing_pages_scoped(&mut self, plugin: Option<&str>, cross_window: bool) -> bool {
        let other = cross_window
            && self
                .link
                .shared
                .has_other_dirty_plugin_page(self.link.key, plugin);
        let has_affected = self.plugins.as_ref().is_some_and(|plugins| {
            plugins.pages.iter().any(|page| {
                page.file.is_some() && !page.detached() && plugin.is_none_or(|id| id == page.plugin)
            })
        });
        let local = if has_affected {
            self.flush_page_inputs();
            self.dirty_plugin_pages()
                .any(|id| plugin.is_none_or(|wanted| wanted == id))
        } else {
            false
        };
        let keep = other || local;
        if keep {
            self.notify(NoticeKind::Error, t!("plugin-page-finish-editing"));
        }
        keep
    }

    /// 权限或进程失效后保留未保存的内容，后续进程不能接管这些标签。
    pub(in crate::app::plugins) fn detach_pages(&mut self, plugin: Option<&str>) {
        self.flush_page_inputs();
        let composing = self.composing_page();
        if let Some((doc, _, _)) = self.plugins.as_ref().and_then(|p| p.pages.interaction)
            && self
                .plugin_page(doc)
                .is_some_and(|p| plugin.is_none_or(|name| p.plugin == name))
        {
            self.clear_page_target(doc);
        }
        if let Some(id) = self.plugins.as_ref().and_then(|p| p.pages.typing)
            && self
                .plugin_page(id)
                .is_some_and(|p| plugin.is_none_or(|name| p.plugin == name))
        {
            if self.focus == Focus::PageField {
                self.leave_page_field(id);
            } else if let Some(plugins) = &mut self.plugins {
                plugins.pages.typing = None;
            }
        }
        let Some(plugins) = &mut self.plugins else {
            return;
        };
        plugins.timers.retire_animations(&plugins.pages, plugin);
        let mut retained = Vec::new();
        let mut released = Vec::new();
        let (mut chars, mut bytes) = (0, 0);
        for page in plugins
            .pages
            .iter_mut()
            .filter(|page| !page.detached() && plugin.is_none_or(|id| id == page.plugin))
        {
            page.focus = None;
            plugins.timers.take_players(page.doc);
            let index = page
                .file
                .as_ref()
                .and_then(|_| self.editor.page_index(page.doc));
            if let Some(index) = index.filter(|&i| {
                self.editor.documents[i].is_dirty()
                    || composing == Some(page.doc)
                    || plugins.code.saving.iter().any(|p| p.tab == page.doc)
            }) {
                self.editor.documents[index].history.mark_unsaved();
                page.editing = Editing::Detached(
                    plugins
                        .code
                        .views
                        .as_ref()
                        .and_then(|v| v.recovery(page.doc)),
                );
                for input in page.active_inputs() {
                    input.field.cancel_deferred_edits();
                }
                for state in page.view.anims.values_mut() {
                    state.playing = false;
                    state.next = None;
                }
                retained.push((page.doc, page.plugin.clone()));
            } else {
                if let Some(index) = index {
                    self.editor.documents[index].revision = 0;
                }
                chars += std::mem::take(&mut page.live);
                bytes += std::mem::take(&mut page.field_bytes);
                released.push((
                    std::mem::take(&mut page.inputs),
                    std::mem::take(&mut page.controls),
                ));
                page.checkpoint = None;
                page.editing = Editing::Inactive;
                page.disk = page.file.as_ref().map(|_| Default::default());
            }
        }
        if !released.is_empty() {
            plugins.pages.field_chars -= chars;
            plugins.pages.storage.bytes -= bytes;
            winc_editor::background::spawn(move || drop(released));
        }
        if !retained.is_empty() {
            for (_, name) in retained {
                if let Some(process) = plugins.code.running.get_mut(&name)
                    && process.assets.bytes() != 0
                {
                    let task = assets::Freezing::start(
                        std::mem::take(&mut process.assets),
                        &plugins.pages,
                        &name,
                        self.link.proxy.clone(),
                    );
                    plugins.pages.freezing.push(task);
                }
            }
            self.notify(NoticeKind::Error, t!("plugin-page-detached"));
        }
    }

    /// 在更新或移除插件目录前停止进程，并将干净的打开页面置为挂起等待恢复，返回等待回收句柄。
    pub(crate) fn stop_code_plugin_for_fs(&mut self, plugin: &str) -> Option<winc_lsp::ExitHandle> {
        let handle = self
            .plugins
            .as_ref()
            .and_then(|p| p.code.running.get(plugin))
            .and_then(|p| p.peer.as_ref())
            .map(winc_lsp::Peer::exit_handle);
        let has_pages = self
            .plugins
            .as_ref()
            .is_some_and(|p| p.pages.any_of(plugin));
        self.code_remove(plugin, false);
        if let Some(plugins) = self.plugins.as_mut()
            && !plugins.code.suspended.iter().any(|id| id == plugin)
        {
            plugins.code.suspended.push(plugin.to_owned());
        }
        if has_pages {
            self.suspend_plugin_pages(plugin);
            self.request_redraw();
        }
        handle
    }

    /// 工具安装或 `PATH` 刷新后清除缺失程序缓存，恢复文档自动激活。
    pub(in crate::app::plugins) fn clear_missing_code_programs(&mut self) {
        let had = self
            .plugins
            .as_mut()
            .is_some_and(|p| !std::mem::take(&mut p.code.missing_programs).is_empty());
        if had {
            self.code_subscriptions();
        }
    }

    /// 统一重置插件 `plugin` 的页面状态、释放预览布局与状态缓存，返回涉及的文档标识。
    pub(super) fn reset_plugin_pages(
        &mut self,
        plugin: &str,
        mut next: impl FnMut(&mut super::super::pages::PluginPage) -> PageState,
    ) -> Vec<DocumentId> {
        let Some(plugins) = self.plugins.as_mut() else {
            return Vec::new();
        };
        let mut old = Vec::new();
        let mut docs = Vec::new();
        for page in plugins.pages.of_plugin_mut(plugin) {
            plugins.timers.take_players(page.doc);
            docs.push(page.doc);
            let state = next(page);
            old.push(std::mem::replace(&mut page.state, state));
        }
        for &doc in &docs {
            self.preview.pages.retire(doc, |bytes, layout| {
                plugins.pages.storage.release(bytes, layout);
            });
        }
        if !old.is_empty() {
            plugins.pages.release_states(plugin, old);
        }
        docs
    }

    fn suspend_plugin_pages(&mut self, plugin: &str) {
        self.reset_plugin_pages(plugin, |_| PageState::Starting);
    }

    /// 移除一次运行的全部状态，意外退出时记录插件标识与时刻。
    pub(super) fn code_remove(&mut self, plugin: &str, crashed: bool) {
        self.code_language_stop(Some(plugin));
        // 进程退出后它的建议不再有效。
        self.forget_code_ghost(Some(plugin));
        let Some(plugins) = &mut self.plugins else {
            return;
        };
        let code = &mut plugins.code;
        let Some(process) = code.running.get_mut(plugin) else {
            return;
        };
        for pending in code.saving.iter_mut().filter(|p| p.plugin == plugin) {
            pending.cancel(Instant::now());
        }
        code.staged.retain(|_, s| s.plugin != plugin);
        process.stop();
        let generation = process.generation;
        let terminals: Vec<(u16, u64)> = process.terminals.alive().collect();
        let followed = std::mem::take(&mut process.followed);
        let problems = (!process.problems.is_empty()).then(|| process.take_problems());
        self.detach_pages(Some(plugin));
        let Some(plugins) = &mut self.plugins else {
            return;
        };
        let removed = plugins.code.running.remove(plugin);
        plugins.watch_keys();
        let code = &mut plugins.code;
        code.note_icons.forget(plugin);
        let marks = code.file_marks.remove(plugin);
        let repaint = marks.is_some()
            || removed
                .as_ref()
                .is_some_and(|p| !p.badges.is_empty() || !p.status.is_empty());
        let usage = plugins.pages.release_assets(plugin);
        winc_editor::background::spawn(move || drop((removed, usage, marks)));
        if crashed {
            if code.crashes.len() == MAX_CRASHES {
                code.crashes.pop_front();
            }
            let now = Instant::now();
            code.crashes.push_back((plugin.to_owned(), now));
            code.documents.reconsider(now);
        }
        if !followed.is_empty() {
            code.mark_epoch = code.mark_epoch.wrapping_add(1);
            code.documents.retire(plugin, generation, followed);
            self.request_redraw();
        } else if repaint {
            self.request_redraw();
        }
        self.fail_plugin_formats(plugin);
        self.clear_plugin_problem_sources(problems.as_slice());
        self.code_terminals_stop(terminals);
        self.code_asks_tick();
    }

    /// 处理插件 `plugin` 发来的 `$/cancelRequest`：撤销在途任务、差异、终端读取、待保存终端启动与询问。
    pub(super) fn code_cancel(&mut self, plugin: &str, id: Json, now: Instant) {
        self.code_language_cancel(plugin, &id);
        let saved = self
            .plugin_runtime
            .command_runs
            .cancel_pending_terminal(plugin, &id);
        let Some(process) = (self.plugins.as_mut()).and_then(|p| p.code.running.get_mut(plugin))
        else {
            return;
        };
        for job in &mut process.jobs {
            job.cancel_request(&id);
        }
        process.diffs.cancel_request(&id);
        if process.terminals.cancel(&id) || saved {
            let (code, message) = host::cancelled();
            process.send(messages::error_response(id.clone(), code, &message), now);
        }
        if process.asking.as_ref().is_some_and(|a| a.id == id) {
            process.asking = None;
            let (code, message) = host::cancelled();
            process.send(messages::error_response(id, code, &message), now);
            self.code_asks_tick();
        }
    }

    /// 关闭窗口或停用模块时撤销所有启动、任务及文档订阅。
    pub(crate) fn stop_code_plugins(&mut self) {
        self.code_language_stop(None);
        self.code_forget_problems();
        self.forget_code_ghost(None);
        let Some(plugins) = &mut self.plugins else {
            return;
        };
        let mut usage = Vec::new();
        let mut terminals = Vec::new();
        let mut plugins_stopped = Vec::new();
        for (id, process) in &mut plugins.code.running {
            process.stop();
            plugins_stopped.push(id.clone());
            terminals.extend(process.terminals.alive());
            usage.extend(plugins.pages.release_assets(id));
        }
        let mut code = std::mem::take(&mut plugins.code);
        code.saving.clear();
        if !code.running.is_empty()
            || !code.colors.is_empty()
            || !code.line_marks.is_empty()
            || !code.notes.is_empty()
            || !code.documents.retired.is_empty()
        {
            winc_editor::background::spawn(move || drop((code, usage)));
        }
        plugins.images = Default::default();
        plugins.timers = Default::default();
        self.preview.pages = Default::default();
        self.editor.watch_plugin_documents(false);
        for id in plugins_stopped {
            self.fail_plugin_formats(&id);
        }
        self.code_terminals_stop(terminals);
        self.code_asks_tick();
    }

    /// 无法按序交付时记录原因并终止运行。
    pub(super) fn code_transport_failed(&mut self, plugin: &str) {
        let message = t!(
            "plugin-log-code-transport",
            name = self.plugin_display_name(plugin)
        );
        self.code_log(plugin, &stamped(&message));
        self.code_remove(plugin, true);
        self.code_failed(plugin, &message);
    }

    /// 重新核对运行条件。等待项目设置时保留页面，暂停进程。
    pub(in crate::app) fn code_contributions_changed(&mut self, old: &Contributions) {
        let Some(plugins) = &mut self.plugins else {
            return;
        };
        plugins.code.missing_programs.retain(|id| {
            old.code
                .get(id)
                .zip(plugins.active.code.get(id))
                .is_some_and(|(a, b)| a.launch == b.launch)
        });
        let loading = plugins.project.as_ref().is_some_and(|p| !p.loaded);
        let mut removed = Vec::new();
        let now = Instant::now();
        for (id, process) in &mut plugins.code.running {
            let new = plugins.active.code.get(id);
            if new.is_none()
                || old
                    .code
                    .get(id)
                    .zip(new)
                    .is_some_and(|(a, b)| a.launch != b.launch || a.grants != b.grants)
            {
                removed.push(id.clone());
                if plugins.pages.any_of(id) {
                    plugins.code.suspended.push(id.clone());
                }
            } else if let Some(new) = new
                && process.phase == Phase::Running
                && process.settings != new.settings
            {
                process.settings = new.settings.clone();
                let settings = Json::object([("settings", new.settings.clone())]);
                process.send(
                    messages::notification("winc/settingsChanged", settings),
                    now,
                );
            }
        }
        for id in removed {
            self.code_remove(&id, false);
            if loading {
                self.suspend_plugin_pages(&id);
            }
        }
        self.code_subscriptions();
    }

    /// 即使设置生效后没有可用插件，也要结束页面的等待状态。
    pub(crate) fn code_settled(&mut self) {
        let Some(plugins) = &mut self.plugins else {
            return;
        };
        if !plugins.settled() {
            return;
        }
        plugins
            .code
            .crashes
            .retain(|(id, _)| plugins.active.code.contains_key(id));
        let (ready, still_locked): (Vec<_>, Vec<_>) = std::mem::take(&mut plugins.code.suspended)
            .into_iter()
            .partition(|id| !self.link.shared.is_plugin_fs_locked(id));
        plugins.code.suspended = still_locked;
        if !ready.is_empty() {
            self.sidebar_pages_changed();
            // 操作未改变插件时贡献不变，仍须重新核对已打开的文档才能再次启动进程。
            self.code_subscriptions();
        }
        for id in ready {
            if self.plugins.as_ref().is_some_and(|p| p.pages.any_of(&id))
                && let Err(reason) = self.code_activate(&id, false)
            {
                self.code_fail_pages(&id, &reason);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stop_code_plugin_for_fs_suspends_open_pages_and_waits_for_unlock() {
        let mut app = App::for_test(winc_editor::Editor::default(), Config::default());
        app.plugins = Some(Box::default());
        app.plugins.as_mut().unwrap().catalog =
            Some(Arc::new(PluginCatalog::load(PathBuf::new(), &[], || true)));
        let doc = app.editor.allocate_id();
        app.plugins
            .as_mut()
            .unwrap()
            .pages
            .register_tab(doc, "acme.fs", "main", None);
        if let Some(page) = app.plugins.as_mut().unwrap().pages.get_mut(doc) {
            page.state = PageState::Ready(Arc::new(PageTree::new(Vec::new())));
        }
        app.link.shared.lock_plugin_fs("acme.fs");
        let _ = app.stop_code_plugin_for_fs("acme.fs");

        let plugins = app.plugins.as_ref().unwrap();
        assert!(plugins.code.suspended.iter().any(|id| id == "acme.fs"));
        assert!(matches!(
            plugins.pages.get(doc).unwrap().state,
            PageState::Starting
        ));
        assert!(app.code_activate("acme.fs", false).is_err());

        app.code_settled();
        assert!(
            app.plugins
                .as_ref()
                .unwrap()
                .code
                .suspended
                .iter()
                .any(|id| id == "acme.fs")
        );

        app.link.shared.unlock_plugin_fs("acme.fs");
        app.code_settled();
        assert!(
            !app.plugins
                .as_ref()
                .unwrap()
                .code
                .suspended
                .iter()
                .any(|id| id == "acme.fs")
        );
        assert!(matches!(
            app.plugins.as_ref().unwrap().pages.get(doc).unwrap().state,
            PageState::Failed(_)
        ));
    }
}
