//! 远端目录的端口转发：命令「转发端口…」及其对话框，状态栏远程按钮的菜单中列出的转发，以及
//! 按主机记住的转发（`remote.hosts` 中这台主机的 `forwardPorts`），连上主机后重新建立。
//!
//! 转发由后台的连接层建立和记录（见 `winc_backend::remote::port_forwards`），各窗口看到的是
//! 同一份。终端里打开网址时建立的转发同样列出，但不记住。

use winc_backend::Target;
use winc_backend::remote::{self, Origin, PortForward};
use winc_config::{ForwardPort, RemoteHost};
use winc_i18n::t;

use super::ports::PortJob;
use crate::app::git::form::{FormDialog, FormKind, FormPlan};
use crate::app::git::question::{QuestionInput, QuestionValue, QuestionView};
use crate::app::input::context_menu::{MenuButton, MenuCommand, MenuEntry, MenuTarget};
use crate::app::status::breadcrumb::MENU_TITLE_INSET;
use crate::app::{App, NoticeKind, StatusItem, TextField};
use crate::layout::DialogPart;

/// 转发对话框「正在转发」时 `FormDialog::running` 的取值：它不是 Git 操作的编号，只表示按钮
/// 暂不可用。
const FORWARDING: u64 = u64::MAX;

/// 远端一侧的地址，菜单和提示中显示：`localhost:5173`、`db.internal:5432`、`[::1]:80`。
fn remote_text(host: &str, port: u16) -> String {
    match host.contains(':') {
        true => format!("[{host}]:{port}"),
        false => format!("{host}:{port}"),
    }
}

/// 本机一侧的地址：`localhost:5174`。
fn local_text(local: u16) -> String {
    format!("localhost:{local}")
}

/// 读出对话框中填写的本机端口：1 到 65535 之间的数，空着时为 `Ok(None)`，其他写法为 `Err`。
fn local_port(text: &str) -> Result<Option<u16>, ()> {
    match text.trim() {
        "" => Ok(None),
        text => text
            .parse()
            .ok()
            .filter(|&port| port > 0)
            .map(Some)
            .ok_or(()),
    }
}

impl QuestionView {
    /// 返回转发端口的对话框内容：主机 `host`，远端的端口（或主机和端口）和本机的端口。
    pub(crate) fn forward_port(host: &str) -> QuestionView {
        let input = |label, placeholder| QuestionInput { label, placeholder };
        QuestionView {
            title: t!("workspace-port-dialog-title").to_owned(),
            message: None,
            message_lines: 0,
            values: vec![QuestionValue {
                label: t!("workspace-port-dialog-host"),
                text: host.to_owned(),
                mono: false,
            }],
            inputs: vec![
                input(
                    t!("workspace-port-dialog-remote"),
                    t!("workspace-port-dialog-remote-placeholder"),
                ),
                input(
                    t!("workspace-port-dialog-local"),
                    t!("workspace-port-dialog-local-placeholder"),
                ),
            ],
            confirm: t!("workspace-port-dialog-forward"),
            remember: "",
        }
    }
}

impl App {
    /// 打开的目录所在的远端主机，连接可用时返回它。端口转发的命令和菜单只在这时出现。
    pub(in crate::app) fn port_host(&self) -> Option<Target> {
        let target = winc_backend::locate(self.editor.root()?)?.target;
        remote::is_connected(&target).then_some(target)
    }

    /// 命令「转发端口…」：打开对话框，填写打开的目录所在主机上要转发的端口。
    pub(in crate::app) fn open_forward_port_dialog(&mut self) {
        let Some(target) = self.port_host() else {
            return;
        };
        if self.overlays.form_dialog.is_some() {
            return;
        }
        let kind = FormKind::ForwardPort(target);
        self.show_form_dialog(kind, TextField::default(), DialogPart::Branch);
        if let Some(dialog) = &mut self.overlays.form_dialog {
            dialog.second = TextField::with_filter(|c| c.is_ascii_digit());
        }
    }

    /// 转发对话框按当前填写的内容能不能转发。
    pub(in crate::app) fn forward_port_plan(&self, dialog: &FormDialog) -> FormPlan {
        let remote = dialog.name.text().trim();
        let parsed = ForwardPort::parse(remote);
        let local = local_port(dialog.second.text());
        let (problem, problem_in) = if !remote.is_empty() && parsed.is_none() {
            (Some(t!("workspace-port-dialog-invalid-remote")), None)
        } else if local.is_err() {
            let problem = t!("workspace-port-dialog-invalid-local");
            (Some(problem), Some(DialogPart::Second))
        } else {
            (None, None)
        };
        FormPlan {
            enabled: parsed.is_some() && local.is_ok(),
            problem: problem.map(str::to_owned),
            problem_in,
            confirm: t!("workspace-port-dialog-forward"),
            base: String::new(),
            base_enabled: false,
            dir: None,
        }
    }

    /// 提交转发对话框：在后台转发，对话框留着，转发成功后关闭，失败时把原因写在对话框里。
    pub(in crate::app) fn submit_forward_port(&mut self) {
        let Some(dialog) = &mut self.overlays.form_dialog else {
            return;
        };
        let FormKind::ForwardPort(target) = &dialog.kind else {
            return;
        };
        let (Some(port), Ok(local)) = (
            ForwardPort::parse(dialog.name.text()),
            local_port(dialog.second.text()),
        ) else {
            return;
        };
        let target = target.clone();
        dialog.running = Some(FORWARDING);
        dialog.error = None;
        self.start_forward(target, PortJob::Manual(ForwardPort { local, ..port }));
        self.request_redraw();
    }

    /// 用户要求的转发（`manual` 为真）或恢复的转发完成。
    ///
    /// 用户要求的转发成功时记入这台主机的设置并说明本机的地址，转发对话框还在等待时关闭它。
    /// 失败时原因写在等待中的对话框里，对话框已关闭或是恢复的转发时提示。
    pub(in crate::app) fn manual_forwarded(
        &mut self,
        target: Target,
        port: ForwardPort,
        manual: bool,
        local: std::io::Result<u16>,
    ) {
        let remote = remote_text(&port.host, port.port);
        // 同一个转发此前没能恢复的记录：这次的结果取代它。
        self.remote
            .unrestored
            .retain(|(t, p)| *t != target || p.host != port.host || p.port != port.port);
        let waiting = (self.overlays.form_dialog.as_ref()).is_some_and(|dialog| {
            matches!(dialog.kind, FormKind::ForwardPort(_)) && dialog.running == Some(FORWARDING)
        });
        let waiting = waiting && manual;
        match local {
            Ok(local) if manual => {
                let kept = port.clone();
                self.update_forward_ports(&target, |ports| {
                    match (ports.iter_mut()).find(|p| p.host == kept.host && p.port == kept.port) {
                        Some(found) => *found = kept,
                        None => ports.push(kept),
                    }
                });
                if waiting {
                    self.close_form_dialog();
                }
                let local = local_text(local);
                let host = target.as_str();
                self.flash(t!(
                    "workspace-port-forwarded",
                    remote = remote.as_str(),
                    host = host,
                    local = local
                ));
            }
            Ok(_) => {}
            Err(error) => {
                if !manual {
                    self.remote.unrestored.push((target.clone(), port.clone()));
                }
                let error = match (error.kind(), port.local) {
                    (std::io::ErrorKind::AddrInUse, Some(local)) => {
                        t!("workspace-port-local-busy", local = local.to_string())
                    }
                    _ => error.to_string(),
                };
                if waiting && let Some(dialog) = &mut self.overlays.form_dialog {
                    dialog.running = None;
                    dialog.error = Some(error);
                    dialog.focus = DialogPart::Branch;
                } else {
                    let message = t!(
                        "terminal-port-forward-failed",
                        host = target.as_str(),
                        remote = remote,
                        error = error
                    );
                    self.notify(NoticeKind::Error, message);
                }
            }
        }
        self.request_redraw();
    }

    /// 连上 `target` 后在后台重新建立为它记住的转发。已经建立的转发沿用，没有记住的转发时
    /// 什么也不做。
    pub(in crate::app) fn restore_port_forwards(&mut self, target: &Target) {
        let ports = (self.config.host(target.as_str()))
            .map(|host| host.forward_ports.clone())
            .unwrap_or_default();
        self.remote.unrestored.retain(|(t, _)| t != target);
        for port in ports {
            self.start_forward(target.clone(), PortJob::Restore(port));
        }
    }

    /// 用 `edit` 改写为 `target` 记住的转发并写回配置。这台主机的各项设置都为空时去掉它。
    fn update_forward_ports(&mut self, target: &Target, edit: impl FnOnce(&mut Vec<ForwardPort>)) {
        let mut hosts = self.config.remote_hosts.clone();
        // 配置中的键可能带着首尾空白，按读入时的规则找到同一台主机。
        let key = (hosts.keys())
            .find(|key| key.trim() == target.as_str())
            .map_or_else(|| target.as_str().to_owned(), String::clone);
        let entry = hosts.entry(key.clone()).or_default();
        edit(&mut entry.forward_ports);
        if *entry == RemoteHost::default() {
            hosts.remove(&key);
        }
        if hosts != self.config.remote_hosts {
            self.config.remote_hosts = hosts;
            self.save_config();
            self.refresh_host_rows();
        }
    }

    /// 点击状态栏的远程按钮：打开着远端目录且连接可用时弹出转发的菜单，否则打开主机面板。
    pub(in crate::app) fn open_remote_status(&mut self) {
        let Some(target) = self.port_host() else {
            return self.open_remote_picker();
        };
        let item = StatusItem::Remote;
        let Some(&(rect, _)) = self.hits.status.iter().find(|&&(_, i)| i == item) else {
            return;
        };
        let forwards = remote::port_forwards(&target);
        let pending = (self.remote.unrestored.iter())
            .filter(|(t, _)| *t == target)
            .map(|(_, port)| port.clone())
            .collect();
        let at = (rect.x - MENU_TITLE_INSET, rect.y);
        self.open_button_menu(
            MenuButton::Status(item),
            MenuTarget::Ports(target, forwards, pending),
            at,
        );
        // 窗口内的菜单附在状态栏上方，不遮挡状态栏。
        let bar = self.layout.status;
        self.align_popup(rect.x, Some((bar.y, bar.bottom())));
    }

    /// 转发菜单的菜单项：每个转发一个子菜单，之后是没能恢复的转发（可以重试或不再记住），其后是
    /// 「转发端口…」、连接别的主机和断开连接。
    pub(in crate::app) fn ports_menu(
        forwards: &[PortForward],
        pending: &[ForwardPort],
    ) -> Vec<MenuEntry> {
        use MenuEntry::{Item, Separator, Submenu};
        let mut menu: Vec<MenuEntry> = (forwards.iter().enumerate())
            .map(|(i, forward)| {
                let remote = remote_text(&forward.host, forward.port);
                let local = local_text(forward.local);
                let title = match forward.origin {
                    Origin::Manual => t!(
                        "workspace-port-entry-manual",
                        remote = remote,
                        local = local
                    ),
                    Origin::Link => t!("workspace-port-entry-link", remote = remote, local = local),
                };
                let items = vec![
                    Item(MenuCommand::PortOpen(i), true),
                    Item(MenuCommand::PortCopy(i), true),
                    Separator,
                    Item(MenuCommand::PortStop(i), true),
                ];
                Submenu(title, items)
            })
            .collect();
        menu.extend(pending.iter().enumerate().map(|(i, port)| {
            let title = t!(
                "workspace-port-entry-failed",
                remote = remote_text(&port.host, port.port)
            );
            let items = vec![
                Item(MenuCommand::PortRetry(i), true),
                Item(MenuCommand::PortForget(i), true),
            ];
            Submenu(title, items)
        }));
        if !menu.is_empty() {
            menu.push(Separator);
        }
        menu.extend([
            Item(MenuCommand::ForwardPort, true),
            Separator,
            Item(MenuCommand::RemoteConnect, true),
            Item(MenuCommand::RemoteDisconnect, true),
        ]);
        menu
    }

    /// 执行转发菜单中选中的 `command`：`target` 是弹出菜单时的主机，`forwards` 和 `pending` 是
    /// 弹出时的各个转发和没能恢复的转发。
    pub(in crate::app) fn run_ports_command(
        &mut self,
        command: MenuCommand,
        target: &Target,
        (forwards, pending): (&[PortForward], &[ForwardPort]),
    ) {
        let found = |i: usize| forwards.get(i);
        match command {
            MenuCommand::ForwardPort => self.open_forward_port_dialog(),
            MenuCommand::RemoteConnect => self.open_remote_picker(),
            MenuCommand::RemoteDisconnect => self.remote_disconnect(),
            MenuCommand::PortOpen(i) => {
                let Some(forward) = found(i) else {
                    return;
                };
                let url = format!("http://{}", local_text(forward.local));
                if let Err(error) = crate::system::open_url(&url) {
                    let error = error.to_string();
                    let message = t!("terminal-link-open-failed", error = error);
                    self.notify(NoticeKind::Error, message);
                }
            }
            MenuCommand::PortCopy(i) => {
                if let Some(forward) = found(i) {
                    self.set_clipboard(local_text(forward.local), false);
                }
            }
            MenuCommand::PortStop(i) => {
                let Some(forward) = found(i) else {
                    return;
                };
                let (host, port) = (forward.host.as_str(), forward.port);
                remote::stop_port_forward(target, host, port);
                if forward.origin == Origin::Manual {
                    self.update_forward_ports(target, |ports| {
                        ports.retain(|p| p.host != host || p.port != port);
                    });
                }
                let remote = remote_text(host, port);
                self.flash(t!("workspace-port-stopped", remote = remote));
            }
            MenuCommand::PortRetry(i) => {
                if let Some(port) = pending.get(i) {
                    self.start_forward(target.clone(), PortJob::Restore(port.clone()));
                }
            }
            MenuCommand::PortForget(i) => {
                let Some(port) = pending.get(i) else {
                    return;
                };
                let (host, number) = (port.host.as_str(), port.port);
                self.update_forward_ports(target, |ports| {
                    ports.retain(|p| p.host != host || p.port != number);
                });
                (self.remote.unrestored)
                    .retain(|(t, p)| t != target || p.host != host || p.port != number);
                let remote = remote_text(host, number);
                self.flash(t!(
                    "workspace-port-forgotten",
                    remote = remote,
                    host = target.as_str()
                ));
            }
            _ => {}
        }
    }
}
