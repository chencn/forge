//! 用户为各语言服务器写的设置（`lsp.servers`），按服务器的程序名取用：初始化选项和环境变量在
//! 启动时交给服务器，改变后重新启动；设置在运行中查询，改变后通知服务器。

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use sha2::{Digest, Sha256};

use winc_backend::fs::Metadata;
use winc_config::{ConfigProblem, Json, LspOptionsError, LspServer, project_config_path};

use super::*;

/// 各服务器的设置，键是程序名（见 [`server_name`]）。
pub(super) type Servers = BTreeMap<String, LspServer>;

/// 仅保留打开目录的服务器配置和正在等待首次读取的文档。
#[derive(Default)]
pub(super) struct Projects {
    folders: HashMap<PathBuf, Project>,
}

/// 项目文件的状态，尚未核实和已确认不存在时分别处理。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::app) enum ProjectStamp {
    #[default]
    Unknown,
    Missing,
    File(Metadata),
}

impl ProjectStamp {
    pub(in crate::app) fn read(root: &Path) -> Self {
        match winc_backend::fs::metadata(project_config_path(root)) {
            Ok(info) => Self::File(info),
            Err(e) if winc_backend::fs::is_absent(&e) => Self::Missing,
            Err(_) => Self::Unknown,
        }
    }
}

/// 单个工作区目录的配置、读取状态以及等待查找服务器的文档。
#[derive(Default)]
struct Project {
    read: Option<Arc<()>>,
    stamp: ProjectStamp,
    recheck: bool,
    early_remote: bool,
    options: Option<ProjectServers>,
    select: BTreeMap<String, String>,
    waiting: HashMap<DocumentId, WaitingProbe>,
}

/// 读取项目期间等候的查找只适用于当时的文档路径和语言。
struct WaitingProbe {
    path: PathBuf,
    language: &'static str,
    request: ProbeRequest,
}

/// 项目服务器表的一次有效读取；结构无效的单条记录保留上次有效值。
#[derive(Debug, Default)]
pub(in crate::app) struct ProjectLspUpdate {
    servers: Servers,
    select: BTreeMap<String, String>,
    invalid: Vec<String>,
    invalid_choices: Vec<String>,
}

impl ProjectLspUpdate {
    pub(in crate::app) fn checked(
        mut servers: Servers,
        select: BTreeMap<String, String>,
        problems: &[ConfigProblem],
    ) -> Option<Self> {
        let mut invalid = Vec::new();
        let mut invalid_choices = Vec::new();
        for error in problems
            .iter()
            .filter_map(|problem| problem.lsp_options_error.as_ref())
        {
            match error {
                LspOptionsError::Section => return None,
                LspOptionsError::Server(server) => {
                    servers.remove(server);
                    invalid.push(server.clone());
                }
                LspOptionsError::Selection(language) => invalid_choices.push(language.clone()),
            }
        }
        Some(Self {
            servers,
            select,
            invalid,
            invalid_choices,
        })
    }
}

/// 后台核对项目文件的结果，文件未变时省略配置内容。
#[derive(Debug)]
pub struct Loaded {
    root: PathBuf,
    ticket: Arc<()>,
    stamp: ProjectStamp,
    options: Option<ProjectLspUpdate>,
    problems: Option<Vec<ConfigProblem>>,
}

/// 递归合并对象，其他值由项目配置替换。
fn merge(base: &mut Json, value: &Json) {
    if let (Json::Object(fields), Json::Object(values)) = (&mut *base, value) {
        for (key, value) in values {
            merge(fields.entry(key.clone()).or_insert(Json::Null), value);
        }
    } else {
        base.clone_from(value);
    }
}

/// 按程序名索引的项目服务器选项。
pub(super) type ProjectServers = BTreeMap<String, Arc<ProjectOptions>>;

/// 与启用记录绑定的项目选项，运行中的服务器只使用已确认的版本。
#[derive(Debug)]
pub(crate) struct ProjectOptions {
    /// 提供选项的工作区目录，不一定等于服务器的项目根目录。
    source: PathBuf,
    pub(super) digest: String,
    settings: Option<Json>,
    initialization: Option<Json>,
}

impl PartialEq for ProjectOptions {
    fn eq(&self, other: &Self) -> bool {
        self.source == other.source && self.digest == other.digest
    }
}

impl Eq for ProjectOptions {}

impl std::hash::Hash for ProjectOptions {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.source.hash(state);
        self.digest.hash(state);
    }
}

/// 为指定了项目选项的服务器分别计算启用记录所用的摘要。
fn project_servers(source: &Path, options: Servers) -> ProjectServers {
    options
        .into_iter()
        .filter_map(|(name, server)| {
            let settings = server.settings;
            let initialization = server.initialization_options;
            if settings.is_none() && initialization.is_none() {
                return None;
            }
            // 对象按字段名排序，缺失的字段与显式的 null 分开编码。
            let fields = [
                settings.as_ref().map(|v| ("settings", v.clone())),
                initialization
                    .as_ref()
                    .map(|v| ("initializationOptions", v.clone())),
            ];
            let json = Json::object(fields.into_iter().flatten()).compact();
            let digest = format!("{:x}", Sha256::digest(json.as_bytes()));
            Some((
                name,
                Arc::new(ProjectOptions {
                    source: source.to_owned(),
                    digest,
                    settings,
                    initialization,
                }),
            ))
        })
        .collect()
}

/// 将项目选项合入用户选项并序列化。
fn combined(user: Option<&Json>, project: Option<&Json>) -> Option<String> {
    let Some(project) = project else {
        return user.map(Json::compact);
    };
    let mut value = user.cloned().unwrap_or(Json::Null);
    merge(&mut value, project);
    Some(value.compact())
}

impl Projects {
    fn project(&self, path: &Path) -> Option<&Project> {
        path.ancestors().find_map(|dir| self.folders.get(dir))
    }

    /// 取包含文件的最深工作区目录的服务器选项。
    pub(super) fn for_path(&self, path: &Path) -> Option<&ProjectServers> {
        self.project(path)?.options.as_ref()
    }

    pub(super) fn selected(&self, path: &Path, language: &str) -> Option<&String> {
        self.project(path)?.select.get(language)
    }

    pub(super) fn automatic(&self, probe: &Probe) -> bool {
        probe.configured.is_none() && self.selected(&probe.path, probe.language).is_none()
    }

    /// 判断查找时使用的项目选项是否仍适用于该文件。
    pub(super) fn matches(&self, key: &ServerKey, path: &Path) -> bool {
        let options = self
            .for_path(path)
            .and_then(|servers| servers.get(&server_name(&key.program)));
        key.project.as_ref() == options
    }
}

impl App {
    /// 移除已关闭目录的项目配置，只重新查找这些目录下文档的服务器。
    pub(in crate::app) fn prune_lsp_projects(&mut self) {
        let ws = self.editor.workspace.as_ref();
        let mut removed = Vec::new();
        self.lsp.projects.folders.retain(|root, project| {
            if !ws.is_some_and(|ws| ws.folders().any(|folder| folder == root)) {
                removed.push(root.clone());
                return false;
            }
            project
                .waiting
                .retain(|id, _| self.editor.document(*id).is_some());
            true
        });
        if ws.is_some() && !removed.is_empty() {
            let ids = self
                .editor
                .documents
                .iter()
                .filter_map(|doc| {
                    let path = doc.path.as_ref()?;
                    removed
                        .iter()
                        .any(|root| path.starts_with(root))
                        .then_some(doc.id)
                })
                .collect();
            self.reprobe_lsp_documents(ids);
        }
    }

    /// 包含文件的最深工作区目录，供项目配置读取和回执校验共用。
    pub(super) fn project_for_lsp(&self, path: &Path) -> Option<&Path> {
        self.editor
            .workspace
            .as_ref()?
            .folders()
            .filter(|folder| path.starts_with(folder))
            .max_by_key(|folder| folder.components().count())
    }

    /// 首次查找服务器前等待读取项目配置，多个文档共用一次读取。
    pub(super) fn wait_for_project(
        &mut self,
        root: PathBuf,
        id: DocumentId,
        path: PathBuf,
        language: &'static str,
        request: ProbeRequest,
    ) {
        let first = !self.lsp.projects.folders.contains_key(&root);
        let project = self.lsp.projects.folders.entry(root.clone()).or_default();
        if request.start
            || project
                .waiting
                .get(&id)
                .is_none_or(|old| old.path != path || old.language != language)
        {
            project.waiting.insert(
                id,
                WaitingProbe {
                    path,
                    language,
                    request,
                },
            );
        }
        if first && winc_backend::is_remote(&root) {
            project.early_remote = true;
            self.read_remote_project(&root);
        } else if first || (request.start && project.read.is_none()) {
            self.read_lsp_project(root, None);
        }
    }

    /// 该目录是否尚未取得项目配置。
    pub(super) fn needs_project(&self, root: &Path) -> bool {
        self.lsp
            .projects
            .folders
            .get(root)
            .is_none_or(|p| p.options.is_none())
    }

    /// 只核对收到通知的项目文件，重新扫描时先按文件信息排除未变的目录。
    pub(in crate::app) fn lsp_projects_changed(&mut self, rescan: bool, paths: &[PathBuf]) {
        let mut roots = Vec::new();
        for (root, project) in &mut self.lsp.projects.folders {
            if !rescan
                && !paths.iter().any(|path| {
                    path.ends_with(".winc/config.json")
                        && path.parent().and_then(Path::parent) == Some(root)
                })
            {
                continue;
            }
            if self.disk.saves.running.iter().any(|id| {
                self.editor
                    .document(*id)
                    .and_then(|doc| doc.path.as_deref())
                    .is_some_and(|path| {
                        path.ends_with(".winc/config.json")
                            && path.parent().and_then(Path::parent) == Some(root)
                    })
            }) {
                continue;
            }
            if project.read.is_some() {
                project.recheck = true;
            } else {
                roots.push(root.clone());
            }
        }
        for root in roots {
            self.read_lsp_project(root, None);
        }
    }

    /// 工作区登记前已由文档发起的远端读取供首次登记复用。
    pub(in crate::app) fn take_early_remote_read(&mut self, root: &Path) -> bool {
        self.lsp
            .projects
            .folders
            .get_mut(root)
            .is_some_and(|project| std::mem::take(&mut project.early_remote))
    }

    /// 共用排除规则读取的配置，用同一目录的读取标识丢弃过期结果。
    pub(in crate::app) fn begin_lsp_project(&mut self, root: &Path) -> Arc<()> {
        let ticket = Arc::new(());
        let project = self
            .lsp
            .projects
            .folders
            .entry(root.to_owned())
            .or_default();
        project.read = Some(ticket.clone());
        project.recheck = false;
        ticket
    }

    /// 本机排除规则已有配置时只在后台取得文件信息，供后续监视通知比对。
    pub(in crate::app) fn read_lsp_project(
        &mut self,
        root: PathBuf,
        shared: Option<(std::time::SystemTime, ProjectLspUpdate)>,
    ) {
        let ticket = self.begin_lsp_project(&root);
        let project = &self.lsp.projects.folders[&root];
        let known = project.stamp;
        let remote = winc_backend::is_remote(&root);
        let work = move || {
            let mut stamp = ProjectStamp::read(&root);
            let (options, problems) = if let Some((started, update)) = shared {
                // 读取后又写入的文件不能用新时间标记旧内容。
                let started = started.into();
                stamp = match stamp {
                    ProjectStamp::File(info) if info.modified.is_none_or(|t| t <= started) => stamp,
                    _ => ProjectStamp::Unknown,
                };
                (Some(update), None)
            } else if known == stamp && stamp != ProjectStamp::Unknown {
                (None, None)
            } else if stamp == ProjectStamp::Missing {
                (Some(ProjectLspUpdate::default()), Some(Vec::new()))
            } else {
                match winc_config::Config::load_project(&root) {
                    Some((config, problems)) => {
                        let options = config.and_then(|config| {
                            ProjectLspUpdate::checked(
                                config.lsp_servers,
                                config.lsp_select,
                                &problems,
                            )
                        });
                        (options, Some(problems))
                    }
                    None => {
                        stamp = ProjectStamp::Missing;
                        (Some(ProjectLspUpdate::default()), Some(Vec::new()))
                    }
                }
            };
            Loaded {
                root,
                ticket,
                stamp,
                options,
                problems,
            }
        };
        if let Some(proxy) = self.link.proxy.clone() {
            let send = move || {
                let _ = proxy.send_event(UserEvent::LspTask(Box::new(Background::Project(work()))));
            };
            if remote {
                winc_editor::background::spawn_blocking(send);
            } else {
                winc_editor::background::spawn(send);
            }
        } else {
            self.lsp_project_loaded(work());
        }
    }

    pub(super) fn lsp_project_loaded(&mut self, loaded: Loaded) {
        let Loaded {
            root,
            ticket,
            stamp,
            options,
            problems,
        } = loaded;
        if self.accept_lsp_project(&root, &ticket, stamp, options)
            && let Some(problems) = problems
        {
            self.project_problems(&root, &problems);
        }
    }

    /// 只接收最近一次读取的结果，唤醒等待文档并更新受影响的服务器。
    pub(in crate::app) fn accept_lsp_project(
        &mut self,
        root: &Path,
        ticket: &Arc<()>,
        stamp: ProjectStamp,
        options: Option<ProjectLspUpdate>,
    ) -> bool {
        let Some(project) = self.lsp.projects.folders.get_mut(root) else {
            return false;
        };
        if !project
            .read
            .as_ref()
            .is_some_and(|read| Arc::ptr_eq(ticket, read))
        {
            return false;
        }
        project.read = None;
        let recheck = std::mem::take(&mut project.recheck);
        if let Some(mut update) = options {
            // 只缓存已采用的配置；取得文件信息不代表内容已成功读取。
            project.stamp = stamp;
            let mut options = project_servers(root, update.servers);
            for name in update.invalid {
                if let Some(previous) = project.options.as_ref().and_then(|old| old.get(&name)) {
                    options.insert(name, Arc::clone(previous));
                }
            }
            for language in update.invalid_choices {
                if let Some(previous) = project.select.get(&language) {
                    update.select.insert(language, previous.clone());
                }
            }
            let changed =
                project.options.as_ref() != Some(&options) || project.select != update.select;
            let old_select = std::mem::replace(&mut project.select, update.select);
            let previous = project.options.replace(options);
            let mut waiting = std::mem::take(&mut project.waiting);
            waiting.retain(|id, pending| {
                self.editor.document(*id).is_some_and(|doc| {
                    doc.path.as_ref() == Some(&pending.path)
                        && doc.highlighter.language().id == pending.language
                        && self.project_for_lsp(&pending.path) == Some(root)
                })
            });
            if changed && let Some(previous) = &previous {
                self.retire_stale_project_servers(root, previous);
            }
            if changed && (!self.lsp.probes.is_empty() || !self.lsp.pending.is_empty()) {
                let ids = self
                    .editor
                    .documents
                    .iter()
                    .filter_map(|doc| {
                        let path = doc.path.as_deref()?;
                        if self.project_for_lsp(path) != Some(root) || waiting.contains_key(&doc.id)
                        {
                            return None;
                        }
                        let language = doc.highlighter.language().id;
                        if old_select.get(language) != self.lsp.projects.selected(path, language) {
                            return Some(doc.id);
                        }
                        let stale = self
                            .lsp
                            .own_keys(doc.id)
                            .any(|key| !self.lsp.projects.matches(key, path));
                        (stale || self.lsp.pending.contains_key(&doc.id)).then_some(doc.id)
                    })
                    .collect::<Vec<_>>();
                if !ids.is_empty() {
                    self.reprobe_lsp_documents(ids);
                }
            }
            for (id, pending) in waiting {
                self.probe_lsp_requested(id, pending.request);
            }
        }
        if recheck {
            self.read_lsp_project(root.to_owned(), None);
        }
        true
    }

    /// 停止该项目刚换掉的选项所对应的进程，包括仍被导航文档借用的进程。
    fn retire_stale_project_servers(&mut self, root: &Path, previous: &ProjectServers) {
        let Some(options) = self
            .lsp
            .projects
            .folders
            .get(root)
            .and_then(|project| project.options.as_ref())
        else {
            return;
        };
        let hub = self.lsp_hub();
        let mut hub = hub.borrow_mut();
        let stale: Vec<_> = hub
            .servers()
            .filter_map(|(key, server)| {
                let name = server_name(&key.program);
                let before = previous.get(&name);
                let after = options.get(&name);
                let used_previous = match key.project.as_ref() {
                    Some(project) => before == Some(project),
                    None => before.is_none() && server.project_scope() == Some(root),
                };
                (used_previous && before != after).then(|| key.clone())
            })
            .collect();
        for key in &stale {
            hub.revoke(key, self.lsp_owner());
        }
        drop(hub);
        if !stale.is_empty() {
            self.receive_lsp();
        }
    }
}

/// 项目的 `lsp.select` 选择解析结果。
pub(super) enum ProjectSelection {
    /// 找到了指定名称的命令，直接使用。
    Named(winc_config::LspCommand),
    /// 值为 [`winc_config::ENVIRONMENT_SELECT`]：在项目目录中查找内置服务器。
    Environment,
    /// 名称无法匹配任何命令或内置服务器，降级并附带警告文本。
    Unknown(String),
}

/// 解析 `lsp.select` 的值：
///
/// - `"environment"` 返回 [`ProjectSelection::Environment`]。
/// - 其他值在用户已配置的命令中按程序名匹配，未配置命令时在内置服务器表中查找；找到返回
///   [`ProjectSelection::Named`]，找不到返回 [`ProjectSelection::Unknown`] 并附带警告文本，
///   此时调用方应降级到默认查找链（不阻断 LSP 功能）。
pub(super) fn select_command(
    language: &str,
    name: &str,
    configured: Option<&[winc_config::LspCommand]>,
) -> ProjectSelection {
    if name == winc_config::ENVIRONMENT_SELECT {
        return ProjectSelection::Environment;
    }
    let command = if let Some(commands) = configured {
        commands
            .iter()
            .find(|command| {
                winc_config::split_tool_command(&command.line, None)
                    .ok()
                    .and_then(|args| args.into_iter().next())
                    .is_some_and(|program| server_name(Path::new(&program)) == name)
            })
            .cloned()
    } else {
        winc_lsp::servers_for(language)
            .find(|server| server.name == name)
            .map(|server| server.command_line().into())
    };
    match command {
        Some(cmd) => ProjectSelection::Named(cmd),
        None => ProjectSelection::Unknown(t!(
            "lsp-project-selection-unknown",
            server = name,
            language = language
        )),
    }
}

/// 返回程序 `program` 在 `lsp.servers` 中的名字：文件名去掉 Windows 的可执行扩展名，例如
/// `clangd.exe` 为 `clangd`。
pub(super) fn server_name(program: &Path) -> String {
    let name = program.file_name().unwrap_or(program.as_os_str());
    let name = name.to_string_lossy();
    // Windows 远端返回的路径在本机也可能以反斜杠分隔。
    let name = name.rsplit('\\').next().unwrap_or(&name);
    let stem = name.rsplit_once('.').and_then(|(stem, extension)| {
        ["exe", "cmd", "bat"]
            .iter()
            .any(|known| extension.eq_ignore_ascii_case(known))
            .then_some(stem)
    });
    stem.unwrap_or(name).to_owned()
}

/// 返回设置 `servers` 中给程序 `program` 的初始化选项（JSON 原文）和环境变量。
fn launch_of(servers: &Servers, key: &ServerKey) -> (Option<String>, Vec<(String, String)>) {
    let server = servers.get(&server_name(&key.program));
    let options = combined(
        server.and_then(|s| s.initialization_options.as_ref()),
        key.project.as_ref().and_then(|p| p.initialization.as_ref()),
    );
    let mut env = server.map(|s| s.env.clone()).unwrap_or_default();
    for (name, value) in &key.overrides {
        if key.plugin_env {
            env.entry(name.clone()).or_insert_with(|| value.clone());
        } else {
            env.insert(name.clone(), value.clone());
        }
    }
    (options, env.into_iter().collect())
}

/// 内置服务器需要默认开启的初始化选项，用户与项目设置可以覆盖。
fn default_initialization_options(server: &str) -> Option<Json> {
    match server {
        // gopls 在 initialize 阶段依据 initializationOptions.semanticTokens 决定是否声明
        // semanticTokensProvider，仅通过 workspace/configuration 无法开启静态语义标记。
        "gopls" => Some(Json::object([("semanticTokens", Json::Bool(true))])),
        _ => None,
    }
}

/// 在本机或 WSL 目录 `dir` 中查找 `.venv` / `venv` 虚拟环境的解释器，返回其主机路径。
/// 远端目录不访问磁盘，返回 `None`。
pub(super) fn venv_python_in(dir: &Path) -> Option<String> {
    if winc_backend::is_remote(dir) {
        return None;
    }
    let windows = cfg!(windows)
        && winc_editor::shell::LspPlace::of(dir) == winc_editor::shell::LspPlace::Local;
    for name in [".venv", "venv"] {
        let env = dir.join(name);
        let found = if windows {
            let candidate = env.join("Scripts").join("python.exe");
            winc_backend::fs::is_file(&candidate).then_some(candidate)
        } else {
            [
                env.join("bin").join("python"),
                env.join("bin").join("python3"),
            ]
            .into_iter()
            .find(|candidate| winc_backend::fs::is_file(candidate))
        };
        if let Some(python) = found {
            return Some(winc_editor::shell::lsp_native_path(&python));
        }
    }
    None
}

/// 内置服务器需要默认开启的选项，用户与项目设置可以覆盖。
fn default_settings(server: &str, python: impl FnOnce() -> Option<String>) -> Option<Json> {
    match server {
        // gopls 启动后会通过 workspace/configuration 查询 gopls 节，需同步保持默认开启。
        "gopls" => Some(Json::object([(
            "gopls",
            Json::object([("semanticTokens", Json::Bool(true))]),
        )])),
        // Pyright 系列不会自动发现项目虚拟环境，需通过 `python.pythonPath` 告知解释器路径。
        "pyright-langserver" | "basedpyright-langserver" => python().map(|path| {
            Json::object([("python", Json::object([("pythonPath", Json::String(path))]))])
        }),
        // pylsp 经 jedi 插件读取 `pylsp.plugins.jedi.environment` 使用项目解释器。
        "pylsp" => python().map(|path| {
            Json::object([(
                "pylsp",
                Json::object([(
                    "plugins",
                    Json::object([("jedi", Json::object([("environment", Json::String(path))]))]),
                )]),
            )])
        }),
        _ => None,
    }
}

/// 返回设置 `servers` 中给服务器 `key` 的 `settings`（JSON 原文）。
///
/// 仅对内置 Python 语言服务器（Pyright 系列、pylsp）惰性调用 `python` 解析默认解释器
/// （主机路径），用户与项目显式配置优先。
pub(super) fn settings_of(
    servers: &Servers,
    key: &ServerKey,
    python: impl FnOnce() -> Option<String>,
) -> Option<String> {
    let name = server_name(&key.program);
    let user = servers.get(&name).and_then(|s| s.settings.as_ref());
    let project = key.project.as_ref().and_then(|p| p.settings.as_ref());
    let Some(mut value) = default_settings(&name, python) else {
        return combined(user, project);
    };
    for source in [user, project].into_iter().flatten() {
        merge(&mut value, source);
    }
    Some(value.compact())
}

impl ServerKey {
    /// 按设置 `servers` 填入用户的初始化选项和环境变量。
    pub(super) fn configured(
        mut self,
        servers: &Servers,
        project: Option<&ProjectServers>,
    ) -> Self {
        self.project = project
            .and_then(|p| p.get(&server_name(&self.program)))
            .cloned();
        (self.user_options, self.env) = launch_of(servers, &self);
        self
    }

    /// 是否按设置 `servers` 启动：初始化选项和环境变量与设置中的相同。
    pub(super) fn launches_with(&self, servers: &Servers) -> bool {
        let (options, env) = launch_of(servers, self);
        self.user_options == options && self.env == env
    }

    /// 返回初始化请求中的选项（JSON 原文）：内置默认值、Forge 自己的选项（如 Vue 插件）与用户选项合并。
    ///
    /// 同名键优先保留用户的值；都是数组时合在一起，用户的在前，使用户加的插件与 Vue 插件
    /// 同时加载。
    pub(super) fn initialization_options(&self) -> Option<String> {
        let default = default_initialization_options(&server_name(&self.program));
        let Some(user) = &self.user_options else {
            return match (default, &self.options) {
                (None, own) => own.clone(),
                (Some(default), None) => Some(default.compact()),
                (Some(mut default), Some(own)) => {
                    if let Some(parsed) = Json::parse(own) {
                        merge(&mut default, &parsed);
                    }
                    Some(default.compact())
                }
            };
        };
        let own = match (default, &self.options) {
            (None, None) => return Some(user.clone()),
            (None, Some(own)) => Json::parse(own),
            (Some(default), None) => Some(default),
            (Some(mut default), Some(own)) => {
                if let Some(parsed) = Json::parse(own) {
                    merge(&mut default, &parsed);
                }
                Some(default)
            }
        };
        let (Some(Json::Object(own)), Some(Json::Object(mut merged))) = (own, Json::parse(user))
        else {
            return Some(user.clone());
        };
        for (name, value) in own {
            match (merged.get_mut(&name), value) {
                (Some(Json::Array(items)), Json::Array(added)) => items.extend(added),
                (Some(_), _) => {}
                (None, value) => {
                    merged.insert(name, value);
                }
            }
        }
        Some(Json::Object(merged).compact())
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn a_failed_content_read_does_not_cache_the_project_file_stamp() {
        let root = std::env::temp_dir().join(format!(
            "winc-lsp-project-read-retry-{}",
            std::process::id()
        ));
        let path = project_config_path(&root);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, r#"{"lsp":{"servers":{"gopls":{"settings":{}}}}}"#).unwrap();
        let mut app = App::for_test(
            winc_editor::Editor::default(),
            winc_config::Config::default(),
        );
        let ticket = app.begin_lsp_project(&root);
        let stamp = ProjectStamp::read(&root);
        assert!(matches!(stamp, ProjectStamp::File(_)));
        assert!(app.accept_lsp_project(&root, &ticket, stamp, None));
        assert!(app.needs_project(&root));
        app.read_lsp_project(root.clone(), None);
        assert!(!app.needs_project(&root));
        std::fs::remove_dir_all(root).unwrap();
    }

    /// 程序为 `program`、带有 Forge 自己的选项 `own` 的服务器。
    fn key(program: &str, own: Option<&str>) -> ServerKey {
        ServerKey {
            root: PathBuf::from("/work"),
            program: PathBuf::from(program),
            args: Vec::new(),
            options: own.map(str::to_owned),
            user_options: None,
            overrides: Vec::new(),
            plugin_env: false,
            project: None,
            env: Vec::new(),
        }
    }

    #[test]
    fn servers_are_named_by_program_without_windows_extensions() {
        assert_eq!(
            server_name(Path::new("/usr/bin/rust-analyzer")),
            "rust-analyzer"
        );
        assert_eq!(server_name(Path::new("C:/llvm/clangd.EXE")), "clangd");
        assert_eq!(
            server_name(Path::new("/npm/pyright-langserver.cmd")),
            "pyright-langserver"
        );
        assert_eq!(server_name(Path::new("/opt/lsp/server.py")), "server.py");
    }

    #[test]
    fn launch_follows_the_settings_of_the_same_server() {
        let mut servers = Servers::new();
        let clangd = LspServer {
            initialization_options: Some(Json::object([("fallbackFlags", Json::Null)])),
            env: BTreeMap::from([("CC".to_owned(), "clang".to_owned())]),
            ..LspServer::default()
        };
        servers.insert("clangd".into(), clangd);
        let configured = key("/bin/clangd", None).configured(&servers, None);
        assert_eq!(
            configured.user_options.as_deref(),
            Some(r#"{"fallbackFlags":null}"#)
        );
        assert_eq!(configured.env, [("CC".to_owned(), "clang".to_owned())]);
        assert!(configured.launches_with(&servers));
        assert!(!key("/bin/clangd", None).launches_with(&servers));
        assert!(key("/bin/gopls", None).launches_with(&servers));
        servers.get_mut("clangd").unwrap().env.clear();
        assert!(!configured.launches_with(&servers));
    }

    #[test]
    fn gopls_enables_semantic_tokens_by_default_and_user_settings_win() {
        let mut servers = Servers::new();
        let gopls = key("/bin/gopls", None);
        assert_eq!(
            gopls.initialization_options().as_deref(),
            Some(r#"{"semanticTokens":true}"#)
        );
        assert_eq!(
            settings_of(&servers, &gopls, || None).as_deref(),
            Some(r#"{"gopls":{"semanticTokens":true}}"#)
        );
        servers.insert(
            "gopls".into(),
            LspServer {
                initialization_options: Some(
                    Json::parse(r#"{"semanticTokens":false,"usePlaceholders":true}"#).unwrap(),
                ),
                settings: Some(
                    Json::parse(
                        r#"{"gopls":{"semanticTokens":false,"hoverKind":"NoDocumentation"}}"#,
                    )
                    .unwrap(),
                ),
                ..LspServer::default()
            },
        );
        let configured = key("/bin/gopls", None).configured(&servers, None);
        assert_eq!(
            configured.initialization_options().as_deref(),
            Some(r#"{"semanticTokens":false,"usePlaceholders":true}"#)
        );
        assert_eq!(
            settings_of(&servers, &configured, || None).as_deref(),
            Some(r#"{"gopls":{"hoverKind":"NoDocumentation","semanticTokens":false}}"#)
        );
    }

    #[test]
    fn project_options_cannot_replace_launch_commands_or_environment() {
        use winc_config::Config;
        let user = Config::parse(
            r#"{"lsp":{"commands":{"python":["pylsp",{"command":"ruff","args":["server"],"env":{"A":"entry"}}]},
            "servers":{"ruff":{"settings":{"a":{"x":1,"y":2}},"env":{"A":"user","B":"keep"},
            "initializationOptions":{"a":[1,2],"b":3}}}}}"#,
        )
        .0;
        let (project, problems) = Config::parse_at(
            Path::new(".winc/config.json"),
            r#"{"lsp":{"select":{"python":"ruff"},"commands":{"python":"other"},"servers":{"ruff":{
            "command":"other","args":[],"env":{"B":"override"},
            "settings":{"a":{"x":0}},"initializationOptions":{"a":[4]}}}}}"#,
            true,
        );
        let project = project.unwrap();
        let fields: Vec<_> = problems.iter().map(|p| p.field.as_str()).collect();
        for field in [
            "lsp.commands",
            "lsp.servers.ruff.command",
            "lsp.servers.ruff.args",
            "lsp.servers.ruff.env",
        ] {
            assert!(fields.contains(&field), "{fields:?}");
        }
        assert!(project.lsp_commands.is_empty());
        assert!(project.lsp_servers["ruff"].env.is_empty());
        let servers = &user.lsp_servers;
        let mut old = key("/bin/ruff", None);
        let commands = Some(user.lsp_commands["python"].as_slice());
        assert!(matches!(
            select_command("python", "other", commands),
            ProjectSelection::Unknown(_)
        ));
        let selected = match select_command("python", &project.lsp_select["python"], commands) {
            ProjectSelection::Named(cmd) => cmd,
            _ => panic!("期望 Named"),
        };
        assert_eq!(selected, user.lsp_commands["python"][1]);
        old.overrides = selected.env;
        let old = old.configured(servers, None);
        let mut plugin = old.clone();
        plugin.plugin_env = true;
        assert_eq!(plugin.configured(servers, None).env[0].1, "user");
        let options = project_servers(&old.root, project.lsp_servers);
        let launch = old.clone().configured(servers, Some(&options));
        assert_eq!(
            launch.env,
            [("A".into(), "entry".into()), ("B".into(), "keep".into())]
        );
        assert!(launch.launches_with(servers));
        assert_eq!(
            settings_of(servers, &launch, || None).as_deref(),
            Some(r#"{"a":{"x":0,"y":2}}"#)
        );
        assert_eq!(launch.user_options.as_deref(), Some(r#"{"a":[4],"b":3}"#));

        let mut state = winc_config::LspState::default();
        state.approved.push(old.record());
        assert!(old.may_auto_start(&state, false));
        assert!(!launch.may_auto_start(&state, true));
        prompt::remember_approval(&mut state, &launch.root, &launch.record());
        let configured = |x: u8, a: u8| {
            let source = r#"{"lsp":{"servers":{"other":{"settings":{"k":true}},
                "ruff":{"initializationOptions":{"a":[A]},"settings":{"a":{"x":X}}}}}}"#
                .replace('A', &a.to_string())
                .replace('X', &x.to_string());
            let options = project_servers(&old.root, Config::parse(&source).0.lsp_servers);
            old.clone().configured(servers, Some(&options))
        };
        assert!(configured(0, 4).may_auto_start(&state, true));
        assert!(!configured(1, 4).may_auto_start(&state, true));
        let changed = configured(0, 5);
        assert!(!changed.may_auto_start(&state, true));
        prompt::remember_approval(&mut state, &changed.root, &changed.record());
        assert!(old.approved(&state));
        assert!(changed.approved(&state));
        assert!(!launch.may_auto_start(&state, true));
    }

    #[test]
    fn select_command_returns_environment_for_sentinel_value() {
        assert!(matches!(
            select_command("python", winc_config::ENVIRONMENT_SELECT, None),
            ProjectSelection::Environment
        ));
        assert!(matches!(
            select_command("python", winc_config::ENVIRONMENT_SELECT, Some(&[])),
            ProjectSelection::Environment
        ));
    }

    #[test]
    fn select_command_falls_back_with_unknown_name() {
        // 未配置命令时，内置服务器表中不存在的名称返回 Unknown。
        assert!(matches!(
            select_command("python", "nonexistent-lsp", None),
            ProjectSelection::Unknown(_)
        ));
        // 已配置命令时，名称不在列表中也返回 Unknown。
        use winc_config::Config;
        let user = Config::parse(r#"{"lsp":{"commands":{"python":"pylsp"}}}"#).0;
        let commands = Some(user.lsp_commands["python"].as_slice());
        assert!(matches!(
            select_command("python", "pyright-langserver", commands),
            ProjectSelection::Unknown(_)
        ));
    }

    #[test]
    fn user_options_are_merged_with_the_vue_plugin() {
        let own = r#"{"plugins":[{"name":"vue"}],"hostInfo":"winc"}"#;
        let mut key = key("/bin/typescript-language-server", Some(own));
        assert_eq!(key.initialization_options().as_deref(), Some(own));
        key.user_options = Some(r#"{"plugins":[{"name":"user"}],"hostInfo":"mine"}"#.into());
        assert_eq!(
            key.initialization_options().as_deref(),
            Some(r#"{"hostInfo":"mine","plugins":[{"name":"user"},{"name":"vue"}]}"#)
        );
    }

    #[test]
    fn pyright_uses_default_python_path_and_merges_user_settings() {
        let mut servers = Servers::new();
        let pyright = key("C:\\npm\\pyright-langserver.cmd", None);
        let python_json = |path: &str| {
            Json::object([(
                "python",
                Json::object([("pythonPath", Json::String(path.to_owned()))]),
            )])
            .compact()
        };
        assert_eq!(settings_of(&servers, &pyright, || None), None);
        assert_eq!(
            settings_of(&servers, &pyright, || Some("/proj/.venv/bin/python".into())).as_deref(),
            Some(python_json("/proj/.venv/bin/python").as_str())
        );
        assert_eq!(
            settings_of(&servers, &key("/bin/pylsp", None), || {
                Some("/proj/.venv/bin/python".into())
            })
            .as_deref(),
            Some(r#"{"pylsp":{"plugins":{"jedi":{"environment":"/proj/.venv/bin/python"}}}}"#)
        );
        // 不需要解释器的服务器不触发惰性解析。
        assert_eq!(
            settings_of(&servers, &key("/bin/ruff", None), || {
                panic!("non-pyright server should not resolve python")
            }),
            None
        );
        // 用户只配置 analysis 选项时，默认 pythonPath 仍保留；显式指定 pythonPath 时覆盖默认值。
        servers.insert(
            "pyright-langserver".into(),
            LspServer {
                settings: Some(
                    Json::parse(r#"{"python":{"analysis":{"typeCheckingMode":"basic"}}}"#).unwrap(),
                ),
                ..LspServer::default()
            },
        );
        assert_eq!(
            settings_of(&servers, &pyright, || Some("/proj/.venv/bin/python".into())).as_deref(),
            Some(
                r#"{"python":{"analysis":{"typeCheckingMode":"basic"},"pythonPath":"/proj/.venv/bin/python"}}"#
            )
        );
        servers.insert(
            "pyright-langserver".into(),
            LspServer {
                settings: Some(
                    Json::parse(r#"{"python":{"pythonPath":"/custom/python"}}"#).unwrap(),
                ),
                ..LspServer::default()
            },
        );
        assert_eq!(
            settings_of(&servers, &pyright, || Some("/proj/.venv/bin/python".into())).as_deref(),
            Some(r#"{"python":{"pythonPath":"/custom/python"}}"#)
        );

        // 本地目录探测优先 .venv，其次 venv；App::lsp_settings_for 优先 chosen_python，其次子目录/工作区 .venv。
        let root = std::env::temp_dir().join(format!("winc-lsp-venv-{}", std::process::id()));
        let sub = root.join("pkg");
        let rel = if cfg!(windows) {
            PathBuf::from("Scripts").join("python.exe")
        } else {
            PathBuf::from("bin").join("python")
        };
        let venv = root.join("venv").join(&rel);
        std::fs::create_dir_all(venv.parent().unwrap()).unwrap();
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(&venv, "").unwrap();
        assert_eq!(venv_python_in(&root), Some(venv.to_string_lossy().into()));
        let dot_venv = root.join(".venv").join(&rel);
        std::fs::create_dir_all(dot_venv.parent().unwrap()).unwrap();
        std::fs::write(&dot_venv, "").unwrap();
        let dot_venv_str = dot_venv.to_string_lossy().into_owned();
        assert_eq!(
            venv_python_in(&root).as_deref(),
            Some(dot_venv_str.as_str())
        );

        let mut app = App::for_test(
            winc_editor::Editor::default(),
            winc_config::Config::default(),
        );
        app.editor.workspace = Some(winc_editor::Workspace::open(&root).unwrap());
        let mut sub_pyright = key("/bin/basedpyright-langserver", None);
        sub_pyright.root = sub;
        let expected_venv = python_json(&dot_venv_str);
        // 子包无 .venv 时回退到工作区根目录的 .venv。
        assert_eq!(
            app.lsp_settings_for(&sub_pyright).as_deref(),
            Some(expected_venv.as_str())
        );
        // 用户通过「选择 Python 解释器」指定解释器时优先使用，切回自动后恢复 .venv。
        app.choose_python(Some(PathBuf::from("/opt/conda/bin/python")));
        assert_eq!(
            app.lsp_settings_for(&sub_pyright).as_deref(),
            Some(r#"{"python":{"pythonPath":"/opt/conda/bin/python"}}"#)
        );
        app.choose_python(None);
        assert_eq!(
            app.lsp_settings_for(&sub_pyright).as_deref(),
            Some(expected_venv.as_str())
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
