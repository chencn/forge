//! 服务器停止时的提示及日志和重启操作。

use super::*;
use crate::app::{NoticeAction, NoticeKind};
use winc_config::plugin::server_name;
use winc_lsp::Failure;

/// 生成停止说明，附退出码和最多三行标准错误。
pub(super) fn detail(
    (key, servers): (&ServerKey, &winc_config::plugin::Servers),
    failure: Option<Failure>,
    error: Option<&str>,
    code: Option<i32>,
    stderr: &str,
    ready: bool,
) -> String {
    let Some(failure) = failure else {
        return error.unwrap_or_else(|| t!("lsp-exited")).to_owned();
    };
    let mut message = match failure {
        Failure::Timeout => {
            let name = server_name(&key.program);
            let args = servers
                .named(&name)
                .find_map(|server| server.version.as_ref());
            match args {
                Some(args) => t!(
                    "lsp-timeout-command",
                    command = format!("{} {}", key.name(), args.join(" "))
                ),
                None => t!("lsp-timeout").to_owned(),
            }
        }
        Failure::Launch => {
            let hint = t!("lsp-launch-error");
            match error {
                Some(reason) => format!("{reason} · {hint}"),
                None => hint.to_owned(),
            }
        }
        Failure::Capabilities => t!("lsp-invalid-capabilities").to_owned(),
        Failure::Protocol => t!("lsp-protocol-error").to_owned(),
        Failure::Rejected => t!("lsp-rejected").to_owned(),
        Failure::Transport => t!("lsp-transport-error").to_owned(),
        Failure::Exited if ready => t!("lsp-exited").to_owned(),
        Failure::Exited => t!("lsp-exited-early").to_owned(),
    };
    if let Some(code) = code {
        message.push_str(" · ");
        message.push_str(&t!("lsp-exit-code", code = code.to_string()));
    }
    let lines: Vec<_> = stderr
        .lines()
        .rev()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .take(3)
        .collect();
    for line in lines.into_iter().rev() {
        message.push('\n');
        let mut chars = line.chars().map(|c| if c.is_control() { ' ' } else { c });
        message.extend(chars.by_ref().take(120));
        if chars.next().is_some() {
            message.push('…')
        }
    }
    message
}

/// 按就绪前启动失败或就绪后意外退出生成标题。
pub(super) fn title(key: &ServerKey, crashed: bool) -> String {
    if crashed {
        t!("lsp-crashed", server = key.name())
    } else {
        t!("lsp-start-failed", server = key.name())
    }
}

impl App {
    /// 同一次失败只显示改选提示或失败详情中的一条。
    pub(super) fn lsp_failure(&mut self, wake: u64, replacement: Option<&ServerKey>) {
        let hub = self.lsp_hub();
        let hub = hub.borrow();
        let Some((key, server)) = hub.servers().find(|(_, s)| s.wake == wake) else {
            return;
        };
        let Some(detail) = server.error.as_ref() else {
            return;
        };
        if let Some(to) = replacement
            && to.program != key.program
            && !hub.failed_programs().contains(&to.program)
            && let Some(reason) = &server.failed_start
        {
            self.notify(
                NoticeKind::Warning,
                t!(
                    "lsp-fell-back",
                    from = key.name(),
                    reason = reason.as_str(),
                    to = to.name()
                ),
            );
            return;
        }
        let crashed = server.failed_start.is_none();
        let kind = if crashed {
            NoticeKind::Warning
        } else {
            NoticeKind::Error
        };
        self.notify_detailed(
            kind,
            title(key, crashed),
            detail.clone(),
            NoticeAction::LspFailure {
                key: key.clone(),
                wake,
            },
        );
    }

    /// 提示的日志和重启只用于发出该提示的失败实例。
    pub(in crate::app) fn lsp_failure_action(&mut self, key: &ServerKey, wake: u64, restart: bool) {
        let current = self.lsp_hub().borrow().get(key).is_some_and(|server| {
            server.wake == wake && server.error.is_some() && !server.live_or_restarting()
        });
        if !current {
            return;
        }
        if !restart {
            self.show_lsp_log(key);
        } else if self.lsp_hub().borrow().uses(key, self.lsp_owner())
            && self.lsp.probes.values().any(|probe| {
                self.current_lsp_probe(probe) && probe.keys().any(|selected| selected == key)
            })
        {
            self.stop_lsp(key, true);
        }
    }
}
