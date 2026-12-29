//! 在工作线程上应答的请求：`winc/run` 运行程序，`winc/readFile` 与 `winc/writeFile` 读写文件。
//!
//! 请求在工作区所在的主机上执行，本机的文件和程序照常处理，远端的经连接处理。结果放进进程的
//! 应答箱并唤醒窗口，[`App::code_wake`] 取走后按请求的标识应答，界面线程不等待。

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, Weak};

use winc_backend::remote::Session;
use winc_config::plugin::Permission;
use winc_editor::shell::{Cancel, HeadOutput, PLUGIN_TEXT_LIMIT, Shell};

pub(super) use super::base64::encode as encode_base64;
use super::messages::{self, Reason, Request};
use super::place::{FileRef, read_file_ref, shown};
use super::workspace::Receipt;
use super::*;
use super::{argv, base64};
use crate::app::plugins::pages::DiskVersion;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

mod content;
#[cfg(test)]
mod tests;
mod writes;
pub(super) use content::Content;
pub(super) use writes::Writes;

/// 读写文件或准备差异的时限。
pub(super) const FILE_TIMEOUT: Duration = Duration::from_secs(60);
/// 缺少批准的权限。
pub(super) const DENIED: i32 = -32010;
/// 文件版本与页面读入时不符。
const CONFLICT: i32 = -32011;
/// 每路输出保留的字节数（4 MiB）。
pub(super) const MAX_OUTPUT: usize = 4 << 20;
/// `winc/run` 的标准输入的字节数上限（512 KiB）。远端的命令连同参数和环境变量要放进一帧。
pub(super) const MAX_STDIN: usize = 512 << 10;
/// `winc/run` 的参数个数上限。
pub(super) const MAX_ARGS: usize = 1024;
/// `winc/run` 默认的时限（60 秒）。
pub(super) const DEFAULT_TIMEOUT: f64 = 60.0;
/// `winc/run` 的时限上限（600 秒）。
pub(super) const MAX_TIMEOUT: f64 = 600.0;
/// 一个插件同时进行的 `winc/run` 数，以及同时进行的文件请求数的上限。
pub(super) const MAX_JOBS: usize = 8;
/// 等待转交写入线程的应答总量上限。
pub(super) const REPLY_BYTES: usize = 32 << 20;
/// 文件超过 [`PLUGIN_TEXT_LIMIT`] 时返回的错误码，与文档过大相同。
pub(super) const TOO_LARGE: i32 = -32001;
/// 同时进行的请求过多时返回的错误码。
pub(super) const BUSY: i32 = -32005;
/// 位置不在本机，也不在本窗口工作区所在、连接可用的主机上时返回的错误码。
pub(super) const UNREACHABLE: i32 = -32006;
/// 程序无法启动、文件无法读写或连接中断时返回的错误码。
pub(super) const FAILED: i32 = -32007;

/// `winc/run` 的参数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct RunRequest {
    /// 程序和参数。
    argv: Vec<String>,
    /// 工作目录，没有时为工作区。
    cwd: Option<FileRef>,
    /// 写入标准输入的文字。
    stdin: String,
    /// 时限。
    timeout: Duration,
}

/// 在工作线程上执行的请求。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum HostRequest {
    /// `winc/run`。
    Run(RunRequest),
    /// `winc/readFile`。
    Read(FileRef, Option<Chunk>, Option<DocumentId>, bool),
    /// `winc/writeFile`：位置与要写入的内容。
    Write(FileRef, Vec<u8>, Option<Chunk>, Option<String>),
}

/// 请求失败时的错误码和说明。
pub(super) type Failure = (i32, String);

fn write_conflict() -> Failure {
    (CONFLICT, t!("plugin-log-code-write-conflict").to_owned())
}

/// 工作线程上执行完的一个请求。
#[derive(Debug)]
pub(super) struct Reply {
    page_save: bool,
    /// 请求在进程中的序号。
    token: u64,
    /// 发起请求时进程的启动序号，进程重新启动后的结果被丢弃。
    generation: u64,
    receipt: Receipt,
    /// 请求的标识。
    id: Json,
    /// 方法名。
    method: &'static str,
    /// 结果或失败的原因。
    result: Result<Payload, Failure>,
}

/// 程序输出在写入线程转换为文字，等待投递期间只保留原始字节。
#[derive(Debug)]
enum Payload {
    File(Json),
    Program(HeadOutput),
}

impl Payload {
    fn json(self) -> Json {
        match self {
            Self::File(value) => value,
            Self::Program(output) => program_result(output),
        }
    }
}

/// 工作线程放入、界面线程取走的执行结果，同时累计待发应答的字节数。
#[derive(Debug, Default)]
pub(super) struct ReplyQueue {
    queue: Mutex<VecDeque<Reply>>,
    bytes: AtomicUsize,
}

impl ReplyQueue {
    pub(super) fn push(&self, mut reply: Reply) {
        let mut queue = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
        let mut size = reply.bytes();
        let current = self.bytes.load(Ordering::Acquire);
        if !reply.page_save
            && reply.method != "winc/writeFile"
            && reply.result.is_ok()
            && current > 0
            && current.saturating_add(size) > REPLY_BYTES
        {
            if let Ok(Payload::Program(output)) = &mut reply.result {
                // 已执行完的命令不能回答 BUSY（可能诱发重复执行），裁剪输出字节并标记截断。
                if !output.stdout.bytes.is_empty() {
                    output.stdout.bytes.clear();
                    output.stdout.truncated = true;
                }
                if !output.stderr.bytes.is_empty() {
                    output.stderr.bytes.clear();
                    output.stderr.truncated = true;
                }
            } else {
                reply.result = Err((BUSY, t!("plugin-log-code-reply-full").to_owned()));
            }
            size = reply.bytes();
        }
        self.bytes.fetch_add(size, Ordering::AcqRel);
        queue.push_back(reply);
    }

    pub(super) fn bytes(&self) -> usize {
        self.bytes.load(Ordering::Acquire)
    }

    fn try_take(&self, ready: impl FnOnce(usize) -> bool) -> Option<Take> {
        let mut done = self.queue.try_lock().ok()?;
        let Some(next) = done.front() else {
            return Some(Take::Empty);
        };
        if !ready(next.bytes()) {
            return Some(Take::Wait);
        }
        let reply = done.pop_front()?;
        self.bytes.fetch_sub(reply.bytes(), Ordering::AcqRel);
        Some(Take::Ready(reply, !done.is_empty()))
    }

    #[cfg(all(test, unix))]
    pub(super) fn extend(&self, items: impl IntoIterator<Item = Reply>) {
        let mut done = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
        for item in items {
            self.bytes.fetch_add(item.bytes(), Ordering::AcqRel);
            done.push_back(item);
        }
    }
}

enum Take {
    Empty,
    Wait,
    Ready(Reply, bool),
}

/// 工作线程放入、界面线程取走的执行结果。
pub(super) type Replies = Arc<ReplyQueue>;

/// 编码完成后再次确认应答所属的工作区和连接。
pub(super) fn session_response(receipt: &Receipt, id: Json, method: &str, body: String) -> String {
    if receipt.valid() {
        return body;
    }
    let reason = if receipt.session.is_some() && method == "winc/run" {
        t!("plugin-log-code-run-unknown")
    } else if receipt.session.is_some() && method == "winc/writeFile" {
        t!("plugin-log-code-write-unknown")
    } else {
        t!("plugin-log-code-session-lost")
    };
    messages::error_response(id, UNREACHABLE, reason)
}

impl Reply {
    /// 统计写入线程接收的结果与请求标识的字节数。
    fn bytes(&self) -> usize {
        let data = match &self.result {
            Ok(Payload::Program(output)) => output.stdout.bytes.len() + output.stderr.bytes.len(),
            Ok(Payload::File(Json::Object(fields))) => {
                fields.values().filter_map(Json::as_str).map(str::len).sum()
            }
            Err((_, text)) => text.len(),
            _ => 0,
        };
        data + self.id.as_str().map_or(0, str::len) + 1024
    }
}

/// 正在执行的请求。
#[derive(Debug)]
pub(super) struct Job {
    /// 请求在进程中的序号。
    token: u64,
    request: Option<Json>,
    /// 是否为 `winc/run`。
    run: bool,
    stage: Option<Box<Content>>,
    /// 进程停止或工作区切换时取消任务。
    pub(super) cancel: Cancel,
}

impl Job {
    /// 同时释放暂存输入的存活凭据，使正在复制的文件停止读取。
    pub(super) fn cancel_request(&mut self, id: &Json) {
        if self.request.as_ref() == Some(id) {
            self.cancel.cancel();
            self.stage = None;
        }
    }
}

/// 已取消请求的应答。
pub(super) fn cancelled() -> Failure {
    (-32800, t!("plugin-log-code-cancelled").to_owned())
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// 读取 `winc/run` 的参数。
pub(super) fn run(params: &Json) -> Result<Request, Reason> {
    let method = "winc/run";
    let bad = |field| Reason::BadParams { method, field };
    let argv = argv::read(params, method)?;
    let cwd = match params.get("cwd") {
        None | Some(Json::Null) => None,
        Some(cwd) => Some(read_file_ref(cwd, method, Some("cwd"))?),
    };
    let stdin = match params.get("stdin") {
        None | Some(Json::Null) => String::new(),
        Some(Json::String(stdin)) if stdin.len() <= MAX_STDIN => stdin.clone(),
        Some(_) => return Err(bad("stdin")),
    };
    let timeout = match params.get("timeout") {
        None | Some(Json::Null) => DEFAULT_TIMEOUT,
        Some(Json::Number(n)) if *n > 0.0 && *n <= MAX_TIMEOUT => *n,
        Some(_) => return Err(bad("timeout")),
    };
    let timeout = Duration::from_secs_f64(timeout);
    Ok(Request::Host(HostRequest::Run(RunRequest {
        argv,
        cwd,
        stdin,
        timeout,
    })))
}

/// 单个分块解码后的字节数上限。
pub(super) const MAX_CHUNK: usize = 512 << 10;

/// 分块的起点及读取长度或写入总长度，均按字节计。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Chunk {
    offset: usize,
    length: usize,
}

fn chunk(
    params: &Json,
    method: &'static str,
    write: Option<usize>,
) -> Result<Option<Chunk>, Reason> {
    if params.get("offset").is_none() && params.get("length").is_none() {
        return Ok(None);
    }
    let read = |field, max| {
        messages::integer(params.get(field), 0.0, max as f64)
            .map(|n| n as usize)
            .ok_or(Reason::BadParams { method, field })
    };
    let offset = read("offset", PLUGIN_TEXT_LIMIT)?;
    let length = read(
        "length",
        if write.is_some() {
            PLUGIN_TEXT_LIMIT
        } else {
            MAX_CHUNK
        },
    )?;
    if write.map_or(length == 0, |n| {
        n > MAX_CHUNK || offset + n > length || (n == 0 && length > 0)
    }) {
        return Err(Reason::BadParams {
            method,
            field: "length",
        });
    }
    Ok(Some(Chunk { offset, length }))
}

/// 读取 `winc/readFile` 的参数。
pub(super) fn read_file(params: &Json) -> Result<Request, Reason> {
    let file = read_file_ref(params, "winc/readFile", None)?;
    if let Some(request) = super::buffers::unsaved(params, &file)? {
        return Ok(request);
    }
    let tab = params
        .get("tab")
        .map(|value| {
            messages::integer(Some(value), 0.0, messages::MAX_INTEGER)
                .map(DocumentId)
                .ok_or(Reason::BadParams {
                    method: "winc/readFile",
                    field: "tab",
                })
        })
        .transpose()?;
    Ok(Request::Host(HostRequest::Read(
        file,
        chunk(params, "winc/readFile", None)?,
        tab,
        match params.get("staged") {
            None => false,
            Some(Json::Bool(staged))
                if !*staged
                    || tab.is_some()
                        && params.get("offset").is_none()
                        && params.get("length").is_none() =>
            {
                *staged
            }
            _ => {
                return Err(Reason::BadParams {
                    method: "winc/readFile",
                    field: "staged",
                });
            }
        },
    )))
}

/// 读取 `winc/writeFile` 的参数：位置，以及 `text` 或 `base64` 二者之一。
pub(super) fn write_file(params: &Json) -> Result<Request, Reason> {
    let method = "winc/writeFile";
    let bad = |field| Reason::BadParams { method, field };
    let file = read_file_ref(params, method, None)?;
    if let Some(request) = super::buffers::plain_write(params, &file) {
        return Ok(request);
    }
    let data = match (params.get("text"), params.get("base64")) {
        (Some(Json::String(text)), None) => text.as_bytes().to_vec(),
        (None, Some(Json::String(text))) => base64::decode(text).ok_or_else(|| bad("base64"))?,
        _ => return Err(bad("text")),
    };
    if data.len() > PLUGIN_TEXT_LIMIT {
        return Err(bad("text"));
    }
    let chunk = chunk(params, method, Some(data.len()))?;
    let token = match params.get("saveToken") {
        None => None,
        Some(Json::String(token)) if (1..=64).contains(&token.len()) => Some(token.clone()),
        _ => return Err(bad("saveToken")),
    };
    Ok(Request::Host(HostRequest::Write(file, data, chunk, token)))
}

/// `winc/run` 运行程序的位置。
enum Place {
    /// 本机，值为工作目录，没有时沿用 Winc 的。
    Local(Option<PathBuf>),
    /// 远端主机，值为工作目录的虚拟路径。
    Remote(PathBuf),
}

/// 返回读写失败的文件位置和错误说明。
pub(super) fn io_failure(path: &Path, error: &std::io::Error) -> Failure {
    let target = shown(path);
    let text = t!(
        "plugin-log-code-io-failed",
        target = target,
        error = error.to_string()
    );
    (FAILED, text)
}

/// 返回文件或程序未获授权的错误。
pub(super) fn denied() -> Failure {
    (DENIED, t!("plugin-log-code-denied").to_owned())
}

/// 工作区或连接已变更。
pub(super) fn lost() -> Failure {
    (UNREACHABLE, t!("plugin-log-code-session-lost").to_owned())
}

/// 返回在途请求或槽位已满的错误。
pub(super) fn busy(count: usize) -> Failure {
    (BUSY, t!("plugin-log-code-busy", count = count).to_owned())
}

/// 保存目标与首次读取共用版本，后续读取不能替换编辑所依据的版本。
#[derive(Default)]
struct PageFile {
    disk: Option<DiskVersion>,
    save: Option<SaveWrite>,
    ordinary: Option<Arc<writes::Ordinary>>,
    protected: Vec<PathBuf>,
}

/// 保存结束时写入资格随请求释放，所有分块共用同一个截止时间。
struct SaveWrite {
    written: Weak<AtomicBool>,
    until: Instant,
}

impl PageFile {
    fn read(
        app: &App,
        plugin: &str,
        path: &Path,
        tab: Option<DocumentId>,
    ) -> Result<Self, Failure> {
        let pages = &app.plugins.as_ref().ok_or_else(denied)?.pages;
        let open = if let Some(tab) = tab {
            Some(
                pages
                    .get(tab)
                    .filter(|p| {
                        p.plugin == plugin && p.file.as_deref() == Some(path) && !p.detached()
                    })
                    .ok_or_else(denied)?,
            )
        } else {
            if !pages.unique_file(plugin, path) {
                return Err(denied());
            }
            pages.file_page(plugin, path).filter(|p| !p.detached())
        };
        Ok(Self {
            disk: open.and_then(|p| p.disk.clone()),
            ..Self::default()
        })
    }

    fn write(
        app: &App,
        plugin: &str,
        path: &Path,
        token: Option<&str>,
        received: Instant,
    ) -> Result<Self, Failure> {
        let plugins = app.plugins.as_ref().ok_or_else(denied)?;
        let code = &plugins.code;
        let mut page = Self::default();
        let owner = if let Some(token) = token {
            let (pending, (disk, written, until)) = code
                .saving
                .iter()
                .find_map(|p| {
                    p.writer(plugin, token, path, received)
                        .map(|write| (p, write))
                })
                .ok_or_else(denied)?;
            if !pending.receipt.valid() {
                return Err(lost());
            }
            page.disk = Some(disk);
            page.save = Some(SaveWrite { written, until });
            Some(pending.tab)
        } else {
            page.ordinary = Some(code.writes.begin(received, path));
            None
        };
        page.protected = protected(app, path, owner)?;
        Ok(page)
    }
}

pub(super) fn protected(
    app: &App,
    path: &Path,
    owner: Option<DocumentId>,
) -> Result<Vec<PathBuf>, Failure> {
    let plugins = app.plugins.as_ref().ok_or_else(denied)?;
    let code = &plugins.code;
    if plugins.pages.iter().next().is_none() && code.saving.is_empty() {
        return Ok(Vec::new());
    }
    // 仅豁免已核实没有修改的标签。超出扫描范围的文件页面仍受保护。
    let clean: std::collections::HashSet<_> = app
        .editor
        .documents
        .iter()
        .take(process::MAX_TABS)
        .filter(|doc| doc.reading == Some(winc_editor::Reading::Page) && !doc.is_dirty())
        .map(|doc| doc.id)
        .collect();
    let mut protected = Vec::new();
    let target = winc_backend::locate(path).map(|at| at.target);
    let mut remaining = 256 << 10;
    let mut protect = |other: &Path| -> Result<(), Failure> {
        if other == path
            || protected.len() == process::MAX_TABS
            || other.as_os_str().len() > remaining
        {
            return Err(write_conflict());
        }
        remaining -= other.as_os_str().len();
        if winc_backend::locate(other).map(|at| at.target) == target {
            protected.push(other.to_owned());
        }
        Ok(())
    };
    for (index, open) in plugins.pages.iter().enumerate() {
        if index == process::MAX_TABS {
            return Err(write_conflict());
        }
        if Some(open.doc) != owner
            && let Some(file) = &open.file
            && (!clean.contains(&open.doc) || app.page_request_pending(open.doc))
        {
            protect(file)?;
        }
    }
    for pending in &code.saving {
        if Some(pending.tab) != owner
            && let Some(dest) = pending.destination()
        {
            protect(dest)?;
        }
    }
    Ok(protected)
}

impl PageFile {
    fn bytes(
        &self,
        path: &Path,
        data: Option<&[u8]>,
        access: &fs::FileAccess<'_>,
    ) -> Result<Vec<u8>, Failure> {
        self.complete(path, data, access, self.ordinary.as_deref())
    }

    fn complete(
        &self,
        path: &Path,
        data: Option<&[u8]>,
        access: &fs::FileAccess<'_>,
        ordinary: Option<&writes::Ordinary>,
    ) -> Result<Vec<u8>, Failure> {
        let access = fs::FileAccess {
            deadline: self
                .save
                .as_ref()
                .map_or(access.deadline, |save| save.until),
            cancelled: &|| {
                (access.cancelled)()
                    || self
                        .save
                        .as_ref()
                        .is_some_and(|save| save.written.strong_count() == 0)
            },
            ..*access
        };
        let result = if let Some(disk) = &self.disk {
            let mut version = disk.try_lock().map_err(|_| busy(1))?;
            if let Some(bytes) = data {
                version.write(path, &access, |meta| {
                    access.write_excluding(path, bytes, Some(meta), &self.protected)
                })
            } else if version.unread() {
                let mut meta = None;
                let result = access.transfer_checked(path, data, &mut meta);
                if result.is_ok() {
                    version.record_read(meta, false);
                }
                result
            } else {
                access.transfer(path, data)
            }
        } else if let Some(bytes) = data {
            ordinary
                .ok_or_else(denied)?
                .write(path, bytes, &self.protected, &access)
        } else {
            access.transfer(path, None)
        };
        if result.is_ok()
            && let Some(done) = self.save.as_ref().and_then(|save| save.written.upgrade())
        {
            done.store(true, Ordering::Release);
        }
        result
            .map_err(|error| self.failure(path, &error, access.session.is_some() && data.is_some()))
    }

    fn failure(&self, path: &Path, error: &std::io::Error, remote_write: bool) -> Failure {
        match error.kind() {
            std::io::ErrorKind::AlreadyExists if self.ordinary.is_some() => write_conflict(),
            std::io::ErrorKind::AlreadyExists if self.disk.is_some() => {
                (CONFLICT, t!("plugin-page-conflict").to_owned())
            }
            std::io::ErrorKind::FileTooLarge => {
                (TOO_LARGE, t!("plugin-log-code-file-too-large").to_owned())
            }
            std::io::ErrorKind::PermissionDenied => denied(),
            std::io::ErrorKind::TimedOut | std::io::ErrorKind::BrokenPipe if remote_write => {
                (FAILED, t!("plugin-log-code-write-unknown").to_owned())
            }
            _ => io_failure(path, error),
        }
    }
}

/// 按进程各保留一份读取快照和一份尚未写出的内容。
#[derive(Default, Clone)]
pub(super) struct Transfers {
    read: Arc<Mutex<Option<Sequence>>>,
    write: Arc<Mutex<Option<Sequence>>>,
}

struct Sequence {
    page: Option<Weak<AtomicBool>>,
    ordinary: Option<Arc<writes::Ordinary>>,
    disk: Option<DiskVersion>,
    path: PathBuf,
    root: Option<PathBuf>,
    session: Option<Session>,
    bytes: Vec<u8>,
    next: usize,
    total: usize,
}

impl Transfers {
    /// 非分块写入开始前放弃同一路径未完成的分块缓冲，避免阻塞自身。
    fn clear_write(&self, path: &Path) {
        let mut pending = self.write.lock().unwrap_or_else(PoisonError::into_inner);
        let stale = if pending.as_ref().is_some_and(|s| s.path == path) {
            pending.take()
        } else {
            None
        };
        drop(pending);
        drop(stale);
    }

    /// 只在工作线程执行。各分块必须连续，收齐后才一次性替换文件。
    fn part(
        &self,
        path: &Path,
        data: Option<&[u8]>,
        chunk: Chunk,
        page: &PageFile,
        access: &fs::FileAccess<'_>,
    ) -> Result<Json, Failure> {
        let Chunk { offset, length } = chunk;
        let slot = if data.is_some() {
            &self.write
        } else {
            &self.read
        };
        let mut pending = slot.try_lock().map_err(|_| busy(1))?;
        let invalid = || {
            (
                messages::INVALID_PARAMS,
                t!("plugin-log-code-chunk").to_owned(),
            )
        };
        if offset == 0 {
            *pending = None;
            let bytes = if data.is_some() {
                Vec::new()
            } else {
                page.bytes(path, None, access)?
            };
            *pending = Some(Sequence {
                page: page.save.as_ref().map(|s| s.written.clone()),
                ordinary: page.ordinary.clone(),
                disk: page.disk.clone(),
                path: path.to_owned(),
                root: access.root.map(Path::to_owned),
                session: access.session.cloned(),
                next: 0,
                total: length,
                bytes,
            });
        }
        let Some(sequence) = pending.as_mut().filter(|s| {
            s.path == path
                && match (&s.disk, &page.disk) {
                    (None, None) => true,
                    (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                    _ => false,
                }
                && match (&s.page, &page.save) {
                    (None, None) => true,
                    (Some(a), Some(b)) => Weak::ptr_eq(a, &b.written),
                    _ => false,
                }
                && s.next == offset
                && s.root.as_deref() == access.root
                && s.session.as_ref().is_none_or(Session::current)
        }) else {
            let stale = pending.take();
            drop(pending);
            drop(stale);
            return Err(invalid());
        };
        if let Some(data) = data {
            if length != sequence.total {
                let stale = pending.take();
                drop(pending);
                drop(stale);
                return Err(invalid());
            }
            sequence.bytes.extend_from_slice(data);
            sequence.next += data.len();
            let done = sequence.next == length;
            if done {
                let complete = pending.take().ok_or_else(invalid)?;
                drop(pending);
                page.complete(
                    path,
                    Some(&complete.bytes),
                    access,
                    complete.ordinary.as_deref(),
                )?;
            }
            return Ok(Json::object([("written", Json::Bool(done))]));
        }
        sequence.next = (offset + length).min(sequence.bytes.len());
        let result = Json::object([
            (
                "base64",
                Json::String(encode_base64(&sequence.bytes[offset..sequence.next])),
            ),
            ("length", Json::Number(sequence.bytes.len() as f64)),
        ]);
        if sequence.next == sequence.bytes.len() {
            *pending = None
        }
        Ok(result)
    }
}

fn transfer(
    page: &PageFile,
    path: &Path,
    data: Option<&[u8]>,
    access: &fs::FileAccess<'_>,
) -> Result<Json, Failure> {
    let bytes = page.bytes(path, data, access)?;
    if data.is_some() {
        return Ok(Json::object([("written", Json::Bool(true))]));
    }
    Ok(match String::from_utf8(bytes) {
        Ok(text) => Json::object([("text", Json::String(text))]),
        Err(error) => Json::object([("base64", Json::String(encode_base64(error.as_bytes())))]),
    })
}

/// 返回输出的开头 `head` 的文字，不构成 UTF-8 的字节换成替换字符。
fn output_text(head: &winc_editor::shell::Head) -> Json {
    Json::String(String::from_utf8_lossy(&head.bytes).into_owned())
}

/// 在工作线程上校验远端 `dir` 位于远端 `root` 内（绑定 `session`，响应取消与超时）。
fn check_remote_dir(
    root: &Path,
    dir: &Path,
    session: Option<&Session>,
    cancel: &Cancel,
    deadline: Instant,
) -> Result<PathBuf, Failure> {
    let session = session.ok_or_else(lost)?;
    let base = winc_backend::locate(root).ok_or_else(denied)?;
    let at = winc_backend::locate(dir)
        .filter(|at| at.target == base.target)
        .ok_or_else(denied)?;
    let root_str = std::str::from_utf8(&base.path).map_err(|_| denied())?;
    let root_trim = root_str.trim_end_matches('/');
    let dir_str = std::str::from_utf8(&at.path).map_err(|_| denied())?;
    let relative = if dir_str == root_trim {
        ""
    } else {
        dir_str
            .strip_prefix(root_trim)
            .and_then(|s| s.strip_prefix('/'))
            .ok_or_else(denied)?
    };
    let is_cancelled = || cancel.is_cancelled();
    let resolved = super::super::background::remote_contained_with(
        root,
        root_str,
        relative,
        &|| {
            if !session.current() {
                return Err(std::io::ErrorKind::NotConnected.into());
            }
            if cancel.is_cancelled() {
                return Err(std::io::ErrorKind::Interrupted.into());
            }
            if Instant::now() >= deadline {
                return Err(std::io::ErrorKind::TimedOut.into());
            }
            Ok(())
        },
        |p| session.metadata(p, false, deadline, &is_cancelled),
        |p| session.read_link(p, deadline, &is_cancelled),
    )
    .map_err(|e| {
        if e.kind() == std::io::ErrorKind::PermissionDenied {
            denied()
        } else {
            io_failure(dir, &e)
        }
    })?;
    if !session
        .metadata(&resolved, true, deadline, &is_cancelled)
        .map_err(|e| io_failure(&resolved, &e))?
        .is_dir()
    {
        return Err(denied());
    }
    Ok(resolved)
}

/// 在 `place` 运行 `request`，本机的程序在用户 shell 的环境 `shell` 中查找。要等程序结束，
/// 在工作线程上调用。
fn run_program(
    shell: &Shell,
    (place, cwd_root): (&Place, Option<&Path>),
    request: RunRequest,
    cancel: &Cancel,
    session: Option<&Session>,
    grants: &[Permission],
    deadline: Instant,
) -> Result<Payload, Failure> {
    let (local_cwd, remote_cwd) = match (cwd_root, place) {
        (Some(root), Place::Local(Some(dir))) => (Some(scope::canonical_inside(dir, root)?), None),
        (Some(root), Place::Remote(dir)) => (
            None,
            Some(check_remote_dir(root, dir, session, cancel, deadline)?),
        ),
        _ => (None, None),
    };
    let RunRequest { argv, stdin, .. } = request;
    let windows = session.map_or(cfg!(windows), |session| session.host().is_windows());
    let program = &argv[0];
    if !argv::permitted(grants, &argv, windows) {
        return Err(denied());
    }
    let failed = |error: String| {
        let text = t!(
            "plugin-log-code-run-failed",
            program = program.as_str(),
            error = error
        );
        (FAILED, text)
    };
    let mut command = match place {
        Place::Local(dir) => {
            let cwd = local_cwd.as_deref().or(dir.as_deref());
            let path = process::program_path(shell, cwd, program).map_err(failed)?;
            let mut command = shell.command(&path);
            if let Some(dir) = cwd {
                command.current_dir(dir);
            }
            command
        }
        Place::Remote(dir) => {
            let program = if windows {
                winc_config::plugin::windows_program(program)
            } else {
                std::borrow::Cow::Borrowed(program.as_str())
            };
            let mut command = std::process::Command::new(program.as_ref());
            command.current_dir(remote_cwd.as_deref().unwrap_or(dir.as_path()));
            command
        }
    };
    command.args(&argv[1..]);
    let output = winc_editor::shell::capture_head(
        &mut command,
        stdin.into_bytes(),
        deadline,
        cancel,
        MAX_OUTPUT,
        session,
    )
    .map_err(|error| {
        if session.is_some()
            && matches!(
                error.kind(),
                std::io::ErrorKind::BrokenPipe
                    | std::io::ErrorKind::TimedOut
                    | std::io::ErrorKind::UnexpectedEof
            )
        {
            (UNREACHABLE, t!("plugin-log-code-run-unknown").to_owned())
        } else {
            failed(error.to_string())
        }
    })?;
    if session.is_some() && output.timed_out {
        return Err((FAILED, t!("plugin-log-code-run-unknown").to_owned()));
    }
    Ok(Payload::Program(output))
}

fn program_result(output: HeadOutput) -> Json {
    let HeadOutput {
        code,
        timed_out,
        stdout,
        stderr,
    } = output;
    Json::object([
        (
            "code",
            code.map_or(Json::Null, |code| Json::Number(f64::from(code))),
        ),
        ("stdout", output_text(&stdout)),
        ("stderr", output_text(&stderr)),
        ("stdoutTruncated", Json::Bool(stdout.truncated)),
        ("stderrTruncated", Json::Bool(stderr.truncated)),
        ("timedOut", Json::Bool(timed_out)),
    ])
}

impl App {
    /// 在两次运行中复用请求标识和序号，让旧应答先进入新进程的应答箱。
    #[cfg(all(test, unix))]
    pub(in crate::app) fn check_late_reply(&mut self, plugin: &str, id: Json) {
        let start = |app: &mut App, value| {
            let process = app
                .plugins
                .as_mut()
                .unwrap()
                .code
                .running
                .get_mut(plugin)
                .unwrap();
            process.jobs.push(Job {
                request: None,
                token: 1,
                run: true,
                stage: None,
                cancel: Cancel::default(),
            });
            Reply {
                page_save: false,
                token: 1,
                generation: process.generation,
                receipt: Receipt::default(),
                id: id.clone(),
                method: "winc/run",
                result: Ok(Payload::File(Json::Number(value))),
            }
        };
        let late = start(self, 1.0);
        self.code_fake_stop(plugin);
        self.code_fake_start(plugin, "python3 main.py");
        let fresh = start(self, 2.0);
        assert_ne!(late.generation, fresh.generation);
        let process = self
            .plugins
            .as_ref()
            .unwrap()
            .code
            .running
            .get(plugin)
            .unwrap();
        process.replies.extend([late, fresh]);
        self.code_wake(plugin);
        assert!(self.code_fake_sent(plugin).is_empty());
        self.code_wake(plugin);
        assert_eq!(
            self.code_fake_sent(plugin),
            [messages::response(id, Json::Number(2.0))]
        );
    }

    /// 处理插件 `plugin` 的请求 `id`（方法 `method`）：检查位置之后交给工作线程执行。
    pub(super) fn code_host(
        &mut self,
        plugin: &str,
        id: Json,
        method: &'static str,
        request: HostRequest,
        received: Instant,
        receipt: &workspace::Receipt,
    ) {
        let Some(code) = self.contributions().and_then(|all| all.code.get(plugin)) else {
            return self.code_answer(plugin, id, method, Err(denied()));
        };
        let grants = Arc::clone(&code.grants);
        let staged = matches!(request, HostRequest::Read(_, _, _, true));
        let (file, write, chunk, tab) = match request {
            HostRequest::Run(run) => {
                let place = match self.code_run_place(run.cwd.as_ref()) {
                    Ok(place) => place,
                    Err(error) => return self.code_answer(plugin, id, method, Err(error)),
                };
                let cwd_root = if run.cwd.is_some() && !grants.contains(&Permission::AllFiles) {
                    let dir = match &place {
                        Place::Remote(dir) => dir.as_path(),
                        Place::Local(Some(dir)) => dir.as_path(),
                        Place::Local(None) => {
                            return self.code_answer(plugin, id, method, Err(denied()));
                        }
                    };
                    match self.code_workspace_dir(dir) {
                        Ok(matched_root) => Some(matched_root),
                        Err(error) => return self.code_answer(plugin, id, method, Err(error)),
                    }
                } else {
                    None
                };
                let dir = match &place {
                    Place::Remote(dir) => Some(dir.as_path()),
                    Place::Local(_) => None,
                };
                let bound = match receipt.bind(dir) {
                    Ok(bound) => bound,
                    Err(error) => return self.code_answer(plugin, id, method, Err(error)),
                };
                let shell = self.format.formatter.shell().clone();
                let deadline = received + run.timeout;
                return self.code_spawn(
                    plugin,
                    (id, method, None),
                    false,
                    bound,
                    move |cancel, bound| {
                        run_program(
                            &shell,
                            (&place, cwd_root.as_deref()),
                            run,
                            cancel,
                            bound.session.as_ref(),
                            &grants,
                            deadline,
                        )
                    },
                );
            }
            HostRequest::Read(file, chunk, tab, _) => (file, None, chunk, tab),
            HostRequest::Write(file, data, chunk, token) => {
                (file, Some((data, token)), chunk, None)
            }
        };
        let path = match self.code_reach(&file) {
            Ok(path) => path,
            Err(error) => {
                return self.code_answer(plugin, id, method, Err((UNREACHABLE, error.text())));
            }
        };
        let bound = match receipt.bind(Some(&path)) {
            Ok(bound) => bound,
            Err(error) => return self.code_answer(plugin, id, method, Err(error)),
        };
        let deadline = Instant::now() + FILE_TIMEOUT;
        // 用户放下或选中的文件只能读取，且只限这个确切的路径。
        let granted = write.is_none() && self.code_user_file(plugin, &path);
        let (data, page) = match write {
            Some((data, token)) => (
                Some(data),
                PageFile::write(self, plugin, &path, token.as_deref(), received),
            ),
            None => (None, PageFile::read(self, plugin, &path, tab)),
        };
        let page = match page {
            Ok(page) => page,
            Err(error) => return self.code_answer(plugin, id, method, Err(error)),
        };
        // 本页读取和持有效保存凭据的写入由页面授权，其他路径按清单核对。
        let mut page_root = None;
        let scope = if let Some(disk) = &page.disk {
            if !grants.contains(&Permission::AllFiles) {
                page_root = self.workspace_root_for(&path);
            }
            if staged && let Some(tab) = tab {
                return self.stage_content(plugin, id, tab, (path, page_root), disk.clone(), bound);
            }
            None
        } else if granted {
            None
        } else {
            Some((grants, self.editor.root().map(Path::to_owned)))
        };
        let transfers = self
            .plugins
            .as_ref()
            .and_then(|p| p.code.running.get(plugin))
            .map(|process| process.transfers.clone());
        self.code_spawn(
            plugin,
            (id, method, None),
            page.save.is_some(),
            bound,
            move |cancel, bound| {
                let root = match &scope {
                    Some((grants, dir)) => scope::root(grants, dir.as_deref())?,
                    None => page_root.as_deref(),
                };
                let access = fs::FileAccess {
                    root,
                    limit: PLUGIN_TEXT_LIMIT,
                    session: bound.session.as_ref(),
                    deadline,
                    cancelled: &|| cancel.is_cancelled() || !bound.valid(),
                };
                if let Some(chunk) = chunk {
                    return transfers
                        .ok_or_else(denied)?
                        .part(&path, data.as_deref(), chunk, &page, &access)
                        .map(Payload::File);
                }
                if data.is_some()
                    && let Some(transfers) = &transfers
                {
                    transfers.clear_write(&path);
                }
                transfer(&page, &path, data.as_deref(), &access).map(Payload::File)
            },
        );
    }

    /// `winc/run` 运行程序的位置：给出 `cwd` 时为它所在的机器，否则为工作区所在的机器。没有
    /// 工作区时在本机的主目录运行。
    fn code_run_place(&self, cwd: Option<&FileRef>) -> Result<Place, Failure> {
        let unreachable = |error: place::Unreachable| (UNREACHABLE, error.text());
        if let Some(cwd) = cwd {
            let dir = self.code_reach(cwd).map_err(unreachable)?;
            return Ok(match winc_backend::is_remote(&dir) {
                true => Place::Remote(dir),
                false => Place::Local(Some(dir)),
            });
        }
        let Some(root) = self.editor.root() else {
            return Ok(Place::Local(crate::app::workspace::picker::home_dir()));
        };
        let Some(at) = winc_backend::locate(root) else {
            return Ok(Place::Local(Some(root.to_path_buf())));
        };
        match self.code_connected_host() {
            Some(host) if host == at.target => Ok(Place::Remote(root.to_path_buf())),
            _ => Err(unreachable(place::Unreachable::Host(
                at.target.as_str().to_owned(),
            ))),
        }
    }

    /// 在工作线程上执行插件 `plugin` 的请求 `work`，`call` 为请求的标识和方法名。
    /// 同类请求已有 [`MAX_JOBS`] 个在进行时拒绝。
    fn code_spawn(
        &mut self,
        plugin: &str,
        (id, method, stage): (Json, &'static str, Option<Box<Content>>),
        page_save: bool,
        receipt: Receipt,
        work: impl FnOnce(&Cancel, &Receipt) -> Result<Payload, Failure> + Send + 'static,
    ) {
        let proxy = self.link.proxy.clone();
        let running = (self.plugins.as_ref()).and_then(|p| p.code.running.get(plugin));
        let run = method == "winc/run";
        let busy = running.map(|process| process.jobs.iter().filter(|job| job.run == run).count());
        if busy.is_some_and(|count| count >= MAX_JOBS) {
            return self.code_answer(plugin, id, method, Err(super::host::busy(MAX_JOBS)));
        }
        let Some(process) = (self.plugins.as_mut()).and_then(|p| p.code.running.get_mut(plugin))
        else {
            return;
        };
        if !page_save
            && process
                .replies
                .bytes()
                .saturating_add(process.deferred_bytes)
                >= REPLY_BYTES
        {
            let text = t!("plugin-log-code-reply-full").to_owned();
            return self.code_answer(plugin, id, method, Err((BUSY, text)));
        }
        process.tokens += 1;
        let token = process.tokens;
        let cancel = Cancel::default();
        process.jobs.push(Job {
            request: (run || method == "winc/readFile").then(|| id.clone()),
            token,
            run,
            stage,
            cancel: cancel.clone(),
        });
        let replies = Arc::downgrade(&process.replies);
        let generation = process.generation;
        let name = plugin.to_owned();
        winc_editor::background::spawn_blocking(move || {
            let result = if cancel.is_cancelled() || !receipt.valid() {
                Err(lost())
            } else if !page_save
                && replies
                    .upgrade()
                    .is_some_and(|queue| queue.bytes() >= REPLY_BYTES)
            {
                Err((BUSY, t!("plugin-log-code-reply-full").to_owned()))
            } else {
                work(&cancel, &receipt)
            };
            let Some(replies) = replies.upgrade() else {
                return;
            };
            let reply = Reply {
                page_save,
                receipt,
                token,
                generation,
                id,
                method,
                result,
            };
            replies.push(reply);
            if let Some(proxy) = proxy {
                let _ = proxy.send_event(UserEvent::CodePlugin(name));
            }
        });
    }

    /// 应答插件 `plugin` 的请求 `id`：成功时发出结果，失败时把原因写入输出记录并发出错误。
    pub(super) fn code_answer(
        &mut self,
        plugin: &str,
        id: Json,
        method: &'static str,
        result: Result<Json, Failure>,
    ) {
        self.code_session_answer(plugin, id, method, result, None);
    }

    /// 写入应答前核对发起请求时的工作区和连接。
    pub(super) fn code_session_answer(
        &mut self,
        plugin: &str,
        id: Json,
        method: &'static str,
        result: Result<Json, Failure>,
        receipt: Option<Receipt>,
    ) {
        self.send_code_answer(plugin, id, method, result, receipt, true);
    }

    /// 统一记录错误并向插件进程发送 JSON-RPC 应答（可选会话回执包装）。
    pub(super) fn send_code_answer(
        &mut self,
        plugin: &str,
        id: Json,
        method: &'static str,
        result: Result<Json, Failure>,
        receipt: Option<Receipt>,
        log_error: bool,
    ) {
        let bytes = id.as_str().map_or(0, str::len)
            + 1024
            + match &result {
                Ok(_) => 0,
                Err((_, text)) => {
                    if log_error {
                        let line = t!(
                            "plugin-log-code-request-failed",
                            method = method,
                            reason = text.as_str()
                        );
                        self.code_log(plugin, &line);
                    }
                    text.len()
                }
            };
        let process = (self.plugins.as_mut()).and_then(|p| p.code.running.get_mut(plugin));
        if let Some(process) = process {
            process.send_with(bytes, Instant::now(), move || {
                let body = match result {
                    Ok(result) => messages::response(id.clone(), result),
                    Err((code, text)) => messages::error_response(id.clone(), code, &text),
                };
                match receipt {
                    Some(receipt) => session_response(&receipt, id, method, body),
                    None => body,
                }
            });
        }
    }

    /// 取走插件 `plugin` 在工作线程上执行完的请求并应答。请求发出之后进程停止或重新启动过的，
    /// 结果被丢弃。
    pub(super) fn code_take_replies(&mut self, plugin: &str) {
        let Some(plugins) = self.plugins.as_mut() else {
            return;
        };
        let Some(process) = plugins.code.running.get_mut(plugin) else {
            return;
        };
        if process.jobs.is_empty() || !process.running() {
            return;
        }
        let (reply, more) = match process.replies.try_take(|bytes| process.ready(bytes)) {
            None => return,
            Some(Take::Empty) => {
                process.reply_wait = false;
                return;
            }
            Some(Take::Wait) => {
                process.reply_wait = true;
                return;
            }
            Some(Take::Ready(reply, more)) => {
                process.reply_wait = false;
                (reply, more)
            }
        };
        if more && let Some(proxy) = &self.link.proxy {
            let _ = proxy.send_event(UserEvent::CodePlugin(plugin.to_owned()));
        }
        if reply.generation != process.generation {
            return;
        }
        let Some(at) = process.jobs.iter().position(|job| job.token == reply.token) else {
            return;
        };
        let mut job = process.jobs.swap_remove(at);
        if job.cancel.is_cancelled() && reply.receipt.valid() && job.request.is_some() {
            return self.code_answer(plugin, reply.id, reply.method, Err(cancelled()));
        }
        let mut registration = None;
        if let Some(stage) = job.stage.take()
            && reply.result.is_ok()
            && reply.receipt.valid()
        {
            if !plugins
                .pages
                .get(stage.tab)
                .is_some_and(|p| p.plugin == plugin && !p.detached())
                || plugins.code.saving.iter().any(|p| p.tab == stage.tab)
                || self.editor.document(stage.tab).is_none_or(|d| d.is_dirty())
            {
                return self.code_answer(plugin, reply.id, reply.method, Err(write_conflict()));
            }
            registration = Some(stage.registration());
            plugins.code.staged.insert(stage.tab, *stage);
        }
        let bytes = reply.bytes();
        let receipt = reply.receipt;
        let method = reply.method;
        let id = reply.id;
        match reply.result {
            Ok(result) => {
                process.send_with(bytes, Instant::now(), move || {
                    let result = result.json();
                    let published = method == "winc/writeFile"
                        && receipt.session.is_none()
                        && result.get("written") == Some(&Json::Bool(true));
                    let body = messages::response(id.clone(), result);
                    if let Some(register) = registration {
                        if register(&receipt) {
                            body
                        } else {
                            messages::error_response(
                                id,
                                UNREACHABLE,
                                t!("plugin-log-code-session-lost"),
                            )
                        }
                    } else if published {
                        body
                    } else {
                        session_response(&receipt, id, method, body)
                    }
                });
            }
            Err(error) => {
                if !receipt.valid() {
                    return self.code_session_answer(
                        plugin,
                        id,
                        method,
                        Err(lost()),
                        Some(receipt),
                    );
                }
                if reply.page_save && error.0 == CONFLICT {
                    self.notify(NoticeKind::Error, t!("plugin-page-conflict"));
                }
                self.code_session_answer(plugin, id, method, Err(error), Some(receipt));
            }
        }
    }
}
