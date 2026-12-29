//! 改动日志：最近若干次改动的版本号、第一处改动所在的行和位置，以及字节范围。
//!
//! 调用方据此判断某个版本之后哪些内容没有变：高亮、排版从未变的行之后重算，Markdown 预览换算
//! 解析之后的位置，并只重新解析改动所在的块。日志只记录经过编辑的改动；从磁盘重新读取这类
//! 变化不记录，查询时按「无法判断」处理。

use std::collections::VecDeque;
use std::ops::Range;

use ropey::Rope;
use winc_core::Lines;
use winc_core::edit::Change;

use super::Document;

impl Document {
    /// 返回从版本 `revision` 至今的改动合并成的一处字节改动，范围覆盖其间的每次改动。
    ///
    /// 版本未变、早于最近 64 次改动、其间某次改动有多处（多个光标），或发生了编辑以外的变化
    /// （从磁盘重新读取）时返回 `None`。
    pub fn byte_edit_since(&self, revision: u64) -> Option<ByteEdit> {
        self.edits.bytes_since(revision, self.revision)
    }

    /// 返回从版本 `revision` 至今的改动合并成的一处字节改动；一次改动有多处（多个光标）时取
    /// 覆盖各处的最小范围，其余规则同 [`Document::byte_edit_since`]。
    pub fn byte_span_since(&self, revision: u64) -> Option<ByteEdit> {
        self.edits.span_since(revision, self.revision)
    }

    /// 在改动文本之前量取 `changes` 影响的范围；`reverted` 表示即将撤回这些改动。
    ///
    /// 没有改动、文本不是 `rope` 或范围超出文本时返回 `None`。
    pub(crate) fn measure_change(&self, changes: &[Change], reverted: bool) -> Option<Measured> {
        measure(self.text.rope()?, changes, reverted)
    }

    /// 处理一次改动之后的工作：`first` 是第一处改动的位置（字符偏移），`measured` 为改动前量取
    /// 的范围。有范围时只让受影响的高亮失效，并记录字节改动。
    pub(crate) fn changed(&mut self, first: usize, measured: Option<Measured>) {
        let Some(measured) = measured else {
            self.after_change(first);
            return;
        };
        let Measured {
            bytes,
            lines,
            span,
            single,
        } = measured;
        let line = self.text.line_of(first);
        let new_end = self.text.line_of(span.new.end) + 1;
        self.highlighter
            .invalidate_edit(&self.text, line.min(lines.start), lines.end, new_end);
        let inserted = (single && span.old.is_empty()).then_some(span.new.clone());
        self.finish_change(first, line, inserted);
        if let Some(rope) = self.text.rope() {
            let start = rope.char_to_byte(span.old.start.min(rope.len_chars()));
            let new_end = rope.char_to_byte(span.new.end.min(rope.len_chars()));
            let old_end = (new_end + bytes).checked_sub(rope.len_bytes());
            if let Some(old_end) = old_end.filter(|&end| end >= start) {
                let edit = ByteEdit {
                    old: start..old_end,
                    new: start..new_end,
                };
                self.edits.set_bytes(self.revision, edit, single);
            }
        }
    }

    /// 记录最近一次改动（`revision` 已递增）的起始行 `line` 和起始位置 `offset`（字符偏移）。
    pub(super) fn note_edit(&mut self, line: usize, offset: usize) {
        self.edits.push(self.revision, line, offset);
    }

    /// 返回从版本 `revision` 至今始终未变的开头行数：此后的每次改动都位于这些行之下。
    ///
    /// 只记录最近 64 次改动；版本更早，或期间发生了编辑以外的变化（从磁盘重新读取、
    /// 更换语言）时返回 0。版本未变时返回 `usize::MAX`。
    pub fn unchanged_lines_since(&self, revision: u64) -> usize {
        self.edits.unchanged_since(revision, self.revision).0
    }

    /// 返回从版本 `revision` 至今始终未变的开头字符数：此后的每次改动都从这些字符之后开始。
    ///
    /// 无法确定与版本未变时的返回值同 [`Document::unchanged_lines_since`]。
    pub fn unchanged_chars_since(&self, revision: u64) -> usize {
        self.edits.unchanged_since(revision, self.revision).1
    }
}

/// 在改动之前的文本 `rope` 上量取按应用顺序排列的 `changes` 影响的范围，`reverted` 表示即将
/// 撤回这些改动。没有改动或范围超出文本时返回 `None`。
pub(crate) fn measure(rope: &Rope, changes: &[Change], reverted: bool) -> Option<Measured> {
    let mut span = chars_span(changes)?;
    if reverted {
        std::mem::swap(&mut span.old, &mut span.new);
    }
    (span.old.end <= rope.len_chars()).then(|| Measured {
        bytes: rope.len_bytes(),
        lines: rope.char_to_line(span.old.start)..rope.char_to_line(span.old.end) + 1,
        single: changes.len() == 1,
        span,
    })
}

/// 改动日志保留的最近改动条数（条，64）。
///
/// 一次连续输入与随后的滚动查询通常只涉及几十次改动，64 条足以覆盖；记录更多只会增加内存开销。
const EDIT_LOG: usize = 64;

/// 改动之前量取的受影响范围。
pub(crate) struct Measured {
    /// 改动前文本的字节数：改动之后按覆盖范围之后未变的后缀换算出旧文本中的结束位置。
    bytes: usize,
    /// 改动前受影响的行。
    lines: Range<usize>,
    /// 覆盖各处改动的字符范围。
    span: ByteEdit,
    /// 是否只有一处改动。
    single: bool,
}

/// 一处连续改动在 UTF-8 文本中的字节范围。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ByteEdit {
    /// 改动前被替换的范围。
    pub old: Range<usize>,
    /// 改动后替换成的范围，起点与 `old` 相同。
    pub new: Range<usize>,
}

impl ByteEdit {
    /// 返回先做 `self`、再做 `next` 合并成的一处改动：覆盖两次改动的最小连续范围。
    ///
    /// `next` 的位置相对于 `self` 改动之后的文本。超出 `usize` 的范围时返回 `None`。
    pub(crate) fn then(&self, next: &ByteEdit) -> Option<ByteEdit> {
        let grown = self.new.end as isize - self.old.end as isize;
        let next_grown = next.new.end as isize - next.old.end as isize;
        // 把 `self` 改动之后的位置换回改动之前：位于新写入的内容中时取 `inside`。
        let back = |at: usize, inside: usize| {
            if at <= self.new.start {
                Some(at)
            } else if at >= self.new.end {
                at.checked_add_signed(-grown)
            } else {
                Some(inside)
            }
        };
        let start = self.old.start.min(back(next.old.start, self.old.start)?);
        let end = self.old.end.max(back(next.old.end, self.old.end)?);
        let new_end = end
            .checked_add_signed(grown)?
            .checked_add_signed(next_grown)?;
        Some(ByteEdit {
            old: start..end,
            new: start..new_end,
        })
    }
}

/// 返回按应用顺序排列的各处改动 `changes` 合并成的一处改动，范围以字符偏移表示；没有改动或
/// 范围超出 `usize` 时返回 `None`。
fn chars_span(changes: &[Change]) -> Option<ByteEdit> {
    let each = |change: &Change| ByteEdit {
        old: change.start..change.start + change.removed.chars().count(),
        new: change.start..change.start + change.inserted.chars().count(),
    };
    let mut changes = changes.iter();
    let first = each(changes.next()?);
    changes.try_fold(first, |merged, change| merged.then(&each(change)))
}

/// 日志中的一次改动。
struct Entry {
    /// 改动后的版本号。
    revision: u64,
    /// 第一处改动所在的行（从 0 起）。
    line: usize,
    /// 第一处改动的位置（字符偏移）。
    offset: usize,
    /// 改动只有一处时的字节范围；有多处，或文本不是 `rope` 时为 `None`。
    bytes: Option<ByteEdit>,
    /// 覆盖全部各处改动的字节范围；只有一处时与 `bytes` 相同，文本不是 `rope` 时为 `None`。
    span: Option<ByteEdit>,
}

/// 最近 [`EDIT_LOG`] 次改动，按版本号从早到晚排列。
#[derive(Default)]
pub(crate) struct EditLog(VecDeque<Entry>);

impl EditLog {
    /// 记录版本 `revision` 的改动，第一处改动在第 `line` 行、位置 `offset`（字符偏移）。
    pub(crate) fn push(&mut self, revision: u64, line: usize, offset: usize) {
        self.0.push_back(Entry {
            revision,
            line,
            offset,
            bytes: None,
            span: None,
        });
        if self.0.len() > EDIT_LOG {
            self.0.pop_front();
        }
    }

    /// 为最近一次改动（版本 `revision`）记下覆盖各处改动的字节范围 `span`，`single` 表示改动
    /// 只有一处；最近一次不是该版本时不记录。
    pub(crate) fn set_bytes(&mut self, revision: u64, span: ByteEdit, single: bool) {
        if let Some(last) = self.0.back_mut().filter(|last| last.revision == revision) {
            last.bytes = single.then(|| span.clone());
            last.span = Some(span);
        }
    }

    /// 返回版本 `revision` 之后、直到当前版本 `current` 的全部改动，从早到晚排列。
    ///
    /// 其间有不在日志中的版本（已移出日志，或是编辑以外的变化）时返回 `None`。
    fn since(&self, revision: u64, current: u64) -> Option<impl Iterator<Item = &Entry>> {
        let count = self
            .0
            .iter()
            .rev()
            .take_while(|e| e.revision > revision)
            .count();
        (current.checked_sub(revision) == Some(count as u64))
            .then(|| self.0.iter().skip(self.0.len() - count))
    }

    /// 返回从版本 `revision` 至今（当前版本 `current`）始终未变的（开头行数，开头字符数）；
    /// 版本未变时两者都是 `usize::MAX`，无法判断时都是 0。
    pub(crate) fn unchanged_since(&self, revision: u64, current: u64) -> (usize, usize) {
        let Some(edits) = self.since(revision, current) else {
            return (0, 0);
        };
        edits.fold((usize::MAX, usize::MAX), |(line, offset), e| {
            (line.min(e.line), offset.min(e.offset))
        })
    }

    /// 返回从版本 `revision` 至今（当前版本 `current`）的改动合并成的一处字节改动。
    ///
    /// 版本未变、其间有不在日志中的版本，或某次改动有多处时返回 `None`。
    pub(crate) fn bytes_since(&self, revision: u64, current: u64) -> Option<ByteEdit> {
        let mut edits = self.since(revision, current)?;
        let first = edits.next()?.bytes.clone()?;
        edits.try_fold(first, |merged, e| merged.then(e.bytes.as_ref()?))
    }

    /// 返回从版本 `revision` 至今（当前版本 `current`）的改动合并成的一处字节改动，一次改动有
    /// 多处时取覆盖各处的范围。版本未变或其间有不在日志中的版本时返回 `None`。
    pub(crate) fn span_since(&self, revision: u64, current: u64) -> Option<ByteEdit> {
        let mut edits = self.since(revision, current)?;
        let first = edits.next()?.span.clone()?;
        edits.try_fold(first, |merged, e| merged.then(e.span.as_ref()?))
    }

    /// 返回从版本 `revision` 至今（当前版本 `current`）的每一次字节改动，从早到晚排列，不合并；
    /// 每处位置相对于前一次改动之后的文本。
    ///
    /// 版本未变时返回空表；其间有不在日志中的版本，或某次改动有多处时返回 `None`。
    pub(crate) fn bytes_each_since(&self, revision: u64, current: u64) -> Option<Vec<ByteEdit>> {
        self.since(revision, current)?
            .map(|e| e.bytes.clone())
            .collect()
    }
}

#[cfg(test)]
mod tests;
