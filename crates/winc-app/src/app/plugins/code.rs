//! 代码插件的进程：按需启动，经 JSON-RPC 收发消息。
//!
//! 每个窗口对每个插件至多运行一个进程。进程在第一次使用页面或主进程动作时才启动，没有使用
//! 过代码插件的窗口不创建线程，也不占用额外的内存。

mod annotations;
mod argv;
mod asks;
pub(super) mod assets;
mod badges;
pub(super) mod base64;
mod buffers;
mod colors;
mod commands;
pub(in crate::app) mod completion;
mod decorations;
mod diagnostics;
mod diffs;
mod documents;
mod editor;
mod editor_keys;
mod events;
mod files;
mod folders;
pub(in crate::app) mod format;
mod ghost;
mod host;
mod language;
mod lifetime;
mod mailbox;
mod marks;
pub(in crate::app) mod messages;
mod navigation;
pub(in crate::app::plugins) mod nodes;
mod page_size;
mod place;
mod process;
mod projects;
mod saving;
pub(super) mod scope;
mod secrets;
mod selection;
mod spec;
mod status;
mod symbols;
mod targets;
mod terminals;
pub(in crate::app::plugins) mod user_files;
pub(crate) mod views;
mod workspace;

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use winc_config::Json;
use winc_lsp::Peer;

use super::pages::{PageEvent, PageNode, PageState, PageTree};
use super::*;

pub(crate) use annotations::{Note, NoteKey, NoteMenu, ShownNote, ShownNotes};
pub(crate) use asks::{FilesAsk, PluginPick};
pub(super) use editor::point;
pub(crate) use marks::FileMark;
pub(in crate::app::plugins) use page_size::SentSize;
pub(crate) use process::{CodeStarted, launching_plugins, wait_plugin_launches};
pub(crate) use saving::PageLimit;
pub(in crate::app::plugins) use secrets::SecretRead;
pub(in crate::app::plugins) use spec::PageIcon;
pub(in crate::app) use spec::{Blocked, CodeLaunch, CodePage, CodePlugin, CodeTarget, resolve};
pub(super) use targets::opened_params;
pub(in crate::app) use targets::{CodeProcessAction, CodeSource};
pub(super) use terminals::PendingTerminal;

/// 没有页面也没有新动静的进程在这段时间之后被请求退出（5 分钟）。
const IDLE_EXIT: Duration = Duration::from_secs(300);
/// 请求退出后等待进程自行结束的时间，到期后终止进程（2 秒）。
const EXIT_GRACE: Duration = Duration::from_secs(2);
/// 进程意外退出的次数达到这个值后不再自动启动。
const EXIT_LIMIT: usize = 3;
/// 统计意外退出次数的时间范围（60 秒）。
const EXIT_WINDOW: Duration = Duration::from_secs(60);
/// 进程启动之前最多排队的消息数。
const MAX_QUEUED: usize = 256;
const STARTUP_BYTES: usize = 16 << 20;
/// 每次处理插件消息的条数上限，其余留给下一轮，界面线程不会被一个插件占满。
const BATCH: usize = 64;
/// 单个窗口同时持有的插件页面上限。
pub(super) const MAX_PAGES: usize = process::MAX_TABS;
/// 一个插件在 [`NOTICE_WINDOW`] 内最多显示的通知数。
const NOTICE_LIMIT: usize = 5;
/// 统计通知数的时间范围（10 秒）。
const NOTICE_WINDOW: Duration = Duration::from_secs(10);
/// 进程累计发来这么多无效消息后被停止。
const IGNORED_LIMIT: u32 = 1000;
/// 用户操作插件之后，`winc/openUrl` 和 `winc/openFile` 在这段时间内有效（5 秒）。
const INTERACTION_WINDOW: Duration = Duration::from_secs(5);
/// 用户操作插件之后，`winc/applyEdit` 在这段时间内有效（30 秒）。
const EDIT_WINDOW: Duration = Duration::from_secs(30);
/// `winc/getEditor` 与 `winc/getSymbols` 每个插件每秒至多读取的字节数。
const READ_RATE: u64 = 32 << 20;

/// 当前焦点是否位于文本编辑区或插件页面（含页面内输入框）。
fn editor_or_page(focus: Focus) -> bool {
    matches!(
        focus,
        Focus::Editor
            | Focus::SidebarPage
            | Focus::PanelPage
            | Focus::DockPage
            | Focus::SectionPage(_)
            | Focus::PageField
    )
}

/// 进程所处的阶段。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// 正在后台启动，尚未收到 `winc/initialize` 之后的任何回应。
    Starting,
    /// 已启动并收到 `winc/initialize`。
    Running,
    /// 进程已结束，仅按原顺序接收剩余的页面状态。
    Draining,
    /// 已请求退出，值为到期终止的时刻。
    Exiting(Instant),
    /// 消息未能交付，等待清理。
    Failed,
}

/// 进程跟踪的一个文档的记录。
struct Followed {
    /// 发给进程时文档的语言。语言改变后文档对进程先关闭再重新打开。
    language: &'static str,
    path: Option<PathBuf>,
    folder: Option<PathBuf>,
    stamp: (Option<fs::Stamp>, u64),
    source: Option<Arc<scope::Identity>>,
    /// 最近发给进程的版本及该版本文本的行数，用于换算插件为这些版本给出的颜色。
    sent: VecDeque<(u64, usize)>,
    /// 清空行标记后仍保留已接收的版本。
    marked: Option<u64>,
    /// 清空标注后仍保留已接收的版本。
    annotated: Option<u64>,
    /// 缓存被回收后，在文档再次显示时发送完整快照。
    refresh: decorations::Refresh,
}

enum LaunchFailure {
    Missing(String),
    Other(String),
}

type LaunchResult = std::sync::OnceLock<Result<Peer<messages::Parsed>, LaunchFailure>>;

/// 受写入容量限制而暂缓发送的消息。
struct Outgoing {
    bytes: usize,
    encode: Box<dyn FnOnce() -> String + Send>,
}

/// 一个插件在本窗口中的进程及其记录。
struct Process {
    /// 启动的序号，后台启动的结果据此判断是否过期。
    generation: u64,
    phase: Phase,
    /// 后台启动结果只由本次运行持有。
    launch: Option<Arc<LaunchResult>>,
    /// 启动完成后建立的连接。
    peer: Option<Peer<messages::Parsed>>,
    /// 已从本次运行的收件箱取出的协议消息数。
    read: u64,
    /// 进程启动之前排入的消息，启动后在 `winc/initialize` 之后依次发出。
    queue: VecDeque<Outgoing>,
    /// 等待页面首次渲染后再判定是否修改文档的操作。
    actions: Vec<targets::PendingAction>,
    reopen: VecDeque<DocumentId>,
    opened: std::collections::HashSet<DocumentId>,
    queued_bytes: usize,
    outgoing: VecDeque<Outgoing>,
    deferred_bytes: usize,
    /// 发给进程的最近一份设置值。
    settings: Json,
    /// 最近一次插件活动，不计入向所有进程广播的通知和延迟写入。
    activity: Instant,
    /// 最近显示通知的时刻。
    notices: Vec<Instant>,
    /// 收到的无效消息数。
    ignored: u32,
    /// 最近一次启动的命令行，供输出记录使用。
    command: String,
    /// 用户最近一次操作插件的时刻，被 `winc/openUrl` 或 `winc/openFile` 用掉后清空。
    interaction: Option<Instant>,
    /// 最近一次操作的时刻与当时可编辑的文档，成功修改后清空。
    edit_grant: Option<(Instant, Vec<DocumentId>)>,
    /// 下一次读取文档的请求可以处理的时刻，见 [`READ_RATE`]。
    read_ready: Instant,
    /// 等待 `read_ready` 的消息，按收到的顺序排列。不为空时后来的消息也排在这里。
    backlog: VecDeque<messages::Parsed>,
    /// 已通过校验、等待分批写入各标签的页面内容。
    broadcast: Option<Box<process::Broadcast>>,
    /// 仅阻塞正在组字的标签，其余标签继续接收消息。
    parked: process::Parked,
    opening: VecDeque<scope::Opening>,
    /// 排队等待执行的 `winc/writeFile`。
    writing: VecDeque<buffers::Writing>,
    /// 文档订阅以本次启动的序号为标识。
    followed: HashMap<DocumentId, Followed>,
    owner: Arc<()>,
    deliveries: documents::Deliveries,
    /// 在工作线程上执行的请求，进程停止时一并结束。
    jobs: Vec<host::Job>,
    /// 已交给语言服务器、尚未应答的请求。
    lsp: language::Calls,
    /// 已用过的请求序号。
    tokens: u64,
    /// 工作线程执行完的请求，由 [`App::code_wake`] 取走后应答。
    replies: host::Replies,
    /// 已完成的应答正在等待写入空间。
    reply_wait: bool,
    /// 分块传输只保留当前进程的读写进度。
    transfers: host::Transfers,
    /// 进程在状态栏上显示的文字项。
    status: Vec<status::StatusEntry>,
    /// 侧栏页面图标上的提示点，键为页面标识。
    badges: BTreeMap<String, badges::Badge>,
    /// 开启了 `winc/selectionChanged` 时的发送记录。
    selection: Option<selection::Watch>,
    /// 开启了 `winc/projectsChanged` 时的发送记录。
    projects: Option<projects::Watch>,
    /// 开启了 `winc/filesChanged` 时要告知的文件。
    watching: Option<winc_editor::PathFilter>,
    /// 进程为各文件报告的问题。
    problems: diagnostics::Reported,
    /// 正在等待结果的 `winc/getSecret` 请求数。
    secrets: usize,
    /// 正在等待用户选择或输入的请求。
    asking: Option<asks::Asking>,
    /// 用户放下或选中的、进程可以读取的文件。
    files: user_files::UserFiles,
    /// 最近告知进程的当前文本文档，尚未告知过时为 `None`。
    active: Option<events::Active>,
    /// 最近告知进程的 `winc/modeChanged` 参数，尚未告知过时为 `None`。
    mode: Option<Json>,
    building: Option<marks::Building>,
    /// 进程打开的差异标签和正在准备的差异。
    diffs: diffs::Diffs,
    /// 进程用 `winc/putImage` 送来的图片，进程停止时清空。
    assets: assets::Assets,
    /// 进程打开的终端。
    terminals: terminals::Terminals,
    /// 测试用：没有连接时发给进程的消息。
    #[cfg(test)]
    sent: Vec<String>,
}

impl std::fmt::Debug for Process {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Process")
            .field("generation", &self.generation)
            .field("phase", &self.phase)
            .finish_non_exhaustive()
    }
}

impl Process {
    fn new(now: Instant) -> Self {
        Self {
            generation: 0,
            phase: Phase::Starting,
            launch: None,
            peer: None,
            read: 0,
            queue: VecDeque::new(),
            actions: Vec::new(),
            reopen: VecDeque::new(),
            opened: Default::default(),
            queued_bytes: 0,
            outgoing: VecDeque::new(),
            deferred_bytes: 0,
            settings: Json::Null,
            activity: now,
            notices: Vec::new(),
            ignored: 0,
            command: String::new(),
            interaction: None,
            edit_grant: None,
            read_ready: now,
            backlog: VecDeque::new(),
            broadcast: None,
            parked: Default::default(),
            opening: VecDeque::new(),
            writing: VecDeque::new(),
            followed: HashMap::new(),
            owner: Arc::new(()),
            deliveries: Default::default(),
            jobs: Vec::new(),
            lsp: Default::default(),
            tokens: 0,
            replies: host::Replies::default(),
            reply_wait: false,
            transfers: host::Transfers::default(),
            status: Vec::new(),
            badges: BTreeMap::new(),
            selection: None,
            projects: None,
            watching: None,
            problems: diagnostics::Reported::default(),
            secrets: 0,
            asking: None,
            files: user_files::UserFiles::default(),
            active: None,
            mode: None,
            building: None,
            diffs: diffs::Diffs::default(),
            assets: assets::Assets::default(),
            terminals: terminals::Terminals::default(),
            #[cfg(test)]
            sent: Vec::new(),
        }
    }

    fn running(&self) -> bool {
        self.phase == Phase::Running && !self.peer.as_ref().is_some_and(Peer::ended)
    }

    fn receiving(&self) -> bool {
        matches!(self.phase, Phase::Running | Phase::Draining)
    }

    /// 终止任务与撤销权限不等待收件箱排空。
    fn revoke(&mut self) {
        self.jobs.clear();
        self.owner = Arc::new(());
        self.interaction = None;
        self.edit_grant = None;
        self.asking = None;
        self.files = user_files::UserFiles::default();
        self.reply_wait = false;
        self.building = None;
        self.opening.clear();
        self.writing.clear();
        self.diffs.cancel();
    }

    fn observe_exit(&mut self) {
        if self.phase == Phase::Running && !self.running() {
            self.drain_after_exit();
        }
    }

    fn drain_after_exit(&mut self) {
        self.phase = Phase::Draining;
        self.revoke();
    }

    /// 仅取用收到消息之前的操作，后续操作保留给新的消息。
    fn take_interaction(&mut self, received: Instant) -> bool {
        self.interaction
            .take_if(|at| *at <= received)
            .is_some_and(|at| at.elapsed() <= INTERACTION_WINDOW)
    }

    /// 已入队的协议消息可能还在等待窗口处理唤醒事件。
    fn has_unread(&self) -> bool {
        self.peer
            .as_ref()
            .is_some_and(|peer| self.read < peer.received())
    }

    fn idle(&self) -> bool {
        self.followed.is_empty()
            && self.deliveries.is_empty()
            && self.queue.is_empty()
            && self.reopen.is_empty()
            && self.actions.is_empty()
            && !self.reply_wait
            && self.status.is_empty()
            && self.badges.is_empty()
            && self.problems.is_empty()
            && self.secrets == 0
            && self.selection.is_none()
            && self.projects.is_none()
            && self.watching.is_none()
            && self.jobs.is_empty()
            && self.lsp.is_empty()
            && self.opening.is_empty()
            && self.writing.is_empty()
            && self.asking.is_none()
            && !self.diffs.pending()
            && self.terminals.idle()
            && self.building.is_none()
            && self.broadcast.is_none()
            && self.parked.is_empty()
            && self.backlog.is_empty()
            && self.outgoing.is_empty()
            && !self.has_unread()
    }

    /// 控制消息和应答必须按序送达，无法入队时停止分派。
    fn send(&mut self, body: String, now: Instant) -> bool {
        self.notify_with(body.len(), now, move || body)
    }

    fn notify_with(
        &mut self,
        bytes: usize,
        now: Instant,
        encode: impl FnOnce() -> String + Send + 'static,
    ) -> bool {
        self.activity = now;
        self.queue_notification(bytes, encode)
    }

    /// 被动广播仍按序送达，不延长空闲进程的寿命。多个进程共享正文，写入时再复制。
    fn broadcast(&mut self, body: Arc<str>) {
        self.queue_notification(body.len(), move || body.to_string());
    }

    fn queue_notification(
        &mut self,
        bytes: usize,
        encode: impl FnOnce() -> String + Send + 'static,
    ) -> bool {
        self.observe_exit();
        if self.phase == Phase::Starting
            || self.phase == Phase::Running
                && self.outgoing.is_empty()
                && (!self.reopen.is_empty() || !self.queue.is_empty())
        {
            if self.queue.len() + self.actions.len() < MAX_QUEUED
                && bytes <= STARTUP_BYTES - self.queued_bytes
            {
                self.queued_bytes += bytes;
                self.queue.push_back(Outgoing {
                    bytes,
                    encode: Box::new(encode),
                });
                return true;
            }
            self.phase = Phase::Failed;
            return false;
        }
        self.send_or_defer(bytes, encode)
    }

    fn send_with(
        &mut self,
        bytes: usize,
        now: Instant,
        encode: impl FnOnce() -> String + Send + 'static,
    ) -> bool {
        self.activity = now;
        self.send_or_defer(bytes, encode)
    }

    /// 进程是否在启动中或运行中（且对端尚未结束）。
    fn live(&self) -> bool {
        matches!(self.phase, Phase::Starting | Phase::Running)
            && !self.peer.as_ref().is_some_and(Peer::ended)
    }

    /// 延后发送队列是否还能容纳 `bytes` 字节的一条消息。
    fn can_defer(&self, bytes: usize) -> bool {
        let (count, limit) = Peer::<messages::Parsed>::OUTBOX_LIMITS;
        self.outgoing.len() < count && bytes <= limit.saturating_sub(self.deferred_bytes)
    }

    fn send_or_defer(
        &mut self,
        bytes: usize,
        encode: impl FnOnce() -> String + Send + 'static,
    ) -> bool {
        if !self.running() {
            return false;
        }
        if self.ready(bytes) {
            return self.write(bytes, encode);
        }
        if !self.can_defer(bytes) {
            self.phase = Phase::Failed;
            return false;
        }
        self.deferred_bytes += bytes;
        self.outgoing.push_back(Outgoing {
            bytes,
            encode: Box::new(encode),
        });
        true
    }

    /// 是否还能收下 `bytes` 字节的非必要消息。这类消息至多占用等待队列的一半。
    fn has_room(&self, bytes: usize) -> bool {
        if self.phase == Phase::Starting || !self.reopen.is_empty() || !self.queue.is_empty() {
            return self.queue.len() + self.actions.len() < MAX_QUEUED / 2
                && bytes <= (STARTUP_BYTES / 2).saturating_sub(self.queued_bytes);
        }
        let (count, limit) = Peer::<messages::Parsed>::OUTBOX_LIMITS;
        self.ready(bytes)
            || self.outgoing.len() < count / 2
                && bytes <= (limit / 2).saturating_sub(self.deferred_bytes)
    }

    fn can_write(&self, bytes: usize) -> bool {
        self.peer.as_ref().is_none_or(|p| p.can_send(bytes))
    }

    fn ready(&self, bytes: usize) -> bool {
        self.reopen.is_empty()
            && self.queue.is_empty()
            && self.outgoing.is_empty()
            && self.can_write(bytes)
    }

    fn flush_outgoing(&mut self) {
        if !self.reopen.is_empty() || !self.queue.is_empty() {
            return;
        }
        for _ in 0..BATCH {
            let Some(item) = self.outgoing.front() else {
                break;
            };
            if !self.can_write(item.bytes) {
                break;
            }
            let Some(item) = self.outgoing.pop_front() else {
                break;
            };
            self.deferred_bytes -= item.bytes;
            if !self.write(item.bytes, item.encode) {
                self.observe_exit();
                if self.phase != Phase::Draining {
                    self.phase = Phase::Failed;
                }
                break;
            }
        }
    }

    /// 文档快照未入队时可在下轮重试。
    fn enqueue(
        &mut self,
        bytes: usize,
        now: Instant,
        encode: impl FnOnce() -> String + Send + 'static,
    ) -> bool {
        let accepted = self.ready(bytes) && self.write(bytes, encode);
        if accepted {
            self.activity = now;
        }
        accepted
    }

    fn write(&mut self, bytes: usize, encode: impl FnOnce() -> String + Send + 'static) -> bool {
        match &self.peer {
            Some(peer) => peer.send_with(bytes, encode),
            #[cfg(test)]
            None => {
                self.sent.push(encode());
                true
            }
            #[cfg(not(test))]
            None => false,
        }
    }

    /// 现在是否可以显示通知，可以时记下这一次。
    fn allow_notice(&mut self, now: Instant) -> bool {
        self.notices
            .retain(|&at| now.saturating_duration_since(at) < NOTICE_WINDOW);
        if self.notices.len() >= NOTICE_LIMIT {
            return false;
        }
        self.notices.push(now);
        true
    }
}

/// 窗口中运行着的代码插件进程，键为插件标识。
#[derive(Debug, Default)]
pub(crate) struct CodeProcesses {
    running: BTreeMap<String, Process>,
    views: Option<Box<views::Views>>,
    staged: HashMap<DocumentId, host::Content>,
    /// 各插件写入过、尚未保留或撤销的文件的基线。
    changes: HashMap<String, buffers::Changes>,
    staging: std::sync::OnceLock<Arc<std::sync::atomic::AtomicUsize>>,
    publication: std::sync::OnceLock<Arc<std::sync::atomic::AtomicUsize>>,
    /// 与窗口关闭流程共用的文件页面请求。
    saving: Vec<saving::Pending>,
    writes: host::Writes,
    /// 只记录近期的意外退出，按发生顺序淘汰。
    crashes: VecDeque<(String, Instant)>,
    /// 已确认可执行文件缺失的插件，避免自动激活每分钟重复弹通知。
    missing_programs: std::collections::HashSet<String>,
    /// 等待项目设置生效或目录操作结束后恢复页面和文档订阅的插件。
    suspended: Vec<String>,
    documents: documents::Subscriptions,
    /// 插件为跟踪的文档给出的颜色，每个文档按插件分开保存。
    colors: HashMap<DocumentId, Vec<colors::Colors>>,
    /// 插件为跟踪的文档给出的行标记，每个插件各自更新。
    line_marks: HashMap<DocumentId, marks::LineMarks>,
    /// 插件为跟踪的文档给出的行尾文字与行号栏图标。
    notes: HashMap<DocumentId, annotations::Notes>,
    /// 各插件的标注用到的自带图标。
    note_icons: annotations::IconFiles,
    /// 已经用过的标注序号。
    note_serial: u64,
    /// 进程退出后使已合并的行标记失效。
    mark_epoch: u64,
    decorations: decorations::Budget,
    /// 仅登记提供文件标记的进程，按插件标识确定优先顺序。
    file_marks: BTreeMap<String, marks::FileMarks>,
    /// 等待发出的 `winc/worktreeCreated` 的参数。
    worktrees: Vec<Json>,
    /// 最近告知进程的工作区目录。
    workspace: Option<PathBuf>,
    /// 最近告知进程的附加目录。
    folders: Vec<PathBuf>,
    source: workspace::Workspace,
    /// 最近告知进程的工作区所在远端主机及其连接状况。
    connection: Option<(winc_backend::Target, workspace::Link)>,
    connection_epoch: u64,
    /// 已经用过的状态栏文字项序号。
    status_serial: u64,
    /// 最近一次检查时各进程的状态栏文字项和侧栏提示点的总数，变化时重绘。
    status_count: usize,
    /// 是否有获准读取按键的插件的进程，按键路径只检查这一项。
    keys: bool,
    /// 是否正在把 `winc/sendKeys` 的按键交给 Vim 层。
    sending: bool,
    /// 最近一次发出 `winc/keymapChanged` 时 Vim 模式是否开启，及其前导键与映射。
    vim_keys: Option<(bool, Option<String>, Vec<winc_config::VimMapping>)>,
}

impl CodeProcesses {
    /// 迁移时让两个路径上已受理的写入重新核对占用；后续请求按新路径判断。
    pub(super) fn page_path_changed(&self, before: &Path, after: &Path) {
        if before != after {
            self.writes.changed(after);
            self.writes.changed(before);
        }
    }
}

impl App {
    /// 把插件 `plugin` 的页面 `page` 上发生的 `event` 交给插件进程，事件发生在页面最先打开的
    /// 标签中。
    #[cfg(test)]
    pub(crate) fn plugin_page_event(&mut self, plugin: &str, page: &str, event: PageEvent) {
        let tab = (self.plugins.as_ref()).and_then(|p| p.pages.first_of(plugin, page));
        self.page_tab_event(plugin, page, tab, event);
    }

    /// 把插件 `plugin` 的页面 `page` 在标签 `tab` 中发生的 `event` 交给插件进程。消息带标签的
    /// 编号，没有标签时不带。
    pub(crate) fn page_tab_event(
        &mut self,
        plugin: &str,
        page: &str,
        tab: Option<DocumentId>,
        event: PageEvent,
    ) {
        if let Some(doc) = tab
            && let Some(process) = self
                .plugins
                .as_mut()
                .and_then(|p| p.code.running.get_mut(plugin))
            && let Some(batch) = process.files.defer(doc, &event)
        {
            if !batch.push(event) {
                self.notify(NoticeKind::Warning, t!("plugin-page-files-busy"));
            }
            return;
        }
        if let Some(doc) = tab
            && let PageEvent::Change {
                id,
                property: "selected",
                value,
            } = &event
            && let Some(plugins) = self.plugins.as_mut()
            && let Some(broadcast) = plugins
                .code
                .running
                .get(plugin)
                .and_then(|p| p.broadcast.as_ref())
            && plugins
                .pages
                .get(doc)
                .is_some_and(|open| broadcast.removing(open))
        {
            plugins
                .pages
                .queue_change(doc, id.as_str().into(), "selected", value.clone());
            return;
        }
        self.deliver_page_event(plugin, page, tab, event);
    }

    fn deliver_page_event(
        &mut self,
        plugin: &str,
        page: &str,
        tab: Option<DocumentId>,
        event: PageEvent,
    ) {
        if matches!(&event, PageEvent::Input { value, .. } if !value.applies()) {
            return;
        }
        let open = tab.and_then(|id| self.plugin_page(id));
        if open.is_some_and(|p| p.detached() || p.plugin != plugin || p.page != page)
            || (tab.is_some()
                && !matches!(event, PageEvent::Closed | PageEvent::Restart)
                && !open.is_some_and(|p| matches!(p.state, PageState::Ready(_))))
        {
            return;
        }
        let version = open
            .filter(|page| page.edits(&event))
            .map(|page| page.doc)
            .and_then(|doc| self.next_page_version(doc));
        let with_tab = |pairs: &[(&str, &str)]| {
            let mut fields: Vec<(&str, Json)> = (pairs.iter())
                .map(|&(key, value)| (key, Json::String(value.to_owned())))
                .collect();
            fields.extend(tab.map(|tab| ("tab", Json::Number(tab.0 as f64))));
            fields.extend(version.map(|v| ("version", Json::Number(v as f64))));
            Json::object(fields)
        };
        let submit = matches!(event, PageEvent::Submit { .. });
        match event {
            PageEvent::Change {
                id,
                property,
                value,
            } => {
                // 定时递增也发送改动，操作权限只在手动改变控件时授予。
                let mut params = with_tab(&[("page", page), ("id", &id), ("property", property)]);
                if let Json::Object(fields) = &mut params {
                    fields.insert("value".to_owned(), value);
                }
                self.code_send(plugin, "winc/change", params);
            }
            PageEvent::Activate(id) => {
                self.code_interacted(plugin);
                let params = with_tab(&[("page", page), ("id", &id)]);
                self.code_send(plugin, "winc/activate", params);
            }
            PageEvent::ViewClick(id, position) => {
                self.code_interacted(plugin);
                let mut params = with_tab(&[("page", page), ("id", &id)]);
                if let (Json::Object(fields), Json::Object(position)) = (&mut params, position) {
                    fields.extend(position);
                }
                self.code_send(plugin, "winc/click", params);
            }
            PageEvent::Click(id) => {
                self.code_interacted(plugin);
                let params = with_tab(&[("page", page), ("id", &id)]);
                self.code_send(plugin, "winc/click", params);
            }
            PageEvent::ClickItem { id, item } => {
                self.code_interacted(plugin);
                let params = with_tab(&[("page", page), ("id", &id), ("item", &item)]);
                self.code_send(plugin, "winc/click", params);
            }
            // 定位选中项时 Winc 也会展开上级，授权由用户操作的入口给出。
            PageEvent::Expand { id, item, open } => {
                let mut params = with_tab(&[("page", page), ("id", &id), ("item", &item)]);
                if let Json::Object(fields) = &mut params {
                    fields.insert("property".into(), Json::String("expanded".into()));
                    fields.insert("value".into(), Json::Bool(open));
                }
                self.code_send(plugin, "winc/change", params);
            }
            PageEvent::ClickUrl(url) => {
                self.code_interacted(plugin);
                let params = with_tab(&[("page", page), ("url", &url)]);
                self.code_send(plugin, "winc/click", params);
            }
            PageEvent::Drop { id, paths } => {
                self.code_interacted(plugin);
                let paths = self.code_grant_files(plugin, &paths);
                if paths.is_empty() {
                    return;
                }
                let mut params = with_tab(&[("page", page), ("id", &id)]);
                if let Json::Object(fields) = &mut params {
                    let list = paths.into_iter().map(Json::String).collect();
                    fields.insert("paths".into(), Json::Array(list));
                }
                self.code_send(plugin, "winc/drop", params);
            }
            PageEvent::Paste { id, mime, data } => {
                self.code_interacted(plugin);
                let mut params = with_tab(&[("page", page), ("id", &id), ("mime", mime)]);
                if let Some(process) = self
                    .plugins
                    .as_mut()
                    .and_then(|p| p.code.running.get_mut(plugin))
                {
                    let bytes = data.len().div_ceil(3) * 4 + page.len() + id.len() + 256;
                    process.notify_with(bytes, Instant::now(), move || {
                        if let Json::Object(fields) = &mut params {
                            let text = base64::encode(&data);
                            fields.insert("data".into(), Json::String(text));
                        }
                        messages::notification("winc/paste", params)
                    });
                }
            }
            PageEvent::Key { id, key } => {
                if key != "escape" {
                    self.code_interacted(plugin);
                }
                let params = with_tab(&[("page", page), ("id", &id), ("key", key)]);
                self.code_send(plugin, "winc/key", params);
            }
            PageEvent::Input { id, value } | PageEvent::Submit { id, value } => {
                let method = if submit {
                    self.code_interacted(plugin);
                    "winc/submit"
                } else {
                    "winc/input"
                };
                let mut params = with_tab(&[("page", page), ("id", &id)]);
                if let Some(process) = self
                    .plugins
                    .as_mut()
                    .and_then(|p| p.code.running.get_mut(plugin))
                {
                    let value = value.into_text();
                    let bytes = value.capacity() + page.len() + id.len() + 256;
                    process.notify_with(bytes, Instant::now(), move || {
                        if let Json::Object(fields) = &mut params {
                            fields
                                .insert("value".into(), Json::String(Arc::unwrap_or_clone(value)));
                        }
                        messages::notification(method, params)
                    });
                }
            }
            PageEvent::Closed => {
                if !self
                    .plugins
                    .as_mut()
                    .and_then(|p| p.code.running.get_mut(plugin))
                    .is_some_and(|process| {
                        tab.is_some_and(|id| {
                            process.cancel_page_actions(id);
                            process.opened.remove(&id)
                        })
                    })
                {
                    return;
                }
                let params = with_tab(&[("page", page)]);
                self.code_send(plugin, "winc/pageClosed", params);
            }
            PageEvent::Restart => {
                if let Err(reason) = self.code_activate(plugin, true) {
                    self.code_fail_pages(plugin, &reason);
                }
            }
        }
    }
}

#[cfg(test)]
impl App {
    /// 测试用：登记插件 `plugin` 已启动 `command`，并写入输出记录的开始一行。
    pub(in crate::app) fn code_fake_start(&mut self, plugin: &str, command: &str) {
        let run = self.plugin_runtime.command_runs.running.next_run();
        let opened = self
            .plugins
            .iter()
            .flat_map(|p| p.pages.of_plugin(plugin))
            .map(|page| page.doc)
            .collect();
        if let Some(process) = self.code_fake_entry(plugin) {
            process.opened = opened;
            process.generation = run;
            process.command = command.to_owned();
            process.phase = Phase::Running;
        }
        let started = t!("plugin-log-code-started", command = command);
        self.start_plugin_log(plugin, run, &started);
    }

    /// 测试用：取出 [`App::code_fake_start`] 登记的插件 `plugin` 此后收到的消息。
    pub(in crate::app) fn code_fake_sent(&mut self, plugin: &str) -> Vec<String> {
        (self.plugins.as_mut())
            .and_then(|plugins| plugins.code.running.get_mut(plugin))
            .map(|process| std::mem::take(&mut process.sent))
            .unwrap_or_default()
    }

    /// 测试用：停止插件 `plugin` 的进程，与进程意外退出时相同。
    pub(in crate::app) fn code_fake_stop(&mut self, plugin: &str) {
        self.code_remove(plugin, true);
    }

    /// 测试用：把插件 `plugin` 下一次可以读取全文的时刻设为 `at`。
    pub(in crate::app) fn code_fake_read_ready(&mut self, plugin: &str, at: Instant) {
        let process = (self.plugins.as_mut()).and_then(|p| p.code.running.get_mut(plugin));
        if let Some(process) = process {
            process.read_ready = at;
        }
    }

    /// 测试用：把插件 `plugin` 的进程置为启动中，此后发给它的消息排入队列。
    pub(in crate::app) fn code_fake_starting(&mut self, plugin: &str) {
        if let Some(process) = self.code_fake_entry(plugin) {
            process.phase = Phase::Starting;
        }
    }

    /// 确认操作发生在页面激活后，并取走本次导航权限。
    pub(in crate::app) fn code_fake_page_grant(&mut self, plugin: &str, page: DocumentId) -> bool {
        let Some(process) = self
            .plugins
            .as_mut()
            .and_then(|p| p.code.running.get_mut(plugin))
        else {
            return false;
        };
        process.take_interaction(Instant::now())
            && process
                .edit_grant
                .as_ref()
                .is_some_and(|(_, ids)| ids.contains(&page))
    }

    /// 测试用：登记插件 `plugin` 的进程并记下当前的工作区，与 [`App::code_activate`] 相同。
    fn code_fake_entry(&mut self, plugin: &str) -> Option<&mut Process> {
        let code = &mut self.plugins.as_mut()?.code;
        if !code.running.contains_key(plugin) {
            code.begin(
                (self.editor.root(), Vec::new()),
                plugin,
                Process::new(Instant::now()),
            );
        }
        code.running.get_mut(plugin)
    }

    #[cfg(test)]
    pub(in crate::app::plugins) fn code_fake_plugin(
        &mut self,
        plugin: &str,
    ) -> Option<&mut spec::CodePlugin> {
        let plugins = self.plugins.as_mut()?;
        Some(
            plugins
                .active
                .code
                .entry(plugin.to_owned())
                .or_insert_with(|| spec::CodePlugin {
                    name: Arc::from(plugin),
                    grants: Arc::from([Permission::AllFiles]),
                    launch: spec::CodeLaunch {
                        folder: std::path::PathBuf::new(),
                        words: vec!["python3".to_owned()],
                        stamp: 0,
                    },
                    pages: Vec::new(),
                    settings: Json::Object(BTreeMap::new()),
                    secrets: Vec::new(),
                    documents: Vec::new(),
                    patterns: Vec::new(),
                    completion: None,
                    formatting: None,
                    worktrees: false,
                    messages: false,
                }),
        )
    }

    /// 测试用：登记插件 `plugin` 可用，它的主进程跟踪语言为 `documents` 的文本文档。
    pub(in crate::app) fn code_fake_documents(&mut self, plugin: &str, documents: &[&str]) {
        if let Some(code) = self.code_fake_plugin(plugin) {
            code.documents = documents.iter().map(|&each| each.to_owned()).collect();
            self.code_subscriptions();
        }
    }

    /// 测试用：让插件 `plugin` 参与语言为 `rust` 的补全，`transform` 为真时同时处理服务器的候选。
    pub(in crate::app) fn code_fake_completion(&mut self, plugin: &str, transform: bool) {
        self.code_fake_completion_with(plugin, transform, &[]);
    }

    /// 测试用：同上，并声明 `triggers` 中的触发字符。
    pub(in crate::app) fn code_fake_completion_with(
        &mut self,
        plugin: &str,
        transform: bool,
        triggers: &[&str],
    ) {
        if let Some(code) = self.code_fake_plugin(plugin) {
            code.completion = Some(winc_config::plugin::CompletionSpec {
                languages: vec!["rust".to_owned()],
                trigger_characters: triggers.iter().map(|&each| each.to_owned()).collect(),
                transform,
            });
        }
    }

    /// 为模拟进程设置已批准的权限。
    pub(in crate::app) fn code_fake_grants(&mut self, plugin: &str, grants: &[Permission]) {
        if let Some(code) = self.code_fake_plugin(plugin) {
            code.grants = grants.into();
        }
    }

    /// 测试用：解析并处理插件 `plugin` 发来的消息正文 `body`。
    pub(in crate::app) fn code_message(&mut self, plugin: &str, body: &str) {
        self.code_watch_host();
        if let Some(plugins) = &self.plugins {
            self.code_inbound(
                plugin,
                messages::decode(body.to_owned(), &plugins.code.source),
            );
        }
    }
}
