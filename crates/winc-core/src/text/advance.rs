//! 文本的水平位置以字符格的固定分数表示，绘制与断行使用相同的整数宽度。

use super::{Behind, CellLayout, CellRule, GapCursor, Gaps};
use ropey::RopeSlice;

/// 每个等宽字符格包含的定点单位数。
pub const SUB: usize = 64;

/// 宽字符在当前字体下的水平步进。
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Advance {
    wide: u16,
}

impl Advance {
    /// 宽字符固定占两个字符格。
    pub const GRID: Self = Self {
        wide: (2 * SUB) as u16,
    };

    /// 将字形步进对齐到物理像素，再换算为定点单位，限制在一至三个字符格内。
    pub fn measured(px: f32, cell: f32, scale: f32) -> Self {
        let snapped = (px * scale).round() / scale;
        let wide = (snapped / cell * SUB as f32).round() as usize;
        Self {
            wide: wide.clamp(SUB, 3 * SUB) as u16,
        }
    }

    /// 返回宽字符的定点宽度。
    pub const fn wide_units(self) -> usize {
        self.wide as usize
    }
}

impl CellRule {
    /// 单个字符可能占用的最大定点宽度，包含制表符和控制字符标签。
    pub fn max_step_units(self) -> usize {
        (self.max_cell_step() * SUB).max(self.advance.wide_units())
    }
}

impl Behind {
    /// 返回字符从定点位置 `at` 起占用的宽度，并记录该字符。
    ///
    /// # Panics
    ///
    /// 制表符要求制表位宽度大于零。
    #[inline]
    pub fn units(&mut self, c: char, at: usize, rule: CellRule) -> usize {
        if c == '\t' {
            self.pass(c);
            let stop = rule.tab_width * SUB;
            return stop - at % stop;
        }
        let width = self.cells(c, 0, rule);
        if width == 2 && !c.is_control() && !winc_emoji::presentation(c) {
            rule.advance.wide_units()
        } else {
            width * SUB
        }
    }
}

/// 从定点位置 `start` 排列字符，返回末尾位置。
pub fn text_units(chars: impl IntoIterator<Item = char>, start: usize, rule: CellRule) -> usize {
    Units {
        rule,
        gaps: Gaps::NONE,
    }
    .end_units(chars.into_iter(), start, 0)
}

/// 一段文字中字符边界与水平位置的双向映射。
#[derive(Debug, Clone)]
pub enum RowX {
    /// 无虚拟宽度的可打印 ASCII 文字。
    Grid {
        /// 起始定点位置。
        base: usize,
        /// 字符数，用于限制行尾位置。
        len: usize,
    },
    /// 每个字符之前的定点位置及行尾位置。
    Table(Vec<usize>),
}

impl RowX {
    /// 从定点位置 `start` 起布局，虚拟宽度归入其后的字符。
    pub fn of(chars: &[char], start: usize, rule: CellRule, gaps: Gaps<'_>) -> Self {
        Self::segment(chars, start, rule, gaps, 0)
    }

    /// 排列从行内指定列开始的一段文字，虚拟宽度仍按整行列号查询。
    pub fn segment(
        chars: &[char],
        start: usize,
        rule: CellRule,
        gaps: Gaps<'_>,
        offset: usize,
    ) -> Self {
        if gaps.is_empty() && chars.iter().all(|c| (' '..='~').contains(c)) {
            return Self::Grid {
                base: start,
                len: chars.len(),
            };
        }
        let mut positions = Vec::with_capacity(chars.len() + 1);
        let mut behind = Behind::default();
        let mut cursor = GapCursor::new(gaps, offset);
        let mut x = start;
        for (col, &c) in chars.iter().enumerate() {
            positions.push(x);
            x += cursor.at(offset + col) * SUB;
            x += behind.units(c, x, rule);
        }
        positions.push(x);
        Self::Table(positions)
    }

    /// 返回指定字符之前的定点位置，超出范围时取行尾。
    pub fn x_of(&self, col: usize) -> usize {
        match self {
            Self::Grid { base, len } => base + col.min(*len) * SUB,
            Self::Table(xs) => xs.get(col).copied().unwrap_or_else(|| self.end()),
        }
    }

    /// 返回行尾定点位置，不含行尾虚拟宽度。
    pub fn end(&self) -> usize {
        match self {
            Self::Grid { base, len } => base + len * SUB,
            Self::Table(xs) => xs.last().copied().unwrap_or_default(),
        }
    }

    /// 返回覆盖指定位置的字符序号，行尾及其右侧返回字符数。
    pub fn col_under(&self, x: usize) -> usize {
        match self {
            Self::Grid { base, len } => (x.saturating_sub(*base) / SUB).min(*len),
            Self::Table(xs) => xs.partition_point(|&at| at <= x).saturating_sub(1),
        }
    }

    /// 返回最近的字符边界，距离相同时取左侧。
    pub fn col_at(&self, x: usize) -> usize {
        self.col_at_gapped(x, Gaps::NONE)
    }

    /// 虚拟内容上的位置归入其后的字符，只有字符本身参与中点判断。
    pub fn col_at_gapped(&self, x: usize, gaps: Gaps<'_>) -> usize {
        self.segment_col(x, gaps, 0)
    }

    /// 在从行内指定列开始的段内查找最近边界，返回相对段首的列号。
    pub fn segment_col(&self, x: usize, gaps: Gaps<'_>, offset: usize) -> usize {
        let col = self.col_under(x);
        let left = self.x_of(col) + gaps.at(offset + col) * SUB;
        let right = self.x_of(col + 1);
        col + usize::from(x < right && nearer_right(x, left, right))
    }
}

/// 位于左边界之前的虚拟内容和正中点均归左侧。
fn nearer_right(x: usize, left: usize, right: usize) -> bool {
    x.saturating_sub(left) > right.saturating_sub(x)
}

/// 按定点位置换算文本列，供光标移动和按需读取的长行使用。
pub struct Units<'a> {
    /// 当前列宽规则。
    pub rule: CellRule,
    /// 各字符之前的虚拟宽度。
    pub gaps: Gaps<'a>,
}

impl Units<'_> {
    /// 从行内指定列起排版，返回末尾定点位置。
    pub fn end_units(
        &self,
        chars: impl Iterator<Item = char>,
        mut at: usize,
        start: usize,
    ) -> usize {
        let mut cursor = GapCursor::new(self.gaps, start);
        let mut behind = Behind::default();
        for (i, c) in chars.enumerate() {
            at += cursor.at(start + i) * SUB;
            at += behind.units(c, at, self.rule);
        }
        at
    }

    /// 从一段文字的起点开始查找目标位置，按需停在覆盖字符或最近的字符边界。
    pub fn locate(
        &self,
        chars: impl Iterator<Item = char>,
        mut at: usize,
        mut behind: Behind,
        x: usize,
        under: bool,
    ) -> usize {
        let mut cursor = GapCursor::new(self.gaps, 0);
        let mut count = 0;
        for (i, c) in chars.enumerate() {
            at += cursor.at(i) * SUB;
            let width = behind.units(c, at, self.rule);
            if x < at + width {
                return i + usize::from(!under && nearer_right(x, at, at + width));
            }
            at += width;
            count += 1;
        }
        count
    }
}

impl CellLayout for Units<'_> {
    fn col_to_cell(&self, line: RopeSlice<'_>, col: usize) -> usize {
        self.end_units(line.chars().take(col), 0, 0)
    }

    fn cell_to_col(&self, line: RopeSlice<'_>, x: usize) -> usize {
        self.locate(line.chars(), 0, Behind::default(), x, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_run_wraps_identically_in_windows_and_whole_lines() {
        let rule = CellRule::plain(4).with_advance(Advance::measured(77., 64., 1.));
        let text = "中文中文中文中";
        let chars = text.chars().collect::<Vec<_>>();
        let mut starts = Vec::new();
        crate::wrap::each_break(text, 4, rule, |start| starts.push(start));
        assert_eq!(starts, [3, 6]);
        assert_eq!(crate::wrap::breaks(&chars, 4, rule).starts, starts);
    }

    #[test]
    fn boundaries_and_hit_targets_share_the_same_advance() {
        let rule = CellRule::new(4, true).with_advance(Advance::measured(77., 64., 1.));
        let row = |s: &str| RowX::of(&s.chars().collect::<Vec<_>>(), 0, rule, Gaps::NONE);
        assert!(matches!(row("abc"), RowX::Grid { .. }));
        let mixed = row("a中b");
        for (col, x) in [0, 64, 141, 205].into_iter().enumerate() {
            assert_eq!(mixed.x_of(col), x);
            assert_eq!(mixed.col_at(x), col);
        }
        assert_eq!(
            [32, 33, 102, 103, 173].map(|x| mixed.col_at(x)),
            [0, 1, 1, 2, 2]
        );
        assert_eq!(mixed.col_under(140), 1);
        assert_eq!(row("中\t").end(), 4 * SUB);
        assert_eq!(row("👩‍💻❤️e\u{301}\0\u{8}").end(), (2 + 2 + 1 + 3 + 2) * SUB);
    }
}
