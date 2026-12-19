//! 文档的列对齐、逻辑显示列与定点位置换算。

use super::*;
use winc_core::text::{Advance, Behind, SUB, Units};

impl Document {
    /// 返回 CSV、TSV 按列对齐时每一列的起始显示列。列宽由该列所有行中最宽的一格决定。
    ///
    /// 不是表格，或文件超过 `ALIGN_MAX` 时返回 `None`，此时按普通文本显示。
    /// 结果按（版本、Tab 宽度）缓存。
    pub fn columns(&mut self, tab_width: usize) -> Option<Arc<Columns>> {
        let key = (self.revision, tab_width);
        if let Some((cached, columns)) = &self.columns
            && *cached == key
        {
            return columns.clone();
        }
        let columns = self.column_widths(tab_width).map(|w| Arc::new(w.columns()));
        self.columns = Some((key, columns.clone()));
        columns
    }

    /// 返回当前文字各列的宽度。不是表格时返回 `None`。
    ///
    /// 与上一次测量时的文字比较，只重新测量改动的行。
    fn column_widths(&mut self, tab_width: usize) -> Option<&ColumnWidths> {
        let Some(separator) = self.column_separator() else {
            self.column_widths = None;
            return None;
        };
        let Content::Rope(rope) = &self.text else {
            return None;
        };
        let rule = self.cell_rule(tab_width).with_advance(Advance::GRID);
        let widths = match self.column_widths.take() {
            Some((old, mut widths)) if widths.separator == separator && widths.rule == rule => {
                let (head, old_end, new_end) = changed_lines(&old, rope);
                let removed = old.slice(old.line_to_char(head)..old.line_to_char(old_end));
                let inserted = rope.slice(rope.line_to_char(head)..rope.line_to_char(new_end));
                if widths.update(removed.chunks(), inserted.chunks()) {
                    widths
                } else {
                    ColumnWidths::measure(separator, rope.chunks(), rule)
                }
            }
            _ => ColumnWidths::measure(separator, rope.chunks(), rule),
        };
        let (_, widths) = self.column_widths.insert((rope.clone(), widths));
        Some(widths)
    }

    /// 与 [`Document::columns`] 相同，但只借用 `&self`。
    ///
    /// 缓存对应当前版本时直接使用，否则重新测量整个文件，且不写入缓存。需要换算大量位置时，
    /// 先用 [`Document::columns`] 取得一次结果，再交给 `*_with` 系列的换算函数。
    pub fn current_columns(&self, tab_width: usize) -> Option<Arc<Columns>> {
        match &self.columns {
            Some((key, columns)) if *key == (self.revision, tab_width) => columns.clone(),
            _ => self.measure_columns(tab_width).map(Arc::new),
        }
    }

    /// 把第 `line` 行的行内列 `col`（字符偏移，从 0 起）换算为显示列。
    /// 按列对齐的 CSV 返回对齐后的位置，有内联提示的行计入该列之前的提示宽度。
    ///
    /// # Panics
    ///
    /// 第 `line` 行不存在，或 `tab_width` 为 0 且该行含制表符时 panic。
    pub fn col_to_cell(&self, line: usize, col: usize, tab_width: usize) -> usize {
        let columns = self.current_columns(tab_width);
        self.col_to_cell_with(columns.as_deref(), line, col, tab_width)
    }

    /// 同 [`Document::col_to_cell`]，按列对齐时的各列位置由调用方给出（[`Document::columns`]
    /// 的结果）。连续换算多处时不必每次都查缓存或重新测量。
    pub(crate) fn col_to_cell_with(
        &self,
        columns: Option<&Columns>,
        line: usize,
        col: usize,
        tab_width: usize,
    ) -> usize {
        if columns.is_none()
            && let Some(cells) = self.long_col_to_cell(line, col, tab_width)
        {
            return cells;
        }
        let content = self.text.line_content(line);
        let gaps = self.inlay_gaps(line);
        let rule = self.cell_rule(tab_width).with_advance(Advance::GRID);
        match columns {
            Some(columns) => Aligned { columns, rule }.col_to_cell(content.slice(), col),
            None => winc_core::text::col_to_cell_gapped(content.slice(), col, rule, gaps),
        }
    }

    /// 把第 `line` 行的显示列 `cell` 换算为行内列。按列对齐的 CSV 按列起点查找，其余按 Tab 宽度，
    /// 落在内联提示上时取提示之后字符的列。
    ///
    /// # Panics
    ///
    /// 行号超出范围，或在制表位宽度为零时遇到制表符会触发异常。
    pub fn cell_to_col(&self, line: usize, cell: usize, tab_width: usize) -> usize {
        let columns = self.current_columns(tab_width);
        self.cell_to_col_with(columns.as_deref(), line, cell, tab_width)
    }

    /// 同 [`Document::cell_to_col`]，各列位置由调用方给出，见 [`Document::col_to_cell_with`]。
    pub(crate) fn cell_to_col_with(
        &self,
        columns: Option<&Columns>,
        line: usize,
        cell: usize,
        tab_width: usize,
    ) -> usize {
        if columns.is_none()
            && let Some(col) = self.long_cell_to_col(line, cell, tab_width)
        {
            return col;
        }
        let content = self.text.line_content(line);
        let gaps = self.inlay_gaps(line);
        let rule = self.cell_rule(tab_width).with_advance(Advance::GRID);
        match columns {
            Some(columns) => Aligned { columns, rule }.cell_to_col(content.slice(), cell),
            None => winc_core::text::cell_to_col_gapped(content.slice(), cell, rule, gaps),
        }
    }

    fn measure_columns(&self, tab_width: usize) -> Option<Columns> {
        let separator = self.column_separator()?;
        let Content::Rope(rope) = &self.text else {
            return None;
        };
        Some(Columns::measure(
            separator,
            rope.chunks(),
            self.cell_rule(tab_width).with_advance(Advance::GRID),
        ))
    }

    /// 按列对齐时的分隔符（[`Document::delimiter`]）。关闭了按列对齐、不是表格、是大文件或超过
    /// `ALIGN_MAX` 时为 `None`。
    pub(super) fn column_separator(&self) -> Option<char> {
        let Content::Rope(rope) = &self.text else {
            return None;
        };
        if !self.align_columns || rope.len_bytes() > ALIGN_MAX {
            return None;
        }
        self.delimiter()
    }

    /// 返回表格（CSV、TSV）分列的字符：TSV 为制表符，CSV 为逗号，第一行中分号多于逗号时为分号。
    /// 不是表格或是大文件时返回 `None`。
    ///
    /// 按列着色和按列对齐都按该字符分列。绘制时每一行都要查询，结果按（版本、语言）缓存。
    pub fn delimiter(&self) -> Option<char> {
        let language = self.highlighter.language().id;
        if let Some((revision, id, delimiter)) = self.delimiter_memo.get()
            && revision == self.revision
            && id == language
        {
            return delimiter;
        }
        let delimiter = self.find_delimiter(language);
        (self.delimiter_memo).set(Some((self.revision, language, delimiter)));
        delimiter
    }

    /// 按语言 `language` 和第一行的内容确定表格的分隔符，规则见 [`Document::delimiter`]。
    fn find_delimiter(&self, language: &str) -> Option<char> {
        let separator = match language {
            "csv" => ',',
            "tsv" => '\t',
            _ => return None,
        };
        let Content::Rope(rope) = &self.text else {
            return None;
        };
        let first = rope.line(0);
        let count = |c: char| first.chars().filter(|&x| x == c).count();
        Some(if separator == ',' && count(';') > count(',') {
            ';'
        } else {
            separator
        })
    }

    /// CSV、TSV 是否按列对齐显示（见 [`Document::set_align_columns`]）。
    pub(crate) fn aligns_columns(&self) -> bool {
        self.align_columns
    }

    /// 设置 CSV、TSV 是否按列对齐显示。关闭时按原文排布，仍按列着色，可以自动换行。
    pub(crate) fn set_align_columns(&mut self, align: bool) {
        if self.align_columns != align {
            self.align_columns = align;
            self.columns = None;
            self.column_widths = None;
        }
    }

    /// 是否用标签显示不可见的控制字符（见 [`Document::set_render_controls`]）。
    pub fn render_controls(&self) -> bool {
        self.render_controls
    }

    /// 返回按 `tab_width` 与当前控制字符显示开关构成的列宽规则。
    pub fn cell_rule(&self, tab_width: usize) -> CellRule {
        CellRule::new(self.tab_width(tab_width), self.render_controls).with_advance(self.advance)
    }

    /// 设置是否用标签显示不可见的控制字符，并失效依赖行宽的缓存与断行结果。
    pub fn set_render_controls(&mut self, on: bool) {
        if self.render_controls == on {
            return;
        }
        self.render_controls = on;
        self.columns = None;
        self.column_widths = None;
        self.whole.forget();
        self.inlay_epoch += 1;
        if let Some(diff) = &mut self.diff {
            diff.set_render_controls(on);
        }
        if let Some(wrap) = self.folds.wrap() {
            let (width, tab_width) = (wrap.width, wrap.rule.tab_width);
            self.ensure_wrap(Some(width), tab_width);
        }
    }

    /// 返回文档当前使用的宽字符步进。
    pub(crate) fn advance(&self) -> Advance {
        self.advance
    }

    /// 更新宽字符步进并按新宽度重新断行。
    pub fn set_advance(&mut self, advance: Advance) {
        if let Some(diff) = &mut self.diff {
            diff.set_advance(advance);
        }
        if self.advance == advance {
            return;
        }
        self.advance = advance;
        self.inlay_epoch += 1;
        self.clear_horizontal_goals();
        self.whole.forget();
        self.refresh_advance_wrap();
    }

    /// 返回行内指定列之前的定点位置。
    pub fn col_to_x(&self, line: usize, col: usize, tab_width: usize) -> usize {
        self.col_to_x_with(
            self.current_columns(tab_width).as_deref(),
            line,
            col,
            tab_width,
        )
    }

    /// 使用已测量的对齐列换算定点位置。
    pub(crate) fn col_to_x_with(
        &self,
        columns: Option<&Columns>,
        line: usize,
        col: usize,
        tab_width: usize,
    ) -> usize {
        if columns.is_some() {
            return self.col_to_cell_with(columns, line, col, tab_width) * SUB;
        }
        if let Some(x) = self.long_col_units(line, col, tab_width) {
            return x;
        }
        let layout = Units {
            rule: self.cell_rule(tab_width),
            gaps: self.inlay_gaps(line),
        };
        layout.col_to_cell(self.text.line_content(line).slice(), col)
    }

    /// 返回距离定点位置最近的行内列。
    pub fn x_to_col(&self, line: usize, x: usize, tab_width: usize) -> usize {
        self.x_to_col_with(
            self.current_columns(tab_width).as_deref(),
            line,
            x,
            tab_width,
            false,
        )
    }

    /// 返回覆盖定点位置的字符所在列。
    pub fn col_under(&self, line: usize, x: usize, tab_width: usize) -> usize {
        self.x_to_col_with(
            self.current_columns(tab_width).as_deref(),
            line,
            x,
            tab_width,
            true,
        )
    }

    /// 使用已测量的对齐列查询字符或最近的边界。
    pub(crate) fn x_to_col_with(
        &self,
        columns: Option<&Columns>,
        line: usize,
        x: usize,
        tab_width: usize,
        under: bool,
    ) -> usize {
        if let Some(columns) = columns {
            let mut xs = Vec::new();
            columns.layout(
                self.text.line_content(line).slice(),
                self.cell_rule(tab_width).with_advance(Advance::GRID),
                usize::MAX,
                &mut xs,
                None,
            );
            for at in &mut xs {
                *at *= SUB;
            }
            let row = winc_core::text::RowX::Table(xs);
            return if under {
                row.col_under(x)
            } else {
                row.col_at(x)
            };
        }
        if let Some(col) = self.long_x_to_col(line, x, tab_width, under) {
            return col;
        }
        let layout = Units {
            rule: self.cell_rule(tab_width),
            gaps: self.inlay_gaps(line),
        };
        layout.locate(
            self.text.line_content(line).slice().chars(),
            0,
            Behind::default(),
            x,
            under,
        )
    }
}
