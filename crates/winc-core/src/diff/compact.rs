//! 缩进启发式：在 Myers 逐行差分之后滑动纯新增/纯删除改动组，使其落在更符合代码结构的位置。
//!
//! 移植自 Git 的 `xdiff/xdiffi.c`（`xdl_change_compact` 与 `--indent-heuristic`）：
//! 1. 每组改动先向上、向下滑到极限，合并相邻改动组并消除碎片；
//! 2. 若滑动范围内能与对侧改动组对齐，则停在对侧对齐处；
//! 3. 否则对纯新增/纯删除按缩进与空行权重打分，选出最自然的切分点。

use std::ops::Range;

/// 缩进列数上限（超过后按该值封顶，与 Git 一致）。
const MAX_INDENT: i32 = 200;
/// 连续空行数上限（超过后按该值封顶，保证评分不溢出 `i64`）。
const MAX_BLANKS: i32 = 20;
/// 缩进评分最多向前考察的滑动距离（行）。
const MAX_SLIDING: isize = 100;

// 经验权重（源自 Git `xdiffi.c`）：数值越大表示切分位置越不理想。
const START_OF_FILE_PENALTY: i64 = 1;
const END_OF_FILE_PENALTY: i64 = 21;
const TOTAL_BLANK_WEIGHT: i64 = -30;
const POST_BLANK_WEIGHT: i64 = 6;
const RELATIVE_INDENT_PENALTY: i64 = -4;
const RELATIVE_INDENT_WITH_BLANK_PENALTY: i64 = 10;
const RELATIVE_OUTDENT_PENALTY: i64 = 24;
const RELATIVE_OUTDENT_WITH_BLANK_PENALTY: i64 = 17;
const RELATIVE_DEDENT_PENALTY: i64 = 23;
const RELATIVE_DEDENT_WITH_BLANK_PENALTY: i64 = 17;
const INDENT_WEIGHT: i64 = 60;

/// 一个候选切分位置的上下文特征。
struct Split {
    end_of_file: bool,
    indent: i32,
    pre_blank: i32,
    pre_indent: i32,
    post_blank: i32,
    post_indent: i32,
}

/// 切分位置评分（两项均越小越好）。
#[derive(Clone, Copy, Default)]
struct Score {
    effective_indent: i64,
    penalty: i64,
}

/// 带首尾哨兵数组中的改动组（1 基左闭右开区间 `[start, end)`，空组时 `start == end`）。
#[derive(Clone, Copy)]
struct Group {
    start: usize,
    end: usize,
}

impl Group {
    fn init(flags: &[bool]) -> Self {
        let mut end = 1;
        while flags[end] {
            end += 1;
        }
        Self { start: 1, end }
    }

    fn size(self) -> usize {
        self.end - self.start
    }

    fn is_empty(self) -> bool {
        self.start == self.end
    }

    /// 推进到下一个（可能为空的）改动组；已到文件末尾返回 `false`。
    fn next(&mut self, flags: &[bool]) -> bool {
        if self.end + 1 >= flags.len() {
            return false;
        }
        self.start = self.end + 1;
        self.end = self.start;
        while flags[self.end] {
            self.end += 1;
        }
        true
    }

    /// 回退到上一个（可能为空的）改动组；已在文件开头返回 `false`。
    fn previous(&mut self, flags: &[bool]) -> bool {
        if self.start <= 1 {
            return false;
        }
        self.end = self.start - 1;
        self.start = self.end;
        while flags[self.start - 1] {
            self.start -= 1;
        }
        true
    }
}

/// 返回一行文字的缩进列数（Tab 按 8 列对齐，全空白行返回 `-1`）。
fn indent_of(line: &str) -> i32 {
    let mut col = 0i32;
    for b in line.bytes() {
        match b {
            b' ' => col += 1,
            b'\t' => col += 8 - col % 8,
            b'\n' | b'\r' | 0x0b | 0x0c => {}
            _ => return col,
        }
        if col >= MAX_INDENT {
            return MAX_INDENT;
        }
    }
    -1
}

/// 度量 0 基行号 `split` 上方切分点的缩进与空行特征。
fn measure(side: &[(&str, bool)], split: isize) -> Split {
    let rows = side.len() as isize;
    let at = |i: isize| -> i32 {
        if i < 0 || i >= rows {
            -1
        } else {
            indent_of(side[i as usize].0)
        }
    };
    let end_of_file = split >= rows;
    let indent = if end_of_file { -1 } else { at(split) };

    let mut pre_blank = 0;
    let mut pre_indent = -1;
    let mut i = split - 1;
    while i >= 0 {
        pre_indent = at(i);
        if pre_indent != -1 {
            break;
        }
        pre_blank += 1;
        if pre_blank == MAX_BLANKS {
            pre_indent = 0;
            break;
        }
        i -= 1;
    }

    let mut post_blank = 0;
    let mut post_indent = -1;
    let mut j = split + 1;
    while j < rows {
        post_indent = at(j);
        if post_indent != -1 {
            break;
        }
        post_blank += 1;
        if post_blank == MAX_BLANKS {
            post_indent = 0;
            break;
        }
        j += 1;
    }

    Split {
        end_of_file,
        indent,
        pre_blank,
        pre_indent,
        post_blank,
        post_indent,
    }
}

/// 将切分点特征 `m` 累加到 `score`。
fn score_add(m: &Split, score: &mut Score) {
    if m.pre_indent == -1 && m.pre_blank == 0 {
        score.penalty += START_OF_FILE_PENALTY;
    }
    if m.end_of_file {
        score.penalty += END_OF_FILE_PENALTY;
    }

    let post_blank = if m.indent == -1 { 1 + m.post_blank } else { 0 };
    let total_blank = m.pre_blank + post_blank;
    score.penalty += TOTAL_BLANK_WEIGHT * i64::from(total_blank);
    score.penalty += POST_BLANK_WEIGHT * i64::from(post_blank);

    let indent = if m.indent != -1 {
        m.indent
    } else {
        m.post_indent
    };
    let any_blanks = total_blank != 0;
    score.effective_indent += i64::from(indent);

    if indent == -1 || m.pre_indent == -1 {
        return;
    }
    if indent > m.pre_indent {
        score.penalty += if any_blanks {
            RELATIVE_INDENT_WITH_BLANK_PENALTY
        } else {
            RELATIVE_INDENT_PENALTY
        };
    } else if indent == m.pre_indent {
        // 与前一行同缩进，无额外罚分。
    } else if m.post_indent != -1 && m.post_indent > indent {
        score.penalty += if any_blanks {
            RELATIVE_OUTDENT_WITH_BLANK_PENALTY
        } else {
            RELATIVE_OUTDENT_PENALTY
        };
    } else {
        score.penalty += if any_blanks {
            RELATIVE_DEDENT_WITH_BLANK_PENALTY
        } else {
            RELATIVE_DEDENT_PENALTY
        };
    }
}

/// `a` 是否不劣于 `b`（等分时偏向靠后的位置）。
fn score_not_worse(a: Score, b: Score) -> bool {
    let cmp = (a.effective_indent > b.effective_indent) as i64
        - (a.effective_indent < b.effective_indent) as i64;
    INDENT_WEIGHT * cmp + (a.penalty - b.penalty) <= 0
}

/// 为布尔标记数组两端各加一个 `false` 哨兵（真实行号 `r` 对应下标 `r + 1`）。
fn with_sentinels(flags: &[bool]) -> Vec<bool> {
    let mut out = vec![false; flags.len() + 2];
    out[1..=flags.len()].copy_from_slice(flags);
    out
}

/// 尝试将改动组 `g` 向上滑动一行并吞并紧邻的上方改动组。
fn slide_up(side: &[(&str, bool)], flags: &mut [bool], g: &mut Group) -> bool {
    if g.start <= 1 || side[g.start - 2] != side[g.end - 2] {
        return false;
    }
    flags[g.start - 1] = true;
    flags[g.end - 1] = false;
    g.start -= 1;
    g.end -= 1;
    while flags[g.start - 1] {
        g.start -= 1;
    }
    true
}

/// 尝试将改动组 `g` 向下滑动一行并吞并紧邻的下方改动组。
fn slide_down(side: &[(&str, bool)], flags: &mut [bool], g: &mut Group) -> bool {
    if g.end > side.len() || side[g.start - 1] != side[g.end - 1] {
        return false;
    }
    flags[g.start] = false;
    flags[g.end] = true;
    g.start += 1;
    g.end += 1;
    while flags[g.end] {
        g.end += 1;
    }
    true
}

/// 在单侧 `side` 上执行改动组滑动与缩进启发式重定位，将结果写回 `changed`。
fn compact_side(side: &[(&str, bool)], changed: &mut [bool], other_changed: &[bool]) {
    let mut flags = with_sentinels(changed);
    let other_flags = with_sentinels(other_changed);

    let mut g = Group::init(&flags);
    let mut go = Group::init(&other_flags);

    loop {
        if g.is_empty() {
            if !g.next(&flags) || !go.next(&other_flags) {
                break;
            }
            continue;
        }

        let mut group_size = g.size();
        let mut earliest_end;
        let mut matched_other;
        let mut stopped = false;

        loop {
            matched_other = false;
            while slide_up(side, &mut flags, &mut g) {
                if !go.previous(&other_flags) {
                    stopped = true;
                    break;
                }
            }
            if stopped {
                earliest_end = g.end;
                break;
            }
            earliest_end = g.end;
            if !go.is_empty() {
                matched_other = true;
            }

            while slide_down(side, &mut flags, &mut g) {
                if !go.next(&other_flags) {
                    stopped = true;
                    break;
                }
                if !go.is_empty() {
                    matched_other = true;
                }
            }
            if stopped || g.size() == group_size {
                break;
            }
            group_size = g.size();
        }
        if stopped {
            break;
        }

        if g.end != earliest_end {
            if matched_other {
                while go.is_empty() {
                    if !slide_up(side, &mut flags, &mut g) || !go.previous(&other_flags) {
                        stopped = true;
                        break;
                    }
                }
            } else {
                let end = g.end as isize;
                let mut shift = (earliest_end as isize)
                    .max(end - group_size as isize - 1)
                    .max(end - MAX_SLIDING);
                let mut best_score = Score::default();
                let mut best_shift: Option<isize> = None;
                while shift <= end {
                    let mut score = Score::default();
                    score_add(&measure(side, shift - 1), &mut score);
                    score_add(&measure(side, shift - 1 - group_size as isize), &mut score);
                    if best_shift.is_none() || score_not_worse(score, best_score) {
                        best_score = score;
                        best_shift = Some(shift);
                    }
                    shift += 1;
                }
                if let Some(target) = best_shift {
                    while (g.end as isize) > target {
                        if !slide_up(side, &mut flags, &mut g) || !go.previous(&other_flags) {
                            stopped = true;
                            break;
                        }
                    }
                }
            }
        }

        if stopped || !g.next(&flags) || !go.next(&other_flags) {
            break;
        }
    }

    changed.copy_from_slice(&flags[1..=side.len()]);
}

/// 对 Myers 产出的改动区间 `hunks` 执行双侧滑动与缩进启发式，返回重排后的区间对。
pub(super) fn compact_hunks(
    old: &[(&str, bool)],
    new: &[(&str, bool)],
    hunks: &[(Range<usize>, Range<usize>)],
) -> Vec<(Range<usize>, Range<usize>)> {
    if hunks.is_empty() {
        return Vec::new();
    }
    let mut old_changed = vec![false; old.len()];
    let mut new_changed = vec![false; new.len()];
    for (o, n) in hunks {
        if o.start < o.end {
            old_changed[o.start..o.end.min(old.len())].fill(true);
        }
        if n.start < n.end {
            new_changed[n.start..n.end.min(new.len())].fill(true);
        }
    }

    compact_side(old, &mut old_changed, &new_changed);
    compact_side(new, &mut new_changed, &old_changed);

    // 从头同步扫描两侧标记，重建合并后的改动区间对。
    let mut out = Vec::with_capacity(hunks.len());
    let (mut i, mut j) = (0, 0);
    while i < old_changed.len() || j < new_changed.len() {
        let old_hit = old_changed.get(i).copied().unwrap_or(false);
        let new_hit = new_changed.get(j).copied().unwrap_or(false);
        if !old_hit && !new_hit {
            i += 1;
            j += 1;
            continue;
        }
        let start_i = i;
        let start_j = j;
        while old_changed.get(i).copied().unwrap_or(false) {
            i += 1;
        }
        while new_changed.get(j).copied().unwrap_or(false) {
            j += 1;
        }
        out.push((start_i..i, start_j..j));
    }
    out
}
