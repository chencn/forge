//! 按语言服务器的候选顺序和目标主机上的可用工具选择安装命令。

use std::sync::Arc;

use super::{Path, Platform, fits_platform};
use crate::format::{Formatter, ToolPlace, command};
use crate::tools::shell::project_provides;
use winc_config::plugin::{Loads, Server, Servers};
use winc_i18n::t;

/// 缺少服务器时的安装方式及目标主机上的前置条件。
#[derive(Debug, Clone, PartialEq)]
pub struct LspInstall {
    /// 要安装的服务器。
    pub server: Arc<Server>,
    /// 运行命令所需的程序。
    pub via: String,
    /// 供用户查看并在终端执行的命令。
    pub command: String,
    /// 是否能直接执行安装。
    pub status: LspInstallStatus,
}

/// 安装命令的可用性；缺少前置条件时只给出操作说明。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LspInstallStatus {
    /// 目标主机上已找到安装工具，且已满足所需条件。
    Available,
    /// 找不到包管理器。
    MissingTool,
    /// 项目中没有服务器要加载的文件。
    NeedsFile,
}

impl LspInstall {
    /// 目标主机已满足直接安装的条件。
    #[must_use]
    pub fn available(&self) -> bool {
        self.status == LspInstallStatus::Available
    }

    /// 未满足自动安装的前置条件时，说明如何继续。
    #[must_use]
    pub fn instructions(&self) -> String {
        match loads(&self.server).filter(|_| self.status == LspInstallStatus::NeedsFile) {
            Some(loads) => (loads.install_message).replace("${command}", &self.command),
            None => t!(
                "lsp-install-requires",
                tool = self.via.as_str(),
                command = self.command.as_str()
            ),
        }
    }
}

/// 返回服务器从其他包中加载的文件。
fn loads(server: &Server) -> Option<&Loads> {
    server.package.as_ref()?.loads.as_ref()
}

fn candidates(
    servers: &Servers,
    language: &str,
    configured: Option<&str>,
    platform: Platform,
) -> Vec<LspInstall> {
    let explicit = configured.and_then(|line| {
        servers.with_command(language, line).or_else(|| {
            let args = command::split(line, None).ok()?;
            let program = args.first()?.as_str();
            if program.contains(['/', '\\']) {
                return None;
            }
            let name = program.strip_suffix(".exe").unwrap_or(program);
            servers
                .for_language(language)
                .find(|server| server.name == name)
        })
    });
    let automatic = (servers.automatic(language)).filter(|_| configured.is_none());
    (explicit.into_iter().chain(automatic))
        .flat_map(|server| server.install.iter().map(move |way| (server, way)))
        .filter(|(_, way)| fits_platform(&way.via, platform))
        .map(|(server, way)| LspInstall {
            server: Arc::clone(server),
            via: way.via.clone(),
            command: way.command.clone(),
            status: LspInstallStatus::MissingTool,
        })
        .collect()
}

impl Formatter {
    /// 在后台批量查找目标主机的包管理器。
    /// 无法查询时不提供安装操作。
    pub fn lsp_install(
        &self,
        servers: &Servers,
        dir: &Path,
        language: &str,
        configured: Option<&str>,
        platform: Platform,
    ) -> Option<LspInstall> {
        let mut choices = candidates(servers, language, configured, platform);
        for choice in &mut choices {
            if loads(&choice.server).is_some_and(|loads| !project_provides(dir, loads)) {
                choice.status = LspInstallStatus::NeedsFile;
            }
        }
        let fallback = choices.first()?.clone();
        let mut names = Vec::new();
        for choice in choices
            .iter()
            .filter(|c| c.status == LspInstallStatus::MissingTool)
        {
            if !names.contains(&choice.via) {
                names.push(choice.via.clone());
            }
        }
        if names.is_empty() {
            return Some(fallback);
        }
        let paths = self.search(&ToolPlace::of(dir), &names)?;
        let mut choices = choices.into_iter();
        let found = choices.find(|choice| {
            choice.status == LspInstallStatus::MissingTool
                && names
                    .iter()
                    .zip(&paths)
                    .any(|(name, path)| *name == choice.via && path.is_some())
        });
        Some(match found {
            Some(choice) => LspInstall {
                status: LspInstallStatus::Available,
                ..choice
            },
            None => fallback,
        })
    }
}

#[cfg(all(test, unix))]
#[test]
fn typescript_install_requires_a_project_runtime_and_only_installs_the_server() {
    use winc_backend::{fs, testing};

    let dir = std::env::temp_dir().join(format!(
        "winc-lsp-typescript-install-{}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    testing::write_script(&dir.join("npm"), "#!/bin/sh\nexit 0\n");
    let formatter = Formatter::with_vars(vec![("PATH".into(), dir.clone().into_os_string())]);
    let manifest = r#"{"manifestVersion":1,"type":"declarative","id":"a.b","name":"A","version":"1.0.0","winc":">=0.4.0",
        "permissions":["process"],"contributes":{"languageServers":[
        {"language":"typescript","command":"typescript-language-server","npmPackage":{"name":"typescript-language-server",
        "loads":{"package":"typescript","file":"lib/tsserver.js","message":"m","installMessage":"i"}},
        "install":[{"via":"npm","command":"npm install -g typescript-language-server"}]}]}}"#;
    let servers =
        Servers::official(&[winc_config::plugin::Plugin::parse(manifest, "0.4.0").unwrap()]);
    let plan = || {
        formatter
            .lsp_install(&servers, &dir, "typescript", None, Platform::Linux)
            .unwrap()
    };
    assert_eq!(plan().status, LspInstallStatus::NeedsFile);

    let lib = dir.join("node_modules/typescript/lib");
    fs::create_dir_all(&lib).unwrap();
    fs::write(lib.join("tsserver.js"), b"").unwrap();
    let install = plan();
    assert!(install.available());
    assert_eq!(install.command, "npm install -g typescript-language-server");
    std::fs::remove_dir_all(&dir).unwrap();
}
