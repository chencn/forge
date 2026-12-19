//! 远程页中打开的目录所在主机的设置：默认 shell、服务程序的目录和环境变量，写入
//! `remote.hosts` 中这台主机的一项。

use winc_backend::Target;
use winc_config::RemoteHost;

use super::*;
use crate::app::input::context_menu::ContextMenu;
use crate::app::terminal::shells::ShellChoice;
use crate::layout::kept;

impl App {
    /// 按打开的目录和配置重新列出主机的设置：打开设置、配置文件改动和提交主机的设置之后调用。
    pub(in crate::app) fn refresh_host_rows(&mut self) {
        let host = self.workspace_host();
        let settings = host
            .as_ref()
            .and_then(|host| self.config.host(host.as_str()));
        let env = settings.map(|settings| settings.env.keys().map(|name| kept(name)).collect());
        let remote_env = self
            .config
            .remote_env
            .keys()
            .map(|name| kept(name))
            .collect();
        let listed = &mut self.settings.listed;
        listed.remote_host = host.as_ref().map(|host| kept(host.as_str()));
        listed.remote_env = remote_env;
        listed.host_env = env.unwrap_or_default();
    }

    /// 返回远程页列出的主机的设置，没有列出主机或没有为它写设置时返回 `None`。
    fn listed_host(&self) -> Option<&RemoteHost> {
        self.config.host(self.settings.listed.remote_host?)
    }

    /// 返回主机的一项文本设置 `setting` 当前的值：开始编辑时放进输入框，平时显示在输入框中。
    /// 「添加变量…」和没有写的项为 `None`。
    pub(crate) fn host_value(&self, setting: Setting) -> Option<String> {
        match setting {
            Setting::RemoteServerDir => return self.config.remote_server_dir.clone(),
            Setting::RemoteEnv(name) => return self.config.remote_env.get(name).cloned(),
            _ => {}
        }
        let host = self.listed_host()?;
        match setting {
            Setting::HostShell => host.shell.clone(),
            Setting::HostServerDir => host.server_dir.clone(),
            Setting::HostEnv(name) => host.env.get(name).cloned(),
            _ => None,
        }
    }

    /// 返回远程页列出的主机上检测到的 shell，登录 shell 排在最前。尚未检测完时为空。
    pub(crate) fn host_shells(&self) -> Vec<ShellChoice> {
        let target = self.settings.listed.remote_host.and_then(Target::new);
        target.map_or_else(Vec::new, |target| crate::app::remote::shells(&target))
    }

    /// 打开的菜单是否为远程页中主机的「默认 shell」菜单。
    fn host_shell_menu(&self) -> bool {
        matches!(
            &self.overlays.context_menu,
            Some(ContextMenu {
                target: MenuTarget::HostShell,
                ..
            })
        )
    }

    /// 返回打开的「默认 shell」菜单列出的 shell：主机的菜单列出那台主机上的，终端页的菜单列出
    /// 本机的。
    pub(in crate::app) fn menu_shells(&self) -> Vec<ShellChoice> {
        if self.host_shell_menu() {
            self.host_shells()
        } else {
            self.terminal.shells.clone()
        }
    }

    /// 返回打开的「默认 shell」菜单当前设置的命令，没有设置时返回 `None`。
    pub(in crate::app) fn menu_shell_command(&self) -> Option<String> {
        if self.host_shell_menu() {
            self.host_value(Setting::HostShell)
        } else {
            self.configured_shell().map(|shell| shell.command)
        }
    }

    /// 返回「默认 shell」一行显示的文字：检测到的同一命令的 shell 的名字，其他命令为程序的
    /// 文件名，没有设置时为「登录 shell」。
    pub(crate) fn host_shell_text(&self) -> String {
        let Some(command) = self.host_value(Setting::HostShell) else {
            return t!("settings-host-shell-default").to_owned();
        };
        let shells = self.host_shells();
        if let Some(shell) = shells.iter().find(|shell| shell.command == command) {
            return shell.name.clone();
        }
        let program = command.split_whitespace().next().unwrap_or_default();
        program
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(program)
            .to_owned()
    }

    /// 把主机的默认 shell 设为 `command`，`None` 表示使用登录 shell。
    pub(in crate::app) fn set_host_shell(&mut self, command: Option<String>) {
        self.settings.selected = Setting::HostShell;
        self.update_host(|host| host.shell = command);
        self.request_redraw();
    }

    /// 提交主机的一项文本设置 `setting`，清空即去掉这一项。「添加变量…」在第一个 `=` 处分开
    /// 名称和值，名称已有时代替原来的值。
    ///
    /// 变量名不可用（见 [`RemoteHost::env_name_valid`]）时留在输入框中并说明原因，配置不变。
    pub(super) fn settings_commit_host(&mut self, setting: Setting, value: Option<String>) {
        let global = matches!(
            setting,
            Setting::RemoteServerDir | Setting::RemoteEnv(_) | Setting::AddRemoteEnv
        );
        let env = match (setting, value.clone()) {
            (Setting::RemoteEnv(name) | Setting::HostEnv(name), value) => {
                Some((name.to_owned(), value))
            }
            (Setting::AddRemoteEnv | Setting::AddHostEnv, None) => {
                return self.settings_cancel_field();
            }
            (Setting::AddRemoteEnv | Setting::AddHostEnv, Some(line)) => {
                match line.split_once('=') {
                    Some((name, value)) => Some((name.trim().to_owned(), Some(value.to_owned()))),
                    None => Some((String::new(), Some(line))),
                }
            }
            _ => None,
        };
        if let Some((name, _)) = &env
            && !RemoteHost::env_name_valid(name)
        {
            let message = t!("settings-host-env-invalid").to_owned();
            self.settings.error = Some((setting, message));
            self.request_redraw();
            return;
        }
        self.settings_cancel_field();

        let Some((name, value)) = env else {
            if global {
                if self.config.remote_server_dir != value {
                    self.config.remote_server_dir = value;
                    self.save_config();
                }
            } else {
                self.update_host(|host| match setting {
                    Setting::HostShell => host.shell = value,
                    _ => host.server_dir = value,
                });
            }
            return self.request_redraw();
        };
        let index = if global {
            self.settings.listed.remote_env.iter()
        } else {
            self.settings.listed.host_env.iter()
        }
        .position(|&n| n == name);
        let removed = value.is_none();
        let apply = |env: &mut std::collections::BTreeMap<String, String>| match value {
            Some(value) => {
                env.insert(name.clone(), value);
            }
            None => {
                env.remove(&name);
            }
        };
        if global {
            let mut env_map = self.config.remote_env.clone();
            apply(&mut env_map);
            if env_map != self.config.remote_env {
                self.config.remote_env = env_map;
                self.save_config();
            }
            self.refresh_host_rows();
        } else {
            self.update_host(|host| apply(&mut host.env));
        }
        // 移除后选中原位置上的下一行，没有了就选中「添加变量…」。
        let (listed, make, add): (&[&'static str], fn(&'static str) -> Setting, Setting) = if global
        {
            (
                &self.settings.listed.remote_env,
                Setting::RemoteEnv,
                Setting::AddRemoteEnv,
            )
        } else {
            (
                &self.settings.listed.host_env,
                Setting::HostEnv,
                Setting::AddHostEnv,
            )
        };
        self.settings.selected = if removed {
            (index.and_then(|index| listed.get(index).or(listed.last())))
                .map_or(add, |&next| make(next))
        } else {
            make(kept(&name))
        };
        self.settings_scroll_into_view();
        self.request_redraw();
    }

    /// 用 `edit` 改写设置页列出的主机（打开的目录所在的主机）的设置并写回配置，各项都为空时
    /// 去掉这台主机。返回配置是否改变，没有列出主机时不改变。
    ///
    /// 写回配置时登记到连接层（见 [`App::save_config`]），此后在这台主机上启动的进程随之生效。
    pub(in crate::app) fn update_host(&mut self, edit: impl FnOnce(&mut RemoteHost)) -> bool {
        let Some(host) = self.settings.listed.remote_host else {
            return false;
        };
        self.update_host_at(host, edit)
    }

    /// 修改明确指定的主机；调用方决定要编辑的上下文。
    pub(in crate::app) fn update_host_at(
        &mut self,
        host: &str,
        edit: impl FnOnce(&mut RemoteHost),
    ) -> bool {
        let mut hosts = self.config.remote_hosts.clone();
        let entry = hosts.entry(host.to_owned()).or_default();
        edit(entry);
        if *entry == RemoteHost::default() {
            hosts.remove(host);
        }
        let changed = hosts != self.config.remote_hosts;
        if changed {
            self.config.remote_hosts = hosts;
            self.save_config();
        }
        self.refresh_host_rows();
        changed
    }

    /// 设置页列出的主机是否为语言 `id` 写了命令：`lsp` 为 `true` 时看 `lspCommands`，否则看
    /// `formatCommands`。没有列出主机时为否。
    pub(in crate::app) fn host_overrides(&self, lsp: bool, id: &str) -> bool {
        self.listed_host().is_some_and(|host| match lsp {
            true => host.lsp_commands.contains_key(id),
            false => host.format_commands.contains_key(id),
        })
    }
}
