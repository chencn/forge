//! 文档的字符范围索引，在编辑后批量移动相邻端点，并查询与可见范围相交的条目。
//! 诊断与未启用代码范围各用一个索引，分别按来源标识整体替换。

use std::ops::Range;

/// 条目按起点排序。端点各自按位置建索引，同一段端点可以整体移动或合并。
pub(crate) struct RangeIndex<T> {
    /// 按起点排列的条目、其终点在 `ends` 中的序号，以及发布它的来源。
    items: Vec<(T, usize, u64)>,
    /// 起点索引，顺序与 `items` 一致。
    starts: Endpoints,
    /// 按终点位置排列的索引。
    ends: Endpoints,
    /// 按起点划分的各子树中最大的终点序号，用于跳过范围之前已结束的条目。
    max_end: Vec<usize>,
    /// 叶子数，补齐为 2 的幂。
    size: usize,
}

impl<T> Default for RangeIndex<T> {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            starts: Endpoints::default(),
            ends: Endpoints::default(),
            max_end: Vec::new(),
            size: 0,
        }
    }
}

impl<T> RangeIndex<T> {
    /// 接收字符范围、条目内容和发布它的来源，建立起点、终点及区间查询的索引。
    pub fn new(items: impl Iterator<Item = (Range<usize>, T, u64)>) -> Self {
        let mut items: Vec<_> = items.collect();
        items.sort_by_key(|(range, ..)| range.start);
        let mut by_end: Vec<_> = (0..items.len()).collect();
        by_end.sort_unstable_by_key(|&index| items[index].0.end);
        let size = items.len().next_power_of_two();
        let mut max_end = vec![0; size * 2];
        for (rank, &index) in by_end.iter().enumerate() {
            max_end[size + index] = rank;
        }
        for node in (1..size).rev() {
            max_end[node] = max_end[2 * node].max(max_end[2 * node + 1]);
        }
        Self {
            starts: Endpoints::new(items.iter().map(|(range, ..)| range.start), size),
            ends: Endpoints::new(by_end.iter().map(|&index| items[index].0.end), size),
            items: items
                .into_iter()
                .zip(&max_end[size..])
                .map(|((_, item, server), &end)| (item, end, server))
                .collect(),
            max_end,
            size,
        }
    }

    /// 以 `items` 替换来源 `server` 的条目，其他来源的条目按当前位置保留。返回是否有变化。
    ///
    /// 仅在来源更新时重建整个索引。
    pub fn replace(&mut self, server: u64, items: Vec<(Range<usize>, T)>) -> bool {
        if items.is_empty() && !self.items.iter().any(|(.., from)| *from == server) {
            return false;
        }
        let Self {
            items: old,
            starts,
            ends,
            ..
        } = std::mem::take(self);
        let kept = (old.into_iter().enumerate())
            .filter(|(_, (.., from))| *from != server)
            .map(|(index, (item, rank, from))| (starts.at(index)..ends.at(rank), item, from));
        let added = items.into_iter().map(|(range, item)| (range, item, server));
        *self = Self::new(kept.chain(added));
        true
    }

    /// 丢弃起点在字符范围 `span` 内、来源满足 `dropped` 的条目，返回是否有变化。没有这样的条目
    /// 时不重建索引。
    pub fn remove_starting_in(
        &mut self,
        span: Range<usize>,
        dropped: impl Fn(u64) -> bool,
    ) -> bool {
        let gone =
            |range: &Range<usize>, source: u64| span.contains(&range.start) && dropped(source);
        let found = (self.intersect_sources(span.start, span.end, false))
            .any(|(range, _, source)| gone(&range, source));
        if !found {
            return false;
        }
        let Self {
            items,
            starts,
            ends,
            ..
        } = std::mem::take(self);
        let kept = (items.into_iter().enumerate())
            .map(|(index, (item, rank, from))| (starts.at(index)..ends.at(rank), item, from))
            .filter(|(range, _, from)| !gone(range, *from));
        *self = Self::new(kept);
        true
    }

    /// 是否没有任何条目。
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// 根据替换范围和插入的字符数移动两组端点。修改不改变端点的排列次序。
    pub fn edit(&mut self, start: usize, end: usize, inserted: &str) {
        if !self.items.is_empty() {
            let inserted = inserted.chars().count();
            self.starts.edit(start, end, inserted);
            self.ends.edit(start, end, inserted);
        }
    }

    /// 按起点顺序返回与 `start..end` 相交的条目及当前字符范围。
    ///
    /// `eof` 为真时，另外包含正好位于文档末尾的空范围。
    pub fn intersect(
        &self,
        start: usize,
        end: usize,
        eof: bool,
    ) -> impl Iterator<Item = (Range<usize>, &T)> {
        (self.intersect_sources(start, end, eof)).map(|(range, item, _)| (range, item))
    }

    /// 同 [`Self::intersect`]，另外给出各条目的来源。
    pub fn intersect_sources(
        &self,
        start: usize,
        end: usize,
        eof: bool,
    ) -> impl Iterator<Item = (Range<usize>, &T, u64)> {
        let mut next = 0;
        let limit = self.starts.bound(end, eof).min(self.items.len());
        let first_inside = self.starts.bound(start, false).min(limit);
        let min_end = self.ends.bound(start, true);
        std::iter::from_fn(move || {
            let index = if next < first_inside {
                self.find(1, 0..self.size, next..first_inside, min_end)
                    .unwrap_or(first_inside)
            } else {
                next
            };
            if index >= limit {
                return None;
            }
            next = index + 1;
            let (item, rank, source) = &self.items[index];
            Some((self.starts.at(index)..self.ends.at(*rank), item, *source))
        })
    }

    /// 从 `node` 开始，查找 `wanted` 中第一个终点序号不小于 `min_end` 的条目。
    ///
    /// `span` 是该子树覆盖的起点序号范围。
    fn find(
        &self,
        node: usize,
        span: Range<usize>,
        wanted: Range<usize>,
        min_end: usize,
    ) -> Option<usize> {
        if wanted.is_empty()
            || span.start >= wanted.end
            || span.end <= wanted.start
            || self.max_end[node] < min_end
        {
            return None;
        }
        if span.len() == 1 {
            return Some(span.start);
        }
        let mid = span.start + span.len() / 2;
        self.find(node * 2, span.start..mid, wanted.clone(), min_end)
            .or_else(|| self.find(node * 2 + 1, mid..span.end, wanted, min_end))
    }
}

/// 按位置排序的端点树。节点只保存两侧边界，可延迟向子节点传递整段偏移或合并。
#[derive(Default)]
struct Endpoints {
    /// 以数组表示的完全二叉树，根节点在下标 1。
    nodes: Vec<Bounds>,
    /// 第一个叶子的下标，同时也是补齐后的叶子数。
    size: usize,
}

/// 子树覆盖的端点位置（字符偏移）。
#[derive(Clone, Copy)]
struct Bounds {
    /// 该子树中第一个端点的位置。
    first: usize,
    /// 该子树中最后一个端点的位置。
    last: usize,
}

impl Bounds {
    /// 返回两个边界都移动 `delta` 个字符后的区间。
    fn shifted(self, delta: isize) -> Self {
        Self {
            first: self.first.saturating_add_signed(delta),
            last: self.last.saturating_add_signed(delta),
        }
    }
}

impl Endpoints {
    /// 从已排序的端点构建树。多余的叶子填入最后一个位置，使补齐后仍然有序。
    fn new(points: impl Iterator<Item = usize>, size: usize) -> Self {
        let mut last = 0;
        let points = points.map(Some).chain(std::iter::repeat(None));
        let mut nodes = vec![Bounds { first: 0, last: 0 }; size * 2];
        for (slot, point) in nodes[size..].iter_mut().zip(points) {
            last = point.unwrap_or(last);
            *slot = Bounds { first: last, last };
        }
        for node in (1..size).rev() {
            nodes[node] = Bounds {
                first: nodes[node * 2].first,
                last: nodes[node * 2 + 1].last,
            };
        }
        Self { nodes, size }
    }

    /// 按替换前后的长度差移动端点。`start..end` 内的端点合并到起点。
    fn edit(&mut self, start: usize, end: usize, inserted: usize) {
        self.edit_node(1, start, end, inserted as isize - (end - start) as isize);
    }

    /// 更新一棵子树。全部端点处于修改范围同一侧或都落在范围内时，无需逐个访问端点。
    fn edit_node(&mut self, node: usize, start: usize, end: usize, delta: isize) {
        let bounds = self.nodes[node];
        if bounds.last < start {
            return;
        }
        if bounds.first >= end {
            self.nodes[node] = bounds.shifted(delta);
        } else if bounds.first >= start && bounds.last < end {
            self.nodes[node] = Bounds {
                first: start,
                last: start,
            };
        } else {
            let (left, right) = self.children(node, bounds);
            self.nodes[node * 2] = left;
            self.nodes[node * 2 + 1] = right;
            self.edit_node(node * 2, start, end, delta);
            self.edit_node(node * 2 + 1, start, end, delta);
            self.nodes[node] = Bounds {
                first: self.nodes[node * 2].first,
                last: self.nodes[node * 2 + 1].last,
            };
        }
    }

    /// 父节点的边界反映尚未下推的整体修改，据此还原子节点。
    fn children(&self, node: usize, bounds: Bounds) -> (Bounds, Bounds) {
        if bounds.first == bounds.last {
            (bounds, bounds)
        } else {
            let left = self.nodes[node * 2];
            let right = self.nodes[node * 2 + 1];
            let delta = bounds.first as isize - left.first as isize;
            (left.shifted(delta), right.shifted(delta))
        }
    }

    /// 按排序序号查找端点的当前位置，沿途计入尚未下推的修改。
    fn at(&self, rank: usize) -> usize {
        let mut node = 1;
        let mut bounds = self.nodes[node];
        let mut bit = self.size / 2;
        while node < self.size && bounds.first != bounds.last {
            let (left, right) = self.children(node, bounds);
            (node, bounds) = if rank & bit == 0 {
                (node * 2, left)
            } else {
                (node * 2 + 1, right)
            };
            bit >>= 1;
        }
        bounds.first
    }

    /// 返回第一个不小于 `pos` 的端点序号。`equal` 为真时跳过等于 `pos` 的端点。
    fn bound(&self, pos: usize, equal: bool) -> usize {
        let Some(mut bounds) = self.nodes.get(1).copied() else {
            return 0;
        };
        let before = |value| value < pos || (equal && value == pos);
        if before(bounds.last) {
            return self.size;
        }
        let mut node = 1;
        while node < self.size {
            let (left, right) = self.children(node, bounds);
            (node, bounds) = if before(left.last) {
                (node * 2 + 1, right)
            } else {
                (node * 2, left)
            };
        }
        node - self.size
    }
}
