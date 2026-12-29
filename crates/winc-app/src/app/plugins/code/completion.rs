//! 代码插件参与补全列表：`winc/completion` 请求的发出，以及应答的解读。
//!
//! 请求发出前先把文档的修改同步给插件，插件只收到它已持有版本的文档的请求。应答按请求时的
//! 文本换算位置，列表的合并与显示见 `lsp::completion::plugin`。

use std::ops::Range;
use std::time::Duration;

use ropey::Rope;
use winc_editor::{Document, DocumentId};
use winc_lsp::{CompletionEdit, CompletionItem, CompletionTrigger};

use super::editor::{offset, point};
use super::messages::{MAX_INTEGER, clip, integer, position};
use super::*;
use winc_i18n::t;

/// 一次应答中最多采用的候选数。
pub(in crate::app) const MAX_ITEMS: usize = 500;
/// 转换模式下发给插件的服务器候选数上限，其余候选不经插件处理。
pub(in crate::app) const MAX_SENT: usize = 2000;
/// 应答正文的字节数上限（256 KiB），超过时不解析。
pub(in crate::app) const MAX_REPLY: usize = 256 << 10;
/// 一个候选的 `additionalEdits` 的项数上限。
pub(in crate::app) const MAX_EDITS: usize = 16;
/// 一个候选的 `additionalEdits` 累计最多删除的字符数。
const MAX_ADDITIONAL_DELETE: usize = 256;
/// 一个候选的 `additionalEdits` 累计最多插入的字节数。
const MAX_ADDITIONAL_BYTES: usize = 4096;
/// 候选 `insertText` 或 `documentation` 的字节数上限。
const MAX_INSERT_BYTES: usize = 16 << 10;
/// 插件应答补全请求的时限。
pub(in crate::app) const TIMEOUT: Duration = Duration::from_millis(1000);
/// 转换模式下插件应答的时限。
pub(in crate::app) const TRANSFORM_TIMEOUT: Duration = Duration::from_millis(300);
/// 协议中候选类别编号的上限（`CompletionItemKind.TypeParameter`）。
const MAX_KIND: u64 = 25;
/// 请求的方法名。
const METHOD: &str = "winc/completion";

/// 参与当前文档补全的插件。
pub(in crate::app) struct Provider {
    /// 插件标识。
    pub(in crate::app) name: String,
    /// 插件是否同时处理语言服务器的候选。
    pub(in crate::app) transform: bool,
}

/// 发给插件的补全请求。
pub(in crate::app) struct Ask<'a> {
    /// 文档标识。
    pub(in crate::app) document: DocumentId,
    /// 请求所依据的文档版本。
    pub(in crate::app) revision: u64,
    /// 该版本的全文。
    pub(in crate::app) text: &'a Rope,
    /// 光标的字符位置。
    pub(in crate::app) head: usize,
    /// 触发方式。
    pub(in crate::app) trigger: &'a CompletionTrigger,
    /// 转换模式下语言服务器的候选，其余模式为 `None`。
    pub(in crate::app) items: Option<&'a [CompletionItem]>,
}

/// 插件应答中的一个候选，范围已换算为请求时全文中的字符范围。
#[derive(Debug, Clone, PartialEq)]
pub(in crate::app) struct Entry {
    /// 候选名称。
    pub(in crate::app) label: String,
    /// 协议中的候选类别。
    pub(in crate::app) kind: Option<u32>,
    /// 简短说明。
    pub(in crate::app) detail: Option<String>,
    /// Markdown 格式的详细说明。
    pub(in crate::app) documentation: Option<String>,
    /// 筛选文字。
    pub(in crate::app) filter_text: Option<String>,
    /// 排序文字。
    pub(in crate::app) sort_text: Option<String>,
    /// 插入的文字。
    pub(in crate::app) insert_text: Option<String>,
    /// 插入的文字是否为代码片段语法。
    pub(in crate::app) snippet: bool,
    /// 被替换的范围，没有时替换光标所在的词。
    pub(in crate::app) range: Option<Range<usize>>,
    /// 一并应用的其他修改，互不重叠。
    pub(in crate::app) additional: Vec<(Range<usize>, String)>,
}

/// 插件对补全请求的应答。
#[derive(Debug, Default)]
pub(in crate::app) struct Reply {
    /// 插件自己的候选。
    pub(in crate::app) items: Vec<Entry>,
    /// 保留的服务器候选的序号，没有时保留全部。
    pub(in crate::app) keep: Option<Vec<usize>>,
    /// 插件是否还可以返回更多候选。
    pub(in crate::app) incomplete: bool,
}

/// 解读后的应答及被略去的候选。
#[derive(Debug, Default)]
pub(in crate::app) struct Parsed {
    /// 有效的部分。
    pub(in crate::app) reply: Reply,
    /// 因无效而略去的候选数。
    pub(in crate::app) invalid: usize,
    /// 第一个无效候选中有问题的字段。
    pub(in crate::app) field: Option<&'static str>,
    /// 因超过 [`MAX_ITEMS`] 而略去的候选数。
    pub(in crate::app) excess: usize,
}

/// 光标处的词在请求时全文中的范围。
type Word = Range<usize>;

/// 解读插件的应答正文 `body`。`text` 是请求时的全文，`head` 是光标的字符位置，`word` 是候选
/// 没有写出范围时被替换的词。无法使用时返回写入输出记录的原因。
pub(in crate::app) fn parse_reply(
    body: &str,
    text: &Rope,
    (head, word): (usize, Word),
) -> Result<Parsed, String> {
    let bad = || t!("plugin-log-code-completion-bad-reply").to_owned();
    if body.len() > MAX_REPLY {
        return Err(bad());
    }
    let message = Json::parse(body).ok_or_else(bad)?;
    if let Some(error) = message.get("error") {
        let reason = error.get("message").and_then(Json::as_str).unwrap_or("");
        return Err(clip(reason, messages::MAX_TEXT));
    }
    let result = match message.get("result") {
        None | Some(Json::Null) => return Ok(Parsed::default()),
        Some(result @ Json::Object(_)) => result,
        Some(_) => return Err(bad()),
    };
    let items = match result.get("items") {
        None | Some(Json::Null) => &[],
        Some(Json::Array(items)) => items.as_slice(),
        Some(_) => return Err(bad()),
    };
    let keep = match result.get("keep") {
        None | Some(Json::Null) => None,
        Some(Json::Array(list)) => Some(
            (list.iter())
                .map(|index| integer(Some(index), 0.0, MAX_INTEGER).map(|n| n as usize))
                .collect::<Option<Vec<_>>>()
                .ok_or_else(bad)?,
        ),
        Some(_) => return Err(bad()),
    };
    let incomplete = result.get("isIncomplete").and_then(Json::as_bool) == Some(true);
    let mut parsed = Parsed {
        reply: Reply {
            items: Vec::new(),
            keep,
            incomplete,
        },
        invalid: 0,
        field: None,
        excess: items.len().saturating_sub(MAX_ITEMS),
    };
    for item in items.iter().take(MAX_ITEMS) {
        match entry(item, text, (head, &word)) {
            Ok(entry) => parsed.reply.items.push(entry),
            Err(field) => {
                parsed.invalid += 1;
                parsed.field.get_or_insert(field);
            }
        }
    }
    Ok(parsed)
}

/// 读取一个候选，无效时返回有问题的字段名。
fn entry(item: &Json, text: &Rope, (head, word): (usize, &Word)) -> Result<Entry, &'static str> {
    let label = (item.get("label").and_then(Json::as_str))
        .map(|raw| messages::plain(raw, 256, false))
        .filter(|label| !label.trim().is_empty())
        .ok_or("label")?;
    let kind = match item.get("kind") {
        None | Some(Json::Null) => None,
        kind => Some(integer(kind, 1.0, MAX_KIND as f64).ok_or("kind")? as u32),
    };
    let snippet = match item.get("snippet") {
        None | Some(Json::Null) => false,
        Some(Json::Bool(snippet)) => *snippet,
        Some(_) => return Err("snippet"),
    };
    let range = match item.get("range") {
        None | Some(Json::Null) => None,
        Some(value) => {
            let range = range_in(value, text).ok_or("range")?;
            let line = |at| text.char_to_line(at);
            if range.start > head || range.end < head || line(range.start) != line(range.end) {
                return Err("range");
            }
            Some(range)
        }
    };
    let additional = additional_edits(item.get("additionalEdits"), text)
        .filter(|edits| no_overlap(edits, range.as_ref().unwrap_or(word)))
        .ok_or("additionalEdits")?;
    let documentation = optional_text(item, "documentation")?;
    if documentation
        .as_ref()
        .is_some_and(|text| text.len() > MAX_INSERT_BYTES)
    {
        return Err("documentation");
    }
    let insert_text = optional_text(item, "insertText")?;
    if insert_text
        .as_ref()
        .is_some_and(|text| text.len() > MAX_INSERT_BYTES)
    {
        return Err("insertText");
    }
    Ok(Entry {
        label,
        kind,
        detail: optional_text(item, "detail")?.map(|s| messages::plain(&s, 256, false)),
        documentation,
        filter_text: optional_text(item, "filterText")?,
        sort_text: optional_text(item, "sortText")?,
        insert_text,
        snippet,
        range,
        additional,
    })
}

/// 读取可选的文字字段 `key`，类型不对时返回字段名。
fn optional_text(item: &Json, key: &'static str) -> Result<Option<String>, &'static str> {
    match item.get(key) {
        None | Some(Json::Null) => Ok(None),
        Some(Json::String(text)) => Ok(Some(text.clone())),
        Some(_) => Err(key),
    }
}

/// 读取 `{start, end}` 表示的范围，两端须在全文之内且起点不在终点之后。
fn range_in(value: &Json, text: &Rope) -> Option<Range<usize>> {
    let start = offset(text, position(value.get("start"))?)?;
    let end = offset(text, position(value.get("end"))?)?;
    (start <= end).then_some(start..end)
}

/// 读取 `additionalEdits`：没有时为空。不是 `{range, text}` 的数组、超过数量或体量上限、
/// 包含跨行删除或 NUL 字符时为 `None`。
fn additional_edits(value: Option<&Json>, text: &Rope) -> Option<Vec<(Range<usize>, String)>> {
    let list = match value {
        None | Some(Json::Null) => return Some(Vec::new()),
        Some(Json::Array(list)) if list.len() <= MAX_EDITS => list,
        Some(_) => return None,
    };
    let mut deleted = 0usize;
    let mut inserted = 0usize;
    (list.iter())
        .map(|edit| {
            let range = range_in(edit.get("range")?, text)?;
            if text.char_to_line(range.start) != text.char_to_line(range.end) {
                return None;
            }
            deleted = deleted.checked_add(range.end - range.start)?;
            if deleted > MAX_ADDITIONAL_DELETE {
                return None;
            }
            let edit_text = edit.get("text")?.as_str()?;
            if edit_text.contains('\0') {
                return None;
            }
            inserted = inserted.checked_add(edit_text.len())?;
            if inserted > MAX_ADDITIONAL_BYTES {
                return None;
            }
            Some((range, edit_text.to_owned()))
        })
        .collect()
}

/// 各项修改与主范围 `main` 是否互不重叠，端点相接和同一位置的多次插入不算重叠。
fn no_overlap(edits: &[(Range<usize>, String)], main: &Range<usize>) -> bool {
    let mut ranges: Vec<&Range<usize>> = edits.iter().map(|(range, _)| range).collect();
    ranges.push(main);
    ranges.sort_by_key(|range| (range.start, range.end));
    ranges.windows(2).all(|pair| pair[1].start >= pair[0].end)
}

/// 候选 `item` 作为转换模式下发给插件的一项。
fn brief(item: &CompletionItem) -> Json {
    let text = |value: &Option<String>| value.clone().map_or(Json::Null, Json::String);
    let inserted = (item.insert_text.clone()).or_else(|| match &item.text_edit {
        Some(CompletionEdit::Replace(edit)) => Some(edit.new_text.clone()),
        Some(CompletionEdit::InsertReplace { new_text, .. }) => Some(new_text.clone()),
        None => None,
    });
    let mut fields = vec![("label", Json::String(item.label.clone()))];
    if let Some(kind) = item.kind {
        fields.push(("kind", Json::Number(f64::from(kind))));
    }
    for (key, value) in [
        ("detail", &item.detail),
        ("filterText", &item.filter_text),
        ("sortText", &item.sort_text),
        ("insertText", &inserted),
    ] {
        if value.is_some() {
            fields.push((key, text(value)));
        }
    }
    Json::object(fields)
}

impl App {
    /// 插件 `name` 的进程是否正在运行、跟踪着文档 `doc`，且文档已附着到本次启动。
    fn completion_tracks(&self, name: &str, doc: &Document) -> bool {
        (self.plugins.as_ref())
            .and_then(|plugins| plugins.code.running.get(name))
            .is_some_and(|process| {
                process.running()
                    && process.followed.contains_key(&doc.id)
                    && doc.plugin_attached(process.generation)
            })
    }

    /// 对文档 `doc` 提供补全、且正在跟踪它的插件，按插件标识排序。
    pub(in crate::app) fn code_completion_providers(&self, doc: &Document) -> Vec<Provider> {
        let Some(plugins) = self.plugins.as_ref() else {
            return Vec::new();
        };
        let language = doc.highlighter.language().id;
        let mut found: Vec<Provider> = (plugins.active.code.iter())
            .filter_map(|(name, spec)| {
                let completion = spec.completes(language)?;
                self.completion_tracks(name, doc).then(|| Provider {
                    name: name.clone(),
                    transform: completion.transform,
                })
            })
            .collect();
        found.sort_by(|a, b| a.name.cmp(&b.name));
        found
    }

    /// 是否有补全插件正在跟踪文档 `doc`：只声明了补全、进程没有运行的插件不算。
    pub(in crate::app) fn code_completion_declared(&self, doc: &Document) -> bool {
        let language = doc.highlighter.language().id;
        (self.plugins.as_ref()).is_some_and(|plugins| {
            (plugins.active.code.iter()).any(|(name, spec)| {
                spec.completes(language).is_some() && self.completion_tracks(name, doc)
            })
        })
    }

    /// 输入字符 `typed` 是否是某个正在跟踪文档 `doc` 的补全插件声明的触发字符。
    pub(in crate::app) fn code_completion_trigger(&self, doc: &Document, typed: &str) -> bool {
        let language = doc.highlighter.language().id;
        (self.plugins.as_ref()).is_some_and(|plugins| {
            (plugins.active.code.iter()).any(|(name, spec)| {
                let triggers = spec.completes(language).is_some_and(|completion| {
                    completion
                        .trigger_characters
                        .iter()
                        .any(|each| each == typed)
                });
                triggers && self.completion_tracks(name, doc)
            })
        })
    }

    /// 向插件 `plugin` 发出补全请求 `ask`，返回插件进程的启动序号和请求序号。插件没有持有文档
    /// 的这一版本或无法接收时返回 `None`。
    pub(in crate::app) fn code_completion_ask(
        &mut self,
        plugin: &str,
        ask: &Ask<'_>,
    ) -> Option<(u64, u64)> {
        let running = (self.plugins.as_ref()).and_then(|p| p.code.running.get(plugin));
        let process = running.filter(|p| p.running())?;
        let generation = process.generation;
        let already_at_revision = (process.followed.get(&ask.document))
            .and_then(|followed| followed.sent.back())
            .is_some_and(|&(sent, _)| sent == ask.revision)
            && (self.editor.document(ask.document))
                .is_some_and(|doc| doc.plugin_attached(generation));
        if !already_at_revision
            && !matches!(
                self.code_flush_document(plugin, ask.document, ask.revision, &mut None),
                super::documents::Flush::Ready
            )
        {
            return None;
        }
        let spec = (self.plugins.as_ref())
            .and_then(|p| p.active.code.get(plugin))
            .and_then(|spec| spec.completion.as_ref())?;
        let (trigger, character) = match ask.trigger {
            CompletionTrigger::Character(typed) if spec.trigger_characters.contains(typed) => {
                ("character", Some(typed))
            }
            CompletionTrigger::Incomplete => ("incomplete", None),
            _ => ("invoked", None),
        };
        let mut fields = vec![
            ("document", Json::Number(ask.document.0 as f64)),
            ("revision", Json::Number(ask.revision as f64)),
            ("position", point(ask.text, ask.head)),
            ("trigger", Json::String(trigger.to_owned())),
        ];
        if let Some(typed) = character {
            fields.push(("character", Json::String(typed.clone())));
        }
        if let Some(items) = ask.items {
            let sent = items.iter().take(MAX_SENT).map(brief).collect();
            fields.push(("items", Json::Array(sent)));
        }
        let params = Json::object(fields);
        let process = (self.plugins.as_mut()).and_then(|p| p.code.running.get_mut(plugin))?;
        process.tokens += 1;
        let token = process.tokens;
        let body = messages::request(Json::Number(token as f64), METHOD, params);
        process
            .send(body, Instant::now())
            .then_some((generation, token))
    }

    /// 取消向插件 `plugin` 发出的请求 `call`（进程的启动序号与请求序号）。进程已重新启动或
    /// 退出时不做什么。
    pub(in crate::app) fn code_completion_cancel(&mut self, plugin: &str, call: (u64, u64)) {
        if self.code_process_live(plugin, call.0) {
            let params = Json::object([("id", Json::Number(call.1 as f64))]);
            self.code_send(plugin, "$/cancelRequest", params);
        }
    }

    /// 在插件 `plugin` 的输出记录中写入补全请求超时的一行。
    pub(in crate::app) fn code_completion_timed_out(&mut self, plugin: &str) {
        let line = t!("plugin-log-code-completion-timeout");
        self.code_log(plugin, line);
    }

    /// 插件 `plugin` 以 `body` 应答了请求 `id`，正文过大时为 `None`。请求是等待中的补全请求
    /// 时把解读的结果交给补全列表并返回真。
    pub(super) fn code_completion_reply(
        &mut self,
        plugin: &str,
        id: u64,
        body: Option<&str>,
    ) -> bool {
        let running = (self.plugins.as_ref()).and_then(|p| p.code.running.get(plugin));
        let Some(call) = running.map(|process| (process.generation, id)) else {
            return false;
        };
        let Some((text, head, word)) = self.lsp_completion_waiting(plugin, call) else {
            return false;
        };
        let outcome = match body {
            Some(body) => parse_reply(body, &text, (head, word)),
            None => Err(t!("plugin-log-code-completion-too-large").to_owned()),
        };
        match &outcome {
            Err(reason) => {
                let line = t!(
                    "plugin-log-code-request-failed",
                    method = METHOD,
                    reason = reason.as_str()
                );
                self.code_log(plugin, &line);
            }
            Ok(parsed) => {
                if let Some(field) = parsed.field {
                    let line = t!(
                        "plugin-log-code-completion-invalid",
                        count = parsed.invalid,
                        field = field
                    );
                    self.code_log(plugin, &line);
                }
                if parsed.excess > 0 {
                    let line = t!(
                        "plugin-log-code-completion-excess",
                        count = parsed.excess,
                        limit = MAX_ITEMS
                    );
                    self.code_log(plugin, &line);
                }
            }
        }
        self.lsp_completion_offered(plugin, call, outcome.map(|parsed| parsed.reply));
        true
    }
}
