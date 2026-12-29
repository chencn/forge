//! 代码插件为跟踪的文档给出的颜色，叠加在词法和语义标记的着色之上。

use std::ops::Range;

use winc_editor::{Document, DocumentId};
use winc_syntax::Token;

use crate::app::lsp::{LineToken, Shift, overlay};

use super::*;

/// 一个插件为一个文档保存的颜色段数上限。
pub(super) const MAX_STORED: usize = 500_000;

/// 分块时不拆分同一行。平移整块只需改首行号。
const BLOCK: usize = 512;

#[derive(Debug, Clone, PartialEq)]
struct Chunk {
    first: usize,
    tokens: Arc<[LineToken]>,
}

impl Chunk {
    fn line(&self, token: &LineToken) -> usize {
        self.first + (token.line - self.tokens[0].line)
    }

    fn cut(&self, at: usize) -> usize {
        self.tokens.partition_point(|token| self.line(token) < at)
    }

    fn slice(&self, range: Range<usize>, first: usize) -> Self {
        let tokens = if range.len() == self.tokens.len() {
            Arc::clone(&self.tokens)
        } else {
            Arc::from(&self.tokens[range])
        };
        Self { first, tokens }
    }
}

/// 按首行排序的颜色块，保留实际段数用于更新前校验。
#[derive(Debug, Default, Clone, PartialEq)]
pub(super) struct Chunks {
    blocks: Vec<Chunk>,
    count: usize,
}

impl Chunks {
    /// 合并相邻的小块，避免多次单行更新使分块数量与行数相同。
    fn push(&mut self, chunk: Chunk) {
        self.count += chunk.tokens.len();
        if let Some(last) = self.blocks.last_mut()
            && last.tokens.len() + chunk.tokens.len() <= BLOCK
        {
            let absolute = |c: &Chunk, t: &LineToken| LineToken {
                line: c.line(t),
                ..*t
            };
            last.tokens = last
                .tokens
                .iter()
                .map(|t| absolute(last, t))
                .chain(chunk.tokens.iter().map(|t| absolute(&chunk, t)))
                .collect();
        } else {
            self.blocks.push(chunk);
        }
    }

    /// 在读取线程中按完整行分块。
    pub(super) fn read(tokens: &[LineToken]) -> Self {
        let mut result = Self::default();
        let mut start = 0;
        while start < tokens.len() {
            let mut end = (start + BLOCK).min(tokens.len());
            if end < tokens.len() && tokens[end].line == tokens[end - 1].line {
                let first = tokens[start..end].partition_point(|t| t.line < tokens[end].line);
                end = if first == 0 {
                    end + tokens[end..].partition_point(|t| t.line == tokens[start].line)
                } else {
                    start + first
                };
            }
            result.push(Chunk {
                first: tokens[start].line,
                tokens: Arc::from(&tokens[start..end]),
            });
            start = end;
        }
        result
    }

    /// 只复制跨过边界的块，其余复用原有存储。
    fn append(&mut self, source: &Self, lines: Range<usize>, shift: Option<Shift>) {
        let from = source
            .blocks
            .partition_point(|b| b.first <= lines.start)
            .saturating_sub(1);
        let to = source.blocks.partition_point(|b| b.first < lines.end);
        for (i, block) in source.blocks[from..to].iter().enumerate() {
            let start = if i == 0 { block.cut(lines.start) } else { 0 };
            let end = if i + from + 1 == to {
                block.cut(lines.end)
            } else {
                block.tokens.len()
            };
            if start < end {
                let line = block.line(&block.tokens[start]);
                let first = shift.and_then(|s| s.forward(line)).map_or(line, |p| p.0);
                self.push(block.slice(start..end, first));
            }
        }
    }

    fn row(&self, line: usize) -> &[LineToken] {
        let end = self.blocks.partition_point(|b| b.first <= line);
        let Some(block) = self.blocks[..end].last() else {
            return &[];
        };
        &block.tokens[block.cut(line)..block.cut(line + 1)]
    }

    fn count_in(&self, range: &Range<usize>) -> usize {
        self.blocks
            .iter()
            .filter(|b| b.first < range.end)
            .map(|b| b.cut(range.end) - b.cut(range.start))
            .sum()
    }

    fn replace(&mut self, range: Range<usize>, given: &Self) -> bool {
        if self.count + given.count > MAX_STORED
            && self.count - self.count_in(&range) + given.count_in(&range) > MAX_STORED
        {
            return false;
        }
        let mut next = Self::default();
        next.append(self, 0..range.start, None);
        next.append(given, range.clone(), None);
        next.append(self, range.end..usize::MAX, None);
        *self = next;
        true
    }
}

/// 一个插件为一个文档给出的颜色。
#[derive(Debug)]
pub(super) struct Colors {
    plugin: String,
    owner: std::sync::Weak<()>,
    revision: u64,
    lines: usize,
    tokens: Chunks,
    /// 已接收的范围和来源版本，空结果同样阻止旧颜色写回。
    accepted: Vec<(Range<usize>, u64)>,
    shift: std::cell::Cell<Option<(u64, Option<Shift>)>>,
}

impl Colors {
    pub(super) fn belongs(&self, name: &str) -> bool {
        self.plugin == name && self.owner.strong_count() != 0
    }

    pub(super) fn bytes(&self) -> usize {
        self.plugin.capacity()
            + self.tokens.count * size_of::<LineToken>()
            + self.tokens.blocks.capacity() * (size_of::<Chunk>() + 32)
            + self.accepted.capacity() * size_of::<(Range<usize>, u64)>()
    }

    fn row(&self, doc: &Document, line: usize) -> &[LineToken] {
        if self.revision == doc.revision {
            return self.tokens.row(line);
        }
        let Some((at, limit)) = self.shift(doc).and_then(|s| s.map(line)) else {
            return &[];
        };
        let row = self.tokens.row(at);
        &row[..row.partition_point(|token| token.token.end <= limit)]
    }

    /// 修改前后的完整行分段平移，修改开始的行只保留未变的前缀。
    fn rebased(&self, doc: &Document) -> Chunks {
        let mut next = Chunks::default();
        let Some(shift) = self.shift(doc) else {
            return next;
        };
        let edited = shift.edited();
        next.append(&self.tokens, 0..edited.start, None);
        let Some((suffix, _)) = shift.map(edited.end) else {
            return next;
        };
        if suffix > edited.start {
            let row = self.row(doc, edited.start);
            if !row.is_empty() {
                next.push(Chunk {
                    first: edited.start,
                    tokens: Arc::from(row),
                });
            }
        }
        next.append(&self.tokens, suffix..usize::MAX, Some(shift));
        next
    }

    fn forward_lines(&self, doc: &Document, lines: Range<usize>) -> Option<Range<usize>> {
        if self.revision == doc.revision || lines.is_empty() {
            return Some(lines);
        }
        let shift = self.shift(doc)?;
        let edited = shift.edited();
        let start = shift
            .forward(lines.start)
            .map_or(edited.start, |(line, _)| line);
        let end = shift
            .forward(lines.end - 1)
            .map_or(edited.end, |(line, _)| line + 1);
        Some(start..end.max(start))
    }

    fn shift(&self, doc: &Document) -> Option<Shift> {
        if let Some((seen, shift)) = self.shift.get()
            && seen == doc.revision
        {
            return shift;
        }
        let shift = doc
            .byte_span_since(self.revision)
            .and_then(|edit| Shift::new(doc.text().rope()?, &edit, self.lines));
        self.shift.set(Some((doc.revision, shift)));
        shift
    }
}

/// 去掉插件 `plugin` 为文档 `id` 给出的颜色。
pub(super) fn forget_colors(
    colors: &mut HashMap<DocumentId, Vec<Colors>>,
    id: DocumentId,
    plugin: &str,
) {
    if let Some(list) = colors.get_mut(&id) {
        list.retain(|colors| colors.plugin != plugin);
        if list.is_empty() {
            colors.remove(&id);
        }
    }
}

impl App {
    /// 以插件 `plugin` 为文档版本 `(document, revision)` 给出的 `tokens` 替换它此前给出的颜色。
    /// 给出 `lines` 时只替换这些行，此前的颜色和新给的颜色都换算到当前版本后合并。
    ///
    /// 版本须是最近发给插件的版本之一，否则忽略。版本落后时颜色随其后的修改平移，修改覆盖的
    /// 行等插件处理那些修改后再给出。插件没有跟踪该文档，有种类无法识别的段，或颜色总数超过
    /// 上限时写入输出记录。
    pub(super) fn code_set_colors(
        &mut self,
        plugin: &str,
        (document, revision): (u64, u64),
        lines: Option<Range<usize>>,
        mut tokens: Chunks,
        dropped: usize,
    ) {
        let id = DocumentId(document);
        let followed = (self.plugins.as_ref())
            .and_then(|p| p.code.running.get(plugin))
            .is_some_and(|p| p.followed.contains_key(&id));
        if !followed || self.editor.document(id).is_none() {
            let text = t!("plugin-log-code-colors-unfollowed", document = document);
            self.code_log(plugin, &text);
            return;
        }
        if dropped > 0 {
            let text = t!("plugin-log-code-colors-dropped", count = dropped);
            self.code_log(plugin, &text);
        }
        let (Some(plugins), Some(doc)) = (self.plugins.as_mut(), self.editor.document(id)) else {
            return;
        };
        let Some(process) = plugins.code.running.get(plugin) else {
            return;
        };
        let sent = process
            .followed
            .get(&id)
            .filter(|f| f.refresh == decorations::Refresh::Current)
            .and_then(|followed| followed.sent.iter().find(|&&(at, _)| at == revision));
        let (Some(rope), Some(&(_, count))) = (doc.text().rope(), sent) else {
            return;
        };
        if tokens
            .blocks
            .last()
            .is_some_and(|b| b.tokens.last().is_some_and(|t| b.line(t) >= count))
        {
            let mut clipped = Chunks::default();
            clipped.append(&tokens, 0..count, None);
            tokens = clipped;
        }
        let mut given = Colors {
            plugin: plugin.to_owned(),
            owner: Arc::downgrade(&process.owner),
            revision,
            lines: count,
            tokens,
            accepted: Vec::new(),
            shift: Default::default(),
        };
        let range = lines.clone().unwrap_or(0..count);
        let Some(current) = given.forward_lines(doc, range.clone()) else {
            return;
        };
        let list = plugins.code.colors.entry(id).or_default();
        list.retain(|c| c.owner.strong_count() != 0);
        let previous = list.iter().position(|c| c.plugin == plugin);
        if let Some(index) = previous {
            let old = &list[index];
            for (area, at) in &old.accepted {
                let mapped = old
                    .forward_lines(doc, area.clone())
                    .unwrap_or(0..rope.len_lines());
                if *at > revision
                    && (lines.is_none() || mapped.start < current.end && current.start < mapped.end)
                {
                    return;
                }
                if lines.is_some() && !(current.start <= mapped.start && mapped.end <= current.end)
                {
                    given.accepted.push((mapped, *at));
                }
            }
        }
        if lines.is_some()
            && let Some(index) = previous
        {
            let range = current.clone();
            if given.revision != doc.revision {
                given.tokens = given.rebased(doc);
            }
            let old = &mut list[index];
            let mut moved;
            let base = if old.revision == doc.revision {
                &mut old.tokens
            } else {
                moved = old.rebased(doc);
                &mut moved
            };
            if !base.replace(range, &given.tokens) {
                let text = t!("plugin-log-code-colors-too-many", count = MAX_STORED);
                self.code_log(plugin, &text);
                return;
            }
            given.tokens = std::mem::take(base);
            given.lines = rope.len_lines();
            given.revision = doc.revision;
            given.shift.set(None);
        }
        if let Some(index) = previous {
            list.remove(index);
        }
        let area = if given.revision == doc.revision {
            current
        } else {
            range
        };
        given.accepted.push((area, revision));
        if given.accepted.len() > BLOCK {
            let newest = given
                .accepted
                .iter()
                .map(|(_, at)| *at)
                .max()
                .unwrap_or(revision);
            given.accepted.clear();
            given.accepted.push((0..given.lines, newest));
        }
        list.push(given);
        plugins.code.trim(id, &self.editor);
        self.request_redraw();
    }

    /// 文档 `id` 是否有来自活跃插件的语法着色。
    pub(in crate::app) fn has_plugin_colors(&self, id: DocumentId) -> bool {
        self.plugins
            .as_ref()
            .and_then(|p| p.code.colors.get(&id))
            .is_some_and(|list| list.iter().any(|c| c.owner.strong_count() != 0))
    }

    /// 把插件给文档 `doc` 第 `line` 行的颜色叠加到着色结果 `tokens` 上，范围与参数同
    /// [`App::lsp_highlight_line`]。没有插件颜色时不做什么。
    pub(crate) fn plugin_highlight_line(
        &self,
        doc: &Document,
        line: usize,
        (from, len): (usize, usize),
        tokens: &mut Vec<Token>,
        merged: &mut Vec<Token>,
    ) {
        let list = (self.plugins.as_ref()).and_then(|p| p.code.colors.get(&doc.id));
        for colors in list
            .into_iter()
            .flatten()
            .filter(|c| c.owner.strong_count() != 0)
        {
            overlay(tokens, merged, colors.row(doc, line), from, len);
        }
    }
}
