//! 窗口内的语言服务器功能：查找文档的服务器、向服务器关联文档、处理交给本窗口的协议事件。
//!
//! 服务器进程由各窗口共用，见 `hub`。

mod actions;
mod association;
pub(crate) mod card;
mod commands;
mod completion;
mod config_fix;
mod configured;
mod edits;
mod failure;
mod features;
pub(crate) mod hover;
mod hub;
mod inlays;
mod install;
mod manifest;
mod navigation;
mod policy;
mod prompt;
mod pull;
mod rename;
mod semantic;
mod settings;
mod show;
mod signature;
mod symbols;
pub(crate) mod tip;
mod tree_marks;
pub(crate) use tree_marks::DiagSummary;
mod vue;
mod workspace;

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use winc_editor::{Document, DocumentId};
use winc_i18n::t;
use winc_lsp::{Capabilities, Client, Diagnostics, ProgressToken, ProgressValue, RequestError};

use super::plugins::requires::{Need, missing_text, server_missing};
use super::{App, UserEvent};
pub(crate) use association::LspSource;
use association::{NavigationOrigin, Reuse, Startup};
pub(crate) use completion::{CompletionRow, symbol_kind};
pub(super) use configured::{ProjectLspUpdate, ProjectStamp};
pub(crate) use hub::Hub;
#[cfg(all(test, unix))]
pub(crate) use hub::IDLE_SHUTDOWN_AFTER;
use hub::{Delivery, Owner, Server};
pub use install::{Install, Installed};
pub(crate) use policy::Policy;
pub(crate) use rename::RenameMarks;

/// 发出查找时的用户意图，等待读取项目配置时也保留原序号。
#[derive(Clone, Copy)]
struct ProbeRequest {
    start: bool,
    epoch: u64,
}

/// 一次在途查找；重新查找同一个文件时也只接受最后提交的结果。
struct Lookup {
    ticket: std::sync::Arc<()>,
    path: PathBuf,
    language: &'static str,
    request: ProbeRequest,
}

/// 工作区内的一种服务器命令。共享可执行文件的语言可以使用同一个进程。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ServerKey {
    /// 工作区根目录。
    pub(crate) root: PathBuf,
    /// 已解析的可执行文件路径。
    pub(crate) program: PathBuf,
    /// 启动参数。
    pub(crate) args: Vec<OsString>,
    /// Winc 自己加的初始化选项（如 Vue 插件）的 JSON 原文；没有时为 `None`。选项不同的同一命令
    /// 是不同的进程。
    pub(crate) options: Option<String>,
    /// 用户设置（`lsp.servers`）中的初始化选项的 JSON 原文，与 `options` 合并后交给服务器（见
    /// `configured`）。
    pub(crate) user_options: Option<String>,
    /// 用户设置中的环境变量，按名字排列。
    pub(crate) env: Vec<(String, String)>,
    /// 单条命令覆盖的环境变量。
    pub(crate) overrides: Vec<(String, String)>,
    /// 插件提供的环境变量仅补充用户未设置的值。
    pub(crate) plugin_env: bool,
    /// 该服务器使用的项目选项。
    pub(crate) project: Option<std::sync::Arc<configured::ProjectOptions>>,
}

impl ServerKey {
    /// 返回可执行文件的显示名称。
    pub(crate) fn name(&self) -> String {
        self.program
            .file_name()
            .unwrap_or(self.program.as_os_str())
            .to_string_lossy()
            .into_owned()
    }
}

/// 后台查找的结果，带有验证文档身份所需的信息。
#[derive(Debug)]
pub struct Probe {
    /// 发起查找的文档。
    id: DocumentId,
    /// 查找时的文件路径。
    path: PathBuf,
    /// 查找时的语言标识。
    language: &'static str,
    /// 查找时使用的工作区边界。
    folder: Option<PathBuf>,
    /// 查找时配置的命令；未配置时为 `None`，按内置顺序选取一个服务器。
    configured: Option<Vec<winc_config::LspCommand>>,
    plugin: bool,
    platform: Option<winc_config::plugin::Platform>,
    /// 查找发出时的项目操作序号。晚到的结果不得覆盖其后作出的停用决定。
    epoch: u64,
    /// 是否为用户明确要求启动而查找。
    start: bool,
    /// 文件通过根目录外的导航结果打开，复用上级目录的服务器时须核对主机。
    navigated: bool,
    /// 各条命令的查找结果按配置顺序排列，Vue 的配套服务器追加在末尾。
    servers: Vec<Found>,
    /// 提供服务器的插件需要而找不到的程序，这时各条命令都不查找。
    missing: Option<Need>,
    /// 项目的 `lsp.select` 值无法匹配任何命令或内置服务器时的警告文本；查找已降级到默认链。
    selection_warning: Option<String>,
}

/// 一条服务器命令的查找结果。
#[derive(Debug)]
struct Found {
    /// 文档所在项目的查找结果。
    server: Result<ServerKey, String>,
    /// 是否为需要 TypeScript 服务器配合的 Vue 服务器。
    vue: bool,
    /// 当前复用的服务器。
    reuse: Option<Reuse>,
    /// 程序由项目配置选定，或在插件指定的项目目录中找到。
    project: bool,
    install: Option<Box<Install>>,
}

impl Probe {
    /// `key` 是否由项目选定或来自项目目录。
    fn found_in_project(&self, key: &ServerKey) -> bool {
        (self.servers.iter()).any(|found| {
            found.project
                && (found.server.as_ref().ok() == Some(key)
                    || matches!(&found.reuse, Some(Reuse::Containing(other)) if **other == *key))
        })
    }

    fn launches_with(&self, settings: &configured::Servers) -> bool {
        self.servers
            .iter()
            .filter_map(|f| f.server.as_ref().ok())
            .all(|key| key.launches_with(settings))
    }

    /// 按顺序返回查找到的服务器。
    fn keys(&self) -> impl Iterator<Item = &ServerKey> {
        self.keys_for(Found::selected)
    }

    fn own_keys(&self) -> impl Iterator<Item = &ServerKey> {
        self.keys_for(Found::resolved)
    }

    /// 多条配置可能解析到同一服务器；保留第一次出现的顺序。
    fn keys_for(
        &self,
        select: fn(&Found) -> Option<&ServerKey>,
    ) -> impl Iterator<Item = &ServerKey> {
        self.servers
            .iter()
            .enumerate()
            .filter_map(move |(index, found)| {
                let key = select(found)?;
                (!self.servers[..index]
                    .iter()
                    .any(|previous| select(previous) == Some(key)))
                .then_some(key)
            })
    }
}

/// 一份已向服务器登记的文档。
struct Sent {
    /// 序列化后发送的文档 URI。
    uri: String,
    /// 登记时服务器此次运行的唤醒标识，即文档中该服务器同步状态的标识。
    server: u64,
    /// 当前服务器使用的协议版本号。
    version: i32,
    /// 服务器是否接收文档改动通知。不接收改动通知的服务器不跟踪协议版本号。
    synced: bool,
    /// 最后排入同步队列的文档版本。
    revision: u64,
    /// 本会话最近一次采用的 `publishDiagnostics` 版本号，用于拒绝乱序到达的旧诊断。
    diagnostic_version: Option<i32>,
    /// 最近发布的诊断中的错误和警告数。
    counts: (usize, usize),
    /// 最近拉取的诊断中的错误和警告数。
    pulled: (usize, usize),
}

impl Sent {
    /// 是否因协议版本号 `version` 与当前已发送版本不符而过期。
    ///
    /// 不接收文档改动通知的服务器由自身维护版本计数，与客户端的 `version` 无关，不作比较。
    fn version_stale(&self, version: Option<i32>) -> bool {
        self.synced && version.is_some_and(|version| version != self.version)
    }

    /// 文档是否存在该服务器尚未收到的修改。
    ///
    /// 不接收文档改动通知的服务器仅知晓已保存的磁盘内容，存在未保存的修改时不能直接套用其编辑。
    fn has_unsent_edits(&self, doc: &Document) -> bool {
        self.revision != doc.revision || (!self.synced && doc.is_dirty())
    }
}

/// 本窗口与一个服务器之间的状态。
#[derive(Default)]
struct Session {
    /// 已经发送打开通知或登记同步的文档。
    documents: HashMap<DocumentId, Sent>,
    /// 按类别或请求编号保留尚未处理的查询。
    requests: HashMap<features::Lane, features::Pending>,
}

/// 当前窗口的文档查找记录、与各服务器的会话及语言功能的界面状态。
#[derive(Default)]
pub(crate) struct Manager {
    /// 本窗口与各服务器之间的文档关联和查询。
    sessions: HashMap<ServerKey, Session>,
    /// 交给多个服务器、等待全部应答后合并的查询，按组号索引。
    groups: HashMap<u64, features::Group>,
    /// 最近分配的组号。
    last_group: u64,
    /// 各文档最近一次查找的结果。
    probes: HashMap<DocumentId, Probe>,
    /// 从服务器导航打开的文档及其关联决定，不随查找结果失效。
    origins: HashMap<DocumentId, NavigationOrigin>,
    /// 本窗口手动选用的项目服务器；查找还未完成的导航文档稍后按同一选择接入。
    project_starts: HashMap<ServerKey, u64>,
    /// 正在查找的文档身份，避免重复提交后台任务。
    pending: HashMap<DocumentId, Lookup>,
    /// 同一文件已由另一个窗口向服务器打开、因而未关联的文档。每次同步文档时重建。
    elsewhere: std::collections::HashSet<DocumentId>,
    /// 上一次为它查找服务器的活动文档。
    active: Option<DocumentId>,
    /// 正在改选服务器的文档。仅由一个窗口的一次查找报告失败。
    fell_back: HashMap<DocumentId, Option<u64>>,
    /// 打开问题菜单时固定的条目。
    problems: Vec<commands::Problem>,
    /// 超过菜单上限而未列出的诊断条数。
    problems_hidden: usize,
    /// 设置页中各语言服务器命令的检查结果。
    checks: settings::ServerChecks,
    /// 鼠标或光标处的语言说明。
    hover: hover::HoverState,
    /// 悬停说明、签名帮助与诊断卡片共用的说明排版缓存。
    tip: std::cell::RefCell<hover::TipLayout>,
    /// 语言提示卡片的滚动位置与选区。
    tips: tip::TipView,
    /// 当前调用的签名帮助。
    signature: signature::SignatureState,
    /// 语言服务器的补全查询及候选。
    completion: completion::CompletionState,
    /// 光标处可执行的代码操作。
    actions: actions::Actions,
    /// 诊断卡片的缓存及其位置上的代码操作。
    card: card::CardState,
    /// 正在就地重命名的符号。
    rename: Option<rename::Renaming>,
    /// 语义标记的查询和文档缓存。
    semantic: semantic::Semantic,
    /// 内联提示的请求状态。
    inlays: inlays::InlayState,
    /// 拉取诊断的请求状态和各文档的结果标识。
    pull: pull::PullState,
    /// 供符号列表、大纲与粘滞滚动共用的缓存。
    symbols: symbols::Symbols,
    /// 正在后台读取预览行的定义或引用列表。
    previews: Option<navigation::PlacePreviews>,
    /// 按插件清单检查的文档。
    manifests: manifest::Manifests,
    projects: configured::Projects,
    /// 本窗口文档诊断发生变化的递增版本，供文件树惰性缓存使用。
    diagnostics_revision: u64,
    /// 文件树中按路径汇总的 LSP 诊断缓存。
    tree_marks: tree_marks::TreeMarks,
}

impl Manager {
    /// 按顺序返回该文档查找到的服务器，第一项为主服务器。
    fn keys(&self, id: DocumentId) -> impl Iterator<Item = &ServerKey> {
        self.probes.get(&id).into_iter().flat_map(Probe::keys)
    }

    /// 返回各条命令原先查找到的服务器，复用其他服务器时仍返回原查找结果。
    fn own_keys(&self, id: DocumentId) -> impl Iterator<Item = &ServerKey> {
        self.probes.get(&id).into_iter().flat_map(Probe::own_keys)
    }

    /// 文档 `id` 是否使用服务器 `key`。
    fn uses(&self, id: DocumentId, key: &ServerKey) -> bool {
        self.keys(id).any(|k| k == key)
    }

    /// 递增本窗口诊断版本号，通知文件树惰性缓存重建。
    pub(super) fn bump_diagnostics(&mut self) {
        self.diagnostics_revision = self.diagnostics_revision.wrapping_add(1).max(1);
    }
}

impl App {
    /// 语言服务器模块是否开启，默认关闭。关闭时不查找服务器，也不给出启用提示和状态栏项。
    pub(crate) fn lsp_enabled(&self) -> bool {
        self.config.lsp_enabled.unwrap_or(false)
    }

    /// 用户是否停用了语言 `language` 的服务器（`lsp.commands` 或打开的目录所在主机的
    /// `lspCommands` 中为空列表）。
    pub(in crate::app) fn lsp_off(&self, language: &str) -> bool {
        self.lsp_commands_for(language).is_some_and(Vec::is_empty)
    }

    /// 按语言和配置查找命令，并在后台探测项目根目录。
    pub(in crate::app) fn probe_lsp(&mut self, id: DocumentId, start: bool) {
        if !self.lsp_enabled() {
            return;
        }
        let epoch = self.link.shared.lsp.borrow().project_epoch();
        self.probe_lsp_requested(id, ProbeRequest { start, epoch });
    }

    fn probe_lsp_requested(&mut self, id: DocumentId, request: ProbeRequest) {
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
            .then(|| super::plugins::program_platform(Some(path)))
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

    fn current_lsp_probe(&self, probe: &Probe) -> bool {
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
                || probe.platform == super::plugins::program_platform(Some(&probe.path)))
            && probe.launches_with(&self.config.lsp_servers)
            && probe
                .own_keys()
                .all(|key| self.lsp.projects.matches(key, &probe.path))
    }

    fn finish_lsp_lookup(&mut self, ticket: std::sync::Arc<()>, probe: Probe) {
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
    fn link_lsp_probes(&mut self) {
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
    fn fall_back_lsp(&mut self, key: &ServerKey, mut notice: Option<u64>) {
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
    fn lsp_offer_target(&self, key: &ServerKey) -> Option<DocumentId> {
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

    /// 接受启用提示，文档仍在窗口中时启动所列服务器。
    pub(in crate::app) fn enable_lsp(&mut self, key: ServerKey) {
        if let Some(id) = self.lsp_offer_target(&key) {
            self.start_project_servers(&[key], Some(id));
        }
    }

    /// 返回进程内各窗口共用的服务器进程及其状态。
    pub(super) fn lsp_hub(&self) -> Rc<RefCell<Hub>> {
        Rc::clone(&self.link.shared.lsp)
    }

    /// 返回本窗口在 [`Hub`] 中的标识。
    pub(super) fn lsp_owner(&self) -> Owner {
        self.link.key
    }

    /// 启动指定会话。运行中的会话保持原状，语言服务器模块关闭时不启动。
    fn start_lsp(&mut self, key: ServerKey, document: Option<DocumentId>) {
        self.start_lsp_servers(&[key], document);
    }

    /// 启动全部指定进程后再同步文档，避免尚未启动的命令改用上级目录的服务器。
    fn start_lsp_servers(&mut self, keys: &[ServerKey], document: Option<DocumentId>) {
        if !self.lsp_enabled() {
            return;
        }
        let project_scope = document
            .and_then(|id| self.editor.document(id)?.path.as_deref())
            .and_then(|path| self.project_for_lsp(path))
            .map(Path::to_path_buf);
        for key in keys {
            let policy = self.link.shared.lsp_policy(&self.state);
            if key.project.is_some() && !key.approved(&policy.borrow()) {
                self.offer_lsp(key.clone());
                continue;
            }
            let launch = hub::Launch {
                shell: self.format.formatter.shell().clone(),
                proxy: self.link.proxy.clone(),
                settings: configured::settings_of(&self.config.lsp_servers, key),
                project_scope: if document.is_some() {
                    project_scope.clone()
                } else {
                    self.lsp_hub()
                        .borrow()
                        .get(key)
                        .and_then(|server| server.project_scope().map(Path::to_path_buf))
                },
                initialize_timeout: self
                    .config
                    .lsp_initialize_timeout
                    .map(std::time::Duration::from_secs),
            };
            let result = (self.lsp_hub().borrow_mut()).start(key, self.lsp_owner(), launch);
            if let Err(wake) = result {
                self.lsp_failure(wake, None)
            }
        }
        self.lsp_documents_changed();
        self.request_redraw();
    }

    /// 解除文档关联并开始关闭握手。重新启动等旧进程退出后执行。
    ///
    /// 服务器由各窗口共用，使用它的其他窗口同样解除关联。
    pub(super) fn stop_lsp(&mut self, key: &ServerKey, restart: bool) {
        if restart
            && self
                .link
                .shared
                .lsp_policy(&self.state)
                .borrow()
                .is_disabled(&key.root)
        {
            return;
        }
        let start = (self.lsp_hub().borrow_mut()).stop(key, self.lsp_owner(), restart);
        if start {
            self.start_lsp(key.clone(), None);
            return;
        }
        self.receive_lsp();
        self.request_redraw();
    }

    /// 用户改了各服务器的设置（`lsp.servers`）：运行中的服务器改用新的设置；初始化选项或环境变量
    /// 变了的服务器停止，用到它的文档重新查找，按新的设置启动。
    pub(in crate::app) fn lsp_servers_changed(&mut self) {
        if !self.lsp_enabled() {
            return;
        }
        let owner = self.lsp_owner();
        let stale: Vec<ServerKey> = {
            let hub = self.lsp_hub();
            let mut hub = hub.borrow_mut();
            hub.configure(owner, |key| {
                configured::settings_of(&self.config.lsp_servers, key)
            });
            (hub.servers())
                .filter(|(key, server)| {
                    server.live_or_restarting()
                        && hub.uses(key, owner)
                        && !key.launches_with(&self.config.lsp_servers)
                })
                .map(|(key, _)| key.clone())
                .collect()
        };
        for key in stale {
            self.stop_lsp(&key, false);
        }
        let settings = &self.config.lsp_servers;
        let projects = &self.lsp.projects;
        let mut unused = std::collections::HashSet::new();
        self.lsp.probes.retain(|_, probe| {
            let keep = probe.launches_with(settings)
                && probe
                    .own_keys()
                    .all(|key| projects.matches(key, &probe.path))
                && probe.keys().all(|key| key.launches_with(settings));
            if !keep {
                unused.extend(probe.keys().cloned());
            }
            keep
        });
        for key in self.lsp.probes.values().flat_map(Probe::keys) {
            unused.remove(key);
        }
        self.close_lsp_offers(|key| unused.contains(key));
        for key in &unused {
            self.lsp_hub().borrow_mut().leave_server(key, owner);
        }
        self.lsp.pending.clear();
        let ids: Vec<_> = self.editor.documents.iter().map(|doc| doc.id).collect();
        for id in ids {
            self.probe_lsp(id, false);
        }
        self.sync_lsp_documents();
    }

    /// 清除各文档的查找结果，之后的查找重新判断是否启动或询问。
    #[cfg(all(test, unix))]
    pub(in crate::app) fn forget_lsp_probes(&mut self) {
        self.lsp.probes.clear();
    }

    /// 把服务器给出的文件 URI 换算为本程序的路径，按当前文档所在的主机（没有当前文档时按打开的
    /// 目录）换算：跳转等请求都由当前文档发起。
    pub(super) fn lsp_uri_path(&self, uri: &str) -> Option<PathBuf> {
        let active = self.editor.active().and_then(|doc| doc.path.as_deref());
        let reference = active
            .or(self.editor.root())
            .unwrap_or(std::path::Path::new("/"));
        winc_editor::shell::lsp_path(reference, uri)
    }

    /// 是否有服务器在运行或进行关闭握手。
    pub(crate) fn lsp_running(&self) -> bool {
        self.link.shared.lsp.borrow().running()
    }

    /// 窗口关闭时解除全部文档关联，不再使用各服务器；其他窗口仍在使用的服务器继续运行。
    pub(crate) fn leave_lsp(&mut self) {
        self.lsp_hub().borrow_mut().leave(self.lsp_owner());
        let sessions = std::mem::take(&mut self.lsp.sessions);
        self.lsp.groups.clear();
        self.lsp.origins.clear();
        self.lsp.project_starts.clear();
        for (id, _) in sessions.into_values().flat_map(|session| session.documents) {
            if let Some(doc) = self.editor.document_mut(id) {
                doc.detach_all_lsp();
            }
            self.forget_lsp_features(id);
        }
        self.close_lsp_problems();
    }

    /// 关闭全部服务器，包括其他窗口使用的。事件循环继续处理各进程的退出事件。
    pub(crate) fn stop_all_lsp(&mut self) {
        if !self.lsp_running() {
            return;
        }
        (self.lsp_hub().borrow_mut()).stop_all(self.lsp_owner());
        self.receive_lsp();
        self.request_redraw();
    }

    /// 在读取完成时查找该文档的服务器。
    pub(in crate::app) fn lsp_opened(&mut self, id: DocumentId) {
        if self.link.proxy.is_some() || self.lsp_running() {
            self.probe_lsp(id, false);
        }
    }

    /// 另存到其他路径时清除原文件的导航来源。
    pub(in crate::app) fn forget_saved_lsp_origin(&mut self, id: DocumentId) -> bool {
        if self.lsp.origins.is_empty() && self.lsp.probes.is_empty() {
            return false;
        }
        let path = self.editor.document(id).and_then(|doc| doc.path.as_ref());
        let origin_changed = self
            .lsp
            .origins
            .get(&id)
            .is_some_and(|p| Some(&p.path) != path);
        let installed = self
            .lsp
            .probes
            .get(&id)
            .is_some_and(|p| p.navigated && Some(&p.path) != path);
        if origin_changed {
            self.lsp.origins.remove(&id);
        }
        if installed {
            self.lsp.probes.remove(&id);
        }
        origin_changed || installed
    }

    /// 文件更名或关闭后更新关联，有进程时重新查找服务器。
    pub(in crate::app) fn lsp_documents_changed(&mut self) {
        self.redecide_manifests();
        if self.plugins_enabled() {
            let ids: Vec<_> = self.editor.documents.iter().map(|doc| doc.id).collect();
            for id in ids {
                self.editor.refresh_file_association(id);
            }
        }
        self.lsp.probes.retain(|id, probe| {
            self.editor
                .document(*id)
                .is_some_and(|doc| !probe.navigated || doc.path.as_ref() == Some(&probe.path))
        });
        self.lsp
            .pending
            .retain(|id, _| self.editor.index_of(*id).is_some());
        if !self.lsp.origins.is_empty() {
            self.lsp.origins.retain(|id, origin| {
                self.editor
                    .document(*id)
                    .is_some_and(|doc| doc.path.as_ref() == Some(&origin.path))
            });
        }
        self.lsp.trim_project_starts();
        if !self.lsp_running() {
            return;
        }
        self.sync_lsp_documents();
        let ids: Vec<_> = self.editor.documents.iter().map(|doc| doc.id).collect();
        for id in ids {
            self.probe_lsp(id, false);
        }
    }

    /// 绘制前同步正在编辑的文档。其余文档在后台读取和批量修改完成时同步。
    pub(in crate::app) fn track_lsp(&mut self) {
        let active = self.editor.active().map(|doc| doc.id);
        let changed = std::mem::replace(&mut self.lsp.active, active) != active;
        let Some(id) = active else { return };
        let hub = self.lsp_hub();
        let running = hub.borrow().running();
        if changed || running {
            self.lsp_opened(id);
        }
        if !running {
            return;
        }
        let Some(probe) = self.lsp.probes.get(&id) else {
            return;
        };
        let Some(doc) = self.editor.active_mut() else {
            return;
        };
        // 文档已更名或换了语言：解除与各服务器的关联，之后按新的查找结果重新关联。
        if doc.path.as_ref() != Some(&probe.path)
            || doc.highlighter.language().id != probe.language
            || !doc.supports_lsp()
        {
            let mut hub = hub.borrow_mut();
            let mut detached = false;
            for (key, session) in &mut self.lsp.sessions {
                let Some(sent) = session.documents.remove(&id) else {
                    continue;
                };
                doc.detach_lsp(sent.server);
                let requests = session.requests.extract_if(|_, pending| pending.doc == id);
                for (_, pending) in requests {
                    hub.cancel(key, pending.id);
                    if let Some(group) = pending.group {
                        self.lsp.groups.remove(&group);
                    }
                }
                hub.close(key, &sent.uri, self.link.key);
                detached = true;
            }
            drop(hub);
            if detached {
                self.forget_lsp_features(id);
            }
            return;
        }
        let hub = hub.borrow();
        let mut unsynced = false;
        for key in probe.keys() {
            let Some(client) = (hub.get(key))
                .filter(|s| s.live() && s.caps.is_some())
                .and_then(|s| s.client.as_ref())
            else {
                continue;
            };
            let sent = (self.lsp.sessions.get_mut(key))
                .and_then(|session| session.documents.get_mut(&id))
                .filter(|sent| doc.lsp_attached_to(sent.server));
            match sent {
                // 临时编辑（就地重命名）的修改不发给服务器，结束时连同撤回一并发送。
                Some(sent) if doc.revision != sent.revision && !doc.in_provisional() => {
                    send_changes(client, doc, sent);
                }
                Some(_) => {}
                None => {
                    unsynced |= (!probe.navigated || !doc.in_provisional())
                        && !self.lsp.elsewhere.contains(&id);
                }
            }
        }
        drop(hub);
        if unsynced {
            self.sync_lsp_documents();
        }
    }

    /// 关联已读取的文档，解除已关闭、更名或更换语言的文档与服务器的关联。
    pub(in crate::app) fn sync_lsp_documents(&mut self) {
        let hub = self.lsp_hub();
        if !hub.borrow().running() {
            self.lsp.elsewhere.clear();
            return;
        }
        self.link_lsp_probes();
        let mut hub = hub.borrow_mut();
        let owner = self.link.key;
        let mut elsewhere = std::collections::HashSet::new();
        let mut detached = Vec::new();
        let probes = &self.lsp.probes;
        let policy = self.link.shared.lsp_policy(&self.state).borrow();
        let host = self.workspace_host();
        let host = host.as_ref().map(winc_backend::Target::as_str);
        let config = &self.config;
        let contributions = self.plugins.as_ref().map(|plugins| plugins.contributions());
        let command = |probe: &Probe| {
            super::plugins::effective_lsp_commands(
                config,
                host,
                contributions,
                probe.language,
                Some(&probe.path),
            )
        };
        let folder = self.editor.root().map(PathBuf::from);
        let keys: Vec<_> = (hub.servers())
            .filter(|(_, server)| server.live() && server.caps.is_some())
            .map(|(key, server)| (key.clone(), server.wake, server.caps.clone()))
            .collect();
        for (key, wake, caps) in keys {
            let Some(caps) = caps else { continue };
            let belongs = |doc: &Document| {
                let Some(probe) = probes.get(&doc.id) else {
                    return false;
                };
                probe.keys().any(|k| *k == key)
                    && !probe
                        .project_root()
                        .is_some_and(|root| policy.is_disabled(root))
                    && doc.path.as_ref() == Some(&probe.path)
                    && doc.highlighter.language().id == probe.language
                    && probe.configured.as_ref() == command(probe)
                    && probe.plugin
                        == (config.lsp_command(probe.language, host).is_none()
                            && contributions
                                .and_then(|active| {
                                    active.lsp_tool(probe.language, Some(&probe.path))
                                })
                                .is_some())
                    && (!probe.plugin
                        || probe.platform == super::plugins::program_platform(Some(&probe.path)))
                    && probe.folder == folder
                    && doc.supports_lsp()
            };
            if self.editor.documents.iter().any(&belongs) {
                hub.join(&key, owner);
            }
            let session = self.lsp.sessions.entry(key.clone()).or_default();
            let removed: Vec<_> = (session.documents)
                .extract_if(|id, _| !self.editor.document(*id).is_some_and(belongs))
                .collect();
            for (id, sent) in removed {
                detached.push(id);
                let requests = session.requests.extract_if(|_, pending| pending.doc == id);
                for (_, pending) in requests {
                    hub.cancel(&key, pending.id);
                    if let Some(group) = pending.group {
                        self.lsp.groups.remove(&group);
                    }
                }
                hub.close(&key, &sent.uri, owner);
                if let Some(doc) = self.editor.document_mut(id) {
                    doc.detach_lsp(sent.server);
                }
            }
            for doc in self.editor.documents.iter_mut().filter(|doc| belongs(doc)) {
                if let Some(sent) = session.documents.get_mut(&doc.id)
                    && doc.lsp_attached_to(sent.server)
                {
                    if doc.revision != sent.revision
                        && !doc.in_provisional()
                        && let Some(client) = hub.get(&key).and_then(|s| s.client.as_ref())
                    {
                        send_changes(client, doc, sent);
                    }
                    continue;
                }
                if doc.in_provisional() && probes[&doc.id].navigated {
                    continue;
                }
                let Some(path) = &doc.path else { continue };
                let Some(uri) = winc_editor::shell::lsp_uri(path) else {
                    continue;
                };
                if hub.owner(&key, &uri).is_some_and(|o| o != (owner, doc.id)) {
                    elsewhere.insert(doc.id);
                    continue;
                }
                let language =
                    winc_lsp::language_id(doc.highlighter.language().id, path).to_owned();
                if let Some(text) = doc.attach_lsp(wake, caps.encoding, caps.sync.change) {
                    // 新接入的服务器同样要提供内联提示：作废按此前的服务器记下的请求。
                    self.lsp.inlays.forget(doc.id);
                    hub.open(&key, (owner, doc.id), uri.clone(), language, text);
                    if caps.interactive.diagnostic.is_some() {
                        self.lsp.pull.opened(wake, doc.id, doc.revision);
                    }
                    let sent = Sent {
                        uri,
                        server: wake,
                        version: 1,
                        synced: caps.sync.change != winc_lsp::SyncKind::None,
                        revision: doc.revision,
                        diagnostic_version: None,
                        counts: (0, 0),
                        pulled: (0, 0),
                    };
                    session.documents.insert(doc.id, sent);
                }
            }
        }
        drop(hub);
        drop(policy);
        self.lsp.elsewhere = elsewhere;
        if !detached.is_empty() {
            self.lsp.bump_diagnostics();
        }
        for id in detached {
            self.forget_lsp_features(id);
        }
    }

    /// 在保存通知之前同步该文档已捕获的改动，再通知各服务器。诊断依赖其他文件的服务器随后
    /// 重新拉取其他文档的诊断。
    pub(in crate::app) fn lsp_saved(&mut self, id: DocumentId) {
        self.manifest_saved(id);
        if !self.lsp_running() {
            return;
        }
        self.sync_lsp_documents();
        let Some(doc) = self.editor.document(id) else {
            return;
        };
        let hub = self.link.shared.lsp.borrow();
        for key in self.lsp.keys(id) {
            let Some(server) = hub.get(key) else { continue };
            let sent = (self.lsp.sessions.get(key)).and_then(|s| s.documents.get(&id));
            if let (Some(client), Some(sent)) = (&server.client, sent) {
                let text = (server.caps.as_ref())
                    .and_then(|caps| caps.sync.save)
                    .filter(|include| *include)
                    .and_then(|_| doc.text().rope().cloned());
                client.did_save(sent.uri.clone(), text);
            }
        }
        drop(hub);
        self.lsp_pull_after_save(id);
    }

    /// 取出各服务器的协议事件并处理交给本窗口的部分；`wake` 为空时处理全部服务器。
    pub(in crate::app) fn poll_lsp(&mut self, wake: Option<u64>) {
        let hub = self.lsp_hub();
        if hub.borrow().running() {
            hub.borrow_mut().drain(wake);
        }
        self.receive_lsp();
    }

    /// 处理交给本窗口的服务器事件。文档只采用与当前版本相符的诊断。
    pub(crate) fn receive_lsp(&mut self) {
        let hub = self.lsp_hub();
        let mail = hub.borrow_mut().take(self.lsp_owner());
        if mail.is_empty() {
            return;
        }
        let mut redraw = false;
        let mut responses = Vec::new();
        let mut edits = Vec::new();
        let mut shows = Vec::new();
        let mut detached = Vec::new();
        let mut failed = Vec::new();
        let mut notices = Vec::new();
        let mut exited = false;
        let visible: Vec<_> = self
            .editor
            .panes
            .others
            .iter()
            .filter_map(|pane| pane.active)
            .chain(self.editor.active().map(|doc| doc.id))
            .collect();
        let active = self.editor.active().map(|doc| doc.id);
        for delivery in mail {
            match delivery {
                Delivery::Changed(key) => {
                    redraw |= active.is_some_and(|id| self.lsp.uses(id, &key));
                }
                Delivery::Detached { key, restart } => {
                    exited = true;
                    redraw |= active.is_some_and(|id| self.lsp.uses(id, &key));
                    self.lsp.server_stopped(&key, restart);
                    if let Some(server) = hub.borrow().get(&key)
                        && server.failed_start.is_some()
                    {
                        failed.push((key.clone(), server.wake));
                    }
                    let Some(session) = self.lsp.sessions.remove(&key) else {
                        continue;
                    };
                    // 合并的请求不再等待此服务器的应答。
                    let gathered = session.requests.into_values().filter(|p| p.group.is_some());
                    for pending in gathered {
                        responses.push((key.clone(), 0, pending, Err(RequestError::Closed)));
                    }
                    for (id, sent) in session.documents {
                        redraw |= visible.contains(&id);
                        detached.push(id);
                        if let Some(doc) = self.editor.document_mut(id) {
                            doc.detach_lsp(sent.server);
                        }
                    }
                }
                Delivery::Diagnostics(key, diagnostics) => {
                    let session = self.lsp.sessions.entry(key.clone()).or_default();
                    let (id, keep) = take_diagnostics(session, &mut self.editor, &diagnostics);
                    if id.is_some() {
                        self.lsp.bump_diagnostics();
                        redraw = true;
                    }
                    if keep {
                        let mut hub = hub.borrow_mut();
                        if let Some(server) = hub.get_mut(&key) {
                            server
                                .diagnostics
                                .insert(diagnostics.uri.clone(), diagnostics);
                            hub.bump_diagnostics();
                            redraw = true;
                        }
                    }
                }
                Delivery::Response {
                    key,
                    wake,
                    id,
                    uri,
                    revision,
                    result,
                } => {
                    let Some(session) = self.lsp.sessions.get_mut(&key) else {
                        continue;
                    };
                    let lane = (session.requests.iter())
                        .find_map(|(&lane, pending)| (pending.id == id).then_some(lane));
                    let Some(pending) = lane.and_then(|lane| session.requests.remove(&lane)) else {
                        continue;
                    };
                    let current = hub.borrow().get(&key).is_some_and(Server::live)
                        && revision == pending.revision
                        && (session.documents.get(&pending.doc)).is_some_and(|s| s.uri == uri);
                    // 合并的请求中失效的一份按失败计入，其余份仍可合并。
                    let result = if current {
                        result
                    } else if pending.group.is_some() {
                        Err(RequestError::Closed)
                    } else {
                        continue;
                    };
                    responses.push((key, wake, pending, result));
                }
                Delivery::ApplyEdit { wake, ticket, edit } => edits.push((wake, ticket, edit)),
                Delivery::ShowDocument { wake, id, request } => shows.push((wake, id, request)),
                Delivery::SemanticRefresh(key) => {
                    let docs: Vec<_> = (self.lsp.sessions.get(&key))
                        .map(|session| session.documents.keys().copied().collect())
                        .unwrap_or_default();
                    self.refresh_semantic(&docs);
                }
                Delivery::InlayRefresh(key) => {
                    let docs: Vec<_> = (self.lsp.sessions.get(&key))
                        .map(|session| session.documents.keys().copied().collect())
                        .unwrap_or_default();
                    self.refresh_lsp_inlays(&docs);
                }
                Delivery::DiagnosticRefresh(key) => self.refresh_lsp_pulls(&key),
                Delivery::Failed(wake) => notices.push(wake),
            }
        }
        if !detached.is_empty() || exited {
            self.lsp.bump_diagnostics();
            redraw = true;
        }
        for id in detached {
            self.forget_lsp_features(id);
        }
        for (key, wake) in failed {
            let notice = notices
                .iter()
                .position(|&w| w == wake)
                .map(|i| notices.swap_remove(i));
            self.fall_back_lsp(&key, notice);
        }
        for wake in notices {
            self.lsp_failure(wake, None);
        }
        if exited {
            self.close_lsp_problems();
        }
        // 服务器发起的编辑先于同步处理：尚未发送的修改说明编辑依据的是旧文本，据此拒绝。
        for (wake, ticket, edit) in edits {
            self.apply_lsp_workspace(wake, edit, workspace::AfterEdit::Reply(ticket));
        }
        self.sync_lsp_documents();
        for (key, wake, pending, result) in responses {
            self.lsp_answered(key, wake, pending, result);
        }
        for (wake, id, request) in shows {
            self.lsp_show_document(wake, id, request);
        }
        if redraw {
            self.request_redraw();
        }
    }
}

/// 采用未早于已接受诊断版本的诊断，返回诊断已更新的已打开文档，以及诊断是否应进入问题缓存。
///
/// 乱序到达的旧诊断版本，或文档在已发送版本之后已经修改的诊断整条忽略。部分接收 `didChange` 的
/// 服务器（如开启 `updateOnInsert` 的 `bacon-ls`）在 `publishDiagnostics` 中仍使用自身维护的单调
/// 计数，因此不要求与客户端文档版本号相等。
fn take_diagnostics(
    session: &mut Session,
    editor: &mut winc_editor::Editor,
    diagnostics: &Diagnostics,
) -> (Option<DocumentId>, bool) {
    let Some((&id, sent)) = (session.documents.iter_mut()).find(|(_, s)| s.uri == diagnostics.uri)
    else {
        return (None, true);
    };
    if matches!(
        (sent.diagnostic_version, diagnostics.version),
        (Some(last), Some(v)) if v < last
    ) {
        return (None, false);
    }
    let Some(doc) = editor.document_mut(id) else {
        return (None, true);
    };
    if !doc.set_lsp_diagnostics(sent.server, sent.revision, diagnostics.items.clone()) {
        return (None, false);
    }
    if let Some(version) = diagnostics.version {
        sent.diagnostic_version = Some(version);
    }
    sent.counts = counts(&diagnostics.items);
    (Some(id), true)
}

/// 按进度通知更新活动任务，最近更新的任务移到末尾。
fn track_progress(
    tasks: &mut Vec<(ProgressToken, String, Option<u32>)>,
    progress: winc_lsp::Progress,
) {
    let token = progress.token;
    let i = tasks.iter().position(|entry| entry.0 == token);
    match progress.value {
        ProgressValue::Begin {
            title, percentage, ..
        } => {
            if let Some(i) = i {
                tasks.remove(i);
            }
            tasks.push((token, title, percentage));
        }
        ProgressValue::Report { percentage, .. } => {
            if let Some(i) = i {
                let mut entry = tasks.remove(i);
                if percentage.is_some() {
                    entry.2 = percentage;
                }
                tasks.push(entry);
            }
        }
        ProgressValue::End { .. } => {
            if let Some(i) = i {
                tasks.remove(i);
            }
        }
    }
}

/// 保留最近的协议日志条数（条，100）。
///
/// 日志窗口需要保留运行问题的上下文，限制条数避免反复输出时持续堆积。
const LOG_LINES: usize = 100;

/// 统计一批诊断中的错误与警告，供状态栏直接读取。
fn counts(items: &[winc_lsp::Diagnostic]) -> (usize, usize) {
    items
        .iter()
        .fold((0, 0), |(errors, warnings), item| match item.severity {
            Some(winc_lsp::Severity::Error) => (errors + 1, warnings),
            Some(winc_lsp::Severity::Warning) => (errors, warnings + 1),
            _ => (errors, warnings),
        })
}

/// 发送一组编辑，并记住与协议版本对应的编辑器版本。
fn send_changes(client: &Client, doc: &mut Document, sent: &mut Sent) {
    if let Some(changes) = doc.drain_lsp_changes(sent.server) {
        if matches!(&changes, winc_lsp::DocumentChanges::Full(_))
            && (sent.counts, sent.pulled) != ((0, 0), (0, 0))
            && doc.lsp_diagnostics(0..usize::MAX).next().is_none()
        {
            (sent.counts, sent.pulled) = ((0, 0), (0, 0));
        }
        sent.version = sent.version.saturating_add(1);
        client.did_change(sent.uri.clone(), sent.version, changes);
    }
    sent.revision = doc.revision;
}

/// 查找项目根目录时访问文件的方式：经 `winc_backend::fs`，本机、WSL 发行版和远端主机上的项目
/// 都可以查找。
const ROOT_FS: winc_lsp::RootFs = winc_lsp::RootFs {
    exists: |path| winc_backend::fs::exists(path),
    read: |path, limit| {
        let small = winc_backend::fs::metadata(path).is_ok_and(|meta| meta.len <= limit);
        small
            .then(|| winc_backend::fs::read_to_string(path).ok())
            .flatten()
    },
};

/// 返回用户主目录 `home` 的各种写法：原样的，以及解析符号链接后不同于它的真实路径。
///
/// 文档路径可能沿用符号链接的写法，也可能是真实路径，两种都要能识别为主目录。会访问磁盘，
/// 应在后台线程调用。
fn home_spellings(home: Option<PathBuf>) -> Vec<PathBuf> {
    let Some(home) = home else {
        return Vec::new();
    };
    let real = winc_config::files::canonicalize(&home).ok();
    let real = real.filter(|real| *real != home);
    std::iter::once(home).chain(real).collect()
}

/// 需要回到界面线程处理的语言服务器后台结果。
#[derive(Debug)]
pub enum Background {
    /// 文档的服务器查找结果。
    Probe(std::sync::Arc<()>, Probe),
    /// 后台读到的项目服务器选项和配置问题。
    Project(configured::Loaded),
    /// 设置页中一条服务器命令的检查结果。
    Checked(settings::Checked),
    /// 后台读取完毕的工作区编辑。
    Workspace(workspace::WorkspaceResult),
    /// 已从协议列换算为字符列的语义标记。
    Semantic(semantic::SemanticResult),
    /// 插件清单文档的检查结果。
    Manifest(manifest::ManifestResult),
}

#[cfg(all(test, unix))]
mod tests;
