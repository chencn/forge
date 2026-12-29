//! 插件打开和控制的终端：`winc/openTerminal`、`winc/terminalOutput`、`winc/waitTerminal`、
//! `winc/killTerminal`、`winc/releaseTerminal`、`winc/showTerminal`、`winc/closeTerminal` 与通知
//! `winc/terminalExited`，以及对窗口中全部终端的 `winc/listTerminals` 和
//! `winc/pasteTerminalText`。
//!
//! 终端标签由终端模块建立，这里只登记哪个标签属于哪个进程。标识在进程内从 1 起编号，不重复
//! 使用，别的进程给出的标识一律按不存在处理。进程停止时仍在运行的程序被结束，标签留给用户
//! 查看输出。

use winc_config::plugin::{CommandSave, Permission, changes_tool_setup};
use winc_pty::protocol::{Line, Marks};

use super::messages::{self, MAX_INTEGER, MAX_TITLE, Reason, Request};
use super::place::{FileRef, read_file_ref};
use super::*;
use crate::app::plugins::save_commands::documents_to_save;
use crate::app::terminal::run::PluginTerminal;

/// 一个进程同时持有的终端数，已退出但尚未释放的也计入。
pub(super) const MAX_TERMINALS: usize = 32;
/// 一个进程同时等待结果的 `winc/terminalOutput` 请求数。
pub(super) const MAX_READS: usize = 8;
/// 单个终端同时等待结束的 `winc/waitTerminal` 请求数。
const MAX_WAITERS: usize = 64;
/// `env` 中变量的个数上限。
pub(super) const MAX_ENV: usize = 128;
/// 环境变量名的字节数上限。
const MAX_ENV_NAME: usize = 256;
/// 环境变量值的字节数上限。
const MAX_ENV_VALUE: usize = 32 << 10;
/// `winc/terminalOutput` 返回的字节数上限，也是没有给出 `limit` 时的值（1 MiB）。
pub(super) const MAX_OUTPUT: usize = 1 << 20;

/// `winc/pasteTerminalText` 的文字的字节数上限（64 KiB）。
pub(super) const MAX_PASTE: usize = 64 << 10;

const OPEN: &str = "winc/openTerminal";
const PASTE: &str = "winc/pasteTerminalText";
const SHOW: &str = "winc/showTerminal";

/// 请求失败的错误码和说明。
type Failed = (i32, String);

/// `winc/openTerminal` 的参数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Open {
    /// 程序和参数。
    argv: Vec<String>,
    /// 工作目录，本机的位置。没有时用窗口打开的本机目录。
    cwd: Option<FileRef>,
    /// 额外的环境变量，不含 `PATH` 和 `HOME`。
    env: Vec<(String, String)>,
    /// 标签上显示的名字，没有时取命令行。
    title: Option<String>,
    /// 是否切到新标签并把焦点交给它。
    show: bool,
    /// 启动前保存哪些文档。
    save: CommandSave,
}

/// 等待文档保存的 `winc/openTerminal` 请求。
pub(in crate::app::plugins) struct PendingTerminal {
    plugin: String,
    /// 发出请求的进程的启动序号，进程重新启动后请求作废。
    generation: u64,
    rpc: Json,
    spec: PluginTerminal,
}

impl PendingTerminal {
    /// 终端标签上的名字。
    pub(in crate::app::plugins) fn title(&self) -> String {
        self.spec.title.clone()
    }

    /// 发出该请求的插件标识。
    pub(in crate::app::plugins) fn plugin(&self) -> &str {
        &self.plugin
    }

    /// 是否匹配插件 `plugin` 的取消请求 `rpc`。
    pub(in crate::app::plugins) fn matches_cancel(&self, plugin: &str, rpc: &Json) -> bool {
        self.plugin == plugin && self.rpc == *rpc
    }
}

/// 插件对终端的请求。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum TerminalRequest {
    /// `winc/openTerminal`。
    Open(Open),
    /// `winc/terminalOutput`：终端的标识和返回的字节数上限。
    Output(u64, usize),
    /// `winc/waitTerminal`。
    Wait(u64),
    /// `winc/killTerminal`。
    Kill(u64),
    /// `winc/releaseTerminal`。
    Release(u64),
    /// `winc/showTerminal`。
    Show(u64),
    /// `winc/closeTerminal`。
    Close(u64),
    /// `winc/listTerminals`。
    List,
    /// `winc/pasteTerminalText`：终端标签的实例号、文字，以及粘贴后是否切到该标签。
    Paste(u64, String, bool),
}

/// 终端中程序的结束状态。被用户关掉标签或辅助进程中止时没有退出码。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Exit {
    code: Option<i32>,
    /// 终止程序的信号名，不是被信号终止或名字未知时为 `None`。
    signal: Option<&'static str>,
}

impl Exit {
    /// 写入 `winc/waitTerminal` 的结果、`exitStatus` 与 `winc/terminalExited` 的字段。
    fn fields(self) -> Vec<(&'static str, Json)> {
        let code = self.code.map(|code| Json::Number(f64::from(code)));
        let signal = self
            .signal
            .map_or(Json::Null, |name| Json::String(name.into()));
        (code.map(|code| ("code", code)).into_iter())
            .chain([("signal", signal)])
            .collect()
    }
}

/// 信号编号 `signal` 的名字。Windows 上没有信号，其他平台不认识的编号也没有名字。
#[cfg(unix)]
fn signal_name(signal: u8) -> Option<&'static str> {
    Some(match libc::c_int::from(signal) {
        libc::SIGHUP => "SIGHUP",
        libc::SIGINT => "SIGINT",
        libc::SIGQUIT => "SIGQUIT",
        libc::SIGILL => "SIGILL",
        libc::SIGTRAP => "SIGTRAP",
        libc::SIGABRT => "SIGABRT",
        libc::SIGBUS => "SIGBUS",
        libc::SIGFPE => "SIGFPE",
        libc::SIGKILL => "SIGKILL",
        libc::SIGUSR1 => "SIGUSR1",
        libc::SIGSEGV => "SIGSEGV",
        libc::SIGUSR2 => "SIGUSR2",
        libc::SIGPIPE => "SIGPIPE",
        libc::SIGALRM => "SIGALRM",
        libc::SIGTERM => "SIGTERM",
        libc::SIGXCPU => "SIGXCPU",
        libc::SIGXFSZ => "SIGXFSZ",
        libc::SIGSYS => "SIGSYS",
        _ => return None,
    })
}

/// Windows 上没有信号。
#[cfg(not(unix))]
fn signal_name(_: u8) -> Option<&'static str> {
    None
}

/// 插件持有的一个终端。
#[derive(Debug)]
struct Entry {
    /// 插件看到的标识。
    id: u64,
    /// 终端标签的编号与单调实例号；标签消失后为 `None`，避免编号回收后误绑到新标签。
    tab: Option<(u16, u64)>,
    /// 程序已经结束时的状态。
    exit: Option<Exit>,
    /// 等待结束的 `winc/waitTerminal` 请求的标识。
    waiting: Vec<Json>,
}

/// 正在向辅助进程取回内容的 `winc/terminalOutput`。
#[derive(Debug)]
struct Read {
    /// 请求的标识。
    rpc: Json,
    /// 向辅助进程发出的请求的编号。
    request: u32,
    /// 终端标签的编号与单调实例号。
    tab: (u16, u64),
    /// 返回的字节数上限。
    limit: usize,
    /// 已收到的文字的末尾部分，不超过两倍的上限。
    text: String,
    /// 是否已经收到第一段。
    started: bool,
    /// 前面的内容是否被舍弃了。
    cut: bool,
    /// 是否仍在跳过 Winc 写在程序输出之前的命令行，它可能因软换行占多个显示行。
    banner: bool,
}

impl Read {
    /// 并入一段行：命令行不计入，软换行的行与下一行连成一行，行尾的空格去掉。
    fn push(&mut self, lines: &[Line]) {
        for line in lines {
            if self.banner {
                self.banner = line.wrapped;
                continue;
            }
            match line.wrapped {
                true => self.text.push_str(&line.text),
                false => {
                    self.text.push_str(line.text.trim_end_matches(' '));
                    self.text.push('\n');
                }
            }
        }
        if self.text.len() > self.limit * 2 {
            self.drop_front(self.limit);
        }
    }

    /// 只保留文字的最后 `keep` 个字节，不切开字符。
    fn drop_front(&mut self, keep: usize) {
        let mut cut = self.text.len().saturating_sub(keep);
        while !self.text.is_char_boundary(cut) {
            cut += 1;
        }
        if cut > 0 {
            self.text.drain(..cut);
            self.cut = true;
        }
    }

    /// 返回结果中的文字：去掉末尾的空行，最多 `limit` 个字节。
    fn finish(mut self) -> (String, bool) {
        let end = self.text.trim_end_matches('\n').len();
        self.text.truncate(end);
        if !self.text.is_empty() {
            self.text.push('\n');
        }
        self.drop_front(self.limit);
        (self.text, self.cut)
    }
}

/// 一个进程持有的终端。
#[derive(Debug, Default)]
pub(super) struct Terminals {
    /// 已经用过的最大标识。
    last: u64,
    list: Vec<Entry>,
    reads: Vec<Read>,
}

impl Terminals {
    /// 仍在运行的终端的标签编号与单调实例号。
    pub(super) fn alive(&self) -> impl Iterator<Item = (u16, u64)> {
        (self.list.iter())
            .filter(|entry| entry.exit.is_none())
            .filter_map(|entry| entry.tab)
    }

    /// 没有仍在运行的终端，也没有尚未应答的输出读取请求。
    pub(super) fn idle(&self) -> bool {
        self.alive().next().is_none() && self.reads.is_empty()
    }

    /// 取消标识为 `rpc` 的等待或取回，返回是否有这样的请求。
    pub(super) fn cancel(&mut self, rpc: &Json) -> bool {
        let before = self.reads.len();
        self.reads.retain(|read| read.rpc != *rpc);
        let mut found = self.reads.len() != before;
        for entry in &mut self.list {
            let before = entry.waiting.len();
            entry.waiting.retain(|waiting| waiting != rpc);
            found |= entry.waiting.len() != before;
        }
        found
    }

    fn entry(&mut self, id: u64) -> Result<&mut Entry, Failed> {
        let unknown = || {
            (
                host::DENIED,
                t!("plugin-log-code-terminal-unknown").to_owned(),
            )
        };
        self.list
            .iter_mut()
            .find(|entry| entry.id == id)
            .ok_or_else(unknown)
    }
}

/// 读取终端的标识。
fn terminal_id(params: &Json, method: &'static str) -> Result<u64, Reason> {
    let bad = Reason::BadParams {
        method,
        field: "id",
    };
    messages::integer(params.get("id"), 1.0, MAX_INTEGER).ok_or(bad)
}

/// 读取 `env`：变量名和值都是字符串，不含 `PATH`、`HOME` 和 `USERPROFILE`。
fn read_env(value: Option<&Json>) -> Option<Vec<(String, String)>> {
    let Some(value) = value.filter(|value| **value != Json::Null) else {
        return Some(Vec::new());
    };
    let map = value.as_object().filter(|map| map.len() <= MAX_ENV)?;
    map.iter()
        .map(|(name, value)| {
            let value = value.as_str()?;
            let name_ok = !name.is_empty()
                && name.len() <= MAX_ENV_NAME
                && !name.contains(['=', '\0'])
                && !["PATH", "HOME", "USERPROFILE"]
                    .iter()
                    .any(|reserved| reserved.eq_ignore_ascii_case(name));
            let value_ok = value.len() <= MAX_ENV_VALUE && !value.contains('\0');
            (name_ok && value_ok).then(|| (name.clone(), value.to_owned()))
        })
        .collect()
}

/// 标签上的名字：移除控制字符与方向标记，去掉首尾空白，最多 [`MAX_TITLE`] 个字符。
fn tab_title(text: &str) -> String {
    messages::plain(text.trim(), MAX_TITLE, false)
}

/// 返回终端已关闭的错误响应。
fn closed() -> Failed {
    (
        host::FAILED,
        t!("plugin-log-code-terminal-closed").to_owned(),
    )
}

/// 读取 `winc/openTerminal` 的参数。
pub(super) fn open(params: &Json) -> Result<Request, Reason> {
    let method = OPEN;
    let bad = |field| Reason::BadParams { method, field };
    let argv = argv::read(params, method)?;
    let cwd = match params.get("cwd") {
        None | Some(Json::Null) => None,
        Some(cwd) => match read_file_ref(cwd, method, Some("cwd"))? {
            FileRef::Local(cwd) => Some(FileRef::Local(cwd)),
            FileRef::Remote { .. } => return Err(bad("cwd")),
        },
    };
    let save = match params.get("save") {
        None | Some(Json::Null) => CommandSave::None,
        Some(save) => match save.as_str() {
            Some("none") => CommandSave::None,
            Some("file") => CommandSave::File,
            Some("all") => CommandSave::All,
            _ => return Err(bad("save")),
        },
    };
    let env = read_env(params.get("env")).ok_or_else(|| bad("env"))?;
    let title = match params.get("title") {
        None | Some(Json::Null) => None,
        Some(Json::String(title)) => Some(tab_title(title)).filter(|title| !title.is_empty()),
        Some(_) => return Err(bad("title")),
    };
    let show = messages::optional_bool(params, method, "show")?.unwrap_or(true);
    Ok(Request::Terminal(TerminalRequest::Open(Open {
        argv,
        cwd,
        env,
        title,
        show,
        save,
    })))
}

/// 读取 `winc/terminalOutput` 的参数。
pub(super) fn output(params: &Json) -> Result<Request, Reason> {
    let method = "winc/terminalOutput";
    let limit = match params.get("limit") {
        None | Some(Json::Null) => MAX_OUTPUT,
        Some(limit) => messages::integer(Some(limit), 0.0, MAX_INTEGER)
            .map(|limit| limit.min(MAX_OUTPUT as u64) as usize)
            .ok_or(Reason::BadParams {
                method,
                field: "limit",
            })?,
    };
    let id = terminal_id(params, method)?;
    Ok(Request::Terminal(TerminalRequest::Output(id, limit)))
}

/// 读取 `winc/waitTerminal` 的参数。
pub(super) fn wait(params: &Json) -> Result<Request, Reason> {
    let id = terminal_id(params, "winc/waitTerminal")?;
    Ok(Request::Terminal(TerminalRequest::Wait(id)))
}

/// 读取 `winc/killTerminal` 的参数。
pub(super) fn kill(params: &Json) -> Result<Request, Reason> {
    let id = terminal_id(params, "winc/killTerminal")?;
    Ok(Request::Terminal(TerminalRequest::Kill(id)))
}

/// 读取 `winc/releaseTerminal` 的参数。
pub(super) fn release(params: &Json) -> Result<Request, Reason> {
    let id = terminal_id(params, "winc/releaseTerminal")?;
    Ok(Request::Terminal(TerminalRequest::Release(id)))
}

/// 读取 `winc/showTerminal` 的参数。
pub(super) fn show(params: &Json) -> Result<Request, Reason> {
    let id = terminal_id(params, SHOW)?;
    Ok(Request::Terminal(TerminalRequest::Show(id)))
}

/// 读取 `winc/closeTerminal` 的参数。
pub(super) fn close(params: &Json) -> Result<Request, Reason> {
    let id = terminal_id(params, "winc/closeTerminal")?;
    Ok(Request::Terminal(TerminalRequest::Close(id)))
}

/// `winc/listTerminals` 的请求，没有参数。
pub(super) fn list() -> Request {
    Request::Terminal(TerminalRequest::List)
}

/// 读取 `winc/pasteTerminalText` 的参数。除换行和制表符以外的控制字符会被程序当作按键，结尾的
/// 换行可能被当作回车，都去掉。
pub(super) fn paste(params: &Json) -> Result<Request, Reason> {
    let method = PASTE;
    let bad = |field| Reason::BadParams { method, field };
    let tab = messages::integer(params.get("tab"), 1.0, MAX_INTEGER).ok_or_else(|| bad("tab"))?;
    let text: String = (params.get("text").and_then(Json::as_str))
        .filter(|text| text.len() <= MAX_PASTE)
        .ok_or_else(|| bad("text"))?
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\r' | '\t'))
        .collect();
    let text = text.trim_end_matches(['\n', '\r']);
    if text.is_empty() {
        return Err(bad("text"));
    }
    let show = messages::optional_bool(params, method, "show")?.unwrap_or(false);
    let paste = TerminalRequest::Paste(tab, text.to_owned(), show);
    Ok(Request::Terminal(paste))
}

impl App {
    /// 处理插件 `plugin` 的终端请求 `request`：能立即得出结果的当场应答，等待程序结束或终端内容
    /// 的稍后应答。
    pub(super) fn code_terminal(
        &mut self,
        plugin: &str,
        id: Json,
        method: &'static str,
        request: TerminalRequest,
        received: Instant,
    ) {
        let result = match request {
            TerminalRequest::Open(open) => {
                match self.code_terminal_start(plugin, (&id, open), received) {
                    Ok(None) => return,
                    Ok(Some(result)) => Ok(result),
                    Err(error) => Err(error),
                }
            }
            TerminalRequest::Output(n, limit) => {
                return self.terminal_output(plugin, (id, method), n, limit);
            }
            TerminalRequest::Wait(n) => return self.terminal_wait(plugin, (id, method), n),
            TerminalRequest::Kill(n) => self.terminal_kill(plugin, n),
            TerminalRequest::Release(n) => self.terminal_release(plugin, n),
            TerminalRequest::Show(n) => self.terminal_show(plugin, n, received),
            TerminalRequest::Close(n) => self.terminal_close(plugin, n),
            TerminalRequest::List => self.terminal_list(plugin),
            TerminalRequest::Paste(tab, text, show) => {
                self.terminal_paste_text(plugin, tab, &text, show, received)
            }
        };
        self.code_answer(plugin, id, method, result);
    }

    /// 插件 `plugin` 的进程。
    fn terminals_of(&mut self, plugin: &str) -> Option<&mut Terminals> {
        let process = (self.plugins.as_mut()).and_then(|p| p.code.running.get_mut(plugin))?;
        Some(&mut process.terminals)
    }

    /// 核对请求 `open` 的权限后打开终端，返回应答的内容。需要先保存文档时返回 `None`，保存结束后
    /// 再应答标识为 `rpc` 的请求。
    fn code_terminal_start(
        &mut self,
        plugin: &str,
        (rpc, open): (&Json, Open),
        received: Instant,
    ) -> Result<Option<Json>, Failed> {
        let Some(code) = self.contributions().and_then(|all| all.code.get(plugin)) else {
            return Err(host::denied());
        };
        let grants = Arc::clone(&code.grants);
        if !argv::permitted(&grants, &open.argv, cfg!(windows)) {
            return Err(host::denied());
        }
        if cfg!(windows) && !grants.contains(&Permission::Process) {
            let batch = open.argv.first().is_some_and(|program| {
                std::path::Path::new(program.trim_end_matches(['.', ' ']))
                    .extension()
                    .is_some_and(|ext| {
                        ext.eq_ignore_ascii_case("bat") || ext.eq_ignore_ascii_case("cmd")
                    })
            });
            if batch {
                return Err(host::denied());
            }
        }
        // 改变程序查找、加载或工具配置的环境变量只在可以启动任意程序时才能设置。
        let lookup = open.env.iter().any(|(name, _)| changes_tool_setup(name));
        if lookup && !grants.contains(&Permission::Process) {
            return Err(host::denied());
        }
        let path = match &open.cwd {
            Some(cwd) => self.code_reach(cwd),
            None => {
                let root = (self.editor.root()).filter(|root| !winc_backend::is_remote(root));
                let missing = t!("plugin-log-code-terminal-no-folder");
                Ok(root
                    .ok_or((host::FAILED, missing.to_owned()))?
                    .to_path_buf())
            }
        }
        .map_err(|error| (host::UNREACHABLE, error.text()))?;
        let path = if grants.contains(&Permission::AllFiles) {
            path
        } else {
            let root = self.code_workspace_dir(&path)?;
            scope::canonical_inside(&path, &root)?
        };
        if !winc_backend::fs::is_dir(&path) {
            let target = path.to_string_lossy();
            let text = t!("plugin-log-code-terminal-cwd", target = target.as_ref());
            return Err((host::FAILED, text));
        }
        self.terminal_room(plugin)?;
        if open.save != CommandSave::None
            && !grants.contains(&Permission::WorkspaceFiles)
            && !grants.contains(&Permission::AllFiles)
        {
            return Err(host::denied());
        }
        let current = self.editor.active().map(|doc| doc.id);
        let roots = crate::app::plugins::file_pages::editor_roots(&self.editor);
        let mut unsaved = VecDeque::new();
        for doc in documents_to_save(&self.editor, open.save, current) {
            if scope::path_visible(&grants, roots, doc.path.as_deref()).is_some() {
                unsaved.push_back(doc.id);
            } else if open.save == CommandSave::File {
                return Err(host::denied());
            }
        }
        if open.show || open.save != CommandSave::None {
            self.code_require_interaction(plugin, OPEN, received)?;
        }
        let title = open
            .title
            .unwrap_or_else(|| tab_title(&open.argv.join(" ")));
        let spec = PluginTerminal {
            argv: open.argv,
            cwd: path,
            env: open.env,
            title,
            show: open.show,
        };
        if unsaved.is_empty() {
            return self.code_terminal_open(plugin, spec).map(Some);
        }
        let process = (self.plugins.as_ref()).and_then(|p| p.code.running.get(plugin));
        let pending = PendingTerminal {
            plugin: plugin.to_owned(),
            generation: process.ok_or_else(host::lost)?.generation,
            rpc: rpc.clone(),
            spec,
        };
        self.save_before_terminal(pending, unsaved);
        Ok(None)
    }

    /// 插件 `plugin` 持有的终端数已达上限时返回错误。
    fn terminal_room(&mut self, plugin: &str) -> Result<(), Failed> {
        let count = self.terminals_of(plugin).ok_or_else(host::lost)?.list.len();
        if count >= MAX_TERMINALS {
            let text = t!("plugin-log-code-terminal-limit", count = MAX_TERMINALS);
            return Err((host::BUSY, text));
        }
        Ok(())
    }

    /// 发出请求 `pending` 的进程是否仍在运行。
    fn terminal_awaited(&self, pending: &PendingTerminal) -> bool {
        (self.plugins.as_ref())
            .and_then(|p| p.code.running.get(&pending.plugin))
            .is_some_and(|process| process.generation == pending.generation)
    }

    /// 文档已保存，打开 `pending` 请求的终端并应答。
    pub(in crate::app::plugins) fn code_terminal_saved(&mut self, pending: PendingTerminal) {
        if !self.terminal_awaited(&pending) {
            return;
        }
        let PendingTerminal {
            plugin, rpc, spec, ..
        } = pending;
        let result =
            (self.terminal_room(&plugin)).and_then(|()| self.code_terminal_open(&plugin, spec));
        self.code_answer(&plugin, rpc, OPEN, result);
    }

    /// 文档没有保存，不打开 `pending` 请求的终端，应答失败。
    pub(in crate::app::plugins) fn code_terminal_unsaved(&mut self, pending: PendingTerminal) {
        if self.terminal_awaited(&pending) {
            let text = t!("plugin-log-code-terminal-unsaved").to_owned();
            self.code_answer(
                &pending.plugin,
                pending.rpc,
                OPEN,
                Err((host::FAILED, text)),
            );
        }
    }

    fn code_terminal_open(&mut self, plugin: &str, spec: PluginTerminal) -> Result<Json, Failed> {
        let shell = self.format.formatter.shell().clone();
        let handle = self
            .open_plugin_terminal(spec, &shell)
            .map_err(|text| (host::FAILED, text))?;
        let terminals = self.terminals_of(plugin).ok_or_else(host::lost)?;
        terminals.last += 1;
        let id = terminals.last;
        terminals.list.push(Entry {
            id,
            tab: Some(handle),
            exit: None,
            waiting: Vec::new(),
        });
        Ok(Json::object([("id", Json::Number(id as f64))]))
    }

    fn terminal_output(
        &mut self,
        plugin: &str,
        (rpc, method): (Json, &'static str),
        n: u64,
        limit: usize,
    ) {
        let result = self.terminal_read(plugin, &rpc, n, limit);
        if let Some(result) = result.transpose() {
            self.terminal_reply(plugin, rpc, method, result);
        }
    }

    /// 向辅助进程要终端 `n` 的内容。内容稍后到达时返回 `None`，终端还没有建出来时当场得出
    /// 空的结果。
    fn terminal_read(
        &mut self,
        plugin: &str,
        rpc: &Json,
        n: u64,
        limit: usize,
    ) -> Result<Option<Json>, Failed> {
        let terminals = self.terminals_of(plugin).ok_or_else(host::lost)?;
        let (tab, exit) = terminals.entry(n).map(|entry| (entry.tab, entry.exit))?;
        if terminals.reads.len() >= MAX_READS {
            return Err(host::busy(MAX_READS));
        }
        let Some(handle) = tab else {
            return Err(closed());
        };
        if !self.plugin_terminal_spawned(handle) {
            if exit.is_some() {
                return Err(closed());
            }
            return Ok(Some(output_json(String::new(), false, None)));
        }
        let Some(request) = self.request_plugin_output(handle) else {
            return Err(closed());
        };
        let terminals = self.terminals_of(plugin).ok_or_else(host::lost)?;
        terminals.reads.push(Read {
            rpc: rpc.clone(),
            request,
            tab: handle,
            limit,
            text: String::new(),
            started: false,
            cut: false,
            banner: false,
        });
        Ok(None)
    }

    fn terminal_wait(&mut self, plugin: &str, (id, method): (Json, &'static str), n: u64) {
        let Some(terminals) = self.terminals_of(plugin) else {
            return;
        };
        match terminals.entry(n) {
            Err(error) => self.code_answer(plugin, id, method, Err(error)),
            Ok(Entry {
                exit: Some(exit), ..
            }) => {
                let result = Json::object(exit.fields());
                self.code_answer(plugin, id, method, Ok(result));
            }
            Ok(entry) if entry.waiting.len() >= MAX_WAITERS => {
                self.code_answer(plugin, id, method, Err(host::busy(MAX_WAITERS)));
            }
            Ok(entry) => entry.waiting.push(id),
        }
    }

    fn terminal_kill(&mut self, plugin: &str, n: u64) -> Result<Json, Failed> {
        let terminals = self.terminals_of(plugin).ok_or_else(host::lost)?;
        let entry = terminals.entry(n)?;
        let (tab, alive) = (entry.tab, entry.exit.is_none());
        if alive
            && let Some(handle) = tab
            && self.stop_plugin_terminal(handle)
        {
            self.code_terminal_exited(handle.0, Some(handle.1), None, None);
        }
        Ok(super::buffers::empty())
    }

    fn terminal_release(&mut self, plugin: &str, n: u64) -> Result<Json, Failed> {
        let terminals = self.terminals_of(plugin).ok_or_else(host::lost)?;
        terminals.entry(n)?;
        let at = terminals.list.iter().position(|entry| entry.id == n);
        let entry = terminals.list.remove(at.unwrap_or_default());
        let reads: Vec<Json> = match entry.tab {
            Some(handle) => (terminals.reads.iter())
                .filter(|read| read.tab == handle)
                .map(|read| read.rpc.clone())
                .collect(),
            None => Vec::new(),
        };
        if let Some(handle) = entry.tab {
            terminals.reads.retain(|read| read.tab != handle);
            if entry.exit.is_none() {
                self.stop_plugin_terminal(handle);
            } else {
                self.drop_queued_plugin_terminal(handle);
            }
        }
        let released = || {
            (
                host::FAILED,
                t!("plugin-log-code-terminal-released").to_owned(),
            )
        };
        for rpc in entry.waiting {
            self.code_answer(plugin, rpc, "winc/waitTerminal", Err(released()));
        }
        for rpc in reads {
            self.code_answer(plugin, rpc, "winc/terminalOutput", Err(released()));
        }
        Ok(super::buffers::empty())
    }

    /// 切到终端 `n` 的标签并把焦点交给它，只在用户操作插件之后的短时间内有效。
    fn terminal_show(&mut self, plugin: &str, n: u64, received: Instant) -> Result<Json, Failed> {
        let terminals = self.terminals_of(plugin).ok_or_else(host::lost)?;
        let entry = terminals.entry(n)?;
        let (tab, exited) = (entry.tab, entry.exit.is_some());
        let handle = tab.ok_or_else(closed)?;
        let spawned = self.plugin_terminal_spawned(handle);
        if !spawned && (exited || !self.plugin_terminal_queued(handle)) {
            return Err(closed());
        }
        self.code_require_interaction(plugin, SHOW, received)?;
        if !spawned {
            if !self.reveal_queued_plugin_terminal(handle) {
                return Err(closed());
            }
            return Ok(super::buffers::empty());
        }
        self.show_plugin_terminal(handle);
        Ok(super::buffers::empty())
    }

    /// 结束终端 `n` 中的程序，关掉它的标签并释放它。
    fn terminal_close(&mut self, plugin: &str, n: u64) -> Result<Json, Failed> {
        let terminals = self.terminals_of(plugin).ok_or_else(host::lost)?;
        let tab = terminals.entry(n)?.tab;
        self.terminal_release(plugin, n)?;
        if let Some(handle) = tab
            && self.plugin_terminal_spawned(handle)
        {
            self.confirmed_terminal_close(handle.0, false);
        }
        Ok(super::buffers::empty())
    }

    /// 列出窗口中程序仍在运行的终端，含用户打开的和拆分出的。`active` 标出正在看的一个，插件
    /// 自己打开的终端带有它的标识 `id`。
    fn terminal_list(&mut self, plugin: &str) -> Result<Json, Failed> {
        if !self.code_has_permission(plugin, &Permission::Terminals) {
            return Err(host::denied());
        }
        let owned: Vec<_> = (self
            .terminals_of(plugin)
            .ok_or_else(host::lost)?
            .list
            .iter())
        .filter_map(|entry| Some((entry.tab?, entry.id)))
        .collect();
        let active = self.terminal.tab().map(|tab| tab.instance);
        let panes = (self.terminal.all_tabs()).flat_map(|tab| tab.split_order());
        let list = panes.filter(|pane| pane.ended.is_none()).map(|pane| {
            let mut fields = vec![
                ("tab", Json::Number(pane.instance as f64)),
                ("title", Json::String(tab_title(pane.label()))),
                ("active", Json::Bool(active == Some(pane.instance))),
            ];
            if !pane.process.is_empty() {
                fields.push(("process", Json::String(tab_title(&pane.process))));
            }
            let handle = (pane.id, pane.instance);
            if let Some((_, id)) = owned.iter().find(|(tab, _)| *tab == handle) {
                fields.push(("id", Json::Number(*id as f64)));
            }
            Json::object(fields)
        });
        Ok(Json::object([("terminals", Json::Array(list.collect()))]))
    }

    /// 把 `text` 粘贴到实例号为 `tab` 的终端，不附加回车，只在用户操作插件之后的短时间内有效。
    /// 程序未开启括号粘贴时每个换行都相当于按一次回车，多行文字不粘贴。
    fn terminal_paste_text(
        &mut self,
        plugin: &str,
        tab: u64,
        text: &str,
        show: bool,
        received: Instant,
    ) -> Result<Json, Failed> {
        if !self.code_has_permission(plugin, &Permission::Terminals) {
            return Err(host::denied());
        }
        let (id, modes) = (self.terminal.all_tabs())
            .flat_map(|found| found.panes())
            .find(|pane| pane.instance == tab && pane.ended.is_none())
            .map(|pane| (pane.id, pane.modes))
            .ok_or_else(closed)?;
        self.code_require_interaction(plugin, PASTE, received)?;
        if winc_pty::input::paste_needs_confirm(text, modes) {
            let text = t!("plugin-log-code-terminal-one-line").to_owned();
            return Err((host::FAILED, text));
        }
        let mut bytes = Vec::new();
        winc_pty::input::paste(text, modes, &mut bytes);
        if !self.terminal_input_to(id, &bytes) {
            return Err(closed());
        }
        if show {
            self.show_plugin_terminal((id, tab));
        }
        Ok(super::buffers::empty())
    }

    /// 发出应答：终端内容较大，按实际字节数计入写入队列。
    fn terminal_reply(
        &mut self,
        plugin: &str,
        id: Json,
        method: &'static str,
        result: Result<Json, Failed>,
    ) {
        let Ok(result) = result else {
            return self.code_answer(plugin, id, method, result);
        };
        let output = result
            .get("output")
            .and_then(Json::as_str)
            .map_or(0, str::len);
        let bytes = id.as_str().map_or(0, str::len) + 1024 + output;
        let process = (self.plugins.as_mut()).and_then(|p| p.code.running.get_mut(plugin));
        if let Some(process) = process {
            process.send_with(bytes, Instant::now(), move || {
                messages::response(id, result)
            });
        }
    }

    /// 编号和实例号匹配的终端是否属于某个插件进程。
    pub(in crate::app) fn code_owns_terminal(&self, tab: u16, instance: Option<u64>) -> bool {
        let Some(plugins) = &self.plugins else {
            return false;
        };
        let matches =
            |handle: (u16, u64)| handle.0 == tab && instance.is_none_or(|want| handle.1 == want);
        let owns = |process: &Process| {
            process
                .terminals
                .list
                .iter()
                .any(|e| e.tab.is_some_and(matches))
        };
        plugins.code.running.values().any(owns)
    }

    /// 编号是 `tab`（及可选实例号 `instance`）的终端中的程序结束了，`code` 是退出码，状态未知时为
    /// `None`，`signal` 是终止程序的信号编号：告诉所属的插件，并应答等待它的请求。
    pub(in crate::app) fn code_terminal_exited(
        &mut self,
        tab: u16,
        instance: Option<u64>,
        code: Option<i32>,
        signal: Option<u8>,
    ) {
        let Some(plugins) = self.plugins.as_mut() else {
            return;
        };
        let matches =
            |handle: (u16, u64)| handle.0 == tab && instance.is_none_or(|want| handle.1 == want);
        let found = plugins.code.running.iter_mut().find_map(|(name, process)| {
            let entry = (process.terminals.list.iter_mut())
                .find(|entry| entry.tab.is_some_and(matches) && entry.exit.is_none())?;
            let exit = Exit {
                code,
                signal: signal.and_then(signal_name),
            };
            entry.exit = Some(exit);
            Some((
                name.clone(),
                entry.id,
                exit,
                std::mem::take(&mut entry.waiting),
            ))
        });
        let Some((plugin, id, exit, waiting)) = found else {
            return;
        };
        let mut params = exit.fields();
        params.push(("id", Json::Number(id as f64)));
        self.code_send(&plugin, "winc/terminalExited", Json::object(params));
        for rpc in waiting {
            let result = Json::object(exit.fields());
            self.code_answer(&plugin, rpc, "winc/waitTerminal", Ok(result));
        }
    }

    /// 编号是 `tab` 的终端标签不在了：仍在运行的程序视为已结束，清除标签绑定，等待它的内容的
    /// 请求失败。
    pub(in crate::app) fn code_terminal_gone(&mut self, tab: u16) {
        self.code_terminal_exited(tab, None, None, None);
        let Some(plugins) = self.plugins.as_mut() else {
            return;
        };
        let mut failed = Vec::new();
        let mut dropped = Vec::new();
        for (name, process) in &mut plugins.code.running {
            for entry in &mut process.terminals.list {
                if let Some(handle) = entry.tab
                    && handle.0 == tab
                {
                    entry.tab = None;
                    dropped.push(handle);
                }
            }
            let reads = &mut process.terminals.reads;
            failed.extend(
                (reads.iter())
                    .filter(|read| read.tab.0 == tab)
                    .map(|read| (name.clone(), read.rpc.clone())),
            );
            reads.retain(|read| read.tab.0 != tab);
        }
        for handle in dropped {
            self.drop_queued_plugin_terminal(handle);
        }
        for (plugin, rpc) in failed {
            self.code_answer(&plugin, rpc, "winc/terminalOutput", Err(closed()));
        }
    }

    /// 终端的辅助进程中止或停止了：各插件的终端都视为已结束并解除标签绑定。
    pub(in crate::app) fn code_terminals_lost(&mut self) {
        let Some(plugins) = &self.plugins else {
            return;
        };
        let tabs: Vec<u16> = (plugins.code.running.values())
            .flat_map(|process| {
                let entries = process
                    .terminals
                    .list
                    .iter()
                    .filter_map(|entry| entry.tab.map(|(tab, _)| tab));
                entries.chain(process.terminals.reads.iter().map(|read| read.tab.0))
            })
            .collect();
        for tab in tabs {
            self.code_terminal_gone(tab);
        }
    }

    /// 辅助进程送来请求 `request` 的一段内容。`last` 为真时这是最后一段，随即应答。
    pub(in crate::app) fn code_terminal_lines(
        &mut self,
        request: u32,
        start: u64,
        lines: Vec<Line>,
        last: bool,
    ) {
        let Some(plugins) = self.plugins.as_mut() else {
            return;
        };
        let found = plugins.code.running.iter_mut().find_map(|(name, process)| {
            let reads = &mut process.terminals.reads;
            let at = reads.iter().position(|read| read.request == request)?;
            Some((name.clone(), at))
        });
        let Some((plugin, at)) = found else {
            return;
        };
        let Some(terminals) = self.terminals_of(&plugin) else {
            return;
        };
        let read = &mut terminals.reads[at];
        if !std::mem::replace(&mut read.started, true) {
            read.cut = start > 0;
            // 从头取回时第一行是命令行。更早的行已被回滚缓冲舍弃，或程序清空过终端时它不在。
            read.banner = start == 0
                && (lines.first()).is_some_and(|line| line.marks.flags & Marks::PROMPT != 0);
        }
        read.push(&lines);
        if !last {
            return;
        }
        let read = terminals.reads.remove(at);
        let exit = (terminals.list.iter())
            .find(|entry| entry.tab == Some(read.tab))
            .and_then(|entry| entry.exit);
        let rpc = read.rpc.clone();
        let (text, cut) = read.finish();
        let result = Ok(output_json(text, cut, exit));
        self.terminal_reply(&plugin, rpc, "winc/terminalOutput", result);
    }

    /// 进程停止：它的终端中仍在运行的程序被结束，标签保留。
    pub(super) fn code_terminals_stop(&mut self, tabs: Vec<(u16, u64)>) {
        for handle in tabs {
            self.stop_plugin_terminal(handle);
        }
    }
}

/// `winc/terminalOutput` 的结果。
fn output_json(output: String, truncated: bool, exit: Option<Exit>) -> Json {
    let mut fields = vec![
        ("output", Json::String(output)),
        ("truncated", Json::Bool(truncated)),
    ];
    if let Some(exit) = exit {
        fields.push(("exitStatus", Json::object(exit.fields())));
    }
    Json::object(fields)
}

#[cfg(test)]
mod tests;
