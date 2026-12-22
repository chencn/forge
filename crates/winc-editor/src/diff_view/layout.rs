//! 两侧显示行、改动范围与滚动位置分段点的排列。

use super::*;

impl DiffView {
    /// 按改动和折叠状态重新排列两侧的显示行。
    pub(super) fn layout(&mut self) {
        self.update_code_hidden();
        let mut rows = [Vec::new(), Vec::new()];
        let mut hunk_rows = [
            Vec::with_capacity(self.hunks.len()),
            Vec::with_capacity(self.hunks.len()),
        ];
        let (old_len, new_len) = (line_total(&self.old.text), line_total(&self.new.text));
        let (mut a, mut b) = (0, 0);
        let mut open_folds = Vec::new();

        for gap in 0..=self.hunks.len() {
            // 当前一段未改动的内容：从上一段改动之后到下一段改动之前，两侧行数相同。
            let (a_end, b_end) = match self.hunks.get(gap) {
                Some(h) => (h.old.start, h.new.start),
                None => (old_len, new_len),
            };
            let len = a_end - a;
            let first = gap == 0;
            let last = gap == self.hunks.len();
            // 文件开头只保留改动前的上下文，结尾只保留改动后的上下文。
            let head = if first { 0 } else { CONTEXT };
            let tail = if last { 0 } else { CONTEXT };
            let fold = self.collapse
                && !self.hunks.is_empty()
                && !self.expanded.contains(&gap)
                && len > head + tail + 1;
            let same = |rows: &mut [Vec<SideRow>; 2], range: Range<usize>| {
                for i in range {
                    self.push_line(&mut rows[LEFT], LEFT, a + i, None);
                    self.push_line(&mut rows[RIGHT], RIGHT, b + i, None);
                }
            };
            if fold {
                // 显示开头 `head` 行、结尾 `tail` 行，以及固定显示的行和其上下各 `CONTEXT` 行；
                // 其余每个区间折叠为一行。两个显示区间只相隔一行时直接显示该行，不单独折叠。
                let mut shown = vec![0..head, len - tail..len];
                if let Some(p) = &self.pinned
                    && p.start >= b
                    && p.start <= b_end
                {
                    let from = (p.start - b).saturating_sub(CONTEXT);
                    let to = (p.end.max(p.start) - b + CONTEXT).min(len);
                    shown.push(from..to);
                }
                shown.retain(|r| !r.is_empty());
                shown.sort_by_key(|r| r.start);
                let mut at = 0;
                for range in shown {
                    let start = range.start.max(at);
                    if start > at + 1 {
                        rows[LEFT].push(SideRow::Fold {
                            gap,
                            lines: a + at..a + start,
                        });
                        rows[RIGHT].push(SideRow::Fold {
                            gap,
                            lines: b + at..b + start,
                        });
                    } else {
                        same(&mut rows, at..start);
                    }
                    same(&mut rows, start..range.end.max(start));
                    at = at.max(range.end);
                }
                if at < len {
                    rows[LEFT].push(SideRow::Fold {
                        gap,
                        lines: a + at..a_end,
                    });
                    rows[RIGHT].push(SideRow::Fold {
                        gap,
                        lines: b + at..b_end,
                    });
                }
            } else if self.collapse && !self.hunks.is_empty() && len > head + tail + 1 {
                // 已展开的一段：记下重新折叠后第一个隐藏的行，界面在该行绘制收起标记。
                same(&mut rows, 0..head);
                open_folds.push((gap, rows[RIGHT].len()));
                same(&mut rows, head..len);
            } else {
                same(&mut rows, 0..len);
            }

            let Some(h) = self.hunks.get(gap) else { break };
            for (side, lines) in [(LEFT, &h.old), (RIGHT, &h.new)] {
                let start = rows[side].len();
                for line in lines.clone() {
                    self.push_line(&mut rows[side], side, line, Some(gap));
                }
                hunk_rows[side].push(start..rows[side].len());
            }
            (a, b) = (h.old.end, h.new.end);
        }
        let folds = |rows: &[SideRow]| -> Vec<usize> {
            (rows.iter().enumerate())
                .filter(|(_, row)| matches!(row, SideRow::Fold { .. }))
                .map(|(i, _)| i)
                .collect()
        };
        // 折叠行总是在两侧成对加入，按顺序一一对应。
        self.fold_rows = folds(&rows[LEFT])
            .into_iter()
            .zip(folds(&rows[RIGHT]))
            .collect();
        self.rows = rows;
        self.open_folds = open_folds;
        // 两侧独立断行：未改动行的首尾对应，每段改动占行数较多一侧的行数。
        let mut knots = Vec::with_capacity(2 * self.hunks.len());
        let mut hunk_knots = Vec::with_capacity(self.hunks.len());
        let (mut pos, mut prev) = (0usize, [0usize; 2]);
        for (l, r) in hunk_rows[LEFT].iter().zip(&hunk_rows[RIGHT]) {
            self.gap_knots(
                [prev[LEFT]..l.start, prev[RIGHT]..r.start],
                &mut pos,
                &mut knots,
            );
            hunk_knots.push(knots.len());
            knots.push((pos as f64, [l.start as f64, r.start as f64]));
            // 并排时每段改动占行数较多一侧的行数，单栏时两侧的行上下排列。
            pos += if self.unified {
                l.len() + r.len()
            } else {
                l.len().max(r.len())
            };
            knots.push((pos as f64, [l.end as f64, r.end as f64]));
            prev = [l.end, r.end];
        }
        self.gap_knots(
            [
                prev[LEFT]..self.rows[LEFT].len(),
                prev[RIGHT]..self.rows[RIGHT].len(),
            ],
            &mut pos,
            &mut knots,
        );
        self.knots = knots.into();
        self.hunk_knots = hunk_knots;
        self.hunk_rows = hunk_rows;
    }

    /// 未改动的内容按源文件行逐一对应；断行数不同的行单独建立分段点，不累积到后续行。
    fn gap_knots(
        &self,
        ranges: [Range<usize>; 2],
        pos: &mut usize,
        knots: &mut Vec<(f64, [f64; 2])>,
    ) {
        if self.wrap(LEFT) == self.wrap(RIGHT) {
            *pos += ranges[RIGHT].len();
            return;
        }
        let mut at = ranges.each_ref().map(|r| r.start);
        while at[LEFT] < ranges[LEFT].end && at[RIGHT] < ranges[RIGHT].end {
            let counts = [LEFT, RIGHT].map(|s| {
                let rows = &self.rows[s][at[s]..ranges[s].end];
                match rows[0] {
                    SideRow::Line { line, .. } => rows.partition_point(
                        |row| matches!(row, SideRow::Line { line: next, .. } if *next == line),
                    ),
                    SideRow::Fold { .. } => 1,
                }
            });
            if counts[LEFT] != counts[RIGHT] {
                knots.push((*pos as f64, at.map(|r| r as f64)));
            }
            *pos += counts[LEFT].max(counts[RIGHT]);
            at = [LEFT, RIGHT].map(|s| at[s] + counts[s]);
            if counts[LEFT] != counts[RIGHT] {
                knots.push((*pos as f64, at.map(|r| r as f64)));
            }
        }
        debug_assert_eq!(at, ranges.map(|r| r.end));
    }

    /// 返回第 `hunk` 段改动中旧行和新行各自占用的滚动位置范围，下标为 [`LEFT`]、[`RIGHT`]。
    ///
    /// 并排时两侧都从改动开头排起，单栏时先排旧行再排新行。某一侧没有行时范围为空。
    pub fn hunk_halves(&self, hunk: usize) -> [Range<f64>; 2] {
        let start = self.hunk_pos(hunk);
        let len = |side: usize| self.hunk_rows[side].get(hunk).map_or(0, |r| r.len()) as f64;
        let (old, new) = (len(LEFT), len(RIGHT));
        if self.unified {
            [start..start + old, start + old..start + old + new]
        } else {
            [start..start + old, start..start + new]
        }
    }
}
