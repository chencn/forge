//! 各台远端主机的设置（`remote.hosts`）在本进程中的副本：启动、改动配置时登记，供不持有配置的
//! 一方（连接、终端、在远端启动的工具）按主机取用。

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use winc_backend::Target;
use winc_backend::remote;
use winc_config::{Config, RemoteHost};

use crate::app::App;

/// 全局默认与各台主机的设置，由 [`install`] 登记。
struct HostRegistry {
    default_server_dir: Option<String>,
    hosts: HashMap<Target, RemoteHost>,
}

/// 各台主机的设置，由 [`install`] 登记。
static HOSTS: Mutex<Option<HostRegistry>> = Mutex::new(None);

/// 按配置 `config` 登记全局默认与各台主机的设置，此前的登记全部替换。
///
/// 环境变量另外登记到连接层（见 `winc_backend::remote::set_default_env` 与 `set_envs`），由在
/// 远端启动工具和终端的一方取用。键不是有效连接目标的主机在读入配置时已报告并略过。
pub(crate) fn install(config: &Config) {
    let hosts: HashMap<Target, RemoteHost> = (config.remote_hosts.iter())
        .filter_map(|(host, settings)| Some((Target::new(host)?, settings.clone())))
        .collect();
    let envs = hosts
        .iter()
        .map(|(target, settings)| (target.clone(), settings.env.clone().into_iter().collect()));
    remote::set_default_env(config.remote_env.clone());
    remote::set_envs(envs);
    *HOSTS.lock().unwrap_or_else(PoisonError::into_inner) = Some(HostRegistry {
        default_server_dir: config.remote_server_dir.clone(),
        hosts,
    });
}

/// 返回为主机 `target` 设置的终端默认 shell，没有设置时返回 `None`。
pub(crate) fn shell(target: &Target) -> Option<String> {
    let guard = HOSTS.lock().unwrap_or_else(PoisonError::into_inner);
    guard.as_ref()?.hosts.get(target)?.shell.clone()
}

/// 返回主机 `target` 生效的服务程序安装目录：单台主机优先，未设置时回退到全局 `remote.serverDir`。
pub(crate) fn server_dir(target: &Target) -> Option<String> {
    let guard = HOSTS.lock().unwrap_or_else(PoisonError::into_inner);
    let reg = guard.as_ref()?;
    reg.hosts
        .get(target)
        .and_then(|host| host.server_dir.as_deref())
        .filter(|dir| !dir.is_empty())
        .or_else(|| {
            reg.default_server_dir
                .as_deref()
                .filter(|dir| !dir.is_empty())
        })
        .map(str::to_owned)
}

impl App {
    /// 返回打开的目录（没有时为当前文件所在的目录）所在的远端主机，在本机时返回 `None`。按主机
    /// 选用的命令（见 [`Config::lsp_command`]）以它为准。
    pub(in crate::app) fn workspace_host(&self) -> Option<Target> {
        let active = || self.editor.active()?.path.as_deref()?.parent();
        let dir = self.editor.root().or_else(active).or_else(|| {
            self.settings
                .lsp_context
                .as_ref()
                .map(|(_, dir)| dir.as_path())
        })?;
        winc_backend::locate(dir).map(|at| at.target)
    }

    /// 返回 `language` 在打开的目录所在主机上的服务器命令：主机的设置优先于全局的设置。
    pub(in crate::app) fn lsp_commands_for(
        &self,
        language: &str,
    ) -> Option<&Vec<winc_config::LspCommand>> {
        let host = self.workspace_host();
        self.config
            .lsp_command(language, host.as_ref().map(Target::as_str))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 单主机设置优先于全局 `remote.serverDir` 与 `remote.env`；未单独配置的新主机直接继承全局默认。
    #[test]
    fn remote_defaults_apply_to_unlisted_hosts_and_allow_per_host_override() {
        let mut config = Config {
            remote_server_dir: Some("~/.local/share/winc-server".into()),
            ..Config::default()
        };
        config
            .remote_env
            .insert("HTTP_PROXY".into(), "http://global:7890".into());
        config
            .remote_env
            .insert("LANG".into(), "en_US.UTF-8".into());

        let mut custom = RemoteHost {
            server_dir: Some("/opt/winc-server".into()),
            ..RemoteHost::default()
        };
        custom
            .env
            .insert("HTTP_PROXY".into(), "http://prod:8080".into());
        custom.env.insert("ROLE".into(), "prod".into());
        config.remote_hosts.insert("prod".into(), custom);

        install(&config);

        let fresh = Target::new("new-box").unwrap();
        let prod = Target::new("prod").unwrap();

        assert_eq!(
            server_dir(&fresh).as_deref(),
            Some("~/.local/share/winc-server")
        );
        assert_eq!(server_dir(&prod).as_deref(), Some("/opt/winc-server"));

        assert_eq!(
            remote::env(&fresh),
            vec![
                ("HTTP_PROXY".into(), "http://global:7890".into()),
                ("LANG".into(), "en_US.UTF-8".into()),
            ]
        );
        assert_eq!(
            remote::env(&prod),
            vec![
                ("HTTP_PROXY".into(), "http://prod:8080".into()),
                ("LANG".into(), "en_US.UTF-8".into()),
                ("ROLE".into(), "prod".into()),
            ]
        );

        install(&Config::default());
    }
}
