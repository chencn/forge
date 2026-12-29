//! 暂存区内容的计算：上次提交、暂存区、工作区三份文本之间按段、按行的暂存与取消暂存。
//!
//! 差异视图比较的是上次提交与工作区。暂存一段改动时把暂存区与工作区之间的对应改动应用到
//! 暂存区，取消暂存时把上次提交与暂存区之间的对应改动退回，暂存区中其余的内容保持不变。

use super::*;

/// 差异视图中的一行：所在的一侧，以及在该侧文本中的行号（从 0 起）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StageLine {
    /// 上次提交一侧的行：暂存它即暂存对该行的删除。
    Old(usize),
    /// 工作区一侧的行：暂存它即暂存该行的加入。
    New(usize),
}

/// 返回上次提交 `head` 到工作区 `work` 的各段改动 `hunks` 在暂存区 `index` 中的状态，下标同
/// `hunks`。
///
/// [`Pick::Apply`] 表示整段已暂存，[`Pick::Skip`] 表示整段未暂存，[`Pick::Lines`] 列出其中
/// 未暂存的行。
pub fn staged_picks(
    head: &str,
    index: &str,
    work: &str,
    indent_heuristic: bool,
    hunks: &[LineHunk],
) -> Vec<Pick> {
    let (staged, unstaged) = (
        line_hunks_with(head, index, indent_heuristic),
        line_hunks_with(index, work, indent_heuristic),
    );
    hunks
        .iter()
        .map(|hunk| {
            // 旧行的删除已暂存：该行在暂存区中已不存在。新行已暂存：该行在暂存区中已存在。
            let old: BTreeSet<usize> = (0..hunk.old.len())
                .filter(|k| !covers(&staged, hunk.old.start + k, true))
                .collect();
            let new: BTreeSet<usize> = (0..hunk.new.len())
                .filter(|k| covers(&unstaged, hunk.new.start + k, false))
                .collect();
            if old.is_empty() && new.is_empty() {
                Pick::Apply
            } else if old.len() == hunk.old.len() && new.len() == hunk.new.len() {
                Pick::Skip
            } else {
                Pick::Lines(LineSet { old, new })
            }
        })
        .collect()
}

/// 返回暂存 `hunk` 之后暂存区的内容；`line` 不为 `None` 时只暂存其中这一行。
///
/// `hunk` 是 `head` 到 `work` 的一段改动。已经暂存的部分保持不变。
pub fn stage(
    head: &str,
    index: &str,
    work: &str,
    indent_heuristic: bool,
    hunk: &LineHunk,
    line: Option<StageLine>,
) -> String {
    if line.is_none()
        && let Some(next) = replace_untouched(
            [head, index, work],
            (&hunk.old, &hunk.new),
            indent_heuristic,
        )
    {
        return next;
    }
    // 上次提交一侧的行在暂存区中的位置，已不在暂存区中时无需处理。
    let old_at = match line {
        Some(StageLine::Old(at)) => {
            carried(&line_hunks_with(head, index, indent_heuristic), at, true)
        }
        _ => None,
    };
    let all = |len: usize| (0..len).collect::<BTreeSet<usize>>();
    let pick = |h: &LineHunk| match line {
        None if touches(&h.new, &hunk.new) => Pick::Apply,
        Some(StageLine::New(at)) if h.new.contains(&at) => {
            let mut new = all(h.new.len());
            new.remove(&(at - h.new.start));
            Pick::Lines(LineSet {
                old: all(h.old.len()),
                new,
            })
        }
        Some(StageLine::Old(_)) => match old_at {
            Some(at) if h.old.contains(&at) => {
                let mut old = all(h.old.len());
                old.remove(&(at - h.old.start));
                Pick::Lines(LineSet {
                    old,
                    new: all(h.new.len()),
                })
            }
            _ => Pick::Skip,
        },
        _ => Pick::Skip,
    };
    rebuild(index, work, false, indent_heuristic, |_, old, new| {
        pick(&LineHunk { old, new })
    })
}

/// 返回取消暂存 `hunk` 之后暂存区的内容；`line` 不为 `None` 时只取消暂存其中这一行。
///
/// `hunk` 是 `head` 到 `work` 的一段改动。未暂存的部分保持不变。
pub fn unstage(
    head: &str,
    index: &str,
    work: &str,
    indent_heuristic: bool,
    hunk: &LineHunk,
    line: Option<StageLine>,
) -> String {
    if line.is_none()
        && let Some(next) = replace_untouched(
            [work, index, head],
            (&hunk.new, &hunk.old),
            indent_heuristic,
        )
    {
        return next;
    }
    // 工作区一侧的行在暂存区中的位置，尚未进入暂存区时无需处理。
    let new_at = match line {
        Some(StageLine::New(at)) => {
            carried(&line_hunks_with(index, work, indent_heuristic), at, false)
        }
        _ => None,
    };
    let one = |at: usize| BTreeSet::from([at]);
    let pick = |h: &LineHunk| match line {
        None if touches(&h.old, &hunk.old) => Pick::Skip,
        Some(StageLine::Old(at)) if h.old.contains(&at) => Pick::Lines(LineSet {
            old: one(at - h.old.start),
            new: BTreeSet::new(),
        }),
        Some(StageLine::New(_)) => match new_at {
            Some(at) if h.new.contains(&at) => Pick::Lines(LineSet {
                old: BTreeSet::new(),
                new: one(at - h.new.start),
            }),
            _ => Pick::Apply,
        },
        _ => Pick::Apply,
    };
    rebuild(head, index, false, indent_heuristic, |_, old, new| {
        pick(&LineHunk { old, new })
    })
}

/// 把暂存区中对应 `from` 的行换成目标文本的 `to`，其余内容保持不变。取消暂存时交换源文本和目标
/// 文本。
///
/// 暂存区与目标文本的差异可能把选中的一段和旁边的改动合成一段，因此按源文本中的位置替换。
/// `from` 的行在暂存区中有改动时返回 `None`。
fn replace_untouched(
    [base, index, target]: [&str; 3],
    (from, to): (&Range<usize>, &Range<usize>),
    indent_heuristic: bool,
) -> Option<String> {
    let mapping = line_hunks_with(base, index, indent_heuristic);
    // 两段都是插入时位置相同即为同一处，其余情况相接不算重叠。
    if mapping.iter().any(|h| {
        from.is_empty() && h.old == *from || h.old.start < from.end && from.start < h.old.end
    }) {
        return None;
    }
    let start = mapping
        .iter()
        .take_while(|h| h.old.end <= from.start)
        .fold(from.start, |at, h| at + h.new.len() - h.old.len());
    let (current, wanted) = (lines(index), lines(target));
    let middle = wanted.get(to.clone())?;
    let (before, after) = (current.get(..start)?, current.get(start + from.len()..)?);
    // 只有文件的末行可以没有换行符，拼接后在中间时会与下一行连在一起。
    let parts = [before, middle, after].concat();
    let inner = &parts[..parts.len().saturating_sub(1)];
    (inner.iter().all(|line| line.ends_with(['\n', '\r']))).then(|| parts.concat())
}

/// 返回在 `old` 上采纳 `old` 到 `new` 的一段改动 `hunk` 之后的文本，其余改动都不采纳；`line`
/// 不为 `None` 时只采纳其中这一行。
///
/// 分开显示「暂存区 ↔ 工作区」时，在其中暂存一段，结果是新的暂存区。
pub fn take_hunk(
    old: &str,
    new: &str,
    indent_heuristic: bool,
    hunk: &LineHunk,
    line: Option<StageLine>,
) -> String {
    let all = |len: usize| (0..len).collect::<BTreeSet<usize>>();
    pick_changes(old, new, indent_heuristic, |_, range| {
        if range != hunk.old {
            return Pick::Skip;
        }
        // 采纳一行：其余旧行都保留、其余新行都不加入。
        let except = |len: usize, at: usize, start: usize| {
            let mut set = all(len);
            set.remove(&(at - start));
            set
        };
        match line {
            None => Pick::Apply,
            Some(StageLine::Old(at)) if hunk.old.contains(&at) => Pick::Lines(LineSet {
                old: except(hunk.old.len(), at, hunk.old.start),
                new: all(hunk.new.len()),
            }),
            Some(StageLine::New(at)) if hunk.new.contains(&at) => Pick::Lines(LineSet {
                old: all(hunk.old.len()),
                new: except(hunk.new.len(), at, hunk.new.start),
            }),
            Some(_) => Pick::Skip,
        }
    })
}

/// 返回在 `new` 上退回 `old` 到 `new` 的一段改动 `hunk` 之后的文本，其余改动都保留；`line`
/// 不为 `None` 时只退回其中这一行。
///
/// 分开显示「上次提交 ↔ 暂存区」时，在其中取消暂存一段，结果是新的暂存区。
pub fn drop_hunk(
    old: &str,
    new: &str,
    indent_heuristic: bool,
    hunk: &LineHunk,
    line: Option<StageLine>,
) -> String {
    let one = |at: usize| BTreeSet::from([at]);
    pick_changes(old, new, indent_heuristic, |_, range| {
        if range != hunk.old {
            return Pick::Apply;
        }
        match line {
            None => Pick::Skip,
            Some(StageLine::Old(at)) if hunk.old.contains(&at) => Pick::Lines(LineSet {
                old: one(at - hunk.old.start),
                new: BTreeSet::new(),
            }),
            Some(StageLine::New(at)) if hunk.new.contains(&at) => Pick::Lines(LineSet {
                old: BTreeSet::new(),
                new: one(at - hunk.new.start),
            }),
            Some(_) => Pick::Apply,
        }
    })
}

/// 第 `line` 行是否落在 `hunks` 中某段改动的旧侧（`old` 为真）或新侧之内。
fn covers(hunks: &[LineHunk], line: usize, old: bool) -> bool {
    let range = |h: &LineHunk| if old { h.old.clone() } else { h.new.clone() };
    let at = hunks.partition_point(|h| range(h).end <= line);
    hunks.get(at).is_some_and(|h| range(h).start <= line)
}

/// 两个行区间是否属于同一处改动：都不为空时须有重叠；有一个为空（只是插入位置）时相接即可。
fn touches(a: &Range<usize>, b: &Range<usize>) -> bool {
    if a.is_empty() || b.is_empty() {
        a.start <= b.end && b.start <= a.end
    } else {
        a.start < b.end && b.start < a.end
    }
}

/// 返回一侧文本的第 `line` 行在另一侧文本中的行号；该行在某段改动之内时为 `None`。
///
/// `forward` 为真时从 `hunks` 的旧侧换算到新侧，否则从新侧换算到旧侧。
fn carried(hunks: &[LineHunk], line: usize, forward: bool) -> Option<usize> {
    let mut at = line;
    for h in hunks {
        let (from, to) = if forward {
            (&h.old, &h.new)
        } else {
            (&h.new, &h.old)
        };
        if line < from.start {
            break;
        }
        if line < from.end {
            return None;
        }
        at = at + to.len() - from.len();
    }
    Some(at)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEAD: &str = "a\nb\nc\nd\ne\n";
    const WORK: &str = "a\nB\nc\nd\nE\nf\n";

    fn hunks() -> Vec<LineHunk> {
        line_hunks(HEAD, WORK)
    }

    /// 在两份文本之间采纳、退回一段或一行：整段采纳与 [`stage`] 的结果相同，退回后只差这一段。
    #[test]
    fn taking_and_dropping_a_hunk_between_two_texts() {
        let hunks = hunks();
        assert_eq!(
            take_hunk(HEAD, WORK, true, &hunks[1], None),
            stage(HEAD, HEAD, WORK, true, &hunks[1], None)
        );
        assert_eq!(
            drop_hunk(HEAD, WORK, true, &hunks[1], None),
            "a\nB\nc\nd\ne\n"
        );
        // 第二段把 `e` 换成 `E`、`f`：只采纳加入的 `f`，或只退回它。
        let f = Some(StageLine::New(5));
        assert_eq!(
            take_hunk(HEAD, WORK, true, &hunks[1], f),
            "a\nb\nc\nd\ne\nf\n"
        );
        assert_eq!(drop_hunk(HEAD, WORK, true, &hunks[1], f), "a\nB\nc\nd\nE\n");
        // 只采纳删除 `e`，或只退回它。
        let e = Some(StageLine::Old(4));
        assert_eq!(take_hunk(HEAD, WORK, true, &hunks[1], e), "a\nb\nc\nd\n");
        assert_eq!(
            drop_hunk(HEAD, WORK, true, &hunks[1], e),
            "a\nB\nc\nd\ne\nE\nf\n"
        );
    }

    #[test]
    fn nothing_staged_and_everything_staged() {
        let hunks = hunks();
        assert_eq!(hunks.len(), 2);
        assert_eq!(
            staged_picks(HEAD, HEAD, WORK, true, &hunks),
            [Pick::Skip, Pick::Skip]
        );
        assert_eq!(
            staged_picks(HEAD, WORK, WORK, true, &hunks),
            [Pick::Apply, Pick::Apply]
        );
    }

    #[test]
    fn staging_one_hunk_leaves_the_other_alone() {
        let hunks = hunks();
        let index = stage(HEAD, HEAD, WORK, true, &hunks[1], None);
        assert_eq!(index, "a\nb\nc\nd\nE\nf\n");
        assert_eq!(
            staged_picks(HEAD, &index, WORK, true, &hunks),
            [Pick::Skip, Pick::Apply]
        );
        // 再暂存第一段，暂存区与工作区相同；取消暂存第二段后只剩第一段。
        let both = stage(HEAD, &index, WORK, true, &hunks[0], None);
        assert_eq!(both, WORK);
        assert_eq!(
            unstage(HEAD, &both, WORK, true, &hunks[1], None),
            "a\nB\nc\nd\ne\n"
        );
        assert_eq!(unstage(HEAD, &index, WORK, true, &hunks[1], None), HEAD);
    }

    #[test]
    fn single_lines_are_staged_and_unstaged() {
        let hunks = hunks();
        // 第二段把「e」换成「E」「f」：只暂存「f」的加入。
        let index = stage(HEAD, HEAD, WORK, true, &hunks[1], Some(StageLine::New(5)));
        assert_eq!(index, "a\nb\nc\nd\ne\nf\n");
        let picks = staged_picks(HEAD, &index, WORK, true, &hunks);
        let lines = LineSet {
            old: BTreeSet::from([0]),
            new: BTreeSet::from([0]),
        };
        assert_eq!(picks, [Pick::Skip, Pick::Lines(lines)]);
        // 再暂存对「e」的删除。
        let index = stage(HEAD, &index, WORK, true, &hunks[1], Some(StageLine::Old(4)));
        assert_eq!(index, "a\nb\nc\nd\nf\n");
        // 取消暂存「f」，再取消对「e」的删除，回到上次提交的内容。
        let index = unstage(HEAD, &index, WORK, true, &hunks[1], Some(StageLine::New(5)));
        assert_eq!(index, "a\nb\nc\nd\n");
        let index = unstage(HEAD, &index, WORK, true, &hunks[1], Some(StageLine::Old(4)));
        assert_eq!(index, HEAD);
    }

    #[test]
    fn a_change_edited_after_staging_is_partly_staged() {
        // 暂存「B」之后工作区又改成「BB」：暂存区中是第三个版本。
        let work = "a\nBB\nc\nd\ne\n";
        let index = "a\nB\nc\nd\ne\n";
        let hunks = line_hunks(HEAD, work);
        let lines = LineSet {
            old: BTreeSet::new(),
            new: BTreeSet::from([0]),
        };
        assert_eq!(
            staged_picks(HEAD, index, work, true, &hunks),
            [Pick::Lines(lines)]
        );
        assert_eq!(stage(HEAD, index, work, true, &hunks[0], None), work);
        assert_eq!(unstage(HEAD, index, work, true, &hunks[0], None), HEAD);
    }

    #[test]
    fn toggling_a_hunk_preserves_adjacent_index_changes() {
        let head = "a\nb\nc\n";
        // 只勾选一段改动。相邻行在暂存区中可能不同于上次提交和工作区。
        for (work, before, after) in [
            ("a\nB\nc\n", "A\nb\nc\n", "A\nB\nc\n"),
            ("a\nB\nc\n", "a\nb\nC\n", "a\nB\nC\n"),
            ("a\nB\nc\n", "a\nX\nb\nc\n", "a\nX\nB\nc\n"),
            ("a\nB\nB2\nc\n", "A\nb\nC\n", "A\nB\nB2\nC\n"),
            ("b\nc\n", "a\nB\nc\n", "B\nc\n"),
            ("a\nb\nB2\nc\n", "a\nB\nc\n", "a\nB\nB2\nc\n"),
        ] {
            for indent in [false, true] {
                let hunk = &line_hunks_with(head, work, indent)[0];
                assert_eq!(stage(head, before, work, indent, hunk, None), after);
                assert_eq!(unstage(head, after, work, indent, hunk, None), before);
            }
        }
    }

    #[test]
    fn staged_content_elsewhere_survives_a_toggle() {
        // 暂存区中第一段是第三个版本；暂存第二段不改变第一段在暂存区中的内容。
        let index = "a\nX\nc\nd\ne\n";
        let hunks = hunks();
        assert_eq!(
            stage(HEAD, index, WORK, true, &hunks[1], None),
            "a\nX\nc\nd\nE\nf\n"
        );
    }

    #[test]
    fn pure_additions_and_deletions() {
        let work = "a\nc\nd\ne\nz\n";
        let hunks = line_hunks(HEAD, work);
        assert_eq!(hunks.len(), 2);
        let index = stage(HEAD, HEAD, work, true, &hunks[0], None);
        assert_eq!(index, "a\nc\nd\ne\n");
        assert_eq!(
            staged_picks(HEAD, &index, work, true, &hunks),
            [Pick::Apply, Pick::Skip]
        );
        let index = stage(HEAD, &index, work, true, &hunks[1], None);
        assert_eq!(index, work);
        assert_eq!(
            unstage(HEAD, &index, work, true, &hunks[0], None),
            "a\nb\nc\nd\ne\nz\n"
        );
    }
}
