//! 应用所需的协议类型和响应解码。

mod interactive;

pub use interactive::*;

use std::sync::Arc;

use crate::json::Value;
use crate::{Position, PositionEncoding, Range};

/// 服务器报告的一条诊断。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    /// 协议范围。
    pub range: Range,
    /// 服务器给出的级别。
    pub severity: Option<Severity>,
    /// 诊断说明。
    pub message: String,
    /// 诊断来源。
    pub source: Option<String>,
    /// 诊断编号，保留服务器给出的整数或字符串类型。
    pub code: Option<DiagnosticCode>,
    /// 服务器附加的标记。
    pub tags: DiagnosticTags,
    /// 服务器附带的数据，保留 JSON 原文，查询代码操作时原样回传。
    pub data: Option<Arc<str>>,
}

/// 诊断编号，对应协议的 `integer | string`；回传 `codeAction` 时原样编码。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiagnosticCode {
    /// 整数编号（如 TypeScript 的 `2304`）。
    Number(i32),
    /// 字符串编号（如 rustc 的 `"E0425"`）。
    String(String),
}

impl std::fmt::Display for DiagnosticCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Number(number) => write!(f, "{number}"),
            Self::String(text) => f.write_str(text),
        }
    }
}

/// 诊断的附加标记，对应协议的 `DiagnosticTag`。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DiagnosticTags {
    /// 范围内的代码未被使用（协议值 1）。
    pub unnecessary: bool,
    /// 范围内的代码已弃用（协议值 2）。
    pub deprecated: bool,
}

/// 同一文档的一次诊断发布。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostics {
    /// 文档 URI，已改写为 [`crate::file_uri`] 的写法，可与发送时的 URI 逐字节比较。
    pub uri: String,
    /// 生成诊断时的协议文档版本。
    pub version: Option<i32>,
    /// 本次发布的全部诊断。
    pub items: Vec<Diagnostic>,
}

/// 服务器报告的文档中未启用的代码范围。
#[derive(Debug)]
pub struct InactiveRegions {
    /// 可与发送时的 URI 逐字节比较的文档 URI。
    pub uri: String,
    /// 生成范围时的协议文档版本。
    pub version: Option<i32>,
    /// 本次发布的全部范围，列按协商的编码计数。
    pub regions: Vec<Range>,
}

/// 定义或引用所在的位置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Location {
    /// 目标文档 URI。
    pub uri: String,
    /// 目标范围。
    pub range: Range,
    /// 跳转后应选中的范围。
    pub selection: Range,
    /// 定义链接的来源范围。
    pub origin: Option<Range>,
}

/// 响应中的普通文本或带标记的文本。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Markup {
    /// 文本格式。
    pub kind: MarkupKind,
    /// 原文。
    pub value: String,
}

/// 悬停请求的内容。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hover {
    /// 按服务器给出的顺序排列的内容。
    pub contents: Vec<Markup>,
    /// 悬停内容适用的范围。
    pub range: Option<Range>,
}

/// 替换一个协议范围的修改。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextEdit {
    /// 要替换的范围。
    pub range: Range,
    /// 替换文字。
    pub new_text: String,
}

/// 补全候选列表。
#[derive(Debug, Clone)]
pub struct Completion {
    /// 输入改变后是否要重新请求候选。
    pub incomplete: bool,
    /// 候选。
    pub items: Vec<CompletionItem>,
}

/// 服务器报告的工作进度。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Progress {
    /// 同一项工作的标识。
    pub token: ProgressToken,
    /// 进度阶段和信息。
    pub value: ProgressValue,
}

/// 服务器发送的日志或提示。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogMessage {
    /// 协议消息级别。
    pub kind: u32,
    /// 消息原文。
    pub message: String,
    /// 服务器是否请求向用户显示。
    pub show: bool,
}

/// 服务器请求客户端显示的文档或网址（`window/showDocument`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShowDocument {
    /// 要显示的 URI。在编辑器中打开的文件 URI 已按 [`crate::file_uri`] 的写法规范化。
    pub uri: String,
    /// 是否交给系统的默认应用打开，例如网页。
    pub external: bool,
    /// 是否把编辑器窗口切到前台。
    pub take_focus: bool,
    /// 打开后选中的范围，按协商的位置编码计算。
    pub selection: Option<Range>,
}

/// 服务器取消请求时使用的协议错误码（`ServerCancelled`）。
pub const SERVER_CANCELLED: i32 = -32802;

/// 服务器因文本刚修改或项目刚加载完而拒绝请求时使用的协议错误码（`ContentModified`）：之后
/// 重新发出同样的请求通常就能得到结果。
pub const CONTENT_MODIFIED: i32 = -32801;

/// 服务器拒绝请求时返回的信息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RpcError {
    /// 协议错误码。
    pub code: i32,
    /// 错误说明。
    pub message: String,
    /// 错误附带的 `data.retriggerRequest` 是否为真，即服务器是否要求重新发出被取消的诊断请求。
    pub retrigger: bool,
}

/// 服务器支持的文档同步操作。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncOptions {
    /// 是否通知文档打开与关闭。
    pub open_close: bool,
    /// 文本变更的同步方式。
    pub change: SyncKind,
    /// 是否通知保存以及是否附带全文。
    pub save: Option<bool>,
}

/// 初始化后可用的协议特性。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Capabilities {
    /// 协商得到的位置编码。
    pub encoding: PositionEncoding,
    /// 文档同步方式。
    pub sync: SyncOptions,
    /// 是否支持悬停。
    pub hover: bool,
    /// 是否支持定义跳转。
    pub definition: bool,
    /// 是否支持查找引用。
    pub references: bool,
    /// 是否支持查找实现（`implementationProvider`）。
    pub implementation: bool,
    /// 是否支持查找声明。
    pub declaration: bool,
    /// 是否支持查找类型定义。
    pub type_definition: bool,
    /// 补全能力。
    pub completion: Option<CompletionOptions>,
    /// 格式化、重命名、语义标记及其他交互功能。
    pub interactive: InteractiveOptions,
    /// 服务器在 `initialize` 响应 `serverInfo.version` 中报告的版本号。
    pub server_version: Option<String>,
}

/// 仅使用语言服务器结果的符号跳转目标。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavigationKind {
    /// 符号的实现。
    Implementation,
    /// 符号的父级类型或接口（通过类型层次结构查询）。
    Supertypes,
    /// 符号的声明。
    Declaration,
    /// 符号的类型定义。
    TypeDefinition,
}

impl NavigationKind {
    /// 服务器是否支持此跳转。
    pub fn supported(self, caps: &Capabilities) -> bool {
        match self {
            Self::Implementation => caps.implementation,
            Self::Supertypes => caps.interactive.type_hierarchy,
            Self::Declaration => caps.declaration,
            Self::TypeDefinition => caps.type_definition,
        }
    }

    /// 返回单步跳转请求的协议方法名；需要多步查询的目标返回 `None`。
    pub(crate) fn method(self) -> Option<&'static str> {
        match self {
            Self::Implementation => Some("textDocument/implementation"),
            Self::Supertypes => None,
            Self::Declaration => Some("textDocument/declaration"),
            Self::TypeDefinition => Some("textDocument/typeDefinition"),
        }
    }
}

/// 服务器支持的补全操作。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionOptions {
    /// 触发字符。
    pub trigger_characters: Vec<String>,
    /// 是否可请求补全候选的详情。
    pub resolve: bool,
}

/// 补全候选标签的附加说明。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionLabelDetails {
    /// 紧随候选名称显示的简短补充，例如参数列表或 trait 归属。
    pub detail: Option<String>,
    /// 次要说明，例如完整路径或类型签名。
    pub description: Option<String>,
}

/// 补全列表中的一项。
#[derive(Debug, Clone, Default)]
pub struct CompletionItem {
    /// 候选名称。
    pub label: String,
    /// 标签附加说明。
    pub label_details: Option<CompletionLabelDetails>,
    /// 协议候选类型。
    pub kind: Option<u32>,
    /// 简短说明。
    pub detail: Option<String>,
    /// 详细说明。
    pub documentation: Option<Markup>,
    /// 排序文字。
    pub sort_text: Option<String>,
    /// 筛选文字。
    pub filter_text: Option<String>,
    /// 未指定编辑范围时使用的插入文字。
    pub insert_text: Option<String>,
    /// 协议插入格式。
    pub insert_text_format: Option<u32>,
    /// 候选的主要编辑。
    pub text_edit: Option<CompletionEdit>,
    /// 应用候选时附带的编辑。
    pub additional_text_edits: Vec<TextEdit>,
    /// 应用候选之后要由服务器执行的命令。
    pub command: Option<ServerCommand>,
    /// 服务器允许查询详情时保留的原始候选，供再次发送时带上未解码的字段。
    pub(crate) original: Option<OriginalItem>,
}

impl CompletionItem {
    /// 创建名称为 `label`、其余字段为空的候选，不带服务器的原文。
    pub fn new(label: String) -> Self {
        Self {
            label,
            ..Self::default()
        }
    }

    /// 是否保留了候选原文，可以向声明支持的服务器获取详情。
    pub fn resolvable(&self) -> bool {
        self.original.is_some()
    }
}

/// 可供再次发送的补全候选原文。来自同一响应的候选共用缓冲区。
#[derive(Clone)]
pub(crate) struct OriginalItem {
    /// 包含候选的补全响应结果原文。
    pub message: Arc<str>,
    /// 此候选在 `message` 中的字节范围。
    pub range: std::ops::Range<usize>,
}

impl std::fmt::Debug for OriginalItem {
    /// 显示候选所在的字节范围，避免输出整份共用的响应。
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OriginalItem")
            .field("range", &self.range)
            .finish()
    }
}

/// 诊断级别。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    /// 错误。
    Error,
    /// 警告。
    Warning,
    /// 信息。
    Information,
    /// 提示。
    Hint,
}

/// 文本格式。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MarkupKind {
    /// 纯文本。
    PlainText,
    /// Markdown。
    Markdown,
    /// 指定语言的源码。
    Code(String),
}

/// 补全的主要编辑。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompletionEdit {
    /// 替换指定范围。
    Replace(TextEdit),
    /// 插入、替换两种操作分别有各自的范围。
    InsertReplace {
        /// 插入时替换的范围。
        insert: Range,
        /// 替换时使用的范围。
        replace: Range,
        /// 替换文字。
        new_text: String,
    },
}

/// 补全请求的触发方式。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompletionTrigger {
    /// 手动请求或由普通输入触发。
    Invoked,
    /// 输入了服务器声明的触发字符。
    Character(String),
    /// 继续请求不完整的补全列表。
    Incomplete,
}

/// 服务器允许的文档变更通知。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncKind {
    /// 不发送变更通知。
    None,
    /// 每次发送全文。
    Full,
    /// 按顺序发送编辑范围。
    Incremental,
}

/// 工作进度的协议标识。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ProgressToken {
    /// 字符串标识。
    String(String),
    /// 整数标识。
    Number(i32),
}

/// 服务器发送的工作进度阶段。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProgressValue {
    /// 开始。
    Begin {
        /// 工作标题。
        title: String,
        /// 进度说明。
        message: Option<String>,
        /// 完成百分比。
        percentage: Option<u32>,
    },
    /// 更新。
    Report {
        /// 进度说明。
        message: Option<String>,
        /// 完成百分比。
        percentage: Option<u32>,
    },
    /// 结束。
    End {
        /// 完成说明。
        message: Option<String>,
    },
}

/// 从协议对象读取行号和按协商编码计算的列。
fn position(value: Value<'_>) -> Option<Position> {
    Some(Position {
        line: value.field("line")?.number()?,
        character: value.field("character")?.number()?,
    })
}

/// 从协议对象读取半开范围的两个端点。
fn range(value: Value<'_>) -> Option<Range> {
    Some(Range {
        start: position(value.field("start")?)?,
        end: position(value.field("end")?)?,
    })
}

/// 依次解码数组元素。任一元素解码失败时舍弃整个数组。
fn list<'a, T>(value: Value<'a>, mut decode: impl FnMut(Value<'a>) -> Option<T>) -> Option<Vec<T>> {
    value.array()?.map(&mut decode).collect()
}

/// 解码服务器对一个文档发布的全部诊断及可选的协议文档版本。
pub(crate) fn diagnostics(value: Value<'_>, windows: bool) -> Option<Diagnostics> {
    Some(Diagnostics {
        uri: crate::server::canonical_uri(&value.field("uri")?.text()?, windows),
        version: value.field("version").and_then(Value::number),
        items: list(value.field("diagnostics")?, diagnostic)?,
    })
}

/// 解码文档标识和未启用的代码范围。
pub(crate) fn inactive_regions(value: Value<'_>, windows: bool) -> Option<InactiveRegions> {
    let doc = value.field("textDocument")?;
    Some(InactiveRegions {
        uri: crate::server::canonical_uri(&doc.field("uri")?.text()?, windows),
        version: doc.field("version").and_then(Value::number),
        regions: list(value.field("regions")?, range)?,
    })
}

/// 解码一条诊断。保留编号的整数或字符串类型，未识别的级别视为未指定，未识别的标记忽略。
fn diagnostic(value: Value<'_>) -> Option<Diagnostic> {
    let mut tags = DiagnosticTags::default();
    for tag in value
        .field("tags")
        .and_then(Value::array)
        .into_iter()
        .flatten()
    {
        match tag.number::<u32>() {
            Some(1) => tags.unnecessary = true,
            Some(2) => tags.deprecated = true,
            _ => {}
        }
    }
    let severity = match value.field("severity").and_then(Value::number::<u32>) {
        Some(1) => Some(Severity::Error),
        Some(2) => Some(Severity::Warning),
        Some(3) => Some(Severity::Information),
        Some(4) => Some(Severity::Hint),
        _ => None,
    };
    Some(Diagnostic {
        range: range(value.field("range")?)?,
        severity,
        message: value.field("message")?.text()?,
        source: value.field("source").and_then(Value::text),
        code: value.field("code").and_then(|code| {
            code.text()
                .map(DiagnosticCode::String)
                .or_else(|| code.number::<i32>().map(DiagnosticCode::Number))
        }),
        tags,
        data: (value.field("data"))
            .filter(|data| !data.is_null())
            .map(|data| data.0.into()),
    })
}

/// 解码工作进度通知，保留服务器给出的整数或字符串标识。
pub(crate) fn progress(value: Value<'_>) -> Option<Progress> {
    let token = value.field("token")?;
    let token = if let Some(number) = token.number() {
        ProgressToken::Number(number)
    } else {
        ProgressToken::String(token.text()?)
    };
    let value = value.field("value")?;
    let message = value.field("message").and_then(Value::text);
    let percentage = value.field("percentage").and_then(Value::number);
    let value = match value.field("kind")?.string()?.as_ref() {
        "begin" => ProgressValue::Begin {
            title: value.field("title")?.text()?,
            message,
            percentage,
        },
        "report" => ProgressValue::Report {
            message,
            percentage,
        },
        "end" => ProgressValue::End { message },
        _ => return None,
    };
    Some(Progress { token, value })
}

/// 解码服务器消息。`show` 区分普通日志与请求展示的提示。
pub(crate) fn log(value: Value<'_>, show: bool) -> Option<LogMessage> {
    Some(LogMessage {
        kind: value.field("type")?.number()?,
        message: value.field("message")?.text()?,
        show,
    })
}

/// 解码显示文档请求的参数。缺少 URI 时返回 `None`，无法解码的选区按没有选区处理。
pub(crate) fn show_document(value: Value<'_>, windows: bool) -> Option<ShowDocument> {
    let uri = value.field("uri")?.text()?;
    let external = value.field("external").is_some_and(Value::is_true);
    Some(ShowDocument {
        uri: if external {
            uri
        } else {
            crate::server::canonical_uri(&uri, windows)
        },
        external,
        take_focus: value.field("takeFocus").is_some_and(Value::is_true),
        selection: value.field("selection").and_then(range),
    })
}

/// 解码失败响应的协议错误码和说明。
pub(crate) fn error(value: Value<'_>) -> Option<RpcError> {
    Some(RpcError {
        code: value.field("code")?.number()?,
        message: value.field("message")?.text()?,
        retrigger: (value.field("data"))
            .and_then(|data| data.field("retriggerRequest"))
            .is_some_and(Value::is_true),
    })
}

/// 从初始化响应读取客户端使用的能力。未声明位置编码时使用 UTF-16。
///
/// 文档同步选项可用整数或对象表示。服务器选择其他位置编码时返回 `None`。
pub(crate) fn capabilities(value: Value<'_>) -> Option<Capabilities> {
    let caps = value.field("capabilities")?;
    if !caps.0.starts_with('{') {
        return None;
    }
    let encoding = match caps
        .field("positionEncoding")
        .and_then(Value::string)
        .as_deref()
    {
        None | Some("utf-16") => PositionEncoding::Utf16,
        Some("utf-32") => PositionEncoding::Utf32,
        _ => return None,
    };
    let sync = caps.field("textDocumentSync").unwrap_or(Value("0"));
    let kind = sync.field("change").unwrap_or(sync).number::<u8>();
    let change = match kind {
        Some(1) => SyncKind::Full,
        Some(2) => SyncKind::Incremental,
        _ => SyncKind::None,
    };
    let provider = |name: &str| {
        caps.field(name)
            .is_some_and(|value| value.is_true() || value.0.starts_with('{'))
    };
    let server_version = value
        .field("serverInfo")
        .filter(|info| info.0.starts_with('{'))
        .and_then(|info| info.field("version"))
        .and_then(Value::string)
        .and_then(|version| parse_server_version(&version));
    Some(Capabilities {
        encoding,
        sync: SyncOptions {
            open_close: sync.field("openClose").is_some_and(Value::is_true)
                || matches!(sync.number::<u8>(), Some(1 | 2)),
            change,
            save: sync.field("save").and_then(|save| {
                if save.is_true() {
                    Some(false)
                } else {
                    save.0
                        .starts_with('{')
                        .then(|| save.field("includeText").is_some_and(Value::is_true))
                }
            }),
        },
        interactive: interactive::options(caps, provider),
        hover: provider("hoverProvider"),
        definition: provider("definitionProvider"),
        references: provider("referencesProvider"),
        implementation: provider("implementationProvider"),
        declaration: provider("declarationProvider"),
        type_definition: provider("typeDefinitionProvider"),
        completion: caps
            .field("completionProvider")
            .filter(|p| p.0.starts_with('{'))
            .map(|p| CompletionOptions {
                trigger_characters: p
                    .field("triggerCharacters")
                    .and_then(|v| list(v, Value::text))
                    .unwrap_or_default(),
                resolve: p.field("resolveProvider").is_some_and(Value::is_true),
            }),
        server_version,
    })
}

/// 将纯文本、带格式标记的内容和带语言标识的代码解码为统一类型。
fn markup(value: Value<'_>) -> Option<Markup> {
    let (kind, text) = if let Some(text) = value.text() {
        (MarkupKind::PlainText, text)
    } else {
        let kind = if let Some(lang) = value.field("language").and_then(Value::text) {
            MarkupKind::Code(lang)
        } else {
            match value.field("kind")?.string()?.as_ref() {
                "markdown" => MarkupKind::Markdown,
                "plaintext" => MarkupKind::PlainText,
                _ => return None,
            }
        };
        (kind, value.field("value")?.text()?)
    };
    Some(Markup { kind, value: text })
}

/// 解码悬停说明的单段或多段内容，并保留可选的适用范围。
pub(crate) fn hover(value: Value<'_>) -> Option<Hover> {
    let contents = value.field("contents")?;
    Some(Hover {
        contents: if contents.0.starts_with('[') {
            list(contents, hover_markup)?
        } else {
            vec![hover_markup(contents)?]
        },
        range: value.field("range").and_then(range),
    })
}

/// 解码一段悬停说明。直接返回的字符串在悬停响应中按 Markdown 处理。
fn hover_markup(value: Value<'_>) -> Option<Markup> {
    if let Some(text) = value.text() {
        return Some(Markup {
            kind: MarkupKind::Markdown,
            value: text,
        });
    }
    markup(value)
}

/// 解码导航结果的位置列表。单个位置包装成列表，`null` 表示没有位置。
pub(crate) fn locations(value: Value<'_>) -> Option<Vec<Location>> {
    if value.is_null() {
        Some(Vec::new())
    } else if value.0.starts_with('[') {
        list(value, location)
    } else {
        Some(vec![location(value)?])
    }
}

/// 解码普通位置或定义链接。普通位置使用同一范围作为目标范围和选区。
fn location(value: Value<'_>) -> Option<Location> {
    if let Some(uri) = value.field("targetUri") {
        Some(Location {
            uri: uri.text()?,
            range: range(value.field("targetRange")?)?,
            selection: range(value.field("targetSelectionRange")?)?,
            origin: value.field("originSelectionRange").and_then(range),
        })
    } else {
        let range = range(value.field("range")?)?;
        Some(Location {
            uri: value.field("uri")?.text()?,
            range,
            selection: range,
            origin: None,
        })
    }
}

/// 解码指定替换范围和新文本的编辑。
fn text_edit(value: Value<'_>) -> Option<TextEdit> {
    Some(TextEdit {
        range: range(value.field("range")?)?,
        new_text: value.field("newText")?.text()?,
    })
}

/// 解码数组或带完整性标志的补全列表，并传递可供候选共享的原文。
pub(crate) fn completion(value: Value<'_>, original: Option<&Arc<str>>) -> Option<Completion> {
    let (items, incomplete) = if value.0.starts_with('[') {
        (value, false)
    } else {
        (
            value.field("items")?,
            value.field("isIncomplete")?.is_true(),
        )
    };
    Some(Completion {
        incomplete,
        items: list(items, |item| completion_item(item, original))?,
    })
}

/// 解码一项补全候选及其编辑。`original` 为该候选所属的共用缓冲区，提供时记录候选的字节范围。
pub(crate) fn completion_item(
    value: Value<'_>,
    original: Option<&Arc<str>>,
) -> Option<CompletionItem> {
    let text_edit = value.field("textEdit").and_then(|v| {
        if let Some(edit) = text_edit(v) {
            Some(CompletionEdit::Replace(edit))
        } else {
            Some(CompletionEdit::InsertReplace {
                insert: range(v.field("insert")?)?,
                replace: range(v.field("replace")?)?,
                new_text: v.field("newText")?.text()?,
            })
        }
    });

    let label_details = value.field("labelDetails").and_then(|details| {
        let detail = details.field("detail").and_then(Value::text);
        let description = details.field("description").and_then(Value::text);
        (detail.is_some() || description.is_some()).then_some(CompletionLabelDetails {
            detail,
            description,
        })
    });

    Some(CompletionItem {
        label: value.field("label")?.text()?,
        label_details,
        kind: value.field("kind").and_then(Value::number),
        detail: value.field("detail").and_then(Value::text),
        documentation: value.field("documentation").and_then(markup),
        sort_text: value.field("sortText").and_then(Value::text),
        filter_text: value.field("filterText").and_then(Value::text),
        insert_text: value.field("insertText").and_then(Value::text),
        insert_text_format: value.field("insertTextFormat").and_then(Value::number),
        text_edit,
        additional_text_edits: value
            .field("additionalTextEdits")
            .and_then(|edits| list(edits, self::text_edit))
            .unwrap_or_default(),
        command: value
            .field("command")
            .filter(|v| v.0.starts_with('{'))
            .and_then(interactive::command),
        original: original.map(|message| {
            let start = value.0.as_ptr() as usize - message.as_ptr() as usize;
            OriginalItem {
                message: Arc::clone(message),
                range: start..start + value.0.len(),
            }
        }),
    })
}

/// 提取 `serverInfo.version` 中的单行版本号。
///
/// 部分服务器（如 `gopls`）会把构建信息序列化为 JSON 字符串返回，优先取出其中的 `Main.Version`
/// 或 `Version` 字段；无可读字段时不把原始 JSON 暴露给界面。
fn parse_server_version(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let candidate = if trimmed.starts_with('{') {
        let obj = Value(trimmed);
        obj.field("Main")
            .filter(|main| main.0.starts_with('{'))
            .and_then(|main| main.field("Version"))
            .or_else(|| obj.field("Version"))
            .or_else(|| obj.field("version"))
            .and_then(Value::string)?
    } else {
        std::borrow::Cow::Borrowed(trimmed)
    };
    candidate
        .lines()
        .next()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completion_item_decodes_label_details_without_mutating_label_or_edit() {
        let raw = concat!(
            r#"{"label":"try_into","#,
            r#""labelDetails":{"detail":" (as TryInto)","description":"fn(self) -> Result<T, Self::Error>"},"#,
            r#""kind":2,"#,
            r#""insertText":"try_into"}"#,
        );
        let item = completion_item(Value(raw), None).unwrap();
        assert_eq!(item.label, "try_into");
        assert_eq!(item.insert_text.as_deref(), Some("try_into"));
        assert_eq!(
            item.label_details,
            Some(CompletionLabelDetails {
                detail: Some(" (as TryInto)".to_owned()),
                description: Some("fn(self) -> Result<T, Self::Error>".to_owned()),
            })
        );
    }

    #[test]
    fn capabilities_reads_server_version_from_server_info() {
        let with_version = capabilities(Value(
            r#"{"capabilities":{},"serverInfo":{"name":"rust-analyzer","version":" 0.3.2345\nextra"}}"#,
        ))
        .unwrap();
        assert_eq!(with_version.server_version.as_deref(), Some("0.3.2345"));

        // gopls 在 serverInfo.version 中返回序列化的 JSON 构建信息。
        let gopls = capabilities(Value(
            r#"{"capabilities":{},"serverInfo":{"name":"gopls","version":"{\"GoVersion\":\"go1.24.0\",\"Main\":{\"Path\":\"golang.org/x/tools/gopls\",\"Version\":\"v0.18.1\"}}"}}"#,
        ))
        .unwrap();
        assert_eq!(gopls.server_version.as_deref(), Some("v0.18.1"));

        let raw_json_without_version = capabilities(Value(
            r#"{"capabilities":{},"serverInfo":{"name":"x","version":"{\"GoVersion\":\"go1.24.0\"}"}}"#,
        ))
        .unwrap();
        assert_eq!(raw_json_without_version.server_version, None);

        let without_version = capabilities(Value(r#"{"capabilities":{}}"#)).unwrap();
        assert_eq!(without_version.server_version, None);
    }
}
