//! 临时编辑改动过的区间，以及把其后的修改换算到撤回临时编辑之后的文本上。
//!
//! 临时编辑的全部修改合成若干互不相交、也不相邻的区间：区间外的文字在开始时与当前完全相同，
//! 位置只差前面各区间长度的变化。另一处修改不触及任何区间时，撤回临时编辑之后在对应位置做同样的
//! 修改，得到的文字与先修改、再单独撤回临时编辑相同。

use std::ops::Range;

use super::{Change, Selection, Transaction};

/// 临时编辑改动过的一个区间（字符偏移）。
#[derive(Debug, Clone)]
struct Region {
    /// 在当前文本中的范围。
    now: Range<usize>,
    /// 在临时编辑开始时的文本中的范围。
    start: Range<usize>,
}

/// 临时编辑改动过的全部区间，按位置升序，两两之间至少隔一个字符。
#[derive(Debug, Clone, Default)]
pub(super) struct Regions(Vec<Region>);

impl Regions {
    /// 由按应用顺序排列的事务 `transactions` 合成改动过的区间。
    pub(super) fn of<'a>(transactions: impl IntoIterator<Item = &'a Transaction>) -> Self {
        let mut regions = Self::default();
        for change in transactions.into_iter().flat_map(|t| &t.changes) {
            regions.absorb(change);
        }
        regions
    }

    /// 计入一处临时编辑自身的修改：与之相交或相邻的区间合并成一个。
    fn absorb(&mut self, change: &Change) {
        let (a, removed) = (change.start, change.removed.chars().count());
        let b = a + removed;
        let delta = change.inserted.chars().count() as isize - removed as isize;
        let first = self.0.partition_point(|r| r.now.end < a);
        let last = self.0.partition_point(|r| r.now.start <= b);
        let touched = &self.0[first..last];
        let now_start = touched.first().map_or(a, |r| r.now.start.min(a));
        let now_end = touched.last().map_or(b, |r| r.now.end.max(b));
        let start = match touched.first() {
            Some(r) if r.now.start <= a => r.start.start,
            _ => self.to_start(a, first),
        };
        let end = match touched.last() {
            Some(r) if r.now.end >= b => r.start.end,
            _ => self.to_start(b, last),
        };
        let merged = Region {
            now: now_start..shift(now_end, delta),
            start: start..end,
        };
        self.0.splice(first..last, [merged]);
        for r in &mut self.0[first + 1..] {
            r.now = shift(r.now.start, delta)..shift(r.now.end, delta);
        }
    }

    /// 把区间外的当前位置 `pos` 换算到开始时的文本中；`index` 是位于 `pos` 之前的区间个数。
    fn to_start(&self, pos: usize, index: usize) -> usize {
        let grown: isize = (self.0[..index].iter())
            .map(|r| r.now.len() as isize - r.start.len() as isize)
            .sum();
        shift(pos, -grown)
    }

    /// 把当前位置 `pos` 换算到开始时的文本中；位于区间内的位置夹取到区间在开始时的范围内。
    fn map(&self, pos: usize) -> usize {
        let index = self.0.partition_point(|r| r.now.end < pos);
        match self.0.get(index) {
            Some(r) if r.now.start <= pos => r.start.start + (pos - r.now.start).min(r.start.len()),
            _ => self.to_start(pos, index),
        }
    }

    /// 把选区 `selection` 换算到开始时的文本中，见 [`Regions::map`]。
    pub(super) fn map_selection(&self, selection: Selection) -> Selection {
        Selection::new(self.map(selection.anchor), self.map(selection.head))
    }

    /// 把当前文本上的事务 `transaction` 换算为撤回临时编辑之后的文本上的事务。
    ///
    /// 任一处修改与改动过的区间相交或相邻时返回 `None`：此时无法确定该修改与临时编辑的先后关系。
    pub(super) fn rebase(mut self, transaction: &Transaction) -> Option<Transaction> {
        let before = self.map_selection(transaction.before);
        let extra_before = (transaction.extra_before.iter())
            .map(|&s| self.map_selection(s))
            .collect();
        let mut changes = Vec::with_capacity(transaction.changes.len());
        for change in &transaction.changes {
            let (a, removed) = (change.start, change.removed.chars().count());
            let b = a + removed;
            let index = self.0.partition_point(|r| r.now.end < a);
            if self.0.get(index).is_some_and(|r| r.now.start <= b) {
                return None;
            }
            changes.push(Change {
                start: self.to_start(a, index),
                ..change.clone()
            });
            // 撤回之后同样在这里修改，其后的区间在两份文本中移动相同的距离。
            let delta = change.inserted.chars().count() as isize - removed as isize;
            for r in &mut self.0[index..] {
                r.now = shift(r.now.start, delta)..shift(r.now.end, delta);
                r.start = shift(r.start.start, delta)..shift(r.start.end, delta);
            }
        }
        let mut rebased = transaction.clone();
        rebased.changes = changes;
        rebased.before = before;
        rebased.extra_before = extra_before;
        rebased.after = self.map_selection(transaction.after);
        rebased.extra_after = (transaction.extra_after.iter())
            .map(|&s| self.map_selection(s))
            .collect();
        Some(rebased)
    }
}

/// 返回 `pos` 移动 `delta` 后的位置，不小于 0。
fn shift(pos: usize, delta: isize) -> usize {
    pos.saturating_add_signed(delta)
}
