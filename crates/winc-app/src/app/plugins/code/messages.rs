//! 代码插件消息的编码与解码：校验插件发来的内容并按上限截取。

mod overflow;

use std::sync::Arc;

use winc_config::Json;
use winc_editor::shell::PLUGIN_TEXT_LIMIT;

use super::annotations::{self, NotesUpdate};
use super::asks::{self, Ask};
use super::assets::{self, MAX_ASSETS};
use super::badges::{self, BadgeUpdate};
use super::commands;
use super::diagnostics::{self, DiagnosticsUpdate};
use super::diffs;
use super::files;
use super::folders;
use super::host::{self, HostRequest};
use super::language::{self, LanguageRequest};
use super::mailbox;
use super::marks;
use super::nodes::{MAX_ID, PageIcons, Reader};
use super::place::{FileRef, read_file_ref};
use super::projects;
use super::secrets;
use super::selection;
use super::status::{self, StatusUpdate};
use super::symbols;
use super::terminals;
use crate::app::lsp::{LineToken, token_kind};
use crate::app::plugins::pages::{
    Blob, MAX_BOX, MAX_CELL_TEXT, MAX_DEPTH, MAX_FIELD_TEXT, MAX_FRAMES, MAX_HOTSPOTS, MAX_IMAGE,
    MAX_MARKDOWN, MAX_NODES, MAX_PAGE_CELLS, MAX_PIXELS, MAX_SVG, MAX_TABLE_CELLS,
    MAX_TABLE_COLUMNS, MIN_FRAME_MS, PageNode, PageTree, URL_KEY,
};
use winc_i18n::t;
use winc_syntax::Token;

/// [`LARGE_METHODS`] 的消息正文的字节数上限（4 MiB），告知插件的数值。
const MAX_BODY: usize = 4 << 20;
/// 读取线程接受的单条消息正文的字节数上限。
pub(super) const MAX_MESSAGE: u64 = MAX_BODY as u64;
/// [`LARGE_METHODS`] 以外的消息正文的字节数上限（1 MiB）。
const MAX_OTHER: usize = 1 << 20;
/// 请求字符串标识的字节上限。
const MAX_REQUEST_ID: usize = 1024;
/// 正文可以超过 [`MAX_OTHER`] 的方法。
const LARGE_METHODS: &[&str] = &["winc/render", "winc/update", "winc/putImage"];
/// 标题、按钮文字和列表项最多保留的字符数。
pub(super) const MAX_TEXT: usize = 2000;
/// 通知文字最多保留的字符数。
pub(super) const MAX_NOTICE: usize = 500;
/// 网页和邮件地址最多的字符数，更长的地址不被接受。
const MAX_URL: usize = 2048;
/// 记入输出记录的方法名最多保留的字符数。
const MAX_METHOD: usize = 100;
/// 请求的方法不存在时返回的错误码。
const METHOD_NOT_FOUND: i32 = -32601;
/// 请求的参数有误时返回的错误码。
pub(super) const INVALID_PARAMS: i32 = -32602;
/// 一条 `winc/applyEdit` 或 `winc/format` 应答中最多的修改数。
pub(super) const MAX_EDITS: usize = 1000;
/// 文档标识和版本号的上限，即 `f64` 能精确表示的最大整数。
pub(super) const MAX_INTEGER: f64 = 9_007_199_254_740_991.0;
/// 页面标签标题最多保留的字符数。
pub(super) const MAX_TITLE: usize = 80;
/// `winc/setColors` 中最多的颜色段数。
const MAX_COLORS: usize = 100_000;
/// `winc/setColors` 中最多的种类数。
const MAX_COLOR_KINDS: usize = 64;

/// 页面节点的类型，与 [`Reader`] 接受的类型一致，在 `winc/initialize` 中告知插件。
pub(super) const NODE_TYPES: &[&str] = &[
    "documentView",
    "canvas",
    "heading",
    "text",
    "separator",
    "button",
    "code",
    "link",
    "list",
    "progress",
    "input",
    "checkbox",
    "select",
    "slider",
    "play",
    "markdown",
    "math",
    "table",
    "image",
    "svg",
    "animation",
    "box",
    "tabs",
    "tree",
];

/// 处理一条插件发来的通知的函数。
type Handler = fn(&Json) -> Result<Inbound, Reason>;

/// 插件发给 Winc 的通知：方法名与解析函数，在 `winc/initialize` 中告知插件。
type PageHandler = fn(&Json, &PageIcons) -> Result<Inbound, Reason>;
const PAGE_NOTIFICATIONS: &[(&str, PageHandler)] =
    &[("winc/render", render), ("winc/update", update)];
const NOTIFICATIONS: &[(&str, Handler)] = &[
    ("$/cancelRequest", |params| {
        params
            .get("id")
            .filter(|id| valid_request_id(id))
            .cloned()
            .map(Inbound::Cancel)
            .ok_or(Reason::BadId)
    }),
    ("winc/putImage", assets::put_image),
    ("winc/notify", notify),
    ("winc/setTitle", set_title),
    ("winc/setDirty", super::saving::set_dirty),
    ("winc/openUrl", open_url),
    ("winc/openFile", open_file),
    ("winc/setInput", set_input),
    ("winc/setColors", set_colors),
    ("winc/setStatus", status::set_status),
    ("winc/setBadge", badges::set_badge),
    ("winc/redrawCanvas", super::views::canvas_redraw),
    ("winc/watchSelection", selection::watch_selection),
    ("winc/postMessage", mailbox::post_message),
    ("winc/setFileMarks", marks::set_file_marks),
    ("winc/setLineMarks", marks::set_line_marks),
    ("winc/setDecorations", annotations::set_decorations),
    ("winc/setDiagnostics", diagnostics::set_diagnostics),
    ("winc/setGhostText", super::ghost::set_ghost_text),
];

/// 读取一条插件发来的请求的参数的函数。
type RequestHandler = fn(&Json) -> Result<Request, Reason>;

/// Winc 应答的请求：方法名与解析函数，在 `winc/initialize` 中告知插件。
const REQUESTS: &[(&str, RequestHandler)] = &[
    ("winc/focus", |params| navigate(params, true)),
    ("winc/reveal", |params| navigate(params, false)),
    ("winc/getEditor", get_editor),
    ("winc/applyEdit", apply_edit),
    ("winc/setSelection", selection::set_selection),
    ("winc/run", host::run),
    ("winc/openTerminal", terminals::open),
    ("winc/terminalOutput", terminals::output),
    ("winc/waitTerminal", terminals::wait),
    ("winc/killTerminal", terminals::kill),
    ("winc/releaseTerminal", terminals::release),
    ("winc/showTerminal", terminals::show),
    ("winc/closeTerminal", terminals::close),
    ("winc/listTerminals", |_| Ok(terminals::list())),
    ("winc/pasteTerminalText", terminals::paste),
    ("winc/readFile", host::read_file),
    ("winc/writeFile", host::write_file),
    ("winc/getBaseline", super::buffers::get_baseline),
    ("winc/listChanges", super::buffers::list_changes),
    ("winc/keepChanges", super::buffers::keep_changes),
    ("winc/rejectChanges", super::buffers::reject_changes),
    ("winc/showPick", asks::show_pick),
    ("winc/showInput", asks::show_input),
    ("winc/chooseFile", asks::choose_file),
    ("winc/showDiff", diffs::show_diff),
    ("winc/openFolder", folders::open_folder),
    ("winc/getSymbols", symbols::get_symbols),
    ("winc/getSecret", secrets::get_secret),
    ("winc/getProjects", projects::get_projects),
    ("winc/watchFiles", files::watch_files),
    ("winc/lspServers", language::servers),
    ("winc/lspRequest", language::forward),
    ("winc/runCommand", commands::run_command),
    ("winc/sendKeys", commands::send_keys),
    ("winc/getKeymap", commands::get_keymap),
];

mod capabilities;
pub(super) use capabilities::capabilities;

/// 消息被忽略的原因。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Reason {
    /// 正文不是 JSON。
    NotJson,
    /// 没有字符串类型的 `method`。
    NoMethod,
    /// 请求标识的类型、数值范围或字符串长度无效。
    BadId,
    /// 没有 `params`。
    NoParams,
    /// 方法不属于协议，值为方法名。
    UnknownMethod(String),
    /// 方法 `method` 的参数中 `field` 缺失或类型不对。
    BadParams {
        method: &'static str,
        field: &'static str,
    },
    /// 帧被跳过，值为声明的正文字节数。
    Skipped(u64),
    /// 方法 `method` 的正文超过 [`MAX_OTHER`]，值为正文字节数。
    TooLarge { method: String, length: usize },
    /// `winc/openUrl` 的地址协议不是 `http`、`https` 或 `mailto`。
    UrlScheme,
    /// 方法 `method` 只在用户操作插件之后的短时间内有效，而此时没有这样的操作。
    NoInteraction(&'static str),
    /// `winc/lspRequest` 的方法由 Winc 负责或超过字节数上限，值为方法名。
    LspMethod(String),
    /// 文档没有叫这个名字的已关联语言服务器，没有指定名称时是没有任何服务器。
    NoLspServer,
    /// `winc/applyEdit` 的修改超过 [`MAX_EDITS`] 处。
    TooManyEdits,
    /// `winc/applyEdit` 插入的文字合计超过 [`PLUGIN_TEXT_LIMIT`] 字节。
    EditsTooLong,
    /// `winc/applyEdit` 的修改中 `field` 所指的位置在文本之外。
    EditOutside(&'static str),
    /// `winc/applyEdit` 的修改相互重叠。
    EditsOverlap,
    /// `winc/applyEdit` 有多处修改设置了 `snippet`。
    ManySnippets,
    /// `winc/applyEdit` 中设置了 `snippet` 的修改，其 `text` 不是有效的代码片段语法。
    BadSnippet,
    /// `winc/setSelection` 的选区中 `field` 所指的位置在文本之外。
    SelectionOutside(&'static str),
    /// `winc/putImage` 的图片超过上限，值为图片的字节数和上限。
    ImageTooLarge { length: usize, limit: usize },
    /// `winc/setGhostText` 的建议文字超过上限，值为字节数和上限。
    GhostTooLarge { length: usize, limit: usize },
    /// `winc/setGhostText` 的建议行数超过上限，值为行数和上限。
    GhostTooManyLines { lines: usize, limit: usize },
}

impl Reason {
    /// 返回写入输出记录的说明。
    pub(super) fn text(&self) -> String {
        match self {
            Self::NotJson => t!("plugin-log-code-not-json").to_owned(),
            Self::NoMethod => t!("plugin-log-code-no-method").to_owned(),
            Self::BadId => t!("plugin-log-code-bad-id").to_owned(),
            Self::NoParams => t!("plugin-log-code-no-params").to_owned(),
            Self::UnknownMethod(method) => {
                t!("plugin-log-code-unknown-method", method = method.as_str())
            }
            Self::BadParams { method, field } => {
                t!(
                    "plugin-log-code-bad-params",
                    method = *method,
                    field = *field
                )
            }
            Self::Skipped(length) => t!("plugin-log-code-skipped", length = *length),
            Self::TooLarge { method, length } => {
                t!(
                    "plugin-log-code-too-large",
                    method = method.as_str(),
                    length = *length
                )
            }
            Self::UrlScheme => t!("plugin-log-code-url-scheme").to_owned(),
            Self::NoInteraction(method) => {
                t!("plugin-log-code-no-interaction", method = *method)
            }
            Self::LspMethod(method) => t!("plugin-log-code-lsp-method", method = method.as_str()),
            Self::NoLspServer => t!("plugin-log-code-lsp-no-server").to_owned(),
            Self::TooManyEdits => t!("plugin-log-code-too-many-edits", count = MAX_EDITS),
            Self::EditsTooLong => t!("plugin-log-code-edits-too-long").to_owned(),
            Self::EditOutside(field) => t!("plugin-log-code-edit-outside", field = *field),
            Self::EditsOverlap => t!("plugin-log-code-edits-overlap").to_owned(),
            Self::ManySnippets => t!("plugin-log-code-edits-many-snippets").to_owned(),
            Self::BadSnippet => t!("plugin-log-code-edit-bad-snippet").to_owned(),
            Self::SelectionOutside(field) => {
                t!("plugin-log-code-selection-outside", field = *field)
            }
            Self::ImageTooLarge { length, limit } => {
                t!(
                    "plugin-log-code-image-too-large",
                    length = *length,
                    limit = *limit
                )
            }
            Self::GhostTooLarge { length, limit } => {
                t!(
                    "plugin-log-code-ghost-too-large",
                    length = *length,
                    limit = *limit
                )
            }
            Self::GhostTooManyLines { lines, limit } => {
                t!(
                    "plugin-log-code-ghost-too-many-lines",
                    lines = *lines,
                    limit = *limit
                )
            }
        }
    }
}

/// 插件发来的一条消息。
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Inbound {
    /// 取消本进程发起的异步请求。
    Cancel(Json),
    /// 页面 `page` 的新内容。
    Render {
        /// 插件内的页面标识。
        page: String,
        /// 只设置这个编号的标签，`None` 时设置页面的每个标签。
        tab: Option<u64>,
        /// 通过校验并按上限截取的内容。
        tree: Arc<PageTree>,
        /// 因无效或超出上限而没有保留的节点数，嵌套的节点也计入。
        dropped: usize,
    },
    /// 把页面 `page` 上标识为 `id` 的节点换成 `node`，`node` 为 `None` 时去掉它。
    Update {
        /// 插件内的页面标识。
        page: String,
        /// 只改这个编号的标签，`None` 时改页面的每个标签。
        tab: Option<u64>,
        /// 要替换的节点的标识。
        id: String,
        /// 通过完整校验的新节点。
        node: Option<Box<PageNode>>,
        /// 是否将正文列改为宽列。
        wide: bool,
    },
    /// 放入键为 `key` 的图片，`blob` 为 `None` 时删除这个键的图片。
    PutImage {
        /// 图片的键。
        key: String,
        /// 解码、算好散列的图片。
        blob: Option<Blob>,
    },
    /// 要显示的通知。
    Notify {
        /// 截取后的通知文字。
        message: String,
        /// 是否为错误。
        error: bool,
    },
    /// 页面 `page` 的标签标题，空串表示恢复清单中的标题。
    SetTitle {
        /// 插件内的页面标识。
        page: String,
        /// 只改这个编号的标签，`None` 时改页面的每个标签。
        tab: Option<u64>,
        /// 去掉首尾空白并截取后的标题。
        title: String,
    },
    /// 用系统默认应用打开的地址，协议已检查。
    OpenUrl {
        /// 地址。
        url: String,
    },
    /// 在编辑器中打开的文件。
    OpenFile {
        /// 插件给出的位置，本机的相对路径尚未解析。
        file: FileRef,
        /// 从 1 起的行号。
        line: Option<usize>,
        /// 从 1 起的列号。
        column: Option<usize>,
        /// 是否总在文本编辑器中打开（`view` 为 `"text"`），否则按文件树中打开的方式打开。
        text: bool,
    },
    /// 把页面 `page` 上输入框 `id` 的文字换成 `value`。
    SetInput {
        /// 插件内的页面标识。
        page: String,
        /// 只改这个编号的标签，`None` 时改页面的每个标签。
        tab: Option<u64>,
        /// 输入框标识。
        id: String,
        /// 新的文字。
        value: String,
    },
    /// 插件为文档 `document` 的版本 `revision` 给出的颜色，替换它此前给出的颜色。
    SetColors {
        /// 文档标识。
        document: u64,
        /// 颜色对应的文档版本。
        revision: u64,
        /// 只替换这些行（从 0 起）的颜色，`None` 时替换全部。
        lines: Option<std::ops::Range<usize>>,
        /// 各段颜色：行号与列号从 0 起，列按字符计。
        tokens: super::colors::Chunks,
        /// 种类无法识别而被略去的段数。
        dropped: usize,
    },
    /// 设置或移去状态栏上的一个文字项。
    SetStatus(StatusUpdate),
    /// 设置或去掉侧栏页面图标上的提示点。
    SetBadge(BadgeUpdate),
    /// 要求重新绘制页面 `page` 上的画布 `id`。
    RedrawCanvas {
        /// 插件内的页面标识。
        page: String,
        /// 只针对这个编号的标签，`None` 时为页面的每个标签。
        tab: Option<u64>,
        /// 画布标识。
        id: String,
    },
    /// 发给其他窗口中同一插件的进程的消息。
    PostMessage(super::mailbox::Post),
    /// 开启或关闭 `winc/selectionChanged`。
    WatchSelection(bool),
    /// 文件页面的修改状态。
    Dirty {
        page: String,
        tab: u64,
        dirty: bool,
        checkpoint: Option<Arc<str>>,
        version: Option<u64>,
        edits: Option<Arc<std::collections::HashSet<String>>>,
    },
    /// 页面保存或放弃修改的应答。
    PageReply {
        id: u64,
        success: bool,
        body: Arc<str>,
    },
    /// 文件的改动标记。
    SetFileMarks(marks::FileMarksUpdate),
    /// 文档中各行的改动标记。
    SetLineMarks(marks::LineMarksUpdate),
    /// 文档中各行的标注。
    SetDecorations(NotesUpdate),
    /// 文档的幽灵文本建议。
    SetGhostText(super::ghost::GhostUpdate),
    /// 各文件的问题。
    SetDiagnostics(DiagnosticsUpdate),
    /// 方法不在 [`REQUESTS`] 中的请求。
    Request {
        /// 请求的标识。
        id: Json,
        /// 截取后的方法名。
        method: String,
    },
    /// Winc 应答的请求。
    Call {
        /// 请求的标识，原样写回应答。
        id: Json,
        /// 方法名。
        method: &'static str,
        /// 读取的参数，有误时为原因。
        request: Result<Request, Reason>,
    },
    /// 超出正文上限的请求，只保留标识和原因。
    Oversized(Json, Reason),
    OversizedReply(u64, Reason),
    /// 无法解析或不属于协议的消息。
    Invalid(Reason),
}

/// 在读取线程中解析好的一条消息。
#[derive(Debug)]
pub(super) struct Parsed {
    pub(super) receipt: super::workspace::Receipt,
    /// 读取线程收到正文的时刻，排队和解析不改变授权顺序。
    pub(super) received: std::time::Instant,
    /// 等待此消息所指文档的范围核对结果。
    pub(super) check: Option<Box<super::scope::Check>>,
    /// 解析结果。
    pub(super) inbound: Inbound,
    /// 正文和解析后元数据的字节数，计入收件箱的总量上限。
    bytes: usize,
}

impl winc_lsp::Body for Parsed {
    fn bytes(&self) -> usize {
        self.bytes
    }

    fn oversized(reader: &mut dyn std::io::Read, length: u64) -> std::io::Result<Option<Self>> {
        Ok(overflow::request_id(reader)?.map(|(id, response)| Self {
            check: None,
            receipt: Default::default(),
            received: std::time::Instant::now(),
            bytes: id.as_str().map_or(0, str::len) + 128,
            inbound: oversized(id, response, Reason::Skipped(length)),
        }))
    }
}

fn oversized(id: Json, response: bool, reason: Reason) -> Inbound {
    if response && let Some(n) = integer(Some(&id), 1., MAX_INTEGER) {
        return Inbound::OversizedReply(n, reason);
    }
    Inbound::Oversized(id, reason)
}
fn valid_request_id(id: &Json) -> bool {
    match id {
        Json::String(s) => s.len() <= MAX_REQUEST_ID,
        Json::Number(n) => n.fract() == 0. && n.abs() <= MAX_INTEGER,
        _ => false,
    }
}

/// 解析消息正文 `body`，在读取线程中调用，界面线程只处理解析结果。
#[cfg(test)]
pub(super) fn decode(body: String, source: &super::workspace::Workspace) -> Parsed {
    decode_with_icons(body, source, &PageIcons::default())
}

/// 使用进程的图标缓存解析一条消息。
pub(super) fn decode_with_icons(
    body: String,
    source: &super::workspace::Workspace,
    icons: &PageIcons,
) -> Parsed {
    let received = std::time::Instant::now();
    let receipt = source.capture();
    let inbound = parse_message(&body, icons).unwrap_or_else(Inbound::Invalid);
    let extra = match &inbound {
        Inbound::Render { tree, .. } => tree.metadata_bytes(),
        Inbound::Update {
            node: Some(node), ..
        } => node.metadata_bytes(),
        _ => 0,
    };
    Parsed {
        check: None,
        received,
        receipt,
        bytes: size_of::<Parsed>() + body.len() + extra,
        inbound,
    }
}

/// 解析消息正文 `body`，无效时返回原因。[`LARGE_METHODS`] 以外的方法正文超过 [`MAX_OTHER`]
/// 时无效。
fn parse_message(body: &str, icons: &PageIcons) -> Result<Inbound, Reason> {
    if body.len() > MAX_BODY {
        let reason = Reason::Skipped(body.len() as u64);
        return overflow::request_id(&mut body.as_bytes())
            .ok()
            .flatten()
            .map(|(id, response)| oversized(id, response, reason.clone()))
            .ok_or(reason);
    }
    let message = Json::parse(body).ok_or(Reason::NotJson)?;
    if message
        .get("id")
        .is_some_and(|id| *id != Json::Null && !valid_request_id(id))
    {
        return Err(Reason::BadId);
    }
    if message.get("method").is_none()
        && let Some(id) = integer(message.get("id"), 1.0, MAX_INTEGER)
        && (message.get("result").is_some() || message.get("error").is_some())
    {
        if body.len() > MAX_OTHER {
            return Ok(Inbound::OversizedReply(
                id,
                Reason::Skipped(body.len() as u64),
            ));
        }
        let success =
            message.get("error").is_none() && message.get("result") == Some(&Json::Bool(true));
        return Ok(Inbound::PageReply {
            id,
            success,
            body: Arc::from(body),
        });
    }
    let method = (message.get("method").and_then(Json::as_str)).ok_or(Reason::NoMethod)?;
    if body.len() > MAX_OTHER && !LARGE_METHODS.contains(&method) {
        let reason = Reason::TooLarge {
            method: clip(method, MAX_METHOD),
            length: body.len(),
        };
        if let Some(id @ (Json::Number(_) | Json::String(_))) = message.get("id") {
            return Ok(Inbound::Oversized(id.clone(), reason));
        }
        return Err(reason);
    }
    match message.get("id") {
        None | Some(Json::Null) => {}
        Some(id @ (Json::Number(_) | Json::String(_))) => {
            let id = id.clone();
            let Some(&(name, handler)) = REQUESTS.iter().find(|(name, _)| *name == method) else {
                return Ok(Inbound::Request {
                    id,
                    method: clip(method, MAX_METHOD),
                });
            };
            let params = message.get("params").unwrap_or(&Json::Null);
            return Ok(Inbound::Call {
                id,
                method: name,
                request: handler(params),
            });
        }
        Some(_) => return Err(Reason::BadId),
    }
    let params = message.get("params").ok_or(Reason::NoParams)?;
    if let Some((_, handler)) = PAGE_NOTIFICATIONS.iter().find(|(name, _)| *name == method) {
        return handler(params, icons);
    }
    match NOTIFICATIONS.iter().find(|(name, _)| *name == method) {
        Some((_, handler)) => handler(params),
        None => Err(Reason::UnknownMethod(clip(method, MAX_METHOD))),
    }
}

/// 返回 `text` 的前 `max` 个字符。
pub(super) fn clip(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((end, _)) => text[..end].to_owned(),
        None => text.to_owned(),
    }
}

/// 读取 `winc/render` 的参数。
fn render(params: &Json, icons: &PageIcons) -> Result<Inbound, Reason> {
    let bad = |field| Reason::BadParams {
        method: "winc/render",
        field,
    };
    let page = (params.get("page").and_then(Json::as_str)).ok_or_else(|| bad("page"))?;
    let tab = read_tab(params).ok_or_else(|| bad("tab"))?;
    let items = (params.get("nodes").and_then(Json::as_array)).ok_or_else(|| bad("nodes"))?;
    let mut reader = Reader::new(icons);
    let mut tree = PageTree::new(reader.list(items, 0));
    if !tree.valid_views() {
        return Err(bad("nodes"));
    }
    tree.wide = params.get("width").and_then(Json::as_str) == Some("wide");
    Ok(Inbound::Render {
        page: page.to_owned(),
        tab,
        tree: Arc::new(tree),
        dropped: reader.dropped,
    })
}

/// 读取 `winc/update` 的参数。`node` 为 `null` 时去掉节点，节点本身无效时参数有误。
fn update(params: &Json, icons: &PageIcons) -> Result<Inbound, Reason> {
    let bad = |field| Reason::BadParams {
        method: "winc/update",
        field,
    };
    let page = (params.get("page").and_then(Json::as_str)).ok_or_else(|| bad("page"))?;
    let tab = read_tab(params).ok_or_else(|| bad("tab"))?;
    let id = (params.get("id").and_then(Json::as_str))
        .filter(|id| valid_id(id))
        .ok_or_else(|| bad("id"))?;
    let mut reader = Reader::replacement(icons);
    let node = match params.get("node").ok_or_else(|| bad("node"))? {
        Json::Null => None,
        item => Some(Box::new(
            reader
                .node(item, 0, Some(id))
                .filter(|_| reader.dropped == 0)
                .ok_or_else(|| bad("node"))?,
        )),
    };
    Ok(Inbound::Update {
        wide: params.get("width").and_then(Json::as_str) == Some("wide"),
        page: page.to_owned(),
        tab,
        id: id.to_owned(),
        node,
    })
}

/// 读取可选的标签编号 `tab`：没有或为 `null` 时为 `Some(None)`，不是非负整数时为 `None`。
pub(super) fn read_tab(params: &Json) -> Option<Option<u64>> {
    match params.get("tab") {
        None | Some(Json::Null) => Some(None),
        value => integer(value, 0.0, MAX_INTEGER).map(Some),
    }
}

/// 把 `text` 中的控制字符换成空格，截取前 `max` 个字符。`multiline` 为真时保留换行，`\r\n`
/// 和单独的 `\r` 都换成 `\n`。
pub(in crate::app::plugins) fn plain(text: &str, max: usize, multiline: bool) -> String {
    clean_text(text, max, multiline, false, true)
}

/// 输入框保留制表符和方向控制字符，避免悄悄修改用户或文件文本。
pub(super) fn input_text(text: &str, multiline: bool) -> String {
    clean_text(text, MAX_FIELD_TEXT, multiline, true, false)
}

/// 单行对话框输入初值保留方向控制字符。
pub(super) fn editable_line(text: &str, max: usize) -> String {
    clean_text(text, max, false, false, false)
}

fn clean_text(text: &str, max: usize, multiline: bool, tabs: bool, strip_bidi: bool) -> String {
    let mut chars = text.chars().peekable();
    let mut kept = String::new();
    for _ in 0..max {
        let Some(c) = chars.next() else {
            break;
        };
        match c {
            '\r' if multiline => {
                chars.next_if_eq(&'\n');
                kept.push('\n');
            }
            '\n' if multiline => kept.push('\n'),
            '\t' if tabs => kept.push('\t'),
            c if strip_bidi && is_bidi_control(c) => {}
            c if c.is_control() => kept.push(' '),
            c => kept.push(c),
        }
    }
    kept
}

pub(in crate::app::plugins) fn is_bidi_control(c: char) -> bool {
    matches!(
        c,
        '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
    )
}

/// 按钮和链接的标识是否有效：非空，不超过 [`MAX_ID`] 个字符，且不以网址链接的焦点键
/// 前缀开头。
pub(super) fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.chars().nth(MAX_ID).is_none() && !id.starts_with(URL_KEY)
}

/// `url` 是否为可以打开的网页或邮件地址：`http`、`https` 或 `mailto`，不超过 [`MAX_URL`]
/// 个字符，不含控制字符。
pub(super) fn openable(url: &str) -> bool {
    crate::system::openable_url(url)
        && url.chars().nth(MAX_URL).is_none()
        && !url.chars().any(char::is_control)
}

/// 读取 `winc/notify` 的参数。
fn notify(params: &Json) -> Result<Inbound, Reason> {
    let message = params
        .get("message")
        .and_then(Json::as_str)
        .map(|raw| plain(raw, MAX_NOTICE, false))
        .map(|cleaned| cleaned.trim().to_owned())
        .filter(|message| !message.is_empty())
        .ok_or(Reason::BadParams {
            method: "winc/notify",
            field: "message",
        })?;
    let error = params.get("level").and_then(Json::as_str) == Some("error");
    Ok(Inbound::Notify { message, error })
}

/// 读取 `winc/setTitle` 的参数。
fn set_title(params: &Json) -> Result<Inbound, Reason> {
    let bad = |field| Reason::BadParams {
        method: "winc/setTitle",
        field,
    };
    let page = (params.get("page").and_then(Json::as_str)).ok_or_else(|| bad("page"))?;
    let tab = read_tab(params).ok_or_else(|| bad("tab"))?;
    let title = (params.get("title").and_then(Json::as_str)).ok_or_else(|| bad("title"))?;
    let title = plain(title, MAX_TITLE, false);
    Ok(Inbound::SetTitle {
        page: page.to_owned(),
        tab,
        title: title.trim().to_owned(),
    })
}

/// 读取 `winc/setInput` 的参数。换行保留，单行输入框在使用时把换行变为空格。
fn set_input(params: &Json) -> Result<Inbound, Reason> {
    let bad = |field| Reason::BadParams {
        method: "winc/setInput",
        field,
    };
    let page = (params.get("page").and_then(Json::as_str)).ok_or_else(|| bad("page"))?;
    let tab = read_tab(params).ok_or_else(|| bad("tab"))?;
    let id = (params.get("id").and_then(Json::as_str))
        .filter(|id| valid_id(id))
        .ok_or_else(|| bad("id"))?;
    let value = (params.get("value").and_then(Json::as_str)).ok_or_else(|| bad("value"))?;
    if value.chars().nth(MAX_FIELD_TEXT).is_some() {
        return Err(bad("value"));
    }
    Ok(Inbound::SetInput {
        page: page.to_owned(),
        tab,
        id: id.to_owned(),
        value: input_text(value, true),
    })
}

/// 读取 `winc/setColors` 的参数。`data` 每四个整数为一段：行号、列号（从 1 起，列按字符计）、
/// 长度（字符）和 `kinds` 中种类的序号。种类名称与语义标记的类别相同，无法识别的种类略去。
/// 给出 `lines`（从 1 起的首行和末行，含末行）时各段都须在这些行中。
fn set_colors(params: &Json) -> Result<Inbound, Reason> {
    let bad = |field| Reason::BadParams {
        method: "winc/setColors",
        field,
    };
    let document =
        integer(params.get("document"), 0.0, MAX_INTEGER).ok_or_else(|| bad("document"))?;
    let revision =
        integer(params.get("revision"), 0.0, MAX_INTEGER).ok_or_else(|| bad("revision"))?;
    let lines = match params.get("lines") {
        None => None,
        Some(lines) => {
            let line = |key| {
                integer(lines.get(key), 1.0, MAX_INTEGER).and_then(|n| usize::try_from(n).ok())
            };
            let range = (line("start").zip(line("end"))).filter(|(start, end)| start <= end);
            let (start, end) = range.ok_or_else(|| bad("lines"))?;
            Some(start - 1..end)
        }
    };
    let kinds = (params.get("kinds").and_then(Json::as_array))
        .filter(|kinds| kinds.len() <= MAX_COLOR_KINDS)
        .ok_or_else(|| bad("kinds"))?;
    let kinds = (kinds.iter())
        .map(|kind| kind.as_str().map(token_kind))
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| bad("kinds"))?;
    let data = (params.get("data").and_then(Json::as_array))
        .filter(|data| data.len() % 4 == 0 && data.len() / 4 <= MAX_COLORS)
        .ok_or_else(|| bad("data"))?;
    let mut tokens = Vec::with_capacity(data.len() / 4);
    let mut dropped = 0;
    for item in data.as_chunks::<4>().0 {
        let value = |index: usize| {
            integer(Some(&item[index]), 1.0, MAX_INTEGER).and_then(|n| usize::try_from(n).ok())
        };
        let (Some(line), Some(column), Some(length)) = (value(0), value(1), value(2)) else {
            return Err(bad("data"));
        };
        let kind =
            integer(Some(&item[3]), 0.0, kinds.len() as f64 - 1.0).ok_or_else(|| bad("data"))?;
        let Some(kind) = kinds[kind as usize] else {
            dropped += 1;
            continue;
        };
        let start = column - 1;
        if (lines.as_ref()).is_some_and(|lines| !lines.contains(&(line - 1))) {
            return Err(bad("data"));
        }
        tokens.push(LineToken {
            line: line - 1,
            token: Token {
                start,
                end: start.saturating_add(length),
                kind,
            },
        });
    }
    tokens.sort_unstable_by_key(|token| (token.line, token.token.start));
    let mut last = None;
    tokens.retain(|t| {
        if t.token.start >= t.token.end
            || last.is_some_and(|(line, end)| line == t.line && end > t.token.start)
        {
            return false;
        }
        last = Some((t.line, t.token.end));
        true
    });
    Ok(Inbound::SetColors {
        document,
        revision,
        lines,
        tokens: super::colors::Chunks::read(&tokens),
        dropped,
    })
}

/// 读取 `winc/openUrl` 的参数。
fn open_url(params: &Json) -> Result<Inbound, Reason> {
    let url = (params.get("url").and_then(Json::as_str)).ok_or(Reason::BadParams {
        method: "winc/openUrl",
        field: "url",
    })?;
    if !openable(url) {
        return Err(Reason::UrlScheme);
    }
    Ok(Inbound::OpenUrl {
        url: url.to_owned(),
    })
}

/// 读取 `winc/openFile` 的参数。
fn open_file(params: &Json) -> Result<Inbound, Reason> {
    let bad = |field| Reason::BadParams {
        method: "winc/openFile",
        field,
    };
    let file = read_file_ref(params, "winc/openFile", None)?;
    let position = |field| match params.get(field) {
        None | Some(Json::Null) => Ok(None),
        Some(Json::Number(n)) if n.fract() == 0.0 && (1.0..=f64::from(u32::MAX)).contains(n) => {
            Ok(Some(*n as usize))
        }
        Some(_) => Err(bad(field)),
    };
    let text = match params.get("view") {
        None | Some(Json::Null) => false,
        Some(Json::String(view)) if view == "text" => true,
        Some(_) => return Err(bad("view")),
    };
    Ok(Inbound::OpenFile {
        file,
        line: position("line")?,
        column: position("column")?,
        text,
    })
}

/// Winc 应答的请求及其参数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Request {
    /// 定位页面节点，未指定光标方向时只滚动。
    Navigate {
        page: String,
        tab: Option<u64>,
        id: String,
        end: Option<bool>,
    },
    /// `winc/getEditor`：读取当前文本文档，`text` 为假时不带全文。
    GetEditor {
        /// 是否返回全文。
        text: bool,
    },
    /// `winc/applyEdit`：修改文本文档。
    ApplyEdit(EditRequest),
    /// `winc/setSelection`：设置文本文档的选区。
    SetSelection(selection::SelectionRequest),
    /// `winc/openFolder`：打开文件夹。
    OpenFolder {
        /// 插件给出的位置。
        folder: FileRef,
        /// 是否在新窗口打开。
        new_window: bool,
    },
    /// `winc/getSecret`：读取这个标识的机密设置。
    Secret(String),
    /// `winc/watchFiles`：按这些模式告知文件变化，`None` 时停止。
    WatchFiles(Option<Vec<String>>),
    /// `winc/getProjects`：读取项目列表，有值时开启或停止 `winc/projectsChanged`。
    Projects(Option<bool>),
    /// 在工作线程上执行的请求。
    Host(HostRequest),
    /// 请用户选择或输入。
    Ask(Ask),
    /// `winc/showDiff`：在差异标签中比较两侧。
    Diff(diffs::DiffRequest),
    /// 使用文档已关联的语言服务器。
    Language(LanguageRequest),
    /// 经编辑器缓冲区读写文件。
    Buffers(super::buffers::BufferRequest),
    /// 打开和控制终端。
    Terminal(terminals::TerminalRequest),
    /// 执行编辑器命令、输入按键或读取键位表。
    Commands(commands::CommandRequest),
}

/// `winc/applyEdit` 的参数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct EditRequest {
    /// 文档在本窗口中的标识。
    pub(super) document: u64,
    /// 插件读取文档时的版本号。
    pub(super) revision: u64,
    /// 各处修改，位置均指该版本的文本，顺序任意。
    pub(super) edits: Vec<TextEdit>,
}

/// 一处修改：把 `start` 到 `end` 之间的文字换成 `text`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct TextEdit {
    /// 起点。
    pub(super) start: Position,
    /// 终点，不在起点之前。
    pub(super) end: Position,
    /// 插入的文字。
    pub(super) text: String,
    /// `text` 是否为 LSP 代码片段语法，展开后选中第一个制表位。
    pub(super) snippet: bool,
}

/// 文本中的位置：行号和列号都从 1 起，列号按字符计。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Position {
    /// 行号。
    pub(super) line: usize,
    /// 列号。
    pub(super) column: usize,
}

/// 读取页面标识、可选的标签编号和光标方向。
fn navigate(params: &Json, focus: bool) -> Result<Request, Reason> {
    let method = if focus { "winc/focus" } else { "winc/reveal" };
    let bad = |field| Reason::BadParams { method, field };
    let page = params
        .get("page")
        .and_then(Json::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| bad("page"))?
        .to_owned();
    let id = params
        .get("id")
        .and_then(Json::as_str)
        .filter(|s| valid_id(s))
        .ok_or_else(|| bad("id"))?
        .to_owned();
    let end = if focus {
        Some(match params.get("at") {
            None => true,
            Some(Json::String(s)) if s == "end" => true,
            Some(Json::String(s)) if s == "start" => false,
            _ => return Err(bad("at")),
        })
    } else {
        None
    };
    Ok(Request::Navigate {
        page,
        tab: read_tab(params).ok_or_else(|| bad("tab"))?,
        id,
        end,
    })
}

/// 读取 `winc/getEditor` 的参数，可选的 `text` 为假时不返回全文。
fn get_editor(params: &Json) -> Result<Request, Reason> {
    let text = match params.get("text") {
        None => true,
        Some(value) => value.as_bool().ok_or(Reason::BadParams {
            method: "winc/getEditor",
            field: "text",
        })?,
    };
    Ok(Request::GetEditor { text })
}

/// 读取 `value` 中在 `min..=max` 之内的整数。
pub(super) fn integer(value: Option<&Json>, min: f64, max: f64) -> Option<u64> {
    let n = value?.as_number()?;
    (n.fract() == 0.0 && (min..=max).contains(&n)).then_some(n as u64)
}

/// 读取可选的布尔字段，缺失或 `null` 时返回 `Ok(None)`，类型错误时返回参数错误。
pub(super) fn optional_bool(
    params: &Json,
    method: &'static str,
    field: &'static str,
) -> Result<Option<bool>, Reason> {
    match params.get(field) {
        None | Some(Json::Null) => Ok(None),
        Some(Json::Bool(value)) => Ok(Some(*value)),
        Some(_) => Err(Reason::BadParams { method, field }),
    }
}

/// 读取 `value` 中的位置，行号或列号缺失、不是正整数时为 `None`。
pub(super) fn position(value: Option<&Json>) -> Option<Position> {
    let value = value?;
    let ordinal = |key| integer(value.get(key), 1.0, f64::from(u32::MAX)).map(|n| n as usize);
    Some(Position {
        line: ordinal("line")?,
        column: ordinal("column")?,
    })
}

/// 读取 `winc/applyEdit` 的参数。位置是否在文本之内、修改是否重叠要对照文档检查。
fn apply_edit(params: &Json) -> Result<Request, Reason> {
    let bad = |field| Reason::BadParams {
        method: "winc/applyEdit",
        field,
    };
    let document =
        integer(params.get("document"), 0.0, MAX_INTEGER).ok_or_else(|| bad("document"))?;
    let revision =
        integer(params.get("revision"), 0.0, MAX_INTEGER).ok_or_else(|| bad("revision"))?;
    let items = (params.get("edits").and_then(Json::as_array)).ok_or_else(|| bad("edits"))?;
    if items.len() > MAX_EDITS {
        return Err(Reason::TooManyEdits);
    }
    let edits = (items.iter())
        .map(|item| {
            let start = position(item.get("start")).ok_or_else(|| bad("start"))?;
            let end = (position(item.get("end")).filter(|end| *end >= start))
                .ok_or_else(|| bad("end"))?;
            let text = (item.get("text").and_then(Json::as_str)).ok_or_else(|| bad("text"))?;
            let snippet = match item.get("snippet") {
                None => false,
                Some(value) => value.as_bool().ok_or_else(|| bad("snippet"))?,
            };
            Ok(TextEdit {
                start,
                end,
                text: text.to_owned(),
                snippet,
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    if edits.iter().filter(|edit| edit.snippet).count() > 1 {
        return Err(Reason::ManySnippets);
    }
    if edits.iter().map(|edit| edit.text.len()).sum::<usize>() > PLUGIN_TEXT_LIMIT {
        return Err(Reason::EditsTooLong);
    }
    Ok(Request::ApplyEdit(EditRequest {
        document,
        revision,
        edits,
    }))
}

/// 返回发给插件的请求 `method` 的正文，标识为 `id`。
pub(in crate::app) fn request(id: Json, method: &str, params: Json) -> String {
    Json::object([
        ("jsonrpc", Json::String("2.0".to_owned())),
        ("id", id),
        ("method", Json::String(method.to_owned())),
        ("params", params),
    ])
    .compact()
}

/// 返回通知消息 `method` 的正文。
pub(in crate::app) fn notification(method: &str, params: Json) -> String {
    Json::object([
        ("jsonrpc", Json::String("2.0".to_owned())),
        ("method", Json::String(method.to_owned())),
        ("params", params),
    ])
    .compact()
}

/// 返回对请求 `id` 的成功应答正文，结果为 `result`。
pub(super) fn response(id: Json, result: Json) -> String {
    Json::object([
        ("jsonrpc", Json::String("2.0".to_owned())),
        ("id", id),
        ("result", result),
    ])
    .compact()
}

/// 返回对请求 `id` 的错误应答正文，错误码为 `code`，说明为 `message`。
pub(super) fn error_response(id: Json, code: i32, message: &str) -> String {
    let error = Json::object([
        ("code", Json::Number(f64::from(code))),
        ("message", Json::String(message.to_owned())),
    ]);
    Json::object([
        ("jsonrpc", Json::String("2.0".to_owned())),
        ("id", id),
        ("error", error),
    ])
    .compact()
}

/// 返回对请求 `id` 的应答正文：方法不存在。
pub(super) fn method_not_found(id: Json) -> String {
    error_response(id, METHOD_NOT_FOUND, "Method not found")
}
