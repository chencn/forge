//! 客户端句柄、请求表与后台事件的交接。

mod files;
mod reader;
mod writer;

use std::collections::{HashMap, VecDeque};
use std::io;
#[cfg(test)]
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use ropey::Rope;

pub use files::{RemoteChange, RemoteFiles, RemoteReport, RemoteWatch};

use crate::transport::{Launch, Setup};
use crate::{
    Capabilities, Change, Completion, CompletionItem, CompletionTrigger, Diagnostics, Hover,
    InactiveRegions, Location, LogMessage, Position, Progress, RpcError,
};

/// 初始化握手的最长等待时间（15 秒），从创建客户端时算起。
///
/// 时限包含在后台准备命令的时间，其中首次取得登录环境最多等待 5 秒；其余时间供服务器加载并
/// 应答初始化请求。时限只在服务器失去响应时到达，取值偏大只推迟错误提示，不影响正常启动。
const INITIALIZE_TIMEOUT: Duration = Duration::from_secs(15);
/// 关闭握手的最长等待时间（测试中为 300 毫秒，其他环境为 3 秒）。
///
/// 服务器可在此期间结束工作并退出。时限到达后终止进程，避免关闭应用时长时间保留失去响应的服务器。
const SHUTDOWN_TIMEOUT: Duration = Duration::from_millis(if cfg!(test) { 300 } else { 3_000 });

/// 客户端为协议请求分配的标识。
pub type RequestId = i32;

/// 一次文档变更要传给服务器的内容。
#[derive(Debug)]
pub enum DocumentChanges {
    /// 按实际编辑顺序排列的增量修改。
    Incremental(Vec<Change>),
    /// 当前版本的全文，由后台线程编码。
    Full(Rope),
}

/// 应用可发起的文档请求。
#[derive(Debug)]
pub enum Request {
    /// 查询位置处的悬停说明。
    Hover(Position),
    /// 查找位置处符号的定义。
    Definition(Position),
    /// 查找指定位置处符号的实现、声明或类型定义。
    Navigate(crate::NavigationKind, Position),
    /// 查找位置处符号的引用。
    References {
        /// 查询位置。
        position: Position,
        /// 是否也查找声明。
        include_declaration: bool,
    },
    /// 请求补全候选。
    Completion {
        /// 查询位置。
        position: Position,
        /// 请求原因。
        trigger: CompletionTrigger,
    },
    /// 获取已返回候选的详情。
    Resolve(Box<CompletionItem>),
    /// 其他交互查询。
    Interactive(crate::InteractiveRequest),
    /// 任意方法的请求，参数原样写入。
    Raw {
        /// 协议方法名。
        method: String,
        /// 请求参数的 JSON 原文。
        params: String,
    },
}

/// 文档请求的结果。
#[derive(Debug)]
pub enum Response {
    /// 悬停内容，服务器没有内容时为空。
    Hover(Option<Hover>),
    /// 定义位置。
    Definition(Vec<Location>),
    /// 实现、声明或类型定义的位置。
    Navigation(Vec<Location>),
    /// 引用位置。
    References(Vec<Location>),
    /// 补全候选，服务器没有候选时为空。
    Completion(Option<Completion>),
    /// 补全候选的附加信息。
    Resolved(Box<CompletionItem>),
    /// 其他交互查询的结果。
    Interactive(crate::InteractiveResponse),
    /// 任意方法请求的 `result` 的 JSON 原文。
    Raw(Box<str>),
}

/// 请求未成功完成的原因。
#[derive(Debug)]
pub enum RequestError {
    /// 服务器返回的错误。
    Server(RpcError),
    /// 响应不符合请求的类型。
    InvalidResponse,
    /// 在限定时间内没有收到响应。
    Timeout,
    /// 当前服务器不支持该请求。
    Unsupported,
    /// 连接已关闭。
    Closed,
}

/// 服务器传给应用的事件。
#[derive(Debug)]
pub enum Event {
    /// 已发送初始化确认，应用可以打开文档和发起请求。
    Ready(Capabilities),
    /// 一个 URI 的最新诊断。
    Diagnostics(Diagnostics),
    /// 一个 URI 的最新未启用代码范围。
    InactiveRegions(InactiveRegions),
    /// 工作进度。
    Progress(Progress),
    /// 服务器的日志或提示。
    Log(LogMessage),
    /// 客户端请求的结果。
    Response {
        /// 请求标识。
        id: RequestId,
        /// 发起请求的文档 URI。
        uri: String,
        /// 发起请求时应用给出的编辑器版本号。
        revision: u64,
        /// 返回结果。
        result: Result<Response, RequestError>,
    },
    /// 服务器要求重新请求全部文档的语义标记（`workspace/semanticTokens/refresh`）。
    SemanticRefresh,
    /// 服务器要求重新请求全部文档的内联提示（`workspace/inlayHint/refresh`）。
    InlayRefresh,
    /// 服务器要求重新请求全部文档的诊断（`workspace/diagnostic/refresh`）。
    DiagnosticRefresh,
    /// Vue 语言服务器请求客户端代为执行 tsserver 命令，须以 [`Client::tsserver_response`] 回复。
    TsserverRequest(crate::TsserverRequest),
    /// 服务器请求应用文本修改。
    ApplyEdit {
        /// 必须在回应中使用的协议标识。
        id: crate::ServerRequestId,
        /// 已解码的工作区编辑。
        edit: crate::WorkspaceEdit,
    },
    /// 服务器请求显示文档或网址，须以 [`Client::reply_show_document`] 回复。
    ShowDocument {
        /// 必须在回应中使用的协议标识。
        id: crate::ServerRequestId,
        /// 已解码的请求参数。
        request: crate::ShowDocument,
    },
    /// 连接已结束。
    Stopped {
        /// 发生启动、通信或关闭错误时的说明。
        error: Option<String>,
    },
}

/// 一台服务器的非阻塞操作句柄。关闭或释放句柄时，后台线程负责回收进程。
pub struct Client {
    /// 界面句柄与后台线程共用的状态。
    shared: Arc<Shared>,
    /// 向写入线程提交操作的通道。
    send: Sender<Input>,
    /// 下一条普通请求的标识。0 和 1 分别保留给初始化和关闭握手。
    next_id: RequestId,
}

impl Client {
    /// 返回停止原因与退出码。准备命令失败时保留原始错误，不指定类别。
    pub fn termination(&self) -> (Option<Failure>, Option<i32>) {
        let state = lock(&self.shared.state);
        (state.failure, state.code)
    }

    /// 在后台准备并启动服务器，按 `setup` 初始化。每组待取事件只调用一次唤醒回调。
    ///
    /// `launch` 在后台调用，可在其中解析登录环境与查找程序；给出本机命令时以项目根目录为工作
    /// 目录启动，也可以给出调用方已启动的进程。
    ///
    /// # Errors
    ///
    /// 创建后台线程失败时返回错误。准备或启动失败通过停止事件返回。
    pub fn start(
        mut setup: Setup,
        launch: impl FnOnce() -> io::Result<Launch> + Send + 'static,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> io::Result<Self> {
        let timeout = setup.initialize_timeout.unwrap_or(INITIALIZE_TIMEOUT);
        let (client, recv) = Self::channel(wake, timeout);
        *lock(&client.shared.settings) = setup.settings.take();
        let shared = Arc::clone(&client.shared);
        let send = client.send.clone();
        std::thread::Builder::new()
            .name("winc-lsp-writer".into())
            .spawn(move || {
                let result = writer::process(setup, launch, send, &recv, &shared);
                shared.finish(result.err().map(|error| error.to_string()));
            })?;
        Ok(client)
    }

    /// 建立操作通道和共用状态，此时尚未启动后台线程。
    fn channel(
        wake: impl Fn() + Send + Sync + 'static,
        initialize_timeout: Duration,
    ) -> (Self, mpsc::Receiver<Input>) {
        let (send, recv) = mpsc::channel();
        let shared = Arc::new(Shared {
            inbox: Mutex::default(),
            waking: AtomicBool::new(false),
            wake: Box::new(wake),
            state: Mutex::new(State {
                deadline: Some(Instant::now() + initialize_timeout),
                ..State::default()
            }),
            notify: Condvar::new(),
            log: Mutex::default(),
            settings: Mutex::default(),
            #[cfg(test)]
            watch_wakeups: AtomicUsize::new(0),
            #[cfg(test)]
            watch_idle: AtomicBool::new(false),
        });
        (
            Self {
                shared,
                send,
                next_id: 2,
            },
            recv,
        )
    }

    /// 处理唤醒时取走待处理的事件，并允许下一批事件再次唤醒应用。
    pub fn drain(&self) -> Vec<Event> {
        let batch = {
            let mut inbox = lock(&self.shared.inbox);
            self.shared.waking.store(false, Ordering::Relaxed);
            std::mem::take(&mut *inbox)
        };
        let mut events = batch.events;
        events.extend(batch.diagnostics.into_values().map(Event::Diagnostics));
        events.extend(batch.inactive.into_values().map(Event::InactiveRegions));
        events
    }

    /// 返回目前保留的标准错误末尾。优先按 UTF-8 解析，Windows 上非 UTF-8 行按系统代码页回退。
    pub fn stderr(&self) -> String {
        let bytes: Vec<_> = lock(&self.shared.log).iter().copied().collect();
        decode_stderr(&bytes)
    }

    /// 返回已启动的服务器进程号，供后台采样使用。
    pub fn process_id(&self) -> Option<u32> {
        lock(&self.shared.state).pid
    }

    /// 排入文档打开通知。应在收到就绪事件后调用。
    pub fn did_open(&self, uri: String, language: String, version: i32, text: Rope) {
        let _ = self.send.send(Input::Open {
            uri,
            language,
            version,
            text,
        });
    }

    /// 排入变更通知。仅支持全文同步的服务器收到防抖后的最新版本。
    pub fn did_change(&self, uri: String, version: i32, changes: DocumentChanges) {
        let _ = self.send.send(Input::Change {
            uri,
            version,
            changes,
        });
    }

    /// 排入保存通知。协商要求附带全文时，调用方应提供保存的文本快照。
    pub fn did_save(&self, uri: String, text: Option<Rope>) {
        let _ = self.send.send(Input::Save { uri, text });
    }

    /// 排入关闭通知。
    pub fn did_close(&self, uri: String) {
        let _ = self.send.send(Input::Close(uri));
    }

    /// 发起文档请求。连接已关闭或正在关闭时返回空值。
    ///
    /// 请求时的编辑器版本号随响应返回，供调用方丢弃版本已经落后的结果。
    pub fn request(
        &mut self,
        uri: String,
        revision: u64,
        request: Request,
        timeout: Duration,
    ) -> Option<RequestId> {
        let id = self.next_id;
        self.next_id = id.checked_add(1)?;
        let deadline = Instant::now().checked_add(timeout)?;
        let pending = Pending {
            uri,
            revision,
            deadline,
            kind: request.kind(),
            sent: false,
        };
        let mut state = lock(&self.shared.state);
        if state.stopping || state.finished {
            return None;
        }
        let earlier = state
            .pending
            .values()
            .map(|item| item.deadline)
            .chain(state.deadline)
            .all(|other| deadline < other);
        state.pending.insert(id, pending);
        if self.send.send(Input::Request { id, request }).is_err() {
            state.pending.remove(&id);
            return None;
        }
        drop(state);
        if earlier {
            self.shared.notify.notify_one();
        }
        Some(id)
    }

    /// 取消请求并丢弃之后到达的响应。已取出的响应由调用方按标识判断是否仍可使用。
    pub fn cancel(&self, id: RequestId) {
        let mut state = lock(&self.shared.state);
        if let Some(pending) = state.pending.remove(&id) {
            let empty = state.pending.is_empty();
            drop(state);
            if empty {
                self.shared.notify.notify_one();
            }
            if pending.sent {
                let _ = self.send.send(Input::Cancel(id));
            }
        }
    }

    /// 向服务器报告工作区修改的处理结果。
    pub fn reply_edit(&self, id: crate::ServerRequestId, result: Result<(), String>) {
        let _ = self.send.send(Input::EditReply(id, result));
    }

    /// 向服务器报告是否已显示请求的文档。
    pub fn reply_show_document(&self, id: crate::ServerRequestId, success: bool) {
        let _ = self.send.send(Input::Reply(show_reply(&id, success)));
    }

    /// 以 `request` 的序号回复 Vue 服务器的 tsserver 请求；`body` 为应答体的 JSON 原文，执行失败时
    /// 为 `None`。Vue 服务器等待回复才继续处理当前请求，因此失败时同样回复。
    pub fn tsserver_response(&self, request: &crate::TsserverRequest, body: Option<&str>) {
        let body = body.unwrap_or("null");
        let pair = format!("[{},{body}]", request.id);
        let params = if request.nested {
            format!("[{pair}]")
        } else {
            pair
        };
        let message =
            format!(r#"{{"jsonrpc":"2.0","method":"tsserver/response","params":{params}}}"#);
        let _ = self.send.send(Input::Reply(message));
    }

    /// 改用设置 `settings`（JSON 对象的原文，调用方保证其合法；`None` 为没有设置）：之后服务器的
    /// 查询按新的设置应答，并通知服务器设置已变化；尚未初始化时在初始化后通知。
    pub fn configure(&self, settings: Option<String>) {
        *lock(&self.shared.settings) = settings;
        let _ = self.send.send(Input::Configure);
    }

    /// 发起关闭握手。服务器在时限内没有退出时，后台线程会终止进程。
    pub fn shutdown(&self) {
        let mut state = lock(&self.shared.state);
        if !state.stopping && !state.finished {
            state.stopping = true;
            let deadline = Instant::now() + SHUTDOWN_TIMEOUT;
            state.deadline = Some(state.deadline.map_or(deadline, |old| old.min(deadline)));
            drop(state);
            self.shared.notify.notify_one();
            let _ = self.send.send(Input::Shutdown);
        }
    }
}

impl Drop for Client {
    /// 释放句柄时发起关闭，由后台线程回收进程。
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// 读取线程解码响应时使用的请求类型。
#[derive(Clone, Copy)]
enum ResponseKind {
    /// 悬停说明。
    Hover,
    /// 定义位置。
    Definition,
    /// 实现、声明或类型定义的位置。
    Navigation,
    /// 引用位置。
    References,
    /// 补全列表。
    Completion,
    /// 补全候选详情。
    Resolved,
    /// 其他交互查询的响应。
    Interactive(crate::protocol::InteractiveKind),
    /// 保留结果原文的响应。
    Raw,
}

impl Request {
    /// 返回解码这类请求的响应所需的类型。
    fn kind(&self) -> ResponseKind {
        match self {
            Self::Hover(_) => ResponseKind::Hover,
            Self::Definition(_) => ResponseKind::Definition,
            Self::Navigate(..) => ResponseKind::Navigation,
            Self::References { .. } => ResponseKind::References,
            Self::Completion { .. } => ResponseKind::Completion,
            Self::Resolve(_) => ResponseKind::Resolved,
            Self::Interactive(request) => ResponseKind::Interactive(request.kind()),
            Self::Raw { .. } => ResponseKind::Raw,
        }
    }
}

/// 一条尚未结束的普通请求。
struct Pending {
    /// 发起请求的文档 URI。
    uri: String,
    /// 发起请求时的编辑器版本号。
    revision: u64,
    /// 从请求排入通道时算起的截止时刻。
    deadline: Instant,
    /// 用于解码响应的类型。
    kind: ResponseKind,
    /// 写入线程是否已取出请求准备发送。
    sent: bool,
}

impl Pending {
    /// 将请求的文档和版本信息与结果一并交给应用。
    fn response(self, id: RequestId, result: Result<Response, RequestError>) -> Event {
        Event::Response {
            id,
            uri: self.uri,
            revision: self.revision,
            result,
        }
    }
}

/// 服务器停止的原因，原始错误另随停止事件返回。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// 操作系统无法启动进程。
    Launch,
    /// 初始化或关闭握手超时。
    Timeout,
    /// 服务器拒绝初始化。
    Rejected,
    /// 初始化应答没有有效的能力声明。
    Capabilities,
    /// 协议帧或关闭应答无效。
    Protocol,
    /// 进程退出或关闭输出。
    Exited,
    /// 读写或进程监控失败。
    Transport,
}

/// 客户端与工作线程共同维护的连接状态。
#[derive(Default)]
struct State {
    failure: Option<Failure>,
    code: Option<i32>,
    /// 正在运行的子进程号。
    pid: Option<u32>,
    /// 尚未响应、取消或超时的普通请求，按协议标识索引。
    pending: HashMap<RequestId, Pending>,
    /// 初始化或关闭握手的截止时刻。就绪期间没有握手时限。
    deadline: Option<Instant>,
    /// 应用是否已发起关闭。
    stopping: bool,
    /// 后台工作是否已结束。
    finished: bool,
    /// 服务器是否支持获取补全候选详情。
    resolve: bool,
    /// 写入线程是否已结束以及是否正常退出。
    writer_done: Option<bool>,
    /// 标准错误管道是否已读至末尾。
    stderr_closed: bool,
}

/// 等待应用取走的一批服务器事件。
#[derive(Default)]
struct Inbox {
    /// 按入队次序排列、不按 URI 合并的事件。
    events: Vec<Event>,
    /// 每个文档 URI 最近一次发布的诊断。
    diagnostics: HashMap<String, Diagnostics>,
    /// 每个文档 URI 最近一次发布的未启用代码范围。
    inactive: HashMap<String, InactiveRegions>,
}

/// 句柄和后台线程共用的事件、连接状态及日志。
struct Shared {
    /// 等待派发给应用的事件。
    inbox: Mutex<Inbox>,
    /// 本批事件是否已安排唤醒。在持有收件队列锁时读写。
    waking: AtomicBool,
    /// 通知应用取走事件的回调，在释放队列锁后调用。
    wake: Box<dyn Fn() + Send + Sync>,
    /// 请求表与连接的生命周期状态。
    state: Mutex<State>,
    /// 状态、时限或管道变化时唤醒监控线程。
    notify: Condvar,
    /// 服务器标准错误的最近一段原始字节。
    log: Mutex<VecDeque<u8>>,
    /// 服务器查询的设置的 JSON 原文（见 [`Setup::settings`]）：创建客户端时填入，由
    /// [`Client::configure`] 更新。
    settings: Mutex<Option<String>>,
    /// 测试中统计监控线程的唤醒次数。
    #[cfg(test)]
    watch_wakeups: AtomicUsize,
    /// 测试中标记监控线程是否已进入无时限阻塞等待。
    #[cfg(test)]
    watch_idle: AtomicBool,
}

impl Shared {
    /// 入队一条事件。诊断和未启用代码范围分别按 URI 替换，本批仅在首次入队时安排唤醒。
    fn push(&self, event: Event) {
        let (wake, superseded) = {
            let mut inbox = lock(&self.inbox);
            let superseded = match event {
                Event::Diagnostics(diagnostics) => inbox
                    .diagnostics
                    .insert(diagnostics.uri.clone(), diagnostics)
                    .map(Event::Diagnostics),
                Event::InactiveRegions(regions) => inbox
                    .inactive
                    .insert(regions.uri.clone(), regions)
                    .map(Event::InactiveRegions),
                event => {
                    inbox.events.push(event);
                    None
                }
            };
            (!self.waking.swap(true, Ordering::Relaxed), superseded)
        };
        drop(superseded);
        if wake {
            (self.wake)();
        }
    }

    /// 移出所有到期的请求，为已由写入线程取出的请求排入取消通知，并报告超时。
    fn expire(&self, send: &Sender<Input>, now: Instant) {
        let expired: Vec<_> = lock(&self.state)
            .pending
            .extract_if(|_, p| p.deadline <= now)
            .collect();
        for (id, pending) in expired {
            if pending.sent {
                let _ = send.send(Input::Cancel(id));
            }
            self.push(pending.response(id, Err(RequestError::Timeout)));
        }
    }

    /// 标记连接结束，为未完成的请求报告连接关闭，再发出停止事件。
    fn finish(&self, error: Option<String>) {
        let pending = {
            let mut state = lock(&self.state);
            state.finished = true;
            state.pid = None;
            std::mem::take(&mut state.pending)
        };
        for (id, pending) in pending {
            self.push(pending.response(id, Err(RequestError::Closed)));
        }
        self.push(Event::Stopped { error });
    }
}

/// 应用及读取线程、文件监视线程交给写入线程的操作。
enum Input {
    /// 打开文档。
    Open {
        /// 文档 URI。
        uri: String,
        /// 文档的协议语言标识。
        language: String,
        /// 协议文档版本。
        version: i32,
        /// 打开时的全文快照。
        text: Rope,
    },
    /// 更新文档内容。
    Change {
        /// 文档 URI。
        uri: String,
        /// 协议文档版本。
        version: i32,
        /// 按顺序发送的编辑或整份文本快照。
        changes: DocumentChanges,
    },
    /// 通知文档已保存。
    Save {
        /// 文档 URI。
        uri: String,
        /// 保存时的文本快照。可按协商结果省略。
        text: Option<Rope>,
    },
    /// 关闭指定 URI 的文档。
    Close(String),
    /// 发出已登记的文档请求。
    Request {
        /// 操作通道中的请求标识。
        id: RequestId,
        /// 请求的方法和参数。
        request: Request,
    },
    /// 按协议请求标识发送取消通知。
    Cancel(RequestId),
    /// 开始关闭握手。
    Shutdown,
    /// 初始化响应解出的服务器能力或错误说明。
    Initialized(Result<Capabilities, (Failure, String)>),
    /// 关闭响应的确认或错误说明。
    ShutdownReply(Result<(), (Failure, String)>),
    /// 要发给服务器的请求响应或通知，已编码为 JSON。
    Reply(String),
    /// 待编码的工作区编辑应答。
    EditReply(crate::ServerRequestId, Result<(), String>),
    /// 已编码的文件变化通知。
    Watched(String),
    /// 设置已更新，通知服务器。
    Configure,
    /// 读取结束或收集线程发现连接无法继续。
    Closed(io::Result<()>),
}

/// 编码显示文档请求的应答 `ShowDocumentResult`。
fn show_reply(id: &crate::ServerRequestId, success: bool) -> String {
    format!(
        r#"{{"jsonrpc":"2.0","id":{},"result":{{"success":{success}}}}}"#,
        id.0
    )
}

/// 取得互斥锁。锁中毒时仍取出受保护的状态，以便继续清理。
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// 等待条件变量唤醒。锁中毒时仍取出受保护的状态，以便继续清理。
fn wait_condvar<'a, T>(condvar: &Condvar, guard: MutexGuard<'a, T>) -> MutexGuard<'a, T> {
    condvar.wait(guard).unwrap_or_else(PoisonError::into_inner)
}

/// 在限定时间内等待条件变量唤醒。锁中毒时仍取出受保护的状态，以便继续清理。
fn wait_timeout<'a, T>(
    condvar: &Condvar,
    guard: MutexGuard<'a, T>,
    duration: Duration,
) -> MutexGuard<'a, T> {
    condvar
        .wait_timeout(guard, duration)
        .unwrap_or_else(PoisonError::into_inner)
        .0
}

/// 解码语言服务器标准错误日志：优先按 UTF-8 解析；Windows 上非 UTF-8 行按 OEM/ANSI 代码页
/// 回退，按行处理以避免环形截断落在多字节字符中间时整块回退。
#[cfg_attr(windows, allow(unsafe_code))]
fn decode_stderr(bytes: &[u8]) -> String {
    if let Ok(text) = std::str::from_utf8(bytes) {
        return text.to_owned();
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Globalization::{
            CP_ACP, CP_OEMCP, CP_UTF8, GetACP, GetOEMCP, MB_ERR_INVALID_CHARS, MultiByteToWideChar,
        };

        let decode_cp = |chunk: &[u8], codepage: u32| -> Option<String> {
            let len = i32::try_from(chunk.len()).ok()?;
            // SAFETY: `chunk.as_ptr()` 在 `len` 字节内有效，输出指针为 null 且长度为 0 时仅查询所需宽字符数。
            let needed = unsafe {
                MultiByteToWideChar(
                    codepage,
                    MB_ERR_INVALID_CHARS,
                    chunk.as_ptr(),
                    len,
                    std::ptr::null_mut(),
                    0,
                )
            };
            if needed <= 0 {
                return None;
            }
            let mut wide = vec![0u16; needed as usize];
            // SAFETY: `chunk` 在 `len` 字节内有效，`wide` 已分配 `needed` 个 `u16` 元素可写入。
            let written = unsafe {
                MultiByteToWideChar(
                    codepage,
                    MB_ERR_INVALID_CHARS,
                    chunk.as_ptr(),
                    len,
                    wide.as_mut_ptr(),
                    needed,
                )
            };
            if written <= 0 {
                return None;
            }
            wide.truncate(written as usize);
            String::from_utf16(&wide).ok()
        };
        // SAFETY: `GetOEMCP` 不接受指针参数，仅读取系统 OEM 代码页编号。
        let oem = unsafe { GetOEMCP() };
        // SAFETY: `GetACP` 不接受指针参数，仅读取系统 ANSI 代码页编号。
        let acp = unsafe { GetACP() };
        let mut out = String::with_capacity(bytes.len());
        for chunk in bytes.split_inclusive(|&b| b == b'\n') {
            if let Ok(text) = std::str::from_utf8(chunk) {
                out.push_str(text);
                continue;
            }
            let decoded = (oem != CP_UTF8)
                .then(|| decode_cp(chunk, CP_OEMCP))
                .flatten()
                .or_else(|| {
                    (acp != CP_UTF8 && acp != oem)
                        .then(|| decode_cp(chunk, CP_ACP))
                        .flatten()
                });
            match decoded {
                Some(text) => out.push_str(&text),
                None => out.push_str(&String::from_utf8_lossy(chunk)),
            }
        }
        out
    }
    #[cfg(not(windows))]
    {
        String::from_utf8_lossy(bytes).into_owned()
    }
}

#[cfg(test)]
mod tests;
