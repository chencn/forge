//! 服务器符号的版本缓存，以及大纲和粘滞滚动所需的范围。

use std::borrow::Cow;
use std::time::{Duration, Instant};

use ropey::Rope;
use winc_editor::scopes::Scope;
use winc_editor::symbols::{Symbol, SymbolKind};
use winc_lsp::{DocumentSymbol, InteractiveRequest, PositionEncoding, Request};

use super::features::{Failures, Feature, Lane, Pending};
use super::*;

/// 编辑后重新查询符号的等待时间（毫秒，240）。
///
/// 合并相邻编辑，避免为输入过程中的每个版本重新构建大纲。
const SYMBOL_DELAY: Duration = Duration::from_millis(240);

/// 可固定显示的符号范围及区间索引。
#[derive(Clone, Copy)]
struct Block {
    /// 块的第一行。
    start: usize,
    /// 块的最后一行。
    end: usize,
    /// 自开头到本项为止的最大结束行。
    max_end: usize,
}

/// 某一文档版本的符号结果。
struct Entry {
    /// 最近一次请求的版本，请求未得到应答时为 `None`。
    requested: Option<u64>,
    /// 下列结果所属的版本；新结果到达之前保留上一版本的结果。
    revision: u64,
    /// 结果所属版本的行数，用于按编辑平移范围。
    lines: usize,
    /// 已返回且有效的符号。没有可用结果时由词法识别。
    symbols: Vec<Symbol>,
    /// 按起点排序的块。
    blocks: Vec<Block>,
}

impl Entry {
    /// 返回平移到 `doc` 当前版本的范围；改动日志不足以确定改动位置，或某次改动有多处且行数有
    /// 变化时返回 `None`。
    ///
    /// 首个改动行之后的范围按行数差平移，该行上开始的范围保持起点。
    fn blocks_in(&self, doc: &Document) -> Option<Cow<'_, [Block]>> {
        if self.revision == doc.revision {
            return Some(Cow::Borrowed(&self.blocks));
        }
        let rope = doc.text().rope()?;
        let edit = doc.byte_span_since(self.revision)?;
        let kept = rope.try_byte_to_line(edit.new.start).ok()?;
        let delta = rope.len_lines() as isize - self.lines as isize;
        if delta == 0 {
            return Some(Cow::Borrowed(&self.blocks));
        }
        doc.byte_edit_since(self.revision)?;
        let shift = |line: usize| line.saturating_add_signed(delta);
        let mut blocks: Vec<Block> = (self.blocks.iter())
            .filter_map(|&block| {
                let start = if block.start > kept {
                    // 起点所在的行已被删除。
                    Some(shift(block.start)).filter(|&start| start >= kept)?
                } else {
                    block.start
                };
                let end = if block.end >= kept {
                    shift(block.end)
                } else {
                    block.end
                };
                (end > start).then_some(Block {
                    start,
                    end,
                    ..block
                })
            })
            .collect();
        index(&mut blocks);
        Some(Cow::Owned(blocks))
    }
}

/// 将范围按起点排序（外层在前），并记录各项之前的最大结束行。
fn index(blocks: &mut [Block]) {
    blocks.sort_by_key(|block| (block.start, std::cmp::Reverse(block.end)));
    let mut max = 0;
    for block in blocks {
        max = max.max(block.end);
        block.max_end = max;
    }
}

/// 各文档缓存以及当前文档的查询计时。
#[derive(Default)]
pub(super) struct Symbols {
    /// 最近观察到的文档和版本。
    source: Option<(DocumentId, u64)>,
    /// 重新查询的时间。
    due: Option<Instant>,
    /// 最近一次失败的查询。
    failures: Failures,
    /// 当前版本或等待替换的旧版本缓存。
    cache: HashMap<DocumentId, Entry>,
}

impl App {
    /// 粘滞滚动或大纲可见时，停稳后查询当前文档的符号。
    pub(super) fn lsp_symbols_tick(&mut self, now: Instant) -> Option<Instant> {
        if self.config.sticky_scroll == Some(false) && !self.outline_shown() {
            return None;
        }
        let doc = self.editor.active()?;
        let source = (doc.id, doc.revision);
        if self.lsp.symbols.source != Some(source) {
            self.lsp.symbols.source = Some(source);
            self.lsp.symbols.due = Some(now + SYMBOL_DELAY);
        }
        let due = self.lsp.symbols.due?;
        let retry = self.lsp.symbols.failures.until(source.0, source.1);
        let due = retry.map_or(due, |until| until.max(due));
        if now < due {
            return Some(due);
        }
        self.lsp.symbols.due = None;
        self.ask_lsp_symbols();
        None
    }

    /// 按需请求符号。在同一版本上只发一次。
    pub(in crate::app) fn ask_lsp_symbols(&mut self) {
        if !self.lsp_any(|caps| caps.interactive.symbols) {
            return;
        }
        let Some(doc) = self.editor.active() else {
            return;
        };
        let (id, revision) = (doc.id, doc.revision);
        if self
            .lsp
            .symbols
            .cache
            .get(&id)
            .is_some_and(|entry| entry.requested == Some(revision))
            || (self.lsp.symbols.failures.until(id, revision))
                .is_some_and(|until| Instant::now() < until)
        {
            return;
        }
        // 新查询取消其他文档尚未应答的查询，该文档再次显示时重新查询。
        for session in self.lsp.sessions.values() {
            if let Some(pending) = session.requests.get(&Lane::Symbols)
                && let Some(entry) = self.lsp.symbols.cache.get_mut(&pending.doc)
            {
                entry.requested = None;
            }
        }
        if self.request_lsp(Feature::Symbols, |_, caps| {
            (caps.interactive.symbols).then_some(Request::Interactive(InteractiveRequest::Symbols))
        }) {
            self.lsp
                .symbols
                .cache
                .retain(|other, entry| *other == id || !entry.symbols.is_empty());
            self.lsp.symbols.source = Some((id, revision));
            self.lsp.symbols.due = None;
            let entry = self.lsp.symbols.cache.entry(id).or_insert(Entry {
                requested: None,
                revision,
                lines: 0,
                symbols: Vec::new(),
                blocks: Vec::new(),
            });
            entry.requested = Some(revision);
        }
    }

    /// 查询被服务器拒绝或超时后，安排稍后重新查询。
    pub(super) fn lsp_symbols_failed(&mut self, pending: &Pending) {
        let state = &mut self.lsp.symbols;
        let Some(entry) = (state.cache.get_mut(&pending.doc))
            .filter(|entry| entry.requested == Some(pending.revision))
        else {
            return;
        };
        if state.failures.retry(pending) {
            entry.requested = None;
            if state.source == Some((pending.doc, pending.revision)) {
                state.due = state.failures.until(pending.doc, pending.revision);
            }
        }
    }

    /// 返回当前版本中可用的服务器符号。
    pub(in crate::app) fn lsp_symbols(&self, doc: &Document) -> Option<&[Symbol]> {
        if !doc.lsp_attached() {
            return None;
        }
        let entry = self.lsp.symbols.cache.get(&doc.id)?;
        (entry.revision == doc.revision && !entry.symbols.is_empty())
            .then_some(entry.symbols.as_slice())
    }

    /// 接收与服务器及文档版本仍一致的符号，更新已打开的符号列表。
    pub(super) fn accept_lsp_symbols(
        &mut self,
        id: DocumentId,
        revision: u64,
        encoding: PositionEncoding,
        symbols: Vec<DocumentSymbol>,
    ) {
        let Some(rope) = self
            .editor
            .document(id)
            .filter(|doc| doc.revision == revision && doc.lsp_attached())
            .and_then(|doc| doc.text().rope())
        else {
            return;
        };
        let mut entry = Entry {
            requested: Some(revision),
            revision,
            lines: rope.len_lines(),
            symbols: Vec::new(),
            blocks: Vec::new(),
        };
        collect(&mut entry, rope, encoding, symbols, 0, None);
        entry
            .symbols
            .sort_by_key(|symbol| (symbol.line, symbol.col));
        index(&mut entry.blocks);
        self.lsp.symbols.cache.insert(id, entry);
        if self.editor.active().is_some_and(|doc| doc.id == id) {
            self.caches.sticky_cache.clear();
            self.outline_source_changed();
            if self.overlays.picker.open && self.picker_lists_symbols() {
                self.replace_lsp_symbols();
            }
            self.request_redraw();
        }
    }

    /// 返回当前屏幕顶部各行的服务器符号范围，供现有粘滞行定位器使用。
    ///
    /// 标记语言的层级由标签决定，服务器符号不含元素，始终返回 `None` 改按缩进识别。
    pub(in crate::app) fn lsp_sticky(
        &self,
        doc: &Document,
        rows: &[usize],
        partial: bool,
        max: usize,
    ) -> Option<Vec<Scope>> {
        if !doc.lsp_attached() || doc.highlighter.language().tag_indent {
            return None;
        }
        let entry = self.lsp.symbols.cache.get(&doc.id)?;
        if entry.symbols.is_empty() {
            return None;
        }
        let blocks = entry.blocks_in(doc)?;
        let mut scopes = Vec::new();
        for (depth, &probe) in rows.iter().take(max).enumerate() {
            let boundary = blocks
                .partition_point(|block| block.start < probe || (partial && block.start == probe));
            let mut path: Vec<_> = blocks[..boundary]
                .iter()
                .rev()
                .take_while(|block| block.max_end >= probe)
                .filter(|block| block.end >= probe)
                .collect();
            path.reverse();
            path.dedup_by_key(|block| block.start);
            if !path
                .iter()
                .zip(&scopes)
                .all(|(block, scope): (_, &Scope)| block.start == scope.start)
            {
                break;
            }
            let Some(block) = path.get(depth) else { break };
            let after = rows.partition_point(|line| *line <= block.end);
            let last_row = (after < rows.len()).then(|| after.saturating_sub(1));
            scopes.push(Scope {
                start: block.start,
                end: Some(block.end),
                last_row,
            });
        }
        Some(scopes)
    }

    /// 文档离开服务器后清除缓存和查询条件。
    pub(super) fn forget_symbols(&mut self, id: DocumentId) {
        self.lsp.symbols.cache.remove(&id);
        self.lsp.symbols.failures.forget(id);
        if self.lsp.symbols.source.is_some_and(|source| source.0 == id) {
            self.lsp.symbols.source = None;
        }
    }
}

/// 把协议中的符号类别归入大纲使用的符号种类。
pub(super) fn outline_kind(kind: u32) -> SymbolKind {
    match kind {
        2..=4 => SymbolKind::Module,
        5 | 10 | 11 | 23 | 26 => SymbolKind::Type,
        6 | 9 => SymbolKind::Method,
        12 => SymbolKind::Function,
        _ => SymbolKind::Variable,
    }
}

/// 将层级符号转为公共大纲和列表使用的结构。
///
/// 服务器给出的位置可能已经过时：名称所在的行超出当前文本的符号连同下级一起略去。
fn collect(
    entry: &mut Entry,
    rope: &Rope,
    encoding: PositionEncoding,
    items: Vec<DocumentSymbol>,
    depth: usize,
    parent: Option<&str>,
) {
    for item in items {
        let line = item.selection.start.line;
        // 行号超出文本时 `offset` 取文末，不能据此判断位置是否有效。
        if line >= rope.len_lines() {
            continue;
        }
        let Some(offset) = encoding.offset(rope, item.selection.start) else {
            continue;
        };
        let kind = outline_kind(item.kind);
        let end = item.range.end.line.min(rope.len_lines().saturating_sub(1));
        let end = end.saturating_sub(usize::from(item.range.end.character == 0));
        // rust-analyzer 将 impl 报为 Object（19），需要保留为外层范围。
        // 完整范围可能从文档注释开始，固定行使用与大纲相同的符号位置。
        if end > line && (kind != SymbolKind::Variable || item.kind == 19) {
            entry.blocks.push(Block {
                start: line,
                end,
                max_end: end,
            });
        }
        entry.symbols.push(Symbol {
            name: item.name.clone(),
            kind,
            line,
            col: offset - rope.line_to_char(line),
            container: parent.map(str::to_owned),
            depth,
            heading: 0,
        });
        collect(
            entry,
            rope,
            encoding,
            item.children,
            depth + 1,
            Some(&item.name),
        );
    }
}
