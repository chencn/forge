//! 代码插件使用 Winc 已为文档运行的语言服务器：`winc/lspServers` 列出文档关联的服务器，
//! `winc/lspRequest` 向其中一个发出任意方法的请求。
//!
//! 请求在服务器应答、出错、超时或服务器退出后才应答插件。文档的修改由 Winc 同步，插件不能经此
//! 发送生命周期和文档同步方法。

use std::collections::BTreeMap;

use winc_editor::DocumentId;
use winc_lsp::{RequestError, Response};

use super::editor::{Failure, text_document};
use super::messages::{self, MAX_INTEGER, Reason, Request, integer};
use super::workspace::Receipt;
use super::*;
use crate::app::lsp::features::{Attached, WORKSPACE_REQUEST_TIMEOUT};

/// 一个插件同时进行的 `winc/lspRequest` 数。
pub(super) const MAX_CALLS: usize = 8;
/// `winc/lspRequest` 的方法名的字节数上限。
pub(super) const MAX_METHOD_BYTES: usize = 128;
/// 服务器返回的结果的字节数上限（4 MiB），超过时不交给插件。
pub(super) const MAX_RESULT: usize = 4 << 20;
/// 客户端的请求时限之外，等待应答到达窗口的宽限。
const GRACE: Duration = Duration::from_secs(5);
/// 请求时限的毫秒数，在 `winc/initialize` 中告知插件。
pub(super) const TIMEOUT_MS: usize = WORKSPACE_REQUEST_TIMEOUT.as_millis() as usize;
/// 请求 `winc/lspRequest` 的方法名。
const REQUEST: &str = "winc/lspRequest";

/// 发给服务器的参数。浮点数不会是 `NaN`，可以按相等比较。
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Params(BTreeMap<String, Json>);

impl Eq for Params {}

/// `winc/lspServers`、`winc/lspRequest` 与 `winc/getSymbols` 的参数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum LanguageRequest {
    /// 列出文档关联的服务器。
    Servers {
        /// 文档在本窗口中的标识。
        document: u64,
    },
    /// 读取文档的符号。
    Symbols {
        /// 文档在本窗口中的标识。
        document: u64,
        /// 插件读取文档时的版本号。
        revision: u64,
    },
    /// 向文档关联的服务器发出请求。
    Forward {
        /// 文档在本窗口中的标识。
        document: u64,
        /// 插件读取文档时的版本号。
        revision: u64,
        /// 协议方法名。
        method: String,
        /// 请求参数。
        params: Params,
        /// 服务器名称，缺省时为主服务器。
        server: Option<String>,
    },
}

impl LanguageRequest {
    /// 请求涉及的文档标识。
    pub(super) fn document(&self) -> u64 {
        match self {
            Self::Servers { document }
            | Self::Symbols { document, .. }
            | Self::Forward { document, .. } => *document,
        }
    }

    /// 请求是否读取全文，读取的频率受 [`READ_RATE`] 限制。
    pub(super) fn reads(&self) -> bool {
        matches!(self, Self::Symbols { .. })
    }
}

/// 允许代码插件经 `winc/lspRequest` 转发的标准 LSP 方法白名单。
fn allowed_lsp_method(method: &str) -> bool {
    matches!(
        method,
        "textDocument/hover"
            | "textDocument/definition"
            | "textDocument/declaration"
            | "textDocument/typeDefinition"
            | "textDocument/implementation"
            | "textDocument/references"
            | "textDocument/documentHighlight"
            | "textDocument/documentSymbol"
            | "textDocument/codeAction"
            | "textDocument/codeLens"
            | "textDocument/documentLink"
            | "textDocument/signatureHelp"
            | "textDocument/completion"
            | "textDocument/inlayHint"
            | "textDocument/semanticTokens/full"
            | "textDocument/semanticTokens/full/delta"
            | "textDocument/semanticTokens/range"
            | "textDocument/foldingRange"
            | "textDocument/selectionRange"
            | "textDocument/prepareCallHierarchy"
            | "textDocument/prepareTypeHierarchy"
            | "textDocument/diagnostic"
            | "textDocument/formatting"
            | "textDocument/rangeFormatting"
            | "textDocument/onTypeFormatting"
            | "textDocument/prepareRename"
            | "textDocument/rename"
            | "callHierarchy/incomingCalls"
            | "callHierarchy/outgoingCalls"
            | "typeHierarchy/supertypes"
            | "typeHierarchy/subtypes"
            | "workspace/symbol"
            | "workspace/diagnostic"
            | "codeAction/resolve"
            | "completionItem/resolve"
            | "inlayHint/resolve"
            | "codeLens/resolve"
            | "documentLink/resolve"
            | "workspace/executeCommand"
    )
}

/// 读取 `winc/lspServers` 的参数。
pub(super) fn servers(params: &Json) -> Result<Request, Reason> {
    let document = integer(params.get("document"), 0.0, MAX_INTEGER).ok_or(Reason::BadParams {
        method: "winc/lspServers",
        field: "document",
    })?;
    Ok(Request::Language(LanguageRequest::Servers { document }))
}

/// 读取 `winc/lspRequest` 的参数。
pub(super) fn forward(params: &Json) -> Result<Request, Reason> {
    let bad = |field| Reason::BadParams {
        method: REQUEST,
        field,
    };
    let document =
        integer(params.get("document"), 0.0, MAX_INTEGER).ok_or_else(|| bad("document"))?;
    let revision =
        integer(params.get("revision"), 0.0, MAX_INTEGER).ok_or_else(|| bad("revision"))?;
    let method = (params.get("method").and_then(Json::as_str))
        .filter(|method| !method.is_empty())
        .ok_or_else(|| bad("method"))?;
    if method.len() > MAX_METHOD_BYTES || !allowed_lsp_method(method) {
        return Err(Reason::LspMethod(messages::clip(method, MAX_METHOD_BYTES)));
    }
    let fields = match params.get("params") {
        None | Some(Json::Null) => BTreeMap::new(),
        Some(Json::Object(fields)) => fields.clone(),
        Some(_) => return Err(bad("params")),
    };
    if fields
        .get("textDocument")
        .is_some_and(|item| !matches!(item, Json::Object(_)))
    {
        return Err(bad("params"));
    }
    let server = match params.get("server") {
        None | Some(Json::Null) => None,
        Some(Json::String(name)) => Some(name.clone()),
        Some(_) => return Err(bad("server")),
    };
    Ok(Request::Language(LanguageRequest::Forward {
        document,
        revision,
        method: method.to_owned(),
        params: Params(fields),
        server,
    }))
}

/// 一个尚未应答的 `winc/lspRequest`。
pub(super) struct Pending {
    /// 请求在进程中的序号。
    token: u64,
    /// 插件的请求标识。
    id: Json,
    /// 接收请求的服务器。
    server: Attached,
    /// 超过这个时刻仍没有应答时放弃等待。
    deadline: Instant,
    /// 发起请求时的工作区与连接。
    receipt: Receipt,
}

/// 进程尚未应答的 `winc/lspRequest`。
#[derive(Default)]
pub(super) struct Calls {
    items: Vec<Pending>,
    /// 已用过的请求序号。
    used: u64,
}

impl Calls {
    pub(super) fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

impl App {
    /// 应答插件 `plugin` 的 `winc/lspServers` 和 `winc/getSymbols`，或把 `winc/lspRequest` 交给
    /// 服务器。服务器的应答稍后经 [`App::code_language_answer`] 交还。
    pub(super) fn code_language(
        &mut self,
        plugin: &str,
        id: &Json,
        method: &'static str,
        request: LanguageRequest,
        (received, receipt): (Instant, &Receipt),
    ) -> Result<(), Failure> {
        let document = DocumentId(request.document());
        let generation = self.language_followed(plugin, document)?;
        let (revision, method_name, params, server) = match request {
            LanguageRequest::Servers { .. } => {
                let list = (self.lsp_attached(document).into_iter())
                    .map(|server| {
                        Json::object([
                            ("name", Json::String(server.name.clone())),
                            ("encoding", Json::String(server.encoding_name().to_owned())),
                        ])
                    })
                    .collect();
                let result = Json::object([("servers", Json::Array(list))]);
                let receipt = Some(receipt.clone());
                self.code_session_answer(plugin, id.clone(), method, Ok(result), receipt);
                return Ok(());
            }
            LanguageRequest::Symbols { revision, .. } => {
                return self.code_symbols(plugin, id, (document, revision), receipt);
            }
            LanguageRequest::Forward {
                revision,
                method,
                params,
                server,
                ..
            } => (revision, method, params, server),
        };
        let current = (self.editor.document(document))
            .is_some_and(|doc| doc.revision == revision && !doc.in_provisional());
        if !current {
            return Err(Failure::Changed);
        }
        let process = (self.plugins.as_ref())
            .and_then(|p| p.code.running.get(plugin))
            .ok_or(Failure::Changed)?;
        if process.lsp.items.len() >= MAX_CALLS {
            return Err(Failure::Busy);
        }
        let granted = process.edit_grant.as_ref().is_some_and(|(at, documents)| {
            *at <= received && at.elapsed() <= EDIT_WINDOW && documents.contains(&document)
        });
        let is_exec = method_name == "workspace/executeCommand";
        if is_exec && !granted {
            return Err(Failure::NoInteraction);
        }
        let servers = self.lsp_attached(document);
        let chosen = match &server {
            Some(name) => servers.iter().find(|attached| attached.name == *name),
            None => servers.first(),
        };
        let server = chosen
            .cloned()
            .ok_or(Failure::Params(Reason::NoLspServer))?;
        let params = with_document_uri(params, &method_name, &server.uri)
            .ok_or(Failure::Params(Reason::BadParams {
                method: REQUEST,
                field: "params",
            }))?
            .compact();
        let Some(process) = (self.plugins.as_mut()).and_then(|p| p.code.running.get_mut(plugin))
        else {
            return Err(Failure::Changed);
        };
        process.lsp.used += 1;
        let token = process.lsp.used;
        process.lsp.items.push(Pending {
            token,
            id: id.clone(),
            server: server.clone(),
            deadline: Instant::now() + WORKSPACE_REQUEST_TIMEOUT + GRACE,
            receipt: receipt.clone(),
        });
        let call = (plugin, generation, token);
        if !self.lsp_plugin_send(document, &server, call, (method_name, params)) {
            if let Some(process) =
                (self.plugins.as_mut()).and_then(|p| p.code.running.get_mut(plugin))
            {
                process.lsp.items.retain(|call| call.token != token);
            }
            let failure = (
                host::FAILED,
                t!("plugin-log-code-lsp-unavailable").to_owned(),
            );
            let receipt = Some(receipt.clone());
            self.code_session_answer(plugin, id.clone(), method, Err(failure), receipt);
        } else if is_exec
            && let Some(process) =
                (self.plugins.as_mut()).and_then(|p| p.code.running.get_mut(plugin))
        {
            process.edit_grant = None;
        }
        Ok(())
    }

    /// 插件 `plugin` 跟踪着文档 `document` 时返回插件进程的启动序号，否则按文档已变化处理。
    fn language_followed(&self, plugin: &str, document: DocumentId) -> Result<u64, Failure> {
        let process = (self.plugins.as_ref())
            .and_then(|p| p.code.running.get(plugin))
            .filter(|process| process.followed.contains_key(&document))
            .ok_or(Failure::Changed)?;
        (self.editor.document(document))
            .filter(|doc| text_document(doc) && doc.plugin_attached(process.generation))
            .ok_or(Failure::Changed)?;
        Ok(process.generation)
    }

    /// 服务器对插件 `plugin` 的请求 `call`（进程的启动序号与请求序号）给出了 `result`：应答
    /// 插件。进程已停止或重新启动、请求已取消的，结果被丢弃。
    pub(in crate::app) fn code_language_answer(
        &mut self,
        plugin: &str,
        call: (u64, u64),
        result: Result<Response, RequestError>,
    ) {
        let Some(process) = (self.plugins.as_mut())
            .and_then(|p| p.code.running.get_mut(plugin))
            .filter(|process| process.generation == call.0 && process.running())
        else {
            return;
        };
        let Some(at) = process
            .lsp
            .items
            .iter()
            .position(|item| item.token == call.1)
        else {
            return;
        };
        let pending = process.lsp.items.swap_remove(at);
        self.language_finish(plugin, pending, result);
    }

    /// 以 `result` 应答已从进程的记录中取出的请求 `pending`。
    fn language_finish(
        &mut self,
        plugin: &str,
        pending: Pending,
        result: Result<Response, RequestError>,
    ) {
        let failure = match result {
            Ok(Response::Raw(raw)) if raw.len() <= MAX_RESULT => {
                return self.language_reply(plugin, pending, raw);
            }
            Ok(Response::Raw(_)) => (
                host::TOO_LARGE,
                t!("plugin-log-code-lsp-too-large").to_owned(),
            ),
            Err(RequestError::Server(error)) => (error.code, error.message),
            Err(RequestError::Timeout) => {
                (host::FAILED, t!("plugin-log-code-lsp-timeout").to_owned())
            }
            Ok(_) | Err(_) => (
                host::FAILED,
                t!("plugin-log-code-lsp-unavailable").to_owned(),
            ),
        };
        let receipt = Some(pending.receipt);
        self.code_session_answer(plugin, pending.id, REQUEST, Err(failure), receipt);
    }

    /// 把服务器的结果原文 `raw` 连同服务器名称和位置编码交给插件，原文不经解析。
    fn language_reply(&mut self, plugin: &str, pending: Pending, raw: Box<str>) {
        let Some(process) = (self.plugins.as_mut()).and_then(|p| p.code.running.get_mut(plugin))
        else {
            return;
        };
        let Pending {
            id,
            server,
            receipt,
            ..
        } = pending;
        let bytes = raw.len() + server.name.len() + id.as_str().map_or(0, str::len) + 1024;
        if !process.can_defer(bytes) {
            let failure = (host::BUSY, t!("plugin-log-code-reply-full").to_owned());
            let receipt = Some(receipt);
            return self.code_session_answer(plugin, id, REQUEST, Err(failure), receipt);
        }
        process.send_with(bytes, Instant::now(), move || {
            let mut body = String::with_capacity(raw.len() + 256);
            body.push_str(r#"{"jsonrpc":"2.0","id":"#);
            body.push_str(&id.compact());
            body.push_str(r#","result":{"result":"#);
            body.push_str(&raw);
            body.push_str(r#","server":"#);
            body.push_str(&Json::String(server.name.clone()).compact());
            body.push_str(r#","encoding":""#);
            body.push_str(server.encoding_name());
            body.push_str(r#""}}"#);
            host::session_response(&receipt, id, REQUEST, body)
        });
    }

    /// 插件 `plugin` 取消了请求 `id`：它是未应答的 `winc/lspRequest` 时取消服务器的请求并以已取消
    /// 应答。
    pub(super) fn code_language_cancel(&mut self, plugin: &str, id: &Json) {
        let Some(process) = (self.plugins.as_mut()).and_then(|p| p.code.running.get_mut(plugin))
        else {
            return;
        };
        let Some(at) = process.lsp.items.iter().position(|item| item.id == *id) else {
            return;
        };
        let pending = process.lsp.items.swap_remove(at);
        let call = (process.generation, pending.token);
        self.lsp_plugin_cancel(&pending.server.key, call);
        let (code, message) = host::cancelled();
        let Pending { id, receipt, .. } = pending;
        let body = messages::error_response(id.clone(), code, &message);
        let body = host::session_response(&receipt, id, REQUEST, body);
        let process = (self.plugins.as_mut()).and_then(|p| p.code.running.get_mut(plugin));
        if let Some(process) = process {
            process.send(body, Instant::now());
        }
    }

    /// 取消插件 `plugin`（为空时是全部插件）尚未应答的 `winc/lspRequest`，不再应答。
    pub(super) fn code_language_stop(&mut self, plugin: Option<&str>) {
        let Some(plugins) = self.plugins.as_mut() else {
            return;
        };
        let mut stopped = Vec::new();
        for (name, process) in &mut plugins.code.running {
            if plugin.is_none_or(|plugin| plugin == name) {
                let generation = process.generation;
                let items = std::mem::take(&mut process.lsp.items);
                stopped.extend(items.into_iter().map(|item| (generation, item)));
            }
        }
        for (generation, item) in stopped {
            self.lsp_plugin_cancel(&item.server.key, (generation, item.token));
        }
    }

    /// 放弃服务器已经不会应答的请求：进程已退出，请求超过时限，或服务器已不再等待它。返回下一个
    /// 请求的截止时刻。
    pub(in crate::app) fn code_language_tick(&mut self, now: Instant) -> Option<Instant> {
        let plugins = self.plugins.as_ref()?;
        let mut next: Option<Instant> = None;
        let mut lost = Vec::new();
        for (name, process) in &plugins.code.running {
            if process.lsp.is_empty() {
                continue;
            }
            let alive = process.running();
            for item in &process.lsp.items {
                let late = now >= item.deadline;
                if alive
                    && !late
                    && self.lsp_plugin_waiting(&item.server.key, (process.generation, item.token))
                {
                    next = Some(next.map_or(item.deadline, |at| at.min(item.deadline)));
                } else {
                    lost.push((name.clone(), process.generation, item.token, late));
                }
            }
        }
        for (name, generation, token, late) in lost {
            let Some(process) = self
                .plugins
                .as_mut()
                .and_then(|p| p.code.running.get_mut(&name))
                .filter(|p| p.generation == generation)
            else {
                continue;
            };
            let Some(at) = process
                .lsp
                .items
                .iter()
                .position(|item| item.token == token)
            else {
                continue;
            };
            let pending = process.lsp.items.swap_remove(at);
            let alive = process.running();
            self.lsp_plugin_cancel(&pending.server.key, (generation, token));
            if alive {
                let error = if late {
                    RequestError::Timeout
                } else {
                    RequestError::Closed
                };
                self.language_finish(&name, pending, Err(error));
            }
        }
        next
    }
}

/// 在参数 `params` 的 `textDocument` 中写入服务器识别文档所用的 `uri`，并拒绝参数其余字段
/// 中夹带的其他 `file:` URI（防止借 `winc/lspRequest` 探测或读取工作区外文件）。
fn with_document_uri(Params(mut fields): Params, method: &str, uri: &str) -> Option<Json> {
    if method.starts_with("textDocument/") || fields.contains_key("textDocument") {
        let item = fields
            .entry("textDocument".to_owned())
            .or_insert_with(|| Json::Object(BTreeMap::new()));
        if let Json::Object(item) = item {
            item.insert("uri".to_owned(), Json::String(uri.to_owned()));
        }
    }
    let value = Json::Object(fields);
    if has_foreign_file_uri(&value, uri) {
        return None;
    }
    Some(value)
}

fn is_foreign_file_uri(s: &str, allowed_uri: &str) -> bool {
    s.as_bytes()
        .get(..5)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"file:"))
        && s != allowed_uri
}

pub(super) fn has_foreign_file_uri(value: &Json, allowed_uri: &str) -> bool {
    match value {
        Json::String(s) => is_foreign_file_uri(s, allowed_uri),
        Json::Array(items) => items
            .iter()
            .any(|item| has_foreign_file_uri(item, allowed_uri)),
        Json::Object(map) => map.iter().any(|(k, v)| {
            is_foreign_file_uri(k, allowed_uri) || has_foreign_file_uri(v, allowed_uri)
        }),
        _ => false,
    }
}
