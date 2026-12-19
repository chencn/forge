//! 字符位置、选区和标记共用各显示行的边界表。

use super::*;

impl Screen<'_> {
    /// 每个显示行只在首次绘制或定位时计算一次边界。
    pub(super) fn row_x<'r>(&self, row: &'r Row<'_>, part: usize) -> &'r text::RowX {
        let cache = if part == 0 {
            &row.prefix
        } else {
            &row.following[part - 1]
        };
        cache.get_or_init(|| {
            let range = row.breaks.range(part, row.chars.len());
            let start = row.base + row.breaks.indent_units(part);
            text::RowX::segment(
                &row.chars[range.clone()],
                start,
                self.doc.cell_rule(self.tab_width),
                row.gaps,
                range.start,
            )
        })
    }

    /// 指定段末尾的边界仍取该段的右端。
    fn boundary(&self, row: &Row<'_>, part: usize, col: usize) -> f32 {
        let units = match row.aligned {
            Some((positions, ..)) => positions[col.min(positions.len() - 1)] * text::SUB,
            None => self
                .row_x(row, part)
                .x_of(col.saturating_sub(row.breaks.start_of(part))),
        };
        self.app.metrics.text_x(row.x0).x(units)
    }

    /// 返回字符所在段和左边界。
    pub(super) fn place(&self, row: &Row<'_>, pos: usize) -> (usize, f32) {
        let col = pos.saturating_sub(row.line_start).min(row.chars.len());
        let part = row.breaks.row_of(col);
        (part, self.boundary(row, part, col))
    }

    /// 返回字符本身的像素宽度，行尾使用一格。
    pub(super) fn char_width(&self, row: &Row<'_>, part: usize, col: usize) -> f32 {
        let left = self.boundary(row, part, col) + row.gaps.at(col) as f32 * self.cell;
        let width = self.boundary(row, part, col + 1) - left;
        if width > 0.0 { width } else { self.cell }
    }

    /// 对文本范围相交的每段分别给出纵坐标和左右边界。
    pub(super) fn spans(
        &self,
        row: &Row<'_>,
        start: usize,
        end: usize,
        f: &mut dyn FnMut(f32, f32, f32),
    ) {
        let col = |pos: usize| pos.saturating_sub(row.line_start).min(row.chars.len());
        let (a, b) = (col(start), col(end));
        let first = row.breaks.row_of(a);
        let last = row.breaks.row_of(b.saturating_sub(1).max(a));
        for part in first..=last {
            f(
                row.y + part as f32 * self.lh,
                self.boundary(row, part, a),
                self.boundary(row, part, b),
            );
        }
    }
}
