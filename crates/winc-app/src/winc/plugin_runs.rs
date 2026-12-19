//! 将后台插件命令的结果和后续执行请求送到各自的窗口。

use super::*;
use crate::app::plugins::background::PluginCommandFinished;

impl Winc {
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
