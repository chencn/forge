//! 插件页面的 Markdown、公式和表格转换为排版块，记录图片来源和可折叠内容。

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use winc_preview::markdown::{Align, Block, Inline, Run, Style, parse_bounded_at, storage};

use crate::app::preview::markdown::laid::has_toggles;

mod images;

pub(crate) use images::ImageRef;

/// 一个 Markdown 节点最多保留的字节数。
pub(crate) const MAX_MARKDOWN: usize = 256 * 1024;
/// 全部排版节点的块数上限，包含嵌套块和目录。
pub(crate) const MAX_BLOCKS: usize = 4096;
/// 一个公式最多保留的字符数。
pub(crate) const MAX_MATH: usize = 10_000;
/// 一张表最多的单元格数，行数乘列数。
pub(crate) const MAX_TABLE_CELLS: usize = 10_000;
/// 一张表最多的列数，更靠右的单元格被略去。
pub(crate) const MAX_TABLE_COLUMNS: usize = 256;
/// 一个页面中全部表格合计最多的单元格数。
pub(crate) const MAX_PAGE_CELLS: usize = 50_000;
/// 一个单元格和表格标题最多保留的字符数。
pub(crate) const MAX_CELL_TEXT: usize = 2000;

/// 排好版之前的节点内容：块、图片来源，以及计入页面上限的字数和单元格数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Typeset {
    /// Markdown 节点是否接受激活。
    pub activate: bool,
    /// 顶层的块，依次排列。
    pub blocks: Arc<[Block]>,
    /// 各顶层块排版所需的配额，含内部列表和代码行。
    pub costs: Arc<[usize]>,
    /// 块中是否有开合状态（`<details>`、Mermaid 图），有时排版结果还取决于页面中的开合记录。
    pub toggles: bool,
    /// 同内容折叠块的出现次序，分批排版时保持不变。
    pub repeats: Arc<[u32]>,
    /// 块中会加载的图片地址，排版结果还取决于这些图片的读取状态。
    pub images: Arc<[ImageRef]>,
    /// 节点中文字的字符数。
    pub chars: usize,
    /// 节点中表格的单元格数。
    pub cells: usize,
    /// 嵌套块总数和解析结果占用的字节数。
    pub storage: (usize, usize),
    /// 可复制的原文。
    pub source: Option<Arc<str>>,
    /// 各块在原文中的起始字节。
    pub starts: Arc<[usize]>,
    /// 表格标题和单元格中显示时替换的控制字符。
    pub controls: Vec<(u32, char)>,
    /// 全部块的散列。
    hash: u64,
}

impl Hash for Typeset {
    fn hash<H: Hasher>(&self, state: &mut H) {
        state.write_u64(self.hash);
        self.activate.hash(state);
    }
}

/// 表格中的一个单元格。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Cell {
    /// 单元格的文字，可以含换行。
    pub text: String,
    /// 横跨的列数，至少为 1。
    pub colspan: usize,
    /// 纵跨的行数，至少为 1，不越过所在的表头或表体。
    pub rowspan: usize,
    /// 对齐方式，没有指定时为 [`Align::None`]。
    pub align: Align,
    /// 表体中的单元格是否按表头的样子加粗。
    pub header: bool,
}

/// 插件给出的表格：标题、表头各行和表体各行。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct TableSpec {
    /// 表格上方的说明，可以为空串。
    pub caption: String,
    /// 表头的各行。
    pub head: Vec<Vec<Cell>>,
    /// 表体的各行。
    pub body: Vec<Vec<Cell>>,
}

/// 按排版时的矩形范围计量表格，包含折叠和嵌套的内容。
fn table_cells(blocks: &[Block]) -> Option<usize> {
    let mut total = 0;
    for block in blocks {
        total += match block {
            Block::Table(align, rows, _) => {
                let cols = rows
                    .iter()
                    .map(Vec::len)
                    .max()
                    .unwrap_or(0)
                    .max(align.len());
                let cells = cols.checked_mul(rows.len())?;
                if cols > MAX_TABLE_COLUMNS
                    || cells > MAX_TABLE_CELLS
                    || rows
                        .iter()
                        .flatten()
                        .any(|cell| cell.text.chars().nth(MAX_CELL_TEXT).is_some())
                {
                    return None;
                }
                cells
            }
            Block::Details { blocks, .. }
            | Block::Quote(_, blocks)
            | Block::Footnote(_, blocks) => table_cells(blocks)?,
            Block::List(_, items) => {
                for item in items {
                    total += table_cells(&item.blocks)?;
                }
                0
            }
            _ => 0,
        };
        if total > MAX_PAGE_CELLS {
            return None;
        }
    }
    Some(total)
}

/// 嵌套结构由排版引擎整块处理，合并计量其中的代码行。
fn code_lines(block: &Block) -> usize {
    match block {
        Block::Code { text, .. } => text.split('\n').count(),
        Block::Details { blocks, .. } | Block::Quote(_, blocks) | Block::Footnote(_, blocks) => {
            blocks.iter().map(code_lines).sum()
        }
        Block::List(_, items) => items.iter().flat_map(|i| &i.blocks).map(code_lines).sum(),
        _ => 0,
    }
}

/// 在读取线程按整行拆分长代码块，各段沿用原块起点和原文对照。
fn sections(blocks: Vec<Block>, starts: &mut Vec<usize>, limit: usize) -> Option<Vec<Block>> {
    let mut result = Vec::with_capacity(blocks.len());
    let old = std::mem::take(starts);
    for (i, block) in blocks.into_iter().enumerate() {
        let base = old.get(i).copied().unwrap_or_default();
        if let Block::Code { lang, text, map } = &block
            && text.split('\n').nth(512).is_some()
        {
            let mut start = 0;
            loop {
                let end = text[start..]
                    .match_indices('\n')
                    .nth(511)
                    .map_or(text.len(), |(at, _)| start + at);
                if result.len() >= limit || lang.len() > 1024 {
                    return None;
                }
                result.push(Block::Code {
                    lang: lang.clone(),
                    text: text[start..end].to_owned(),
                    map: map.section(start..end),
                });
                starts.push(base);
                if end == text.len() {
                    break;
                }
                start = end + 1;
            }
        } else {
            if code_lines(&block) > 4096 {
                return None;
            }
            starts.push(base);
            result.push(block);
        }
    }
    Some(result)
}

impl Typeset {
    /// 由块 `blocks` 创建内容，`chars` 是文字的字符数，`cells` 是表格的单元格数。
    fn new(blocks: Vec<Block>, chars: usize, cells: usize) -> Self {
        let mut hasher = DefaultHasher::new();
        blocks.hash(&mut hasher);
        let toggles = blocks.iter().any(has_toggles);
        let mut counts = std::collections::HashMap::new();
        let repeats: Arc<[u32]> = if toggles {
            blocks
                .iter()
                .map(|block| {
                    if !has_toggles(block) {
                        return 0;
                    }
                    let hash = winc_typeset::memo_key(|h| block.hash(h));
                    *counts.entry(hash).and_modify(|n| *n += 1).or_insert(0)
                })
                .collect()
        } else {
            Arc::default()
        };
        let (count, bytes) = storage(&blocks);
        let costs: Arc<[usize]> = blocks
            .iter()
            .map(|b| {
                let (nested, bytes) = storage(std::slice::from_ref(b));
                nested
                    .max(bytes.div_ceil(4096))
                    .max(code_lines(b).div_ceil(32))
                    .min(128)
            })
            .collect();
        Self {
            activate: false,
            toggles,
            storage: (
                count,
                bytes + size_of_val(repeats.as_ref()) + size_of_val(costs.as_ref()),
            ),
            costs,
            repeats,
            images: images::collect(&blocks).into(),
            blocks: blocks.into(),
            chars,
            cells,
            source: None,
            controls: Vec::new(),
            starts: Arc::default(),
            hash: hasher.finish(),
        }
    }

    fn with_source(mut self, text: &str, starts: Vec<usize>) -> Self {
        let mut hash = DefaultHasher::new();
        (self.hash, text, &starts, &self.controls).hash(&mut hash);
        self.hash = hash.finish();
        self.storage.1 += text.len()
            + size_of_val(starts.as_slice())
            + self.controls.capacity() * size_of::<(u32, char)>();
        self.source = Some(text.into());
        self.starts = starts.into();
        self
    }

    /// 解析时只使用页面剩余的块数、字节和字符配额。
    pub(in crate::app::plugins) fn bounded(
        source: &str,
        limit: usize,
        bytes: usize,
        chars: usize,
    ) -> Option<Self> {
        let mut starts = Vec::new();
        let (blocks, chars) = parse_bounded_at(source, limit, bytes, chars, |at| starts.push(at))?;
        let blocks = sections(blocks, &mut starts, limit)?;
        let cells = table_cells(&blocks)?;
        let result = Self::new(blocks, chars, cells).with_source(source, starts);
        (result.storage.1 <= bytes).then_some(result)
    }

    /// 公式 `tex`：`display` 为真时单独成块，否则放在一个段落里，与正文同样的字号。
    pub(crate) fn math(tex: &str, display: bool) -> Self {
        let chars = tex.chars().count();
        if tex.trim().is_empty() {
            return Self::new(Vec::new(), chars, 0);
        }
        let block = match display {
            true => Block::Math(tex.to_owned(), 0),
            false => Block::Paragraph(styled(tex, Style::MATH)),
        };
        Self::new(vec![block], chars, 0)
    }

    /// 转换表格，局部替换时拒绝排放后超出行列或单元格限制的内容。
    pub(crate) fn table(
        spec: &TableSpec,
        strict: bool,
        plain: fn(&str, usize, bool) -> String,
    ) -> Option<Self> {
        let (mut blocks, cells) = table_blocks(spec, strict)?;
        let mut source = String::new();
        let mut starts = Vec::new();
        let mut controls = Vec::new();
        let mut append =
            |source: &mut String, inline: &mut Inline, base: usize, multiline| {
                if inline.text.chars().any(|c| {
                    c.is_control() || crate::app::plugins::code::messages::is_bidi_control(c)
                }) {
                    let shown = plain(&inline.text, MAX_CELL_TEXT, multiline);
                    super::record_controls(&mut controls, source.len(), &inline.text, &shown);
                    inline.text = shown;
                    if let Some(run) = inline.runs.first_mut() {
                        run.end = inline.text.len();
                    }
                }
                inline.map_verbatim(source.len() - base);
                source.push_str(&inline.text);
            };
        for block in &mut blocks {
            if !source.is_empty() {
                source.push('\n');
            }
            let base = source.len();
            starts.push(base);
            match block {
                Block::Paragraph(caption) => {
                    append(&mut source, caption, base, false);
                }
                Block::Table(_, rows, _) => {
                    for (r, row) in rows.iter_mut().enumerate() {
                        if r != 0 {
                            source.push('\n');
                        }
                        for (c, cell) in row.iter_mut().enumerate() {
                            if c != 0 {
                                source.push('\t');
                            }
                            append(&mut source, cell, base, true);
                        }
                    }
                }
                _ => {}
            }
        }
        let cells_text = spec.head.iter().chain(&spec.body).flatten();
        let chars = cells_text
            .map(|cell| cell.text.chars().count() - cell.text.matches("\r\n").count())
            .sum::<usize>()
            + spec.caption.chars().count();
        let mut result = Self::new(blocks, chars, cells);
        result.controls = controls;
        Some(result.with_source(&source, starts))
    }
}

/// 文字 `text` 全部用一种样式 `flags` 的行内文字。
fn styled(text: &str, flags: u16) -> Inline {
    let mut inline = Inline::default();
    if !text.is_empty() {
        inline.text = text.to_owned();
        inline.runs.push(Run {
            end: text.len(),
            style: Style {
                flags,
                link: 0,
                color: 0,
                background: 0,
            },
        });
    }
    inline
}

/// 对 `blocks` 中的每段行内文字（含嵌套的块和表格单元格）依次调用 `f`。
fn each_inline(blocks: &[Block], f: &mut dyn FnMut(&Inline)) {
    for block in blocks {
        match block {
            Block::Paragraph(inline) | Block::Heading(_, inline) => f(inline),
            Block::Table(_, rows, _) => {
                for cell in rows.iter().flatten() {
                    f(cell);
                }
            }
            Block::Details {
                summary, blocks, ..
            } => {
                f(summary);
                each_inline(blocks, f);
            }
            Block::Quote(_, inner) | Block::Footnote(_, inner) => each_inline(inner, f),
            Block::List(_, items) => {
                for item in items {
                    each_inline(&item.blocks, f);
                }
            }
            Block::Code { .. } | Block::Math(..) | Block::Rule(_) => {}
        }
    }
}

/// 表格格子的占位：空格子、被跨行跨列的单元格盖住的格子，或单元格 `Cell` 的左上角。
#[derive(Clone, Copy)]
enum Slot<'a> {
    Empty,
    Covered,
    Cell(&'a Cell),
}

/// 格子是否已被单元格占用。
fn taken(slot: Option<&Slot<'_>>) -> bool {
    matches!(slot, Some(Slot::Covered | Slot::Cell(_)))
}

/// 把一组行 `rows` 按 HTML 表格的规则放进格子：单元格接在上一个单元格之后，跳过被上方单元格
/// 的跨行盖住的格子。跨列、跨行不越过第 [`MAX_TABLE_COLUMNS`] 列、已被占用的格子和这一组行的
/// 最后一行，更靠右的单元格被略去。返回的每一行长度不一，较短的行右边没有格子。
fn place(rows: &[Vec<Cell>], limit: Option<usize>) -> Option<Vec<Vec<Slot<'_>>>> {
    let mut grid: Vec<Vec<Slot<'_>>> = vec![Vec::new(); rows.len()];
    for (r, row) in rows.iter().enumerate() {
        let mut c = 0;
        for cell in row {
            while taken(grid[r].get(c)) {
                c += 1;
            }
            if limit.is_some_and(|max| c + cell.colspan > max) {
                return None;
            }
            if c >= MAX_TABLE_COLUMNS {
                break;
            }
            let wide = cell.colspan.clamp(1, MAX_TABLE_COLUMNS - c);
            let cols = (c..c + wide)
                .take_while(|&i| !taken(grid[r].get(i)))
                .count();
            let lines = cell.rowspan.clamp(1, rows.len() - r);
            for line in grid.iter_mut().skip(r).take(lines) {
                if line.len() < c + cols {
                    line.resize(c + cols, Slot::Empty);
                }
            }
            for (down, line) in grid.iter_mut().skip(r).take(lines).enumerate() {
                for slot in &mut line[c..c + cols] {
                    *slot = Slot::Covered;
                }
                if down == 0 {
                    line[c] = Slot::Cell(cell);
                }
            }
            c += cols;
        }
    }
    Some(grid)
}

/// 把表格 `spec` 转成预览使用的块和单元格数。
///
/// 单元格按 [`place`] 的规则放进格子，跨行跨列的单元格文字留在左上角，被盖住的格子为空。表头
/// 的第一行由排版引擎加粗，其后的表头行和标有 `header` 的表体单元格另加粗体。每列的对齐方式取
/// 该列中最先指定对齐的单元格。行数乘列数超过 [`MAX_TABLE_CELLS`] 时略去最后的行。标题排在
/// 表格上方，用次要颜色。没有任何单元格时不生成表格。
fn table_blocks(spec: &TableSpec, strict: bool) -> Option<(Vec<Block>, usize)> {
    let mut blocks = Vec::new();
    if !spec.caption.is_empty() {
        blocks.push(Block::Paragraph(styled(&spec.caption, Style::SYNTAX)));
    }
    let rows = spec.head.len() + spec.body.len();
    let limit = strict.then(|| MAX_TABLE_COLUMNS.min(MAX_TABLE_CELLS / rows.max(1)));
    let head = place(&spec.head, limit)?;
    let body = place(&spec.body, limit)?;
    let cols = head.iter().chain(&body).map(Vec::len).max().unwrap_or(0);
    let total = head.len() + body.len();
    if cols == 0 || total == 0 {
        return Some((blocks, 0));
    }
    let kept = total.min(MAX_TABLE_CELLS / cols);
    let mut aligns = vec![Align::None; cols];
    let mut rows = Vec::with_capacity(kept);
    let all = head
        .iter()
        .map(|row| (row, true))
        .chain(body.iter().map(|row| (row, false)));
    for (r, (row, in_head)) in all.take(kept).enumerate() {
        let mut cells = Vec::with_capacity(cols);
        for (c, align) in aligns.iter_mut().enumerate() {
            let Some(Slot::Cell(cell)) = row.get(c).copied() else {
                cells.push(Inline::default());
                continue;
            };
            if *align == Align::None {
                *align = cell.align;
            }
            let bold = match in_head {
                true => r > 0,
                false => cell.header,
            };
            let flags = if bold { Style::STRONG } else { 0 };
            cells.push(styled(&cell.text, flags));
        }
        rows.push(cells);
    }
    blocks.push(Block::Table(aligns, rows, !head.is_empty()));
    Some((blocks, kept * cols))
}

/// 记录被空格或换行替代的字符，复制时还原（跳过已剥离的双向控制符）。
pub(in crate::app::plugins) fn record_controls(
    out: &mut Vec<(u32, char)>,
    base: usize,
    source: &str,
    piece: &str,
) {
    if !source.starts_with(piece) {
        let mut raw = source.chars().peekable();
        for (at, shown) in piece.char_indices() {
            let c = loop {
                let Some(c) = raw.next() else { return };
                if !crate::app::plugins::code::messages::is_bidi_control(c) {
                    break c;
                }
            };
            if c != shown {
                let pos = (base + at) as u32;
                out.push((pos, c));
                if c == '\r' && shown == '\n' && raw.next_if_eq(&'\n').is_some() {
                    out.push((pos, '\n'));
                }
            }
        }
    }
}
