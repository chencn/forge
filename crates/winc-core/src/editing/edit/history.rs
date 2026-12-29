//! 撤销与重做栈：记录事务、合并连续的输入并限制占用的内存。

use super::rebase::Regions;
use super::*;

/// 撤销与重做栈。
///
/// 每个事务有唯一的版本号，用来判断当前内容是否已保存。撤销栈占用的内存上限为 64 MB
/// （`MAX_UNDO_BYTES`），超过时丢弃最早的事务；最近一次事务总会保留。
#[derive(Debug)]
pub struct History {
    /// 撤销栈，栈顶是最近一次事务。
    pub(super) undo: Vec<Transaction>,
    /// 重做栈，栈顶是最近一次被撤销的事务。
    redo: Vec<Transaction>,
    /// 撤销栈中各事务占用内存之和（字节），即各事务 `bytes` 之和。
    pub(super) undo_bytes: usize,
    /// 撤销栈撤到底时的版本号：打开时的原始内容为 0，清空时重新分配。丢弃过最早的事务后，是被
    /// 丢弃的最后一个事务的版本号，撤到底时的内容正是应用该事务之后的内容。
    base_version: u64,
    /// 已分配的最大版本号；下一个事务取该值加 1。
    next_version: u64,
    /// 最近一次保存（或重新加载）时的版本号；与 [`History::version`] 相等表示内容未修改。
    ///
    /// 保存时的内容已无法撤回到，或不存在已保存的版本时为 `None`。
    saved_version: Option<u64>,
    /// 封口标记：为真时，下一次键入不与栈顶事务合并。
    ///
    /// 保存、撤销、重做和清空之后置为真。
    sealed: bool,
    /// 尚未结束的分组的嵌套层数；大于 0 时处于分组期间（见 [`History::begin_group`]）。
    groups: u32,
    /// 分组期间栈顶事务是否属于当前分组；为真且未封口时，下一个事务并入栈顶事务。
    ///
    /// 最外层分组开始时为假，分组内的第一个事务另起一个撤销单元。
    grouped: bool,
    /// 临时编辑开始时保存的状态；不在临时编辑中时为 `None`（见 [`History::begin_provisional`]）。
    provisional: Option<Box<Provisional>>,
}

/// 临时编辑开始时保存的状态，结束时据此撤回期间的事务，恢复重做栈和合并状态。
#[derive(Debug)]
struct Provisional {
    /// 开始时已分配的最大版本号：版本号更大的事务属于临时编辑。
    version: u64,
    /// 开始时内容对应的版本号（[`History::version`]），判断开始时是否有未保存的修改。
    current: u64,
    /// 临时编辑自身正在修改时为真；为假时到来的修改来自其他途径。
    editing: bool,
    /// 开始时的重做栈。
    redo: Vec<Transaction>,
    /// 开始时的封口标记。
    sealed: bool,
    /// 开始时栈顶事务是否属于当前分组。
    grouped: bool,
}

/// 连续键入合并为一个撤销单元的最长间隔（毫秒）。
///
/// 两次键入的间隔不超过 1000 ms 时合并；间隔超过该时长后，下一次键入另起一个撤销单元。
/// 1000 ms 长于连续输入单个词或短句的停顿，短于阅读、思考后的停顿。
pub(super) const MERGE_WINDOW: Duration = Duration::from_millis(1000);

/// 撤销栈占用内存的上限（字节，估算方法见 [`changes_size`]）。
///
/// 整份文件的操作（格式化、全部替换、排序、转换换行符）把全文记进撤销栈，大文件上做几次就是
/// 几百 MB，且要到关闭标签页才释放。超过上限时从最早的事务开始丢弃，最近一次事务总会保留。
/// 该值取自调参：64 MB 足以撤回普通文件上很长一段时间的编辑。
const MAX_UNDO_BYTES: usize = 64 << 20;

impl Default for History {
    /// 创建空的撤销与重做栈，打开时的原始内容（版本 0）视为已保存。
    fn default() -> Self {
        Self {
            undo: Vec::new(),
            redo: Vec::new(),
            undo_bytes: 0,
            base_version: 0,
            next_version: 0,
            saved_version: Some(0),
            sealed: false,
            groups: 0,
            grouped: false,
            provisional: None,
        }
    }
}

impl History {
    /// 返回当前内容对应的版本号；撤到底时为 `base_version`（打开时的原始内容为 0）。
    pub fn version(&self) -> u64 {
        self.undo.last().map_or(self.base_version, |t| t.version)
    }

    /// 是否有过修改：存在可撤销或可重做的事务。撤销至原始内容后仍为真，清空（[`History::clear`]）
    /// 后为假。
    pub fn has_changes(&self) -> bool {
        !self.undo.is_empty() || !self.redo.is_empty()
    }

    /// 是否有未保存的修改，即当前版本号与保存时的版本号不一致。
    pub fn is_dirty(&self) -> bool {
        self.saved_version != Some(self.version())
    }

    /// 把当前版本记为已保存，并封口，使下一次键入另起一个撤销单元。
    pub fn mark_saved(&mut self) {
        self.saved_version = Some(self.version());
        self.sealed = true;
    }

    /// 把当前内容标记为未保存，且不存在可撤回到的已保存版本。
    ///
    /// 用于从备份恢复没有磁盘基线的文档（未命名文档或磁盘文件已删除）：撤销栈保持为空，
    /// 撤销不会清空恢复出的内容，同时文档仍保持未保存状态直到手动保存。
    pub fn mark_unsaved(&mut self) {
        self.saved_version = None;
        self.sealed = true;
    }

    /// 封口并返回当前版本号，使下一次键入另起一个撤销单元。
    ///
    /// 后台保存发起时调用；写完时把这个版本记为已保存
    /// （[`History::mark_saved_version`]），撤销能正好回到写出的那一刻。
    pub fn seal(&mut self) -> u64 {
        self.sealed = true;
        self.version()
    }

    /// 把之前某一刻 [`History::seal`] 返回的版本 `version` 记为已保存。
    ///
    /// 后台保存写出的是发起保存那一刻的内容，写完时内容可能已经又改过了。
    pub fn mark_saved_version(&mut self, version: u64) {
        self.saved_version = Some(version);
    }

    /// 开始一个分组：到对应的 [`History::end_group`] 为止，入栈的事务合并成一个撤销单元。
    ///
    /// 合并不受 [`EditKind`] 与键入间隔的限制，分组内的第一个事务不并入分组之前的事务。
    /// 分组期间封口（[`History::seal`]、保存、撤销、重做）之后入栈的事务另起一个撤销单元。
    /// 分组可以嵌套，最外层的分组结束时整组结束。
    pub fn begin_group(&mut self) {
        if self.groups == 0 {
            self.grouped = false;
        }
        self.groups = self.groups.saturating_add(1);
    }

    /// 结束最近一次 [`History::begin_group`] 开始的分组；没有未结束的分组时不做任何事。
    ///
    /// 最外层的分组结束时封口，之后的键入不并入该分组的撤销单元。
    pub fn end_group(&mut self) {
        if self.groups == 0 {
            return;
        }
        self.groups -= 1;
        if self.groups == 0 && self.grouped {
            self.grouped = false;
            self.sealed = true;
        }
    }

    /// 丢弃全部撤销和重做记录，并把当前内容视为已保存；重新加载文件时调用。
    pub fn clear(&mut self) {
        self.provisional = None;
        self.undo.clear();
        self.redo.clear();
        self.undo_bytes = 0;
        // 版本号不重复使用：清空之前发起的后台保存写完时，不会把新内容记为已保存。
        self.next_version += 1;
        self.base_version = self.next_version;
        self.mark_saved();
    }

    /// 记录一个已经应用到文本上的事务。
    ///
    /// 同时清空重做栈并分配新的版本号；符合合并条件的键入并入栈顶事务，分组期间的事务并入
    /// 该分组的撤销单元（[`History::begin_group`]），撤销栈超过上限时丢弃最早的事务。
    pub fn push(&mut self, transaction: Transaction) {
        self.record(transaction, false);
    }

    /// 记录一个已经应用到文本上的事务，并入撤销栈顶的撤销单元：撤销时与上一次修改一起撤回。
    ///
    /// 用于紧随一次修改的连带修改；撤销栈为空时与 [`History::push`] 相同。
    pub fn amend(&mut self, transaction: Transaction) {
        self.record(transaction, true);
    }

    /// [`History::push`] 与 [`History::amend`] 的实现；`amend` 为真时总是并入栈顶事务。
    fn record(&mut self, mut transaction: Transaction, amend: bool) {
        self.redo.clear();
        self.next_version += 1;
        transaction.version = self.next_version;

        let grouping = self.groups > 0;
        // 临时编辑期间的事务不并入开始之前的撤销单元，否则结束时无法单独撤回。整体替换没有可以
        // 合并的文字，不并入其他事务，也不让其他事务并入。
        let floor = self.provisional.as_ref().map_or(0, |p| p.version);
        let replaced = |t: &Transaction| t.kind == EditKind::Replaced;
        if (amend || !self.sealed)
            && !replaced(&transaction)
            && let Some(last) =
                (self.undo.last_mut()).filter(|last| last.version > floor && !replaced(last))
            && (amend
                || if grouping {
                    self.grouped
                } else {
                    can_merge(last, &transaction)
                })
        {
            // 紧邻的插入直接追加到上一处修改的 `inserted` 末尾：逐字符各记一处修改，会使每个
            // 字符多占一个 `Change` 和一次堆分配，撤销栈随键入量线性增大。
            // 多光标的修改各在一处，只能整组追加。分组期间不经 `can_merge`，在此判断是否紧邻。
            let single = transaction.extra_after.is_empty();
            // 连续的删除并成一处修改：删掉的文字接在一起，撤销时一次放回；接不上的按其他修改处理。
            let merged = match (last.changes.last(), transaction.changes.as_slice()) {
                (Some(prev), [next]) if !amend && transaction.kind == EditKind::Deleting => {
                    merge_deletes(prev, next)
                }
                _ => None,
            };
            let added = match (last.changes.last_mut(), transaction.changes.as_slice()) {
                (Some(prev), _) if merged.is_some() => {
                    let before = heap(&prev.removed);
                    if let Some(merged) = merged {
                        *prev = merged;
                    }
                    heap(&prev.removed).saturating_sub(before)
                }
                (Some(prev), [next]) if single && (!(grouping || amend) || extends(prev, next)) => {
                    let before = heap(&prev.inserted);
                    prev.inserted.push_str(&next.inserted);
                    heap(&prev.inserted) - before
                }
                _ => {
                    let added = changes_size(&transaction.changes);
                    last.changes.extend(transaction.changes);
                    added
                }
            };
            last.bytes += added;
            last.after = transaction.after;
            last.extra_after = transaction.extra_after;
            last.time = transaction.time;
            last.version = transaction.version;
            self.undo_bytes += added;
        } else {
            // 整体替换不记录文字，占用的是调用方保存的文本，由它在创建时给出。
            if transaction.kind != EditKind::Replaced {
                transaction.bytes = changes_size(&transaction.changes);
            }
            self.undo_bytes += transaction.bytes;
            self.sealed = false;
            self.grouped = grouping;
            self.undo.push(transaction);
        }
        self.trim(MAX_UNDO_BYTES);
    }

    /// 撤销栈超过 `limit` 字节时，从最早的事务开始丢弃，直到不超过 `limit`；最近一次事务总会保留。
    pub(super) fn trim(&mut self, limit: usize) {
        let mut dropped = 0;
        while self.undo_bytes > limit && dropped + 1 < self.undo.len() {
            self.undo_bytes -= self.undo[dropped].bytes;
            dropped += 1;
        }
        if dropped == 0 {
            return;
        }

        self.base_version = self.undo[dropped - 1].version;
        self.undo.drain(..dropped);
        // 撤销栈中的版本号自底向上递增：保存时的版本比撤到底时的还早，说明那时的内容已撤回不到。
        if self
            .saved_version
            .is_some_and(|saved| saved < self.base_version)
        {
            self.saved_version = None;
        }
    }

    /// 最近一次记录的修改（撤销栈顶的事务）；撤销栈为空时为 `None`。
    ///
    /// 只读，用于按最近一次修改判断当前的编辑状态；合并的键入算作一个事务。
    pub fn last(&self) -> Option<&Transaction> {
        self.undo.last()
    }

    /// 分组期间是否已有事务记入当前分组的撤销单元（[`History::begin_group`]）。
    pub fn is_grouped(&self) -> bool {
        self.groups > 0 && self.grouped
    }

    /// 把栈顶事务撤销后的选区改为 `before` 和 `extra_before`，重做后的选区改为 `after` 和
    /// `extra_after`。撤销栈为空时不做任何事。
    pub fn reselect_last(
        &mut self,
        before: Selection,
        extra_before: Vec<Selection>,
        after: Selection,
        extra_after: Vec<Selection>,
    ) {
        if let Some(last) = self.undo.last_mut() {
            last.before = before;
            last.extra_before = extra_before;
            last.after = after;
            last.extra_after = extra_after;
        }
    }

    /// 把栈顶事务重做后的选区改为 `after` 和 `extra_after`。撤销栈为空时不做任何事。
    pub fn reselect_last_after(&mut self, after: Selection, extra_after: Vec<Selection>) {
        if let Some(last) = self.undo.last_mut() {
            last.after = after;
            last.extra_after = extra_after;
        }
    }

    /// 撤销栈顶的事务，返回撤销后的选区和修改涉及的最小位置；撤销栈为空时返回 `None`。
    ///
    /// 临时编辑期间只撤销期间记录的事务，不越过开始时的位置。
    pub fn undo(&mut self, text: &mut impl EditBuffer) -> Option<Restored> {
        let floor = self.provisional.as_ref().map_or(0, |p| p.version);
        let transaction = self.undo.pop_if(|t| t.version > floor)?;
        revert(&transaction, text);
        let result = Restored {
            first: transaction.first_offset(),
            selection: transaction.before,
            extra: transaction.extra_before.clone(),
            replaced: transaction.replaced_version(),
        };
        self.undo_bytes -= transaction.bytes;
        self.redo.push(transaction);
        self.sealed = true;
        Some(result)
    }

    /// 开始临时编辑：此后记录的事务由 [`History::end_provisional`] 全部撤回，撤销栈、重做栈和合并
    /// 状态恢复为开始时的样子。已在临时编辑中时不做任何事。
    ///
    /// 期间的事务不并入开始之前的撤销单元，撤销也不越过开始时的位置。
    pub fn begin_provisional(&mut self) {
        if self.provisional.is_some() {
            return;
        }
        self.provisional = Some(Box::new(Provisional {
            version: self.next_version,
            current: self.version(),
            editing: false,
            redo: std::mem::take(&mut self.redo),
            sealed: self.sealed,
            grouped: self.grouped,
        }));
        self.sealed = true;
    }

    /// 是否处于临时编辑中（见 [`History::begin_provisional`]）。
    pub fn in_provisional(&self) -> bool {
        self.provisional.is_some()
    }

    /// 结束临时编辑：从 `text` 中撤回期间记录的全部事务，返回撤回涉及的最小位置（字符偏移）。
    ///
    /// 没有需要撤回的事务，或不在临时编辑中时返回 `None`。期间清空过记录（[`History::clear`]）时
    /// 已不在临时编辑中。
    pub fn end_provisional(&mut self, text: &mut impl EditBuffer) -> Option<usize> {
        let saved = self.provisional.take()?;
        let mut first = None::<usize>;
        while let Some(transaction) = self.undo.pop_if(|t| t.version > saved.version) {
            revert(&transaction, text);
            self.undo_bytes -= transaction.bytes;
            let at = transaction.first_offset();
            first = Some(first.map_or(at, |first| first.min(at)));
        }
        self.redo = saved.redo;
        self.sealed = saved.sealed;
        self.grouped = saved.grouped;
        first
    }

    /// 标记此后到来的修改是否由临时编辑自身发起；不在临时编辑中时不做任何事。
    pub fn set_provisional_editing(&mut self, editing: bool) {
        if let Some(provisional) = &mut self.provisional {
            provisional.editing = editing;
        }
    }

    /// 是否处于临时编辑中，且到来的修改不由临时编辑自身发起。
    pub fn provisional_foreign(&self) -> bool {
        self.provisional.as_ref().is_some_and(|p| !p.editing)
    }

    /// 结束临时编辑但保留期间的修改：期间的事务成为普通的撤销单元，重做记录清空。
    pub fn keep_provisional(&mut self) {
        if self.provisional.take().is_some() {
            self.redo.clear();
        }
    }

    /// 把当前文本上的事务 `transaction` 换算为撤回临时编辑之后的文本上的事务。
    ///
    /// 不在临时编辑中时原样返回。任一处修改与临时编辑改动过的区间相交或相邻时返回 `None`。
    pub fn rebase_provisional(&self, transaction: &Transaction) -> Option<Transaction> {
        let Some(saved) = &self.provisional else {
            return Some(transaction.clone());
        };
        let own = self.undo.iter().filter(|t| t.version > saved.version);
        Regions::of(own).rebase(transaction)
    }

    /// 在 `text`（当前文本的副本）上撤回临时编辑期间的修改，不改变撤销记录。
    pub fn revert_provisional_in(&self, text: &mut impl EditBuffer) {
        let Some(saved) = &self.provisional else {
            return;
        };
        for transaction in self
            .undo
            .iter()
            .rev()
            .take_while(|t| t.version > saved.version)
        {
            revert(transaction, text);
        }
    }

    /// 把当前文本中的选区 `selection` 换算到临时编辑开始时的文本中：改动过的区间内的位置夹取到
    /// 区间在开始时的范围内。不在临时编辑中时原样返回。
    pub fn selection_before_provisional(&self, selection: Selection) -> Selection {
        let Some(saved) = &self.provisional else {
            return selection;
        };
        let own = self.undo.iter().filter(|t| t.version > saved.version);
        Regions::of(own).map_selection(selection)
    }

    /// 临时编辑开始时是否有未保存的修改；不在临时编辑中时同 [`History::is_dirty`]。
    pub fn was_dirty(&self) -> bool {
        self.provisional.as_ref().map_or_else(
            || self.is_dirty(),
            |p| Some(p.current) != self.saved_version,
        )
    }

    /// 返回下一次重做的撤销单元执行之前的主选区；重做栈为空时返回 `None`。
    pub fn redo_origin(&self) -> Option<Selection> {
        self.redo.last().map(|transaction| transaction.before)
    }

    /// 版本号为 `version` 的事务是否还在撤销栈或重做栈中：被丢弃、清空或因新的修改不能再重做的
    /// 不在。
    pub fn holds(&self, version: u64) -> bool {
        (self.undo.iter().chain(&self.redo)).any(|transaction| transaction.version == version)
    }

    /// 返回撤销和重做下一步分别处理的事务，没有时为 `None`。
    pub fn upcoming(&self) -> (Option<&Transaction>, Option<&Transaction>) {
        (self.undo.last(), self.redo.last())
    }

    /// 重做最近撤销的事务；返回值含义同 [`Self::undo`]，重做栈为空时返回 `None`。
    pub fn redo(&mut self, text: &mut impl EditBuffer) -> Option<Restored> {
        let transaction = self.redo.pop()?;
        transaction.apply(text);
        let result = Restored {
            selection: transaction.after,
            extra: transaction.extra_after.clone(),
            first: transaction.first_offset(),
            replaced: transaction.replaced_version(),
        };
        self.undo_bytes += transaction.bytes;
        self.undo.push(transaction);
        self.sealed = true;
        Some(result)
    }
}

/// 从 `text` 中撤回 `transaction` 的全部修改：按相反顺序删去插入的文本，恢复删除的文本。
fn revert(transaction: &Transaction, text: &mut impl EditBuffer) {
    if let [change] = &transaction.changes[..] {
        change.revert(text);
    } else {
        let changes: Vec<_> = (transaction.changes.iter().rev())
            .map(|c| (c.start, c.inserted.chars().count(), c.removed.as_str()))
            .collect();
        text.replace_each(&changes);
    }
}

/// 估算一组修改在撤销栈中占用的内存（字节）：每处修改本身的大小，加上删除和插入的文本占用的
/// 堆内存（见 [`heap`]）。
pub(super) fn changes_size(changes: &[Change]) -> usize {
    changes
        .iter()
        .map(|c| size_of::<Change>() + heap(&c.removed) + heap(&c.inserted))
        .sum()
}

/// 估算 `text` 占用的堆内存（字节）：按容量计，并向上取整到 16 字节。
///
/// macOS 的分配器以 16 字节为单位分配小块内存。整个文件转换行尾这类操作每行记一处修改，每处只有
/// 一两个字符，只按文本长度计算时会把撤销栈的占用低估一半以上，[`MAX_UNDO_BYTES`] 不起作用。
fn heap(text: &String) -> usize {
    text.capacity().next_multiple_of(16)
}

/// 撤销或重做之后的状态：选区和修改涉及的最小位置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Restored {
    /// 主选区。
    pub selection: Selection,
    /// 主选区以外的其余选区（多光标），按位置排序；单光标时为空。
    pub extra: Vec<Selection>,
    /// 修改涉及的最小位置（`char` 偏移），从这一行起重新高亮。
    pub first: usize,
    /// 撤回或重做的是整体替换（[`EditKind::Replaced`]）时为它的版本号：文本没有改动，由调用方
    /// 换回这一版本保存的文本。
    pub replaced: Option<u64>,
}

/// 是否可以把 `next` 插入的文本追加到 `prev.inserted` 末尾：`next` 是纯插入，且紧接在 `prev`
/// 插入的文本之后。
fn extends(prev: &Change, next: &Change) -> bool {
    next.removed.is_empty() && next.start == prev.start + prev.inserted.chars().count()
}

/// 把紧接着的删除 `next` 并入 `prev`：向左删除（退格）时 `next` 删的文字紧挨在 `prev` 左边，向右
/// 删除时紧挨在右边（删掉后落在同一位置）。两者都是纯删除、不含换行时合并成一处修改。
fn merge_deletes(prev: &Change, next: &Change) -> Option<Change> {
    let pure = |c: &Change| c.inserted.is_empty() && !c.removed.is_empty();
    if !pure(prev) || !pure(next) || prev.removed.contains('\n') || next.removed.contains('\n') {
        return None;
    }
    let width = next.removed.chars().count();
    if next.start + width == prev.start {
        let removed = format!("{}{}", next.removed, prev.removed);
        Some(Change {
            start: next.start,
            removed,
            inserted: String::new(),
        })
    } else if next.start == prev.start {
        let removed = format!("{}{}", prev.removed, next.removed);
        Some(Change {
            start: prev.start,
            removed,
            inserted: String::new(),
        })
    } else {
        None
    }
}

/// 是否可以把 `next` 并入 `last`：两者都是键入或都是删除，间隔不超过 [`MERGE_WINDOW`]，且位置
/// 首尾相接。
fn can_merge(last: &Transaction, next: &Transaction) -> bool {
    if last.kind != next.kind || !matches!(next.kind, EditKind::Typing | EditKind::Deleting) {
        return false;
    }

    if next.time.duration_since(last.time) > MERGE_WINDOW {
        return false;
    }

    if next.kind == EditKind::Deleting {
        let single = last.extra_after.is_empty() && next.extra_before.is_empty();
        let (Some(prev), [change]) = (last.changes.last(), next.changes.as_slice()) else {
            return false;
        };
        return single && last.changes.len() == 1 && merge_deletes(prev, change).is_some();
    }

    // 多光标键入或无 extra 的联动编辑多处键入：各处都只插入了不含空白的文字，且选区接在上一次
    // 键入之后继续输入。修改按顺序应用，直接接在上一次的修改之后即可，不必逐处检查是否相邻。
    if !last.extra_after.is_empty()
        || !next.extra_before.is_empty()
        || (last.changes.len() > 1
            && next.changes.len() > 1
            && last.changes.len().is_multiple_of(next.changes.len()))
    {
        return last.after == next.before
            && last.extra_after == next.extra_before
            && next
                .changes
                .iter()
                .all(|c| c.removed.is_empty() && !c.inserted.contains(char::is_whitespace));
    }

    let ([prev], [change]) = (last.changes.as_slice(), next.changes.as_slice()) else {
        return false;
    };

    // 只合并紧邻的纯插入；插入内容含空白时不合并，使撤销以词为单位。
    change.removed.is_empty()
        && prev.removed.is_empty()
        && change.start == prev.start + prev.inserted.chars().count()
        && !change.inserted.contains(char::is_whitespace)
}
