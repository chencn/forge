//! 按文档和项目配置查找语言服务器，处理后台探测结果及回退。

use crate::app::plugins::requires::{missing_text, server_missing};

use super::*;

impl App {
    /// 按语言和配置查找命令，并在后台探测项目根目录。
    pub(in crate::app) fn probe_lsp(&mut self, id: DocumentId, start: bool) {
        if !self.lsp_enabled() {
            return;
        }
        let epoch = self.link.shared.lsp.borrow().project_epoch();
        self.probe_lsp_requested(id, ProbeRequest { start, epoch });
    }

    pub(super) fn probe_lsp_requested(&mut self, id: DocumentId, request: ProbeRequest) {
        let ProbeRequest { start, epoch } = request;
        if !self.lsp_enabled() {
            return;
        }
        let Some(doc) = self.editor.document(id).filter(|doc| doc.supports_lsp()) else {
            return;
        };
        let language = doc.highlighter.language().id;
        // 停用了服务器的语言：丢弃此前的查找结果，文档随之与服务器解除关联。
        if self.lsp_off(language) {
            self.lsp.probes.remove(&id);
            self.lsp.pending.remove(&id);
            return;
        }
        let Some(path) = doc.path.as_ref() else {
            return;
        };
        let configured = self.lsp_commands_at(language, Some(path));
        let plugin = self.plugin_lsp_at(language, Some(path));
        let platform = plugin
            .then(|| crate::app::plugins::program_platform(Some(path)))
            .flatten();
        if configured.is_none() && winc_lsp::auto_servers(language).next().is_none() {
            return;
        }
        let folder = self.editor.root();
        if !start
            && self.lsp.probes.get(&id).is_some_and(|p| {
                &p.path == path
                    && p.language == language
                    && p.folder.as_deref() == folder
                    && p.configured.as_ref() == configured
                    && p.plugin == plugin
                    && p.platform == platform
            })
        {
            return;
        }
        if !start
            && self
                .lsp
                .pending
                .get(&id)
                .is_some_and(|p| &p.path == path && p.language == language)
        {
            return;
        }
        if let Some(project) = self.project_for_lsp(path)
            && self.needs_project(project)
        {
            self.wait_for_project(project.to_path_buf(), id, path.clone(), language, request);
            return;
        }
        let configured = configured.cloned();
        let bins = plugin.then(|| self.plugin_lsp_bins_at(language, Some(path)));
        let bins = bins.flatten();
        let needs = plugin.then(|| self.plugin_lsp_needs_at(language, Some(path)));
        let (needs, formatter) = (needs.flatten(), self.format.formatter.clone());
        let path = path.clone();
        let folder = folder.map(PathBuf::from);
        let ticket = std::sync::Arc::new(());
        self.lsp.pending.insert(
            id,
            Lookup {
                ticket: ticket.clone(),
                path: path.clone(),
                language,
                request,
            },
        );
        let shell = self.format.formatter.shell().clone();
        let settings = self.config.lsp_servers.clone();
        let project_options = self.lsp.projects.for_path(&path).cloned();
        let selection = self.lsp.projects.selected(&path, language).cloned();
        let failed = self.link.shared.lsp.borrow().failed_programs();
        let work = move || {
            // 主目录按文件所在的主机取：远端的文件不受本机主目录的限制。
            let home = match winc_backend::is_remote(&path) {
                true => winc_editor::remote_env::home_dir(&path),
                false => winc_editor::wsl::home_dir(&path),
            };
            let homes = home_spellings(home);
            let root = winc_lsp::root_for(&path, language, folder.as_deref(), &homes, ROOT_FS);
            let missing = needs.as_deref().and_then(|needs| {
                let dir = root.as_deref().or(path.parent())?;
                server_missing(&formatter, dir, needs, bins.as_deref())
            });
            let selected = selection
                .map(|name| configured::select_command(language, &name, configured.as_deref()));
            // 名称未知时降级到用户的默认命令，不阻断 LSP；降级的警告由 lsp_probed 在状态栏显示。
            let selection_warning = selected.as_ref().and_then(|s| {
                if let configured::ProjectSelection::Unknown(msg) = s {
                    Some(msg.clone())
                } else {
                    None
                }
            });
            let commands: Vec<_> = match (&selected, &configured) {
                (Some(configured::ProjectSelection::Named(cmd)), _) => vec![Some(cmd)],
                (Some(configured::ProjectSelection::Environment), _) => vec![None],
                (Some(configured::ProjectSelection::Unknown(_)), Some(list)) => {
                    list.iter().map(Some).collect()
                }
                _ => match &configured {
                    Some(list) => list.iter().map(Some).collect(),
                    None => vec![None],
                },
            };
            // environment 哨兵：在项目目录中查找内置服务器，标记 project = true。
            let environment_found = matches!(
                selected.as_ref(),
                Some(configured::ProjectSelection::Environment)
            )
            .then(|| {
                root.as_deref()
                    .and_then(|root| shell.lsp_environment_program(language, root))
            })
            .flatten();
            let mut servers: Vec<Found> = (commands.into_iter())
                .map(|entry| {
                    let command = entry.map(|e| e.line.as_str());
                    let root = match &missing {
                        Some(need) => Err(missing_text(need)),
                        None => root.clone().ok_or_else(|| t!("lsp-unavailable").to_owned()),
                    };
                    // 名称未知的降级查找与用户自己的命令一样对待，不要求项目审批。
                    // environment 哨兵找不到程序时也回落到 PATH 查找，不要求审批。
                    let mut project = match selected.as_ref() {
                        Some(configured::ProjectSelection::Named(_)) => true,
                        Some(configured::ProjectSelection::Environment) => {
                            environment_found.is_some()
                        }
                        _ => false,
                    };
                    let mut vue = false;
                    let mut install = None;
                    let server = root.and_then(|root| {
                        // environment 哨兵：直接使用项目目录内找到的程序和参数，跳过 PATH 查找。
                        let resolved = if let (
                            Some(configured::ProjectSelection::Environment),
                            Some((env_program, env_args)),
                        ) = (selected.as_ref(), environment_found.as_ref())
                        {
                            Ok((env_program.clone(), env_args.clone(), true))
                        } else {
                            match command {
                                Some(command) if plugin => shell.lsp_plugin_program(
                                    language,
                                    &root,
                                    command,
                                    bins.as_deref(),
                                ),
                                _ => shell
                                    .lsp_program(language, &root, command, &failed)
                                    .map(|(program, args)| (program, args, false)),
                            }
                        };
                        let (program, args, from_project) = resolved
                            .inspect_err(|error| {
                                if !plugin && error.kind() == std::io::ErrorKind::NotFound {
                                    install = Install::find(&formatter, &root, language, command);
                                }
                            })
                            .map_err(|error| error.to_string())?;
                        project |= from_project;
                        let key = ServerKey {
                            root,
                            program,
                            args: args.into_iter().map(OsString::from).collect(),
                            options: None,
                            user_options: None,
                            env: Vec::new(),
                            overrides: entry.map(|e| e.env.clone()).unwrap_or_default(),
                            plugin_env: plugin && entry.is_some_and(|e| !e.env.is_empty()),
                            project: None,
                        }
                        .configured(&settings, project_options.as_ref());
                        let preset = vue::preset(language, command, &key.program);
                        vue = preset.is_some_and(vue::is_vue);
                        Ok(match preset {
                            Some(server) if server.name == "typescript-language-server" => {
                                vue::with_plugin(&shell, key)
                            }
                            _ => key,
                        })
                    });
                    Found {
                        server,
                        vue,
                        reuse: None,
                        project,
                        install,
                    }
                })
                .collect();
            // Vue 服务器的脚本功能由带插件的 TypeScript 服务器提供，与之同时运行。
            if let Some(key) = servers
                .iter()
                .find(|f| f.vue)
                .and_then(|f| f.server.as_ref().ok())
                && !servers
                    .iter()
                    .any(|f| f.server.as_ref().is_ok_and(vue::hosts_plugin))
            {
                let server = vue::companion(&shell, &key.root, &key.program)
                    .map(|key| key.configured(&settings, project_options.as_ref()));
                servers.push(Found {
                    server,
                    vue: false,
                    reuse: None,
                    project: false,
                    install: None,
                });
            }
            Probe {
                id,
                path,
                language,
                folder,
                configured,
                plugin,
                platform,
                epoch,
                start,
                navigated: false,
                servers,
                missing,
                selection_warning,
            }
        };
        if let Some(proxy) = self.link.proxy.clone() {
            winc_editor::background::spawn(move || {
                let _ = proxy.send_event(UserEvent::LspTask(Box::new(Background::Probe(
                    ticket,
                    work(),
                ))));
            });
        } else {
            self.finish_lsp_lookup(ticket, work());
        }
    }

    pub(super) fn current_lsp_probe(&self, probe: &Probe) -> bool {
        self.lsp_enabled()
            && self.editor.document(probe.id).is_some_and(|doc| {
                doc.path.as_ref() == Some(&probe.path)
                    && doc.highlighter.language().id == probe.language
                    && doc.supports_lsp()
            })
            && probe.folder.as_deref() == self.editor.root()
            && probe.configured.as_ref() == self.lsp_commands_at(probe.language, Some(&probe.path))
            && probe.plugin == self.plugin_lsp_at(probe.language, Some(&probe.path))
            && (!probe.plugin
                || probe.platform == crate::app::plugins::program_platform(Some(&probe.path)))
            && probe.launches_with(&self.config.lsp_servers)
            && probe
                .own_keys()
                .all(|key| self.lsp.projects.matches(key, &probe.path))
    }

    pub(super) fn finish_lsp_lookup(&mut self, ticket: std::sync::Arc<()>, probe: Probe) {
        if self
            .lsp
            .pending
            .get(&probe.id)
            .is_some_and(|pending| std::sync::Arc::ptr_eq(&pending.ticket, &ticket))
        {
            self.lsp.pending.remove(&probe.id);
            self.lsp_probed(probe);
        }
    }

    /// 接收后台查找结果。文档、语言和配置均未改变时才使用。
    pub(in crate::app) fn lsp_probed(&mut self, probe: Probe) {
        let id = probe.id;
        let fell_back = self.lsp.fell_back.remove(&id);
        if !self.current_lsp_probe(&probe) {
            return;
        }
        let epoch = probe.epoch;
        let (start, missing) = (probe.start, probe.missing.clone());
        let selection_warning = probe.selection_warning.clone();
        if let Some(Some(wake)) = fell_back {
            self.lsp_failure(wake, probe.keys().next());
        }
        let warnings = if !start
            && fell_back.is_none()
            && missing.is_none()
            && !self.excluded_lsp_path(&probe.path)
        {
            // 选择降级的警告排在首位，只提示一次；可以安装的服务器由安装提示说明。
            let mut ws: Vec<String> = selection_warning
                .into_iter()
                .filter(|msg| {
                    !self
                        .lsp
                        .probes
                        .values()
                        .any(|p| p.selection_warning.as_ref() == Some(msg))
                })
                .collect();
            ws.extend(probe.servers.iter().filter_map(|found| {
                let error = found.server.as_ref().err()?;
                (found.install.is_none()
                    && !self.lsp.probes.values().any(|p| {
                        p.servers
                            .iter()
                            .any(|f| f.server.as_ref().err() == Some(error))
                    }))
                .then(|| error.clone())
            }));
            ws
        } else {
            Vec::new()
        };
        let startup = self.install_lsp_probe(probe);
        // 打开文件时自动查找的服务器对每个程序只提示一次，用户要求启动时每次都提示。
        match (missing, startup) {
            (_, Startup::Silent) => {}
            (Some(need), Startup::Automatic) => self.notify_missing_program_once(&need),
            (Some(need), _) => self.notify_missing_program(&need),
            (None, Startup::Automatic) => {
                for error in warnings {
                    self.notify(crate::app::NoticeKind::Warning, error);
                }
                self.offer_missing_lsp(id);
                let keys: Vec<_> = {
                    let hub = self.link.shared.lsp.borrow();
                    self.lsp
                        .automatic_servers(id)
                        .filter(|key| hub.project_revocation(&key.root) <= epoch)
                        .cloned()
                        .collect()
                };
                for key in keys {
                    if self.auto_starts_lsp(&key) {
                        self.start_lsp(key, Some(id));
                    } else {
                        self.offer_lsp(key);
                    }
                }
            }
            (None, Startup::Manual) => self.lsp_start_found(id),
        }
        self.sync_lsp_documents();
        self.request_redraw();
    }

    /// 本项目的服务器未运行时，改用根目录包含文件的同命令服务器。
    /// 停用时解除关联；不再询问时不建立新的关联，保留已经建立的关联。
    pub(super) fn link_lsp_probes(&mut self) {
        let owner = self.lsp_owner();
        let hub = self.lsp_hub();
        let mut hub = hub.borrow_mut();
        let policy = self.link.shared.lsp_policy(&self.state).borrow();
        for probe in self.lsp.probes.values_mut() {
            for found in &mut probe.servers {
                let Ok(key) = &found.server else { continue };
                if found.guarded() {
                    continue;
                }
                if policy.is_disabled(&key.root) {
                    found.reuse = None;
                    continue;
                }
                if found.reuse.is_none()
                    && !policy.excludes(&key.root)
                    && let Some(running) = hub.containing(key, &probe.path)
                    && (!probe.navigated || key.same_host(&running))
                {
                    hub.join(&running, owner);
                    found.reuse = Some(Reuse::Containing(running));
                }
            }
        }
    }

    /// 自动选择的服务器启动失败时重新查找，配置了命令的语言不改选。
    /// 只有负责提示的窗口传入本次失败的标识。
    pub(super) fn fall_back_lsp(&mut self, key: &ServerKey, mut notice: Option<u64>) {
        let ids: Vec<_> = (self.lsp.probes.iter())
            .filter(|(_, probe)| {
                self.lsp.navigation_origin(probe.id).is_none()
                    && self.lsp.projects.automatic(probe)
                    && probe.keys().any(|k| k == key)
            })
            .map(|(&id, _)| id)
            .collect();
        for id in ids {
            self.lsp.probes.remove(&id);
            self.lsp.fell_back.insert(id, notice.take());
            self.probe_lsp(id, false);
            if !self.lsp.pending.contains_key(&id) {
                notice = self.lsp.fell_back.remove(&id).flatten();
            }
        }
        if let Some(wake) = notice {
            self.lsp_failure(wake, None);
        }
    }

    /// 只为仍有有效查找结果的文档显示和接受启用提示。
    pub(super) fn lsp_offer_target(&self, key: &ServerKey) -> Option<DocumentId> {
        let eligible = |doc: &Document| {
            self.lsp
                .project_servers(doc.id)
                .any(|candidate| candidate == key)
                && self
                    .lsp
                    .probes
                    .get(&doc.id)
                    .is_some_and(|probe| self.current_lsp_probe(probe))
        };
        self.editor
            .active()
            .filter(|doc| eligible(doc))
            .or_else(|| self.editor.documents.iter().find(|doc| eligible(doc)))
            .map(|doc| doc.id)
    }
}
