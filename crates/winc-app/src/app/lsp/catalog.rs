//! 本窗口可用的语言服务器表，以及官方插件装好之前的等待。

use std::sync::Arc;

use winc_config::plugin::{self, Server, Servers};
use winc_lsp::RootMarkers;

use super::*;
use crate::app::input::context_menu::MenuTarget;

/// 测试用的语言服务器。
#[cfg(test)]
pub(super) fn sample() -> &'static Arc<Servers> {
    static SAMPLE: std::sync::LazyLock<Arc<Servers>> = std::sync::LazyLock::new(|| {
        let manifest = r#"{"manifestVersion":1,"type":"declarative","id":"a.b","name":"A","version":"1.0.0","winc":">=0.4.0",
            "permissions":["process"],"contributes":{"languageServers":[
            {"language":"python","command":"basedpyright-langserver","settings":{"python":{"pythonPath":"${project:python}"}}},
            {"language":"python","command":"pyright-langserver","settings":{"python":{"pythonPath":"${project:python}"}}},
            {"language":"python","command":"ty","settings":{"ty":{"configuration":{"environment":{"python":"${project:python}"}}}}},
            {"language":"python","command":"pylsp","settings":{"pylsp":{"plugins":{"jedi":{"environment":"${project:python}"}}}}},
            {"language":"go","command":"gopls","versionArgs":["version"],
            "initializationOptions":{"semanticTokens":true},"settings":{"gopls":{"semanticTokens":true}}},
            {"language":"rust","command":"rust-analyzer","versionArgs":["--version"],
            "rootMarkers":[{"files":["Cargo.toml"],"pick":"cargoWorkspace"}]}]}}"#;
        let plugin = plugin::Plugin::parse(manifest, "0.4.0").unwrap();
        Arc::new(Servers::official([&plugin]))
    });
    &SAMPLE
}

/// 返回运行服务器 `server` 的命令，带有插件声明的环境变量。
pub(super) fn command(server: &Server) -> winc_config::LspCommand {
    let mut command = winc_config::LspCommand::from(server.line.clone());
    command.env.clone_from(&server.env);
    command
}

/// 返回 `servers` 中 `language` 的项目标记。
pub(super) fn root_markers<'a>(servers: &'a Servers, language: &str) -> Vec<RootMarkers<'a>> {
    (servers.root_markers(language).iter())
        .map(|group| RootMarkers {
            files: &group.files,
            pick: match group.pick {
                plugin::RootPick::Nearest => winc_lsp::RootPick::Nearest,
                plugin::RootPick::Outermost => winc_lsp::RootPick::Outermost,
                plugin::RootPick::CargoWorkspace => winc_lsp::RootPick::CargoWorkspace,
            },
        })
        .collect()
}

impl App {
    /// 返回本窗口的插件提供的语言服务器。
    pub(in crate::app) fn lsp_servers(&self) -> Arc<Servers> {
        // 测试中没有读取插件时使用示例清单。
        #[cfg(test)]
        if self.contributions().is_none() {
            return Arc::clone(sample());
        }
        (self.contributions()).map_or_else(Arc::default, |active| Arc::clone(&active.servers))
    }

    /// 返回服务器菜单的选项所指的各服务器，选项为其中的序号，官方插件的在前。
    pub(in crate::app) fn lsp_choices(&self) -> Vec<Arc<Server>> {
        let mut servers: Vec<_> = self.lsp_servers().iter().cloned().collect();
        servers.sort_by_key(|server| !server.official);
        servers
    }

    /// 语言 `language` 的官方插件仍在安装或读取时登记文档 `id` 的查找并返回 `true`，装好后再查找。
    pub(super) fn awaits_official_lsp(
        &mut self,
        id: DocumentId,
        path: &Path,
        language: &'static str,
        request: ProbeRequest,
    ) -> bool {
        let waiting = self.official_pending_language(language);
        if waiting {
            self.lsp.pending.insert(
                id,
                Lookup {
                    ticket: Arc::default(),
                    path: path.to_path_buf(),
                    language,
                    request,
                    waiting,
                },
            );
        }
        waiting
    }

    /// 官方插件的安装或读取已结束：继续等待中的查找，刷新设置页的各行。
    pub(crate) fn official_lsp_settled(&mut self) {
        let ready: Vec<_> = (self.lsp.pending.iter())
            .filter(|(_, lookup)| {
                lookup.waiting && !self.official_pending_language(lookup.language)
            })
            .map(|(&id, lookup)| (id, lookup.request))
            .collect();
        for (id, request) in ready {
            self.lsp.pending.remove(&id);
            self.probe_lsp_requested(id, request);
        }
        self.close_lsp_server_menu();
        if self.settings.open {
            self.refresh_lsp_rows();
            self.settings.cache = None;
        }
    }

    /// 关闭服务器菜单：选项是服务器的序号，服务器改变后不再对应。
    pub(in crate::app) fn close_lsp_server_menu(&mut self) {
        if (self.overlays.context_menu.as_ref())
            .is_some_and(|menu| matches!(menu.target, MenuTarget::LspServer(..)))
        {
            self.overlays.context_menu = None;
            self.overlays.menu_button = None;
        }
    }
}
