//! 语言服务器的安装提示、终端任务和安装后的重新查找。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use winc_backend::remote::{self, Host, Shell as HostShell};
use winc_config::RunConfig;
use winc_config::plugin::{Platform, Server, Servers};
use winc_editor::format::{Formatter, LspInstall, ToolPlace};
use winc_editor::shell::{Shell, VersionCheck};
use winc_i18n::t;

use super::{Hub, Probe, ServerKey};
use crate::app::plugins::program_platform;
use crate::app::terminal::run::RunEntry;
use crate::app::{App, NoticeAction, NoticeKind, UserEvent};
use winc_layout::Setting;

/// 语言服务器的安装方式、执行目录和目标平台。
#[derive(Debug, Clone, PartialEq)]
pub struct Install {
    pub(super) recipe: LspInstall,
    dir: PathBuf,
    platform: Platform,
    /// cmd 登录的 SSH 安装沿用探测时解析出来的 PATH，不在命令行中另做变量展开。
    cmd_path: Option<String>,
}

impl Install {
    /// 在后台查找安装工具。
    /// 在用户主目录运行，避免加载项目内的工具配置。
    pub(super) fn find(
        formatter: &Formatter,
        servers: &Servers,
        root: &Path,
        language: &str,
        command: Option<&str>,
    ) -> Option<Box<Self>> {
        let platform = program_platform(Some(root))?;
        let recipe = formatter.lsp_install(servers, root, language, command, platform)?;
        let place = ToolPlace::of(root);
        let dir = if recipe.available() {
            place.home_dir(root)?
        } else {
            root.to_path_buf()
        };
        if !ToolPlace::of(&dir).same(&place) {
            return None;
        }
        let cmd_path = match &place {
            ToolPlace::Remote(target)
                if recipe.available()
                    && remote::host(target) == Some(Host::Windows(HostShell::Cmd)) =>
            {
                winc_editor::remote_env::search_path(root)
            }
            _ => None,
        };
        Some(Box::new(Self {
            recipe,
            dir,
            platform,
            cmd_path,
        }))
    }

    pub(crate) fn on_host(&self, path: &Path) -> bool {
        ToolPlace::of(&self.dir).same(&ToolPlace::of(path))
    }

    fn detail(&self) -> String {
        let command = &self.recipe.command;
        if ToolPlace::of(&self.dir) == ToolPlace::Local {
            return command.to_owned();
        }
        let dir = winc_editor::display_path(&self.dir, None);
        format!("{dir}\n{command}")
    }

    fn run_config(&self) -> Option<RunConfig> {
        let mut words = winc_config::split_tool_command(&self.recipe.command, None)
            .ok()?
            .into_iter();
        Some(RunConfig {
            name: self.label(),
            command: words.next()?,
            args: words.collect(),
            cwd: None,
            env: self
                .cmd_path
                .iter()
                .map(|path| ("PATH".to_owned(), path.clone()))
                .collect(),
            ..RunConfig::default()
        })
    }

    fn label(&self) -> String {
        t!(
            "lsp-install-server",
            server = self.recipe.server.name.as_str()
        )
    }

    fn action(self: Box<Self>, enable_terminal: bool) -> NoticeAction {
        let label = if enable_terminal {
            t!(
                "lsp-install-enable-terminal",
                server = self.recipe.server.name.as_str()
            )
        } else {
            self.label()
        };
        NoticeAction::InstallLsp {
            install: self,
            label,
            enable_terminal,
        }
    }
}

/// 安装命令成功退出后在原主机上查找服务器的结果。
#[derive(Debug)]
pub struct Installed {
    server: Arc<Server>,
    place: ToolPlace,
    program: Option<PathBuf>,
}

impl Installed {
    fn check(shell: &Shell, server: Arc<Server>, dir: &Path) -> Self {
        let servers = Servers::new(vec![Arc::clone(&server)]);
        let language = server.languages.first().map_or("", String::as_str);
        let check = shell.check_lsp(&servers, language, dir, Some(&server.line));
        Self {
            server,
            place: ToolPlace::of(dir),
            program: check
                .program
                .ok()
                .filter(|_| !matches!(check.version, VersionCheck::Failed(_))),
        }
    }

    pub(crate) fn ready(&self) -> bool {
        self.program.is_some()
    }

    pub(crate) fn recover(&self, hub: &mut Hub) -> Vec<ServerKey> {
        hub.recover_installed(|key| {
            self.program.as_ref() == Some(&key.program)
                && self.place.same(&ToolPlace::of(&key.root))
        })
    }

    fn affects(&self, probe: &Probe, recovered: &[ServerKey]) -> bool {
        probe.own_keys().any(|key| recovered.contains(key))
            || probe.servers.iter().any(|found| {
                found
                    .install
                    .as_ref()
                    .is_some_and(|plan| plan.recipe.server == self.server)
            })
            || self.server.auto
                && self.server.languages.iter().any(|id| id == probe.language)
                && probe.configured.is_none()
                && probe.keys().next().is_none()
    }
}

impl App {
    /// 各窗口共用按服务器和主机区分的安装提示记录。
    fn first_lsp_install_offer(&self, install: &Install) -> bool {
        let server = &install.recipe.server.name;
        let mut asked = self.link.shared.lsp_asked.borrow_mut();
        let record = match ToolPlace::of(&install.dir) {
            ToolPlace::Local => format!("install:{server}:local"),
            ToolPlace::Remote(target) => format!("install:{server}:remote:{}", target.as_str()),
        };
        asked.insert(record)
    }

    pub(super) fn offer_missing_lsp(&mut self, id: winc_editor::DocumentId) {
        let Some(probe) = self.lsp.probes.get(&id) else {
            return;
        };
        if probe.keys().next().is_some() || self.excluded_lsp_path(&probe.path) {
            return;
        }
        if let Some((error, install)) = probe
            .servers
            .iter()
            .filter_map(|found| Some((found.server.as_ref().err()?, found.install.as_ref()?)))
            .min_by_key(|(_, install)| !install.recipe.available())
            && self.first_lsp_install_offer(install)
        {
            self.post_lsp_install(NoticeKind::Info, error.clone(), install.clone());
        }
    }

    pub(super) fn notify_lsp_install(&mut self, error: String, install: Box<Install>) {
        self.post_lsp_install(NoticeKind::Error, error, install);
    }

    fn post_lsp_install(&mut self, kind: NoticeKind, message: String, install: Box<Install>) {
        let (detail, action) = if install.recipe.available() {
            let detail = install.detail();
            (detail, Some(install.action(!self.terminal_enabled())))
        } else {
            (install.recipe.instructions(), None)
        };
        self.notify_optional(kind, message, Some(detail), action);
    }

    pub(super) fn close_lsp_installs(&mut self, matches: impl Fn(&Install) -> bool) {
        let ids: Vec<_> = self
            .notices
            .cards()
            .iter()
            .filter_map(|card| match &card.action {
                Some(NoticeAction::InstallLsp { install, .. }) if matches(install) => Some(card.id),
                _ => None,
            })
            .collect();
        for id in ids {
            self.close_notice(id);
        }
    }

    /// 提示历史中的操作只对仍缺少该服务器的文档有效。
    pub(in crate::app) fn install_offered_lsp(&mut self, install: Install, enable_terminal: bool) {
        if self.lsp.probes.values().any(|probe| {
            self.current_lsp_probe(probe)
                && probe
                    .servers
                    .iter()
                    .any(|found| found.install.as_deref() == Some(&install))
        }) {
            self.install_lsp(install, enable_terminal);
        }
    }

    /// 在独立设置窗口中把安装交给编辑窗口，避免在设置窗口自己的终端中执行。
    pub(super) fn install_from_settings(&mut self, install: Install) {
        let enable_terminal = !self.terminal_enabled();
        if self.is_settings_window() {
            self.request_lsp_from_settings(crate::winc::LspSettingsAction::Install(
                Box::new(install),
                enable_terminal,
            ));
            return;
        }
        self.close_settings();
        self.install_lsp(install, enable_terminal);
    }

    pub(crate) fn install_lsp(&mut self, install: Install, enable_terminal: bool) {
        if !self.lsp_enabled() || !install.recipe.available() {
            return;
        }
        if program_platform(Some(&install.dir)) != Some(install.platform) {
            self.notify(NoticeKind::Error, t!("lsp-host-unavailable"));
            return;
        }
        if !self.terminal_enabled() {
            if !enable_terminal {
                self.notify_detailed(
                    NoticeKind::Info,
                    t!("terminal-module-disabled"),
                    install.detail(),
                    Box::new(install).action(true),
                );
                return;
            }
            self.settings_toggle(Setting::TerminalModule);
        }
        self.close_lsp_installs(|offered| offered == &install);
        let Some(config) = install.run_config() else {
            return;
        };
        self.start_run(RunEntry {
            folder: install.dir,
            config,
            detected: false,
            plugin: None,
            debug: false,
            code: false,
            install: Some(install.recipe.server),
        });
    }

    /// 安装命令正常退出后刷新查找程序所用的 `PATH`，再重新查询原主机。
    /// 发起安装的文档已关闭时仍查询。
    pub(in crate::app) fn recheck_lsp_install(&mut self, server: Arc<Server>, dir: PathBuf) {
        let Some(proxy) = self.link.proxy.clone() else {
            return;
        };
        let formatter = self.format.formatter.clone();
        winc_editor::background::spawn_blocking(move || {
            formatter.refresh_programs(&ToolPlace::of(&dir));
            let _ = proxy.send_event(UserEvent::LspInstallChecked(Installed::check(
                formatter.shell(),
                server,
                &dir,
            )));
        });
    }

    pub(in crate::app) fn lsp_installed(&mut self, result: &Installed) {
        let recovered = result.recover(&mut self.lsp_hub().borrow_mut());
        self.refresh_lsp_after_install(result, &recovered);
    }

    pub(crate) fn refresh_lsp_after_install(
        &mut self,
        result: &Installed,
        recovered: &[ServerKey],
    ) {
        if !self.lsp_enabled() {
            return;
        }
        if !result.ready() {
            self.notify(
                NoticeKind::Warning,
                t!("lsp-install-path", server = result.server.name.as_str()),
            );
            return;
        }
        let settings = result.place.same(&ToolPlace::of(&self.lsp_settings_dir()));
        // 沿用打开文档时的确认流程，安装不授予项目权限。
        let ids: Vec<_> = self
            .editor
            .documents
            .iter()
            .filter_map(|doc| {
                let path = doc.path.as_ref()?;
                if !doc.supports_lsp() || !result.place.same(&ToolPlace::of(path)) {
                    return None;
                }
                let language = doc.highlighter.language().id;
                let pending = self.lsp.pending.get(&doc.id).filter(|pending| {
                    result.server.languages.iter().any(|id| id == language)
                        && pending.path == *path
                        && pending.language == language
                });
                let cached = self.lsp.probes.get(&doc.id).is_some_and(|probe| {
                    self.current_lsp_probe(probe) && result.affects(probe, recovered)
                });
                (cached || pending.is_some())
                    .then(|| (doc.id, pending.map(|lookup| lookup.request)))
            })
            .collect();
        if !settings && ids.is_empty() {
            return;
        }
        self.format.formatter.forget_tools();
        if settings {
            self.reset_lsp_settings();
        }
        self.close_lsp_installs(|offer| {
            offer.recipe.server == result.server && result.place.same(&ToolPlace::of(&offer.dir))
        });
        for (id, request) in ids {
            self.lsp.pending.remove(&id);
            self.lsp.probes.remove(&id);
            if let Some(request) = request {
                self.probe_lsp_requested(id, request);
            } else {
                self.probe_lsp(id, false);
            }
        }
        self.request_redraw();
    }
}

/// Go 的清单中的 gopls。
#[cfg(test)]
fn gopls() -> Arc<Server> {
    (super::catalog::sample().named("gopls").next().cloned()).unwrap()
}

#[cfg(test)]
#[test]
fn standalone_settings_routes_install_to_its_editor_window() {
    use crate::winc::{LspSettingsAction, Request, Winc};

    let blank = || {
        App::for_test(
            winc_editor::Editor::default(),
            winc_config::Config::default(),
        )
    };
    let mut winc = Winc::new(None, None);
    let editor = winc.add_detached(blank());
    let settings = winc.add_detached(blank());
    let app = winc.app(settings);
    app.window.settings_only = true;
    app.settings.open = true;
    app.config.lsp_enabled = Some(true);
    app.config.terminal_enabled = Some(false);
    let dir = std::env::temp_dir();
    app.set_lsp_settings_context(Some((editor, dir.clone())));
    let install = Install {
        recipe: LspInstall {
            server: gopls(),
            via: "true".into(),
            command: "true".into(),
            status: winc_editor::format::LspInstallStatus::Available,
        },
        platform: program_platform(Some(&dir)).unwrap(),
        cmd_path: None,
        dir,
    };
    app.install_from_settings(install.clone());
    assert!(!app.window.hidden);
    assert!(app.terminal.queued_run_configs().is_empty());
    let (requests, _) = winc.settle_for_test();
    let action = LspSettingsAction::Install(Box::new(install), true);
    assert!(requests.contains(&Request::LspFromSettings(
        settings,
        Some(editor),
        action.clone()
    )));

    // 窗口失效时不能把同一请求悄悄交给另一窗口，也不能丢掉说明。
    winc.app(editor).window.hidden = true;
    winc.lsp_from_settings(None, settings, Some(editor), action);
    let app = winc.app(settings);
    assert!(!app.window.hidden);
    assert_eq!(
        app.overlays.alert.as_ref().unwrap().message,
        t!("lsp-install-window-unavailable")
    );
    assert!(app.terminal.queued_run_configs().is_empty());
}

#[test]
fn an_install_notice_does_not_follow_a_renamed_document() {
    use super::{Found, Probe};
    use winc_editor::format::LspInstallStatus;

    let dir = std::env::temp_dir().join(format!("winc-lsp-install-notice-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let dir = winc_config::files::canonicalize(dir).unwrap();
    let path = dir.join("main.go");
    let renamed = dir.join("notes.txt");
    std::fs::write(&path, "package main\n").unwrap();
    let mut app = App::for_test(
        winc_editor::Editor::default(),
        winc_config::Config::default(),
    );
    app.config.lsp_enabled = Some(true);
    app.config.terminal_enabled = Some(true);
    app.open_path(&path);
    let id = app.editor.active().unwrap().id;
    let install = Install {
        recipe: LspInstall {
            server: gopls(),
            via: "true".into(),
            command: "true".into(),
            status: LspInstallStatus::Available,
        },
        platform: program_platform(Some(&dir)).unwrap(),
        cmd_path: None,
        dir: dir.clone(),
    };
    app.lsp.probes.insert(
        id,
        Probe {
            id,
            path: path.clone(),
            language: "go",
            folder: None,
            configured: None,
            plugin: false,
            platform: None,
            epoch: 0,
            start: false,
            navigated: false,
            fallback_root: false,
            missing: None,
            selection_warning: None,
            servers: vec![Found {
                server: Err("fixture".into()),
                paired: false,
                reuse: None,
                project: false,
                install: Some(Box::new(install.clone())),
            }],
        },
    );
    assert!(app.current_lsp_probe(&app.lsp.probes[&id]));
    app.post_lsp_install(NoticeKind::Info, "fixture".into(), Box::new(install));
    let notice = app.notices.top().unwrap().id;
    std::fs::rename(&path, &renamed).unwrap();
    app.paths_moved(
        &path,
        &winc_backend::fs::Destination::unchanged(renamed.clone()),
    );
    assert_eq!(app.editor.active().unwrap().path.as_ref(), Some(&renamed));
    // 关闭终端后，有效的旧按钮只会再次提示开启终端，不会执行命令。
    app.config.terminal_enabled = Some(false);
    app.run_notice_action(notice);
    assert!(!app.notices.cards().iter().any(|card| card.live()
        && matches!(card.action, Some(NoticeAction::InstallLsp { .. }))));
    assert!(app.terminal.queued_run_configs().is_empty());
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(unix)]
#[test]
fn a_ready_install_refreshes_every_window_on_its_host() {
    use crate::winc::{Recipient, Winc};
    use winc_editor::format::LspInstallStatus;

    let dir = std::env::temp_dir().join(format!("winc-lsp-install-shared-{}", std::process::id()));
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let vars = vec![("PATH".into(), bin.clone().into_os_string())];
    let blank = || {
        let mut app = App::for_test(
            winc_editor::Editor::default(),
            winc_config::Config::default(),
        );
        app.config.lsp_enabled = Some(true);
        app.config.lsp_auto_start = Some(false);
        app.format.formatter = Formatter::with_vars(vars.clone());
        app
    };
    let mut winc = Winc::new(None, None);
    let owner = winc.add_detached(blank());
    let locals = [winc.add_detached(blank()), winc.add_detached(blank())];
    let remote = winc.add_detached(blank());
    let server = gopls();
    let mut delayed = None;
    for (i, key) in locals.into_iter().enumerate() {
        let path = dir.join(format!("main{i}.go"));
        std::fs::write(&path, "package main\n").unwrap();
        let app = winc.app(key);
        app.open_path(&path);
        let id = app.editor.active().unwrap().id;
        app.probe_lsp(id, false);
        assert!(app.lsp.keys(id).next().is_none());
        if i == 1 {
            // 第二个窗口的缺失结果要等到安装结果之后才送达。
            let old = app.lsp.probes.remove(&id).unwrap();
            let ticket = std::sync::Arc::new(());
            app.lsp.pending.insert(
                id,
                super::Lookup {
                    ticket: ticket.clone(),
                    path: old.path.clone(),
                    language: old.language,
                    request: super::ProbeRequest {
                        start: old.start,
                        epoch: old.epoch,
                    },
                    waiting: false,
                },
            );
            delayed = Some((key, ticket, old));
        }
    }
    let host = winc_backend::Target::new("fixture@example.invalid").unwrap();
    let remote_dir = winc_backend::virtual_path(&host, b"/project");
    let app = winc.app(remote);
    app.set_lsp_settings_context(Some((remote, remote_dir.clone())));
    let install = Install {
        recipe: LspInstall {
            server: Arc::clone(&server),
            via: "true".into(),
            command: "true".into(),
            status: LspInstallStatus::Available,
        },
        platform: program_platform(Some(&dir)).unwrap(),
        cmd_path: Some(r"C:\Tool Cache\Go;C:\Windows\System32".to_owned()),
        dir: remote_dir,
    };
    assert_eq!(
        install.run_config().unwrap().env,
        [("PATH".to_owned(), install.cmd_path.clone().unwrap())]
    );
    app.post_lsp_install(NoticeKind::Info, "fixture".into(), Box::new(install));

    let program = bin.join(&server.name);
    let shell = Shell::with_vars(vars);
    winc_backend::testing::write_script(&program, "#!/bin/sh\nexit 1\n");
    assert!(!Installed::check(&shell, Arc::clone(&server), &dir).ready());
    winc_backend::testing::write_script(&program, "#!/bin/sh\nprintf 'gopls fixture\\n'\n");
    let ready = Installed::check(&shell, Arc::clone(&server), &dir);
    assert!(ready.ready());
    winc.app(owner).window.hidden = true;
    winc.settle_for_test();
    assert!(!winc.keys().contains(&owner));
    winc.lsp_install_checked(Recipient::Window(owner), &ready);
    let (window, ticket, old) = delayed.unwrap();
    winc.app(window).finish_lsp_lookup(ticket, old);

    let mut offered = false;
    for key in locals {
        let app = winc.app(key);
        let id = app.editor.active().unwrap().id;
        assert!(app.lsp.keys(id).any(|key| key.program == program));
        offered |= app.notices.cards().iter().any(|card| card.live()
            && matches!(&card.action, Some(NoticeAction::EnableLsp(key)) if key.program == program));
        assert!(app.state.lsp.approved.is_empty());
    }
    assert!(offered);
    assert!(
        winc.app(remote)
            .notices
            .top()
            .is_some_and(|card| card.live())
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(unix)]
#[test]
fn successful_install_retries_an_approved_server_that_failed_to_start() {
    use std::time::{Duration, Instant};
    let dir = std::env::temp_dir().join(format!(
        "winc-lsp-component-recovery-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let dir = winc_config::files::canonicalize(dir).unwrap();
    let program = dir.join("rust-analyzer");
    let trace = dir.join("protocol.txt");
    winc_backend::testing::write_script(&program, "#!/bin/sh\nexit 1\n");
    let path = dir.join("main.rs");
    std::fs::write(&path, "fn main() {}\n").unwrap();
    let mut app = App::for_test(
        winc_editor::Editor::default(),
        winc_config::Config::default(),
    );
    app.format.formatter =
        Formatter::with_vars(vec![("PATH".into(), dir.clone().into_os_string())]);
    app.config.lsp_enabled = Some(true);
    app.config.lsp_auto_start = Some(false);
    app.config
        .lsp_commands
        .insert("rust".into(), vec!["rust-analyzer".to_owned().into()]);
    app.open_path(&path);
    let id = app.editor.active().unwrap().id;
    app.probe_lsp(id, false);
    app.run_top_notice_action();
    let until = Instant::now() + Duration::from_secs(4);
    while !app.lsp_hub().borrow().failed_programs().contains(&program) {
        app.poll_lsp(None);
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(10));
    }
    let approvals = app.state.lsp.approved.clone();
    assert!(!approvals.is_empty());
    winc_backend::testing::write_script(
        &program,
        &format!(
            "#!/bin/sh\nif [ \"$1\" = --version ]; then printf 'rust-analyzer fixture\\n'; exit 0; fi\n/bin/cat >\"{}\"\n",
            trace.display()
        ),
    );
    let server = (super::catalog::sample()
        .named("rust-analyzer")
        .next()
        .cloned())
    .unwrap();
    let installed = Installed::check(app.format.formatter.shell(), server, &dir);
    assert!(installed.ready());
    app.lsp_installed(&installed);
    let until = Instant::now() + Duration::from_secs(4);
    while !std::fs::read_to_string(&trace)
        .is_ok_and(|text| text.contains("\"method\":\"initialize\""))
    {
        app.poll_lsp(None);
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(app.state.lsp.approved, approvals);
    app.stop_all_lsp();
    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}
