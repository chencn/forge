//! 行内的虚拟宽度：显示在字符之间、不属于文本的内容（例如语言服务器的内联提示）占用的显示列。
//!
//! 虚拟宽度记在其后的字符上，即该字符的显示范围从虚拟内容开始：光标位于该列时绘制在虚拟内容
//! 之前，点击虚拟内容落在该列，自动换行时虚拟内容与其后的字符在同一段。行尾的虚拟宽度记在
//! 列号等于字符数的一项上，只增加行宽，不影响任何字符的位置。

use ropey::RopeSlice;

use super::{Behind, CellLayout, CellRule};

/// 一行中各列之前的虚拟宽度：`(列, 显示列数)`，列严格递增，显示列数大于 0。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Gaps<'a>(pub &'a [(usize, usize)]);

impl Gaps<'_> {
    /// 没有虚拟宽度。
    pub const NONE: Gaps<'static> = Gaps(&[]);

    /// 是否没有虚拟宽度。
    pub fn is_empty(self) -> bool {
        self.0.is_empty()
    }

    /// 返回第 `col` 列之前的虚拟宽度（显示列）；没有时为 0。
    pub fn at(self, col: usize) -> usize {
        match self.0.binary_search_by_key(&col, |&(at, _)| at) {
            Ok(i) => self.0[i].1,
            Err(_) => 0,
        }
    }

    /// 返回列号小于 `col` 的各处虚拟宽度之和（显示列）。
    pub fn before(self, col: usize) -> usize {
        let end = self.0.partition_point(|&(at, _)| at < col);
        self.0[..end].iter().map(|&(_, cells)| cells).sum()
    }
}

/// 按顺序逐列读取虚拟宽度，列号须递增查询。
#[derive(Debug, Clone, Copy)]
pub struct GapCursor<'a> {
    /// 全部虚拟宽度。
    gaps: Gaps<'a>,
    /// 第一个列号不小于已查询列的项。
    next: usize,
}

impl<'a> GapCursor<'a> {
    /// 创建从第 `col` 列开始查询的读取状态。
    pub fn new(gaps: Gaps<'a>, col: usize) -> Self {
        let next = gaps.0.partition_point(|&(at, _)| at < col);
        Self { gaps, next }
    }

    /// 返回第 `col` 列之前的虚拟宽度（显示列）。
    pub fn at(&mut self, col: usize) -> usize {
        let items = self.gaps.0;
        while items.get(self.next).is_some_and(|&(at, _)| at < col) {
            self.next += 1;
        }
        match items.get(self.next) {
            Some(&(at, cells)) if at == col => cells,
            _ => 0,
        }
    }
}

/// 带虚拟宽度的行内列与显示列的换算，制表位按虚拟宽度之后的位置计算。
#[derive(Debug, Clone, Copy)]
pub struct Gapped<'a> {
    /// 列宽计算规则。
    pub rule: CellRule,
    /// 该行的虚拟宽度。
    pub gaps: Gaps<'a>,
}

impl CellLayout for Gapped<'_> {
    fn col_to_cell(&self, line: RopeSlice<'_>, col: usize) -> usize {
        col_to_cell_gapped(line, col, self.rule, self.gaps)
    }

    fn cell_to_col(&self, line: RopeSlice<'_>, cell: usize) -> usize {
        cell_to_col_gapped(line, cell, self.rule, self.gaps)
    }
}

/// 返回 `line` 前 `col` 个字符连同其间的虚拟宽度占用的显示列，即光标位于第 `col` 列时的位置。
///
/// # Panics
///
/// `line` 的前 `col` 个字符中含制表符且 `rule.tab_width` 为 0 时 panic。
pub fn col_to_cell_gapped(
    line: RopeSlice<'_>,
    col: usize,
    rule: impl Into<CellRule>,
    gaps: Gaps<'_>,
) -> usize {
    let rule = rule.into();
    let mut cell = 0;
    let mut behind = Behind::default();
    let mut cursor = GapCursor::new(gaps, 0);
    for (i, c) in line.chars().take(col).enumerate() {
        cell += cursor.at(i);
        cell += behind.cells(c, cell, rule);
    }
    cell
}

/// 把显示列 `target` 换算为 `line` 的行内列：落在字符（连同其前的虚拟宽度）中间时取距离更近
/// 的一侧，落在虚拟内容上时取其后字符的列。
///
/// # Panics
///
/// 在到达目标列之前遇到制表符且 `rule.tab_width` 为 0 时 panic。
pub fn cell_to_col_gapped(
    line: RopeSlice<'_>,
    target: usize,
    rule: impl Into<CellRule>,
    gaps: Gaps<'_>,
) -> usize {
    let rule = rule.into();
    let mut cell = 0;
    let mut behind = Behind::default();
    let mut cursor = GapCursor::new(gaps, 0);
    for (col, c) in line.chars().enumerate() {
        let gap = cursor.at(col);
        if target < cell + gap {
            return col;
        }
        let width = behind.cells(c, cell + gap, rule);
        let start = cell + gap;
        if start + width > target {
            return if target - start > width / 2 {
                col + 1
            } else {
                col
            };
        }
        cell = start + width;
    }
    line.len_chars()
}

/// 返回 `chars` 中每个字符起始处（光标位于该列时）的显示列，共 `chars.len() + 1` 项。
///
/// 第 `i` 项含第 `i` 列之前的虚拟宽度以外的全部宽度；第 `i` 个字符绘制在第 `i` 项加
/// [`Gaps::at`]`(i)` 处。末项不含行尾的虚拟宽度。
///
/// # Panics
///
/// `chars` 中含制表符且 `rule.tab_width` 为 0 时 panic。
pub fn prefix_cells_gapped(
    chars: &[char],
    rule: impl Into<CellRule>,
    gaps: Gaps<'_>,
) -> Vec<usize> {
    let rule = rule.into();
    if gaps.is_empty() {
        return super::prefix_cells(chars, rule);
    }
    let mut cell = 0;
    let mut behind = Behind::default();
    let mut cursor = GapCursor::new(gaps, 0);
    let mut out = Vec::with_capacity(chars.len() + 1);
    out.push(0);
    for (i, &c) in chars.iter().enumerate() {
        cell += cursor.at(i);
        cell += behind.cells(c, cell, rule);
        out.push(cell);
    }
    out
}

#[cfg(test)]
mod tests;
