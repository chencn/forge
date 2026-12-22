//! 文档中的内联提示与颜色色块：按字符位置保存，随编辑移动，按行给出显示时占用的虚拟宽度。
//!
//! 提示来自语言服务器，解除接入时一并清除。色块由文档扫描可见行得到（见 `swatches`）。编辑删去
//! 提示或色块所在的字符时移除它，其余的按修改平移。在其所在位置插入文字时随其后的字符后移。
//! 一批修改结束后按当前文本重建一次索引（[`Inlays::reindex`]），绘制和断行时只查索引。

use std::ops::Range;

use ropey::Rope;
use winc_core::text::{Gaps, MAX_LINE_CHARS, text_cells};
use winc_lsp::InlayHint;

use crate::document::swatches::{SWATCH_CELLS, Swatch};

/// 显示提示的行的字符数上限（字符）：超过时该行不显示提示。
///
/// 等于整行读取的上限 [`MAX_LINE_CHARS`]：更长的行按窗口读取，不建立整行的显示列，提示无法
/// 排入。
const LINE_LIMIT: usize = MAX_LINE_CHARS;

/// 一个已放入文档的内联提示。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inlay {
    /// 文档中的字符偏移：提示显示在该位置的字符之前。
    pub at: usize,
    /// 服务器给出的提示。
    pub hint: InlayHint,
    /// 提供提示的服务器的标识，与 [`Document::attach_lsp`](crate::Document::attach_lsp) 的标识
    /// 相同。
    pub server: u64,
    /// 显示宽度（显示列），含服务器要求的两侧间隔各 1 列。
    pub cells: usize,
    /// 放入文档时的编辑器版本号；提示中的修改只在文档仍是该版本时有效。
    pub revision: u64,
}

impl Inlay {
    /// 创建位于字符偏移 `at` 处的提示，按标签文字和两侧间隔计算显示宽度。
    pub fn new(at: usize, hint: InlayHint, server: u64) -> Self {
        let label = text_cells(hint.text().chars().filter(|&c| c != '\t'), 0, 1);
        let cells = label + usize::from(hint.padding_left) + usize::from(hint.padding_right);
        Self {
            at,
            hint,
            server,
            cells,
            revision: 0,
        }
    }
}

/// 文档的全部内联提示、颜色色块及按行的索引。
#[derive(Debug, Default)]
pub(crate) struct Inlays {
    /// 按位置排列的提示；同一位置的提示按服务器排列（同一服务器的保持其给出的顺序），某个服务器
    /// 更新提示时同一位置上的顺序不变。
    items: Vec<Inlay>,
    /// 各提示所在的（行号，行内列），与 `items` 按相同顺序排列。
    spots: Vec<(usize, usize)>,
    /// 按位置排列的颜色色块。
    swatches: Vec<Swatch>,
    /// 各色块所在的（行号，行内列），与 `swatches` 按相同顺序排列。
    swatch_spots: Vec<(usize, usize)>,
    /// 合并同一位置后各处虚拟宽度所在的行号，与 `gaps` 按相同顺序排列。
    lines: Vec<usize>,
    /// 合并同一位置后的（行内列，显示列数），按行号和列排列。
    gaps: Vec<(usize, usize)>,
    /// 修改之后索引是否尚未重建：此时按没有提示处理，查询不读取过时的索引。
    stale: bool,
}

impl Inlays {
    /// 是否没有提示，也没有色块。
    pub fn is_empty(&self) -> bool {
        self.items.is_empty() && self.swatches.is_empty()
    }

    /// 按一处修改（在 `start` 处删去 `removed` 个字符、插入文字 `inserted`）移动提示和色块，并
    /// 记下索引待重建。一批修改结束后由调用方重建一次（[`Inlays::reindex`]）。
    ///
    /// 耗时与提示和色块的数量成正比，不访问文本：全部替换一次可能修改上万处，逐处重建索引的代价
    /// 与修改数和提示数之积成正比。
    pub fn edit(&mut self, start: usize, removed: usize, inserted: &str) {
        if self.is_empty() && self.gaps.is_empty() {
            return;
        }
        let (end, inserted) = (start + removed, inserted.chars().count());
        self.items.retain(|item| item.at < start || item.at >= end);
        for item in self.items.iter_mut().filter(|item| item.at >= end) {
            item.at = item.at - removed + inserted;
        }
        self.swatches.retain(|s| s.at < start || s.at >= end);
        for swatch in self.swatches.iter_mut().filter(|s| s.at >= end) {
            swatch.at = swatch.at - removed + inserted;
        }
        self.stale = true;
    }

    /// 修改之后索引是否尚未重建。
    pub fn stale(&self) -> bool {
        self.stale
    }

    /// 以 `fresh` 中位于 `lines` 行范围（从 0 起，末端不含）内的提示替换服务器 `server` 的全部
    /// 提示，按 `text` 重建索引；超长的行上的提示略去。范围外的旧提示一并移除：保留的提示限于
    /// 最近一次请求的范围，内存和每次修改的耗时不随浏览过的范围增长。返回提示有变化的行的范围；
    /// 没有变化时为 `None`。
    pub fn replace(
        &mut self,
        text: &Rope,
        server: u64,
        lines: Range<usize>,
        fresh: Vec<Inlay>,
    ) -> Option<Range<usize>> {
        let shown = |at: usize| {
            let line = text.char_to_line(at.min(text.len_chars()));
            let long = text.line(line).len_chars() > LINE_LIMIT;
            (lines.contains(&line) && !long).then_some(line)
        };
        let fresh: Vec<Inlay> = fresh
            .into_iter()
            .filter(|i| shown(i.at).is_some())
            .collect();
        let old: Vec<Inlay> = (self.items)
            .extract_if(.., |item| item.server == server)
            .collect();
        let same = old == fresh;
        let line = |at: usize| text.char_to_line(at.min(text.len_chars()));
        let touched = old.iter().chain(&fresh).map(|item| line(item.at));
        let range = touched
            .clone()
            .min()
            .zip(touched.max())
            .map(|(a, b)| a..b + 1);
        self.items.extend(fresh);
        self.items.sort_by_key(|item| (item.at, item.server));
        self.reindex(text);
        range.filter(|_| !same)
    }

    /// 以服务器补充了详情的 `hint` 更新第 `line` 行第 `nth` 条提示（序号同 [`Inlays::within`]）；
    /// 提示已不存在或文字有变化时不更新，返回是否已更新。
    pub fn resolve(&mut self, line: usize, nth: usize, hint: InlayHint) -> bool {
        if self.stale {
            return false;
        }
        let from = self.spots.partition_point(|&(l, _)| l < line);
        let Some(item) = self
            .items
            .get_mut(from + nth)
            .filter(|_| self.spots.get(from + nth).is_some_and(|&(l, _)| l == line))
        else {
            return false;
        };
        if item.hint.text() != hint.text() {
            return false;
        }
        // 应答缺少的字段沿用原有的：说明、位置和修改只会补充，不会因获取详情而丢失。
        let old = std::mem::replace(&mut item.hint, hint);
        let new = &mut item.hint;
        if new.text_edits.is_empty() {
            new.text_edits = old.text_edits;
        }
        new.tooltip = new.tooltip.take().or(old.tooltip);
        if new.label.len() == old.label.len() {
            for (part, was) in new.label.iter_mut().zip(old.label) {
                part.tooltip = part.tooltip.take().or(was.tooltip);
                part.location = part.location.take().or(was.location);
            }
        }
        true
    }

    /// 移除服务器 `server` 的全部提示（`None` 为全部服务器），返回提示原来所在的行的范围；没有
    /// 移除任何提示时为 `None`。
    pub fn remove(&mut self, text: &Rope, server: Option<u64>) -> Option<Range<usize>> {
        let mine = |item: &Inlay| server.is_none_or(|server| item.server == server);
        let lines = (self.items.iter().zip(&self.spots))
            .filter(|(item, _)| mine(item))
            .map(|(_, &(line, _))| line);
        let range = lines
            .clone()
            .min()
            .zip(lines.max())
            .map(|(a, b)| a..b + 1)?;
        self.items.retain(|item| !mine(item));
        self.reindex(text);
        Some(range)
    }

    /// 返回有提示或色块的行的范围。都没有时为 `None`。
    pub fn lines(&self, text: &Rope) -> Option<Range<usize>> {
        let first = [
            self.items.first().map(|i| i.at),
            self.swatches.first().map(|s| s.at),
        ];
        let last = [
            self.items.last().map(|i| i.at),
            self.swatches.last().map(|s| s.at),
        ];
        let line = |at: usize| text.char_to_line(at.min(text.len_chars()));
        let first = first.into_iter().flatten().min()?;
        let last = last.into_iter().flatten().max()?;
        Some(line(first)..line(last) + 1)
    }

    /// 按当前文本 `text` 重新计算各提示和色块所在的行和列，以及各行合并后的虚拟宽度。位置超出
    /// 文本的提示和色块移除。同一位置的色块排在提示之后，紧挨其后的字符。
    pub fn reindex(&mut self, text: &Rope) {
        self.stale = false;
        let end = text.len_chars();
        self.items.retain(|item| item.at <= end);
        self.swatches.retain(|swatch| swatch.at < end);
        let spot = |at: usize| {
            let line = text.char_to_line(at);
            (line, at - text.line_to_char(line))
        };
        self.spots.clear();
        self.spots
            .extend(self.items.iter().map(|item| spot(item.at)));
        self.swatch_spots.clear();
        (self.swatch_spots).extend(self.swatches.iter().map(|swatch| spot(swatch.at)));
        self.lines.clear();
        self.gaps.clear();
        let hints = self.spots.iter().zip(&self.items);
        let mut hints = hints.map(|(&spot, item)| (spot, item.cells)).peekable();
        let swatches = self.swatch_spots.iter().map(|&spot| (spot, SWATCH_CELLS));
        let mut swatches = swatches.peekable();
        loop {
            let next = match (hints.peek(), swatches.peek()) {
                (Some(&(a, _)), Some(&(b, _))) if b < a => swatches.next(),
                (Some(_), _) => hints.next(),
                (None, _) => swatches.next(),
            };
            let Some(((line, col), cells)) = next else {
                break;
            };
            match (self.lines.last(), self.gaps.last_mut()) {
                (Some(&last), Some(gap)) if last == line && gap.0 == col => gap.1 += cells,
                _ => {
                    self.lines.push(line);
                    self.gaps.push((col, cells));
                }
            }
        }
    }

    /// 以 `fresh` 替换全部色块（按位置排列），按 `text` 重建索引。`fresh` 换为原来的色块。
    pub fn swap_swatches(&mut self, text: &Rope, fresh: &mut Vec<Swatch>) {
        std::mem::swap(&mut self.swatches, fresh);
        self.reindex(text);
    }

    /// 按位置排列的全部色块。
    pub fn swatches(&self) -> &[Swatch] {
        &self.swatches
    }

    /// 按位置依次返回第 `lines` 行范围内的色块及其（行号，行内列）。索引待重建时没有。
    pub fn swatches_within(
        &self,
        lines: Range<usize>,
    ) -> impl Iterator<Item = (&Swatch, (usize, usize))> {
        let spots = if self.stale {
            &[][..]
        } else {
            &self.swatch_spots[..]
        };
        let from = spots.partition_point(|&(l, _)| l < lines.start);
        let to = spots.partition_point(|&(l, _)| l < lines.end);
        self.swatches[from..to]
            .iter()
            .zip(spots[from..to].iter().copied())
    }

    /// 返回第 `line` 行的虚拟宽度；索引待重建时没有。
    pub fn gaps(&self, line: usize) -> Gaps<'_> {
        if self.stale {
            return Gaps::NONE;
        }
        let from = self.lines.partition_point(|&l| l < line);
        let to = self.lines.partition_point(|&l| l <= line);
        Gaps(&self.gaps[from..to])
    }

    /// 复制后台断行所需的只读快照（仅保留按行合并的虚拟宽度索引）。
    pub(crate) fn snapshot_for_wrap(&self) -> Self {
        if self.stale || self.lines.is_empty() {
            return Self::default();
        }
        Self {
            lines: self.lines.clone(),
            gaps: self.gaps.clone(),
            ..Self::default()
        }
    }

    /// 按位置依次返回第 `lines` 行范围内的提示及其（行号，行内列）；索引待重建时没有。
    pub fn within(&self, lines: Range<usize>) -> impl Iterator<Item = (&Inlay, (usize, usize))> {
        let spots = if self.stale { &[][..] } else { &self.spots[..] };
        let from = spots.partition_point(|&(l, _)| l < lines.start);
        let to = spots.partition_point(|&(l, _)| l < lines.end);
        self.items[from..to]
            .iter()
            .zip(spots[from..to].iter().copied())
    }
}

#[cfg(test)]
mod tests;
