//! 调试会话：适配器的事件、停下时的调用栈和变量。
//!
//! 一次调试有一个主会话。适配器可以请求为另一个进程开始子会话，例如 JavaScript 的每个进程各是一个
//! 子会话，它们使用与同一个适配器的另一个连接。主会话结束时子会话随之结束。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use winc_config::Json;
use winc_editor::format::ToolPlace;
use winc_editor::shell::LspPlace;
use winc_lsp::dap::{
    Breakpoint, Capabilities, Client, Event, Frame, MAX_ITEMS, Reply, Request, RequestId, Scope,
    Thread, Variable,
};

use super::launch::{Adapter, app_path, run_cwd};
use super::*;

/// 一次唤醒中处理的事件数上限，其余的下一次再处理，不长时间占用界面线程。
const EVENTS: usize = 200;

/// 会话的状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum State {
    /// 适配器正在启动，或正在设置断点。
    Starting,
    /// 程序正在运行。
    Running,
    /// 程序停下，`text` 是原因的说明。
    Stopped { text: Option<String> },
    /// 已请求结束，等待适配器应答。
    Ending,
}

/// 等待应答的请求的用途。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Purpose {
    Initialize,
    Launch,
    /// 断点列表，对应 [`Session::sent`] 中的一项。
    Breakpoints,
    Threads,
    /// 线程的调用栈。
    Stack(i64),
    /// 选中的栈帧的变量分组。
    Scopes,
    /// 编号为此值的节点的成员。
    Variables(u64),
    /// 继续或单步执行。
    Resume,
    Disconnect,
}

/// 变量列表中的一行，按树的先序排列。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Node {
    id: u64,
    /// 缩进的层数，变量分组为 0。
    pub depth: usize,
    pub name: String,
    pub value: String,
    pub kind: Option<String>,
    /// 取成员的编号，0 表示没有成员。
    pub reference: i64,
    pub open: bool,
    /// 说明成员没有全部列出的一行。
    pub more: bool,
}

/// 调用栈列表中的一行。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Row {
    /// 第几个会话，只有一个会话有线程时不列出。
    Session(usize),
    /// 第几个线程，只有一个线程时不列出。
    Thread(usize),
    /// 选中的线程的第几个栈帧。
    Frame(usize),
}

/// 一个调试会话。
pub(super) struct Session {
    client: Client,
    pub entry: DebugEntry,
    adapter: Adapter,
    /// 启动请求的参数。
    arguments: String,
    capabilities: Capabilities,
    /// 适配器是否应答过初始化：没有时多半没有安装。
    ready: bool,
    pub state: State,
    waiting: HashMap<RequestId, Purpose>,
    /// 已发出、还没有应答的断点：请求、文件和各行。
    sent: HashMap<RequestId, (PathBuf, Vec<usize>)>,
    /// 最近一次发往适配器的断点行号，用于编辑文本后检测行号变化并自动同步。
    synced: HashMap<PathBuf, Vec<usize>>,
    /// 适配器给断点的编号对应的文件和行。
    placed: HashMap<i64, (PathBuf, usize)>,
    /// 告知过断点的文件，和其中没有被接受的行。
    rejected: HashMap<PathBuf, Vec<usize>>,
    /// 适配器请求过在终端中启动程序。
    pub terminal: bool,
    pub threads: Vec<Thread>,
    /// 选中的线程。
    thread: Option<i64>,
    pub frames: Vec<Frame>,
    /// 选中的栈帧的下标。
    pub frame: usize,
    /// 程序停在的位置：文档路径和行。
    at: Option<(PathBuf, usize)>,
    pub nodes: Vec<Node>,
    /// 停下后新读取的变量，读齐已展开的各层后换上。
    next: Option<Vec<Node>>,
    /// 展开的节点的路径，程序再次停下时按它展开。
    opened: HashSet<String>,
    ids: u64,
    /// 列出的调用栈是上一次停下时的。
    pub stack_stale: bool,
    /// 列出的变量是上一次停下时的。
    pub stale: bool,
}

/// 把 `text` 写成 JSON 字符串。
fn quoted(text: &str) -> String {
    Json::String(text.to_owned()).compact()
}

/// 返回列表中第 `at` 个节点的路径：各级上级的名字和它自己的名字，以 NUL 分隔。
fn node_path(nodes: &[Node], at: usize) -> String {
    let mut names = Vec::new();
    let mut depth = usize::MAX;
    for node in nodes[..=at].iter().rev() {
        if node.depth < depth {
            names.push(node.name.as_str());
            depth = node.depth;
        }
    }
    names.reverse();
    names.join("\0")
}

/// 返回第 `at` 个节点之后第一个不是它的下级的位置。
fn subtree_end(nodes: &[Node], at: usize) -> usize {
    let depth = nodes[at].depth;
    let inside = nodes[at + 1..].iter().take_while(|node| node.depth > depth);
    at + 1 + inside.count()
}

impl Session {
    /// 以刚建立的连接开始会话，发出初始化请求。
    pub fn new(client: Client, entry: DebugEntry, adapter: Adapter, arguments: String) -> Self {
        let mut session = Self {
            client,
            entry,
            adapter,
            arguments,
            capabilities: Capabilities::default(),
            ready: false,
            state: State::Starting,
            waiting: HashMap::new(),
            sent: HashMap::new(),
            synced: HashMap::new(),
            placed: HashMap::new(),
            rejected: HashMap::new(),
            terminal: false,
            threads: Vec::new(),
            thread: None,
            frames: Vec::new(),
            frame: 0,
            at: None,
            nodes: Vec::new(),
            next: None,
            opened: HashSet::new(),
            ids: 0,
            stack_stale: false,
            stale: false,
        };
        let arguments = format!(
            r#"{{"clientID":"forge","clientName":"Forge","adapterID":{},"pathFormat":"path","linesStartAt1":true,"columnsStartAt1":true,"supportsRunInTerminalRequest":true,"supportsStartDebuggingRequest":true,"supportsVariableType":true}}"#,
            quoted(&session.adapter.declared.name)
        );
        session.ask(Request::Initialize, &arguments, Purpose::Initialize);
        session
    }

    /// 同步终止适配器进程。
    pub(super) fn shutdown(&mut self) {
        self.client.shutdown();
    }

    fn ask(&mut self, request: Request, arguments: &str, purpose: Purpose) -> RequestId {
        let id = self.client.request(request, arguments);
        self.waiting.insert(id, purpose);
        id
    }

    /// 丢弃与停下时的状态有关的请求：应答到达时不再处理。
    fn forget_stop(&mut self) {
        self.waiting.retain(|_, purpose| {
            !matches!(
                purpose,
                Purpose::Threads | Purpose::Stack(_) | Purpose::Scopes | Purpose::Variables(_)
            )
        });
        self.next = None;
    }

    /// 读取选中的栈帧的变量。
    fn ask_scopes(&mut self) {
        self.waiting
            .retain(|_, purpose| !matches!(purpose, Purpose::Scopes | Purpose::Variables(_)));
        self.next = None;
        if let Some(frame) = self.frames.get(self.frame) {
            let arguments = format!(r#"{{"frameId":{}}}"#, frame.id);
            self.ask(Request::Scopes, &arguments, Purpose::Scopes);
        }
    }

    fn ask_stack(&mut self, thread: i64) {
        self.thread = Some(thread);
        let arguments = format!(r#"{{"threadId":{thread},"startFrame":0,"levels":{MAX_ITEMS}}}"#);
        self.ask(Request::StackTrace, &arguments, Purpose::Stack(thread));
    }

    fn ask_variables(&mut self, node: u64, reference: i64) {
        let arguments =
            format!(r#"{{"variablesReference":{reference},"start":0,"count":{MAX_ITEMS}}}"#);
        self.ask(Request::Variables, &arguments, Purpose::Variables(node));
    }

    /// 换上变量分组 `scopes`：第一个分组展开，其余的按上一次的状态展开。
    fn show_scopes(&mut self, scopes: Vec<Scope>) {
        let mut nodes = Vec::new();
        for (index, scope) in scopes.into_iter().enumerate() {
            let first = index == 0 && !scope.expensive;
            self.ids += 1;
            let open = scope.reference > 0 && (first || self.opened.contains(&scope.name));
            nodes.push(Node {
                id: self.ids,
                depth: 0,
                name: scope.name,
                value: String::new(),
                kind: None,
                reference: scope.reference,
                open,
                more: false,
            });
            if open {
                self.ask_variables(self.ids, scope.reference);
            }
        }
        self.next = Some(nodes);
        self.settle();
    }

    /// 在节点 `id` 之下列出成员 `variables`，展开过的成员随即读取。
    fn show_variables(&mut self, id: u64, variables: Vec<Variable>) {
        let mut nodes = match self.next.take() {
            Some(nodes) => nodes,
            None => self.nodes.clone(),
        };
        if let Some(at) = nodes.iter().position(|node| node.id == id && node.open) {
            let depth = nodes[at].depth + 1;
            let path = node_path(&nodes, at);
            let cut = variables.len() >= MAX_ITEMS;
            let mut children = Vec::with_capacity(variables.len() + 1);
            for variable in variables {
                self.ids += 1;
                let open = variable.reference > 0
                    && self.opened.contains(&format!("{path}\0{}", variable.name));
                if open {
                    self.ask_variables(self.ids, variable.reference);
                }
                children.push(Node {
                    id: self.ids,
                    depth,
                    name: variable.name,
                    value: variable.value,
                    kind: variable.kind,
                    reference: variable.reference,
                    open,
                    more: false,
                });
            }
            if cut {
                self.ids += 1;
                children.push(Node {
                    id: self.ids,
                    depth,
                    name: String::new(),
                    value: String::new(),
                    kind: None,
                    reference: 0,
                    open: false,
                    more: true,
                });
            }
            let end = subtree_end(&nodes, at);
            nodes.splice(at + 1..end, children);
        }
        self.next = Some(nodes);
        self.settle();
    }

    /// 没有等待中的变量时换上新读取的列表。
    fn settle(&mut self) {
        if !(self.waiting.values()).any(|p| matches!(p, Purpose::Variables(_)))
            && let Some(nodes) = self.next.take()
        {
            self.nodes = nodes;
            self.stale = false;
        }
    }

    /// 展开或收起第 `at` 个节点。
    fn toggle_node(&mut self, at: usize) {
        if self.next.is_some() || self.nodes.get(at).is_none_or(|node| node.reference <= 0) {
            return;
        }
        let path = node_path(&self.nodes, at);
        if self.nodes[at].open {
            self.opened.remove(&path);
            self.nodes[at].open = false;
            let end = subtree_end(&self.nodes, at);
            self.nodes.drain(at + 1..end);
        } else {
            self.opened.insert(path);
            self.nodes[at].open = true;
            let (id, reference) = (self.nodes[at].id, self.nodes[at].reference);
            self.ask_variables(id, reference);
        }
    }

    /// 返回调用栈列表的各行：线程，选中的线程之下是它的栈帧。
    pub fn rows(&self) -> Vec<Row> {
        let frames = (0..self.frames.len()).map(Row::Frame);
        if self.threads.len() < 2 {
            return frames.collect();
        }
        let mut rows = Vec::with_capacity(self.threads.len() + self.frames.len());
        for (index, thread) in self.threads.iter().enumerate() {
            rows.push(Row::Thread(index));
            if Some(thread.id) == self.thread {
                rows.extend(frames.clone());
            }
        }
        rows
    }

    /// 选中的线程的编号。
    pub fn thread(&self) -> Option<i64> {
        self.thread
    }

    /// 列出的变量是否是上一次停下时的，或另一个栈帧的。
    pub fn variables_stale(&self) -> bool {
        self.stale
            || self.next.is_some()
            || (self.waiting.values()).any(|purpose| *purpose == Purpose::Scopes)
    }

    /// 不再列出变量。
    fn clear_variables(&mut self) {
        self.next = None;
        self.nodes.clear();
    }

    /// 文件 `path` 的断点是否告知过适配器，包括还没有应答的。
    fn knows(&self, path: &Path) -> bool {
        self.rejected.contains_key(path) || self.sent.values().any(|(sent, _)| sent == path)
    }

    /// 程序是否停下。
    pub fn stopped(&self) -> bool {
        matches!(self.state, State::Stopped { .. })
    }

    /// 把文件 `path` 的断点 `lines` 告知适配器，代替此前告知的。文件不在会话所在的主机上时不做
    /// 任何事。
    fn send_breakpoints(&mut self, path: &Path, lines: &[usize]) {
        if !self.ready || !same_host(path, &self.entry.folder) {
            return;
        }
        if lines.is_empty() {
            self.synced.remove(path);
        } else {
            self.synced.insert(path.to_path_buf(), lines.to_vec());
        }
        let list: Vec<String> = (lines.iter())
            .map(|line| format!(r#"{{"line":{}}}"#, line + 1))
            .collect();
        let arguments = format!(
            r#"{{"source":{{"path":{}}},"breakpoints":[{}]}}"#,
            quoted(&host_text(path)),
            list.join(",")
        );
        self.sent.retain(|_, (sent, _)| sent != path);
        let id = self.ask(Request::SetBreakpoints, &arguments, Purpose::Breakpoints);
        self.sent.insert(id, (path.to_path_buf(), lines.to_vec()));
    }

    /// 记下适配器对请求 `id` 中各断点的判断，请求失败时都没有被接受。已有更新的请求时不做任何事。
    fn breakpoints_set(&mut self, id: RequestId, list: Option<&[Breakpoint]>) {
        let Some((path, lines)) = self.sent.remove(&id) else {
            return;
        };
        let Some(list) = list else {
            self.rejected.insert(path, lines);
            return;
        };
        // 断点与上一次相同时，有的适配器不再逐个列出，保留此前已知的判断；首次应答返回空表或
        // 条目不足时，把未返回确认的行记为未接受，避免丢失该文件的断点记录。
        if list.is_empty() && !lines.is_empty() && self.rejected.contains_key(&path) {
            return;
        }
        self.placed.retain(|_, (placed, _)| *placed != path);
        let mut rejected = Vec::new();
        for (index, line) in lines.into_iter().enumerate() {
            match list.get(index) {
                Some(breakpoint) => {
                    if let Some(id) = breakpoint.id {
                        self.placed.insert(id, (path.clone(), line));
                    }
                    if !breakpoint.verified {
                        rejected.push(line);
                    }
                }
                None => rejected.push(line),
            }
        }
        self.rejected.insert(path, rejected);
    }

    /// 适配器在运行途中接受或拒绝了断点。
    fn place_breakpoint(&mut self, breakpoint: &Breakpoint) {
        let Some((path, line)) = breakpoint.id.and_then(|id| self.placed.get(&id)) else {
            return;
        };
        let rejected = self.rejected.entry(path.clone()).or_default();
        rejected.retain(|other| other != line);
        if !breakpoint.verified {
            rejected.push(*line);
        }
    }
}

impl Debugger {
    /// 正在显示的会话。
    pub(super) fn focused(&self) -> Option<&Session> {
        self.sessions.get(self.focus)
    }

    fn focused_mut(&mut self) -> Option<&mut Session> {
        self.sessions.get_mut(self.focus)
    }

    /// 返回会话的状态，没有会话时返回 `None`。
    pub fn state(&self) -> Option<&State> {
        self.state_at(self.focus)
    }

    /// 返回第 `at` 个会话的状态，主会话正在结束时各会话都算正在结束。
    fn state_at(&self, at: usize) -> Option<&State> {
        match &self.sessions.first()?.state {
            State::Ending => Some(&State::Ending),
            _ => self.sessions.get(at).map(|session| &session.state),
        }
    }

    /// 返回调用栈列表的各行：有线程的会话多于一个时列出会话，正在显示的会话之下是它的线程和栈帧。
    pub fn rows(&self) -> Vec<Row> {
        let listed =
            |(index, session): &(usize, &Session)| *index > 0 || !session.threads.is_empty();
        let shown = self.focused().map_or_else(Vec::new, Session::rows);
        if self.sessions.iter().enumerate().filter(listed).count() < 2 {
            return shown;
        }
        let mut rows = Vec::with_capacity(self.sessions.len() + shown.len());
        for (index, _) in self.sessions.iter().enumerate().filter(listed) {
            rows.push(Row::Session(index));
            if index == self.focus {
                rows.extend_from_slice(&shown);
            }
        }
        rows
    }
}

impl App {
    /// 处理适配器交来的事件，各会话轮流处理一个。
    pub(in crate::app) fn poll_debug(&mut self) {
        self.sync_debug_breakpoints();
        let (mut at, mut idle) = (0, 0);
        for _ in 0..EVENTS {
            // 连续询问过每个会话都没有事件时结束。
            let event = loop {
                if idle >= self.debug.sessions.len() {
                    self.request_redraw();
                    return;
                }
                at %= self.debug.sessions.len();
                match self.debug.sessions[at].client.poll() {
                    Some(event) => break event,
                    None => (at, idle) = (at + 1, idle + 1),
                }
            };
            self.debug_event(at, event);
            (at, idle) = (at + 1, 0);
        }
        if let Some(proxy) = &self.link.proxy {
            let _ = proxy.send_event(UserEvent::Debug);
        }
        self.request_redraw();
    }

    /// 处理第 `at` 个会话的事件。
    fn debug_event(&mut self, at: usize, event: Event) {
        let ending = self.debug.state_at(at) == Some(&State::Ending);
        let Some(session) = self.debug.sessions.get_mut(at) else {
            return;
        };
        match event {
            Event::Reply { id, result, .. } => {
                if let Some(purpose) = session.waiting.remove(&id) {
                    self.debug_reply(at, id, purpose, result);
                }
            }
            Event::Initialized => self.configure_debugger(at),
            Event::Stopped {
                thread,
                reason,
                text,
            } => {
                let text = match reason.as_str() {
                    "exception" | "signal" => text.or(Some(reason)),
                    _ => None,
                };
                self.debuggee_stopped(at, thread, text);
            }
            Event::Continued => self.debug_resumed(at),
            Event::Output { text, error } => self.debug.print(&text, error),
            Event::Breakpoint(breakpoint) => session.place_breakpoint(&breakpoint),
            Event::Exited(code) => {
                let text = t!("debug-exited", code = code);
                self.debug.note(&text, code != 0 && !ending);
            }
            Event::Terminated if at > 0 => {
                // 主会话等子会话都请求过断开才应答，适配器应答之后才能关闭连接。
                if session.state != State::Ending {
                    session.state = State::Ending;
                    session.forget_stop();
                    session.at = None;
                    session.ask(Request::Disconnect, "{}", Purpose::Disconnect);
                }
            }
            Event::Terminated => {
                if !ending {
                    self.end_debugging();
                }
            }
            Event::RunInTerminal(run) => {
                if ending {
                    session
                        .client
                        .answer(run.ask, Some("the session is ending"));
                    return;
                }
                session.client.answer(run.ask, None);
                let root = &mut self.debug.sessions[0];
                root.terminal = true;
                let folder = root.entry.folder.clone();
                let name = debuggee_tab(&root.entry);
                let cwd = run_cwd(&folder, &run.cwd);
                self.run_debuggee(&folder, name, &run.args, cwd, run.env);
            }
            Event::StartDebugging(start) => {
                if ending {
                    let error = Some("the session is ending");
                    session.client.answer(start.ask, error);
                    return;
                }
                let client = match session.client.join(start.port) {
                    Ok(client) => client,
                    Err(error) => {
                        session.client.answer(start.ask, Some(&error.to_string()));
                        return;
                    }
                };
                session.client.answer(start.ask, None);
                let mut entry = session.entry.clone();
                entry.config.name = start.name;
                entry.config.attach = start.attach;
                let adapter = session.adapter.clone();
                let child = Session::new(client, entry, adapter, start.arguments);
                self.debug.sessions.push(child);
                if self.debug.focus == 0 && !self.debug.sessions[0].stopped() {
                    self.debug.focus = self.debug.sessions.len() - 1;
                }
            }
            Event::Closed(error) if at > 0 => {
                if let Some(error) = error
                    .filter(|text| !text.is_empty() && !ending && session.state != State::Ending)
                {
                    self.debug.note(&error, true);
                }
                self.close_child_session(at);
            }
            Event::Closed(error) => {
                if let Some(error) = error.filter(|_| !ending) {
                    self.report_debug_failure(&error);
                }
                self.stop_debuggee();
                self.finish_debugging();
            }
        }
    }

    /// 处理第 `at` 个会话的请求 `id` 的应答。
    fn debug_reply(
        &mut self,
        at: usize,
        id: RequestId,
        purpose: Purpose,
        result: Result<Reply, String>,
    ) {
        let Some(session) = self.debug.sessions.get_mut(at) else {
            return;
        };
        match (purpose, result) {
            (Purpose::Initialize, Ok(reply)) => {
                if let Reply::Capabilities(capabilities) = reply {
                    session.capabilities = capabilities;
                }
                session.ready = true;
                let request = if session.entry.config.attach {
                    Request::Attach
                } else {
                    Request::Launch
                };
                let arguments = std::mem::take(&mut session.arguments);
                session.ask(request, &arguments, Purpose::Launch);
            }
            (Purpose::Initialize | Purpose::Launch, Err(error)) => {
                if at > 0 {
                    self.debug.note(&error, true);
                    self.close_child_session(at);
                } else if session.state != State::Ending {
                    self.report_debug_failure(&error);
                    self.end_debugging();
                }
            }
            (Purpose::Launch, Ok(_)) => {
                if session.state == State::Starting {
                    session.state = State::Running;
                }
            }
            (Purpose::Breakpoints, Ok(Reply::Breakpoints(list))) => {
                session.breakpoints_set(id, Some(&list));
            }
            (Purpose::Breakpoints, _) => session.breakpoints_set(id, None),
            (Purpose::Threads, Ok(Reply::Threads(threads))) => {
                session.threads = threads;
                // 线程列表截断时仍按停下事件中的编号列出该线程及其调用栈。
                if let Some(id) = session.thread
                    && session.threads.len() == MAX_ITEMS
                    && !session.threads.iter().any(|thread| thread.id == id)
                {
                    let name = id.to_string();
                    session.threads.insert(0, Thread { id, name });
                }
                if session.thread.is_none()
                    && let Some(thread) = session.threads.first()
                {
                    let thread = thread.id;
                    session.ask_stack(thread);
                }
            }
            (Purpose::Stack(thread), Ok(Reply::Frames(frames))) => {
                if session.thread == Some(thread) {
                    session.frames = frames;
                    session.stack_stale = false;
                    if session.frames.is_empty() {
                        session.clear_variables();
                        session.stale = false;
                    } else if at == self.debug.focus {
                        self.open_top_frame();
                    }
                }
            }
            (Purpose::Stack(thread), Err(_)) if session.thread == Some(thread) => {
                session.stack_stale = false;
                session.stale = false;
                session.frames.clear();
                session.clear_variables();
            }
            (Purpose::Scopes, Ok(Reply::Scopes(scopes))) => session.show_scopes(scopes),
            (Purpose::Scopes, _) => {
                session.stale = false;
                session.clear_variables();
            }
            (Purpose::Variables(node), Ok(Reply::Variables(variables))) => {
                session.show_variables(node, variables);
            }
            (Purpose::Variables(_), _) => session.settle(),
            (Purpose::Resume, Err(error)) => {
                let thread = session.thread;
                self.debug.note(&error, true);
                self.debuggee_stopped(at, thread, None);
            }
            (Purpose::Disconnect, _) if at > 0 => self.close_child_session(at),
            (Purpose::Disconnect, result) => {
                if result.is_err() {
                    self.stop_debuggee();
                }
                self.finish_debugging();
            }
            _ => {}
        }
    }

    /// 第 `at` 个会话的程序停在线程 `thread` 中：读取调用栈。正在显示的会话没有停下时改为显示它。
    fn debuggee_stopped(&mut self, at: usize, thread: Option<i64>, text: Option<String>) {
        if self.debug.state_at(at) == Some(&State::Ending) {
            return;
        }
        if !self.debug_stopped() {
            self.debug.focus = at;
        }
        if let Some(text) = &text {
            let text = t!("debug-paused-reason", reason = text.as_str());
            self.debug.note(&text, true);
        }
        let Some(session) = self.debug.sessions.get_mut(at) else {
            return;
        };
        session.forget_stop();
        session.state = State::Stopped { text };
        session.thread = thread;
        session.ask(Request::Threads, "{}", Purpose::Threads);
        if let Some(thread) = thread {
            session.ask_stack(thread);
        }
        if self.debug_tab_open() {
            self.show_debug_tab();
        }
    }

    /// 移除已结束的第 `at` 个会话，它正在显示时改为显示停下的会话，没有时显示最后一个。
    fn close_child_session(&mut self, at: usize) {
        self.debug.sessions.remove(at);
        let focus = self.debug.focus;
        if focus == at {
            let last = self.debug.sessions.len() - 1;
            let stopped = self.debug.sessions.iter().position(Session::stopped);
            self.select_session(stopped.unwrap_or(last));
        } else if focus > at {
            self.debug.focus -= 1;
        }
    }

    /// 显示第 `index` 个会话，程序停下时打开停下的位置。
    pub(super) fn select_session(&mut self, index: usize) {
        if index >= self.debug.sessions.len() {
            return;
        }
        self.debug.focus = index;
        self.debug.visit += 1;
        if self.debug_stopped() {
            self.open_top_frame();
        }
        self.request_redraw();
    }

    /// 第 `at` 个会话可以接受设置：发出全部断点，然后让程序开始运行。
    fn configure_debugger(&mut self, at: usize) {
        let marks = self.editor.all_bookmarks();
        let Some(session) = self.debug.sessions.get_mut(at) else {
            return;
        };
        for (path, marks) in &marks {
            if !marks.breakpoints().is_empty() {
                session.send_breakpoints(path, marks.breakpoints());
            }
        }
        (session.client).request(Request::SetExceptionBreakpoints, r#"{"filters":[]}"#);
        if session.capabilities.configuration_done {
            session.client.request(Request::ConfigurationDone, "{}");
        }
    }

    /// 把文档 `id` 的断点告知各会话，没有断点也没有告知过时不做任何事。
    pub(in crate::app) fn send_breakpoints(&mut self, id: winc_editor::DocumentId) {
        let Some(doc) = self.editor.document(id) else {
            return;
        };
        let Some(path) = &doc.path else {
            return;
        };
        let lines = doc.bookmarks().breakpoints();
        for session in &mut self.debug.sessions {
            if !lines.is_empty() || session.knows(path) {
                session.send_breakpoints(path, lines);
            }
        }
    }

    /// 清除各会话在旧路径 `path` 上登记的断点（用于另存为或重命名之后）。
    pub(in crate::app) fn clear_session_breakpoints(&mut self, path: &Path) {
        for session in &mut self.debug.sessions {
            if session.knows(path) {
                session.send_breakpoints(path, &[]);
            }
        }
    }

    /// 文件或目录从 `from` 移到 `to` 后，清除旧路径上的会话断点并把新路径上的断点同步给适配器。
    pub(in crate::app) fn debug_paths_moved(&mut self, from: &Path, to: &Path) {
        if self.debug.sessions.is_empty() {
            return;
        }
        let marks = self.editor.all_bookmarks();
        for session in &mut self.debug.sessions {
            let old_paths: Vec<PathBuf> = session
                .rejected
                .keys()
                .chain(session.synced.keys())
                .filter(|path| path.starts_with(from))
                .cloned()
                .collect::<HashSet<_>>()
                .into_iter()
                .collect();
            for old in old_paths {
                session.send_breakpoints(&old, &[]);
            }
            for (path, marks) in &marks {
                if path.starts_with(to) && !marks.breakpoints().is_empty() {
                    session.send_breakpoints(path, marks.breakpoints());
                }
            }
        }
    }

    /// 同步已打开文档因编辑文本而发生行号变化的断点，保证适配器与行号栏状态一致。
    pub(in crate::app) fn sync_debug_breakpoints(&mut self) {
        if self.debug.sessions.is_empty() {
            return;
        }
        for doc in &self.editor.documents {
            // 这些标签的断点还在 `Editor::bookmarks` 中，文档里没有。
            if doc.is_pending() || doc.unsupported.is_some() {
                continue;
            }
            let Some(path) = &doc.path else {
                continue;
            };
            let lines = doc.bookmarks().breakpoints();
            for session in &mut self.debug.sessions {
                if !session.ready || !same_host(path, &session.entry.folder) {
                    continue;
                }
                let last = session.synced.get(path).map_or(&[][..], Vec::as_slice);
                if lines != last && (!lines.is_empty() || session.knows(path)) {
                    session.send_breakpoints(path, lines);
                }
            }
        }
    }

    /// 当前窗口是否正处于模态交互、输入名字或关闭确认中，此时异步命中断点不应抢走焦点。
    fn debug_focus_blocked(&self) -> bool {
        self.search_dialog.open
            || self.overlays.picker.open
            || self.panels.name_input.is_some()
            || self.tabs.rename.is_some()
            || self.terminal.rename.is_some()
            || self.overlays.has_dialog()
            || self.modal_open()
            || self.settings.open
            || self.closing_pending()
    }

    /// 选中最内层有源文件的栈帧并打开它的位置；本机文件均不存在时只读取最内层栈帧的变量。
    fn open_top_frame(&mut self) {
        let Some(session) = self.debug.focused() else {
            return;
        };
        let folder = &session.entry.folder;
        let remote = LspPlace::of(folder) != LspPlace::Local;
        let found = session.frames.iter().position(|frame| {
            frame
                .path
                .as_deref()
                .is_some_and(|path| remote || winc_backend::fs::is_file(app_path(folder, path)))
        });
        match found {
            Some(index) => self.select_frame(index),
            None => {
                self.debug.visit += 1;
                if let Some(session) = self.debug.focused_mut() {
                    session.frame = 0;
                    session.at = None;
                    session.ask_scopes();
                }
                self.request_redraw();
            }
        }
    }

    /// 选中第 `index` 个栈帧：打开它的位置，读取它的变量。
    pub(super) fn select_frame(&mut self, index: usize) {
        self.debug.visit += 1;
        let visit = self.debug.visit;
        let Some(session) = self.debug.focused_mut() else {
            return;
        };
        session.frame = index;
        session.at = None;
        session.ask_scopes();
        let Some(frame) = session.frames.get(index) else {
            return;
        };
        let Some(path) = &frame.path else {
            return;
        };
        let (path, line) = (app_path(&session.entry.folder, path), frame.line);
        if self.debug_focus_blocked() {
            if let Some(session) = self.debug.focused_mut() {
                session.at = Some((path, line));
            }
            self.request_redraw();
            return;
        }
        self.open_debug_path_then(&path, move |app| {
            if app.debug.visit != visit {
                return;
            }
            let Some(path) = app.editor.active().and_then(|doc| doc.path.clone()) else {
                return;
            };
            if app.debug_focus_blocked() {
                if let Some(session) = app.debug.focused_mut() {
                    session.at = Some((path, line));
                }
                return;
            }
            app.make_room_for_editor();
            app.jump_to(line, 0, 0);
            if let Some(session) = app.debug.focused_mut() {
                session.at = Some((path, line));
            }
        });
        self.request_redraw();
    }

    /// 选中第 `index` 个线程，列出它的调用栈。
    pub(super) fn select_thread(&mut self, index: usize) {
        if self.debug_stopped()
            && let Some(session) = self.debug.focused_mut()
            && let Some(thread) = session.threads.get(index).map(|thread| thread.id)
            && session.thread != Some(thread)
        {
            session.frames.clear();
            session.clear_variables();
            session.at = None;
            session.ask_stack(thread);
            self.debug.visit += 1;
        }
    }

    /// 展开或收起变量列表中的第 `index` 行。
    pub(super) fn toggle_variable(&mut self, index: usize) {
        if self.debug_stopped()
            && let Some(session) = self.debug.focused_mut()
        {
            session.toggle_node(index);
            self.request_redraw();
        }
    }

    /// 让停下的程序按 `request` 继续运行。
    pub(super) fn resume_debugging(&mut self, request: Request) {
        if !self.debug_stopped() {
            return;
        }
        let Some(session) = self.debug.focused_mut() else {
            return;
        };
        let Some(thread) = session.thread else {
            return;
        };
        let arguments = format!(r#"{{"threadId":{thread}}}"#);
        session.ask(request, &arguments, Purpose::Resume);
        self.debug_resumed(self.debug.focus);
    }

    /// 单步执行。
    pub(in crate::app) fn step_debugging(&mut self, step: Step) {
        self.resume_debugging(match step {
            Step::Over => Request::Next,
            Step::Into => Request::StepIn,
            Step::Out => Request::StepOut,
        });
    }

    /// 暂停运行中的程序。
    pub(in crate::app) fn pause_debugging(&mut self) {
        if !matches!(self.debug.state(), Some(State::Running)) {
            return;
        }
        let Some(session) = self.debug.focused_mut() else {
            return;
        };
        // 没有停下过时不知道线程的编号，适配器暂停全部线程。
        let thread = session.thread.unwrap_or(1);
        let arguments = format!(r#"{{"threadId":{thread}}}"#);
        session.client.request(Request::Pause, &arguments);
    }

    /// 第 `at` 个会话的程序继续运行：停下的位置不再显示，调用栈和变量留到下一次停下。
    fn debug_resumed(&mut self, at: usize) {
        if at == self.debug.focus {
            self.debug.visit += 1;
        }
        if let Some(session) = self.debug.sessions.get_mut(at)
            && session.state != State::Ending
        {
            session.forget_stop();
            session.state = State::Running;
            session.at = None;
            session.stack_stale = true;
            session.stale = true;
        }
        self.request_redraw();
    }

    /// 请适配器结束程序和会话，已经请求过时立即结束会话。
    pub(super) fn end_debugging(&mut self) {
        let Some(session) = self.debug.sessions.first_mut() else {
            return;
        };
        // debugpy 以 `listen` 附加时，在程序连接之前不处理断开请求。
        let config = &session.entry.config;
        let listening = session.state == State::Starting
            && config.attach
            && config.arguments.contains_key("listen");
        if session.state == State::Ending || !session.ready || listening {
            self.stop_debuggee();
            self.finish_debugging();
            return;
        }
        session.state = State::Ending;
        let terminate = !session.entry.config.attach;
        let arguments = format!(r#"{{"restart":false,"terminateDebuggee":{terminate}}}"#);
        session.ask(Request::Disconnect, &arguments, Purpose::Disconnect);
        for session in &mut self.debug.sessions {
            session.forget_stop();
            session.at = None;
        }
        self.debug.visit += 1;
        self.request_redraw();
    }

    /// 会话已结束：清除停下的位置，请求过重新开始时随即开始。
    fn finish_debugging(&mut self) {
        self.drop_debug_session();
        if let Some(entry) = self.debug.restart.take() {
            self.begin_debugging(entry);
        }
    }

    /// 丢弃全部会话，输出留在面板中。
    pub(super) fn drop_debug_session(&mut self) {
        self.debug.sessions.clear();
        self.debug.focus = 0;
        self.debug.visit += 1;
        self.request_redraw();
    }

    /// 停止适配器请求在终端中启动、仍在运行的程序，用于没有请适配器结束程序时。
    pub(super) fn stop_debuggee(&mut self) {
        if let Some(session) = self.debug.sessions.first()
            && session.terminal
        {
            let (folder, name) = (session.entry.folder.clone(), debuggee_tab(&session.entry));
            self.stop_debug_run_tab(&folder, &name);
        }
    }

    /// 说明会话为什么没有开始或中断，适配器没有应答过时附上安装的命令。
    fn report_debug_failure(&mut self, error: &str) {
        let Some(session) = self.debug.sessions.first() else {
            return;
        };
        let hint = (!session.ready && self.custom_adapter(&session.entry).is_none())
            .then(|| session.adapter.install_command(&session.entry.folder))
            .filter(|install| !install.is_empty())
            .map(|install| t!("debug-install-hint", command = install));
        let error = match error {
            "" => t!("debug-closed"),
            error => error,
        };
        self.debug.note(error, true);
        if let Some(hint) = &hint {
            self.debug.note(hint, false);
        }
        let first = error.lines().next().unwrap_or_default();
        let message = t!("debug-failed", error = first);
        self.notify(NoticeKind::Error, message);
    }

    /// 返回程序在文件 `path` 中停在的行。
    pub(crate) fn debug_line(&self, path: &Path) -> Option<usize> {
        let (at, line) = self.debug.focused()?.at.as_ref()?;
        (at == path).then_some(*line)
    }

    /// 文件 `path` 第 `line` 行的断点是否没有被任何会话接受：被拒绝，或还在等待加载。
    pub(crate) fn breakpoint_rejected(&self, path: &Path, line: usize) -> bool {
        let mut known = (self.debug.sessions.iter())
            .filter_map(|session| session.rejected.get(path))
            .peekable();
        known.peek().is_some() && known.all(|lines| lines.contains(&line))
    }
}

/// 返回配置 `entry` 的程序所在的终端标签的名字。
pub(super) fn debuggee_tab(entry: &DebugEntry) -> String {
    t!("debug-terminal-tab", name = entry.config.name.as_str())
}

/// 路径 `path` 与目录 `folder` 是否在同一台主机上。
fn same_host(path: &Path, folder: &Path) -> bool {
    ToolPlace::of(path).same(&ToolPlace::of(folder))
}
