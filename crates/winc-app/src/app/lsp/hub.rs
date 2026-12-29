//! 进程内各窗口共用的语言服务器：进程句柄、协商的能力、诊断缓存、进度、日志和使用它的窗口。
//!
//! [`Hub`] 由 `crate::winc::Shared` 持有，只在界面线程上使用。唤醒事件到达后由 [`Hub::drain`]
//! 一次取完各进程的事件，按 URI 的所属窗口、请求的发起窗口或使用服务器的全部窗口放入各窗口的
//! 收件箱；窗口的文档关联、未完成的请求和界面状态由各窗口的 [`super::Manager`] 保存。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use winc_editor::DocumentId;
use winc_i18n::t;
use winc_lsp::{
    Capabilities, Client, Diagnostics, Event, InactiveRegions, InteractiveRequest,
    InteractiveResponse, ProgressToken, Request, RequestError, RequestId, Response,
    ServerRequestId, ShowDocument, TsserverRequest, WorkspaceEdit,
};

use super::{LOG_LINES, ServerKey, companion, track_progress};
use crate::app::UserEvent;

/// 窗口在 [`Hub`] 中的标识：应用层分配的窗口编号，测试中单独创建的窗口为 `None`。
pub(crate) type Owner = Option<crate::winc::WindowKey>;

/// 所有窗口都没有关联文档且无待处理请求后，空闲语言服务器自动退出的等待时间。
pub(crate) const IDLE_SHUTDOWN_AFTER: Duration = Duration::from_secs(5 * 60);

/// 启动服务器进程所需的环境，重新启动时沿用。
#[derive(Clone)]
pub(super) struct Launch {
    /// 启动时可用的服务器表。
    pub(super) servers: Arc<winc_config::plugin::Servers>,
    /// 解析命令所用的登录环境。
    pub(super) shell: winc_editor::shell::Shell,
    /// 进程有事件待取时用于唤醒事件循环；测试中没有事件循环，为 `None`。
    pub(super) proxy: Option<crate::winc::WindowProxy>,
    /// 插件为此服务器声明的默认初始化选项。
    pub(super) initialization: Option<winc_config::Json>,
    /// 服务器查询的设置的 JSON 原文（见 [`winc_lsp::Setup::settings`]）。
    pub(super) settings: Option<String>,
    /// 启动时提供项目选项的工作区目录，即使该目录未配置此服务器也记录。
    pub(super) project_scope: Option<PathBuf>,
    /// 初始化握手的最长等待时间；为 `None` 时使用默认 15 秒。
    pub(super) initialize_timeout: Option<Duration>,
}

/// 一个服务器进程及各窗口共用的会话状态。
pub(super) struct Server {
    /// 进程的操作句柄，收到退出事件后释放。
    pub(super) client: Option<Client>,
    /// 此次运行的唤醒标识，用于区分重启前后的进程。
    pub(super) wake: u64,
    /// 初始化后协商的选项。
    pub(super) caps: Option<Rc<Capabilities>>,
    /// 最近的诊断通知，按 URI 缓存以供问题列表使用。
    pub(super) diagnostics: HashMap<String, Diagnostics>,
    /// 活动的工作进度，最近更新的任务位于末尾。
    pub(super) progress: Vec<(ProgressToken, String, Option<u32>)>,
    /// 是否已经要求关闭。
    pub(super) stopping: bool,
    /// 进程结束后再次启动时为发起重新启动的窗口。
    restart: Option<Owner>,
    /// 启动、传输或退出错误。
    pub(super) error: Option<String>,
    /// 同一服务器上次显示崩溃提示的时间。
    last_crash: Option<Instant>,
    /// 就绪前退出时的原因。
    pub(super) failed_start: Option<String>,
    /// 最近的协议日志。
    pub(super) log: Vec<String>,
    /// 使用该服务器的窗口：启动它或向它关联过文档的窗口，窗口关闭时移除。
    users: Vec<Owner>,
    /// 已向服务器打开的 URI 及打开它的窗口和文档。协议中一个 URI 同时只能打开一次，其他窗口中
    /// 打开的同一文件不关联，直至该窗口关闭此文档。
    owners: HashMap<String, (Owner, DocumentId)>,
    /// 尚未应答的请求及发起请求的窗口。
    askers: HashMap<RequestId, Owner>,
    /// 最近发起可能引起服务器编辑请求（执行命令、代码操作、重命名）的窗口。
    editor: Option<Owner>,
    /// 已交给窗口、尚未回应的编辑请求：按编号保存协议标识和处理它的窗口。
    edits: HashMap<u64, (ServerRequestId, Owner)>,
    /// 代其他服务器执行、尚未应答的 tsserver 命令：按请求标识保存发出命令的服务器和原请求。
    bridged: HashMap<RequestId, (ServerKey, TsserverRequest)>,
    /// 所有窗口都没有关联文档且没有待处理请求或编辑后开始空闲的时刻。
    idle_since: Option<Instant>,
    /// 启动进程所用的环境。
    launch: Launch,
}

/// 交给一个窗口处理的服务器事件。
pub(super) enum Delivery {
    /// 服务器就绪、进度变化或已重新启动：窗口重绘并关联文档。
    Changed(ServerKey),
    /// 服务器开始关闭或已经退出：窗口解除文档关联，显式重启时保留对进程的选择。
    Detached { key: ServerKey, restart: bool },
    /// 本窗口文档的诊断。
    Diagnostics(ServerKey, Diagnostics),
    /// 本窗口文档中未启用的代码范围。
    InactiveRegions(ServerKey, DocumentId, InactiveRegions),
    /// 本窗口发起的请求的应答。
    Response {
        /// 服务器。
        key: ServerKey,
        /// 服务器此次运行的唤醒标识。
        wake: u64,
        /// 请求标识。
        id: RequestId,
        /// 发起请求的文档 URI。
        uri: String,
        /// 发起请求时的编辑器版本号。
        revision: u64,
        /// 返回结果。
        result: Result<Response, RequestError>,
    },
    /// 服务器请求应用的工作区编辑。
    ApplyEdit {
        /// 服务器此次运行的唤醒标识。
        wake: u64,
        /// 中心分配的编号，回应时交给 [`Hub::reply_edit`]。
        ticket: u64,
        /// 已解码的编辑。
        edit: WorkspaceEdit,
    },
    /// 服务器请求显示文档或网址，窗口处理后以 [`Hub::reply_show`] 回复。
    ShowDocument {
        /// 服务器此次运行的唤醒标识。
        wake: u64,
        /// 回复所用的协议标识。
        id: ServerRequestId,
        /// 请求的参数。
        request: ShowDocument,
    },
    /// 服务器要求重新请求语义标记：窗口作废该服务器文档的标记。
    SemanticRefresh(ServerKey),
    /// 服务器要求重新请求内联提示：窗口重新请求该服务器文档的提示。
    InlayRefresh(ServerKey),
    /// 服务器要求重新请求诊断：窗口重新拉取该服务器文档的诊断。
    DiagnosticRefresh(ServerKey),
    /// 仅交给一个使用窗口的失败提示，附该次运行的标识。
    Failed(u64),
}

/// 进程内全部语言服务器，每个根目录和命令一个进程。
#[derive(Default)]
pub(crate) struct Hub {
    /// 已登记的服务器，包括已退出但保留错误与日志的。
    servers: HashMap<Arc<ServerKey>, Server>,
    /// 最近分配的唤醒标识。
    last_wake: u64,
    /// 序列化手动启动和停用，避免后台查找撤销较新的用户决定。
    project_epoch: u64,
    project_revocations: HashMap<std::path::PathBuf, u64>,
    /// 最近分配的编辑请求编号（见 [`Delivery::ApplyEdit`]）。
    last_edit: u64,
    /// 当前活动的进程数，包含正在启动或关闭的进程。
    running: usize,
    /// 各窗口尚未处理的事件。
    inbox: HashMap<Owner, Vec<Delivery>>,
    /// 当前窗口，服务器的编辑请求没有明确的发起窗口时交给它。
    focused: Owner,
    /// 等待目标服务器就绪的 tsserver 命令：（目标服务器，发出命令的服务器，原请求）。
    queued: Vec<(ServerKey, ServerKey, TsserverRequest)>,
    /// 后台缓存诊断发生变化的递增版本，供文件树按版本惰性重算诊断标记。
    diagnostics_revision: u64,
}

impl std::fmt::Debug for Hub {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Hub")
            .field("servers", &self.servers.len())
            .field("running", &self.running)
            .finish_non_exhaustive()
    }
}

impl Server {
    pub(super) fn project_scope(&self) -> Option<&Path> {
        self.launch.project_scope.as_deref()
    }

    /// 是否有可用的进程且未在关闭。
    pub(super) fn live(&self) -> bool {
        self.client.is_some() && !self.stopping
    }

    /// 是否仍在运行，或将在关停后重启。
    pub(super) fn live_or_restarting(&self) -> bool {
        self.client.is_some() && (!self.stopping || self.restart.is_some())
    }

    /// 是否有打开的关联文档，或尚未完成的请求、编辑和桥接调用。
    fn has_activity(&self) -> bool {
        !self.owners.is_empty()
            || !self.askers.is_empty()
            || !self.edits.is_empty()
            || !self.bridged.is_empty()
    }
}

impl Hub {
    pub(super) fn project_epoch(&self) -> u64 {
        self.project_epoch
    }

    pub(super) fn next_project_epoch(&mut self) -> u64 {
        self.project_epoch += 1;
        self.project_epoch
    }

    pub(super) fn record_project_revocation(&mut self, root: &Path) {
        let epoch = self.next_project_epoch();
        self.project_revocations.insert(root.to_owned(), epoch);
    }

    pub(super) fn project_revocation(&self, root: &Path) -> u64 {
        self.project_revocations.get(root).copied().unwrap_or(0)
    }
    /// 是否有服务器进程在运行或进行关闭握手。
    pub(crate) fn running(&self) -> bool {
        self.running != 0
    }

    /// 返回 `key` 的服务器。
    pub(super) fn get(&self, key: &ServerKey) -> Option<&Server> {
        self.servers.get(key)
    }

    pub(super) fn running_key(&self, key: &ServerKey) -> Option<Arc<ServerKey>> {
        let (key, server) = self.servers.get_key_value(key)?;
        server.live().then(|| Arc::clone(key))
    }

    /// 返回 `key` 的服务器。
    pub(super) fn get_mut(&mut self, key: &ServerKey) -> Option<&mut Server> {
        self.servers.get_mut(key)
    }

    /// 返回此次运行的唤醒标识为 `wake`、仍可使用的服务器。
    pub(super) fn find(&self, wake: u64) -> Option<(&ServerKey, &Server)> {
        self.servers()
            .find(|(_, server)| server.wake == wake && server.live())
    }

    /// 返回全部服务器。
    pub(super) fn servers(&self) -> impl Iterator<Item = (&ServerKey, &Server)> {
        self.servers
            .iter()
            .map(|(key, server)| (key.as_ref(), server))
    }

    /// 记下当前窗口。
    pub(crate) fn focus(&mut self, owner: Owner) {
        self.focused = owner;
    }

    /// 保存本窗口收到结果的服务器键，而不是稍后再按此次运行的编号查找。
    pub(super) fn navigation_source(&self, wake: u64, owner: Owner) -> Option<Arc<ServerKey>> {
        self.servers
            .iter()
            .find(|(_, server)| server.wake == wake && server.users.contains(&owner))
            .map(|(key, _)| Arc::clone(key))
    }

    /// 同一项目和配置仍在本窗口中可用。正在重启的进程就绪后再关联文档。
    pub(super) fn navigation_available(&self, key: &ServerKey, owner: Owner) -> bool {
        self.get(key)
            .is_some_and(|server| server.users.contains(&owner) && server.live_or_restarting())
    }

    /// 查找在 `root` 下运行或正在重启、且满足 `matches` 的兼容服务器（优先已在当前窗口使用的）。
    pub(super) fn navigation_for_root(
        &self,
        root: &Path,
        matches: impl Fn(&ServerKey) -> bool,
        owner: Owner,
    ) -> Option<Arc<ServerKey>> {
        let mut fallback = None;
        for (key, server) in &self.servers {
            if key.root != root || !server.live_or_restarting() || !matches(key) {
                continue;
            }
            if server.users.contains(&owner) {
                return Some(Arc::clone(key));
            }
            if fallback.is_none() {
                fallback = Some(Arc::clone(key));
            }
        }
        fallback
    }

    /// 选取根目录包含文件且层级最深的同命令服务器。
    pub(super) fn containing(&self, key: &ServerKey, path: &Path) -> Option<Arc<ServerKey>> {
        if self.servers.get(key).is_some_and(Server::live) {
            return None;
        }
        let found = self.servers.iter().filter(|(other, server)| {
            server.live()
                && other.same_command(key)
                && other.project == key.project
                && (key.project.is_none() || other.root == key.root)
                && path.starts_with(&other.root)
        });
        let deepest = found.max_by_key(|(other, _)| other.root.components().count());
        deepest.map(|(other, _)| Arc::clone(other))
    }

    /// 把窗口 `owner` 记为 `key` 的使用者。
    pub(super) fn join(&mut self, key: &ServerKey, owner: Owner) {
        if let Some(server) = self.servers.get_mut(key)
            && !server.users.contains(&owner)
        {
            server.users.push(owner);
            if server.live() && server.caps.is_some() {
                self.post(owner, Delivery::Changed(key.clone()));
            }
        }
    }

    /// 启动 `key` 并把 `owner` 记为使用者；已有进程时只记使用者，进程正在关闭时在退出后重新启动。
    ///
    /// # Errors
    ///
    /// 无法创建后台线程时返回该次运行的标识，服务器记为启动失败。
    pub(super) fn start(
        &mut self,
        key: &ServerKey,
        owner: Owner,
        launch: Launch,
    ) -> Result<(), u64> {
        if let Some(server) = self.servers.get_mut(key).filter(|s| s.client.is_some()) {
            if server.stopping {
                server.restart.get_or_insert(owner);
            }
            self.join(key, owner);
            return Ok(());
        }
        self.last_wake += 1;
        let wake = self.last_wake;
        let client = spawn(key, wake, &launch);
        let (users, last_crash) = self
            .servers
            .remove(key)
            .map(|s| (s.users, s.last_crash))
            .unwrap_or_default();
        let mut server = Server {
            client: None,
            wake,
            caps: None,
            diagnostics: HashMap::new(),
            progress: Vec::new(),
            stopping: false,
            restart: None,
            error: None,
            failed_start: None,
            last_crash,
            log: Vec::new(),
            users,
            owners: HashMap::new(),
            askers: HashMap::new(),
            editor: None,
            edits: HashMap::new(),
            bridged: HashMap::new(),
            idle_since: None,
            launch,
        };
        if !server.users.contains(&owner) {
            server.users.push(owner);
        }
        let result = match client {
            Ok(client) => {
                self.running += 1;
                server.client = Some(client);
                Ok(())
            }
            Err(error) => {
                server.error = Some(error.clone());
                server.failed_start = Some(error.clone());
                server.log.push(error);
                Err(wake)
            }
        };
        self.servers.insert(Arc::new(key.clone()), server);
        self.broadcast(key, || Delivery::Changed(key.clone()));
        result
    }

    /// 返回没来得及就绪就退出、目前没有运行的服务器的程序：自动选择时排在其他候选之后（见
    /// `winc_editor::shell::Shell::lsp_command_skipping`）。重新启动后不再计入。
    pub(in crate::app) fn failed_programs(&self) -> Vec<std::path::PathBuf> {
        (self.servers.iter())
            .filter(|(_, server)| server.client.is_none() && server.failed_start.is_some())
            .map(|(key, _)| key.program.clone())
            .collect()
    }

    /// 各服务器改用设置 `servers` 中的 `settings`：有变化的通知运行中的进程，之后重新启动时
    /// 同样使用。
    pub(super) fn configure(
        &mut self,
        owner: Owner,
        settings_for: impl Fn(&ServerKey) -> Option<String>,
    ) {
        for (key, server) in &mut self.servers {
            if !server.users.contains(&owner) {
                continue;
            }
            let settings = settings_for(key);
            if server.launch.settings != settings {
                if let Some(client) = &server.client {
                    client.configure(settings.clone());
                }
                server.launch.settings = settings;
            }
        }
    }

    /// 更新服务器重启时使用的设置、初始化选项与服务器表（不立即发送通知；用于重启前重新探测环境）。
    pub(super) fn set_launch_config(
        &mut self,
        key: &ServerKey,
        settings: Option<String>,
        initialization: Option<winc_config::Json>,
        servers: Arc<winc_config::plugin::Servers>,
    ) {
        if let Some(server) = self.servers.get_mut(key) {
            server.launch.settings = settings;
            server.launch.initialization = initialization;
            server.launch.servers = servers;
        }
    }

    /// 开始关闭 `key`，使用它的窗口和 `by` 都收到解除关联的事件。
    ///
    /// 没有进程时不做操作，返回是否需要由调用方直接启动（要求重新启动时）。
    pub(super) fn stop(&mut self, key: &ServerKey, by: Owner, restart: bool) -> bool {
        let Some(server) = self.servers.get_mut(key) else {
            return false;
        };
        let Some(client) = &server.client else {
            return restart;
        };
        for uri in server.owners.drain().map(|(uri, _)| uri) {
            client.did_close(uri);
        }
        for id in server.askers.drain().map(|(id, _)| id) {
            client.cancel(id);
        }
        let bridged: Vec<_> = server.bridged.drain().map(|(_, bridged)| bridged).collect();
        server.stopping = true;
        server.restart = restart.then_some(by);
        server.idle_since = None;
        let had_diagnostics = !server.diagnostics.is_empty();
        server.diagnostics.clear();
        client.shutdown();
        let user = server.users.contains(&by);
        if had_diagnostics {
            self.bump_diagnostics();
        }
        for (from, request) in bridged {
            self.answer(&from, &request, None);
        }
        self.unqueue(key);
        if !user {
            self.post(
                by,
                Delivery::Detached {
                    key: key.clone(),
                    restart,
                },
            );
        }
        self.broadcast(key, || Delivery::Detached {
            key: key.clone(),
            restart,
        });
        false
    }

    /// 停止 `key` 并移除其记录：各窗口不再使用该服务器，进程退出后不保留日志和状态，之后再次
    /// 查找到该服务器时可以给出启用提示。
    pub(super) fn revoke(&mut self, key: &ServerKey, by: Owner) {
        self.stop(key, by, false);
        let Some(server) = self.servers.get_mut(key) else {
            return;
        };
        if server.client.is_some() {
            server.users.clear();
        } else {
            self.servers.remove(key);
        }
    }

    /// 关闭全部仍在运行的服务器。
    pub(super) fn stop_all(&mut self, by: Owner) {
        let keys: Vec<_> = (self.servers.iter())
            .filter(|(_, server)| server.live_or_restarting())
            .map(|(key, _)| key.clone())
            .collect();
        for key in keys {
            self.stop(&key, by, false);
        }
    }

    /// 检查已就绪的服务器是否处于空闲状态：当所有窗口均无关联文档且没有待处理请求、编辑或桥接
    /// 调用时开始计时，超过 [`IDLE_SHUTDOWN_AFTER`] 后优雅关闭并释放记录；返回下一次需要唤醒的时刻。
    pub(crate) fn stop_idle(&mut self, now: Instant) -> Option<Instant> {
        if self.running == 0 {
            return None;
        }
        let states: Vec<(Arc<ServerKey>, bool)> = self
            .servers
            .iter()
            .filter(|(_, server)| server.live())
            .map(|(key, server)| {
                let busy = server.caps.is_none() || self.server_busy(key, server);
                (Arc::clone(key), busy)
            })
            .collect();
        let mut expired = Vec::new();
        let mut earliest: Option<Instant> = None;
        for (key, busy) in states {
            let Some(server) = self.servers.get_mut(&key) else {
                continue;
            };
            if busy {
                server.idle_since = None;
                continue;
            }
            let since = *server.idle_since.get_or_insert(now);
            let deadline = since + IDLE_SHUTDOWN_AFTER;
            if now >= deadline {
                expired.push(key);
            } else {
                earliest = Some(earliest.map_or(deadline, |prev| prev.min(deadline)));
            }
        }
        for key in expired {
            if let Some(by) = self
                .servers
                .get(&key)
                .and_then(|server| server.users.first().copied())
            {
                self.revoke(&key, by);
            }
        }
        earliest
    }

    /// 服务器 `key` 是否仍在被使用：有打开的关联文档、待处理请求/编辑/桥接，或同目录下有非空闲
    /// 的服务器依赖它。
    fn server_busy(&self, key: &ServerKey, server: &Server) -> bool {
        if server.has_activity() || self.queued.iter().any(|(to, ..)| to == key) {
            return true;
        }
        companion::hosts_plugin(key)
            && self.servers.iter().any(|(other, other_server)| {
                other.as_ref() != key
                    && other.root == key.root
                    && other_server.live()
                    && (other_server.caps.is_none() || other_server.has_activity())
            })
    }

    /// 窗口 `owner` 关闭：关闭它打开的文档，取消它的请求，并不再把它记为使用者。
    ///
    /// 不再有窗口使用的服务器开始关闭，退出后移除记录。
    pub(crate) fn leave(&mut self, owner: Owner) {
        let keys: Vec<_> = self.servers.keys().cloned().collect();
        for key in keys {
            self.leave_server(&key, owner);
        }
        self.inbox.remove(&owner);
    }

    /// 解除指定窗口与服务器的关联。其余窗口仍可使用该服务器。
    pub(super) fn leave_server(&mut self, key: &ServerKey, owner: Owner) {
        let Some(server) = self.servers.get_mut(key) else {
            return;
        };
        let Some(i) = server.users.iter().position(|user| *user == owner) else {
            return;
        };
        server.users.remove(i);
        if server.editor == Some(owner) {
            server.editor = None;
        }
        // 只有仍在使用服务器的窗口可以重新启动它。
        if server.restart == Some(owner) {
            server.restart = server.users.first().copied();
        }
        let edits: Vec<_> = (server.edits.iter())
            .filter(|(_, (_, o))| *o == owner)
            .map(|(&ticket, _)| ticket)
            .collect();
        for ticket in edits {
            if let Some((id, _)) = server.edits.remove(&ticket)
                && let Some(client) = &server.client
            {
                client.reply_edit(id, Err(t!("lsp-edit-failed").to_owned()));
            }
        }
        let mine: Vec<_> = (server.askers.iter())
            .filter(|(_, asker)| **asker == owner)
            .map(|(&id, _)| id)
            .collect();
        let opened: Vec<_> = (server.owners.iter())
            .filter(|(_, (o, _))| *o == owner)
            .map(|(uri, _)| uri.clone())
            .collect();
        let (empty, exited) = (server.users.is_empty(), server.client.is_none());
        for id in mine {
            self.cancel(key, id);
        }
        for uri in opened {
            self.close(key, &uri, owner);
        }
        if empty && exited {
            self.servers.remove(key);
        } else if empty {
            self.stop(key, owner, false);
        }
    }

    /// 是否有 `key` 的记录，且不是因无人使用而正在关闭的进程；有记录时不再给出启用提示。
    pub(super) fn known(&self, key: &ServerKey) -> bool {
        (self.servers.get(key)).is_some_and(|s| !(s.stopping && s.users.is_empty()))
    }

    /// 回应窗口处理完的编辑请求 `ticket`。服务器已退出或请求已回应时不做操作。
    pub(super) fn reply_edit(&mut self, key: &ServerKey, ticket: u64, result: Result<(), String>) {
        if let Some(server) = self.servers.get_mut(key)
            && let Some((id, _)) = server.edits.remove(&ticket)
            && let Some(client) = &server.client
        {
            client.reply_edit(id, result);
        }
    }

    /// 向此次运行的唤醒标识为 `wake` 的服务器回复显示文档请求 `id` 的结果。
    pub(super) fn reply_show(&self, wake: u64, id: ServerRequestId, success: bool) {
        if let Some((_, server)) = self.find(wake)
            && let Some(client) = &server.client
        {
            client.reply_show_document(id, success);
        }
    }

    /// 移除已经退出的服务器记录，之后重新查找时可以再次给出启用提示。
    pub(super) fn forget_exited(&mut self) {
        self.servers.retain(|_, server| server.client.is_some());
    }

    /// 安装通过检查后，只忘记这台主机上对应程序的启动失败，不重启用户停下的会话。
    pub(super) fn recover_installed(
        &mut self,
        matches: impl Fn(&ServerKey) -> bool,
    ) -> Vec<ServerKey> {
        let mut recovered = Vec::new();
        self.servers.retain(|key, server| {
            let retry = server.client.is_none() && server.failed_start.is_some() && matches(key);
            if retry {
                recovered.push(key.as_ref().clone());
            }
            !retry
        });
        recovered
    }

    /// 返回打开 `uri` 的窗口和文档。
    pub(super) fn owner(&self, key: &ServerKey, uri: &str) -> Option<(Owner, DocumentId)> {
        self.servers.get(key)?.owners.get(uri).copied()
    }

    /// 以窗口 `owner` 的文档 `id` 向服务器打开 `uri`，并把 `owner` 记为使用者。
    ///
    /// 若服务器在文档打开前已发布过该 URI 的诊断，返回这份缓存供调用方立即回填到文档。
    pub(super) fn open(
        &mut self,
        key: &ServerKey,
        (owner, id): (Owner, DocumentId),
        uri: String,
        language: String,
        text: ropey::Rope,
    ) -> Option<Diagnostics> {
        let server = self.servers.get_mut(key)?;
        let client = server.client.as_ref()?;
        let cached = server.diagnostics.get(&uri).cloned();
        client.did_open(uri.clone(), language, 1, text);
        server.owners.insert(uri, (owner, id));
        self.join(key, owner);
        cached
    }

    /// 返回后台缓存诊断的版本号，供文件树惰性缓存判断失效。
    pub(super) fn diagnostics_revision(&self) -> u64 {
        self.diagnostics_revision
    }

    /// 递增后台缓存诊断的版本号。
    pub(super) fn bump_diagnostics(&mut self) {
        self.diagnostics_revision = self.diagnostics_revision.wrapping_add(1).max(1);
    }

    /// 窗口 `owner` 打开的 `uri` 不再与服务器关联：发送关闭通知并丢弃其诊断缓存。
    pub(super) fn close(&mut self, key: &ServerKey, uri: &str, owner: Owner) {
        let Some(server) = self.servers.get_mut(key) else {
            return;
        };
        if server.owners.get(uri).is_none_or(|&(o, _)| o != owner) {
            return;
        }
        server.owners.remove(uri);
        let removed_diag = server.diagnostics.remove(uri).is_some();
        if let Some(client) = &server.client {
            client.did_close(uri.to_owned());
        }
        // 其他窗口中打开的同一文件此时可以关联。
        let others: Vec<_> = (server.users.iter())
            .filter(|user| **user != owner)
            .copied()
            .collect();
        if removed_diag {
            self.bump_diagnostics();
        }
        for user in others {
            self.post(user, Delivery::Changed(key.clone()));
        }
    }

    /// 窗口 `owner` 是否使用 `key`。
    pub(super) fn uses(&self, key: &ServerKey, owner: Owner) -> bool {
        self.servers
            .get(key)
            .is_some_and(|server| server.users.contains(&owner))
    }

    /// 发起请求并记下发起的窗口，应答只交给该窗口。
    pub(super) fn request(
        &mut self,
        key: &ServerKey,
        owner: Owner,
        uri: String,
        revision: u64,
        request: Request,
    ) -> Option<RequestId> {
        let server = self.servers.get_mut(key).filter(|s| !s.stopping)?;
        let edits = matches!(
            &request,
            Request::Raw { .. }
                | Request::Interactive(
                    InteractiveRequest::Execute(_)
                        | InteractiveRequest::Actions { .. }
                        | InteractiveRequest::ResolveAction(_)
                        | InteractiveRequest::Rename { .. }
                )
        );
        let timeout = match &request {
            Request::Raw { .. }
            | Request::Interactive(
                InteractiveRequest::Format(_)
                | InteractiveRequest::Actions { only: Some(_), .. }
                | InteractiveRequest::ResolveAction(_)
                | InteractiveRequest::Execute(_)
                | InteractiveRequest::Rename { .. }
                | InteractiveRequest::Diagnostics(_)
                | InteractiveRequest::WorkspaceSymbols(_),
            ) => super::features::WORKSPACE_REQUEST_TIMEOUT,
            _ => super::features::REQUEST_TIMEOUT,
        };
        let client = server.client.as_mut()?;
        let id = client.request(uri, revision, request, timeout)?;
        server.askers.insert(id, owner);
        if edits {
            server.editor = Some(owner);
        }
        Some(id)
    }

    /// 服务器重启后请求编号会复用，只取消原进程上的请求。
    pub(super) fn cancel_current(&mut self, key: &ServerKey, wake: u64, id: RequestId) {
        if self.get(key).is_some_and(|server| server.wake == wake) {
            self.cancel(key, id);
        }
    }

    /// 取消请求，之后到达的应答不再交给窗口。
    pub(super) fn cancel(&mut self, key: &ServerKey, id: RequestId) {
        if let Some(server) = self.servers.get_mut(key) {
            server.askers.remove(&id);
            if let Some(client) = &server.client {
                client.cancel(id);
            }
        }
    }

    /// 窗口 `owner` 是否有尚未处理的事件。
    pub(crate) fn has_mail(&self, owner: Owner) -> bool {
        self.inbox.contains_key(&owner)
    }

    /// 取走窗口 `owner` 尚未处理的事件。
    pub(super) fn take(&mut self, owner: Owner) -> Vec<Delivery> {
        self.inbox.remove(&owner).unwrap_or_default()
    }

    /// 把事件放入窗口 `owner` 的收件箱，相同的状态变化只保留一条。
    fn post(&mut self, owner: Owner, delivery: Delivery) {
        let inbox = self.inbox.entry(owner).or_default();
        if let Delivery::Changed(key) = &delivery
            && inbox
                .iter()
                .any(|d| matches!(d, Delivery::Changed(k) if k == key))
        {
            return;
        }
        inbox.push(delivery);
    }

    /// 把事件交给使用 `key` 的每个窗口。
    fn broadcast(&mut self, key: &ServerKey, delivery: impl Fn() -> Delivery) {
        let users = self
            .servers
            .get(key)
            .map(|s| s.users.clone())
            .unwrap_or_default();
        for owner in users {
            self.post(owner, delivery());
        }
    }

    /// 成批取出协议事件并分发给各窗口；`wake` 为空时处理全部服务器。
    ///
    /// 诊断和未启用代码范围交给打开该 URI 的窗口，应答交给发起请求的窗口。
    /// 服务器的编辑请求交给最近发起执行命令、代码操作或重命名的窗口，其次是当前窗口。
    /// 其余事件交给使用该服务器的全部窗口。
    pub(crate) fn drain(&mut self, wake: Option<u64>) {
        let keys: Vec<_> = (self.servers.iter())
            .filter(|(_, s)| s.client.is_some() && wake.is_none_or(|wake| wake == s.wake))
            .map(|(key, _)| key.clone())
            .collect();
        for key in keys {
            self.drain_one(&key);
        }
    }

    /// 取出 `key` 的协议事件并分发。
    fn drain_one(&mut self, key: &ServerKey) {
        let Some(server) = self.servers.get_mut(key) else {
            return;
        };
        let Some(client) = &server.client else {
            return;
        };
        let mut mail = Vec::new();
        let mut changed = false;
        let mut diagnostics_changed = false;
        let mut refresh = false;
        let mut inlay_refresh = false;
        let mut diagnostic_refresh = false;
        let mut stopped = false;
        let mut ready = false;
        let mut asked = Vec::new();
        let mut answered = Vec::new();
        for event in client.drain() {
            match event {
                Event::Ready(caps) => {
                    server.caps = Some(Rc::new(caps));
                    changed = true;
                    ready = true;
                }
                Event::TsserverRequest(request) if !server.stopping => asked.push(request),
                Event::Diagnostics(diagnostics) if !server.stopping => {
                    match server.owners.get(&diagnostics.uri) {
                        Some(&(owner, _)) => {
                            mail.push((owner, Delivery::Diagnostics(key.clone(), diagnostics)));
                        }
                        None => {
                            server
                                .diagnostics
                                .insert(diagnostics.uri.clone(), diagnostics);
                            changed = true;
                            diagnostics_changed = true;
                        }
                    }
                }
                Event::InactiveRegions(regions) if !server.stopping => {
                    if let Some(&(owner, id)) = server.owners.get(&regions.uri) {
                        mail.push((owner, Delivery::InactiveRegions(key.clone(), id, regions)));
                    }
                }
                Event::SemanticRefresh if !server.stopping => refresh = true,
                Event::InlayRefresh if !server.stopping => inlay_refresh = true,
                Event::DiagnosticRefresh if !server.stopping => diagnostic_refresh = true,
                Event::Progress(progress) => {
                    track_progress(&mut server.progress, progress);
                    changed = true;
                }
                Event::Log(log) => {
                    if server.log.len() == LOG_LINES {
                        server.log.remove(0);
                    }
                    server.log.push(log.message);
                }
                Event::Stopped { error } => {
                    let stderr = client.stderr();
                    let ready = server.caps.is_some();
                    if !server.stopping || error.is_some() {
                        let (kind, code) = client.termination();
                        server.error = Some(super::failure::detail(
                            (key, &server.launch.servers),
                            kind,
                            error.as_deref(),
                            code,
                            &stderr,
                            ready,
                        ));
                    }
                    if let Some(error) = error {
                        server.log.push(error);
                    }
                    if !server.stopping {
                        if !ready {
                            server.failed_start = stderr
                                .lines()
                                .map(str::trim)
                                .find(|line| !line.is_empty())
                                .or_else(|| server.error.as_deref()?.lines().next())
                                .map(str::to_owned);
                        }
                        let now = Instant::now();
                        let due = server
                            .last_crash
                            .is_none_or(|last| now.duration_since(last) >= Duration::from_secs(30));
                        if (!ready || due)
                            && let Some(&owner) = server
                                .users
                                .iter()
                                .find(|&&o| o == self.focused)
                                .or_else(|| server.users.first())
                        {
                            if ready {
                                server.last_crash = Some(now)
                            }
                            mail.push((owner, Delivery::Failed(server.wake)));
                        }
                    }
                    if !stderr.is_empty() {
                        server.log.push(stderr);
                    }
                    stopped = true;
                }
                Event::Response { id, result, .. } if server.bridged.contains_key(&id) => {
                    let body = match result {
                        Ok(Response::Interactive(InteractiveResponse::Tsserver(body))) => body,
                        _ => None,
                    };
                    answered.extend(server.bridged.remove(&id).map(|b| (b, body)));
                }
                Event::Response {
                    id,
                    uri,
                    revision,
                    result,
                } => {
                    if let Some(owner) = server.askers.remove(&id)
                        && server.users.contains(&owner)
                    {
                        let wake = server.wake;
                        let key = key.clone();
                        let response = Delivery::Response {
                            key,
                            wake,
                            id,
                            uri,
                            revision,
                            result,
                        };
                        mail.push((owner, response));
                    }
                }
                Event::ApplyEdit { id, edit } if !server.stopping => {
                    let users = &server.users;
                    let owner = (server.editor.filter(|o| users.contains(o)))
                        .or_else(|| users.contains(&self.focused).then_some(self.focused))
                        .or_else(|| users.first().copied());
                    match owner {
                        Some(owner) => {
                            self.last_edit += 1;
                            let (wake, ticket) = (server.wake, self.last_edit);
                            server.edits.insert(ticket, (id, owner));
                            mail.push((owner, Delivery::ApplyEdit { wake, ticket, edit }));
                        }
                        None => client.reply_edit(id, Err(t!("lsp-edit-failed").to_owned())),
                    }
                }
                // 打开该文件的窗口优先，其次是当前窗口。
                Event::ShowDocument { id, request } if !server.stopping => {
                    let users = &server.users;
                    let owner = (server.owners.get(&request.uri).map(|&(owner, _)| owner))
                        .filter(|owner| users.contains(owner))
                        .or_else(|| users.contains(&self.focused).then_some(self.focused))
                        .or_else(|| users.first().copied());
                    match owner {
                        Some(owner) => {
                            let wake = server.wake;
                            mail.push((owner, Delivery::ShowDocument { wake, id, request }));
                        }
                        None => client.reply_show_document(id, false),
                    }
                }
                _ => {}
            }
        }
        for (owner, delivery) in mail {
            self.post(owner, delivery);
        }
        for ((from, request), body) in answered {
            self.answer(&from, &request, body.as_deref());
        }
        for request in asked {
            self.bridge(key, request);
        }
        if ready {
            let queued = self
                .queued
                .extract_if(.., |(to, ..)| to == key)
                .collect::<Vec<_>>();
            for (to, from, request) in queued {
                self.send_bridged(&to, from, request);
            }
        }
        if changed {
            self.broadcast(key, || Delivery::Changed(key.clone()));
        }
        if refresh {
            self.broadcast(key, || Delivery::SemanticRefresh(key.clone()));
        }
        if inlay_refresh {
            self.broadcast(key, || Delivery::InlayRefresh(key.clone()));
        }
        if diagnostic_refresh {
            self.broadcast(key, || Delivery::DiagnosticRefresh(key.clone()));
        }
        if stopped {
            self.exited(key);
        }
        if diagnostics_changed {
            self.bump_diagnostics();
        }
    }

    /// 进程退出后释放句柄、清空会话状态，按要求重新启动或移除无人使用的记录。
    fn exited(&mut self, key: &ServerKey) {
        let Some(server) = self.servers.get_mut(key) else {
            return;
        };
        self.running -= 1;
        server.client = None;
        server.caps = None;
        let had_diagnostics = !server.diagnostics.is_empty();
        server.diagnostics.clear();
        server.progress.clear();
        server.owners.clear();
        server.askers.clear();
        server.editor = None;
        server.edits.clear();
        server.idle_since = None;
        let bridged: Vec<_> = server.bridged.drain().map(|(_, bridged)| bridged).collect();
        let restart = server.restart.take();
        let users = &server.users;
        let empty = users.is_empty();
        // 要求重新启动的窗口已不再使用该服务器时，由其余使用者中的一个启动。
        let restart =
            restart.and_then(|by| users.contains(&by).then_some(by).or(users.first().copied()));
        if had_diagnostics {
            self.bump_diagnostics();
        }
        for (from, request) in bridged {
            self.answer(&from, &request, None);
        }
        self.unqueue(key);
        self.broadcast(key, || Delivery::Detached {
            key: key.clone(),
            restart: restart.is_some(),
        });
        if empty {
            self.servers.remove(key);
            return;
        }
        if let Some(by) = restart {
            let launch = self.servers[key].launch.clone();
            if let Err(wake) = self.start(key, by, launch) {
                self.post(by, Delivery::Failed(wake));
            }
        }
    }
}

impl Hub {
    /// 把服务器 `from` 的 tsserver 命令交给同一根目录下与它配合的服务器。该服务器正在启动时排队
    /// 等待，未运行时立即以空结果回复：`from` 等到回复才继续处理。
    fn bridge(&mut self, from: &ServerKey, request: TsserverRequest) {
        let target = self
            .servers()
            .find(|(key, server)| {
                key.root == from.root && companion::hosts_plugin(key) && server.live()
            })
            .map(|(key, server)| (key.clone(), server.caps.is_some()));
        match target {
            Some((to, true)) => self.send_bridged(&to, from.clone(), request),
            Some((to, false)) => self.queued.push((to, from.clone(), request)),
            None => self.answer(from, &request, None),
        }
    }

    /// 向服务器 `to` 发出 `from` 的 tsserver 命令，无法发出时以空结果回复。
    fn send_bridged(&mut self, to: &ServerKey, from: ServerKey, request: TsserverRequest) {
        let call = Request::Interactive(InteractiveRequest::Tsserver(request.clone()));
        let timeout = super::features::WORKSPACE_REQUEST_TIMEOUT;
        let server = self.servers.get_mut(to).filter(|server| !server.stopping);
        let sent = server.and_then(|server| {
            let id = server
                .client
                .as_mut()?
                .request(String::new(), 0, call, timeout)?;
            Some((server, id))
        });
        match sent {
            Some((server, id)) => {
                server.bridged.insert(id, (from, request));
            }
            None => self.answer(&from, &request, None),
        }
    }

    /// 以 `body` 回复服务器 `from` 的 tsserver 命令，该服务器已退出时不做操作。
    fn answer(&self, from: &ServerKey, request: &TsserverRequest, body: Option<&str>) {
        if let Some(client) = self.servers.get(from).and_then(|s| s.client.as_ref()) {
            client.tsserver_response(request, body);
        }
    }

    /// 服务器 `to` 不再运行：等待它就绪的命令以空结果回复。
    fn unqueue(&mut self, to: &ServerKey) {
        let queued = self
            .queued
            .extract_if(.., |(key, ..)| key == to)
            .collect::<Vec<_>>();
        for (_, from, request) in queued {
            self.answer(&from, &request, None);
        }
    }
}

/// 在后台启动 `key` 的进程，事件到达时以 `wake` 唤醒事件循环。
///
/// 服务器运行在根目录所在的主机上（见 [`winc_editor::shell::LspPlace`]），只在本机时告知
/// 服务器本进程号。文件由客户端监视，远端的文件在它所在的主机上监视。
fn spawn(key: &ServerKey, wake: u64, launch: &Launch) -> Result<Client, String> {
    let proxy = launch.proxy.clone();
    let shell = launch.shell.clone();
    let (root, program, env) = (key.root.clone(), key.program.clone(), key.env.clone());
    let args: Vec<String> = (key.args.iter())
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    let place = winc_editor::shell::LspPlace::of(&root);
    let uri = winc_editor::shell::lsp_uri(&root).ok_or_else(|| t!("lsp-unavailable").to_owned())?;
    let setup = winc_lsp::Setup {
        root: root.clone(),
        uri,
        options: key.initialization_options(launch.initialization.clone()),
        settings: launch.settings.clone(),
        remote: place.remote_files(),
        process_id: (place == winc_editor::shell::LspPlace::Local).then(std::process::id),
        initialize_timeout: launch.initialize_timeout,
    };
    Client::start(
        setup,
        move || shell.lsp_launch(&root, &program, &args, &env),
        move || {
            if let Some(proxy) = &proxy {
                let _ = proxy.send_event(UserEvent::Lsp(wake));
            }
        },
    )
    .map_err(|error| error.to_string())
}
