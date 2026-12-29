//! 代码插件读取和修改文本文档的请求：`winc/getEditor` 与 `winc/applyEdit`。设置选区的
//! `winc/setSelection` 见 `selection` 模块。
//!
//! 读取和修改的文字以 [`PLUGIN_TEXT_LIMIT`] 为上限。

use std::borrow::Cow;
use std::ops::Range;

use winc_core::edit::{Change, EditKind, Transaction};
use winc_editor::shell::PLUGIN_TEXT_LIMIT;
use winc_editor::snippet::Snippet;
use winc_editor::{Content, Document, DocumentId};

use super::messages::{self, EditRequest, Position, Reason, Request};
use super::place::file_fields;
use super::*;

/// 文档超过 [`PLUGIN_TEXT_LIMIT`] 时返回的错误码。
const DOCUMENT_TOO_LARGE: i32 = -32001;
/// 文档已关闭、版本号不符或处于临时状态时返回的错误码。
pub(super) const DOCUMENT_CHANGED: i32 = -32002;
/// 文档只读时返回的错误码。
pub(super) const READ_ONLY: i32 = -32003;
/// 没有可用的用户操作时返回的错误码。
pub(super) const NO_INTERACTION: i32 = -32004;

/// 构造“没有可用的用户操作”的错误响应。
pub(super) fn no_interaction(method: &'static str) -> (i32, String) {
    (NO_INTERACTION, Reason::NoInteraction(method).text())
}

impl App {
    /// 核对插件 `plugin` 的一次性用户操作授权，缺失时返回 [`NO_INTERACTION`] 错误。
    pub(super) fn code_require_interaction(
        &mut self,
        plugin: &str,
        method: &'static str,
        received: Instant,
    ) -> Result<(), (i32, String)> {
        if self.code_allowed(plugin, method, received) {
            Ok(())
        } else {
            Err(no_interaction(method))
        }
    }
}

/// 请求失败的原因。
pub(super) enum Failure {
    /// 参数有误。
    Params(Reason),
    /// 文档超过 [`PLUGIN_TEXT_LIMIT`]。
    TooLarge,
    /// 文档已关闭、版本号不符或处于临时状态。
    Changed,
    /// 文档只读，值为原因。
    ReadOnly(&'static str),
    /// 文档位于 `.git` 目录内。
    InGitFolder(String),
    /// 插件没有获准所需的权限。
    Denied,
    /// 没有可用的用户操作。
    NoInteraction,
    /// 代码片段修改的文档不是当前标签，或以大文件模式打开。
    SnippetTarget,
    /// 页面不可见或不再是最近操作的目标。
    PageDenied,
    /// 输入法仍在组字。
    Composing,
    /// 同类请求已达到同时进行的上限。
    Busy,
}

impl Failure {
    /// 应答中的错误码。
    pub(super) fn code(&self) -> i32 {
        match self {
            Self::Params(_) => messages::INVALID_PARAMS,
            Self::TooLarge => DOCUMENT_TOO_LARGE,
            Self::Changed | Self::SnippetTarget => DOCUMENT_CHANGED,
            Self::ReadOnly(_) => READ_ONLY,
            Self::InGitFolder(_) | Self::Denied => host::DENIED,
            Self::NoInteraction => NO_INTERACTION,
            Self::PageDenied => host::DENIED,
            Self::Composing => -32011,
            Self::Busy => host::BUSY,
        }
    }

    /// 写入输出记录和应答的说明。
    pub(super) fn text(&self) -> String {
        match self {
            Self::Params(reason) => reason.text(),
            Self::TooLarge => t!("plugin-log-code-document-too-large").to_owned(),
            Self::Changed => t!("plugin-log-code-document-changed").to_owned(),
            Self::ReadOnly(reason) => (*reason).to_owned(),
            Self::InGitFolder(target) => {
                t!("plugin-log-code-in-git-folder", target = target.as_str())
            }
            Self::Denied => host::denied().1,
            Self::PageDenied => t!("plugin-page-navigation-denied").to_owned(),
            Self::Composing => t!("plugin-page-navigation-composing").to_owned(),
            Self::NoInteraction => t!("plugin-log-code-edit-no-interaction").to_owned(),
            Self::SnippetTarget => t!("plugin-log-code-edit-snippet-target").to_owned(),
            Self::Busy => t!("plugin-log-code-busy", count = language::MAX_CALLS),
        }
    }
}

/// 文档 `doc` 是否为用户当作文本编辑的文档：能编辑文本（不是插件页面等阅读标签、终端、
/// 差异、日志、图片或十六进制视图），不是输出标签，且文本已经读入。
pub(super) fn text_document(doc: &Document) -> bool {
    doc.edits_text() && doc.title.is_none() && doc.holds_file_text()
}

/// 插件收到的文档 `doc` 的说明：标识、版本、名称、本机路径与远端位置（见 [`file_fields`]）、
/// 语言、是否只读、是否有未保存的修改。
pub(super) fn describe(doc: &Document) -> BTreeMap<String, Json> {
    let (path, remote) = file_fields(doc.path.as_deref());
    let fields = [
        ("document", Json::Number(doc.id.0 as f64)),
        ("revision", Json::Number(doc.revision as f64)),
        ("name", Json::String(doc.name().into_owned())),
        ("path", path),
        ("remote", remote),
        (
            "language",
            Json::String(doc.highlighter.language().id.to_owned()),
        ),
        ("readOnly", Json::Bool(doc.readonly_reason().is_some())),
        ("modified", Json::Bool(doc.is_dirty())),
    ];
    fields.map(|(key, value)| (key.to_owned(), value)).into()
}

/// 返回整数 `n` 对应的 JSON 数。
fn number(n: usize) -> Json {
    Json::Number(n as f64)
}

/// 返回文本 `text` 中字符位置 `pos` 对应的 JSON 位置，行号和列号从 1 起。
pub(in crate::app::plugins) fn point(text: &impl Lines, pos: usize) -> Json {
    let line = text.line_of(pos);
    Json::object([
        ("line", number(line + 1)),
        ("column", number(pos - text.line_start(line) + 1)),
    ])
}

/// 返回文本 `text` 中位置 `at` 对应的字符位置，位置在文本之外时为 `None`。
pub(super) fn offset(text: &impl Lines, at: Position) -> Option<usize> {
    let line = at.line - 1;
    if line >= text.line_count() || at.column - 1 > text.line_len(line) {
        return None;
    }
    Some(text.line_start(line) + at.column - 1)
}

/// 快照保留的索引与实际输出按较大者计入发送队列。
pub(super) fn snapshot_bytes(content: &Content, with_text: bool) -> Result<usize, Failure> {
    let bytes = match content {
        Content::Rope(text) => text.len_bytes() as u64,
        Content::Large(text) => {
            let held = text.held_bytes() as u64;
            if with_text && held <= PLUGIN_TEXT_LIMIT as u64 {
                held.max(content.byte_len(0, content.end_pos()))
            } else {
                held
            }
        }
    };
    if bytes > PLUGIN_TEXT_LIMIT as u64 {
        return Err(Failure::TooLarge);
    }
    Ok(bytes as usize)
}

/// 共享编辑器版本，在写入线程展开全文，避免在窗口线程复制文字。
pub(super) fn snapshot(content: &Content) -> Result<Content, Failure> {
    Ok(match content {
        Content::Rope(text) => Content::Rope(text.clone()),
        Content::Large(text) => {
            Content::Large(Box::new(text.try_clone().map_err(|_| Failure::Changed)?))
        }
    })
}

pub(super) fn full_text(content: &Content) -> String {
    let Some(rope) = content.rope() else {
        return content.substring(0, content.end_pos());
    };
    let mut text = String::with_capacity(rope.len_bytes());
    text.extend(rope.chunks());
    text
}

/// 全文及其选区取自同一版本，交给写入线程换算位置并编码。
struct Snapshot {
    content: Content,
    selections: Vec<Selection>,
    with_text: bool,
}

pub(super) fn selection_fields(
    content: &Content,
    selections: impl Iterator<Item = Selection>,
) -> Json {
    Json::Array(
        selections
            .map(|selection| {
                Json::object([
                    ("start", point(content, selection.from())),
                    ("end", point(content, selection.to())),
                    ("reversed", Json::Bool(selection.head < selection.anchor)),
                ])
            })
            .collect(),
    )
}

impl App {
    /// 应答插件 `plugin` 的请求 `id`（方法 `method`）：执行 `request`，失败时把原因写入
    /// 输出记录，参数有误的请求同时计入无效消息。在工作线程上执行的请求交给
    /// [`App::code_host`]，请用户选择或输入的交给 [`App::code_ask`]，打开差异的交给
    /// [`App::code_show_diff`]，都稍后应答。
    pub(super) fn code_request(
        &mut self,
        plugin: &str,
        id: Json,
        method: &'static str,
        request: Result<Request, Reason>,
        received: Instant,
        receipt: &workspace::Receipt,
    ) {
        // 语言请求的应答按请求方法核对工作区；参数有误时也要如此，因此同时按方法名判断。
        let editor_request = matches!(
            &request,
            Ok(Request::GetEditor { .. } | Request::ApplyEdit(_) | Request::SetSelection(_))
        ) || matches!(method, "winc/lspRequest" | "winc/lspServers");
        let result = match request {
            Err(reason) => Err(Failure::Params(reason)),
            Ok(Request::GetEditor { text }) => match self.code_editor_state(text, &id) {
                Ok((mut state, snapshot, bytes)) => {
                    let receipt = receipt.clone();
                    self.code_read(plugin, bytes);
                    if let Some(process) = self
                        .plugins
                        .as_mut()
                        .and_then(|p| p.code.running.get_mut(plugin))
                    {
                        process.send_with(bytes, Instant::now(), move || {
                            if let Some(snapshot) = snapshot
                                && let Json::Object(fields) = &mut state
                            {
                                let content = &snapshot.content;
                                fields.insert(
                                    "selections".into(),
                                    selection_fields(content, snapshot.selections.into_iter()),
                                );
                                if snapshot.with_text {
                                    let text = full_text(content);
                                    fields.insert("text".into(), Json::String(text));
                                }
                            }
                            let body = messages::response(id.clone(), state);
                            host::session_response(&receipt, id, method, body)
                        });
                    }
                    return;
                }
                Err(failure) => Err(failure),
            },
            Ok(Request::Navigate { page, tab, id, end }) => self
                .navigate_page(plugin, &page, tab, id, end, received)
                .map(|()| Json::Null),
            Ok(Request::ApplyEdit(edit)) => self.code_apply_edit(plugin, &edit, received, receipt),
            Ok(Request::SetSelection(request)) => {
                self.code_set_selection(plugin, &request, receipt)
            }
            Ok(Request::Host(request)) => {
                return self.code_host(plugin, id, method, request, received, receipt);
            }
            Ok(Request::Ask(ask)) => return self.code_ask(plugin, id, method, ask, received),
            Ok(Request::Diff(diff)) => {
                return self.code_show_diff(plugin, id, method, diff, received, receipt);
            }
            Ok(Request::OpenFolder { folder, new_window }) => {
                let target = (&folder, new_window);
                return self.code_open_folder(plugin, id, target, received, receipt);
            }
            Ok(Request::Buffers(request)) => {
                return self.code_buffers(plugin, id, method, request, received, receipt);
            }
            Ok(Request::Terminal(request)) => {
                return self.code_terminal(plugin, id, method, request, received);
            }
            Ok(Request::Secret(key)) => return self.code_get_secret(plugin, id, key),
            Ok(Request::WatchFiles(patterns)) => {
                let result = self.code_watch_files(plugin, patterns);
                return self.code_answer(plugin, id, method, result);
            }
            Ok(Request::Projects(watch)) => {
                let result = self.code_get_projects(plugin, watch);
                return self.code_answer(plugin, id, method, result);
            }
            Ok(Request::Commands(request)) => {
                return self.code_commands(plugin, id, method, request);
            }
            Ok(Request::Language(request)) => {
                match self.code_language(plugin, &id, method, request, (received, receipt)) {
                    Ok(()) => return,
                    Err(failure) => Err(failure),
                }
            }
        };
        let (log_error, result) = match result {
            Ok(result) => (false, Ok(result)),
            Err(failure) => {
                let text = failure.text();
                let is_params = matches!(failure, Failure::Params(_));
                if let Failure::Params(reason) = &failure {
                    self.code_invalid(plugin, reason);
                }
                (!is_params, Err((failure.code(), text)))
            }
        };
        let receipt = editor_request.then_some(receipt);
        self.send_code_answer(plugin, id, method, result, receipt.cloned(), log_error);
    }

    /// 返回插件读写的文档：当前标签是文本文档时为它，否则为本窗口最近使用过的文本文档。
    pub(super) fn code_document(&self) -> Option<&Document> {
        let active = self.editor.active().filter(|doc| text_document(doc));
        active.or_else(|| {
            (self.tab_switch.recent().iter())
                .filter_map(|&id| self.editor.document(id))
                .find(|doc| text_document(doc))
        })
    }

    /// 预留快照及选区的空间后才能复制文本。元数据应答也会保留文本和原文索引。
    fn editor_bytes(&self, with_text: bool, id: &Json) -> Result<usize, Failure> {
        let overhead = id.as_str().map_or(0, str::len) + 1024;
        let Some(doc) = self.code_document() else {
            return Ok(overhead);
        };
        let cost = overhead
            + snapshot_bytes(doc.text(), with_text)?
            + (doc.extra_selections().len() + 1) * 128;
        if cost > Peer::<messages::Parsed>::OUTBOX_LIMITS.1 {
            return Err(Failure::TooLarge);
        }
        Ok(cost)
    }

    pub(super) fn editor_ready(&self, plugin: &str, with_text: bool, id: &Json) -> bool {
        let Some(process) = self
            .plugins
            .as_ref()
            .and_then(|p| p.code.running.get(plugin))
        else {
            return false;
        };
        self.editor_bytes(with_text, id)
            .map_or(true, |bytes| process.ready(bytes))
    }

    fn code_editor_state(
        &self,
        with_text: bool,
        id: &Json,
    ) -> Result<(Json, Option<Snapshot>, usize), Failure> {
        let bytes = self.editor_bytes(with_text, id)?;
        let Some(doc) = self.code_document() else {
            return Ok((Json::Null, None, bytes));
        };
        let mut fields = describe(doc);
        let vim = if self
            .editor
            .active()
            .is_some_and(|active| active.id == doc.id && text_document(active))
        {
            self.code_vim()
        } else {
            Json::Null
        };
        fields.insert("vim".into(), vim);
        let selections =
            std::iter::once(doc.selection).chain(doc.extra_selections().iter().copied());
        let content = snapshot(doc.text())?;
        let snapshot = Snapshot {
            content,
            selections: selections.collect(),
            with_text,
        };
        Ok((Json::Object(fields), Some(snapshot), bytes))
    }

    /// 按快照和选区的费用推迟下一次读取。
    pub(super) fn code_read(&mut self, plugin: &str, read: usize) {
        let process = (self.plugins.as_mut()).and_then(|p| p.code.running.get_mut(plugin));
        if let Some(process) = process
            && read > 0
        {
            let wait = Duration::from_micros(read as u64 * 1_000_000 / READ_RATE);
            process.read_ready = Instant::now() + wait;
        }
    }

    /// 文档 `id` 的文件位于 `.git` 目录内时返回其路径，插件不能修改这样的文档。
    pub(in crate::app) fn code_git_document(&self, id: DocumentId) -> Option<String> {
        let doc = self.editor.document(id)?;
        let source = doc.file_source().map(|(path, _)| path);
        [doc.path.as_deref(), doc.opened_path.as_deref(), source]
            .into_iter()
            .flatten()
            .find(|path| winc_backend::fs::touches_git(path))
            .map(|path| path.display().to_string())
    }

    /// 执行插件 `plugin` 的 `winc/applyEdit`：全部修改作为一个撤销单元应用，主光标移到按位置
    /// 最后一处修改插入的文字末尾。
    ///
    /// 至多一处修改设置了 `snippet`：其余修改按纯文本应用，该处按代码片段展开，光标改为选中
    /// 第一个制表位，片段随之成为当前的片段会话，其他光标被舍弃。同一位置的纯文本插入排在
    /// 片段之前。
    ///
    /// 检查都通过之后才用掉用户操作的编辑许可。
    fn code_apply_edit(
        &mut self,
        plugin: &str,
        request: &EditRequest,
        received: Instant,
        receipt: &workspace::Receipt,
    ) -> Result<Json, Failure> {
        let id = DocumentId(request.document);
        let doc = (self.editor.document(id))
            .filter(|doc| text_document(doc))
            .filter(|doc| doc.revision == request.revision && !doc.in_provisional())
            .ok_or(Failure::Changed)?;
        if let Some(reason) = doc.readonly_reason() {
            return Err(Failure::ReadOnly(reason));
        }
        if let Some(path) = self.code_git_document(id) {
            return Err(Failure::InGitFolder(path));
        }
        let process = self
            .plugins
            .as_mut()
            .and_then(|p| p.code.running.get_mut(plugin))
            .ok_or(Failure::NoInteraction)?;
        let allowed = process.edit_grant.as_ref().is_some_and(|(at, documents)| {
            *at <= received && at.elapsed() <= EDIT_WINDOW && documents.contains(&id)
        });
        if !allowed {
            return Err(Failure::NoInteraction);
        }
        let content = doc.text();
        if content.byte_len(0, content.end_pos()) > PLUGIN_TEXT_LIMIT as u64 {
            return Err(Failure::TooLarge);
        }
        let ending = doc.line_ending.as_str();
        let mut edits = Vec::with_capacity(request.edits.len());
        for edit in &request.edits {
            let start = offset(content, edit.start);
            let start = start.ok_or(Failure::Params(Reason::EditOutside("start")))?;
            let end = offset(content, edit.end);
            let end = end.ok_or(Failure::Params(Reason::EditOutside("end")))?;
            edits.push((
                start..end,
                winc_editor::normalize_newlines(&edit.text, ending),
                edit.snippet,
            ));
        }
        // 同一位置的插入保持请求中的先后。
        edits.sort_by_key(|(range, ..)| (range.start, range.end));
        if (edits.windows(2)).any(|pair| pair[1].0.start < pair[0].0.end) {
            return Err(Failure::Params(Reason::EditsOverlap));
        }
        if let Some(at) = edits.iter().position(|edit| edit.2) {
            if content.rope().is_none() || self.editor.active().is_none_or(|doc| doc.id != id) {
                return Err(Failure::SnippetTarget);
            }
            let snippet = Snippet::parse_checked(&edits[at].1);
            let snippet = snippet.ok_or(Failure::Params(Reason::BadSnippet))?;
            let (span, ..) = edits.remove(at);
            // 其他修改从后向前排列，位置均指修改之前的文本。
            let others: Vec<_> = (edits.iter().rev())
                .map(|(range, inserted, _)| Change {
                    start: range.start,
                    removed: content.substring(range.start, range.end),
                    inserted: inserted.clone().into_owned(),
                })
                .collect();
            if !receipt.valid() {
                return Err(Failure::Changed);
            }
            process.edit_grant = None;
            // 片段会话只在焦点位于编辑区时保留。
            if editor_or_page(self.focus) {
                self.set_focus(Focus::Editor);
            }
            self.insert_snippet_once(&snippet, span, others)
                .ok_or(Failure::Changed)?;
            self.reset_blink();
            return Ok(Json::object([("applied", Json::Bool(true))]));
        }
        let edits: Vec<_> = (edits.into_iter())
            .map(|(range, inserted, _)| (range, inserted))
            .collect();
        let changes = changes(content, &edits);
        if !receipt.valid() {
            return Err(Failure::Changed);
        }
        let Some(changes) = changes else {
            return Ok(Json::object([("applied", Json::Bool(true))]));
        };
        process.edit_grant = None;
        let Some(doc) = self.editor.document_mut(id) else {
            return Err(Failure::Changed);
        };
        let last = changes
            .last()
            .map_or(0, |c| c.start + c.inserted.chars().count());
        let mut transaction = Transaction::new(
            changes,
            doc.selection,
            Selection::point(last),
            EditKind::Other,
        );
        transaction.extra_before = doc.extra_selections().to_vec();
        doc.history.seal();
        doc.apply(transaction);
        doc.history.seal();
        if self.editor.active().is_some_and(|doc| doc.id == id) {
            self.relayout();
            self.ensure_caret_visible();
            self.reset_blink();
        }
        self.request_redraw();
        Ok(Json::object([("applied", Json::Bool(true))]))
    }
}

/// 把按位置排好、互不重叠的修改 `edits` 转成依次应用的 [`Change`]：每一处的起点计入之前各处
/// 修改引起的位移。没有修改时为 `None`。
fn changes(text: &impl Lines, edits: &[(Range<usize>, Cow<'_, str>)]) -> Option<Vec<Change>> {
    let mut shift = 0isize;
    let changes = (edits.iter())
        .filter_map(|(range, inserted)| {
            let removed = text.substring(range.start, range.end);
            if removed == inserted.as_ref() {
                return None;
            }
            let start = range.start.saturating_add_signed(shift);
            shift += inserted.chars().count() as isize - (range.end - range.start) as isize;
            Some(Change {
                start,
                removed,
                inserted: inserted.as_ref().to_owned(),
            })
        })
        .collect::<Vec<_>>();
    (!changes.is_empty()).then_some(changes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_apply_edit_rejects_git_folder_even_with_all_files() {
        let mut app = App::for_test(
            winc_editor::Editor::default(),
            winc_config::Config::default(),
        );
        app.plugins = Some(Box::default());
        app.code_fake_start("acme.a", "test");
        let now = Instant::now();
        let mut doc = winc_editor::Document::from_text(winc_editor::DocumentId(1), "[core]\n");
        doc.path = Some(PathBuf::from("/repo/.git/config"));
        app.editor.insert_document(doc);
        if let Some(process) = app.plugins.as_mut().unwrap().code.running.get_mut("acme.a") {
            process.edit_grant = Some((now, vec![DocumentId(1)]));
        }
        let receipt = app.plugins.as_ref().unwrap().code.source.capture();
        let request = EditRequest {
            document: 1,
            revision: 0,
            edits: vec![messages::TextEdit {
                start: Position { line: 0, column: 0 },
                end: Position { line: 0, column: 0 },
                text: "x".into(),
                snippet: false,
            }],
        };
        let err = app
            .code_apply_edit("acme.a", &request, now, &receipt)
            .err()
            .unwrap();
        assert_eq!(err.code(), host::DENIED);
    }
}
