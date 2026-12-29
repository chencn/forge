//! 窗口内的语言服务器功能：查找文档的服务器、向服务器关联文档、处理交给本窗口的协议事件。
//!
//! 服务器进程由各窗口共用，见 `hub`。

pub(in crate::app) mod actions;
mod association;
pub(crate) mod card;
pub(crate) mod catalog;
mod commands;
mod companion;
mod completion;
mod config_fix;
mod configured;
pub(in crate::app) mod edits;
mod failure;
pub(in crate::app) mod features;
mod folding;
pub(crate) mod hover;
mod hub;
mod inlays;
mod install;
mod linked;
pub(in crate::app) mod manifest;
mod navigation;
mod policy;
mod probe;
pub(crate) mod problems;
mod prompt;
mod pull;
mod receive;
mod rename;
mod semantic;
mod settings;
mod show;
mod signature;
mod symbols;
pub(crate) mod tip;
mod tree_marks;
pub(crate) use tree_marks::DiagSummary;
mod workspace;
mod workspace_symbols;

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use winc_editor::{Document, DocumentId};
use winc_i18n::t;
use winc_lsp::{Capabilities, Client, Diagnostics, ProgressToken, ProgressValue, RequestError};

use super::plugins::requires::Need;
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
pub(in crate::app) use semantic::{LineToken, Shift, overlay, token_kind};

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
    /// 尚未开始，等待语言的官方插件装好。
    waiting: bool,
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
    /// Forge 自己加的初始化选项（如 Vue 插件）的 JSON 原文；没有时为 `None`。选项不同的同一命令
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
    /// 查找时配置的命令，未配置时为 `None`，按插件声明的顺序选取一个服务器。
    configured: Option<Vec<winc_config::LspCommand>>,
    plugin: bool,
    platform: Option<winc_config::plugin::Platform>,
    /// 查找发出时的项目操作序号。晚到的结果不得覆盖其后作出的停用决定。
    epoch: u64,
    /// 是否为用户明确要求启动而查找。
    start: bool,
    /// 文件通过根目录外的导航结果打开，复用上级目录的服务器时须核对主机。
    navigated: bool,
    /// 查找得到的根目录仅为无项目/仓库标记时退回的文件父目录。
    fallback_root: bool,
    /// 各条命令的查找结果按配置顺序排列，配合的服务器追加在末尾。
    servers: Vec<Found>,
    /// 提供服务器的插件需要而找不到的程序，这时各条命令都不查找。
    missing: Option<Need>,
    /// 项目的 `lsp.select` 值无法匹配任何命令或服务器时的警告文本，查找已降级到默认链。
    selection_warning: Option<String>,
}

/// 一条服务器命令的查找结果。
#[derive(Debug)]
struct Found {
    /// 文档所在项目的查找结果。
    server: Result<ServerKey, String>,
    /// 是否为需要另一个服务器配合的服务器。
    paired: bool,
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
    /// 本会话最近一次采用的未启用代码范围的版本号，独立于诊断版本。
    inactive_version: Option<i32>,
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
    /// 光标处联动编辑范围的查询。
    linked: linked::Linked,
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
    /// 折叠范围的请求计时。
    folding: folding::Folding,
    /// 快速打开中 `#` 模式的工作区符号。
    workspace_symbols: workspace_symbols::WorkspaceSymbols,
    /// 正在后台读取预览行的定义或引用列表。
    previews: Option<navigation::PlacePreviews>,
    /// 问题面板。
    pub(in crate::app) panel: problems::ProblemsPanel,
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

    /// 文档 `id` 是否是通过 LSP 导航跳转到项目外打开的标签。
    pub(in crate::app) fn has_navigation_origin(&self, id: DocumentId) -> bool {
        self.origins.contains_key(&id)
    }
}

impl App {
    /// 语言服务器是否可用。`lsp.enabled` 没有写明时，插件或用户的设置提供了服务器即可用。不可用时
    /// 不查找服务器，也不给出启用提示和状态栏项。
    pub(crate) fn lsp_enabled(&self) -> bool {
        self.lsp_enabled_with(self.contributions())
    }

    /// 插件提供的内容为 `active` 时语言服务器是否可用，见 [`App::lsp_enabled`]。
    pub(in crate::app) fn lsp_enabled_with(
        &self,
        active: Option<&crate::app::plugins::Contributions>,
    ) -> bool {
        self.config.lsp_enabled.unwrap_or_else(|| {
            let hosts = self.config.remote_hosts.values();
            active.is_some_and(|active| active.has_servers())
                || std::iter::once(&self.config.lsp_commands)
                    .chain(hosts.map(|host| &host.lsp_commands))
                    .any(|commands| commands.values().any(|list| !list.is_empty()))
        })
    }

    /// 用户是否停用了语言 `language` 的服务器（`lsp.commands` 或打开的目录所在主机的
    /// `lspCommands` 中为空列表）。
    pub(in crate::app) fn lsp_off(&self, language: &str) -> bool {
        self.lsp_commands_for(language).is_some_and(Vec::is_empty)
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
            let servers = self.lsp_servers();
            let python = || self.lsp_python_for(key);
            let launch = hub::Launch {
                initialization: configured::default_initialization(&servers, key, python),
                servers,
                shell: self.format.formatter.shell().clone(),
                proxy: self.link.proxy.clone(),
                settings: self.lsp_settings_for(key),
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
        if restart {
            if self
                .link
                .shared
                .lsp_policy(&self.state)
                .borrow()
                .is_disabled(&key.root)
            {
                return;
            }
            let settings = self.lsp_settings_for(key);
            let servers = self.lsp_servers();
            let python = || self.lsp_python_for(key);
            let initialization = configured::default_initialization(&servers, key, python);
            self.lsp_hub()
                .borrow_mut()
                .set_launch_config(key, settings, initialization, servers);
        }
        let start = (self.lsp_hub().borrow_mut()).stop(key, self.lsp_owner(), restart);
        if start {
            self.start_lsp(key.clone(), None);
            return;
        }
        self.receive_lsp();
        self.request_redraw();
    }

    /// 为 Python 语言服务器解析默认的解释器（主机路径）：
    /// 优先使用用户在当前工作区选择的解释器（`chosen_python`），其次自动探测服务器根目录及
    /// 所属工作区根目录中的 `.venv` / `venv`。
    fn lsp_python_for(&self, key: &ServerKey) -> Option<String> {
        let folder = self.project_for_lsp(&key.root);
        if let Some(chosen) = self.chosen_python()
            && let Some(root) = self.editor.root()
        {
            let host = |path: &Path| winc_backend::locate(path).map(|at| at.target);
            let in_workspace = folder.is_some()
                || self
                    .editor
                    .workspace
                    .as_ref()
                    .is_some_and(|ws| ws.folders().any(|dir| dir.starts_with(&key.root)));
            if host(root) == host(&key.root) && in_workspace {
                return Some(winc_editor::shell::lsp_native_path(&chosen));
            }
        }
        configured::venv_python_in(&key.root).or_else(|| {
            folder
                .filter(|&dir| dir != key.root)
                .and_then(configured::venv_python_in)
        })
    }

    /// 计算服务器 `key` 应使用的设置（JSON 原文）。
    fn lsp_settings_for(&self, key: &ServerKey) -> Option<String> {
        let python = || self.lsp_python_for(key);
        configured::settings_of(&self.lsp_servers(), &self.config.lsp_servers, key, python)
    }

    /// 将当前计算出的服务器设置同步给运行中的服务器（如切换 Python 解释器后）。
    pub(in crate::app) fn reconfigure_lsp_settings(&self) {
        if !self.lsp_enabled() {
            return;
        }
        let owner = self.lsp_owner();
        let hub = self.lsp_hub();
        let mut hub = hub.borrow_mut();
        hub.configure(owner, |key| self.lsp_settings_for(key));
    }

    /// 用户改了各服务器的设置（`lsp.servers`）：运行中的服务器改用新的设置；初始化选项或环境变量
    /// 变了的服务器停止，用到它的文档重新查找，按新的设置启动。
    pub(in crate::app) fn lsp_servers_changed(&mut self) {
        if !self.lsp_enabled() {
            return;
        }
        self.reconfigure_lsp_settings();
        let owner = self.lsp_owner();
        let stale: Vec<ServerKey> = {
            let hub = self.lsp_hub();
            let hub = hub.borrow();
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
        self.release_unused_lsp(unused);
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

    /// 把服务器 `source` 给出的文件 URI 换算为本程序的路径，按该服务器所在的主机换算。来源未知时
    /// 同 [`App::lsp_uri_path`]。
    fn lsp_source_path(&self, source: Option<&LspSource>, uri: &str) -> Option<PathBuf> {
        match source {
            Some(LspSource(key)) => winc_editor::shell::lsp_path(&key.root, uri),
            None => self.lsp_uri_path(uri),
        }
    }

    /// 是否有服务器在运行或进行关闭握手。
    pub(crate) fn lsp_running(&self) -> bool {
        self.link.shared.lsp.borrow().running()
    }

    /// 窗口关闭或禁用语言服务器时解除全部文档关联，不再使用各服务器；其他窗口仍在使用的服务器继续运行。
    pub(crate) fn leave_lsp(&mut self) {
        self.lsp_hub().borrow_mut().leave(self.lsp_owner());
        let sessions = std::mem::take(&mut self.lsp.sessions);
        self.lsp.groups.clear();
        self.lsp.origins.clear();
        self.lsp.project_starts.clear();
        self.lsp.elsewhere.clear();
        for (key, session) in sessions {
            self.workspace_symbols_detached(&key);
            for (id, _) in session.documents {
                if let Some(doc) = self.editor.document_mut(id) {
                    doc.detach_all_lsp();
                }
                self.forget_lsp_features(id);
            }
        }
        self.lsp.bump_diagnostics();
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
        if changed {
            self.install_used_plugins();
        }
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
                    unsynced |= !doc.in_provisional() && !self.lsp.elsewhere.contains(&id);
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
        let mut hydrated = false;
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
                if doc.in_provisional() {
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
                    let cached = hub.open(&key, (owner, doc.id), uri.clone(), language, text);
                    if caps.interactive.diagnostic.is_some() {
                        self.lsp.pull.opened(wake, doc.id, doc.revision);
                    }
                    let mut sent = Sent {
                        uri,
                        server: wake,
                        version: 1,
                        synced: caps.sync.change != winc_lsp::SyncKind::None,
                        revision: doc.revision,
                        diagnostic_version: None,
                        inactive_version: None,
                        counts: (0, 0),
                        pulled: (0, 0),
                    };
                    // 文档打开前服务器已缓存该文件的诊断且当前内容与磁盘一致时，立即回填，
                    // 避免不重复推送 publishDiagnostics 的服务器打开后丢失波浪线与诊断计数。
                    // 不写入 `diagnostic_version`，确保 `didOpen` 后服务器重新推送的版本不会被拒。
                    if !doc.is_dirty()
                        && let Some(diagnostics) = cached
                        && doc.set_lsp_diagnostics(
                            sent.server,
                            sent.revision,
                            diagnostics.items.clone(),
                        )
                    {
                        sent.counts = counts(&diagnostics.items);
                        hydrated = true;
                    }
                    session.documents.insert(doc.id, sent);
                }
            }
        }
        drop(hub);
        drop(policy);
        self.lsp.elsewhere = elsewhere;
        if !detached.is_empty() || hydrated {
            self.lsp.bump_diagnostics();
        }
        if hydrated {
            self.request_redraw();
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
