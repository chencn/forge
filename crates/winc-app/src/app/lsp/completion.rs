//! 语言服务器补全的触发、版本校验和本地筛选。
//!
//! 选中候选的说明卡片及其延迟获取见 `doc`。

use std::sync::Arc;
use std::time::{Duration, Instant};

use ropey::Rope;
use winc_core::{EditKind, Selection, Transaction};
use winc_editor::ByteEdit;
use winc_editor::symbols::SymbolKind;
use winc_i18n::t;
use winc_lsp::{
    Completion, CompletionEdit, CompletionItem, CompletionLabelDetails, CompletionTrigger,
    InteractiveRequest, PositionEncoding, Request, ServerCommand, TextEdit,
};

use super::features::{Feature, Lane};
use super::*;
use crate::app::editor::snippet::peer_span;
use crate::app::plugins::SnippetEntry;
use crate::app::preview::markdown::suggest::{Hit, Kind};

mod cursors;
mod doc;
mod manifest;
mod plugin;
mod snippets;

use cursors::{growth, growth_from};
use plugin::{PluginState, Source};

/// 连续输入后请求补全的等待时间（毫秒，120）。
///
/// 合并快速的键入，同时在输入暂停后很快给出候选。
const DEBOUNCE: Duration = Duration::from_millis(120);

/// 用于筛选的标识符前缀长度上限（字符，128）。
///
/// 超长行上的连续标识符不会使查询成本随行长增长。
const PREFIX_CHARS: usize = 128;

/// 列表行中类型说明保留的字符数（字符，160）。
///
/// 列表最宽 420 逻辑像素，小号界面字体一行容纳不到 80 个字符；超出部分绘制时省略，限制长度可以
/// 约束每帧测量的文字量。
const ROW_DETAIL_CHARS: usize = 160;

/// 补全列表最多同时保留的匹配项（项，128）。
///
/// 限制为界面复制的标签及说明数量，仍允许滚动查看超过一屏的候选。
const MATCHES: usize = 128;

/// 语言服务器协议中代码片段的候选类别编号（`CompletionItemKind.Snippet`）。
const SNIPPET_KIND: u32 = 15;

/// 观察到的光标：文档、版本、主光标的字符位置和其余光标的个数。
type Position = (DocumentId, u64, usize, usize);

/// 一次补全查询的文档位置。
#[derive(Clone, Copy, PartialEq, Eq)]
struct Cursor {
    /// 发起查询的文档。
    doc: DocumentId,
    /// 文档的版本。
    revision: u64,
    /// 光标的字符位置。
    head: usize,
    /// 已输入前缀的起始位置。
    start: usize,
    /// 其余光标的个数。
    extras: usize,
    /// 其余光标中位于此光标之前的个数。
    before: usize,
}

impl Cursor {
    fn position(self) -> Position {
        (self.doc, self.revision, self.head, self.extras)
    }

    /// 不以成员名或截断的标识符展开片段。带点号的片段前缀已由索引向前扩展。
    fn snippet_boundary(self, rope: &Rope) -> bool {
        let before = self.start.checked_sub(1).and_then(|at| rope.get_char(at));
        !before.is_some_and(|ch| ch == '.' || identifier_char(ch))
            && !rope.get_char(self.head).is_some_and(identifier_char)
    }
}

/// 可本地筛选的服务器结果及编辑所依据的快照。
struct List {
    /// 请求时的光标位置。
    cursor: Cursor,
    /// 请求时的全文。
    text: Rope,
    /// 候选中范围的位置编码：各服务器的候选都已换算为此编码。
    encoding: PositionEncoding,
    /// 是否有服务器还可以返回更多候选。
    incomplete: bool,
    /// 是否已包含语言服务器的应答结果。
    has_lsp: bool,
    /// 候选按服务器给出的顺序字段排列。
    items: Vec<CompletionItem>,
    /// 给出各候选的服务器及其位置编码，或代码插件，与候选按相同顺序保存。
    sources: Vec<Source>,
    /// 候选用于筛选的小写名称，与候选按相同顺序保存。
    filters: Vec<String>,
    /// 候选筛选文字的各个不同起点（字符位置，升序），均不晚于请求时的光标位置。
    starts: Vec<usize>,
    /// 各候选的筛选文字起点在 `starts` 中的序号，与候选按相同顺序保存。
    filter_starts: Vec<usize>,
    /// 列表的序号，每次收到新的候选列表时递增；延迟获取的说明按此核对所属列表。
    serial: u64,
    /// 各候选是否已经获取过说明，与候选按相同顺序保存。
    resolved: Vec<bool>,
    /// 本次筛选命中的片段，来源下标从服务器候选数起算，与显示顺序无关。
    snippets: Vec<Arc<SnippetEntry>>,
    /// 片段列表的代次，每次重新筛选时递增。
    snippet_generation: u64,
    /// 本次筛选命中的插件清单候选，排在代码片段之后。
    manifest: Vec<winc_config::plugin::authoring::CompletionItem>,
    /// 此次补全是否由触发字符发起。
    trigger_character: bool,
}

/// 把服务器按请求时文本给出的范围换算到接受候选时文本所需的快照。
#[derive(Clone)]
struct Origin {
    /// 原请求的光标位置。
    cursor: Cursor,
    /// 原请求的文本快照。
    text: Rope,
    /// 原请求的位置编码。
    encoding: PositionEncoding,
    /// 用户在请求之后、接受候选之前连续输入的字符数。
    extra: usize,
    /// 请求时各光标的字符位置，升序。
    heads: Vec<usize>,
}

impl Origin {
    /// 把请求时文本中的附加修改范围换算为接受时文本中的字符范围。
    ///
    /// 范围跨过请求之后输入的内容时无法换算，返回 `None`。
    fn additional(&self, range: winc_lsp::Range) -> Option<std::ops::Range<usize>> {
        let at = self.encoding.char_range(&self.text, range)?;
        let before = self.heads.partition_point(|&head| head <= at.start);
        let crossed = self.heads.get(before).is_some_and(|&head| head < at.end);
        if self.extra != 0 && crossed {
            return None;
        }
        let grown = before * self.extra;
        Some(at.start + grown..at.end + grown)
    }
}

/// 已插入主编辑、等待服务器补充附加修改（例如自动导入）的候选。
#[derive(Clone)]
pub(super) struct Resolving {
    /// 请求时的快照。
    origin: Origin,
    /// 接受候选的文档。
    doc: DocumentId,
    /// 接受候选时、插入主编辑之前的文档版本。
    revision: u64,
    /// 接受候选时的全文，附加修改先换算到此文本，再映射到当前版本。
    accepted: Rope,
    /// 主编辑在接受时文本中的字符范围，附加修改不得与它重叠。
    span: std::ops::Range<usize>,
    /// 插入主编辑之后的文档版本。此后没有其他修改时，附加修改并入同一个撤销单元；
    /// 主编辑没有改变文本时为 `None`，附加修改单独成为一个撤销单元。
    applied: Option<u64>,
    /// 给出候选的服务器。
    source: ServerKey,
    /// 候选原有的命令，应答中没有命令时执行它。
    command: Option<ServerCommand>,
}

/// 等待服务器补齐插入文本和附加修改的片段候选。
#[derive(Clone)]
pub(super) struct ResolvingSnippet {
    origin: Origin,
    cursor: Cursor,
    item: CompletionItem,
    /// 给出候选的服务器。
    source: ServerKey,
}

/// 语言服务器的补全列表状态。
#[derive(Default)]
pub(super) struct CompletionState {
    /// 最近一次观察到的光标。
    seen: Option<Position>,
    /// 用户在当前光标处按 Esc 取消了补全，下一次 Tab 应正常缩进。
    dismissed: bool,
    /// 下一次发送查询的时间及原因。
    due: Option<(Instant, CompletionTrigger)>,
    /// 当前仍在等待首次语言服务器应答的查询起点及文本快照。
    lsp_pending: Option<(Cursor, Rope, bool)>,
    /// 仍可应用的候选和原始快照。
    list: Option<List>,
    /// 最近一个候选列表的序号。
    serial: u64,
    /// 最近一次发起查询是否由触发字符触发。
    trigger_character: bool,
    /// 当前由插件专属触发字符打开，不补发语言服务器查询。
    skip_lsp: bool,
    /// 选中候选的说明卡片。
    doc: doc::DocState,
    /// 代码插件参与补全的状态。
    plugin: PluginState,
}

impl CompletionState {
    /// 是否有在途的语言服务器补全请求。
    pub(super) fn has_lsp_pending(&self) -> bool {
        self.lsp_pending.is_some()
    }

    /// 是否有待触发的查询、打开中的候选列表或等待插件的请求。
    pub(super) fn active(&self) -> bool {
        self.list.is_some()
            || self.due.is_some()
            || self.lsp_pending.is_some()
            || self.plugin.busy()
    }
}

/// 补全列表中一行语言服务器候选的显示内容。
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CompletionRow {
    /// 候选在完整列表中的下标。
    pub(crate) index: usize,
    /// 候选名称。
    pub(crate) label: String,
    /// 紧随名称显示的补充（`labelDetails.detail`），例如参数列表；没有时为空。
    pub(crate) suffix: String,
    /// 靠右显示的简短类型（`labelDetails.description`，没有时为 `detail` 中的返回类型）；没有时
    /// 为空。完整的签名只在说明卡片中显示。
    pub(crate) detail: String,
    /// 协议中的候选类别。
    pub(crate) kind: Option<u32>,
}

impl CompletionRow {
    /// 创建候选 `item`（完整列表中的第 `index` 项）在列表中的一行。
    fn new(index: usize, item: &CompletionItem) -> Self {
        let (suffix, detail) = row_texts(item.label_details.as_ref(), item.detail.as_deref());
        Self {
            index,
            label: item.label.clone(),
            suffix,
            detail,
            kind: item.kind,
        }
    }

    /// 创建插件代码片段在补全列表中的一行。
    fn snippet(index: usize, prefix: String, entry: &SnippetEntry) -> Self {
        let name = collapse(&entry.name);
        let suffix = if !name.is_empty() && name != prefix {
            capped(format!(" {name}"))
        } else {
            String::new()
        };
        Self {
            index,
            label: prefix,
            suffix,
            detail: t!("completion-kind-snippet").to_owned(),
            kind: Some(SNIPPET_KIND),
        }
    }
}

impl App {
    /// 按键触发立即查询。
    pub(in crate::app) fn show_lsp_completion(&mut self) {
        self.request_completion(CompletionTrigger::Invoked);
    }

    /// 编辑后筛选现有结果或安排一次补全查询。
    pub(super) fn lsp_completion_tick(&mut self, now: Instant) -> Option<Instant> {
        self.sync_lsp_completion_pending(now);
        let context = self.completion_cursor();
        let seen = context.map(Cursor::position);
        let before = std::mem::replace(&mut self.lsp.completion.seen, seen);
        if seen != before {
            let Some(cursor) = context else {
                self.dismiss_lsp_completion();
                return None;
            };
            let edited = before.is_some_and(|(d, r, ..)| d == cursor.doc && r != cursor.revision);
            let typed = before.is_some_and(|(d, r, h, _)| {
                d == cursor.doc && r != cursor.revision && h < cursor.head
            });
            let chain_ok = (self.editor.active())
                .is_some_and(|d| self.lsp.completion.plugin.chain_grows(d, cursor));
            if !chain_ok {
                self.cancel_completion_chain();
            }
            let keep_lsp = self.keep_lsp_pending(self.editor.active(), cursor);
            if let Some(list) = &self.lsp.completion.list
                && self
                    .editor
                    .active()
                    .is_some_and(|doc| growth(doc, list, cursor).is_some())
            {
                // 先按新前缀筛选，只有服务器结果不完整或尚无 LSP 结果时才安排后台刷新。
                let refresh = edited && list.incomplete;
                let need_lsp = !list.has_lsp
                    && !self.lsp.completion.skip_lsp
                    && self.lsp_any(|caps| caps.completion.is_some());
                if keep_lsp {
                    self.lsp.completion.due = None;
                } else {
                    self.cancel_completion_refresh();
                }
                if edited {
                    self.lsp.completion.plugin.reset_selection_moved();
                }
                self.show_completion_rows(cursor);
                if (refresh || need_lsp) && !keep_lsp {
                    let kind = match need_lsp {
                        true => CompletionTrigger::Invoked,
                        false => CompletionTrigger::Incomplete,
                    };
                    self.lsp.completion.due = Some((now + DEBOUNCE, kind));
                }
            } else if chain_ok {
                if !keep_lsp {
                    self.cancel_completion_refresh();
                }
            } else {
                self.dismiss_lsp_completion();
                if typed {
                    let doc = self.editor.active()?;
                    let after = cursor
                        .head
                        .checked_sub(1)
                        .and_then(|at| doc.text().rope()?.get_char(at));
                    let after = after.map(|ch| ch.to_string());
                    let trigger = self.lsp_find(|_, caps| {
                        let triggers = &caps.completion.as_ref()?.trigger_characters;
                        triggers
                            .iter()
                            .find(|t| after.as_ref() == Some(*t))
                            .cloned()
                    });
                    let trigger = trigger.or_else(|| {
                        let typed = after.as_deref()?;
                        self.code_completion_trigger(doc, typed)
                            .then(|| typed.to_owned())
                    });
                    let quote = after.as_deref() == Some("\"") && self.is_manifest(cursor.doc);
                    if trigger.is_some() || quote || cursor.head > cursor.start {
                        let trigger = if let Some(trigger) = trigger {
                            CompletionTrigger::Character(trigger)
                        } else {
                            CompletionTrigger::Invoked
                        };
                        self.lsp.completion.due = Some((now + DEBOUNCE, trigger));
                    }
                }
            }
        }

        let (due, _) = self.lsp.completion.due.as_ref()?;
        if now < *due {
            return Some(*due);
        }
        let (_, trigger) = self.lsp.completion.due.take()?;
        self.request_completion(trigger);
        None
    }

    /// Esc 也可以取消尚未显示列表的补全查询。
    pub(in crate::app) fn escape_lsp_completion(&mut self) -> bool {
        let active = self.lsp.completion.active()
            || matches!(
                self.preview.markdown.suggest.at,
                Some((_, _, Kind::LanguageServer))
            )
            || (self.lsp_running()
                && (self.lsp.sessions.values()).any(|session| {
                    session.requests.contains_key(&Lane::Completion)
                        || session.requests.contains_key(&Lane::ResolveSnippet)
                }));
        if active {
            self.cancel_lsp(Lane::ResolveSnippet);
            self.dismiss_lsp_completion();
            self.lsp.completion.seen = self.editor.active().map(completion_position);
            self.lsp.completion.dismissed = true;
        }
        active
    }

    /// 返回补全列表中下标为 `index` 的候选所对应的代码片段，不是代码片段时返回 `None`。
    pub(in crate::app) fn completion_snippet(&self, index: usize) -> Option<Arc<SnippetEntry>> {
        let list = self.lsp.completion.list.as_ref()?;
        let slot = index.checked_sub(list.items.len())?;
        list.snippets.get(slot).cloned()
    }

    /// 手动选择候选后保留当前列表，避免后台刷新将选中项移回首行。
    pub(in crate::app) fn cancel_completion_refresh(&mut self) {
        self.lsp.completion.due = None;
        self.lsp.completion.lsp_pending = None;
        self.lsp.completion.plugin.clear_awaiting();
        self.cancel_lsp(Lane::Completion);
    }

    /// 关闭语言服务器补全并取消尚未回到界面的查询。
    pub(in crate::app) fn dismiss_lsp_completion(&mut self) {
        let c = &mut self.lsp.completion;
        (c.list, c.dismissed, c.trigger_character, c.skip_lsp) = (None, false, false, false);
        self.cancel_completion_refresh();
        self.clear_completion_plugins();
        self.clear_completion_doc();
        let suggest = &mut self.preview.markdown.suggest;
        if matches!(suggest.at, Some((_, _, Kind::LanguageServer))) {
            (suggest.at, suggest.rows) = (None, 0);
            suggest.hits.clear();
            self.hits.suggest_card = None;
            self.request_redraw();
        }
    }

    /// 当前光标可以补全时返回有界前缀。有多个光标时按主光标补全，任何一个有选中的文字时不补全。
    fn completion_cursor(&self) -> Option<Cursor> {
        if matches!(
            self.preview.markdown.suggest.at,
            Some((_, _, Kind::SnippetChoice | Kind::Link(_) | Kind::Command))
        ) || self.focus != crate::app::Focus::Editor
            || !self.vim_typing()
            || self.modal_open()
            || self.overlays.picker.open
        {
            return None;
        }
        let doc = self.editor.active().filter(|doc| {
            doc.selection.is_empty()
                && doc.extra_selections().iter().all(Selection::is_empty)
                && doc.readonly_reason().is_none()
        })?;
        let language = doc.highlighter.language().id;
        let snippets = self.snippets_for_language(language);
        if !snippets
            && !doc.lsp_attached()
            && !self.is_manifest(doc.id)
            && !self.code_completion_declared(doc)
        {
            return None;
        }
        let rope = doc.text().rope()?;
        let head = doc.selection.head;
        let mut chars = rope.chars_at(head);
        let mut start = head;
        // Shell 变量名前的 `$` 不属于名称，候选也不含它。
        let name = |ch| identifier_char(ch) && (ch != '$' || language != "shell");
        for _ in 0..PREFIX_CHARS {
            if !chars.prev().is_some_and(name) {
                break;
            }
            start -= 1;
        }
        if snippets {
            start = (self.snippet_word_start(language, rope, (start, head), PREFIX_CHARS))
                .unwrap_or(start);
        }
        Some(Cursor {
            doc: doc.id,
            revision: doc.revision,
            head,
            start,
            extras: doc.extra_selections().len(),
            before: (doc.extra_selections()).partition_point(|other| other.head < head),
        })
    }

    /// 以最新的文档和光标位置排入补全查询。
    fn request_completion(&mut self, trigger: CompletionTrigger) {
        let Some(cursor) = self.completion_cursor() else {
            return;
        };
        self.lsp.completion.dismissed = false;
        self.lsp.completion.due = None;
        self.lsp.completion.seen = Some(cursor.position());
        self.lsp.completion.trigger_character = matches!(trigger, CompletionTrigger::Character(_));
        let keep_skip =
            matches!(trigger, CompletionTrigger::Incomplete) && self.lsp.completion.skip_lsp;
        let char_only = match &trigger {
            CompletionTrigger::Character(c) if cursor.head == cursor.start => Some(c.clone()),
            _ => None,
        };
        let servers = !keep_skip
            && self.lsp_any(|caps| {
                caps.completion.as_ref().is_some_and(|o| {
                    char_only
                        .as_ref()
                        .is_none_or(|c| o.trigger_characters.contains(c))
                })
            });
        self.lsp.completion.skip_lsp = keep_skip || (char_only.is_some() && !servers);
        self.ask_completion_plugins(cursor, &trigger, servers);
        if !servers {
            self.lsp.completion.lsp_pending = None;
            self.open_snippet_completion(cursor, cursor);
            return;
        }
        let keep = self.lsp.completion.list.as_ref().is_none_or(|l| !l.has_lsp);
        let snapshot = self
            .editor
            .active()
            .filter(|d| (d.id, d.revision) == (cursor.doc, cursor.revision))
            .and_then(|d| d.text().rope().cloned());
        let sent = self.request_lsp(Feature::Completion, move |doc, caps| {
            let options = caps.completion.as_ref()?;
            let position = caps
                .encoding
                .position(doc.text().rope()?, doc.selection.head)?;
            // 空前缀下仅询问声明了该触发字符的服务器，避免插件触发字符引发全量补全。
            let trigger = match &trigger {
                CompletionTrigger::Character(c) if !options.trigger_characters.contains(c) => {
                    if cursor.head == cursor.start {
                        return None;
                    }
                    CompletionTrigger::Invoked
                }
                trigger => trigger.clone(),
            };
            Some(Request::Completion { position, trigger })
        });
        if sent {
            self.lsp.completion.lsp_pending = snapshot.map(|text| (cursor, text, keep));
        } else {
            self.lsp.completion.lsp_pending = None;
            self.ask_awaiting_plugins(cursor);
            self.open_snippet_completion(cursor, cursor);
        }
    }

    /// 没有语言服务器应答时，仅以当前语言可用的插件代码片段和代码插件的候选打开补全列表。
    fn open_snippet_completion(&mut self, cursor: Cursor, current: Cursor) {
        let offered = self.completion_plugin_offered(cursor);
        let Some(text) = self.editor.active().and_then(|doc| {
            (self.snippets_for_language(doc.highlighter.language().id)
                || self.is_manifest(doc.id)
                || offered)
                .then(|| doc.text().rope().cloned())
                .flatten()
        }) else {
            if !self.lsp.completion.plugin.busy() {
                self.dismiss_lsp_completion();
            }
            return;
        };
        self.clear_completion_doc();
        self.lsp.completion.serial += 1;
        let list = List::empty(
            cursor,
            text,
            self.lsp.completion.serial,
            self.lsp.completion.trigger_character,
        );
        self.lsp.completion.list = Some(list);
        self.merge_plugin_items();
        self.show_completion_rows(current);
    }

    /// 合并各服务器的候选（按服务器在文档中的顺序给出）并保存，再把匹配项交给现有补全列表。
    ///
    /// 候选中的范围换算为第一个服务器的位置编码；无法换算的候选舍去。
    pub(in crate::app) fn lsp_completion_result(
        &mut self,
        lists: Vec<(ServerKey, PositionEncoding, Completion)>,
    ) {
        let pending = self.lsp.completion.lsp_pending.take();
        let pending = pending.map(|(at, text, _)| (at, text));
        let Some(current) = self.completion_cursor() else {
            self.dismiss_lsp_completion();
            return;
        };
        let Some((cursor, text)) = self.resolve_lsp_origin(pending, current) else {
            return;
        };
        let Some(encoding) = lists.first().map(|l| l.1) else {
            self.ask_awaiting_plugins(current);
            self.open_snippet_completion(cursor, current);
            return;
        };
        let mut incomplete = false;
        let mut items = Vec::new();
        for (key, from, completion) in lists {
            incomplete |= completion.incomplete;
            let source = Source::Server(Rc::new(key), from);
            let usable = completion
                .items
                .into_iter()
                .filter_map(|item| converted(item, &text, from, encoding))
                .map(|item| (item, source.clone()));
            items.extend(usable);
        }
        items.sort_by(|(a, _), (b, _)| order(a).cmp(order(b)));
        let (items, sources): (Vec<_>, Vec<_>) = items.into_iter().unzip();
        let filters: Vec<String> = items
            .iter()
            .map(|item| {
                item.filter_text
                    .as_deref()
                    .unwrap_or(&item.label)
                    .to_lowercase()
            })
            .collect();
        let selected = self.selected_completion_row_at(cursor);
        self.clear_completion_doc();
        self.lsp.completion.serial += 1;
        let mut list = List {
            cursor,
            text,
            encoding,
            incomplete,
            has_lsp: true,
            resolved: vec![false; items.len()],
            items,
            sources,
            filters,
            starts: Vec::new(),
            filter_starts: Vec::new(),
            serial: self.lsp.completion.serial,
            snippets: Vec::new(),
            snippet_generation: 0,
            manifest: Vec::new(),
            trigger_character: self.lsp.completion.trigger_character,
        };
        index_filter_starts(&mut list);
        let Some(list) = self.hold_for_transform(list, selected.clone()) else {
            return;
        };
        self.install_completion_list(list, current, selected);
    }

    /// 从完整列表与插件代码片段索引按当前前缀筛选，使用公共补全列表的行和滚动状态。
    fn show_completion_rows(&mut self, cursor: Cursor) {
        let Some(list) = self.lsp.completion.list.as_ref() else {
            return;
        };
        let Some(doc) = self.editor.active() else {
            return;
        };
        let Some(rope) = doc.text().rope() else {
            return;
        };
        let queries: Vec<String> = list
            .starts
            .iter()
            .map(|&start| {
                // 其他光标在前面输入的文字使起点随前缀一起后移。
                let start = start + cursor.start - list.cursor.start;
                rope.get_slice(start..cursor.head)
                    .map_or_else(String::new, |text| text.to_string().to_lowercase())
            })
            .collect();
        let prefix = rope.slice(cursor.start..cursor.head).to_string();
        let query = prefix.to_lowercase();
        let (matched_snippets, exact) =
            if cursor.snippet_boundary(rope) && !(query.is_empty() && list.trigger_character) {
                self.completion_snippets(doc.highlighter.language().id, &prefix, &query)
            } else {
                (Vec::new(), 0)
            };
        let manifest = self.manifest_completion().map(|(_, items)| items);
        let Some(list) = self.lsp.completion.list.as_mut() else {
            return;
        };
        // 为片段保留至多四分之一的行，完整匹配多于此数时优先保留完整匹配。
        let reserved = matched_snippets.len().min(exact.max(MATCHES / 4));
        let limit = MATCHES - reserved;
        let mut hits: Vec<_> = if queries.iter().all(String::is_empty) {
            list.items
                .iter()
                .enumerate()
                .take(limit)
                .map(|(i, item)| Hit::LanguageServer(CompletionRow::new(i, item)))
                .collect()
        } else {
            let mut scored: Vec<(i32, usize)> = Vec::new();
            for (i, (item, (filter, &start))) in list
                .items
                .iter()
                .zip(list.filters.iter().zip(&list.filter_starts))
                .enumerate()
            {
                let Some(q) = queries.get(start) else {
                    continue;
                };
                let raw = item.filter_text.as_deref().unwrap_or(&item.label);
                if let Some(score) = fuzzy_score(q, filter, raw) {
                    scored.push((score, i));
                }
            }
            let cmp = |a: &(i32, usize), b: &(i32, usize)| b.0.cmp(&a.0).then(a.1.cmp(&b.1));
            if scored.len() > limit {
                scored.select_nth_unstable_by(limit, cmp);
                scored.truncate(limit);
            }
            scored.sort_unstable_by(cmp);
            scored
                .into_iter()
                .map(|(_, i)| Hit::LanguageServer(CompletionRow::new(i, &list.items[i])))
                .collect()
        };
        let server_rows = hits.len();
        list.snippets.clear();
        list.snippet_generation += 1;
        let base = list.items.len();
        for (prefix, entry) in matched_snippets.into_iter().take(MATCHES - server_rows) {
            let index = base + list.snippets.len();
            hits.push(Hit::LanguageServer(CompletionRow::snippet(
                index, prefix, &entry,
            )));
            list.snippets.push(entry);
        }
        let base = list.items.len() + list.snippets.len();
        let (rows, kept) = manifest::rows(manifest.unwrap_or_default(), &query, base, &list.items);
        list.manifest = kept;
        // 只把完整缩写的片段移到列表开头，其余候选保留原有顺序和来源下标。
        if exact > 0 {
            hits[..server_rows + exact].rotate_right(exact);
        }
        if !rows.is_empty() {
            hits.splice(exact..exact, rows);
            hits.truncate(MATCHES);
        }
        let suggest = &mut self.preview.markdown.suggest;
        if hits.is_empty() {
            if matches!(suggest.at, Some((_, _, Kind::LanguageServer))) {
                suggest.at = None;
                suggest.hits.clear();
                (suggest.selected, suggest.first, suggest.rows) = (0, 0, 0);
                self.hits.suggest_card = None;
            }
            self.clear_completion_doc();
        } else {
            let next = Some((cursor.doc, cursor.start, Kind::LanguageServer));
            if suggest.at != next {
                suggest.rows = 0;
            }
            suggest.at = next;
            (suggest.hits, suggest.selected, suggest.first) = (hits, 0, 0);
        }
        self.request_redraw();
    }

    /// 连续按键可能在同一帧内到达。处理选择前按最新的输入筛选，避免沿用旧前缀的选中项。
    pub(in crate::app) fn refresh_completion_before_key(&mut self) {
        if self.editor.active().is_none_or(|doc| {
            !doc.selection.is_empty()
                || doc.extra_selections().iter().any(|s| !s.is_empty())
                || self.lsp.completion.seen != Some(completion_position(doc))
        }) {
            self.lsp_completion_tick(Instant::now());
        }
    }

    /// 立即应用候选。服务器需要延迟补充附加修改时，在应答到达后另行应用。
    pub(in crate::app) fn accept_lsp_completion(&mut self, index: usize) {
        let Some(cursor) = self.completion_cursor() else {
            return;
        };
        let Some(list) = self.lsp.completion.list.take() else {
            return;
        };
        self.dismiss_lsp_completion();
        let Some((extra, heads)) = self.editor.active().and_then(|doc| {
            let extra = growth(doc, &list, cursor)?;
            Some((extra, cursors::heads_before(doc, extra)))
        }) else {
            return;
        };
        if let Some(slot) = index.checked_sub(list.items.len()) {
            if let Some(slot) = slot.checked_sub(list.snippets.len()) {
                if let Some(item) = list.manifest.get(slot) {
                    self.accept_manifest_completion(item);
                }
                return;
            }
            let Some(snippet) = list.snippets.get(slot) else {
                return;
            };
            self.apply_completion_snippet(cursor, snippet);
            return;
        }
        let server = match list.sources.get(index) {
            Some(Source::Server(key, from)) => Some((key.as_ref().clone(), *from)),
            Some(Source::Plugin(_)) => None,
            None => return,
        };
        let Some(item) = list.items.into_iter().nth(index) else {
            return;
        };
        let origin = Origin {
            cursor: list.cursor,
            text: list.text,
            encoding: list.encoding,
            extra,
            heads,
        };
        self.cancel_lsp(Lane::ResolveSnippet);
        let snippet = item.insert_text_format == Some(2);
        let needs_insert = snippet && item.text_edit.is_none() && item.insert_text.is_none();
        let resolve = (server.as_ref()).is_some_and(|(key, _)| self.lsp_server_resolves(key))
            && (item.additional_text_edits.is_empty() || needs_insert);
        // 候选已换算为列表的编码，补充时按服务器自己的编码发回。
        let request = server
            .as_ref()
            .filter(|_| resolve)
            .and_then(|(_, from)| converted(item.clone(), &origin.text, origin.encoding, *from));
        // 缺少插入文本的片段须等服务器补齐；其余候选立即插入，附加修改随后应用，应答之前继续
        // 输入不影响插入。
        if needs_insert
            && let Some(request) = request.clone()
            && let Some((key, _)) = &server
        {
            let pending = ResolvingSnippet {
                origin: origin.clone(),
                cursor,
                item: item.clone(),
                source: key.clone(),
            };
            let feature = Feature::ResolveSnippet(Box::new(pending));
            if self.request_lsp_to(cursor.doc, key.clone(), feature, move |_, _| {
                Some(Request::Resolve(Box::new(request.clone())))
            }) {
                return;
            }
        }
        let command = item.command.clone();
        let Some((accepted, span, applied)) =
            self.apply_lsp_completion(&origin, cursor, item, server.is_some())
        else {
            return;
        };
        let mut waiting = false;
        if let (Some(request), Some((key, _))) = (request, &server) {
            let resolving = Resolving {
                origin,
                doc: cursor.doc,
                revision: cursor.revision,
                accepted,
                span,
                applied,
                source: key.clone(),
                command: command.clone(),
            };
            let feature = Feature::ResolveCompletion(Box::new(resolving));
            waiting = self.request_lsp_to(cursor.doc, key.clone(), feature, move |_, _| {
                Some(Request::Resolve(Box::new(request.clone())))
            });
        }
        if !waiting && let Some((key, _)) = &server {
            self.execute_completion_command(cursor.doc, key, command);
        }
    }

    /// 候选的编辑应用之后，按给出候选的服务器的会话执行候选附带的命令。
    ///
    /// 只执行服务器在 `executeCommandProvider.commands` 中声明的命令，其余命令不发给服务器。
    /// 命令发出之前先发出文档尚未同步的修改，使服务器基于插入后的文本计算结果。
    fn execute_completion_command(
        &mut self,
        id: DocumentId,
        key: &ServerKey,
        command: Option<ServerCommand>,
    ) {
        let Some(command) = command else {
            return;
        };
        let owner = self.lsp_owner();
        let hub = self.lsp_hub();
        let mut hub = hub.borrow_mut();
        let declared = hub
            .get(key)
            .filter(|server| !server.stopping)
            .and_then(|server| server.caps.as_ref())
            .is_some_and(|caps| caps.interactive.commands.contains(&command.name));
        if !declared {
            return;
        }
        let Some(doc) = (self.editor.document_mut(id))
            .filter(|doc| doc.lsp_attached() && !doc.in_provisional())
        else {
            return;
        };
        let Some(record) = (self.lsp.sessions.get_mut(key))
            .and_then(|session| session.documents.get_mut(&doc.id))
            .filter(|record| doc.lsp_attached_to(record.server))
        else {
            return;
        };
        if record.revision != doc.revision
            && let Some(client) = hub.get(key).and_then(|server| server.client.as_ref())
        {
            send_changes(client, doc, record);
        }
        let request = Request::Interactive(InteractiveRequest::Execute(command));
        hub.request(key, owner, record.uri.clone(), doc.revision, request);
    }

    /// 用一个事务应用候选的主编辑和已有的附加修改。有多个光标时每个光标处都应用主编辑，见
    /// [`peer_span`]。
    ///
    /// 返回接受时的全文、主编辑在其中的字符范围，以及应用之后的文档版本；没有改变文本时
    /// 版本为 `None`。
    fn apply_lsp_completion(
        &mut self,
        origin: &Origin,
        cursor: Cursor,
        item: CompletionItem,
        allow_clipboard: bool,
    ) -> Option<(Rope, std::ops::Range<usize>, Option<u64>)> {
        let encoding = origin.encoding;
        let doc = self.editor.active_mut().filter(|doc| {
            doc.id == cursor.doc
                && doc.revision == cursor.revision
                && doc.selection.head == cursor.head
                && doc.extra_selections().len() == cursor.extras
                && doc.readonly_reason().is_none()
        })?;
        let rope = doc.text().rope()?.clone();
        let line_ending = doc.line_ending;
        let main = match item.text_edit {
            Some(CompletionEdit::Replace(edit)) => Some(edit),
            Some(CompletionEdit::InsertReplace {
                insert, new_text, ..
            }) => Some(TextEdit {
                range: insert,
                new_text,
            }),
            None => None,
        };
        let (span, inserted) = if let Some(edit) = main {
            let mut span = encoding.char_range(&origin.text, edit.range)?;
            if span.start > origin.cursor.head {
                span.start += origin.extra;
            }
            if span.end >= origin.cursor.head {
                span.end += origin.extra;
            }
            let shift = cursor.before * origin.extra;
            (span.start + shift..span.end + shift, edit.new_text)
        } else {
            (
                cursor.start..cursor.head,
                item.insert_text.unwrap_or(item.label),
            )
        };
        let snippet = item.insert_text_format == Some(2);
        let mut combined = Vec::with_capacity(item.additional_text_edits.len() + 1);
        for edit in item.additional_text_edits {
            let at = origin.additional(edit.range)?;
            combined.push(protocol_edit(&rope, encoding, at, edit.new_text)?);
        }
        let other = edits::changes(&rope, encoding, line_ending, combined.clone())?;
        if snippet {
            if allow_clipboard {
                self.insert_code_snippet(&inserted, Some(span.clone()), other)?;
            } else {
                self.insert_code_snippet_without_clipboard(&inserted, Some(span.clone()), other)?;
            }
            let doc = self.editor.active()?;
            self.lsp.completion.seen = Some(completion_position(doc));
            return Some((
                rope,
                span,
                (doc.revision != cursor.revision).then_some(doc.revision),
            ));
        }
        let inserted =
            winc_editor::normalize_newlines(&inserted, line_ending.as_str()).into_owned();
        let (inserted, caret) = without_placeholder(inserted, doc.highlighter.language());
        let mut spans: Vec<_> = (doc.extra_selections().iter())
            .map(|peer| peer_span(&rope, cursor.head, &span, peer.head))
            .collect();
        let primary = cursor.before.min(spans.len());
        spans.insert(primary, span.clone());
        let mut extra_after = cursors::carets(&spans, &other, inserted.chars().count(), caret);
        let after = extra_after.remove(primary);
        for at in spans {
            combined.push(protocol_edit(&rope, encoding, at, inserted.clone())?);
        }
        let changes = edits::changes(&rope, encoding, line_ending, combined)?;
        let mut transaction = Transaction::new(changes, doc.selection, after, EditKind::Other);
        transaction.extra_before = doc.extra_selections().to_vec();
        transaction.extra_after = extra_after;
        doc.apply(transaction);
        let applied = (doc.revision != cursor.revision).then_some(doc.revision);
        self.lsp.completion.seen = Some(completion_position(doc));
        self.relayout();
        self.request_redraw();
        Some((rope, span, applied))
    }

    /// 合并延迟补齐的字段，并在接受候选时的位置仍有效时插入片段。
    pub(super) fn lsp_snippet_resolved(
        &mut self,
        pending: ResolvingSnippet,
        from: PositionEncoding,
        resolved: Option<CompletionItem>,
    ) {
        let ResolvingSnippet {
            origin,
            cursor,
            mut item,
            source,
        } = pending;
        if self.completion_cursor() != Some(cursor) {
            return;
        }
        if let Some(resolved) =
            resolved.and_then(|resolved| converted(resolved, &origin.text, from, origin.encoding))
        {
            item.text_edit = item.text_edit.or(resolved.text_edit);
            item.insert_text = item.insert_text.or(resolved.insert_text);
            item.command = resolved.command.or(item.command);
            if item.additional_text_edits.is_empty() {
                item.additional_text_edits = resolved.additional_text_edits;
            }
        }
        let command = item.command.clone();
        if self
            .apply_lsp_completion(&origin, cursor, item, true)
            .is_some()
        {
            self.execute_completion_command(cursor.doc, &source, command);
        }
    }

    /// 应用延迟补充的附加修改，随后执行候选的命令。应答中没有命令或应答失败时使用候选原有的命令。
    pub(super) fn lsp_completion_resolved(
        &mut self,
        mut resolving: Resolving,
        from: PositionEncoding,
        mut item: Option<CompletionItem>,
    ) {
        let command = item
            .as_mut()
            .and_then(|item| item.command.take())
            .or_else(|| resolving.command.take());
        // 命令参数由服务器解释，无法像附加编辑的位置一样映射过其后的修改（包括撤销）。
        let command_revision = resolving.applied.unwrap_or(resolving.revision);
        let command = command.filter(|_| {
            self.editor
                .document(resolving.doc)
                .is_some_and(|doc| doc.revision == command_revision)
        });
        if let Some(item) = item {
            self.apply_resolved_edits(&resolving, from, item);
        }
        self.execute_completion_command(resolving.doc, &resolving.source, command);
    }

    /// 应用服务器延迟补充的附加修改，范围逐次映射过接受候选之后的每一次修改。
    ///
    /// 其间有多个光标的修改时按覆盖各处的一个范围换算。范围与其中某次修改相交、其间的修改无法
    /// 换算（重新读取），或与主编辑重叠时丢弃整组附加修改，不修改文档。
    fn apply_resolved_edits(
        &mut self,
        resolving: &Resolving,
        from: PositionEncoding,
        item: CompletionItem,
    ) -> Option<()> {
        if item.additional_text_edits.is_empty() {
            return None;
        }
        let encoding = resolving.origin.encoding;
        let item = converted(item, &resolving.origin.text, from, encoding)?;
        let doc = self.editor.document_mut(resolving.doc).filter(|doc| {
            doc.lsp_attached()
                && doc.readonly_reason().is_none()
                // 撤销后追加编辑会清空重做记录。
                && (doc.revision == resolving.revision || doc.history.redo_origin().is_none())
        })?;
        let rope = doc.text().rope()?;
        let since = (doc.byte_edits_since(resolving.revision))
            .or_else(|| Some(vec![doc.byte_span_since(resolving.revision)?]))?;
        let mut edits = Vec::with_capacity(item.additional_text_edits.len());
        for edit in item.additional_text_edits {
            let at = resolving.origin.additional(edit.range)?;
            if at.start < resolving.span.end && at.end > resolving.span.start {
                return None;
            }
            let at = map_through(&resolving.accepted, rope, &since, at)?;
            edits.push(protocol_edit(rope, encoding, at, edit.new_text)?);
        }
        let changes = edits::changes(rope, encoding, doc.line_ending, edits)?;
        if changes.is_empty() {
            return None;
        }
        let shift = |selection| winc_core::edit::shift_selection(selection, &changes);
        let after = shift(doc.selection);
        let extra_before = doc.extra_selections().to_vec();
        let extra_after = extra_before.iter().copied().map(shift).collect();
        let mut transaction = Transaction::new(changes, doc.selection, after, EditKind::Other);
        transaction.extra_before = extra_before;
        transaction.extra_after = extra_after;
        if resolving.applied == Some(doc.revision) {
            doc.amend(transaction);
        } else {
            doc.apply(transaction);
        }
        if self
            .lsp
            .completion
            .seen
            .is_some_and(|(id, ..)| id == resolving.doc)
            && let Some(doc) = self.editor.document(resolving.doc)
        {
            self.lsp.completion.seen = Some(completion_position(doc));
        }
        self.relayout();
        self.request_redraw();
        Some(())
    }
}

/// 把候选 `item` 中按编码 `from` 给出的范围改写为编码 `to` 的写法；范围不在请求时的文本 `text`
/// 中时返回 `None`。
fn converted(
    mut item: CompletionItem,
    text: &Rope,
    from: PositionEncoding,
    to: PositionEncoding,
) -> Option<CompletionItem> {
    if from == to {
        return Some(item);
    }
    let convert = |range| from.convert(text, range, to);
    match &mut item.text_edit {
        Some(CompletionEdit::Replace(edit)) => edit.range = convert(edit.range)?,
        Some(CompletionEdit::InsertReplace {
            insert, replace, ..
        }) => {
            *insert = convert(*insert)?;
            *replace = convert(*replace)?;
        }
        None => {}
    }
    for edit in &mut item.additional_text_edits {
        edit.range = convert(edit.range)?;
    }
    Some(item)
}

/// 返回实际插入的文字，以及插入后光标在其中的位置（字符数），通常是末尾。
///
/// 客户端声明不支持代码片段时，部分服务器的指令候选仍带属性值占位符：标记语言中以 `="$1"`
/// 结尾的文字去掉占位符，光标放在引号中。其他语言中 `$1` 是普通内容。
fn without_placeholder(mut text: String, language: &winc_syntax::Language) -> (String, usize) {
    let quoted = language.tag_indent && text.ends_with("=\"$1\"");
    if quoted {
        text.truncate(text.len() - "$1\"".len());
        text.push('"');
    }
    let caret = text.chars().count() - usize::from(quoted);
    (text, caret)
}

/// 把文本中的字符范围换算为协议编辑。
fn protocol_edit(
    rope: &Rope,
    encoding: PositionEncoding,
    at: std::ops::Range<usize>,
    new_text: String,
) -> Option<TextEdit> {
    Some(TextEdit {
        range: winc_lsp::Range {
            start: encoding.position(rope, at.start)?,
            end: encoding.position(rope, at.end)?,
        },
        new_text,
    })
}

/// 把旧文本 `before` 中的字符范围映射到依次经过 `edits` 修改后的文本 `now`。
///
/// 对每次修改：范围位于其前时不变，位于其后时按增减的字节数平移，与它相交时返回 `None`。
/// `edits` 为空表示其间没有修改。
fn map_through(
    before: &Rope,
    now: &Rope,
    edits: &[ByteEdit],
    at: std::ops::Range<usize>,
) -> Option<std::ops::Range<usize>> {
    let mut start = before.try_char_to_byte(at.start).ok()?;
    let mut end = before.try_char_to_byte(at.end).ok()?;
    for edit in edits {
        if end <= edit.old.start {
            continue;
        }
        if start < edit.old.end {
            return None;
        }
        let grown = edit.new.end as isize - edit.old.end as isize;
        start = start.checked_add_signed(grown)?;
        end = end.checked_add_signed(grown)?;
    }
    Some(now.try_byte_to_char(start).ok()?..now.try_byte_to_char(end).ok()?)
}

/// 按列表的候选重新计算 `starts` 与 `filter_starts`。
fn index_filter_starts(list: &mut List) {
    let at: Vec<usize> = (list.items.iter().zip(&list.filters))
        .map(|(item, filter)| filter_start(item, filter, &list.text, list.encoding, list.cursor))
        .collect();
    let mut starts = at.clone();
    starts.sort_unstable();
    starts.dedup();
    list.filter_starts = (at.iter())
        .map(|at| starts.binary_search(at).unwrap_or_default())
        .collect();
    list.starts = starts;
}

fn completion_position(doc: &Document) -> Position {
    let extras = doc.extra_selections().len();
    (doc.id, doc.revision, doc.selection.head, extras)
}

fn identifier_char(ch: char) -> bool {
    ch.is_alphanumeric() || matches!(ch, '_' | '$')
}

/// 返回候选筛选文字在文本中的起点（字符位置）。
///
/// 取候选编辑范围的起点（插入与替换并存时取插入范围）。编辑范围早于当前标识符起点时，仅在筛选
/// 文字包含这段前导字符时才从编辑范围起点开始比较（如 `.log`、`v-if`），否则仍从当前标识符起
/// 点比较（如 `clangd` 把 `p.` 改为 `p->a` 时 `filterText` 只含成员名）。候选没有编辑、范围无
/// 法换算、起点晚于光标或距光标超过 `PREFIX_CHARS` 个字符时，取已输入前缀的起点。
fn filter_start(
    item: &CompletionItem,
    filter: &str,
    text: &Rope,
    encoding: PositionEncoding,
    cursor: Cursor,
) -> usize {
    let range = match &item.text_edit {
        Some(CompletionEdit::Replace(edit)) => edit.range,
        Some(CompletionEdit::InsertReplace { insert, .. }) => *insert,
        None => return cursor.start,
    };
    encoding
        .char_range(text, range)
        .map(|at| at.start)
        .filter(|&start| {
            start <= cursor.head
                && cursor.head - start <= PREFIX_CHARS
                && (start >= cursor.start
                    || text
                        .get_slice(start..cursor.start)
                        .is_some_and(|lead| filter.starts_with(&lead.to_string().to_lowercase())))
        })
        .unwrap_or(cursor.start)
}

/// 返回排序字段，没有字段时按候选的名称排序。
fn order(item: &CompletionItem) -> &str {
    item.sort_text.as_deref().unwrap_or(&item.label)
}

/// 返回列表行中紧随名称的补充和靠右的类型，均折叠为一行。名称旁只放参数列表和附注，类型、
/// 返回类型和来源一律靠右。
///
/// 靠右依次取 `labelDetails.description`、`labelDetails.detail` 中的类型（见 [`split_suffix`]）和
/// `detail` 中的返回类型（见 [`short_type`]）；完整的签名只在说明卡片中显示。与名称旁相同时
/// 不重复显示。
fn row_texts(
    label_details: Option<&CompletionLabelDetails>,
    detail: Option<&str>,
) -> (String, String) {
    let (suffix, kind) = label_details
        .and_then(|details| details.detail.as_deref())
        .map(split_suffix)
        .unwrap_or_default();
    let description = label_details
        .and_then(|details| details.description.as_deref())
        .filter(|text| !text.trim().is_empty())
        .map(collapse);
    let suffix = capped(suffix);
    let right = description
        .or(Some(kind).filter(|text| !text.is_empty()))
        .or_else(|| detail.map(|text| short_type(&collapse(text)).to_owned()))
        .map(capped)
        .filter(|text| *text != suffix.trim())
        .unwrap_or_default();
    (suffix, right)
}

/// `labelDetails.detail` 中附注的开头：别名、引入路径、所属 trait、将补充的内容和常量的值。有的
/// 服务器不写前导空格，且几条附注连写。
const NOTES: [&str; 5] = ["(alias ", "(use ", "(as ", "(adds ", "= "];

/// 把 `labelDetails.detail` 分为留在名称旁的部分和类型，两者都可能为空。
///
/// 附注（见 [`NOTES`]，或空格加圆括号开头）整段留在名称旁，与名称隔一个空格。以参数列表开头
/// 时是签名：参数列表紧贴名称，其后是返回类型。`!`、`?` 起首的记号紧贴名称。其余是类型：服务器
/// 按协议在名称后直接拼接，有无前导空格不一，放在名称旁难以与名称区分。
fn split_suffix(text: &str) -> (String, String) {
    let body = collapse(text);
    let spaced = text.starts_with(char::is_whitespace) && body.starts_with('(');
    if spaced || NOTES.iter().any(|note| body.starts_with(note)) {
        return (format!(" {body}"), String::new());
    }
    if body.starts_with(['!', '?']) {
        return (body, String::new());
    }
    match params_end(&body).filter(|_| !text.starts_with(char::is_whitespace)) {
        Some(end) => {
            let rest = body[end..].trim_start();
            let rest = (["->", "=>", ":"].iter())
                .find_map(|mark| rest.strip_prefix(mark))
                .unwrap_or(rest);
            (body[..end].to_owned(), rest.trim().to_owned())
        }
        None => {
            let kind = body.strip_prefix(':').unwrap_or(&body);
            (String::new(), kind.trim().to_owned())
        }
    }
}

/// 返回 `text` 开头的参数列表（连同其前的类型形参）的结束位置；不以参数列表开头时为 `None`。
///
/// `<…>` 单独出现时是类型实参，同样算作参数列表；`[…]` 之后紧接圆括号时才是类型形参，否则是
/// 切片、数组等类型。
fn params_end(text: &str) -> Option<usize> {
    // 从开头的括号起找到与之配对的一个；`->`、`=>` 中的 `>` 不是括号。
    let close = |text: &str, open: char, shut: char| {
        let mut depth = 0usize;
        let mut previous = ' ';
        for (at, c) in text.char_indices() {
            if c == open {
                depth += 1;
            } else if c == shut && !(shut == '>' && matches!(previous, '-' | '=')) {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(at + 1);
                }
            }
            previous = c;
        }
        None
    };
    match text.chars().next()? {
        '(' => close(text, '(', ')'),
        open @ ('<' | '[') => {
            let angle = open == '<';
            let end = close(text, open, if angle { '>' } else { ']' })?;
            let rest = &text[end..];
            match rest.starts_with('(').then(|| close(rest, '(', ')')) {
                Some(params) => params.map(|params| end + params),
                None => angle.then_some(end),
            }
        }
        _ => None,
    }
}

/// 返回签名 `signature`（已折叠为一行）中的返回类型；不是签名时原样返回。
///
/// 括号外第一个 `->` 或 `=>` 之后为返回类型；没有箭头时取括号外最后一对圆括号之后的部分，去掉开头的
/// `:`（如 `(method) f(a: string): number`、`func(a int) string`）。没有返回类型的签名返回空串。
/// 尖括号计入嵌套，`Option<(i32, i32)>` 这类类型中的圆括号不视为参数列表。
fn short_type(signature: &str) -> &str {
    let mut depth = 0usize;
    let mut after_params = None;
    let mut previous = ' ';
    for (at, c) in signature.char_indices() {
        match c {
            '>' if depth == 0 && matches!(previous, '-' | '=') => {
                return signature[at + 1..].trim();
            }
            // 括号内的箭头属于参数或类型参数，不改变嵌套层数。
            '>' if matches!(previous, '-' | '=') => {}
            '(' | '[' | '{' | '<' => depth += 1,
            ')' | ']' | '}' | '>' => {
                depth = depth.saturating_sub(1);
                if c == ')' && depth == 0 {
                    after_params = Some(at + 1);
                }
            }
            _ => {}
        }
        previous = c;
    }
    match after_params {
        Some(at) => {
            let rest = signature[at..].trim_start();
            rest.strip_prefix(':').unwrap_or(rest).trim()
        }
        None => signature,
    }
}

/// 把连续的空白（包括换行）折叠为一个空格，去掉首尾空白。
fn collapse(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// 最多保留 `text` 的前 [`ROW_DETAIL_CHARS`] 个字符。
fn capped(mut text: String) -> String {
    if let Some((end, _)) = text.char_indices().nth(ROW_DETAIL_CHARS) {
        text.truncate(end);
    }
    text
}

/// 把协议中的候选类别归入大纲使用的符号种类，列表与大纲中同类名字的图标相同。
///
/// 依据协议的 `CompletionItemKind`：方法为方法，函数和构造函数为函数，模块为模块，类、接口、
/// 枚举、结构体和类型参数为类型，代码片段为方括号图标，其余（字段、变量、常量、关键字等）为变量。
pub(crate) fn symbol_kind(kind: Option<u32>) -> SymbolKind {
    match kind {
        Some(2) => SymbolKind::Method,
        Some(3 | 4) => SymbolKind::Function,
        Some(9) => SymbolKind::Module,
        Some(7 | 8 | 13 | 22 | 25) => SymbolKind::Type,
        Some(SNIPPET_KIND) => SymbolKind::Section,
        _ => SymbolKind::Variable,
    }
}

/// 按顺序模糊匹配小写查询 `query` 与小写候选 `lower`（`raw` 为原大小写用于识别驼峰边界），
/// 命中时返回匹配质量得分，越高越靠前；不匹配时返回 `None`。
///
/// 全程零堆分配：ASCII 标识符走字节线性扫描，非 ASCII 回退到字符扫描。
fn fuzzy_score(query: &str, lower: &str, raw: &str) -> Option<i32> {
    if query.is_empty() {
        return Some(0);
    }
    if query.len() > lower.len() {
        return None;
    }
    if lower == query {
        return Some(10_000);
    }
    let mut score = if lower.starts_with(query) { 4_000 } else { 0 };
    let mut prev: Option<usize> = None;
    let mut streak = 0_i32;
    let mut step = |at: usize, boundary: bool| {
        if boundary {
            score += 30;
        }
        match prev {
            Some(p) if at - p == 1 => {
                streak += 1;
                score += 20 + streak.min(8) * 5;
            }
            Some(p) => {
                streak = 0;
                score -= ((at - p - 1) as i32).min(32);
            }
            None => score -= (at as i32).min(32) * 2,
        }
        prev = Some(at);
    };
    if query.is_ascii() && lower.is_ascii() && raw.len() == lower.len() {
        let (l, r, mut pos) = (lower.as_bytes(), raw.as_bytes(), 0_usize);
        for &ch in query.as_bytes() {
            let at = pos + l[pos..].iter().position(|&b| b == ch)?;
            let boundary = at == 0
                || !r[at - 1].is_ascii_alphanumeric()
                || (r[at].is_ascii_uppercase() && r[at - 1].is_ascii_lowercase());
            step(at, boundary);
            pos = at + 1;
        }
        return Some(score);
    }
    let mut lower_chars = lower.chars().enumerate();
    let mut prev_char: Option<char> = None;
    for qch in query.chars() {
        let (at, before) = lower_chars.by_ref().find_map(|(at, lch)| {
            let before = prev_char;
            prev_char = Some(lch);
            (lch == qch).then_some((at, before))
        })?;
        step(at, at == 0 || before.is_some_and(|c| !c.is_alphanumeric()));
    }
    Some(score)
}

#[cfg(test)]
mod tests;
