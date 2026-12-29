//! 代码插件参与补全列表：向插件发出请求，把应答并入语言服务器的列表，以及候选的来源标记。
//!
//! 不转换服务器候选的插件与服务器同时被询问，先到的先显示，后到的并入已打开的列表。转换服务
//! 候选的插件在服务器的列表到达后被询问，列表在应答或超时之前不显示。

use std::collections::VecDeque;

use winc_lsp::{Markup, MarkupKind};

use super::*;
use crate::app::plugins::code::completion::{
    Ask, Entry, MAX_SENT, Reply, TIMEOUT, TRANSFORM_TIMEOUT,
};

/// 候选的来源。
#[derive(Clone)]
pub(super) enum Source {
    /// 语言服务器及其位置编码。
    Server(Rc<ServerKey>, PositionEncoding),
    /// 代码插件，值为插件标识。
    Plugin(Arc<str>),
}

/// 一个候选及其在列表中各并行数组里的内容。
struct Slot {
    item: CompletionItem,
    source: Source,
    filter: String,
    resolved: bool,
}

/// 发给插件、尚未应答的补全请求。
struct Asked {
    plugin: Arc<str>,
    /// 插件进程的启动序号与请求序号。
    call: (u64, u64),
    /// 超过这个时刻仍没有应答时放弃等待。
    deadline: Instant,
    /// 请求依据的光标和全文。
    cursor: Cursor,
    text: Rope,
    /// 是否属于转换服务器候选的 [`Chain`]。
    chained: bool,
}

/// 插件已应答、尚未并入列表的候选。
struct Offer {
    plugin: Arc<str>,
    cursor: Cursor,
    reply: Reply,
}

type SelectedRow = (String, Option<u32>);

/// 依次交给各转换插件处理的语言服务器列表，处理完才显示。
struct Chain {
    held: List,
    trigger: CompletionTrigger,
    /// 转换开始前列表中已选中的候选。
    selected: Option<SelectedRow>,
    /// 等待转换期间用户是否用方向键移动过列表选中项。
    selection_moved: bool,
    /// 尚未询问的转换插件。
    rest: VecDeque<Arc<str>>,
    /// 超过这个时刻仍未处理完时按已有的结果显示。
    deadline: Instant,
}

/// 插件参与补全的状态。
#[derive(Default)]
pub(super) struct PluginState {
    asked: Vec<Asked>,
    offers: Vec<Offer>,
    /// 等待语言服务器的列表再询问的转换插件，及请求时的光标和触发方式。
    awaiting: Option<(Cursor, CompletionTrigger, VecDeque<Arc<str>>)>,
    chain: Option<Chain>,
}

impl List {
    pub(super) fn empty(cursor: Cursor, text: Rope, serial: u64, trigger_character: bool) -> Self {
        Self {
            cursor,
            text,
            encoding: PositionEncoding::Utf16,
            incomplete: false,
            has_lsp: false,
            items: Vec::new(),
            sources: Vec::new(),
            filters: Vec::new(),
            starts: Vec::new(),
            filter_starts: Vec::new(),
            serial,
            resolved: Vec::new(),
            snippets: Vec::new(),
            snippet_generation: 0,
            manifest: Vec::new(),
            trigger_character,
        }
    }
}

impl PluginState {
    /// 是否有等待插件应答或等待询问的请求。
    pub(super) fn busy(&self) -> bool {
        !self.asked.is_empty() || self.awaiting.is_some() || self.chain.is_some()
    }

    /// 放弃尚未等到语言服务器结果的转换插件列表。
    pub(super) fn clear_awaiting(&mut self) {
        self.awaiting = None;
    }

    /// 记录用户在转换链等待期间主动移动了补全列表选中项。
    fn note_selection_moved(&mut self) {
        if let Some(chain) = &mut self.chain {
            chain.selection_moved = true;
        }
    }

    /// 列表因继续输入重新筛选后重置方向键移动标记。
    pub(super) fn reset_selection_moved(&mut self) {
        if let Some(chain) = &mut self.chain {
            chain.selection_moved = false;
        }
    }

    /// 正在等待转换的候选列表是否仍与当前输入的光标 `cursor` 兼容。
    pub(super) fn chain_grows(&self, doc: &Document, cursor: Cursor) -> bool {
        (self.chain.as_ref()).is_some_and(|chain| growth(doc, &chain.held, cursor).is_some())
    }
}

/// 把插件的候选 `entry` 换算为按 `encoding` 给出范围的协议候选，范围不在 `text` 中时返回 `None`。
fn item_of(entry: &Entry, text: &Rope, encoding: PositionEncoding) -> Option<CompletionItem> {
    let mut item = CompletionItem::new(entry.label.clone());
    item.kind = entry.kind;
    item.detail = entry.detail.clone();
    item.documentation = (entry.documentation.clone()).map(|value| Markup {
        kind: MarkupKind::Markdown,
        value,
    });
    item.filter_text = entry.filter_text.clone();
    item.sort_text = entry.sort_text.clone();
    item.insert_text_format = entry.snippet.then_some(2);
    match &entry.range {
        Some(range) => {
            let inserted = (entry.insert_text.clone()).unwrap_or_else(|| entry.label.clone());
            let edit = protocol_edit(text, encoding, range.clone(), inserted)?;
            item.text_edit = Some(CompletionEdit::Replace(edit));
        }
        None => item.insert_text = entry.insert_text.clone(),
    }
    for (range, new_text) in &entry.additional {
        let edit = protocol_edit(text, encoding, range.clone(), new_text.clone())?;
        item.additional_text_edits.push(edit);
    }
    Some(item)
}

/// 取出列表中各并行数组的内容。
fn take_slots(list: &mut List) -> Vec<Slot> {
    let items = std::mem::take(&mut list.items);
    let sources = std::mem::take(&mut list.sources);
    let filters = std::mem::take(&mut list.filters);
    let resolved = std::mem::take(&mut list.resolved);
    let parts = items.into_iter().zip(sources).zip(filters).zip(resolved);
    parts
        .map(|(((item, source), filter), resolved)| Slot {
            item,
            source,
            filter,
            resolved,
        })
        .collect()
}

/// 把 `slots` 写回列表的各并行数组。
fn put_slots(list: &mut List, slots: Vec<Slot>) {
    for slot in slots {
        list.items.push(slot.item);
        list.sources.push(slot.source);
        list.filters.push(slot.filter);
        list.resolved.push(slot.resolved);
    }
    super::index_filter_starts(list);
}

/// 把插件的候选 `entries` 按排序文字并入 `base`：每个插件候选排在第一个排序文字更大的候选之前，
/// 排序文字相同时在其后。`base` 的顺序不变。
fn insert_entries(
    base: Vec<Slot>,
    plugin: &Arc<str>,
    entries: &[Entry],
    (text, encoding): (&Rope, PositionEncoding),
) -> Vec<Slot> {
    let mut ours: Vec<Slot> = (entries.iter())
        .filter_map(|entry| item_of(entry, text, encoding))
        .map(|item| Slot {
            filter: item
                .filter_text
                .as_deref()
                .unwrap_or(&item.label)
                .to_lowercase(),
            item,
            source: Source::Plugin(Arc::clone(plugin)),
            resolved: true,
        })
        .collect();
    ours.sort_by(|a, b| order(&a.item).cmp(order(&b.item)));
    let mut merged = Vec::with_capacity(base.len() + ours.len());
    let mut ours = ours.into_iter().peekable();
    for slot in base {
        while let Some(next) = ours.next_if(|next| order(&next.item) < order(&slot.item)) {
            merged.push(next);
        }
        merged.push(slot);
    }
    merged.extend(ours);
    merged
}

/// 按插件 `plugin` 的应答 `reply` 处理转换模式下保留的列表：只保留 `keep` 指出的服务器候选，
/// 再并入插件自己的候选。
fn apply_transform(held: &mut List, plugin: &Arc<str>, reply: &Reply) {
    let mut slots = take_slots(held);
    if let Some(keep) = &reply.keep {
        let tail = slots.split_off(slots.len().min(MAX_SENT));
        let mut pool: Vec<Option<Slot>> = slots.into_iter().map(Some).collect();
        slots = (keep.iter())
            .filter_map(|&index| pool.get_mut(index)?.take())
            .chain(tail)
            .collect();
    }
    let slots = insert_entries(slots, plugin, &reply.items, (&held.text, held.encoding));
    put_slots(held, slots);
    held.incomplete |= reply.incomplete;
}

impl App {
    /// 当前文档是否有插件声明参与补全。
    pub(in crate::app) fn completion_plugin_declared(&self) -> bool {
        (self.editor.active()).is_some_and(|doc| self.code_completion_declared(doc))
    }

    /// 取消尚未应答的插件请求，不保留已收到的候选。
    pub(in crate::app::lsp) fn clear_completion_plugins(&mut self) {
        self.lsp.completion.plugin.offers.clear();
        self.cancel_completion_plugins();
    }

    /// 取消尚未应答的插件请求和等待询问的插件。
    fn cancel_completion_plugins(&mut self) {
        let state = &mut self.lsp.completion.plugin;
        let asked = std::mem::take(&mut state.asked);
        (state.awaiting, state.chain) = (None, None);
        for item in asked {
            self.code_completion_cancel(&item.plugin, item.call);
        }
    }

    /// 取消正在转换服务器候选的插件链，保留其他仍在进行的非转换请求。
    pub(super) fn cancel_completion_chain(&mut self) {
        let state = &mut self.lsp.completion.plugin;
        if state.chain.take().is_none() {
            return;
        }
        let (chained, rest): (Vec<Asked>, Vec<Asked>) = std::mem::take(&mut state.asked)
            .into_iter()
            .partition(|a| a.chained);
        state.asked = rest;
        for item in chained {
            self.code_completion_cancel(&item.plugin, item.call);
        }
    }

    /// 向参与当前文档补全的插件询问 `cursor` 处的候选，取代之前的请求。`servers` 为真时转换
    /// 候选的插件等语言服务器的列表到达后再询问。
    pub(super) fn ask_completion_plugins(
        &mut self,
        cursor: Cursor,
        trigger: &CompletionTrigger,
        servers: bool,
    ) {
        self.cancel_completion_plugins();
        let Some((providers, text)) = (self.editor.active())
            .filter(|doc| doc.id == cursor.doc && doc.revision == cursor.revision)
            .and_then(|doc| {
                let text = doc.text().rope()?.clone();
                Some((self.code_completion_providers(doc), text))
            })
        else {
            return;
        };
        let mut awaiting = VecDeque::new();
        for provider in providers {
            let plugin: Arc<str> = Arc::from(provider.name);
            if provider.transform && servers {
                awaiting.push_back(plugin);
                continue;
            }
            let (items, wait) = match provider.transform {
                true => (Some(&[][..]), TRANSFORM_TIMEOUT),
                false => (None, TIMEOUT),
            };
            let deadline = Instant::now() + wait;
            let ask = Ask {
                document: cursor.doc,
                revision: cursor.revision,
                text: &text,
                head: cursor.head,
                trigger,
                items,
            };
            self.send_completion_ask(&plugin, &ask, (cursor, deadline, false));
        }
        if !awaiting.is_empty() {
            self.lsp.completion.plugin.awaiting = Some((cursor, trigger.clone(), awaiting));
        }
    }

    /// 发出请求 `ask` 并记下，返回插件是否接收了请求。
    fn send_completion_ask(
        &mut self,
        plugin: &Arc<str>,
        ask: &Ask<'_>,
        (cursor, deadline, chained): (Cursor, Instant, bool),
    ) -> bool {
        let Some(call) = self.code_completion_ask(plugin, ask) else {
            return false;
        };
        self.lsp.completion.plugin.asked.push(Asked {
            plugin: Arc::clone(plugin),
            call,
            deadline,
            cursor,
            text: ask.text.clone(),
            chained,
        });
        true
    }

    /// 语言服务器的列表 `list` 到达：有等待它的转换插件时交给它们处理并返回 `None`，处理完
    /// 才显示。否则原样返回。
    pub(super) fn hold_for_transform(
        &mut self,
        list: List,
        selected: Option<(String, Option<u32>)>,
    ) -> Option<List> {
        let Some((at, trigger, rest)) = self.lsp.completion.plugin.awaiting.take() else {
            return Some(list);
        };
        if at != list.cursor {
            return Some(list);
        }
        let deadline = Instant::now() + TRANSFORM_TIMEOUT;
        let chain = Chain {
            held: list,
            trigger,
            selected,
            selection_moved: false,
            rest,
            deadline,
        };
        self.next_transform(chain).map(|(held, _, _)| held)
    }

    /// 没有语言服务器给出候选：等待它们的转换插件改为不带候选的询问。
    pub(super) fn ask_awaiting_plugins(&mut self, cursor: Cursor) {
        let Some((at, trigger, rest)) = self.lsp.completion.plugin.awaiting.take() else {
            return;
        };
        let Some(text) = (self.editor.active()).and_then(|doc| doc.text().rope().cloned()) else {
            return;
        };
        if (at.doc, at.start) != (cursor.doc, cursor.start) || cursor.head < at.head {
            return;
        }
        for plugin in &rest {
            let ask = Ask {
                document: cursor.doc,
                revision: cursor.revision,
                text: &text,
                head: cursor.head,
                trigger: &trigger,
                items: Some(&[]),
            };
            let deadline = Instant::now() + TRANSFORM_TIMEOUT;
            self.send_completion_ask(plugin, &ask, (cursor, deadline, false));
        }
    }

    /// 记录用户在转换链等待期间主动移动了补全列表选中项。
    pub(in crate::app) fn note_completion_selection_moved(&mut self) {
        self.lsp.completion.plugin.note_selection_moved();
    }

    /// 询问 `chain` 中下一个转换插件。没有可询问的插件时返回处理完的列表，否则等待应答。
    fn next_transform(&mut self, mut chain: Chain) -> Option<(List, Option<SelectedRow>, bool)> {
        while let Some(plugin) = chain.rest.pop_front() {
            let held = &chain.held;
            let ask = Ask {
                document: held.cursor.doc,
                revision: held.cursor.revision,
                text: &held.text,
                head: held.cursor.head,
                trigger: &chain.trigger,
                items: Some(&held.items),
            };
            if self.send_completion_ask(&plugin, &ask, (held.cursor, chain.deadline, true)) {
                self.lsp.completion.plugin.chain = Some(chain);
                return None;
            }
        }
        Some((chain.held, chain.selected, chain.selection_moved))
    }

    /// 显示转换完成的列表 `list`，光标仍在同一标识符的连续输入中时筛选并恢复选中项。
    fn show_held(&mut self, list: List, selected: Option<SelectedRow>, selection_moved: bool) {
        let Some(current) = self.completion_cursor() else {
            return;
        };
        let usable =
            (self.editor.active()).is_some_and(|doc| growth(doc, &list, current).is_some());
        if !usable {
            return;
        }
        let selected = if (selection_moved || self.preview.markdown.suggest.selected > 0)
            && matches!(
                self.preview.markdown.suggest.at,
                Some((_, _, Kind::LanguageServer))
            ) {
            self.selected_completion_row()
        } else {
            selected.or_else(|| self.selected_completion_row_at(list.cursor))
        };
        self.install_completion_list(list, current, selected);
    }

    pub(super) fn install_completion_list(
        &mut self,
        list: List,
        current: Cursor,
        selected: Option<(String, Option<u32>)>,
    ) {
        let refresh = current.revision != list.cursor.revision && list.incomplete;
        self.lsp.completion.list = Some(list);
        self.merge_plugin_items();
        self.show_completion_rows(current);
        self.restore_completion_row(selected);
        if refresh && self.lsp.completion.due.is_none() {
            self.lsp.completion.due =
                Some((Instant::now() + DEBOUNCE, CompletionTrigger::Incomplete));
        }
    }

    /// 插件 `plugin` 的请求 `call` 是否仍在等待应答，是时返回请求时的全文、光标位置和光标处词的
    /// 范围。
    pub(in crate::app) fn lsp_completion_waiting(
        &self,
        plugin: &str,
        call: (u64, u64),
    ) -> Option<(Rope, usize, std::ops::Range<usize>)> {
        let asked = (self.lsp.completion.plugin.asked.iter())
            .find(|asked| &*asked.plugin == plugin && asked.call == call)?;
        let cursor = asked.cursor;
        Some((asked.text.clone(), cursor.head, cursor.start..cursor.head))
    }

    /// 插件 `plugin` 对请求 `call` 给出了 `outcome`，出错时没有候选可用。
    pub(in crate::app) fn lsp_completion_offered(
        &mut self,
        plugin: &str,
        call: (u64, u64),
        outcome: Result<Reply, String>,
    ) {
        let state = &mut self.lsp.completion.plugin;
        let Some(at) = (state.asked.iter()).position(|a| &*a.plugin == plugin && a.call == call)
        else {
            return;
        };
        let asked = state.asked.swap_remove(at);
        if asked.chained {
            let Some(mut chain) = state.chain.take() else {
                return;
            };
            if let Ok(reply) = &outcome {
                apply_transform(&mut chain.held, &asked.plugin, reply);
            }
            if let Some((list, selected, selection_moved)) = self.next_transform(chain) {
                self.show_held(list, selected, selection_moved);
            }
            return;
        }
        let Ok(reply) = outcome else {
            return;
        };
        let Some(current) = self.completion_cursor() else {
            return;
        };
        let usable = (self.editor.active())
            .is_some_and(|doc| growth_from(doc, asked.cursor, &asked.text, current).is_some());
        if !usable {
            return;
        }
        let state = &mut self.lsp.completion.plugin;
        state.offers.retain(|offer| offer.plugin != asked.plugin);
        state.offers.push(Offer {
            plugin: Arc::clone(&asked.plugin),
            cursor: asked.cursor,
            reply,
        });
        match &self.lsp.completion.list {
            Some(list) if list.cursor == asked.cursor => {
                let row = self.selected_completion_row();
                self.merge_plugin_items();
                self.show_completion_rows(current);
                self.restore_completion_row(row);
            }
            Some(list) if list.has_lsp || list.cursor.revision >= asked.cursor.revision => {}
            // 继续输入后重新询问的应答替换只有插件候选的旧列表，用户移动过的选中行保持选中。
            _ => {
                let moved = self.preview.markdown.suggest.selected > 0;
                let row = moved.then(|| self.selected_completion_row()).flatten();
                self.open_plugin_list(&asked);
                self.show_completion_rows(current);
                self.restore_completion_row(row);
            }
        }
    }

    /// 核对仍在等待的首次语言服务器补全请求是否已经结束，以及收到的应答起点是否仍适用于当前光标。
    pub(super) fn sync_lsp_completion_pending(&mut self, now: Instant) {
        if self.lsp.completion.lsp_pending.is_some()
            && self.lsp_running()
            && !(self.lsp.sessions.values())
                .any(|session| session.requests.contains_key(&Lane::Completion))
        {
            self.lsp.completion.lsp_pending = None;
            self.lsp.completion.plugin.clear_awaiting();
            if self.lsp.completion.due.is_none()
                && (self.lsp.completion.list.as_ref()).is_some_and(|list| !list.has_lsp)
            {
                self.lsp.completion.due = Some((now + DEBOUNCE, CompletionTrigger::Invoked));
            }
        }
    }

    pub(super) fn keep_lsp_pending(&self, doc: Option<&Document>, cursor: Cursor) -> bool {
        let Some((at, text, true)) = &self.lsp.completion.lsp_pending else {
            return false;
        };
        doc.is_some_and(|doc| growth_from(doc, *at, text, cursor).is_some())
    }

    pub(super) fn resolve_lsp_origin(
        &mut self,
        pending: Option<(Cursor, Rope)>,
        current: Cursor,
    ) -> Option<(Cursor, Rope)> {
        match pending {
            Some((origin, snapshot)) => {
                let doc = self.editor.active();
                let usable =
                    doc.is_some_and(|doc| growth_from(doc, origin, &snapshot, current).is_some());
                if !usable {
                    let keep_list = self.lsp.completion.list.as_ref().is_some_and(|list| {
                        doc.is_some_and(|doc| growth(doc, list, current).is_some())
                    });
                    if keep_list {
                        self.lsp.completion.plugin.clear_awaiting();
                    } else {
                        self.dismiss_lsp_completion();
                    }
                    return None;
                }
                Some((origin, snapshot))
            }
            None => {
                let text = (self.editor.active())
                    .and_then(|doc| doc.text().rope())
                    .cloned()?;
                Some((current, text))
            }
        }
    }

    /// 以插件的候选打开补全列表，语言服务器的列表之后到达时替换它。
    fn open_plugin_list(&mut self, asked: &Asked) {
        self.clear_completion_doc();
        self.lsp.completion.serial += 1;
        self.lsp.completion.list = Some(List::empty(
            asked.cursor,
            asked.text.clone(),
            self.lsp.completion.serial,
            self.lsp.completion.trigger_character,
        ));
        self.merge_plugin_items();
    }

    /// 把依据同一文档版本和光标的插件候选并入当前列表，替换这些插件此前并入的候选。
    pub(super) fn merge_plugin_items(&mut self) {
        let completion = &mut self.lsp.completion;
        let Some(list) = completion.list.as_mut() else {
            return;
        };
        let offers: Vec<&Offer> = (completion.plugin.offers.iter())
            .filter(|offer| offer.cursor == list.cursor)
            .collect();
        if offers.is_empty() {
            return;
        }
        // 并入候选会改变下标，旧序号的说明应答不再适用。
        completion.serial += 1;
        list.serial = completion.serial;
        let mut slots = take_slots(list);
        slots.retain(|slot| match &slot.source {
            Source::Plugin(name) => !offers.iter().any(|offer| offer.plugin == *name),
            Source::Server(..) => true,
        });
        for offer in offers {
            let place = (&list.text, list.encoding);
            slots = insert_entries(slots, &offer.plugin, &offer.reply.items, place);
            list.incomplete |= offer.reply.incomplete;
        }
        put_slots(list, slots);
    }

    /// 是否有插件依据光标 `cursor` 处的文档给出的候选。
    pub(super) fn completion_plugin_offered(&self, cursor: Cursor) -> bool {
        (self.lsp.completion.plugin.offers.iter()).any(|offer| offer.cursor == cursor)
    }

    /// 当前列表依据的是与 `cursor` 相同的请求时，返回其中选中行的名称和类别。
    pub(super) fn selected_completion_row_at(
        &self,
        cursor: Cursor,
    ) -> Option<(String, Option<u32>)> {
        let same = (self.lsp.completion.list.as_ref()).is_some_and(|list| {
            let old = list.cursor;
            (old.doc, old.start, old.revision) == (cursor.doc, cursor.start, cursor.revision)
                && (!list.has_lsp || self.preview.markdown.suggest.selected > 0)
        });
        same.then(|| self.selected_completion_row()).flatten()
    }

    /// 返回列表中选中行的名称和类别。
    pub(super) fn selected_completion_row(&self) -> Option<(String, Option<u32>)> {
        let suggest = &self.preview.markdown.suggest;
        if !matches!(suggest.at, Some((_, _, Kind::LanguageServer))) {
            return None;
        }
        match suggest.hits.get(suggest.selected)? {
            Hit::LanguageServer(row) => Some((row.label.clone(), row.kind)),
            _ => None,
        }
    }

    /// 列表重新筛选之后，让名称和类别与 `row` 相同的行保持选中。
    pub(super) fn restore_completion_row(&mut self, row: Option<(String, Option<u32>)>) {
        let Some((label, kind)) = row else {
            return;
        };
        let suggest = &mut self.preview.markdown.suggest;
        let found = suggest.hits.iter().position(
            |hit| matches!(hit, Hit::LanguageServer(row) if row.label == label && row.kind == kind),
        );
        if let Some(at) = found {
            let shown =
                crate::app::preview::markdown::suggest::SUGGEST_VISIBLE.min(suggest.hits.len());
            suggest.selected = at;
            suggest.first = suggest.first.min(at).max((at + 1).saturating_sub(shown));
        }
    }

    /// 放弃已经超时或进程已退出的请求，转换列表超时时按已有的结果显示。返回下一次需要检查的
    /// 时间。
    pub(in crate::app::lsp) fn lsp_completion_plugin_tick(
        &mut self,
        now: Instant,
    ) -> Option<Instant> {
        if !self.lsp.completion.plugin.busy() {
            return None;
        }
        let state = &mut self.lsp.completion.plugin;
        if state
            .chain
            .as_ref()
            .is_some_and(|chain| now >= chain.deadline)
        {
            let chain = state.chain.take();
            let (chained, rest): (Vec<Asked>, Vec<Asked>) = std::mem::take(&mut state.asked)
                .into_iter()
                .partition(|a| a.chained);
            state.asked = rest;
            for asked in chained {
                self.code_completion_cancel(&asked.plugin, asked.call);
                self.code_completion_timed_out(&asked.plugin);
            }
            if let Some(chain) = chain {
                self.show_held(chain.held, chain.selected, chain.selection_moved);
            }
        }
        let stale: Vec<(Arc<str>, (u64, u64), bool)> = (self.lsp.completion.plugin.asked.iter())
            .filter_map(|asked| {
                let late = now >= asked.deadline;
                let live = self.code_process_live(&asked.plugin, asked.call.0);
                (late || !live).then(|| (Arc::clone(&asked.plugin), asked.call, late))
            })
            .collect();
        for (plugin, call, late) in stale {
            if late {
                self.code_completion_cancel(&plugin, call);
                self.code_completion_timed_out(&plugin);
            }
            self.lsp_completion_offered(&plugin, call, Err(String::new()));
        }
        let state = &self.lsp.completion.plugin;
        (state.asked.iter().map(|asked| asked.deadline))
            .chain(state.chain.iter().map(|chain| chain.deadline))
            .min()
    }
}
