//! 运行声明了 `confirm` 的插件命令前请用户确认。
//!
//! 确认位于运行时输入之后、运行前保存之前。同一窗口同时只有一个确认在等待回答。

use super::*;
use crate::app::AlertButton;

/// 等待回答的运行确认，确认后按原来的目标和输入继续保存并运行。
pub(super) struct PendingConfirm {
    command: PluginCommand,
    target: OwnedPluginTarget,
    root: Option<PathBuf>,
    inputs: BTreeMap<String, ResolvedInput>,
}

impl App {
    /// 是否有插件命令的运行确认正在等待回答。
    pub(in crate::app) fn plugin_confirm_pending(&self) -> bool {
        self.plugin_runtime.command_runs.confirming.is_some()
    }

    /// 命令声明了 `confirm` 时先弹出确认，确认后再保存并运行，否则直接保存并运行。
    ///
    /// 已有确认在等待回答时忽略本次请求并返回 `true`。提示框没有弹出时返回 `false`。
    pub(in crate::app) fn confirm_plugin_command(
        &mut self,
        command: &PluginCommand,
        target: PluginTarget<'_>,
        inputs: &BTreeMap<String, ResolvedInput>,
    ) -> bool {
        let Some(message) = command.command.confirm.as_deref() else {
            return self.execute_plugin_command_saving(command, target, inputs);
        };
        if self.plugin_confirm_pending() {
            return true;
        }
        let buttons = vec![
            AlertButton::new(t!("settings-plugin-command-confirm-run")),
            AlertButton::cancel(t!("common-cancel")),
        ];
        // 先记下等待的命令，提示框在弹出期间回答时也能找到它。
        self.plugin_runtime.command_runs.confirming = Some(PendingConfirm {
            command: command.clone(),
            target: OwnedPluginTarget::from_target(target),
            root: self.editor.root().map(Path::to_path_buf),
            inputs: inputs.clone(),
        });
        let detail = command.command.run.name.as_str();
        let shown = self.show_alert(message, detail, buttons, None, |index, _| {
            Some(UserEvent::PluginCommandConfirmed(index == 0))
        });
        if !shown {
            self.plugin_runtime.command_runs.confirming = None;
        }
        shown
    }

    /// 处理运行确认的回答。确认且项目与命令均未变化时保存并运行，取消时不做任何事。
    pub(in crate::app) fn answer_plugin_command_confirm(&mut self, run: bool) {
        let Some(pending) = self.plugin_runtime.command_runs.confirming.take() else {
            return;
        };
        if !run
            || pending.root.as_deref() != self.editor.root()
            || !self.plugin_commands().contains(&pending.command)
        {
            return;
        }
        let target = pending.target.as_target();
        self.execute_plugin_command_saving(&pending.command, target, &pending.inputs);
        self.request_redraw();
    }
}
