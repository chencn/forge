//! 表格预览的筛选与排序：以索引映射作用于预览视图，不修改原表格数据。
//!
//! 第 0 行固定视为表头，不参与过滤和排序；第 `1..row_count` 行为数据行。
//! 未启用任何筛选和排序时返回 `None`，零额外内存与计算开销。

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use super::Sheet;

/// 筛选下拉菜单中最多列出的唯一值数量：避免超大表格生成过多复选框条目，关键字搜索与排序仍作用于全部行。
pub const MAX_UNIQUE_VALUES: usize = 2_000;

/// 列的排序方向。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortOrder {
    /// 升序（数值从小到大，文字按字典序，空白格排在末尾）。
    Ascending,
    /// 降序（数值从大到小，文字逆字典序，空白格排在末尾）。
    Descending,
}

/// 单列的值勾选状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ValueSelection {
    /// 默认全选，仅排除集合中的值（空集合表示未筛选）。
    Exclude(HashSet<String>),
    /// 仅保留集合中的值（全不选后再勾选少数几项时使用）。
    Include(HashSet<String>),
}

impl Default for ValueSelection {
    fn default() -> Self {
        Self::Exclude(HashSet::new())
    }
}

/// 单列的筛选条件：关键字包含 + 勾选值。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ColumnFilter {
    /// 不区分大小写的子串关键字；为空时不按关键字过滤。
    pub keyword: String,
    /// 勾选值集合。
    pub selection: ValueSelection,
}

impl ColumnFilter {
    /// 是否存在生效中的筛选条件。
    pub fn is_active(&self) -> bool {
        !self.keyword.is_empty()
            || !matches!(&self.selection, ValueSelection::Exclude(set) if set.is_empty())
    }

    /// 值 `value` 当前是否处于勾选状态。
    pub fn is_selected(&self, value: &str) -> bool {
        match &self.selection {
            ValueSelection::Exclude(set) => !set.contains(value),
            ValueSelection::Include(set) => set.contains(value),
        }
    }

    /// 切换值 `value` 的勾选状态。
    pub fn toggle_value(&mut self, value: &str) {
        match &mut self.selection {
            ValueSelection::Exclude(set) | ValueSelection::Include(set) => {
                if !set.remove(value) {
                    set.insert(value.to_owned());
                }
            }
        }
    }

    /// 勾选全部值。
    pub fn select_all(&mut self) {
        self.selection = ValueSelection::Exclude(HashSet::new());
    }

    /// 取消勾选全部值。
    pub fn clear_all(&mut self) {
        self.selection = ValueSelection::Include(HashSet::new());
    }

    /// 判断单元格文字 `value` 是否满足本列条件（`keyword_lower` 为预先小写化的 `self.keyword`）。
    pub fn matches(&self, value: &str, keyword_lower: &str) -> bool {
        self.is_selected(value) && contains_ignore_case(value, keyword_lower)
    }
}

/// 不区分大小写判断 `haystack` 是否包含已小写化的 `needle_lower`（ASCII 路径零堆分配）。
pub fn contains_ignore_case(haystack: &str, needle_lower: &str) -> bool {
    if needle_lower.is_empty() {
        return true;
    }
    if needle_lower.is_ascii() {
        let needle = needle_lower.as_bytes();
        return haystack
            .as_bytes()
            .windows(needle.len())
            .any(|w| w.eq_ignore_ascii_case(needle));
    }
    haystack.to_lowercase().contains(needle_lower)
}

/// 单张工作表的筛选与排序状态。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SheetFilter {
    /// 当前排序的列与方向。
    pub sort: Option<(usize, SortOrder)>,
    /// 各列的筛选条件（列号 -> 条件）。
    pub columns: HashMap<usize, ColumnFilter>,
}

impl SheetFilter {
    /// 是否存在生效中的排序或列筛选。
    pub fn is_active(&self) -> bool {
        self.sort.is_some() || self.columns.values().any(ColumnFilter::is_active)
    }

    /// 第 `column` 列是否启用了筛选条件。
    pub fn is_column_filtered(&self, column: usize) -> bool {
        self.columns
            .get(&column)
            .is_some_and(ColumnFilter::is_active)
    }

    /// 返回第 `column` 列的排序方向（若有）。
    pub fn column_sort(&self, column: usize) -> Option<SortOrder> {
        self.sort
            .and_then(|(c, order)| (c == column).then_some(order))
    }

    /// 切换第 `column` 列的排序方向：再次点击同一方向则取消排序。
    pub fn toggle_sort(&mut self, column: usize, order: SortOrder) {
        if self.sort == Some((column, order)) {
            self.sort = None;
        } else {
            self.sort = Some((column, order));
        }
    }

    /// 清除第 `column` 列的筛选与排序。
    pub fn clear_column(&mut self, column: usize) {
        self.columns.remove(&column);
        if self.sort.is_some_and(|(c, _)| c == column) {
            self.sort = None;
        }
    }

    /// 移除已恢复默认状态的空列条目。
    pub fn prune(&mut self) {
        self.columns.retain(|_, filter| filter.is_active());
    }

    /// 收集生效中的列筛选条件（可选跳过 `skip` 列），预先小写化关键字。
    fn active_columns(&self, skip: Option<usize>) -> Vec<(usize, &ColumnFilter, String)> {
        self.columns
            .iter()
            .filter(|(c, f)| skip != Some(**c) && f.is_active())
            .map(|(&col, f)| (col, f, f.keyword.to_lowercase()))
            .collect()
    }

    /// 计算应用筛选与排序后的可见行号列表；未启用任何筛选和排序（或仅有表头行）时返回 `None`。
    ///
    /// 返回的列表始终以第 0 行（表头）开头，其余为满足全部列筛选条件并按排序规则排列的数据行号。
    pub fn compute_rows(&self, sheet: &Sheet) -> Option<Vec<usize>> {
        if !self.is_active() || sheet.row_count() <= 1 {
            return None;
        }
        let active = self.active_columns(None);
        let mut rows = Vec::with_capacity(sheet.row_count());
        rows.push(0);
        for r in 1..sheet.row_count() {
            if row_matches(sheet, r, &active) {
                rows.push(r);
            }
        }

        if let Some((sort_col, order)) = self.sort
            && rows.len() > 2
        {
            rows[1..].sort_by(|&a, &b| {
                compare_cells(sheet.cell(a, sort_col), sheet.cell(b, sort_col), order)
            });
        }
        Some(rows)
    }
}

fn row_matches(sheet: &Sheet, row: usize, filters: &[(usize, &ColumnFilter, String)]) -> bool {
    filters
        .iter()
        .all(|(col, filter, kw)| filter.matches(sheet.cell(row, *col), kw))
}

/// 某一列的唯一值统计结果，供筛选弹窗列出复选框。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UniqueValues {
    /// 按自然升序排列的 `(单元格文字, 出现行数)`。
    pub items: Vec<(String, usize)>,
    /// 唯一值数量超过 [`MAX_UNIQUE_VALUES`] 而被截断。
    pub truncated: bool,
}

/// 统计第 `column` 列的唯一值与出现次数。
///
/// 遵循其他列的生效筛选（级联筛选），但忽略 `column` 自身的筛选，以便用户随时重新勾选被排除的值。
pub fn unique_values(sheet: &Sheet, column: usize, filter: &SheetFilter) -> UniqueValues {
    if sheet.row_count() <= 1 {
        return UniqueValues::default();
    }
    let others = filter.active_columns(Some(column));

    let mut counts: HashMap<&str, usize> = HashMap::new();
    let mut truncated = false;
    for r in 1..sheet.row_count() {
        if !row_matches(sheet, r, &others) {
            continue;
        }
        let val = sheet.cell(r, column);
        if let Some(n) = counts.get_mut(val) {
            *n += 1;
        } else if counts.len() < MAX_UNIQUE_VALUES {
            counts.insert(val, 1);
        } else {
            truncated = true;
        }
    }

    let mut items: Vec<(String, usize)> = counts
        .into_iter()
        .map(|(text, count)| (text.to_owned(), count))
        .collect();
    items.sort_by(|(a, _), (b, _)| compare_cells(a, b, SortOrder::Ascending));
    UniqueValues { items, truncated }
}

/// 解析看起来像数字的单元格文字（整数、小数、百分比、带千分位）。
pub fn parse_numeric(text: &str) -> Option<f64> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let stripped = text.strip_suffix('%').unwrap_or(text);
    let parsed = if stripped.contains(',') {
        stripped.replace(',', "").parse::<f64>().ok()
    } else {
        stripped.parse::<f64>().ok()
    };
    parsed.filter(|v| v.is_finite())
}

/// 比较两个单元格文字：空白格始终排在末尾；两者均为数值时按数值大小，否则按不区分大小写的字典序。
fn compare_cells(a: &str, b: &str, order: SortOrder) -> Ordering {
    let ta = a.trim();
    let tb = b.trim();
    match (ta.is_empty(), tb.is_empty()) {
        (true, true) => return Ordering::Equal,
        (true, false) => return Ordering::Greater,
        (false, true) => return Ordering::Less,
        (false, false) => {}
    }
    let cmp = match (parse_numeric(ta), parse_numeric(tb)) {
        (Some(na), Some(nb)) => na.total_cmp(&nb),
        _ => ta
            .chars()
            .flat_map(char::to_lowercase)
            .cmp(tb.chars().flat_map(char::to_lowercase))
            .then_with(|| ta.cmp(tb)),
    };
    match order {
        SortOrder::Ascending => cmp,
        SortOrder::Descending => cmp.reverse(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::table::read_delimited;

    fn sample_sheet() -> Sheet {
        let csv = "Name,Score,City\nAlice,100,Beijing\nBob,20,Shanghai\nCharlie,\"1,200\",Beijing\nDave,,Shanghai\nEve,50%,Shenzhen\n";
        read_delimited(csv, false)
    }

    #[test]
    fn numeric_sort_keeps_header_first_and_blanks_last() {
        let sheet = sample_sheet();
        let mut filter = SheetFilter::default();
        filter.toggle_sort(1, SortOrder::Ascending);
        let rows = filter.compute_rows(&sheet).unwrap();
        // Row 0 pinned, then 20 (row 2), 50% (row 5), 100 (row 1), 1,200 (row 3), blank (row 4).
        assert_eq!(rows, vec![0, 2, 5, 1, 3, 4]);

        filter.toggle_sort(1, SortOrder::Descending);
        let rows = filter.compute_rows(&sheet).unwrap();
        // Descending keeps header first and blank still last.
        assert_eq!(rows, vec![0, 3, 1, 5, 2, 4]);
    }

    #[test]
    fn multi_column_filter_and_cascading_unique_values() {
        let sheet = sample_sheet();
        let mut filter = SheetFilter::default();
        filter
            .columns
            .entry(2)
            .or_default()
            .toggle_value("Shanghai");
        filter
            .columns
            .entry(2)
            .or_default()
            .toggle_value("Shenzhen");
        let rows = filter.compute_rows(&sheet).unwrap();
        assert_eq!(rows, vec![0, 1, 3]);

        // Column 0 unique values only reflect Beijing rows (Alice, Charlie).
        let unique = unique_values(&sheet, 0, &filter);
        let names: Vec<&str> = unique.items.iter().map(|(s, _)| s.as_str()).collect();
        assert_eq!(names, vec!["Alice", "Charlie"]);
    }
}
