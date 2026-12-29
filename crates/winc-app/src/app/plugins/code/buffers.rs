//! 代码插件经编辑器缓冲区读写文件：读取未保存的内容、写入，以及写入前的基线。
//!
//! 写入先在工作线程上解析路径并读出文件，再由界面线程把差异作为一个撤销单元应用到文档并保存，
//! 见 [`write`]。写入过的文件的基线见 [`changes`]。

mod changes;
mod reject;
mod write;

use std::path::PathBuf;

use winc_editor::DocumentId;
use winc_editor::shell::PLUGIN_TEXT_LIMIT;

pub(super) use changes::Changes;
use write::Kind;
pub(super) use write::Writing;

use super::editor::text_document;
use super::host::{self, HostRequest};
use super::messages::{self, Reason, Request};
use super::place::{FileRef, file_fields, shown};
use super::*;

/// 文件不是可以编辑的文本文件时返回的错误码。
const NOT_TEXT: i32 = -32012;
/// 没有文件的基线时返回的错误码。
const NO_BASELINE: i32 = -32013;
/// `paths` 中最多的文件数。
const MAX_PATHS: usize = 1024;

/// 经编辑器缓冲区进行的请求。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum BufferRequest {
    /// 带 `unsaved: true` 的 `winc/readFile`：文件在本窗口中以文本标签打开时返回缓冲区的文字。
    ReadUnsaved(FileRef),
    /// 只带文字的 `winc/writeFile`：有 `edit` 权限时经缓冲区写入。
    Write { file: FileRef, text: String },
    /// `winc/getBaseline`。
    Baseline(FileRef),
    /// `winc/listChanges`。
    List,
    /// `winc/keepChanges`，`None` 表示全部。
    Keep(Option<Vec<FileRef>>),
    /// `winc/rejectChanges`，`None` 表示全部。
    Reject(Option<Vec<FileRef>>),
}

/// 读取 `winc/readFile` 中的 `unsaved`。为真时只允许 `path` 或 `remote`，不能与分块、标签或
/// 暂存同时使用。
pub(super) fn unsaved(params: &Json, file: &FileRef) -> Result<Option<Request>, Reason> {
    let bad = Reason::BadParams {
        method: "winc/readFile",
        field: "unsaved",
    };
    match params.get("unsaved") {
        None | Some(Json::Bool(false)) => Ok(None),
        Some(Json::Bool(true)) => {
            let extra = ["tab", "offset", "length", "staged"];
            if extra.iter().any(|field| params.get(field).is_some()) {
                return Err(bad);
            }
            Ok(Some(Request::Buffers(BufferRequest::ReadUnsaved(
                file.clone(),
            ))))
        }
        Some(_) => Err(bad),
    }
}

/// 读取只带文字的 `winc/writeFile`：没有 `base64`、分块和保存凭据时才经缓冲区写入。
pub(super) fn plain_write(params: &Json, file: &FileRef) -> Option<Request> {
    let others = ["base64", "offset", "length", "saveToken"];
    let text = params.get("text").and_then(Json::as_str)?;
    if others.iter().any(|field| params.get(field).is_some()) || text.len() > PLUGIN_TEXT_LIMIT {
        return None;
    }
    Some(Request::Buffers(BufferRequest::Write {
        file: file.clone(),
        text: text.to_owned(),
    }))
}

/// 读取 `winc/getBaseline` 的参数。
pub(super) fn get_baseline(params: &Json) -> Result<Request, Reason> {
    let file = super::place::read_file_ref(params, "winc/getBaseline", None)?;
    Ok(Request::Buffers(BufferRequest::Baseline(file)))
}

/// 读取 `winc/listChanges` 的参数。
pub(super) fn list_changes(_: &Json) -> Result<Request, Reason> {
    Ok(Request::Buffers(BufferRequest::List))
}

/// 读取 `winc/keepChanges` 的参数。
pub(super) fn keep_changes(params: &Json) -> Result<Request, Reason> {
    let paths = read_paths(params, "winc/keepChanges")?;
    Ok(Request::Buffers(BufferRequest::Keep(paths)))
}

/// 读取 `winc/rejectChanges` 的参数。
pub(super) fn reject_changes(params: &Json) -> Result<Request, Reason> {
    let paths = read_paths(params, "winc/rejectChanges")?;
    Ok(Request::Buffers(BufferRequest::Reject(paths)))
}

/// 读取 `paths`：缺失或为 `null` 时为 `None`，否则是本机路径的数组。
fn read_paths(params: &Json, method: &'static str) -> Result<Option<Vec<FileRef>>, Reason> {
    let bad = Reason::BadParams {
        method,
        field: "paths",
    };
    let items = match params.get("paths") {
        None | Some(Json::Null) => return Ok(None),
        Some(Json::Array(items)) if items.len() <= MAX_PATHS => items,
        Some(_) => return Err(bad),
    };
    let path = |item: &Json| match item {
        Json::String(path) if super::place::valid_local_path(path) => {
            Some(FileRef::Local(path.clone()))
        }
        _ => None,
    };
    items
        .iter()
        .map(path)
        .collect::<Option<Vec<_>>>()
        .map(Some)
        .ok_or(bad)
}

impl BufferRequest {
    /// 请求是否按 `READ_RATE` 限制读取文字的速度。
    pub(super) fn reads(&self) -> bool {
        matches!(self, Self::ReadUnsaved(_) | Self::Baseline(_))
    }
}

/// 没有记录改动的文件时的说明。
fn no_baseline(path: &std::path::Path) -> (i32, String) {
    let target = shown(path);
    (
        NO_BASELINE,
        t!("plugin-log-code-no-baseline", target = target),
    )
}

/// 空对象。
pub(super) fn empty() -> Json {
    Json::object(std::iter::empty::<(&str, Json)>())
}

impl App {
    /// 本窗口文件页面标签正在打开或另存为的文件。
    pub(crate) fn open_page_files(&self) -> impl Iterator<Item = &std::path::Path> {
        self.plugins.as_ref().into_iter().flat_map(|p| {
            let open = p.pages.iter().filter_map(|open| open.file.as_deref());
            let saving = p.code.saving.iter().filter_map(|s| s.destination());
            open.chain(saving)
        })
    }

    /// 文件 `file` 在本窗口中已由文件页面打开或正作为文件页面的保存目标。
    pub(in crate::app::plugins) fn has_open_file_page(&self, file: &std::path::Path) -> bool {
        self.file_page_tab(file).is_some()
            || self.plugins.as_ref().is_some_and(|p| {
                p.code.saving.iter().any(|s| s.destination() == Some(file))
                    || host::protected(self, file, None).is_err()
            })
    }

    /// 经已打开的文本文档判断请求是否要检查文件权限，返回该文档。
    pub(super) fn buffer_target(&self, request: &BufferRequest) -> Option<DocumentId> {
        match request {
            BufferRequest::ReadUnsaved(file) => self.open_text_of(file),
            _ => None,
        }
    }

    /// 本窗口中以文本标签打开着 `file` 的文档。
    fn open_text_of(&self, file: &FileRef) -> Option<DocumentId> {
        let path = self.editor.document_path(&self.code_reach(file).ok()?);
        (self.editor.documents.iter())
            .find(|doc| doc.path.as_deref() == Some(path.as_path()) && text_document(doc))
            .map(|doc| doc.id)
    }

    /// 远端（SSH/WSL）文件且插件有文件权限时交由宿主写入。
    fn code_remote_file_write(&self, plugin: &str, file: &FileRef) -> bool {
        self.code_reach(file)
            .is_ok_and(|p| winc_backend::is_remote(&p))
            && (self.contributions().and_then(|all| all.code.get(plugin))).is_some_and(|code| {
                code.grants
                    .iter()
                    .any(|g| matches!(g, Permission::WorkspaceFiles | Permission::AllFiles))
            })
    }

    /// 本窗口的工作区目录下 `file` 对应的文档路径，也用作基线的键。
    fn change_key(&self, file: &FileRef) -> Option<PathBuf> {
        let path = self.code_reach(file).ok()?;
        Some(self.editor.document_path(&path))
    }

    /// 处理插件 `plugin` 的请求 `id`（方法 `method`）。
    pub(super) fn code_buffers(
        &mut self,
        plugin: &str,
        id: Json,
        method: &'static str,
        request: BufferRequest,
        received: Instant,
        receipt: &workspace::Receipt,
    ) {
        match request {
            BufferRequest::ReadUnsaved(file) => {
                self.code_read_unsaved(plugin, id, method, file, received, receipt);
            }
            BufferRequest::Write { file, text }
                if !self.code_has_permission(plugin, &Permission::Edit)
                    || self.code_remote_file_write(plugin, &file) =>
            {
                let write = HostRequest::Write(file, text.into_bytes(), None, None);
                self.code_host(plugin, id, method, write, received, receipt);
            }
            BufferRequest::Write { file, text } => {
                self.code_queue(plugin, (id, method), Kind::Write { file, text }, receipt);
            }
            _ if !self.code_has_permission(plugin, &Permission::Edit) => {
                self.code_answer(plugin, id, method, Err(host::denied()));
            }
            BufferRequest::Baseline(file) => self.code_baseline(plugin, id, method, &file, receipt),
            BufferRequest::List => {
                let result = self.code_list_changes(plugin);
                self.code_answer(plugin, id, method, Ok(result));
            }
            BufferRequest::Reject(paths) => {
                self.code_queue(plugin, (id, method), Kind::Reject(paths), receipt);
            }
            BufferRequest::Keep(paths) => {
                self.code_queue(plugin, (id, method), Kind::Keep(paths), receipt);
            }
        }
    }

    /// 文件已作为文本打开时回复缓冲区的文字，其余情况与普通的 `winc/readFile` 相同。文件权限
    /// 已在分派请求时按打开的文档核对过。
    fn code_read_unsaved(
        &mut self,
        plugin: &str,
        id: Json,
        method: &'static str,
        file: FileRef,
        received: Instant,
        receipt: &workspace::Receipt,
    ) {
        let Some(doc) = self
            .open_text_of(&file)
            .and_then(|id| self.editor.document(id))
        else {
            let read = HostRequest::Read(file, None, None, false);
            return self.code_host(plugin, id, method, read, received, receipt);
        };
        let content = doc.text();
        let result = editor::snapshot_bytes(content, true)
            .and_then(|bytes| Ok((editor::snapshot(content)?, bytes)));
        match result {
            Ok((snapshot, bytes)) => {
                self.code_reply_text(plugin, (id, method), bytes, receipt, move || {
                    Some(editor::full_text(&snapshot))
                })
            }
            Err(error) => self.code_answer(plugin, id, method, Err((error.code(), error.text()))),
        }
    }

    /// 回复缓冲内容或基线前检查写入队列空位，避免背压下触发传输失败。
    pub(super) fn buffer_reply_ready(
        &self,
        plugin: &str,
        id: &Json,
        request: &BufferRequest,
    ) -> bool {
        let Some(process) = self
            .plugins
            .as_ref()
            .and_then(|p| p.code.running.get(plugin))
        else {
            return false;
        };
        let bytes = match request {
            BufferRequest::ReadUnsaved(file) => {
                let Some(doc) = self
                    .open_text_of(file)
                    .and_then(|doc_id| self.editor.document(doc_id))
                else {
                    return true;
                };
                match editor::snapshot_bytes(doc.text(), true) {
                    Ok(bytes) => bytes,
                    Err(_) => return true,
                }
            }
            BufferRequest::Baseline(file) => {
                let Some(key) = self.change_key(file) else {
                    return true;
                };
                let Some(baseline) = self
                    .plugins
                    .as_ref()
                    .and_then(|p| p.code.changes.get(plugin))
                    .and_then(|changes| changes.get(&key))
                else {
                    return true;
                };
                baseline.text.as_deref().map_or(0, String::capacity)
            }
            _ => return true,
        };
        let size = id.as_str().map_or(0, str::len) + 1024 + bytes;
        if size > Peer::<messages::Parsed>::OUTBOX_LIMITS.1 {
            return true;
        }
        process.ready(size)
    }

    /// 队列按快照大小计费，只有写入线程需要独占的字符串。
    fn code_reply_text(
        &mut self,
        plugin: &str,
        (id, method): (Json, &'static str),
        bytes: usize,
        receipt: &workspace::Receipt,
        text: impl FnOnce() -> Option<String> + Send + 'static,
    ) {
        let size = id.as_str().map_or(0, str::len) + 1024 + bytes;
        if size > Peer::<messages::Parsed>::OUTBOX_LIMITS.1 {
            return self.code_answer(
                plugin,
                id,
                method,
                Err((host::TOO_LARGE, editor::Failure::TooLarge.text())),
            );
        }
        self.code_read(plugin, size);
        let receipt = receipt.clone();
        let process = (self.plugins.as_mut()).and_then(|p| p.code.running.get_mut(plugin));
        if let Some(process) = process {
            process.send_with(size, Instant::now(), move || {
                let text = text().map_or(Json::Null, Json::String);
                let body = messages::response(id.clone(), Json::object([("text", text)]));
                host::session_response(&receipt, id, method, body)
            });
        }
    }

    /// `winc/getBaseline`：文件写入前的文字，文件原本不存在时为 `null`。
    fn code_baseline(
        &mut self,
        plugin: &str,
        id: Json,
        method: &'static str,
        file: &FileRef,
        receipt: &workspace::Receipt,
    ) {
        let Some(key) = self.change_key(file) else {
            let path = self.code_reach(file).err().map(|error| error.text());
            let error = (host::UNREACHABLE, path.unwrap_or_default());
            return self.code_answer(plugin, id, method, Err(error));
        };
        let baseline = (self.plugins.as_ref())
            .and_then(|p| p.code.changes.get(plugin))
            .and_then(|changes| changes.get(&key));
        match baseline {
            Some(baseline) => {
                let text = baseline.text.clone();
                let bytes = text.as_deref().map_or(0, String::capacity);
                self.code_reply_text(plugin, (id, method), bytes, receipt, move || {
                    text.map(Arc::unwrap_or_clone)
                });
            }
            None => self.code_answer(plugin, id, method, Err(no_baseline(&key))),
        }
    }

    /// `winc/listChanges`：写入过、尚未保留或撤销的文件。
    fn code_list_changes(&self, plugin: &str) -> Json {
        let changes = (self.plugins.as_ref()).and_then(|p| p.code.changes.get(plugin));
        let items = changes.map_or(&[][..], |changes| changes.all()).iter();
        let items = items.filter_map(|baseline| {
            let (path, _) = file_fields(Some(&baseline.path));
            let created = Json::Bool(baseline.text.is_none());
            (path != Json::Null).then(|| Json::object([("path", path), ("created", created)]))
        });
        Json::object([("changes", Json::Array(items.collect()))])
    }
}
