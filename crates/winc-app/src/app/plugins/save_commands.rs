//! 在插件命令前保存文档，并合并保存后的重复运行请求。

use std::collections::{HashMap, VecDeque};

use winc_config::plugin::CommandSave;

use super::background::BackgroundCommand;
use super::interface::Conditions;
use super::*;
use crate::app::terminal::run::RunEntry;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct SaveRunKey {
    plugin: String,
    command: String,
    path: PathBuf,
}

impl SaveRunKey {
    pub(in crate::app) fn new(command: &PluginCommand, path: &Path) -> Self {
        Self {
            plugin: command.plugin_id.clone(),
            command: command.id.clone(),
            path: path.to_path_buf(),
        }
    }
}

pub(crate) struct SavedAgain {
    pub(crate) window: Option<crate::winc::WindowKey>,
    /// 再次运行由保存哪个文档触发，由按钮、菜单或快捷键开始时为 `None`。
    saved: Option<PathBuf>,
    root: Option<PathBuf>,
    entry: RunEntry,
    command: BackgroundCommand,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct OnSaveCommand {
    pub(super) index: usize,
    pub(super) when: Conditions,
}

struct PendingCommand {
    command: PluginCommand,
    target: OwnedPluginTarget,
    pinned_document: bool,
    root: Option<PathBuf>,
    inputs: BTreeMap<String, ResolvedInput>,
    remaining: VecDeque<DocumentId>,
}

#[derive(Default)]
pub(crate) struct SaveRuns(HashMap<SaveRunKey, Option<SavedAgain>>);

impl std::fmt::Debug for SaveRuns {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SaveRuns")
            .field("running", &self.0.len())
            .finish()
    }
}

impl SaveRuns {
    pub(crate) fn finished(&mut self, key: &SaveRunKey) -> Option<SavedAgain> {
        self.0.remove(key).flatten()
    }

    /// 丢弃键为 `key` 的运行期间排队、结束后再运行的请求。
    pub(super) fn drop_queued(&mut self, key: &SaveRunKey) {
        if let Some(again) = self.0.get_mut(key) {
            *again = None;
        }
    }
}

#[derive(Default)]
pub(crate) struct SaveCommands {
    waiting: HashMap<DocumentId, Vec<PendingCommand>>,
    /// 正在同步保存文档、保存后即运行的命令。
    saving_for: Option<PendingCommand>,
    /// 等待用户回答的运行确认。
    pub(super) confirming: Option<super::confirm::PendingConfirm>,
    /// 等待查找最近目录的命令，按发出请求的顺序排列。
    pub(super) nearest: Vec<super::nearest::PendingNearest>,
    /// 已发出的最近目录查找请求数，用作下一个请求的编号。
    pub(super) nearest_requests: u64,
    /// 查找得到、交给下一次展开命令使用的最近目录。
    pub(super) nearest_values: Option<super::nearest::NearestValues>,
    /// 查找插件需要的程序的状态。
    pub(in crate::app) requires: super::requires::RequireRuns,
    /// 正在后台运行的命令。
    pub(in crate::app) running: super::running::Running,
    /// 各插件后台命令的输出记录。
    pub(in crate::app) logs: super::logs::PluginLogs,
    #[cfg(test)]
    pub(in crate::app) background: VecDeque<super::background::TestBackgroundCommand>,
}

impl App {
    pub(in crate::app) fn execute_plugin_command_saving(
        &mut self,
        command: &PluginCommand,
        target: PluginTarget<'_>,
        inputs: &BTreeMap<String, ResolvedInput>,
    ) -> bool {
        let named_dirty = |doc: &&winc_editor::Document| {
            doc.is_dirty() && doc.path.is_some() && doc.title.is_none()
        };
        let document = self.plugin_io_document(target);
        let remaining = match command.command.save {
            CommandSave::None => VecDeque::new(),
            CommandSave::File => document
                .filter(named_dirty)
                .map(|doc| doc.id)
                .into_iter()
                .collect(),
            CommandSave::All => self
                .editor
                .documents
                .iter()
                .filter(named_dirty)
                .map(|doc| doc.id)
                .collect(),
        };
        if remaining.is_empty() {
            return self.execute_plugin_command_now(command, target, inputs, false);
        }
        let pinned_document =
            matches!(target, PluginTarget::Active | PluginTarget::Tab(_)) && document.is_some();
        let target = document
            .filter(|_| pinned_document)
            .map_or(target, |doc| PluginTarget::Tab(doc.id));
        self.advance_plugin_save(PendingCommand {
            command: command.clone(),
            target: OwnedPluginTarget::from_target(target),
            pinned_document,
            root: self.editor.root().map(Path::to_path_buf),
            inputs: inputs.clone(),
            remaining,
        })
    }

    fn advance_plugin_save(&mut self, mut pending: PendingCommand) -> bool {
        let title = pending.command.command.run.name.clone();
        let title = title.as_str();
        if pending.root.as_deref() != self.editor.root() {
            let message = t!("settings-plugin-command-root-changed", title = title);
            return self.plugin_save_dropped(message);
        }
        if !self.plugin_commands().contains(&pending.command) {
            return self.plugin_save_dropped(t!("settings-plugin-command-gone", title = title));
        }
        let closed = || t!("settings-plugin-command-document-closed", title = title);
        while let Some(id) = pending.remaining.pop_front() {
            let Some(doc) = self.editor.document(id) else {
                return self.plugin_save_dropped(closed());
            };
            if !doc.is_dirty() {
                continue;
            }
            if let Some(queue) = self.plugin_runtime.command_runs.waiting.get_mut(&id) {
                queue.push(pending);
                return true;
            }
            if let Some(shown) = self.confirm_plugin_command_overwrite(id) {
                if shown {
                    self.plugin_runtime
                        .command_runs
                        .waiting
                        .insert(id, vec![pending]);
                }
                return shown;
            }
            if self.prepares_on_save(id) {
                self.plugin_runtime
                    .command_runs
                    .waiting
                    .insert(id, vec![pending]);
                self.format_then_save(id);
                return true;
            }
            self.plugin_runtime.command_runs.saving_for = Some(pending);
            let saved = self.save_document(id, None);
            let Some(next) = self.plugin_runtime.command_runs.saving_for.take() else {
                return false;
            };
            pending = next;
            if !saved {
                return false;
            }
        }
        let target = pending.target.as_target();
        if let PluginTarget::Tab(id) = target
            && self.editor.document(id).is_none()
        {
            return self.plugin_save_dropped(closed());
        }
        self.execute_plugin_command_now(
            &pending.command,
            target,
            &pending.inputs,
            pending.pinned_document,
        )
    }

    /// 提示为命令保存文档期间情况有变、命令未运行，返回 `false`。
    fn plugin_save_dropped(&mut self, message: String) -> bool {
        self.notify(NoticeKind::Warning, message);
        false
    }

    pub(in crate::app) fn plugin_command_overwrite_confirmed(&mut self, id: DocumentId) {
        if self.prepares_on_save(id) {
            self.format_then_save(id);
        } else {
            let saved = self.save_document(id, None);
            self.plugin_command_save_done(id, saved);
        }
    }

    pub(in crate::app) fn plugin_command_save_done(&mut self, id: DocumentId, saved: bool) {
        if let Some(commands) = self.plugin_runtime.command_runs.waiting.remove(&id)
            && saved
        {
            for pending in commands {
                self.advance_plugin_save(pending);
            }
        }
    }

    pub(in crate::app) fn run_plugins_after_save(&mut self, id: DocumentId) {
        let Some(all) = self.contributions().filter(|all| !all.on_save.is_empty()) else {
            return;
        };
        let Some(doc) = self.editor.document(id) else {
            return;
        };
        if doc.path.is_none() {
            return;
        }
        let matches: Vec<_> = all
            .on_save
            .iter()
            .filter(|entry| self.plugin_save_condition(id, &entry.when))
            .map(|entry| all.commands[entry.index].clone())
            .filter(|command| !self.runs_after_save(id, command))
            .collect();
        let path = doc.path.clone();
        self.starting_for_save(path, |app| {
            for command in matches {
                if app.plugin_save_requires(&command, id).is_err() {
                    continue;
                }
                app.execute_plugin_command_now(
                    &command,
                    PluginTarget::Tab(id),
                    &BTreeMap::new(),
                    true,
                );
            }
        });
    }

    /// 保存文档 `id` 后是否即将运行作用于该文档的 `command`：保存由这样的命令发起时，保存触发的
    /// 同一命令不再单独运行。
    fn runs_after_save(&self, id: DocumentId, command: &PluginCommand) -> bool {
        let runs = &self.plugin_runtime.command_runs;
        let waiting = runs.waiting.get(&id).into_iter().flatten();
        runs.saving_for.iter().chain(waiting).any(|pending| {
            pending.command.plugin_id == command.plugin_id
                && pending.command.id == command.id
                && self
                    .plugin_io_document(pending.target.as_target())
                    .is_some_and(|doc| doc.id == id)
        })
    }

    pub(in crate::app) fn schedule_plugin_save_run(
        &mut self,
        entry: RunEntry,
        command: BackgroundCommand,
    ) -> bool {
        let Some(key) = command.save_run.as_ref() else {
            return false;
        };
        let shared = &self.link.shared.plugin_save_runs;
        if let Some(again) = shared.borrow_mut().0.get_mut(key) {
            *again = Some(SavedAgain {
                window: self.link.key,
                saved: self.plugin_saving(),
                root: self.editor.root().map(Path::to_path_buf),
                entry,
                command,
            });
            return true;
        }

        let key = key.clone();
        self.plugin_runtime.command_runs.running.next_key = Some(key.clone());
        let started = self.run_plugin_in_background(entry, command);
        self.plugin_runtime.command_runs.running.next_key = None;
        if started {
            self.link
                .shared
                .plugin_save_runs
                .borrow_mut()
                .0
                .insert(key, None);
            true
        } else {
            false
        }
    }

    #[cfg(test)]
    pub(in crate::app) fn finish_plugin_save_run(&mut self, key: SaveRunKey) {
        let again = self
            .link
            .shared
            .plugin_save_runs
            .borrow_mut()
            .finished(&key);
        if let Some(again) = again {
            self.resume_plugin_save_run(again);
        }
    }

    pub(crate) fn resume_plugin_save_run(&mut self, again: SavedAgain) {
        let SavedAgain {
            saved,
            root,
            entry,
            command,
            ..
        } = again;
        if root.as_deref() == self.editor.root()
            && entry
                .plugin
                .as_ref()
                .is_some_and(|plugin| self.plugin_commands().contains(plugin))
        {
            self.starting_for_save(saved, |app| app.schedule_plugin_save_run(entry, command));
        }
    }
}
