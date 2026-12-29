//! 将后台插件命令的结果和后续执行请求，以及凭据线程的结果送到各自的窗口。

use super::*;
use crate::app::plugins::background::PluginCommandFinished;
use crate::app::plugins::secrets::SecretsDone;

impl Shared {
    /// 为即将执行磁盘更新或移除的插件加上 FS 锁（支持并发操作引用计数）。
    pub(crate) fn lock_plugin_fs(&self, plugin: &str) {
        let mut locked = self.fs_locked_plugins.borrow_mut();
        *locked.entry(plugin.to_owned()).or_insert(0) += 1;
    }

    /// 释放指定插件的一次 FS 锁。
    pub(crate) fn unlock_plugin_fs(&self, plugin: &str) {
        let mut locked = self.fs_locked_plugins.borrow_mut();
        if let Some(count) = locked.get_mut(plugin) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                locked.remove(plugin);
            }
        }
    }

    /// 判断插件目录是否正处于更新或移除锁定中。
    pub(crate) fn is_plugin_fs_locked(&self, plugin: &str) -> bool {
        self.fs_locked_plugins.borrow().contains_key(plugin)
    }

    #[cfg(test)]
    pub(crate) fn record_other_dirty_plugin_page(&self, plugin: &str) {
        self.dirty_plugin_pages
            .borrow_mut()
            .push((WindowKey(u32::MAX), plugin.to_owned()));
    }
}

impl Winc {
    /// 把凭据线程的结果交给发起读写的窗口。该窗口已关闭时，仍须处理的结果（见
    /// [`SecretsDone::outlives_window`]）交给当前窗口，其余的丢弃。
    pub(super) fn secrets_done(
        &mut self,
        event_loop: &ActiveEventLoop,
        recipient: Recipient,
        done: Box<SecretsDone>,
    ) {
        let to = if done.outlives_window() && self.recipient(recipient).is_none() {
            Recipient::Active
        } else {
            recipient
        };
        if let Some(app) = self.recipient(to) {
            app.user_event(event_loop, UserEvent::PluginSecrets(done));
        }
    }

    pub(super) fn sync_plugin_grants(&mut self, from: Option<WindowKey>) {
        if self.windows.len() > 1
            && let Some(source) = from
                .and_then(|key| self.windows.iter().find(|s| s.key == key))
                .map(|s| s.app.state.clone())
        {
            for slot in &mut self.windows {
                if Some(slot.key) != from {
                    slot.app.adopt_plugin_approvals(&source);
                    slot.app.refresh_plugins();
                    slot.app.request_redraw();
                }
            }
        }
    }

    pub(super) fn flush_plugin_fs_ops(&mut self) {
        let fs_ops = std::mem::take(&mut *self.shared.pending_plugin_fs.0.borrow_mut());
        for (from, plugin, work) in fs_ops {
            self.shared.lock_plugin_fs(&plugin);
            let handles: Vec<winc_lsp::ExitHandle> = self
                .windows
                .iter_mut()
                .filter_map(|slot| slot.app.stop_code_plugin_for_fs(&plugin))
                .collect();
            let proxy = from
                .and_then(|key| self.windows.iter().find(|slot| slot.key == key))
                .or_else(|| self.windows.first())
                .and_then(|slot| slot.app.link.proxy.clone());
            let Some(proxy) = proxy else {
                self.shared.unlock_plugin_fs(&plugin);
                continue;
            };
            winc_editor::background::spawn_blocking(move || {
                let deadline = Instant::now() + std::time::Duration::from_secs(2);
                crate::app::plugins::code::wait_plugin_launches(&plugin, deadline);
                for handle in handles {
                    let left = deadline.saturating_duration_since(Instant::now());
                    if !left.is_zero() {
                        handle.wait(left);
                    }
                }
                let result = work();
                let _ = proxy.send_event(UserEvent::PluginFsOperation(plugin, Box::new(result)));
            });
        }
    }

    pub(super) fn deliver_plugin_operation(
        &mut self,
        to: Recipient,
        unlocked: Option<&str>,
        result: Result<crate::app::plugins::PluginOperation, String>,
    ) {
        if let Some(plugin) = unlocked {
            if let Some(watcher) = self.plugin_watcher.as_mut() {
                let seq = watcher.request_refresh();
                watcher.deferred_unlocks.push((plugin.to_owned(), seq));
            } else {
                self.shared.unlock_plugin_fs(plugin);
            }
        }
        let target = if self.recipient(to).is_some() {
            self.recipient(to)
        } else if let Some(key) = self.active
            && self.by_key(key).is_some()
        {
            self.by_key(key)
        } else {
            self.windows.first_mut().map(|slot| &mut slot.app)
        };
        if let Some(app) = target {
            app.plugin_operation(result);
        }
        if unlocked.is_some() && self.plugin_watcher.is_none() {
            for slot in &mut self.windows {
                slot.app.code_settled();
            }
        }
    }

    pub(super) fn plugin_command_finished(
        &mut self,
        event_loop: &ActiveEventLoop,
        recipient: Recipient,
        mut done: Box<PluginCommandFinished>,
    ) {
        let rerun = done
            .take_save_run()
            .and_then(|key| self.shared.plugin_save_runs.borrow_mut().finished(&key));
        if let Some(app) = self.recipient(recipient) {
            app.user_event(event_loop, UserEvent::PluginCommandFinished(done));
        }
        if let Some(again) = rerun
            && let Some(app) = again.window.and_then(|key| self.by_key(key))
        {
            app.resume_plugin_save_run(again);
        }
    }
}
