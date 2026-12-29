//! 交互功能的能力、编辑操作和紧凑响应。

use super::*;

/// 服务器支持的交互功能。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InteractiveOptions {
    /// 是否支持整份文档格式化。
    pub formatting: bool,
    /// 是否支持部分范围格式化。
    pub range_formatting: bool,
    /// 是否支持文档符号。
    pub symbols: bool,
    /// 是否支持折叠范围（`foldingRangeProvider`）。
    pub folding: bool,
    /// 是否支持重命名。
    pub rename: bool,
    /// 是否可以先验证重命名位置。
    pub prepare_rename: bool,
    /// 是否支持查找文档内同一符号的其他出现。
    pub highlights: bool,
    /// 是否支持代码操作。
    pub code_actions: bool,
    /// 是否声明了全文自动修复（`codeActionKinds` 含 `source.fixAll` 或其子类别）。
    pub fix_all: bool,
    /// 是否声明了整理导入（`codeActionKinds` 含 `source.organizeImports` 或其子类别）。
    pub organize_imports: bool,
    /// 是否可以延迟获取代码操作内容。
    pub resolve_action: bool,
    /// 是否允许执行服务器命令。
    pub execute_command: bool,
    /// 服务器声明可由 `workspace/executeCommand` 执行的命令名称。
    pub commands: Vec<String>,
    /// 签名帮助的触发条件。
    pub signature: Option<SignatureOptions>,
    /// 语义标记的编码和可请求的范围。
    pub semantic: Option<SemanticOptions>,
    /// 内联提示：不支持时为 `None`，支持时为是否可以延迟获取提示的详情。
    pub inlay_hints: Option<bool>,
    /// 拉取诊断（`diagnosticProvider`）：不支持时为 `None`。
    pub diagnostic: Option<DiagnosticOptions>,
    /// 是否支持类型层次结构（`typeHierarchyProvider`）。
    pub type_hierarchy: bool,
    /// 是否支持联动编辑范围（`linkedEditingRangeProvider`）。
    pub linked_editing: bool,
    /// 是否支持工作区符号（`workspaceSymbolProvider`）。
    pub workspace_symbols: bool,
    /// 是否可以延迟获取工作区符号的位置范围（`workspaceSymbol/resolve`）。
    pub resolve_workspace_symbol: bool,
}

impl InteractiveOptions {
    /// 是否可以只查询类别 `kind` 的代码操作。
    ///
    /// 全文修复和整理导入须由服务器声明，其他类别只需支持代码操作。
    pub fn offers_action(&self, kind: &str) -> bool {
        if code_action_kind_within(kind, "source.fixAll") {
            self.fix_all
        } else if code_action_kind_within(kind, "source.organizeImports") {
            self.organize_imports
        } else {
            self.code_actions
        }
    }
}

/// 一组联动编辑的范围：其中任一处的修改应同步到其余各处。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkedRanges {
    /// 各处范围。
    pub ranges: Vec<Range>,
    /// 范围内文字必须匹配的正则表达式，服务器未给出时为 `None`。
    pub word_pattern: Option<String>,
}

/// 服务器声明的拉取诊断选项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagnosticOptions {
    /// 请求时原样带上的标识，服务器未给出时为 `None`。
    pub identifier: Option<String>,
    /// 一个文档的诊断是否受其他文档影响。为真时，其他文档保存后应重新请求。
    pub inter_file: bool,
}

/// 一次文档诊断请求（`textDocument/diagnostic`）的参数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagnosticQuery {
    /// 服务器声明的标识（见 [`DiagnosticOptions::identifier`]）。
    pub identifier: Option<String>,
    /// 该文档上一次完整结果的标识，没有时为 `None`。
    pub previous: Option<String>,
}

/// 服务器对一个文档的诊断结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiagnosticReport {
    /// 完整的诊断，替换该服务器此前给出的全部诊断。
    Full {
        /// 下次请求时作为 `previousResultId` 发送的标识。
        result_id: Option<String>,
        /// 全部诊断。
        items: Vec<Diagnostic>,
    },
    /// 与 `previousResultId` 对应的结果相比没有变化，保留现有的诊断。
    Unchanged {
        /// 下次请求时作为 `previousResultId` 发送的标识。
        result_id: String,
    },
}

/// 内联提示的类别。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InlayKind {
    /// 类型，例如变量名之后的 `: i32`。
    Type,
    /// 参数名，例如实参之前的 `count:`。
    Parameter,
}

/// 显示在代码中某个位置的一段提示，不属于文本。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlayHint {
    /// 提示所在的位置：提示显示在该位置的字符之前。
    pub position: Position,
    /// 依次显示的各部分；服务器给出字符串时只有一部分。
    pub label: Vec<InlayLabel>,
    /// 类别；服务器未给出时为 `None`。
    pub kind: Option<InlayKind>,
    /// 是否在提示之前留出间隔。
    pub padding_left: bool,
    /// 是否在提示之后留出间隔。
    pub padding_right: bool,
    /// 悬停时显示的说明。
    pub tooltip: Option<Markup>,
    /// 接受提示时插入文本的修改，例如把类型写进代码；为空时不能接受。
    pub text_edits: Vec<TextEdit>,
    /// 供 `inlayHint/resolve` 原样发回的提示原文；服务器未附带 `data` 时为 `None`，无需获取详情。
    pub(crate) original: Option<String>,
}

/// 内联提示的一部分。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlayLabel {
    /// 显示的文字。
    pub value: String,
    /// 悬停在这一部分上时显示的说明。
    pub tooltip: Option<Markup>,
    /// 这一部分所指的位置，例如类型的定义。
    pub location: Option<Location>,
}

impl InlayHint {
    /// 创建位于 `position`、只有文字 `label` 的提示，没有类别、间隔、说明和修改。
    pub fn new(position: Position, label: String) -> Self {
        Self {
            position,
            label: vec![InlayLabel {
                value: label,
                tooltip: None,
                location: None,
            }],
            kind: None,
            padding_left: false,
            padding_right: false,
            tooltip: None,
            text_edits: Vec::new(),
            original: None,
        }
    }

    /// 返回提示的完整文字。
    pub fn text(&self) -> String {
        self.label.iter().map(|part| part.value.as_str()).collect()
    }

    /// 是否可以向服务器获取说明或位置等详情。
    pub fn resolvable(&self) -> bool {
        self.original.is_some()
    }
}

/// 签名帮助使用的触发字符。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignatureOptions {
    /// 首次打开签名的字符。
    pub triggers: Vec<String>,
    /// 卡片打开时更新签名的字符。
    pub retriggers: Vec<String>,
}

/// 签名及当前参数的位置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signature {
    /// 函数签名。
    pub label: String,
    /// 当前参数在签名中的字节范围。
    pub parameter: Option<std::ops::Range<usize>>,
    /// 函数或当前参数的说明。
    pub documentation: Option<Markup>,
}

/// 文档内的一个命名范围。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocumentSymbol {
    /// 符号名称。
    pub name: String,
    /// 协议中的符号类别。
    pub kind: u32,
    /// 符号的完整范围。
    pub range: Range,
    /// 用于跳转的名称范围。
    pub selection: Range,
    /// 直接包含的下级符号。
    pub children: Vec<DocumentSymbol>,
}

/// 服务器给出的折叠范围，只保留整行折叠所需的起止行。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FoldingRange {
    /// 范围的第一行（从 0 起）。
    pub start_line: usize,
    /// 范围的最后一行（从 0 起），折叠后与第一行之间的各行及此行不显示。
    pub end_line: usize,
}

/// 工作区内的一个命名符号。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceSymbol {
    /// 符号名称。
    pub name: String,
    /// 协议中的符号类别。
    pub kind: u32,
    /// 所属的容器名称，服务器未给出时为 `None`。
    pub container: Option<String>,
    /// 符号所在文档的 URI。
    pub uri: String,
    /// 符号在文档中的范围，服务器只给出文档时为 `None`，可能经 `workspaceSymbol/resolve` 补全。
    pub range: Option<Range>,
    /// 供 `workspaceSymbol/resolve` 原样发回的符号原文，已有范围时为 `None`。
    pub(crate) original: Option<String>,
}

impl WorkspaceSymbol {
    /// 是否可以向服务器获取位置范围。
    pub fn resolvable(&self) -> bool {
        self.original.is_some()
    }
}

/// 服务器给出的重命名位置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RenameTarget {
    /// 使用光标处的名字。
    Default,
    /// 服务器指定的范围和可选初始值。
    Range {
        /// 可被重命名的范围。
        range: Range,
        /// 输入框中的初始名称。
        placeholder: Option<String>,
    },
}

/// 对一个文档的编辑。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocumentEdit {
    /// 文档 URI。
    pub uri: String,
    /// 可选的协议版本。
    pub version: Option<i32>,
    /// 基于同一快照的修改。
    pub edits: Vec<TextEdit>,
}

/// 工作区编辑中的文本修改。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceEdit {
    /// 要编辑的文档。
    pub documents: Vec<DocumentEdit>,
    /// 是否含创建、删除或移动文件等资源操作。
    pub resource_operations: bool,
}

/// 可以通过服务器执行的命令。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerCommand {
    /// 命令的协议名称。
    pub name: String,
    /// 供写入线程直接传回的参数数组原文。
    pub(crate) arguments: Option<String>,
}

/// Vue 语言服务器请求客户端代为执行的一条 tsserver 命令（`tsserver/request` 通知）。
///
/// 客户端把命令交给加载了 Vue 插件的 TypeScript 服务器执行（[`InteractiveRequest::Tsserver`]），
/// 再以同一序号回复（[`Client::tsserver_response`](crate::Client::tsserver_response)）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TsserverRequest {
    /// Vue 服务器分配的序号，JSON 原文，回复时原样写回。
    pub(crate) id: String,
    /// tsserver 命令名，例如 `_vue:projectInfo`。
    pub command: String,
    /// 命令参数的 JSON 原文；通知中没有参数时为 `null`。
    pub(crate) args: String,
    /// 请求是否为早期版本的写法（三者再包在一个数组中）：回复使用相同的写法。
    pub(crate) nested: bool,
}

/// 可作为一次操作应用的修复或重构。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CodeAction {
    /// 菜单中显示的标题。
    pub title: String,
    /// 协议的操作类别，例如 `quickfix`、`refactor.extract`；服务器未给出时为 `None`。
    pub kind: Option<String>,
    /// 是否应优先列出。
    pub preferred: bool,
    /// 当前不能应用的原因。
    pub disabled: Option<String>,
    /// 要应用的修改。
    pub edit: Option<WorkspaceEdit>,
    /// 应用修改后执行的命令。
    pub command: Option<ServerCommand>,
    /// 延迟查询时传回的原始对象。
    pub(crate) original: Option<String>,
}

/// 协议操作类别 `kind` 是否是 `base` 或其子类别（`base.xxx`）。
pub fn code_action_kind_within(kind: &str, base: &str) -> bool {
    kind.strip_prefix(base)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
}

impl CodeAction {
    /// 是否仍需解析才能应用。
    pub fn needs_resolve(&self) -> bool {
        self.edit.is_none() && self.command.is_none() && self.original.is_some()
    }

    /// 是否为类别 `kind`（如 `source.fixAll`）或其子类别中可用、带编辑（或可延迟获取编辑）的操作。
    pub fn edits_within(&self, kind: &str, can_resolve: bool) -> bool {
        self.disabled.is_none()
            && self
                .kind
                .as_deref()
                .is_some_and(|k| code_action_kind_within(k, kind))
            && (self.edit.is_some() || (can_resolve && self.needs_resolve()))
    }
}

/// 与服务器协商的语义标记选项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemanticOptions {
    /// 标记类型按服务器声明的顺序排列。
    pub types: Vec<String>,
    /// 修饰属性按服务器声明的顺序排列。
    pub modifiers: Vec<String>,
    /// 是否可以请求全文。
    pub full: bool,
    /// 是否可以请求相对于上次全文的增量。
    pub delta: bool,
    /// 是否可以请求可见范围。
    pub range: bool,
}

/// 服务器的紧凑语义标记数据。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SemanticTokens {
    /// 完整的标记序列。
    Full {
        /// 用于下次增量查询的标识。
        id: Option<String>,
        /// 每条标记占五个协议无符号整数。
        data: Vec<u32>,
    },
    /// 对上次标记序列的修改。
    Delta {
        /// 用于下次增量查询的标识。
        id: Option<String>,
        /// 数组中的修改。
        edits: Vec<SemanticEdit>,
    },
}

/// 对紧凑标记数组的一处替换。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemanticEdit {
    /// 在数组中的起点。
    pub start: usize,
    /// 要删除的元素数。
    pub delete: usize,
    /// 要插入的新元素。
    pub data: Vec<u32>,
}

/// 解码声明的功能及其选项。
pub(super) fn options(caps: Value<'_>, provider: impl Fn(&str) -> bool) -> InteractiveOptions {
    let flag = |value: Value<'_>, key| value.field(key).is_some_and(Value::is_true);
    let strings = |value: Value<'_>, key| {
        value
            .field(key)
            .and_then(|field| list(field, Value::text))
            .unwrap_or_default()
    };
    let action_kinds = caps
        .field("codeActionProvider")
        .map(|v| strings(v, "codeActionKinds"))
        .unwrap_or_default();
    let declares =
        |base| (action_kinds.iter()).any(|kind: &String| code_action_kind_within(kind, base));
    InteractiveOptions {
        formatting: provider("documentFormattingProvider"),
        range_formatting: provider("documentRangeFormattingProvider"),
        symbols: provider("documentSymbolProvider"),
        folding: provider("foldingRangeProvider"),
        rename: provider("renameProvider"),
        prepare_rename: caps
            .field("renameProvider")
            .is_some_and(|v| flag(v, "prepareProvider")),
        highlights: provider("documentHighlightProvider"),
        code_actions: provider("codeActionProvider"),
        fix_all: declares("source.fixAll"),
        organize_imports: declares("source.organizeImports"),
        resolve_action: caps
            .field("codeActionProvider")
            .is_some_and(|v| flag(v, "resolveProvider")),
        execute_command: provider("executeCommandProvider"),
        commands: caps
            .field("executeCommandProvider")
            .map(|v| strings(v, "commands"))
            .unwrap_or_default(),
        signature: caps
            .field("signatureHelpProvider")
            .filter(|v| v.0.starts_with('{'))
            .map(|v| SignatureOptions {
                triggers: strings(v, "triggerCharacters"),
                retriggers: strings(v, "retriggerCharacters"),
            }),
        inlay_hints: caps
            .field("inlayHintProvider")
            .filter(|v| v.is_true() || v.0.starts_with('{'))
            .map(|v| flag(v, "resolveProvider")),
        diagnostic: caps
            .field("diagnosticProvider")
            .filter(|v| v.0.starts_with('{'))
            .map(|v| DiagnosticOptions {
                identifier: v.field("identifier").and_then(Value::text),
                inter_file: flag(v, "interFileDependencies"),
            }),
        type_hierarchy: provider("typeHierarchyProvider"),
        linked_editing: provider("linkedEditingRangeProvider"),
        workspace_symbols: provider("workspaceSymbolProvider"),
        resolve_workspace_symbol: caps
            .field("workspaceSymbolProvider")
            .is_some_and(|v| flag(v, "resolveProvider")),
        semantic: caps.field("semanticTokensProvider").and_then(|v| {
            let legend = v.field("legend")?;
            let enabled = |key| {
                v.field(key)
                    .is_some_and(|v| v.is_true() || v.0.starts_with('{'))
            };
            Some(SemanticOptions {
                types: strings(legend, "tokenTypes"),
                modifiers: strings(legend, "tokenModifiers"),
                full: enabled("full"),
                delta: v.field("full").is_some_and(|full| flag(full, "delta")),
                range: enabled("range"),
            })
        }),
    }
}

/// 解码编辑数组，空值代表无需修改。
pub(crate) fn text_edits(value: Value<'_>) -> Option<Vec<TextEdit>> {
    if value.is_null() {
        Some(Vec::new())
    } else {
        list(value, text_edit)
    }
}

/// 解码统一或逐文档的工作区修改。
pub(crate) fn workspace_edit(value: Value<'_>, windows: bool) -> Option<WorkspaceEdit> {
    if !value.0.starts_with('{') {
        return None;
    }
    let mut documents = Vec::new();
    let mut resource_operations = false;
    if let Some(changes) = value.field("documentChanges").filter(|v| !v.is_null()) {
        for change in changes.array()? {
            let Some(doc) = change.field("textDocument") else {
                resource_operations = true;
                continue;
            };
            documents.push(DocumentEdit {
                uri: crate::server::canonical_uri(&doc.field("uri")?.text()?, windows),
                // 部分服务器（如 gopls）在未跟踪版本或未打开文件上发送 `version: 0`（Go 零值），
                // 而客户端打开文档从 1 开始计数，0 按无版本处理。
                version: doc
                    .field("version")
                    .and_then(Value::number)
                    .filter(|&v| v > 0),
                edits: text_edits(change.field("edits")?)?,
            });
        }
    } else if let Some(changes) = value.field("changes").filter(|v| !v.is_null()) {
        for (uri, edits) in changes.object()? {
            documents.push(DocumentEdit {
                uri: crate::server::canonical_uri(&uri.text()?, windows),
                version: None,
                edits: text_edits(edits)?,
            });
        }
    }
    Some(WorkspaceEdit {
        documents,
        resource_operations,
    })
}

/// 解码可以由服务器执行的命令及其参数。
pub(super) fn command(value: Value<'_>) -> Option<ServerCommand> {
    Some(ServerCommand {
        name: value.field("command")?.text()?,
        arguments: value
            .field("arguments")
            .filter(|v| v.array().is_some())
            .map(|v| v.0.to_owned()),
    })
}

/// 解码包含修改的操作或独立命令。
pub(crate) fn code_action(value: Value<'_>, windows: bool) -> Option<CodeAction> {
    let edit = match value.field("edit") {
        Some(edit) if !edit.is_null() => Some(workspace_edit(edit, windows)?),
        _ => None,
    };
    let command = value.field("command").and_then(|v| {
        if v.0.starts_with('{') {
            command(v)
        } else {
            command(value)
        }
    });
    let original = (edit.is_none() && command.is_none()).then(|| value.0.to_owned());
    Some(CodeAction {
        title: value.field("title")?.text()?,
        kind: value.field("kind").and_then(Value::text),
        preferred: value.field("isPreferred").is_some_and(Value::is_true),
        disabled: value
            .field("disabled")
            .and_then(|v| v.field("reason"))
            .and_then(Value::text),
        edit,
        command,
        original,
    })
}

/// 解码操作数组。空值表示当前没有可用的操作。
pub(crate) fn code_actions(value: Value<'_>, windows: bool) -> Option<Vec<CodeAction>> {
    if value.is_null() {
        Some(Vec::new())
    } else {
        list(value, |v| code_action(v, windows))
    }
}

/// 解码重命名前的范围或默认行为。
pub(crate) fn prepare_rename(value: Value<'_>) -> Option<RenameTarget> {
    if value.field("defaultBehavior").is_some_and(Value::is_true) {
        Some(RenameTarget::Default)
    } else {
        Some(RenameTarget::Range {
            range: range(value.field("range").unwrap_or(value))?,
            placeholder: value.field("placeholder").and_then(Value::text),
        })
    }
}

/// 解码同一符号在文档内的各处出现，只保留范围；空值表示没有出现。
pub(crate) fn highlights(value: Value<'_>) -> Option<Vec<Range>> {
    if value.is_null() {
        Some(Vec::new())
    } else {
        list(value, |item| range(item.field("range")?))
    }
}

/// 解码联动编辑的范围，空值或没有范围表示该处没有联动。
pub(crate) fn linked_ranges(value: Value<'_>) -> Option<LinkedRanges> {
    if value.is_null() {
        return Some(LinkedRanges {
            ranges: Vec::new(),
            word_pattern: None,
        });
    }
    Some(LinkedRanges {
        ranges: list(value.field("ranges")?, range)?,
        word_pattern: value.field("wordPattern").and_then(Value::text),
    })
}

/// 解码签名并把以 UTF-16 表示的参数范围转换为字符串字节范围。
pub(crate) fn signature(value: Value<'_>) -> Option<Signature> {
    let active = value
        .field("activeSignature")
        .and_then(Value::number)
        .unwrap_or(0);
    let item = value.field("signatures")?.array()?.nth(active)?;
    let label = item.field("label")?.text()?;
    let active = item
        .field("activeParameter")
        .or_else(|| value.field("activeParameter"))
        .and_then(Value::number)
        .unwrap_or(0);
    let parameter = item
        .field("parameters")
        .and_then(Value::array)
        .and_then(|mut items| items.nth(active));
    let bytes = parameter.and_then(|p| p.field("label")).and_then(|p| {
        if let Some(text) = p.string() {
            let start = label.find(text.as_ref())?;
            Some(start..start + text.len())
        } else {
            let mut offsets = p.array()?;
            let start = utf16_byte(&label, offsets.next()?.number()?)?;
            let end = utf16_byte(&label, offsets.next()?.number()?)?;
            (start <= end).then_some(start..end)
        }
    });
    Some(Signature {
        label,
        parameter: bytes,
        documentation: parameter
            .and_then(|p| p.field("documentation"))
            .and_then(markup)
            .or_else(|| item.field("documentation").and_then(markup)),
    })
}

/// 返回准确落在字符边界上的 UTF-16 偏移所对应的字节。
fn utf16_byte(text: &str, mut units: usize) -> Option<usize> {
    for (byte, ch) in text.char_indices() {
        if units == 0 {
            return Some(byte);
        }
        units = units.checked_sub(ch.len_utf16())?;
    }
    (units == 0).then_some(text.len())
}

/// 解码带层级的文档符号或扁平的位置信息，扁平的位置信息按范围的包含关系排成层级。
pub(crate) fn symbols(value: Value<'_>) -> Option<Vec<DocumentSymbol>> {
    if value.is_null() {
        return Some(Vec::new());
    }
    let mut flat = false;
    let items = list(value, |item| {
        let location = item.field("location");
        flat |= location.is_some();
        let range = item
            .field("range")
            .or_else(|| location?.field("range"))
            .and_then(range)?;
        Some(DocumentSymbol {
            name: item.field("name")?.text()?,
            kind: item.field("kind")?.number()?,
            range,
            selection: item
                .field("selectionRange")
                .and_then(super::range)
                .unwrap_or(range),
            children: item.field("children").and_then(symbols).unwrap_or_default(),
        })
    })?;
    Some(if flat { nest(items) } else { items })
}

/// 把扁平的符号排成层级，范围落在其他符号范围之内的记为其中最内层者的下级。
fn nest(mut items: Vec<DocumentSymbol>) -> Vec<DocumentSymbol> {
    // 层级会被递归处理，层数不设上限时可能耗尽调用栈。
    const MAX_DEPTH: usize = 64;
    items.sort_by_key(|item| (item.range.start, std::cmp::Reverse(item.range.end)));
    let mut roots = Vec::new();
    let mut open: Vec<DocumentSymbol> = Vec::new();
    let close = |open: &mut Vec<DocumentSymbol>, roots: &mut Vec<DocumentSymbol>| {
        let done = open.pop()?;
        match open.last_mut() {
            Some(parent) => parent.children.push(done),
            None => roots.push(done),
        }
        Some(())
    };
    for item in items {
        while open.last().is_some_and(|parent| {
            item.range.start >= parent.range.end
                || item.range.end > parent.range.end
                || open.len() >= MAX_DEPTH
        }) {
            close(&mut open, &mut roots);
        }
        open.push(item);
    }
    while close(&mut open, &mut roots).is_some() {}
    roots
}

/// 解码折叠范围，无法解码的项略过。
fn folding_ranges(value: Value<'_>) -> Option<Vec<FoldingRange>> {
    if value.is_null() {
        return Some(Vec::new());
    }
    Some(
        value
            .array()?
            .filter_map(|item| {
                Some(FoldingRange {
                    start_line: item.field("startLine")?.number()?,
                    end_line: item.field("endLine")?.number()?,
                })
            })
            .collect(),
    )
}

/// 解码全文、可见范围或增量的整数数组。
pub(crate) fn semantic(value: Value<'_>) -> Option<SemanticTokens> {
    let id = value.field("resultId").and_then(Value::text);
    if let Some(edits) = value.field("edits") {
        Some(SemanticTokens::Delta {
            id,
            edits: list(edits, |edit| {
                Some(SemanticEdit {
                    start: edit.field("start")?.number()?,
                    delete: edit.field("deleteCount")?.number()?,
                    data: edit
                        .field("data")
                        .and_then(|v| list(v, Value::number))
                        .unwrap_or_default(),
                })
            })?,
        })
    } else {
        let data = if value.is_null() {
            Vec::new()
        } else {
            list(value.field("data")?, Value::number)?
        };
        (data.len().is_multiple_of(5)).then_some(SemanticTokens::Full { id, data })
    }
}

/// 格式化选项及所选范围。
#[derive(Debug)]
pub struct Formatting {
    /// 指定范围时只格式化范围内的内容。
    pub range: Option<Range>,
    /// 每个缩进层级的列数。
    pub tab_size: usize,
    /// 是否使用空格缩进。
    pub insert_spaces: bool,
}

/// 签名查询时光标所在的位置和触发条件。
#[derive(Debug)]
pub struct SignatureQuery {
    /// 当前光标位置。
    pub position: Position,
    /// 导致查询的字符。
    pub trigger: Option<char>,
    /// 是否正在更新已经打开的卡片。
    pub retrigger: bool,
}

/// 需要解码为紧凑结果的其他文档请求。
#[derive(Debug)]
pub enum InteractiveRequest {
    /// 格式化文档或选区。
    Format(Formatting),
    /// 读取文档符号。
    Symbols,
    /// 读取文档的折叠范围。
    Folding,
    /// 验证改名位置。
    PrepareRename(Position),
    /// 查找该位置的符号在文档内的各处出现。
    Highlights(Position),
    /// 查询该位置的联动编辑范围，例如成对的标签名。
    LinkedEditing(Position),
    /// 请求修改名称。
    Rename {
        /// 要改名的位置。
        position: Position,
        /// 用户输入的新名称。
        name: String,
    },
    /// 查询此范围内的代码操作。
    Actions {
        /// 光标或选区。
        range: Range,
        /// 适用于查询范围的诊断。
        diagnostics: Vec<Diagnostic>,
        /// 限定返回的操作类别（如 `"source.fixAll"`）；`None` 表示不限定。
        only: Option<&'static str>,
        /// 是否由编辑器自动触发（对应协议 `triggerKind`：假为 1 显式调用，真为 2 自动触发）。
        automatic: bool,
    },
    /// 取得代码操作所需的修改或命令。
    ResolveAction(Box<CodeAction>),
    /// 执行服务器命令。
    Execute(ServerCommand),
    /// 查询调用签名。
    Signature(SignatureQuery),
    /// 读取完整语义标记，可提供前次标识以查询增量。
    SemanticFull(Option<String>),
    /// 读取可见范围内的语义标记。
    SemanticRange(Range),
    /// 经 `workspace/executeCommand` 的 `typescript.tsserverRequest` 执行 tsserver 命令。
    Tsserver(TsserverRequest),
    /// 读取范围内的内联提示。
    InlayHints(Range),
    /// 获取内联提示的说明和位置。
    ResolveInlay(Box<InlayHint>),
    /// 拉取文档的诊断。
    Diagnostics(DiagnosticQuery),
    /// 准备该位置的类型层次结构项（`textDocument/prepareTypeHierarchy`）。
    PrepareTypeHierarchy(Position),
    /// 查询类型层次结构项的父级类型与接口（`typeHierarchy/supertypes`）。
    TypeHierarchySupertypes(TypeHierarchyItem),
    /// 切换 C/C++/Objective-C 头文件与源文件（clangd 扩展 `textDocument/switchSourceHeader`）。
    SwitchSourceHeader,
    /// 按查询文字搜索工作区符号（`workspace/symbol`）。
    WorkspaceSymbols(String),
    /// 获取工作区符号缺少的位置范围（`workspaceSymbol/resolve`）。
    ResolveWorkspaceSymbol(Box<WorkspaceSymbol>),
}

/// 准备得到的类型层次结构项，供后续 `supertypes` 请求原样回传。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeHierarchyItem {
    /// 服务器报告的类型名称。
    pub name: String,
    /// 服务器返回的原始 JSON，用于保留 `data` 等私有字段。
    pub(crate) original: String,
}

/// 其他交互请求的应答。
#[derive(Debug)]
pub enum InteractiveResponse {
    /// 格式化修改。
    Format(Vec<TextEdit>),
    /// 文档符号。
    Symbols(Vec<DocumentSymbol>),
    /// 文档的折叠范围。
    Folding(Vec<FoldingRange>),
    /// 服务器认可的改名位置。
    PrepareRename(Option<RenameTarget>),
    /// 同一符号在文档内各处出现的范围。
    Highlights(Vec<Range>),
    /// 联动编辑的范围。
    LinkedEditing(LinkedRanges),
    /// 重命名带来的工作区修改。
    Rename(Option<WorkspaceEdit>),
    /// 当前可用的操作。
    Actions(Vec<CodeAction>),
    /// 含具体修改的操作。
    ResolvedAction(Box<CodeAction>),
    /// 服务器已应答命令执行请求。
    Executed,
    /// 当前调用签名。
    Signature(Option<Signature>),
    /// 全文标记或增量数组。
    SemanticFull(SemanticTokens),
    /// 可见范围的标记。
    SemanticRange(SemanticTokens),
    /// tsserver 应答中 `body` 的 JSON 原文；没有应答体时为 `None`。
    Tsserver(Option<String>),
    /// 范围内的内联提示，无法解码的项略过。
    InlayHints(Vec<InlayHint>),
    /// 补全了详情的内联提示。
    ResolvedInlay(Box<InlayHint>),
    /// 文档的诊断结果。
    Diagnostics(DiagnosticReport),
    /// 准备得到的类型层次结构项，供后续 `supertypes` 请求回传。
    TypeHierarchyItems(Vec<TypeHierarchyItem>),
    /// 父级类型与接口的位置列表。
    Locations(Vec<Location>),
    /// 对应的头文件或源文件 URI，未找到时为 `None`。
    SwitchSourceHeader(Option<String>),
    /// 工作区符号，无法解码的项略过。
    WorkspaceSymbols(Vec<WorkspaceSymbol>),
    /// 补全了位置范围的工作区符号。
    ResolvedWorkspaceSymbol(Box<WorkspaceSymbol>),
}

/// 服务器发起的请求标识，保留字符串或整数的协议写法。
#[derive(Debug)]
pub struct ServerRequestId(pub(crate) String);

/// 解码交互应答时所需的请求类别。
#[derive(Clone, Copy)]
pub(crate) enum InteractiveKind {
    /// 格式化。
    Format,
    /// 文档符号。
    Symbols,
    /// 折叠范围。
    Folding,
    /// 改名位置。
    PrepareRename,
    /// 符号的各处出现。
    Highlights,
    /// 联动编辑的范围。
    LinkedEditing,
    /// 重命名。
    Rename,
    /// 代码操作列表。
    Actions,
    /// 代码操作详情。
    ResolvedAction,
    /// 命令执行。
    Executed,
    /// 调用签名。
    Signature,
    /// 全文标记。
    SemanticFull,
    /// 范围标记。
    SemanticRange,
    /// tsserver 命令的应答。
    Tsserver,
    /// 内联提示列表。
    InlayHints,
    /// 内联提示详情。
    ResolvedInlay,
    /// 文档诊断。
    Diagnostics,
    /// 准备类型层次结构。
    PrepareTypeHierarchy,
    /// 查询父级类型。
    TypeHierarchySupertypes,
    /// 切换头文件与源文件。
    SwitchSourceHeader,
    /// 工作区符号列表。
    WorkspaceSymbols,
    /// 工作区符号详情。
    ResolvedWorkspaceSymbol,
}

impl InteractiveRequest {
    /// 返回对应的解码类别。
    pub(crate) fn kind(&self) -> InteractiveKind {
        use InteractiveKind as K;
        match self {
            Self::Format(_) => K::Format,
            Self::Symbols => K::Symbols,
            Self::Folding => K::Folding,
            Self::PrepareRename(_) => K::PrepareRename,
            Self::Highlights(_) => K::Highlights,
            Self::LinkedEditing(_) => K::LinkedEditing,
            Self::Rename { .. } => K::Rename,
            Self::Actions { .. } => K::Actions,
            Self::ResolveAction(_) => K::ResolvedAction,
            Self::Execute(_) => K::Executed,
            Self::Signature(_) => K::Signature,
            Self::SemanticFull(_) => K::SemanticFull,
            Self::SemanticRange(_) => K::SemanticRange,
            Self::Tsserver(_) => K::Tsserver,
            Self::InlayHints(_) => K::InlayHints,
            Self::ResolveInlay(_) => K::ResolvedInlay,
            Self::Diagnostics(_) => K::Diagnostics,
            Self::PrepareTypeHierarchy(_) => K::PrepareTypeHierarchy,
            Self::TypeHierarchySupertypes(_) => K::TypeHierarchySupertypes,
            Self::SwitchSourceHeader => K::SwitchSourceHeader,
            Self::WorkspaceSymbols(_) => K::WorkspaceSymbols,
            Self::ResolveWorkspaceSymbol(_) => K::ResolvedWorkspaceSymbol,
        }
    }

    /// 判断服务器是否声明了这项能力。
    pub(crate) fn supported(&self, caps: &InteractiveOptions) -> bool {
        match self {
            Self::Format(options) if options.range.is_some() => caps.range_formatting,
            Self::Format(_) => caps.formatting,
            Self::Symbols => caps.symbols,
            Self::Folding => caps.folding,
            Self::PrepareRename(_) => caps.prepare_rename,
            Self::Highlights(_) => caps.highlights,
            Self::LinkedEditing(_) => caps.linked_editing,
            Self::Rename { .. } => caps.rename,
            Self::Actions {
                only: Some(kind), ..
            } => caps.offers_action(kind),
            Self::Actions { .. } => caps.code_actions,
            Self::ResolveAction(action) => caps.resolve_action && action.original.is_some(),
            Self::Execute(_) => caps.execute_command,
            Self::Signature(_) => caps.signature.is_some(),
            Self::SemanticFull(id) => caps
                .semantic
                .as_ref()
                .is_some_and(|options| options.full && (id.is_none() || options.delta)),
            Self::SemanticRange(_) => caps.semantic.as_ref().is_some_and(|options| options.range),
            Self::Tsserver(_) => caps.execute_command,
            Self::InlayHints(_) => caps.inlay_hints.is_some(),
            Self::ResolveInlay(hint) => caps.inlay_hints == Some(true) && hint.resolvable(),
            Self::Diagnostics(_) => caps.diagnostic.is_some(),
            Self::PrepareTypeHierarchy(_) | Self::TypeHierarchySupertypes(_) => caps.type_hierarchy,
            Self::SwitchSourceHeader => true,
            Self::WorkspaceSymbols(_) => caps.workspace_symbols,
            Self::ResolveWorkspaceSymbol(symbol) => {
                caps.resolve_workspace_symbol && symbol.resolvable()
            }
        }
    }
}

/// 按原请求类别解析交互应答。
pub(crate) fn interactive_response(
    value: Value<'_>,
    kind: InteractiveKind,
    windows: bool,
) -> Option<InteractiveResponse> {
    use InteractiveKind as K;
    use InteractiveResponse as R;
    Some(match kind {
        K::Format => R::Format(text_edits(value)?),
        K::Symbols => R::Symbols(symbols(value)?),
        K::Folding => R::Folding(folding_ranges(value)?),
        K::PrepareRename if value.is_null() => R::PrepareRename(None),
        K::PrepareRename => R::PrepareRename(Some(prepare_rename(value)?)),
        K::Highlights => R::Highlights(highlights(value)?),
        K::LinkedEditing => R::LinkedEditing(linked_ranges(value)?),
        K::Rename if value.is_null() => R::Rename(None),
        K::Rename => R::Rename(Some(workspace_edit(value, windows)?)),
        K::Actions => R::Actions(code_actions(value, windows)?),
        K::ResolvedAction => R::ResolvedAction(Box::new(code_action(value, windows)?)),
        K::Executed => R::Executed,
        K::Signature => R::Signature(signature(value)),
        K::SemanticFull => R::SemanticFull(semantic(value)?),
        K::SemanticRange => R::SemanticRange(semantic(value)?),
        K::Tsserver => R::Tsserver(value.field("body").map(|body| body.0.to_owned())),
        K::InlayHints if value.is_null() => R::InlayHints(Vec::new()),
        K::InlayHints => R::InlayHints(value.array()?.filter_map(inlay_hint).collect()),
        K::ResolvedInlay => R::ResolvedInlay(Box::new(inlay_hint(value)?)),
        K::Diagnostics => R::Diagnostics(report(value)?),
        K::PrepareTypeHierarchy => R::TypeHierarchyItems(type_hierarchy_items(value)?),
        K::TypeHierarchySupertypes => R::Locations(type_hierarchy_locations(value)?),
        K::SwitchSourceHeader if value.is_null() => R::SwitchSourceHeader(None),
        K::SwitchSourceHeader => R::SwitchSourceHeader(
            value
                .text()
                .filter(|uri| !uri.is_empty())
                .map(|uri| crate::server::canonical_uri(&uri, windows)),
        ),
        K::WorkspaceSymbols => R::WorkspaceSymbols(workspace_symbols(value)?),
        K::ResolvedWorkspaceSymbol => {
            R::ResolvedWorkspaceSymbol(Box::new(workspace_symbol(value)?))
        }
    })
}

/// 解码 `workspace/symbol` 的结果，位置信息和只带文档的工作区符号都接受。
fn workspace_symbols(value: Value<'_>) -> Option<Vec<WorkspaceSymbol>> {
    if value.is_null() {
        return Some(Vec::new());
    }
    Some(value.array()?.filter_map(workspace_symbol).collect())
}

/// 解码一个工作区符号。没有范围的符号保留原文，供获取详情。
fn workspace_symbol(value: Value<'_>) -> Option<WorkspaceSymbol> {
    let location = value.field("location")?;
    let span = location.field("range").and_then(range);
    Some(WorkspaceSymbol {
        name: value.field("name")?.text()?,
        kind: value.field("kind")?.number()?,
        container: (value.field("containerName").and_then(Value::text))
            .filter(|name| !name.is_empty()),
        uri: location.field("uri")?.text()?,
        range: span,
        original: span.is_none().then(|| value.0.to_owned()),
    })
}

/// 解码 `textDocument/prepareTypeHierarchy` 的结果，保留每个项的原始 JSON 以便后续回传。
fn type_hierarchy_items(value: Value<'_>) -> Option<Vec<TypeHierarchyItem>> {
    if value.is_null() {
        return Some(Vec::new());
    }
    Some(
        value
            .array()?
            .filter(|item| item.0.starts_with('{'))
            .map(|item| TypeHierarchyItem {
                name: item.field("name").and_then(Value::text).unwrap_or_default(),
                original: item.0.to_owned(),
            })
            .collect(),
    )
}

/// 解码 `typeHierarchy/supertypes` 返回的类型项为跳转位置。
fn type_hierarchy_locations(value: Value<'_>) -> Option<Vec<Location>> {
    if value.is_null() {
        return Some(Vec::new());
    }
    Some(
        value
            .array()?
            .filter_map(|item| {
                let uri = item.field("uri")?.text()?;
                let span = range(item.field("range")?)?;
                let selection = item.field("selectionRange").and_then(range).unwrap_or(span);
                Some(Location {
                    uri,
                    range: span,
                    selection,
                    origin: None,
                })
            })
            .collect(),
    )
}

/// 解码文档诊断结果。`relatedDocuments` 不解码：客户端没有声明支持。
fn report(value: Value<'_>) -> Option<DiagnosticReport> {
    let result_id = value.field("resultId").and_then(Value::text);
    match value.field("kind")?.string()?.as_ref() {
        "full" => Some(DiagnosticReport::Full {
            result_id,
            items: list(value.field("items")?, diagnostic)?,
        }),
        "unchanged" => Some(DiagnosticReport::Unchanged {
            result_id: result_id?,
        }),
        _ => None,
    }
}

/// 解码一个内联提示；标签为空或无法解码时返回 `None`。带 `data` 的提示保留原文，供获取详情。
pub(crate) fn inlay_hint(value: Value<'_>) -> Option<InlayHint> {
    let label = value.field("label")?;
    let label = match label.text() {
        Some(text) => vec![InlayLabel {
            value: text,
            tooltip: None,
            location: None,
        }],
        None => list(label, |part| {
            Some(InlayLabel {
                value: part.field("value")?.text()?,
                tooltip: part.field("tooltip").and_then(super::markup),
                location: part.field("location").and_then(super::location),
            })
        })?,
    };
    if label.iter().all(|part| part.value.is_empty()) {
        return None;
    }
    let flag = |key| value.field(key).is_some_and(Value::is_true);
    Some(InlayHint {
        position: super::position(value.field("position")?)?,
        label,
        kind: match value.field("kind").and_then(Value::number::<u32>) {
            Some(1) => Some(InlayKind::Type),
            Some(2) => Some(InlayKind::Parameter),
            _ => None,
        },
        padding_left: flag("paddingLeft"),
        padding_right: flag("paddingRight"),
        tooltip: value.field("tooltip").and_then(super::markup),
        text_edits: value
            .field("textEdits")
            .and_then(text_edits)
            .unwrap_or_default(),
        original: value.field("data").map(|_| value.0.to_owned()),
    })
}

/// 解析 `tsserver/request` 通知的参数 `[序号, 命令, 参数]`；早期版本把三者再包在一个数组中。
pub(crate) fn tsserver_request(params: Value<'_>) -> Option<TsserverRequest> {
    let mut items = params.array()?;
    let first = items.next()?;
    if first.0.starts_with('[') {
        let request = tsserver_request(first)?;
        return Some(TsserverRequest {
            nested: true,
            ..request
        });
    }
    let command = items.next()?.text()?;
    let args = items.next().map_or("null", |args| args.0);
    (first.0.starts_with('"') || first.number::<f64>().is_some()).then(|| TsserverRequest {
        id: first.0.to_owned(),
        command,
        args: args.to_owned(),
        nested: false,
    })
}

#[cfg(test)]
mod tests;
