//! 块把手菜单的块操作：复制、剪切、粘贴、删除、转换为，以及光标所在的块。
//!
//! 这里规划原文的改动（纯函数）并提交改动（一次事务，撤销一次恢复）。改动按操作分三种：
//!
//! - 删除：删掉单元的正文各行和紧跟其后的一个空行，列表项删除后有序列表重新编号。
//! - 粘贴：顶层块插在该块之后（块间各留一个空行），列表项变成同级新项。
//! - 转换为：按目标类型改写单元的原文行，周围的空行不动。
//!
//! 改动的形状照 `TextMove`：各处改动按起点从后往前排列。提交前重新解析改写后的原文，核对
//! 块结构符合预期（删除少一个块、转换后是目标类型、粘贴多出相应的块），不符时放弃改写。

use std::ops::Range;
use std::rc::Rc;

use winc_core::{Change, EditKind, Lines, Selection, Transaction};
use winc_i18n::t;
use winc_preview::markdown::{Alert, Block, IMAGE_MARK, Inline, Item, ListItems, Markdown};

use super::drag::Element;
use super::drag::rewrite::{Edit, Source, TextMove, body_end, line_start};
use crate::app::App;
use crate::app::preview::markdown::INLINE_PARSE;
use crate::app::preview::markdown::drag::{drag_ready, element_movable};

mod convert;
mod edit;
#[cfg(test)]
mod tests;

/// 「转换为」的目标类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum BlockTarget {
    /// 正文段落。
    Paragraph,
    /// 标题（1–5 级用于菜单转换，6 级可作为当前块类型识别）。
    Heading(u8),
    /// 有序列表。
    Ordered,
    /// 无序列表。
    Bullet,
    /// 任务列表。
    Task,
    /// 代码块。
    Code,
    /// 引用。
    Quote,
    /// GFM 提示块。
    Callout(Alert),
}

/// 顶部横排快捷转换网格的完整候选顺序（2 行 × 每行 6 格，共 12 项）：第一行是六级标题。
pub(crate) const QUICK_TARGETS: [BlockTarget; 12] = [
    BlockTarget::Heading(1),
    BlockTarget::Heading(2),
    BlockTarget::Heading(3),
    BlockTarget::Heading(4),
    BlockTarget::Heading(5),
    BlockTarget::Heading(6),
    BlockTarget::Paragraph,
    BlockTarget::Ordered,
    BlockTarget::Bullet,
    BlockTarget::Task,
    BlockTarget::Code,
    BlockTarget::Quote,
];

/// GFM 提示块的种类顺序。
pub(crate) use convert::ALERTS as CALLOUT_ALERTS;

/// 块把手菜单里的转换选项：顶部快捷转换网格和是否展示「转换为提示块」子菜单。
///
/// 规则如下：
/// - 表格、分隔线、折叠块、公式块、含图段落、脚注不可转换，两者都隐藏。
/// - 代码块展示全部 12 个快捷按钮，隐藏「转换为提示块」子菜单。
/// - 提示块在快捷按钮中隐藏「代码块」与「引用」（展示其余 10 个），并展示「转换为提示块」子菜单。
/// - 正文、标题、无序/有序/任务列表、引用（以及多项列表中的单项）展示全部 12 个快捷按钮和
///   「转换为提示块」子菜单。
pub(crate) fn turn_options(current: Option<BlockTarget>) -> (Vec<BlockTarget>, bool) {
    let Some(current) = current else {
        return (Vec::new(), false);
    };
    match current {
        BlockTarget::Code => (QUICK_TARGETS.to_vec(), false),
        BlockTarget::Callout(_) => (
            QUICK_TARGETS
                .into_iter()
                .filter(|target| !matches!(target, BlockTarget::Code | BlockTarget::Quote))
                .collect(),
            true,
        ),
        _ => (QUICK_TARGETS.to_vec(), true),
    }
}

/// 解析结果中单元当前的类型，不可转换的类型返回 `None`。
pub(crate) fn current_target(block: &Block, item: Option<&Item>) -> Option<BlockTarget> {
    if let Some(item) = item {
        return match block {
            Block::List(Some(_), _) => Some(BlockTarget::Ordered),
            Block::List(None, _) if item.task.is_some() => Some(BlockTarget::Task),
            Block::List(None, _) => Some(BlockTarget::Bullet),
            _ => None,
        };
    }
    match block {
        Block::Paragraph(inline) if has_image(inline) => None,
        Block::Paragraph(_) => Some(BlockTarget::Paragraph),
        Block::Heading(level, _) => Some(BlockTarget::Heading(*level)),
        Block::List(Some(_), _) => Some(BlockTarget::Ordered),
        Block::List(None, items) => {
            if items.first().is_some_and(|item| item.task.is_some()) {
                Some(BlockTarget::Task)
            } else {
                Some(BlockTarget::Bullet)
            }
        }
        Block::Quote(None, _) => Some(BlockTarget::Quote),
        Block::Quote(Some(alert), _) => Some(BlockTarget::Callout(*alert)),
        Block::Code { .. } => Some(BlockTarget::Code),
        Block::Table(..)
        | Block::Rule(..)
        | Block::Footnote(..)
        | Block::Details { .. }
        | Block::Math(..) => None,
    }
}

/// 这一段里有没有图片。
///
/// 含图片的段落不提供「转换为」：转成标题、列表或引用只是给图片套一层标记，转成代码块
/// 则会把图片变成普通文字。
fn has_image(inline: &Inline) -> bool {
    inline.text.contains(IMAGE_MARK)
}

/// 单元的 Markdown 原文（正文 + 一个换行），用于复制和剪切。
pub(super) fn element_source(
    source: &str,
    ranges: &[Range<usize>],
    element: Element,
    list: Option<&ListItems>,
) -> Option<String> {
    let range = match element {
        Element::Block(block) => {
            let range = ranges.get(block)?.clone();
            line_start(source, range.start)..range.end
        }
        Element::Item { block, item } => {
            let list = list?;
            let rel = list.ranges.get(item)?;
            let base = ranges.get(block)?.start;
            base + rel.start..base + rel.end
        }
    };
    let text = source.get(range)?;
    let end = body_end(text);
    let mut out = text[..end].to_owned();
    out.push('\n');
    Some(out)
}

/// 删除 `element` 的原文改动。
///
/// 顶层块删掉正文各行和紧跟其后的一个空行，是最后一个块时改为删掉紧邻其前的一个空行，文首
/// 空行不动。列表项删掉该项各行和它之后、下一项之前的空行，是最后一项时删它前面的空行，
/// 有序列表重新编号。
pub(super) fn plan_delete<S: Source + ?Sized>(
    source: &S,
    ranges: &[Range<usize>],
    element: Element,
    list: Option<&ListItems>,
    // 删除沿用原文的行尾：删掉的是原文里已有的那些行，不新写行尾。
    _eol: &str,
) -> Option<TextMove> {
    let edit = match element {
        Element::Block(block) => edit::delete_block(source, ranges, block)?,
        Element::Item { block, item } => {
            let list = list?;
            edit::delete_item(source, ranges, block, list, item)?
        }
    };
    Some(move_of(edit, matches!(element, Element::Item { .. })))
}

/// 在 `element` 下方插入 `text`（剪贴板内容，按空行切块）的原文改动。
///
/// 顶层块在该块之后插入，块间各留一个空行，文末不留多余尾随空行。列表项每块变成一个同级
/// 新项（列表块按项拆开），之后有序列表重新编号。剪贴板为空或只有空白时不改动。
pub(super) fn plan_paste<S: Source + ?Sized>(
    source: &S,
    ranges: &[Range<usize>],
    element: Element,
    list: Option<&ListItems>,
    text: &str,
    eol: &str,
) -> Option<TextMove> {
    let edit = match element {
        Element::Block(block) => {
            let blocks = edit::paste_blocks(text);
            edit::paste_block(source, ranges, block, &blocks, eol)?
        }
        Element::Item { block, item } => {
            let list = list?;
            let items = edit::paste_items(text);
            edit::paste_item(source, ranges, block, list, item, &items, eol)?
        }
    };
    Some(move_of(edit, matches!(element, Element::Item { .. })))
}

/// 把 `element` 转换成 `target` 的原文改动，已经是该类型时返回 `None`。
pub(super) fn plan_convert<S: Source + ?Sized>(
    source: &S,
    ranges: &[Range<usize>],
    element: Element,
    list: Option<&ListItems>,
    target: BlockTarget,
    eol: &str,
) -> Option<TextMove> {
    let edit = match element {
        Element::Block(block) => edit::convert_block_edit(source, ranges, block, target, eol)?,
        Element::Item { block, item } => {
            let list = list?;
            edit::convert_item_edit(source, ranges, block, list, item, target, eol)?
        }
    };
    Some(move_of(edit, matches!(element, Element::Item { .. })))
}

/// 把一处改动写成一次改写：光标落在改动指定的位置。
fn move_of(edit: edit::Edit, items: bool) -> TextMove {
    TextMove::with_caret(
        vec![Edit {
            range: edit.range,
            text: edit.text,
        }],
        items,
        edit.caret,
    )
}

/// 改写后应当满足的块结构：核对改写没有意外合并或拆开块。
#[derive(Debug, Clone, Copy)]
enum Expect {
    /// 删除一个顶层块：顶层块数少一个。
    DeleteBlock,
    /// 删除一个列表项：顶层块数不变，该列表的项数少一个。
    DeleteItem {
        /// 列表所在的顶层块序号。
        block: usize,
    },
    /// 转换一个顶层块：顶层块数不变，该块是目标类型。
    ConvertBlock {
        /// 顶层块序号。
        block: usize,
        /// 目标类型。
        target: BlockTarget,
    },
    /// 转换列表项的任务框：顶层块数不变，该列表的项数不变，该项是（或不是）任务项。
    ConvertItemTask {
        /// 列表所在的顶层块序号。
        block: usize,
        /// 列表项序号。
        item: usize,
        /// 转换后该项是否是任务项。
        task: bool,
    },
    /// 列表项原位拆成独立块：前后剩余列表与新块各自成块，原位的新块是目标类型。
    SplitItem {
        /// 原列表所在的顶层块序号。
        block: usize,
        /// 原项之前是否还有剩余列表项。
        has_before: bool,
        /// 原项之后是否还有剩余列表项。
        has_after: bool,
        /// 目标类型。
        target: BlockTarget,
    },
    /// 粘贴若干块：顶层块数多出这些块。
    PasteBlocks {
        /// 粘贴的块数。
        count: usize,
    },
    /// 粘贴若干列表项：顶层块数不变，该列表的项数多出这些项。
    PasteItems {
        /// 列表所在的顶层块序号。
        block: usize,
        /// 粘贴的项数。
        count: usize,
    },
}

/// 解析结果中顶层块的数量（空块不计：空段落与脚注前的分隔线）。
fn block_count(parsed: &Markdown) -> usize {
    parsed
        .blocks
        .iter()
        .zip(&parsed.ranges)
        .filter(|(_, range)| !range.is_empty())
        .count()
}

/// 解析结果中第 `index` 个非空顶层块。
fn nth_non_empty(parsed: &Markdown, index: usize) -> Option<&Block> {
    parsed
        .blocks
        .iter()
        .zip(&parsed.ranges)
        .filter(|(_, range)| !range.is_empty())
        .nth(index)
        .map(|(block, _)| block)
}

/// 解析结果中第 `block` 个顶层块的列表项数，不是列表时为 0。
fn item_count(parsed: &Markdown, block: usize) -> usize {
    match parsed.blocks.get(block) {
        Some(Block::List(_, items)) => items.len(),
        _ => 0,
    }
}

/// 块是不是目标类型。
fn matches_target(block: &Block, target: BlockTarget) -> bool {
    match (block, target) {
        (Block::Paragraph(_), BlockTarget::Paragraph) => true,
        (Block::Heading(level, _), BlockTarget::Heading(want)) => *level == want,
        (Block::List(Some(_), _), BlockTarget::Ordered) => true,
        (Block::List(None, items), BlockTarget::Bullet) => {
            !items.first().is_some_and(|item| item.task.is_some())
        }
        (Block::List(None, items), BlockTarget::Task) => {
            items.first().is_some_and(|item| item.task.is_some())
        }
        (Block::Quote(None, _), BlockTarget::Quote) => true,
        (Block::Quote(Some(alert), _), BlockTarget::Callout(want)) => *alert == want,
        (Block::Code { lang, .. }, BlockTarget::Code) => !lang.eq_ignore_ascii_case("math"),
        _ => false,
    }
}

impl Expect {
    /// 改写后的原文是否满足预期。
    fn accepts(&self, before: &Markdown, after: &Markdown) -> bool {
        match self {
            Expect::DeleteBlock => block_count(after) + 1 == block_count(before),
            Expect::DeleteItem { block } => {
                block_count(after) == block_count(before)
                    && item_count(after, *block) + 1 == item_count(before, *block)
            }
            // 转换只改单元的原文行：块数可能变（标题变成正文时与后一块并成一块），
            // 核对目标位置的块是目标类型即可。
            Expect::ConvertBlock { block, target } => after
                .blocks
                .get(*block)
                .is_some_and(|block| matches_target(block, *target)),
            Expect::ConvertItemTask { block, item, task } => {
                block_count(after) == block_count(before)
                    && item_count(after, *block) == item_count(before, *block)
                    && after
                        .blocks
                        .get(*block)
                        .and_then(|block| match block {
                            Block::List(_, items) => Some(items),
                            _ => None,
                        })
                        .and_then(|items| items.get(*item))
                        .is_some_and(|item| item.task.is_some() == *task)
            }
            Expect::SplitItem {
                block,
                has_before,
                has_after,
                target,
            } => {
                let added = usize::from(*has_before) + usize::from(*has_after);
                let before_non_empty = before
                    .ranges
                    .iter()
                    .take(*block)
                    .filter(|r| !r.is_empty())
                    .count();
                let target_index = before_non_empty + usize::from(*has_before);
                block_count(after) == block_count(before) + added
                    && nth_non_empty(after, target_index)
                        .is_some_and(|block| matches_target(block, *target))
            }
            Expect::PasteBlocks { count } => block_count(after) == block_count(before) + count,
            Expect::PasteItems { block, count } => {
                block_count(after) == block_count(before)
                    && item_count(after, *block) == item_count(before, *block) + count
            }
        }
    }
}

/// 单元的原文上下文：全文、各顶层块的字节范围、列表拆分结果。
type BlockContext = (String, Vec<Range<usize>>, Option<Rc<ListItems>>);

impl App {
    /// 复制 `element` 的 Markdown 原文到系统剪贴板，返回是否写了剪贴板。
    ///
    /// 单元不可操作、文档不可编辑或排版与当前文字不一致时什么都不做。
    pub(in crate::app) fn markdown_block_copy(&mut self, element: Element) -> bool {
        if !self.block_menu_ready(element) {
            return false;
        }
        let Some(text) = self.block_source(element) else {
            return false;
        };
        self.try_copy_text(text)
    }

    /// `element` 当前的块类型，排版与当前文字不一致或不可转换时返回 `None`。
    pub(in crate::app) fn markdown_block_current(&self, element: Element) -> Option<BlockTarget> {
        let md = &self.preview.markdown;
        let doc = self.editor.active()?;
        let laid = md.layout.as_ref()?;
        if laid.source != md.parse_serial || md.checked != Some(doc.revision) {
            return None;
        }
        let parsed = md.parsed.as_deref()?;
        let block = parsed.blocks.get(element.block())?;
        let item = match element {
            Element::Block(_) => None,
            Element::Item { block, item } => match parsed.blocks.get(block) {
                Some(Block::List(_, items)) => items.get(item),
                _ => None,
            },
        };
        current_target(block, item)
    }

    /// `element` 在块把手菜单里的转换选项：顶部快捷转换网格和是否展示「转换为提示块」子菜单。
    pub(in crate::app) fn markdown_block_turn_options(
        &self,
        element: Element,
    ) -> (Vec<BlockTarget>, bool) {
        turn_options(self.markdown_block_current(element))
    }

    /// 剪切 `element`：复制它的 Markdown 原文并删掉它，返回是否改动了文档。
    ///
    /// 核对删除后的块结构后写入剪贴板，写入成功才应用删除。
    pub(in crate::app) fn markdown_block_cut(&mut self, element: Element) -> bool {
        if !self.block_menu_ready(element) {
            return false;
        }
        let Some(text) = self.block_source(element) else {
            return false;
        };
        let Some((moved, expect)) = self.plan_block_delete(element) else {
            return false;
        };
        self.commit_block_move(&moved, &expect, Some(text))
    }

    /// 删除 `element` 的原文，返回是否改动了文档。
    pub(in crate::app) fn markdown_block_delete(&mut self, element: Element) -> bool {
        if !self.block_menu_ready(element) {
            return false;
        }
        let Some((moved, expect)) = self.plan_block_delete(element) else {
            return false;
        };
        self.commit_block_move(&moved, &expect, None)
    }

    /// 把剪贴板的内容粘贴到 `element` 下方，返回是否改动了文档。
    pub(in crate::app) fn markdown_block_paste(&mut self, element: Element) -> bool {
        if !self.block_menu_ready(element) {
            return false;
        }
        let Some(text) = self.clipboard_text() else {
            return false;
        };
        let Some((moved, expect)) = self.plan_block_paste(element, &text) else {
            return false;
        };
        self.commit_block_move(&moved, &expect, None)
    }

    /// 把 `element` 转换成 `target`，返回是否改动了文档。
    pub(in crate::app) fn markdown_block_convert(
        &mut self,
        element: Element,
        target: BlockTarget,
    ) -> bool {
        if !self.block_menu_ready(element) {
            return false;
        }
        let Some((moved, expect)) = self.plan_block_convert(element, target) else {
            return false;
        };
        self.commit_block_move(&moved, &expect, None)
    }

    /// 块操作是否可以进行：解析结果与当前文字一致、文档可以编辑、单元可以操作。
    fn block_menu_ready(&mut self, element: Element) -> bool {
        if !drag_ready(self) {
            return false;
        }
        if !self.check_markdown_editable() {
            return false;
        }
        element_movable(self, element)
    }

    /// `element` 的 Markdown 原文，排版与当前文档不一致时没有。
    fn block_source(&self, element: Element) -> Option<String> {
        let (text, ranges, list) = self.block_context(element)?;
        element_source(&text, &ranges, element, list.as_deref())
    }

    /// 原文、各顶层块的字节范围与列表拆分结果，排版与当前文档不一致时没有。
    fn block_context(&self, element: Element) -> Option<BlockContext> {
        let md = &self.preview.markdown;
        let doc = self.editor.active()?;
        let laid = md.layout.as_ref()?;
        if laid.source != md.parse_serial || md.checked != Some(doc.revision) {
            return None;
        }
        let rope = doc.text().rope()?;
        let text = rope.to_string();
        let list = md.drag.list_items(self, element.block());
        Some((text, laid.ranges.clone(), list))
    }

    /// 删除的原文改动与改写后应当满足的块结构。
    fn plan_block_delete(&self, element: Element) -> Option<(TextMove, Expect)> {
        let (text, ranges, list) = self.block_context(element)?;
        let doc = self.editor.active()?;
        let eol = doc.line_ending.as_str();
        let moved = plan_delete(text.as_str(), &ranges, element, list.as_deref(), eol)?;
        let expect = match element {
            Element::Block(_) => Expect::DeleteBlock,
            Element::Item { block, .. } => Expect::DeleteItem { block },
        };
        Some((moved, expect))
    }

    /// 粘贴的原文改动与改写后应当满足的块结构。
    fn plan_block_paste(&self, element: Element, text: &str) -> Option<(TextMove, Expect)> {
        let (source, ranges, list) = self.block_context(element)?;
        let doc = self.editor.active()?;
        let eol = doc.line_ending.as_str();
        let moved = plan_paste(
            source.as_str(),
            &ranges,
            element,
            list.as_deref(),
            text,
            eol,
        )?;
        let expect = match element {
            Element::Block(_) => Expect::PasteBlocks {
                count: edit::pasted_block_count(&edit::paste_blocks(text)),
            },
            Element::Item { block, .. } => Expect::PasteItems {
                block,
                count: edit::paste_items(text).len(),
            },
        };
        Some((moved, expect))
    }

    /// 转换的原文改动与改写后应当满足的块结构。
    fn plan_block_convert(
        &self,
        element: Element,
        target: BlockTarget,
    ) -> Option<(TextMove, Expect)> {
        let (source, ranges, list) = self.block_context(element)?;
        let doc = self.editor.active()?;
        let eol = doc.line_ending.as_str();
        let moved = plan_convert(
            source.as_str(),
            &ranges,
            element,
            list.as_deref(),
            target,
            eol,
        )?;
        let expect = match element {
            Element::Block(block) => Expect::ConvertBlock { block, target },
            Element::Item { block, item } => {
                let list = list.as_deref()?;
                let ordered = list.ordered.is_some();
                if !ordered && matches!(target, BlockTarget::Bullet | BlockTarget::Task) {
                    Expect::ConvertItemTask {
                        block,
                        item,
                        task: target == BlockTarget::Task,
                    }
                } else {
                    Expect::SplitItem {
                        block,
                        has_before: item > 0,
                        has_after: item + 1 < list.ranges.len(),
                        target,
                    }
                }
            }
        };
        Some((moved, expect))
    }

    /// 把块操作的改动作为一次编辑应用到文档，并把光标放到指定位置，返回是否已应用。
    ///
    /// 文档只读或超过编辑上限，或改写后的原文不再符合预期的块结构时，不改动原文，并在状态栏
    /// 说明原因。块结构的核对需要重新解析全文，上一次解析超过 [`INLINE_PARSE`] 的文档不核对，
    /// 与 [`commit_text_move`](super::drag::drop::commit_text_move) 一致。
    fn commit_block_move(
        &mut self,
        moved: &TextMove,
        expect: &Expect,
        cut: Option<String>,
    ) -> bool {
        if !self.check_markdown_editable() {
            return false;
        }
        let Some(doc) = self.editor.active() else {
            return false;
        };
        let Some(rope) = doc.text().rope() else {
            return false;
        };
        let lines = rope.line_count();
        let char_at = |byte: usize| rope.byte_to_char(byte.min(rope.len_bytes()));
        let changes: Vec<Change> = moved
            .edits
            .iter()
            .map(|edit| {
                let (start, end) = (char_at(edit.range.start), char_at(edit.range.end));
                Change {
                    start,
                    removed: rope.slice(start..end).to_string(),
                    inserted: edit.text.clone(),
                }
            })
            .collect();
        let mut transaction =
            Transaction::new(changes, doc.selection, doc.selection, EditKind::Other);
        let mut after = rope.clone();
        transaction.apply(&mut after);
        // 核对块结构：改写后的原文不再符合预期时放弃改写。
        let md = &self.preview.markdown;
        let verify = md.cost.is_some_and(|cost| cost <= INLINE_PARSE);
        if verify && let Some(before) = md.parsed.as_deref() {
            let text = after.to_string();
            let reparsed = winc_preview::markdown::parse(&text).with_blank_lines(&text);
            if !expect.accepts(before, &reparsed) {
                self.flash(t!("preview-markdown-drop-restructures"));
                return false;
            }
        }
        let caret = moved.caret.unwrap_or(0);
        let caret = after.byte_to_char(caret.min(after.len_bytes()));
        transaction.extra_before = doc.extra_selections().to_vec();
        transaction.after = Selection::point(caret);
        transaction.extra_after = Vec::new();
        if let Some(text) = cut
            && !self.try_copy_text(text)
        {
            return false;
        }
        let Some(doc) = self.editor.active_mut() else {
            return false;
        };
        doc.apply(transaction);
        doc.goal_cell = None;
        if doc.text().line_count() != lines {
            self.relayout();
        }
        // 块菜单改写后立即以渲染态显示目标效果，不展开原文标记，同时同步 `followed`，
        // 避免下一帧 `live_editing` 把版本号变化当成用户正在键入。
        self.preview.markdown.editing = None;
        self.preview.markdown.goal = None;
        self.preview.markdown.line_end = None;
        self.preview.markdown.selection = None;
        self.preview.markdown.slide = true;
        self.preview.markdown.followed = self
            .live_caret_source()
            .zip(self.editor.active())
            .map(|(source, d)| (d.id, source, d.revision));
        self.ensure_caret_visible();
        self.reset_blink();
        self.request_redraw();
        true
    }
}
