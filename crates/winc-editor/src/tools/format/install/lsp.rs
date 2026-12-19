//! 按语言服务器的候选顺序和目标主机上的可用工具选择安装命令。

use super::{INSTALLS, Install, Path, Platform, Way, fits_platform, way};
use crate::format::{Formatter, ToolPlace, command};
use crate::tools::shell::project_has_tsserver;
use winc_i18n::t;
use winc_lsp::Server;

const fn server(program: &'static str, ways: &'static [Way], url: &'static str) -> Install {
    Install {
        program,
        ways,
        url,
        note: None,
        package: None,
    }
}

const SERVERS: &[Install] = &[
    server(
        "rust-analyzer",
        &[way("rustup", "rustup component add rust-analyzer")],
        "https://rust-analyzer.github.io/book/installation.html",
    ),
    server(
        "rust-glancer",
        &[way("cargo", "cargo install rust-glancer")],
        "https://github.com/rust-glancer/rust-glancer",
    ),
    server(
        "basedpyright-langserver",
        &[
            way("uv", "uv tool install basedpyright"),
            way("pipx", "pipx install basedpyright"),
        ],
        "https://docs.basedpyright.com/",
    ),
    server(
        "pyright-langserver",
        &[way("npm", "npm install -g pyright")],
        "https://github.com/microsoft/pyright",
    ),
    server(
        "ty",
        &[way("uv", "uv tool install ty")],
        "https://docs.astral.sh/ty/",
    ),
    server(
        "pylsp",
        &[
            way("uv", "uv tool install python-lsp-server"),
            way("pipx", "pipx install python-lsp-server"),
        ],
        "https://github.com/python-lsp/python-lsp-server",
    ),
    server(
        "clangd",
        &[
            way("brew", "brew install llvm"),
            way("winget", "winget install LLVM.LLVM"),
        ],
        "https://clangd.llvm.org/installation",
    ),
    server(
        "gopls",
        &[way("go", "go install golang.org/x/tools/gopls@latest")],
        "https://go.dev/gopls/",
    ),
    server(
        winc_lsp::TYPESCRIPT_SERVER,
        &[way("npm", "npm install -g typescript-language-server")],
        "https://github.com/typescript-language-server/typescript-language-server",
    ),
    server(
        "oxlint",
        &[way("npm", "npm install -g oxlint")],
        "https://oxc.rs/docs/guide/usage/linter/editors",
    ),
    server(
        "vue-language-server",
        &[way("npm", "npm install -g @vue/language-server")],
        "https://github.com/vuejs/language-tools",
    ),
    server(
        "texlab",
        &[
            way("brew", "brew install texlab"),
            way("cargo", "cargo install --locked texlab"),
        ],
        "https://github.com/latex-lsp/texlab",
    ),
    server(
        "lua-language-server",
        &[
            way("brew", "brew install lua-language-server"),
            way("winget", "winget install LuaLS.lua-language-server"),
        ],
        "https://luals.github.io/",
    ),
];

/// 缺少内置服务器时的安装方式及目标主机上的前置条件。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LspInstall {
    /// 要安装的内置服务器。
    pub server: &'static Server,
    /// 运行命令所需的程序。
    pub via: &'static str,
    /// 供用户查看并在终端执行的命令。
    pub command: &'static str,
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
    /// 未确认项目有旧版 TypeScript 服务器依赖的 `tsserver.js`。
    NeedsTypeScript,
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
        if self.status == LspInstallStatus::NeedsTypeScript {
            t!("lsp-install-typescript-guide", command = self.command)
        } else {
            t!(
                "lsp-install-requires",
                tool = self.via,
                command = self.command
            )
        }
    }
}

fn install_of(server: &Server) -> Option<&'static Install> {
    SERVERS
        .iter()
        .chain(INSTALLS)
        .find(|install| install.program == server.name)
}

fn candidates(language: &str, configured: Option<&str>, platform: Platform) -> Vec<LspInstall> {
    let mut choices = Vec::new();
    let explicit = configured.and_then(|line| {
        winc_lsp::server_with_command(language, line).or_else(|| {
            let args = command::split(line, None).ok()?;
            let program = args.first()?.as_str();
            if program.contains(['/', '\\']) {
                return None;
            }
            let name = program.strip_suffix(".exe").unwrap_or(program);
            winc_lsp::servers_for(language).find(|server| server.name == name)
        })
    });
    let automatic = winc_lsp::auto_servers(language).filter(|_| configured.is_none());
    for server in explicit.into_iter().chain(automatic) {
        // 同时提供格式化功能的服务器共用安装方式。
        let Some(install) = install_of(server) else {
            continue;
        };
        for way in install
            .ways
            .iter()
            .filter(|w| fits_platform(w.via, platform))
        {
            choices.push(LspInstall {
                server,
                via: way.via,
                command: way.command,
                status: LspInstallStatus::MissingTool,
            });
        }
    }
    choices
}

impl Formatter {
    /// 在后台批量查找目标主机的包管理器。
    /// 无法查询时不提供安装操作。
    pub fn lsp_install(
        &self,
        dir: &Path,
        language: &str,
        configured: Option<&str>,
        platform: Platform,
    ) -> Option<LspInstall> {
        let mut choices = candidates(language, configured, platform);
        let legacy = |choice: &LspInstall| choice.server.name == winc_lsp::TYPESCRIPT_SERVER;
        if choices.iter().any(legacy) && !project_has_tsserver(dir) {
            for choice in choices.iter_mut().filter(|choice| legacy(choice)) {
                choice.status = LspInstallStatus::NeedsTypeScript;
            }
        }
        let fallback = *choices.first()?;
        let mut names = Vec::new();
        for choice in choices
            .iter()
            .filter(|c| c.status == LspInstallStatus::MissingTool)
        {
            if !names.iter().any(|name| name == choice.via) {
                names.push(choice.via.to_owned());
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
                    .any(|(name, path)| name == choice.via && path.is_some())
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
    let plan = || {
        formatter
            .lsp_install(&dir, "typescript", None, Platform::Linux)
            .unwrap()
    };
    assert_eq!(plan().status, LspInstallStatus::NeedsTypeScript);

    let lib = dir.join("node_modules/typescript/lib");
    fs::create_dir_all(&lib).unwrap();
    fs::write(lib.join("tsserver.js"), b"").unwrap();
    let install = plan();
    assert!(install.available());
    assert_eq!(install.command, "npm install -g typescript-language-server");
    std::fs::remove_dir_all(&dir).unwrap();
}
