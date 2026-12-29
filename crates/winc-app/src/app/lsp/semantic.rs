//! 语义标记的按需查询、后台换算和行内着色叠加。

use std::cell::Cell;
use std::ops::Range;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ropey::Rope;
use winc_core::text::MAX_LINE_CHARS;
use winc_editor::ByteEdit;
use winc_lsp::{
    InteractiveRequest, Position, PositionEncoding, Request, SemanticOptions, SemanticTokens,
};
use winc_syntax::{Token, TokenKind};

use super::features::{Feature, Lane};
use super::*;

/// 等待可见范围稳定的时间（毫秒，70）。
///
/// 滚动期间合并范围变化，让屏幕上新出现的文字尽快着色。
const RANGE_DELAY: Duration = Duration::from_millis(70);

/// 编辑后等待请求全文语义标记的时长（毫秒，180）。
///
/// 避免连续键入时反复重新分析全文，等待期间可先请求可见范围。
const FULL_DELAY: Duration = Duration::from_millis(180);

/// 全文请求被服务器拒绝或超时后，同一文档版本最多重试的次数。
///
/// 服务器加载项目或文本刚修改时会以错误（如 `ContentModified`）拒绝请求。第 n 次重试等待
/// `FULL_DELAY` 的 2ⁿ 倍，4 次共约 5.4 s；加载更久时由服务器加载完成后的刷新请求补上。
const FULL_RETRIES: u32 = 4;

/// 换算为行号和字符列的一条语义标记。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(in crate::app) struct LineToken {
    /// 标记所在的行。
    pub(in crate::app) line: usize,
    /// 供词法绘制使用的行内范围和种类。
    pub(in crate::app) token: Token,
}

/// 一份已经换算好的语义标记。
#[derive(Debug)]
struct Cache {
    /// 标记对应的文本版本。
    revision: u64,
    /// 该版本文本的行数，用于换算其后修改增减的行。
    lines: usize,
    /// 供下一次增量请求使用的标识。
    result_id: Option<String>,
    /// 供增量合并使用的紧凑整数表示，仅在全文结果可作为增量基准时保留。
    raw: Option<Arc<Vec<u32>>>,
    /// 按行和列排序的标记。
    tokens: Vec<LineToken>,
}

/// 一次换算的结果，键为标记的版本和文档的版本。
type ShiftMemo = ((u64, u64), Option<Shift>);

/// 文档上独立保存的全文和可见范围结果。
#[derive(Default)]
struct DocumentTokens {
    /// 最新的全文标记。版本落后时按其后的修改平移使用，并作为增量的基准。
    full: Option<Cache>,
    /// 全文到达前使用的可见标记。
    range: Option<Cache>,
    /// 最近一次换算的修改。绘制每行时复用，不重复查询改动日志。
    shift: Cell<Option<ShiftMemo>>,
    /// 服务器要求重新请求后尚未收到新的全文标记；期间仍显示旧标记。
    stale: bool,
}

impl DocumentTokens {
    /// 返回与文档版本 `revision` 一致的标记，没有时返回较新的旧版本标记。
    fn latest(&self, revision: u64) -> Option<&Cache> {
        let caches = [&self.full, &self.range].into_iter().flatten();
        caches
            .clone()
            .find(|cache| cache.revision == revision)
            .or_else(|| {
                caches
                    .filter(|cache| cache.revision < revision)
                    .max_by_key(|cache| cache.revision)
            })
    }

    /// 返回 `cache` 的版本之后文档经过的修改，多处修改取覆盖各处的范围；改动日志不足以换算时
    /// 返回 `None`。
    fn shift(&self, cache: &Cache, doc: &Document) -> Option<Shift> {
        let key = (cache.revision, doc.revision);
        if let Some((seen, shift)) = self.shift.get()
            && seen == key
        {
            return shift;
        }
        let shift = doc
            .byte_span_since(cache.revision)
            .and_then(|edit| Shift::new(doc.text().rope()?, &edit, cache.lines));
        self.shift.set(Some((key, shift)));
        shift
    }
}

/// 标记的版本之后，文档上一处合并的修改按行换算的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) struct Shift {
    /// 修改开始的行（从 0 起）。此前的行未变。
    first: usize,
    /// `first` 行中修改之前未变的字符数。
    col: usize,
    /// 修改结束的行（当前文本中的行号，不小于 `first`）。
    last: usize,
    /// 修改之后的行相对标记版本移动的行数，可为负。
    delta: isize,
}

impl Shift {
    /// 由合并的字节修改 `edit`、当前文本和标记版本的行数 `lines` 换算。
    pub(in crate::app) fn new(now: &Rope, edit: &ByteEdit, lines: usize) -> Option<Self> {
        let first = now.try_byte_to_line(edit.new.start).ok()?;
        let col = now.try_byte_to_char(edit.new.start).ok()? - now.line_to_char(first);
        let mut last = now.try_byte_to_line(edit.new.end).ok()?;
        // 在行首插入以换行结尾的内容时，结束处的一行整行来自原文，不属于修改。
        if edit.old.is_empty() && col == 0 && last > first && now.line_to_byte(last) == edit.new.end
        {
            last -= 1;
        }
        let delta = now.len_lines() as isize - lines as isize;
        Some(Self {
            first,
            col,
            last,
            delta,
        })
    }

    /// 返回当前第 `line` 行对应的标记行，以及该行中仍可用的标记的列上限（字符，不含）。
    ///
    /// 修改覆盖的行返回 `None`；修改开始的行只保留修改之前的部分。
    pub(in crate::app) fn map(&self, line: usize) -> Option<(usize, usize)> {
        if line < self.first {
            Some((line, usize::MAX))
        } else if line == self.first {
            Some((line, self.col))
        } else if line <= self.last {
            None
        } else {
            Some((line.checked_add_signed(-self.delta)?, usize::MAX))
        }
    }

    /// 修改覆盖的行（当前文本中的行号）。
    pub(in crate::app) fn edited(&self) -> std::ops::Range<usize> {
        self.first..self.last + 1
    }

    /// 返回标记行 `line` 在当前文本中的行，以及该行中仍可用的标记的列上限（字符，不含），与
    /// [`Shift::map`] 方向相反。整行移到修改之后的行不设上限，修改覆盖的行返回 `None`。
    pub(in crate::app) fn forward(&self, line: usize) -> Option<(usize, usize)> {
        if line < self.first {
            return Some((line, usize::MAX));
        }
        match line.checked_add_signed(self.delta) {
            Some(moved) if moved > self.last => Some((moved, usize::MAX)),
            _ if line == self.first => Some((line, self.col)),
            _ => None,
        }
    }
}

/// 当前视口的语义查询和各文档的缓存。
#[derive(Default)]
pub(super) struct Semantic {
    /// 最新观察到的文档与版本。
    source: Option<(DocumentId, u64)>,
    /// 下一次全文请求的时间。
    full_due: Option<Instant>,
    /// 当前文档版本已失败的全文请求数，不超过 [`FULL_RETRIES`]。
    full_failures: u32,
    /// 当前要求覆盖的可见行范围。
    visible: Range<usize>,
    /// 下一次范围请求的时间。
    range_due: Option<Instant>,
    /// 已收到的语义标记。
    entries: HashMap<DocumentId, DocumentTokens>,
}

/// 后台线程已解码并换算列单位的标记。
#[derive(Debug)]
pub(crate) struct SemanticResult {
    /// 响应来自哪一次服务器运行。
    wake: u64,
    /// 标记所属文档。
    doc: DocumentId,
    /// 发出请求时的文本版本。
    revision: u64,
    /// 可见范围请求所覆盖的行。全文请求为 `None`。
    range: Option<Range<usize>>,
    /// 校验通过的标记。
    cache: Option<Cache>,
    /// 是否需要在增量无效时重新请求全文。
    delta: bool,
}

impl App {
    /// 编辑时更新全文请求的计时，滚动时仅请求新的可见范围。
    pub(super) fn lsp_semantic_tick(&mut self, now: Instant) -> Option<Instant> {
        // 语义标记只取第一个支持的服务器：各服务器的标记类型表不同，增量依赖同一服务器的结果。
        let (key, (full, supports_range, delta)) = self.lsp_find(|key, caps| {
            let options = caps.interactive.semantic.as_ref()?;
            Some((key.clone(), (options.full, options.range, options.delta)))
        })?;
        let doc = self.editor.active()?;
        let source = (doc.id, doc.revision);
        let first = doc.scroll_line.max(0.0).floor() as usize;
        let top = doc.line_of_row(first);
        let bottom = doc.line_of_row(first + self.visible_lines()).max(top);
        let visible = top..bottom + 1;
        let state = &mut self.lsp.semantic;
        let changed = state.source != Some(source);
        let entry = state.entries.get(&source.0);
        let has_full = (entry.and_then(|entry| entry.full.as_ref()))
            .is_some_and(|cache| cache.revision == source.1);
        let stale = entry.is_some_and(|entry| entry.stale);
        let viewport_changed = state.visible != visible || changed;
        if changed {
            state.source = Some(source);
            state.full_failures = 0;
            state.full_due = (full && (!has_full || stale)).then_some(now + FULL_DELAY);
            self.cancel_lsp(Lane::SemanticFull);
        }
        if viewport_changed {
            self.lsp.semantic.visible = visible.clone();
            self.lsp.semantic.range_due =
                (supports_range && !has_full).then_some(now + RANGE_DELAY);
            self.cancel_lsp(Lane::SemanticRange);
        }
        if self.lsp.semantic.range_due.is_some_and(|due| now >= due) {
            self.lsp.semantic.range_due = None;
            let feature = Feature::SemanticRange(visible.clone());
            self.request_lsp_to(source.0, key.clone(), feature, move |doc, caps| {
                let rope = doc.text().rope()?;
                let start = Position {
                    line: visible.start,
                    character: 0,
                };
                let end = caps.encoding.position(
                    rope,
                    rope.try_line_to_char(visible.end)
                        .unwrap_or(rope.len_chars()),
                )?;
                Some(Request::Interactive(InteractiveRequest::SemanticRange(
                    winc_lsp::Range { start, end },
                )))
            });
        }
        if self.lsp.semantic.full_due.is_some_and(|due| now >= due) {
            self.lsp.semantic.full_due = None;
            let previous = delta
                .then(|| {
                    self.lsp
                        .semantic
                        .entries
                        .get(&source.0)?
                        .full
                        .as_ref()?
                        .result_id
                        .clone()
                })
                .flatten();
            self.request_lsp_to(source.0, key, Feature::SemanticFull, move |_, _| {
                Some(Request::Interactive(InteractiveRequest::SemanticFull(
                    previous.clone(),
                )))
            });
        }
        self.lsp
            .semantic
            .range_due
            .into_iter()
            .chain(self.lsp.semantic.full_due)
            .min()
    }

    /// 在后台把服务器的整数数组换算成按行查找的字符范围。
    pub(super) fn lsp_semantic_result(
        &mut self,
        wake: u64,
        pending: &features::Pending,
        tokens: SemanticTokens,
        range: Option<Range<usize>>,
    ) {
        let Some(rope) = self
            .editor
            .document(pending.doc)
            .and_then(|doc| doc.text().rope())
            .cloned()
        else {
            return;
        };
        let hub = self.lsp_hub();
        let options = (hub.borrow().servers())
            .find(|(_, server)| server.wake == wake)
            .and_then(|(_, server)| server.caps.as_ref()?.interactive.semantic.clone());
        let Some(options) = options else {
            return;
        };
        let previous = range
            .is_none()
            .then(|| {
                self.lsp
                    .semantic
                    .entries
                    .get(&pending.doc)
                    .and_then(|entry| entry.full.as_ref())
                    .and_then(|cache| cache.raw.as_ref())
                    .map(Arc::clone)
            })
            .flatten();
        let (doc, revision, encoding) = (pending.doc, pending.revision, pending.encoding);
        let work = move || {
            let delta = matches!(tokens, SemanticTokens::Delta { .. });
            let keep_raw = range.is_none() && options.delta;
            let cache = decode(
                tokens,
                previous.as_deref().map(Vec::as_slice),
                &options,
                &rope,
                encoding,
                revision,
                keep_raw,
            );
            SemanticResult {
                wake,
                doc,
                revision,
                range,
                cache,
                delta,
            }
        };
        if let Some(proxy) = self.link.proxy.clone() {
            winc_editor::background::spawn(move || {
                let _ =
                    proxy.send_event(UserEvent::LspTask(Box::new(Background::Semantic(work()))));
            });
        } else {
            self.accept_lsp_semantic(work());
        }
    }

    /// 仅在文档及服务器版本仍匹配时接收标记。
    pub(super) fn accept_lsp_semantic(&mut self, result: SemanticResult) {
        if !self
            .editor
            .document(result.doc)
            .is_some_and(|doc| doc.revision == result.revision && doc.lsp_attached())
            || !(self.link.shared.lsp.borrow().find(result.wake)).is_some_and(|(key, _)| {
                (self.lsp.sessions.get(key)).is_some_and(|s| s.documents.contains_key(&result.doc))
            })
        {
            return;
        }
        let state = &mut self.lsp.semantic;
        let entry = state.entries.entry(result.doc).or_default();
        let Some(cache) = result.cache else {
            if result.delta {
                entry.full = None;
                if state.source == Some((result.doc, result.revision)) {
                    state.full_due = Some(Instant::now());
                }
            }
            return;
        };
        if let Some(range) = result.range {
            if state.source != Some((result.doc, result.revision))
                || range != state.visible
                || entry
                    .full
                    .as_ref()
                    .is_some_and(|full| full.revision == result.revision)
            {
                return;
            }
            entry.range = Some(cache);
        } else {
            entry.full = Some(cache);
            entry.range = None;
            entry.stale = false;
            if state.source == Some((result.doc, result.revision)) {
                state.range_due = None;
                self.cancel_lsp(Lane::SemanticRange);
            }
        }

        if self.editor.active().is_some_and(|doc| doc.id == result.doc)
            || self
                .editor
                .panes
                .others
                .iter()
                .any(|pane| pane.active == Some(result.doc))
        {
            self.request_redraw();
        }
    }

    /// 全文请求被服务器拒绝或超时后，按倍增的间隔重新请求，同一文档版本至多 [`FULL_RETRIES`] 次。
    pub(super) fn lsp_semantic_failed(&mut self, pending: &features::Pending) {
        let state = &mut self.lsp.semantic;
        if state.source != Some((pending.doc, pending.revision))
            || state.full_due.is_some()
            || state.full_failures >= FULL_RETRIES
        {
            return;
        }
        state.full_failures += 1;
        state.full_due = Some(Instant::now() + FULL_DELAY * (1 << state.full_failures));
    }

    /// 把 `docs` 的标记记为过期并重新请求当前文档的全文标记；新标记到达前仍显示旧标记。
    pub(super) fn refresh_semantic(&mut self, docs: &[DocumentId]) {
        let state = &mut self.lsp.semantic;
        for doc in docs {
            if let Some(entry) = state.entries.get_mut(doc) {
                entry.stale = true;
            }
            // 清除记录的来源后，下一次计时按文档已切换处理，取消进行中的请求并重新排定。
            if state.source.is_some_and(|(id, _)| id == *doc) {
                state.source = None;
            }
        }
    }

    /// 只查询一条可见行，并覆盖该行词法结果中对应的范围。
    pub(crate) fn lsp_highlight_line(
        &self,
        doc: &Document,
        line: usize,
        from: usize,
        len: usize,
        tokens: &mut Vec<Token>,
        merged: &mut Vec<Token>,
    ) {
        let Some(entry) = self.lsp.semantic.entries.get(&doc.id) else {
            return;
        };
        let Some(cache) = entry.latest(doc.revision) else {
            return;
        };
        // 新结果到达之前，旧标记按其后的修改平移，修改所在的行使用词法颜色。
        let (line, limit) = if cache.revision == doc.revision {
            (line, usize::MAX)
        } else {
            match entry.shift(cache, doc).and_then(|shift| shift.map(line)) {
                Some(mapped) => mapped,
                None => return,
            }
        };
        let start = cache.tokens.partition_point(|token| token.line < line);
        let end = cache.tokens.partition_point(|token| token.line <= line);
        let row = &cache.tokens[start..end];
        let row = &row[..row.partition_point(|token| token.token.end <= limit)];
        overlay(tokens, merged, row, from, len);
    }

    /// 文档分离时丢弃该文档的标记和增量标识。
    pub(super) fn forget_semantic(&mut self, doc: DocumentId) {
        self.lsp.semantic.entries.remove(&doc);
        if self
            .lsp
            .semantic
            .source
            .is_some_and(|source| source.0 == doc)
        {
            self.lsp.semantic.source = None;
        }
    }
}

/// 校验增量的界限后在原数组上合并。多个编辑的位置均以原数组为准。
fn delta_data(previous: &[u32], mut edits: Vec<winc_lsp::SemanticEdit>) -> Option<Vec<u32>> {
    edits.sort_by_key(|edit| edit.start);
    let mut check = 0_usize;
    let mut deleted = 0_usize;
    let mut inserted = 0_usize;
    for edit in &edits {
        if edit.start < check {
            return None;
        }
        check = edit.start.checked_add(edit.delete)?;
        if check > previous.len() {
            return None;
        }
        deleted += edit.delete;
        inserted = inserted.checked_add(edit.data.len())?;
    }
    let len = (previous.len() - deleted).checked_add(inserted)?;
    let mut data = Vec::with_capacity(len);
    let mut from = 0;
    for edit in edits {
        data.extend_from_slice(&previous[from..edit.start]);
        from = edit.start + edit.delete;
        data.extend(edit.data);
    }
    data.extend_from_slice(&previous[from..]);
    Some(data)
}

/// 将压缩的相对位置解码成行内字符范围，忽略无法映射样式的类别。
fn decode(
    tokens: SemanticTokens,
    previous: Option<&[u32]>,
    options: &SemanticOptions,
    rope: &Rope,
    encoding: PositionEncoding,
    revision: u64,
    keep_raw: bool,
) -> Option<Cache> {
    let (result_id, mut raw) = match tokens {
        SemanticTokens::Full { id, data } => (id, data),
        SemanticTokens::Delta { id, edits } => (id, delta_data(previous?, edits)?),
    };
    if !raw.len().is_multiple_of(5) {
        return None;
    }
    let kinds: Vec<_> = options.types.iter().map(|name| token_kind(name)).collect();
    let bit = |name| {
        options
            .modifiers
            .iter()
            .position(|item| item == name)
            .and_then(|n| 1_u32.checked_shl(n as u32))
            .unwrap_or(0)
    };
    let builtin = bit("defaultLibrary");
    let readonly = bit("readonly");
    let inactive = bit("inactive");
    let mut line = 0_usize;
    let mut col = 0_usize;
    let mut out: Vec<LineToken> = Vec::with_capacity(raw.len() / 5);
    for [down, offset, len, kind, bits] in raw.as_chunks::<5>().0 {
        line = line.checked_add(*down as usize)?;
        // 标记按行排列：行号超出当前文本（结果已经过时）时其后的也都超出。`offset` 此时取文末，
        // 不能据此判断。
        if line >= rope.len_lines() {
            break;
        }
        col = if *down == 0 {
            col.checked_add(*offset as usize)?
        } else {
            *offset as usize
        };
        let Some(mut kind) = kinds.get(*kind as usize).copied().flatten() else {
            continue;
        };
        // 条件编译中未启用的代码按注释着色。标准库来源不改变函数、命名空间等类别。
        if bits & inactive != 0 {
            kind = TokenKind::Comment;
        } else if bits & readonly != 0 && matches!(kind, TokenKind::Variable | TokenKind::Property)
        {
            kind = TokenKind::Constant;
        } else if bits & builtin != 0 && matches!(kind, TokenKind::Type | TokenKind::Variable) {
            kind = TokenKind::Builtin;
        }
        let Some(start) = encoding.offset(
            rope,
            Position {
                line,
                character: col,
            },
        ) else {
            continue;
        };
        let Some(end) = encoding.offset(
            rope,
            Position {
                line,
                character: col.checked_add(*len as usize)?,
            },
        ) else {
            continue;
        };
        let line_start = rope.line_to_char(line);
        let (start, end) = (start - line_start, end - line_start);
        if start < end
            && !out
                .last()
                .is_some_and(|last| last.line == line && last.token.end > start)
        {
            out.push(LineToken {
                line,
                token: Token { start, end, kind },
            });
        }
    }
    out.shrink_to_fit();
    let (result_id, raw) = if keep_raw && result_id.is_some() {
        raw.shrink_to_fit();
        (result_id, Some(Arc::new(raw)))
    } else {
        (None, None)
    };
    Some(Cache {
        revision,
        lines: rope.len_lines(),
        result_id,
        raw,
        tokens: out,
    })
}

/// 将服务器的标记类别映射到主题槽位，包括标准类别和常用扩展类别中含义明确的几种。
///
/// 类型别名、联合和概念按类型着色；内置类型归内建槽位；其余无固定含义的扩展类别保留词法着色。
pub(in crate::app) fn token_kind(name: &str) -> Option<TokenKind> {
    use TokenKind as K;
    Some(match name {
        "namespace" | "module" => K::Namespace,
        "type" | "class" | "enum" | "interface" | "struct" | "typeParameter" | "typeAlias"
        | "typedef" | "union" | "concept" => K::Type,
        "builtinType" | "primitive" => K::Builtin,
        "parameter" | "templateParameter" | "macroParameter" => K::Parameter,
        "variable" => K::Variable,
        "property" | "event" | "field" => K::Property,
        "enumMember" => K::Constant,
        "function" | "method" | "member" => K::Function,
        "macro" => K::Macro,
        "keyword" | "modifier" | "selfParameter" | "clsParameter" => K::Keyword,
        "comment" => K::Comment,
        "string" | "regexp" | "character" | "header" | "formatSpecifier" => K::String,
        "escape" => K::Escape,
        "number" => K::Number,
        "operator" => K::Operator,
        "decorator" | "directive" => K::Decorator,
        "attribute" => K::Attribute,
        "label" => K::Tag,
        _ => return None,
    })
}

/// 把一行中与显示范围 `from..from + len`（字符，相对行首）相交的标记叠加到词法结果上。
///
/// 范围截止于 [`MAX_LINE_CHARS`]，与词法着色的上限相同；按二分查找定位，只遍历范围内的标记。
pub(in crate::app) fn overlay(
    tokens: &mut Vec<Token>,
    merged: &mut Vec<Token>,
    row: &[LineToken],
    from: usize,
    len: usize,
) {
    let to = from.saturating_add(len).min(MAX_LINE_CHARS);
    if to <= from {
        return;
    }
    // 同一行的标记按起点排列且互不重叠，终点同样有序。
    let start = row.partition_point(|token| token.token.end <= from);
    let end = row
        .partition_point(|token| token.token.start < to)
        .max(start);
    if start < end {
        merge(tokens, merged, &row[start..end], from, to - from);
    }
}

/// 线性合并两组有序标记，保留语义范围之间的词法颜色。
fn merge(
    tokens: &mut Vec<Token>,
    merged: &mut Vec<Token>,
    semantic: &[LineToken],
    from: usize,
    len: usize,
) {
    merged.clear();
    let mut lexer = tokens.drain(..).peekable();
    for item in semantic {
        let mut item = item.token;
        item.start = item.start.saturating_sub(from);
        item.end = item.end.saturating_sub(from).min(len);
        if item.start >= item.end {
            continue;
        }
        while let Some(token) = lexer.peek_mut().filter(|token| token.start < item.end) {
            if token.start < item.start {
                merged.push(Token {
                    end: token.end.min(item.start),
                    ..*token
                });
            }
            if token.end > item.end {
                token.start = item.end;
                break;
            }
            lexer.next();
        }
        merged.push(item);
    }
    merged.extend(lexer);
    std::mem::swap(tokens, merged);
}

/// 回归：行号超出当前文本的标记（结果已经过时）略去，此前的照常解码，不因行号越界而崩溃。
#[cfg(test)]
#[test]
fn tokens_beyond_the_text_are_dropped() {
    let options = SemanticOptions {
        types: vec!["function".into()],
        modifiers: vec![],
        full: true,
        delta: false,
        range: false,
    };
    let rope = Rope::from_str("fn alpha() {}");
    let tokens = SemanticTokens::Full {
        id: None,
        data: vec![0, 3, 5, 0, 0, 39, 0, 4, 0, 0],
    };
    let cache = decode(
        tokens,
        None,
        &options,
        &rope,
        PositionEncoding::Utf16,
        1,
        false,
    )
    .unwrap();
    assert_eq!(cache.tokens.len(), 1);
    assert_eq!(cache.tokens[0].line, 0);
}

/// 检查范围缓存释放原始数组、全文增量基准保留并收缩缓冲区，且后续增量仍可合并。
#[cfg(test)]
#[test]
fn range_cache_drops_raw_data_while_full_delta_base_applies_edits() {
    let options = SemanticOptions {
        types: vec!["function".into(), "variable".into(), "unknown".into()],
        modifiers: vec![],
        full: true,
        delta: true,
        range: true,
    };
    let rope = Rope::from_str("fn alpha(beta) {}\n");
    let mut padded = Vec::with_capacity(64);
    padded.extend_from_slice(&[
        0, 3, 5, 0, 0, // alpha，对应 Function
        0, 6, 4, 1, 0, // beta，对应 Variable
        0, 5, 1, 2, 0, // 未映射类别，解码时跳过
    ]);

    // 范围缓存不作为增量基准，解码后释放原始数组并收缩标记缓冲。
    let range = decode(
        SemanticTokens::Full {
            id: Some("range-1".into()),
            data: padded.clone(),
        },
        None,
        &options,
        &rope,
        PositionEncoding::Utf32,
        1,
        false,
    )
    .unwrap();
    assert!(range.raw.is_none());
    assert!(range.result_id.is_none());
    assert_eq!(range.tokens.len(), 2);
    assert_eq!(range.tokens.capacity(), range.tokens.len());
    assert_eq!(
        range.tokens[0].token,
        Token {
            start: 3,
            end: 8,
            kind: TokenKind::Function,
        }
    );
    assert_eq!(
        range.tokens[1].token,
        Token {
            start: 9,
            end: 13,
            kind: TokenKind::Variable,
        }
    );

    // 缺少标识的全文结果同样无法用于增量，不保留原始数组。
    let full_without_id = decode(
        SemanticTokens::Full {
            id: None,
            data: padded.clone(),
        },
        None,
        &options,
        &rope,
        PositionEncoding::Utf32,
        1,
        true,
    )
    .unwrap();
    assert!(full_without_id.raw.is_none());
    assert!(full_without_id.result_id.is_none());
    assert_eq!(full_without_id.tokens.len(), 2);
    assert_eq!(
        full_without_id.tokens.capacity(),
        full_without_id.tokens.len()
    );

    // 带标识的全文结果保留紧凑原始数组，并收缩到实际长度。
    let full = decode(
        SemanticTokens::Full {
            id: Some("v1".into()),
            data: padded,
        },
        None,
        &options,
        &rope,
        PositionEncoding::Utf32,
        1,
        true,
    )
    .unwrap();
    assert_eq!(full.result_id.as_deref(), Some("v1"));
    let raw = full.raw.as_ref().unwrap();
    assert_eq!(raw.len(), 15);
    assert_eq!(raw.capacity(), raw.len());
    assert_eq!(full.tokens.len(), 2);
    assert_eq!(full.tokens.capacity(), full.tokens.len());

    // 基于全文原始数组应用增量，把 beta 改为 Function 并新增标记。
    let updated_rope = Rope::from_str("fn alpha(beta) { gamma }\n");
    let delta = decode(
        SemanticTokens::Delta {
            id: Some("v2".into()),
            edits: vec![
                winc_lsp::SemanticEdit {
                    start: 8,
                    delete: 1,
                    data: vec![0],
                },
                winc_lsp::SemanticEdit {
                    start: 15,
                    delete: 0,
                    data: vec![0, 3, 5, 1, 0],
                },
            ],
        },
        Some(raw.as_slice()),
        &options,
        &updated_rope,
        PositionEncoding::Utf32,
        2,
        true,
    )
    .unwrap();
    assert_eq!(delta.result_id.as_deref(), Some("v2"));
    let delta_raw = delta.raw.as_ref().unwrap();
    assert_eq!(delta_raw.len(), 20);
    assert_eq!(delta_raw.capacity(), delta_raw.len());
    assert_eq!(delta.tokens.len(), 3);
    assert_eq!(delta.tokens.capacity(), delta.tokens.len());
    assert_eq!(delta.tokens[1].token.kind, TokenKind::Function);
    assert_eq!(
        delta.tokens[2].token,
        Token {
            start: 17,
            end: 22,
            kind: TokenKind::Variable,
        }
    );

    // 越界或重叠的增量编辑会被拒绝。
    assert!(
        decode(
            SemanticTokens::Delta {
                id: Some("v3".into()),
                edits: vec![
                    winc_lsp::SemanticEdit {
                        start: 0,
                        delete: 10,
                        data: vec![],
                    },
                    winc_lsp::SemanticEdit {
                        start: 5,
                        delete: 5,
                        data: vec![],
                    },
                ],
            },
            Some(delta_raw.as_slice()),
            &options,
            &updated_rope,
            PositionEncoding::Utf32,
            3,
            true,
        )
        .is_none()
    );
}
