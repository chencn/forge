//! 两段文本之间的逐行差异，以及修改前的位置在修改后落在哪里。
//!
//! [`line_changes`] 把整段文本的替换（例如格式化的输出）转成按行划分、从后往前排列的
//! [`Change`] 列表，由 [`crate::editing::edit::Transaction`] 依次应用；[`map_positions`] 把修改前的
//! 位置映射到修改后。[`line_hunks`]、[`inline_changes`] 供并排的差异视图使用，[`hunk_key`]、
//! [`pick_changes`] 供按块提交使用，[`drop_changes`] 供按块放弃。

use std::collections::{BTreeSet, HashMap};
use std::hash::Hash;
use std::ops::Range;

use crate::editing::edit::Change;
use crate::hash::fnv;

/// 单次 Myers 差分允许的最大差异行数（行）。
///
/// 中间不同的行数（删除的与新增的之和）超过该值时 Myers 放弃，改由 [`anchored`] 按唯一行切成
/// 更小的区段再差分。回溯需要记录每一步的状态，内存占用与该值的平方成正比：取 1000 时约占 4 MB。
const MAX_EDITS: usize = 1000;
/// 差分累计工作量的上限（步）。
///
/// 每处理一条对角线计 1 步，每次相等行的比较再计 1 步。行数很多、差异又很大时
/// （例如整篇重排的大文件），超过该上限 Myers 就放弃，避免格式化的时间耗在差分上。该值取自
/// 调参。[`anchored`] 切分阶段的各次 Myers 与锚点统计共用同样大小的总预算。
const MAX_WORK: usize = 20_000_000;

/// 两侧不同的一段：`a` 的行区间被替换为 `b` 的行区间（行号从 0 起，左闭右开）。
type Hunk = (Range<usize>, Range<usize>);

/// 一段改动：旧文本里 `old` 这几行换成了新文本里 `new` 这几行（行号从 0 起，左闭右开）。
///
/// 只有一侧为空时是纯粹的新增（`old` 为空）或删除（`new` 为空）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineHunk {
    /// 旧文本中的行区间（行号从 0 起，左闭右开）。
    pub old: Range<usize>,
    /// 新文本中的行区间（行号从 0 起，左闭右开）。
    pub new: Range<usize>,
}

/// 返回从 `old` 到 `new` 的各段改动，按位置从前往后排列。
///
/// 两段文本相同时结果为空。行按去掉换行符后的内容比较：换行符的写法不同（`\n`、`\r\n`、单独的
/// `\r`）不算改动，有无换行符不同仍算改动。差异太大、超出逐行差分的上限时，按两侧各只出现
/// 一次的行切成多个区段分别比较，只有切不开的区段才整段算作一处改动。
pub fn line_hunks(old: &str, new: &str) -> Vec<LineHunk> {
    line_hunks_with(old, new, false)
}

/// 返回从 `old` 到 `new` 的各段改动；`indent_heuristic` 为真时启用缩进启发式，将纯新增/纯删除
/// 滑动到更符合代码缩进结构的切分位置。
pub fn line_hunks_with(old: &str, new: &str, indent_heuristic: bool) -> Vec<LineHunk> {
    let (a, b) = (lines(old), lines(new));
    hunks_with(&a, &b, indent_heuristic)
        .into_iter()
        .map(|(old, new)| LineHunk { old, new })
        .collect()
}

/// 逐行比较 `a` 与 `b`，`indent_heuristic` 为真时在 Myers 之后执行改动组滑动与缩进启发式。
fn hunks_with(a: &[&str], b: &[&str], indent_heuristic: bool) -> Vec<Hunk> {
    let (ea, eb) = (eol_free(a), eol_free(b));
    let found = hunks(&ea, &eb);
    if indent_heuristic {
        compact::compact_hunks(&ea, &eb, &found)
    } else {
        found
    }
}

/// 返回一段改动的旧内容 `old` 和新内容 `new` 之间按词比较的结果：两侧各自改动了的字符区间
/// （按字符计，从 0 起，左闭右开，按位置排列，相邻的区间已合并）。
///
/// 词是连续的字母、数字和下划线（含汉字）、连续的空白，或者单个其他字符。只差空白的地方
/// 也算改动；差异太大、超出差分上限时，整段算作改动。
pub fn inline_changes(old: &str, new: &str) -> (Vec<Range<usize>>, Vec<Range<usize>>) {
    let (a, b) = (words(old), words(new));
    let (ia, ib) = intern(
        &a.iter().map(|w| word_key(w.0)).collect::<Vec<_>>(),
        &b.iter().map(|w| word_key(w.0)).collect::<Vec<_>>(),
    );
    let Some(hunks) = diff(&ia, &ib) else {
        let all = |text: &str| {
            let n = text.chars().count();
            (n > 0).then_some(0..n).into_iter().collect()
        };
        return (all(old), all(new));
    };
    let span = |words: &[(&str, usize, usize)], range: Range<usize>| {
        if range.is_empty() {
            return None;
        }
        let start = words.get(range.start).map(|w| w.1);
        let end = range
            .end
            .checked_sub(1)
            .and_then(|i| words.get(i))
            .map(|w| w.2);
        start.zip(end).map(|(s, e)| s..e)
    };
    let mut left: Vec<Range<usize>> = Vec::new();
    let mut right: Vec<Range<usize>> = Vec::new();
    for (ra, rb) in hunks {
        for (out, range) in [(&mut left, span(&a, ra)), (&mut right, span(&b, rb))] {
            let Some(range) = range else { continue };
            match out.last_mut() {
                Some(last) if last.end == range.start => last.end = range.end,
                _ => out.push(range),
            }
        }
    }
    (left, right)
}

/// 把文本切成词，每个词带着自己的字符区间（起点、终点）。
///
/// 连续的换行符单独成为一个词，不与前后的空白合并：行尾空白相同、只有换行符写法不同时，空白
/// 不因换行符而被标为改动。
fn words(text: &str) -> Vec<(&str, usize, usize)> {
    #[derive(PartialEq)]
    enum Class {
        Word,
        Break,
        Space,
        Other,
    }
    let class = |c: char| {
        if c.is_alphanumeric() || c == '_' {
            Class::Word
        } else if c == '\n' || c == '\r' {
            Class::Break
        } else if c.is_whitespace() {
            Class::Space
        } else {
            Class::Other
        }
    };
    let mut out = Vec::new();
    let mut chars = text.char_indices().enumerate().peekable();
    while let Some((n, (byte, c))) = chars.next() {
        let kind = class(c);
        let (mut end_n, mut end_byte) = (n + 1, byte + c.len_utf8());
        if kind != Class::Other {
            while let Some(&(m, (b, d))) = chars.peek() {
                if class(d) != kind {
                    break;
                }
                (end_n, end_byte) = (m + 1, b + d.len_utf8());
                chars.next();
            }
        }
        out.push((&text[byte..end_byte], n, end_n));
    }
    out
}

/// 返回按词比较时一个词的键：由换行符组成的词按换行的次数比较，不区分 `\n`、`\r\n` 和单独的
/// `\r`，与 [`line_hunks`] 的逐行比较一致；其他词按内容比较。
fn word_key(word: &str) -> (&str, usize) {
    if word.starts_with(['\n', '\r']) {
        ("", lines(word).len())
    } else {
        (word, 0)
    }
}

/// 逐行比较 `a` 和 `b`，返回不同的行区间（行号在 `a`、`b` 中的绝对位置），按位置从前往后排列。
///
/// 先去掉首尾相同的行再差分。差异太大时按唯一行切分后再差分，切不开的区段整段算作一处。
fn hunks<T: Hash + Eq>(a: &[T], b: &[T]) -> Vec<Hunk> {
    let prefix = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let suffix = a[prefix..]
        .iter()
        .rev()
        .zip(b[prefix..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let (a_mid, b_mid) = (&a[prefix..a.len() - suffix], &b[prefix..b.len() - suffix]);
    if a_mid.is_empty() && b_mid.is_empty() {
        return Vec::new();
    }
    let (ia, ib) = intern(a_mid, b_mid);
    diff(&ia, &ib)
        .unwrap_or_else(|| anchored(&ia, &ib))
        .into_iter()
        .map(|(ra, rb)| {
            (
                ra.start + prefix..ra.end + prefix,
                rb.start + prefix..rb.end + prefix,
            )
        })
        .collect()
}

/// 返回把 `old` 改成 `new` 的逐行修改，按位置从后往前排列。
///
/// 两段文本相同时结果为空。从后往前排列使 [`crate::editing::edit::Transaction`] 依次应用时，
/// 靠前的位置不受靠后的修改影响。
pub fn line_changes(old: &str, new: &str) -> Vec<Change> {
    let (a, b) = (lines(old), lines(new));
    let mut changes = Vec::new();
    let mut line = 0;
    let mut start = 0;
    for (ra, rb) in hunks(&a, &b) {
        start += a[line..ra.start]
            .iter()
            .map(|l| l.chars().count())
            .sum::<usize>();
        let removed = a[ra.clone()].concat();
        let removed_chars = removed.chars().count();
        changes.push(Change {
            start,
            removed,
            inserted: b[rb].concat(),
        });
        start += removed_chars;
        line = ra.end;
    }

    changes.reverse();
    changes
}

/// 返回 `positions` 中每个位置在应用 `changes`（[`line_changes`] 的结果）之后的位置。
///
/// 返回值与 `positions` 一一对应。位于未修改行的位置按之前增减的字符数平移；位于被修改行的
/// 位置先按去掉空白后相同的行对应，再按之前的非空白字符个数定位：格式化几乎只改动空白，光标
/// 因此仍停在同一个词的同一处。落在同一段改动内的多个位置（选区两端、窗口首行）共用一次计算。
///
/// # Panics
///
/// `changes` 中某一处的 `start` 加上 `removed` 的字符数超出 `usize` 的范围时 panic。
pub fn map_positions(changes: &[Change], positions: &[usize]) -> Vec<usize> {
    let mut mapped: Vec<Option<usize>> = vec![None; positions.len()];
    let mut delta = 0isize;

    for change in changes.iter().rev() {
        let removed = change.removed.chars().count();
        let end = change.start + removed;
        let mut alignment = None;
        for (pos, out) in positions.iter().zip(&mut mapped) {
            if out.is_some() || *pos >= end {
                continue;
            }
            *out = Some(if *pos < change.start {
                pos.saturating_add_signed(delta)
            } else {
                let alignment = alignment
                    .get_or_insert_with(|| Alignment::new(&change.removed, &change.inserted));
                change.start.saturating_add_signed(delta) + alignment.map(pos - change.start)
            });
        }
        delta += change.inserted.chars().count() as isize - removed as isize;
    }

    positions
        .iter()
        .zip(mapped)
        .map(|(pos, out)| out.unwrap_or_else(|| pos.saturating_add_signed(delta)))
        .collect()
}

/// 一段改动内新旧两侧的对应关系：去掉空白后相同的行一一对应，不同的行合成小段整体对应。
struct Alignment<'a> {
    /// 旧文本的各行，含换行符。
    old: Vec<&'a str>,
    /// 新文本的各行，含换行符。
    new: Vec<&'a str>,
    /// 新旧两侧不同的行区间。
    ///
    /// 末尾补一个空区间，使最后一个区间之后的相同行与前面的相同行走同一套处理逻辑。
    hunks: Vec<Hunk>,
}

impl<'a> Alignment<'a> {
    fn new(old: &'a str, new: &'a str) -> Self {
        let (old, new) = (lines(old), lines(new));
        // 只比较去掉空白后的内容，并用其 64 位 FNV-1a 哈希代替字符串：整篇重排时这一段可能是
        // 整个文件，用哈希可避免为每行分配字符串。哈希碰撞的后果只是光标位置略有偏差。
        let squash = |lines: &[&str]| -> Vec<u64> {
            lines
                .iter()
                .map(|l| fnv(l.bytes().filter(|b| !b.is_ascii_whitespace())))
                .collect()
        };
        let mut hunks = diff(&squash(&old), &squash(&new))
            .unwrap_or_else(|| vec![(0..old.len(), 0..new.len())]);
        hunks.push((old.len()..old.len(), new.len()..new.len()));
        Alignment { old, new, hunks }
    }

    /// 返回旧侧第 `offset` 个字符在新侧对应的位置（字符偏移，相对本段开头）。
    fn map(&self, offset: usize) -> usize {
        let (a, b) = (&self.old, &self.new);
        let chars = |lines: &[&str]| lines.iter().map(|l| l.chars().count()).sum::<usize>();
        let (mut ai, mut bi) = (0, 0);
        let (mut a_off, mut b_off) = (0, 0);
        for (ra, rb) in &self.hunks {
            for (old_line, new_line) in a[ai..ra.start].iter().zip(&b[bi..rb.start]) {
                let len = old_line.chars().count();
                if offset < a_off + len {
                    return b_off + by_content(old_line.chars(), new_line.chars(), offset - a_off);
                }
                a_off += len;
                b_off += new_line.chars().count();
            }

            let (old_part, new_part) = (&a[ra.clone()], &b[rb.clone()]);
            let len = chars(old_part);
            if offset < a_off + len {
                let (old, new) = (old_part.iter(), new_part.iter());
                let (old, new) = (old.flat_map(|l| l.chars()), new.flat_map(|l| l.chars()));
                return b_off + by_content(old, new, offset - a_off);
            }
            a_off += len;
            b_off += chars(new_part);
            (ai, bi) = (ra.end, rb.end);
        }

        b_off
    }
}

/// 返回 `old` 中第 `offset` 个字符在 `new` 中的对应位置，按该位置之前的非空白字符个数对应。
///
/// 紧邻字符的位置跟随该字符：位于词尾、行尾时停在对应字符之后，位于字符之前时停在对应字符
/// 之前。两侧都是空白时，同一行内的位置停在前一个字符之后；空行上的位置从上一个字符之后数过
/// 同样多个换行，目标行有字符时停在该字符之前，是空行时停在行首。
///
/// 两侧都按字符逐个读取，不收集成数组，因为一段改动可能是整个文件。
fn by_content(
    old: impl IntoIterator<Item = char>,
    new: impl IntoIterator<Item = char>,
    offset: usize,
) -> usize {
    let mut old = old.into_iter();
    // `offset` 之前的非空白字符数，最后一个非空白字符之后的换行数（`\r\n` 计为一个）。
    let (mut count, mut breaks) = (0, 0);
    let (mut any, mut after_word, mut cr) = (false, false, false);
    for c in old.by_ref().take(offset) {
        after_word = !c.is_whitespace();
        match c {
            '\n' => {
                breaks += 1;
                cr = false;
            }
            c if c.is_whitespace() => {
                breaks += usize::from(cr);
                cr = c == '\r';
            }
            _ => {
                (count, breaks, any, cr) = (count + 1, 0, true, false);
            }
        }
    }
    breaks += usize::from(cr);
    let before_word = old.next().is_some_and(|c| !c.is_whitespace());

    let mut new = new.into_iter().peekable();
    let (mut i, mut seen) = (0, 0);
    // 读过的最后两个字符：`new` 的非空白字符不够时，停在末尾的换行符之前。
    let mut tail = ['\0'; 2];
    while seen < count {
        let Some(c) = new.next() else {
            return match tail {
                ['\r', '\n'] => i - 2,
                [_, '\n' | '\r'] => i - 1,
                _ => i,
            };
        };
        seen += usize::from(!c.is_whitespace());
        i += 1;
        tail = [tail[1], c];
    }
    if after_word || (!before_word && any && breaks == 0) {
        return i;
    }
    if before_word {
        while new.peek().is_some_and(|c| c.is_whitespace()) {
            new.next();
            i += 1;
        }
        return i;
    }

    let mut remaining = breaks;
    while remaining > 0 {
        match new.peek() {
            None => break,
            Some('\r') => {
                new.next();
                i += 1;
                if new.next_if_eq(&'\n').is_some() {
                    i += 1;
                }
                remaining -= 1;
            }
            Some('\n') => {
                new.next();
                i += 1;
                remaining -= 1;
            }
            Some(c) if c.is_whitespace() => {
                new.next();
                i += 1;
            }
            // 新文本中的空行比旧文本少：停在下一个非空白字符之前。
            Some(_) => return i,
        }
    }
    let line_start = i;
    while new
        .peek()
        .is_some_and(|c| c.is_whitespace() && !matches!(c, '\n' | '\r'))
    {
        new.next();
        i += 1;
    }
    if new.peek().is_some_and(|c| !c.is_whitespace()) {
        i
    } else {
        line_start
    }
}

/// 按内容返回一段改动的键：包含同样几行（都带换行符）的旧侧和新侧得到相同的键。
///
/// 重新比较以后行号会变，内容不变的改动仍然可以认出。行按 [`line_hunks`] 的规则比较，换行符的
/// 写法不同不影响键：差异视图里的文本与提交时读取的磁盘文件换行符写法可能不同，两处算出的键
/// 仍然一致。键不写入磁盘，只在同一个进程内比较。
pub fn hunk_key<'a>(
    old: impl IntoIterator<Item = &'a str>,
    new: impl IntoIterator<Item = &'a str>,
) -> u64 {
    use std::hash::{DefaultHasher, Hasher};
    // 每行写入内容和是否换行，后者同时分隔相邻的行：「ab」与「a」「b」两行得到不同的键。
    fn write(hasher: &mut DefaultHasher, line: &str) {
        let (content, broken) = eol_free(&[line])[0];
        hasher.write(content.as_bytes());
        hasher.write_u8(u8::from(broken));
    }
    let mut hasher = DefaultHasher::new();
    for line in old {
        write(&mut hasher, line);
    }
    // 分开两侧：「a」换成「」和「」换成「a」不能视为同一处改动。
    hasher.write_u8(0xff);
    for line in new {
        write(&mut hasher, line);
    }
    hasher.finish()
}

/// 一段改动中不应用的行：行号相对这段改动的开头（从 0 起）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LineSet {
    /// 保留的旧行，即不删除的行。
    pub old: BTreeSet<usize>,
    /// 不加入的新行。
    pub new: BTreeSet<usize>,
}

/// [`pick_changes`] 对一段改动的处理方式。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pick {
    /// 应用整段改动。
    Apply,
    /// 不应用这段改动。
    Skip,
    /// 除 [`LineSet`] 中的行以外都应用。
    Lines(LineSet),
}

/// 返回从 `old` 出发、按 `pick` 应用 `new` 相对它的各段改动之后得到的文本。
///
/// `pick` 的参数是这段改动的 [`hunk_key`] 和它在 `old` 里的行区间。改动的划分与 [`line_hunks`]
/// 相同，只差换行符写法的行不算改动，取 `old` 中的写法。全部不应用时结果是 `old`；全部应用时
/// 除这类行的换行符外与 `new` 相同。按行应用时，保留的旧行排在加入的新行之前。
pub fn pick_changes(
    old: &str,
    new: &str,
    indent_heuristic: bool,
    pick: impl Fn(u64, Range<usize>) -> Pick,
) -> String {
    rebuild(old, new, false, indent_heuristic, |key, o, _| pick(key, o))
}

/// 返回从 `new` 出发、撤去 `pick` 所选的那部分改动之后得到的文本：`pick` 的含义与
/// [`pick_changes`] 相同，结果是 `old` 加上没有选的改动。
///
/// 没有改动的行取 `new` 中的写法，换行符写法不同的行保持原样。
pub fn drop_changes(
    old: &str,
    new: &str,
    indent_heuristic: bool,
    pick: impl Fn(u64, Range<usize>) -> Pick,
) -> String {
    rebuild(old, new, true, indent_heuristic, |key, o, n| {
        match pick(key, o.clone()) {
            Pick::Apply => Pick::Skip,
            Pick::Skip => Pick::Apply,
            // 只撤去选中的行：选中删除的旧行恢复，没有选中的新行留下。
            Pick::Lines(skipped) => Pick::Lines(LineSet {
                old: (0..o.len()).filter(|i| !skipped.old.contains(i)).collect(),
                new: (0..n.len()).filter(|i| !skipped.new.contains(i)).collect(),
            }),
        }
    })
}

/// 按 `pick`（参数是改动的键和两侧的行区间）逐段应用 `new` 相对 `old` 的改动；没有改动的行
/// 在 `keep_new` 为真时取 `new` 中的写法，否则取 `old` 中的。
fn rebuild(
    old: &str,
    new: &str,
    keep_new: bool,
    indent_heuristic: bool,
    pick: impl Fn(u64, Range<usize>, Range<usize>) -> Pick,
) -> String {
    let (a, b) = (lines(old), lines(new));
    let mut out = String::with_capacity(new.len().max(old.len()));
    let same = |out: &mut String, o: Range<usize>, n: Range<usize>| {
        let lines = if keep_new { &b[n] } else { &a[o] };
        lines.iter().for_each(|line| out.push_str(line));
    };
    let (mut at, mut bt) = (0, 0);
    for (o, n) in hunks_with(&a, &b, indent_heuristic) {
        same(&mut out, at..o.start, bt..n.start);
        let key = hunk_key(a[o.clone()].iter().copied(), b[n.clone()].iter().copied());
        match pick(key, o.clone(), n.clone()) {
            Pick::Apply => b[n.clone()].iter().for_each(|line| out.push_str(line)),
            Pick::Skip => a[o.clone()].iter().for_each(|line| out.push_str(line)),
            Pick::Lines(skipped) => {
                let kept = (a[o.clone()].iter().enumerate())
                    .filter(|(i, _)| skipped.old.contains(i))
                    .map(|(_, line)| *line);
                let added = (b[n.clone()].iter().enumerate())
                    .filter(|(i, _)| !skipped.new.contains(i))
                    .map(|(_, line)| *line);
                for line in kept.chain(added) {
                    // 文件末尾没有换行符的旧行后面接上新行时，两行不能连在一起。
                    if !out.is_empty() && !out.ends_with(['\n', '\r']) {
                        // 新行自身没有换行符时沿用全文的换行符。
                        let sample = if line.ends_with(['\n', '\r']) {
                            line
                        } else {
                            new
                        };
                        out.push_str(crate::LineEnding::detect_str(sample).as_str());
                    }
                    out.push_str(line);
                }
            }
        }
        (at, bt) = (o.end, n.end);
    }
    same(&mut out, at..a.len(), bt..b.len());
    out
}

/// 返回逐行比较用的各行：去掉换行符，并记下这一行有没有换行符。
///
/// 换行符的写法由平台和 `core.autocrlf` 等设置决定，同一份内容在提交里和工作区里可能分别是
/// `\n` 和 `\r\n`，不作为改动；文件末尾有无换行符是内容的一部分，仍然区分。
fn eol_free<'a>(lines: &[&'a str]) -> Vec<(&'a str, bool)> {
    lines
        .iter()
        .map(
            |line| match line.strip_suffix('\n').or_else(|| line.strip_suffix('\r')) {
                Some(rest) => (rest.strip_suffix('\r').unwrap_or(rest), true),
                None => (*line, false),
            },
        )
        .collect()
}

/// 按行切分文本，每行保留自己的换行符（`\n`、`\r\n` 或单独的 `\r`）。
///
/// 最后一行没有换行符时也算一行，以换行符结尾时不多出一个空行；行号与 [`line_hunks`] 一致。
/// 返回的每行内容包含自己的换行符，需要不含换行符的行时由调用方去掉。
pub fn lines(text: &str) -> Vec<&str> {
    let bytes = text.as_bytes();
    let mut lines = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i < bytes.len() {
        let end = match bytes[i] {
            b'\n' => i + 1,
            b'\r' if bytes.get(i + 1) == Some(&b'\n') => i + 2,
            b'\r' => i + 1,
            _ => {
                i += 1;
                continue;
            }
        };
        lines.push(&text[start..end]);
        start = end;
        i = end;
    }
    if start < text.len() {
        lines.push(&text[start..]);
    }
    lines
}

/// 把两侧的条目替换为编号，内容相同的条目编号相同，后续比较只需比较整数。
fn intern<T: Hash + Eq>(a: &[T], b: &[T]) -> (Vec<u32>, Vec<u32>) {
    let mut ids: HashMap<&T, u32> = HashMap::new();
    let mut id = |line| {
        let next = ids.len() as u32;
        *ids.entry(line).or_insert(next)
    };
    let ia = a.iter().map(&mut id).collect();
    let ib = b.iter().map(&mut id).collect();
    (ia, ib)
}

/// 用 Myers 差分算法求 `a` 与 `b` 不同的区间，按位置从前往后排列。
///
/// 差异行数超过 [`MAX_EDITS`] 或工作量超过 [`MAX_WORK`] 时返回 `None`。
fn diff<T: PartialEq>(a: &[T], b: &[T]) -> Option<Vec<Hunk>> {
    myers(a, b, MAX_WORK, &mut 0)
}

/// 在 Myers 差分放弃之后，按两侧各只出现一次的行把 `a` 与 `b` 切成多个区段，分别求不同的区间，
/// 按位置从前往后排列。
///
/// 先取这些唯一行里位置依次递增的最长一列作锚点，锚点之间的区段各自去掉首尾相同的行（锚点
/// 因此向两侧延伸到相邻的相同行），再交给 Myers。仍然放不进 Myers 的区段在区段内重新统计唯一行
/// 继续切分，区段内没有锚点时整段算作一处改动。用显式的栈代替递归，栈深不受输入影响。
///
/// 每次切分至少去掉一个锚点，区段严格变小。锚点统计的步数（两侧行数之和）与区段内 Myers 的工作量
/// 合计不超过 [`MAX_WORK`]，用完之后剩余区段不再细分而是整段替换，所以病态输入也能很快结束。
/// 内存只有统计用的哈希表，Myers 的回溯记录仍受 [`MAX_EDITS`] 限制。
fn anchored<T: Hash + Eq>(a: &[T], b: &[T]) -> Vec<Hunk> {
    let mut budget = MAX_WORK;
    let mut found: Vec<Hunk> = Vec::new();
    // 栈顶是最靠前的区段。第三项表示该区段是否已经交给 Myers 试过，整体的第一次已经失败过。
    let mut pending = vec![(0..a.len(), 0..b.len(), true)];
    while let Some((ra, rb, tried)) = pending.pop() {
        let prefix = a[ra.clone()]
            .iter()
            .zip(&b[rb.clone()])
            .take_while(|(x, y)| x == y)
            .count();
        let suffix = a[ra.start + prefix..ra.end]
            .iter()
            .rev()
            .zip(b[rb.start + prefix..rb.end].iter().rev())
            .take_while(|(x, y)| x == y)
            .count();
        let ra = ra.start + prefix..ra.end - suffix;
        let rb = rb.start + prefix..rb.end - suffix;
        if ra.is_empty() && rb.is_empty() {
            continue;
        }
        if ra.is_empty() || rb.is_empty() || budget == 0 {
            push_hunk(&mut found, ra, rb);
            continue;
        }
        if !tried {
            let mut work = 0;
            let result = myers(&a[ra.clone()], &b[rb.clone()], budget, &mut work);
            budget = budget.saturating_sub(work);
            if let Some(hunks) = result {
                for (x, y) in hunks {
                    push_hunk(
                        &mut found,
                        x.start + ra.start..x.end + ra.start,
                        y.start + rb.start..y.end + rb.start,
                    );
                }
                continue;
            }
        }
        budget = budget.saturating_sub(ra.len() + rb.len());
        let anchors = unique_anchors(&a[ra.clone()], &b[rb.clone()]);
        if anchors.is_empty() {
            push_hunk(&mut found, ra, rb);
            continue;
        }
        let (mut x, mut y) = (ra.start, rb.start);
        let mut gaps = Vec::with_capacity(anchors.len() + 1);
        for (i, j) in anchors {
            let (i, j) = (i + ra.start, j + rb.start);
            gaps.push((x..i, y..j, false));
            (x, y) = (i + 1, j + 1);
        }
        gaps.push((x..ra.end, y..rb.end, false));
        pending.extend(gaps.into_iter().rev());
    }
    found
}

/// 追加一处改动，与上一处紧挨着时合并。
fn push_hunk(found: &mut Vec<Hunk>, ra: Range<usize>, rb: Range<usize>) {
    match found.last_mut() {
        Some((last_a, last_b)) if last_a.end == ra.start && last_b.end == rb.start => {
            last_a.end = ra.end;
            last_b.end = rb.end;
        }
        _ => found.push((ra, rb)),
    }
}

/// 返回 `a` 与 `b` 里各只出现一次的相同行的位置对（`a` 中的位置，`b` 中的位置），
/// 按位置从前往后排列，且两侧的位置都严格递增。
///
/// 在这些位置对里用耐心排序求最长的递增子序列，耗时与行数乘对数成正比。
fn unique_anchors<T: Hash + Eq>(a: &[T], b: &[T]) -> Vec<(usize, usize)> {
    // 值为 `(a 中出现的次数，b 中出现的次数，b 中的位置)`，只有两侧各出现一次的行才会被用到。
    let mut seen: HashMap<&T, (u32, u32, usize)> = HashMap::new();
    for line in a {
        seen.entry(line).or_default().0 += 1;
    }
    for (j, line) in b.iter().enumerate() {
        if let Some(entry) = seen.get_mut(line) {
            entry.1 += 1;
            entry.2 = j;
        }
    }
    let pairs: Vec<(usize, usize)> = a
        .iter()
        .enumerate()
        .filter_map(|(i, line)| {
            let (in_a, in_b, j) = seen[line];
            (in_a == 1 && in_b == 1).then_some((i, j))
        })
        .collect();

    // `tails[len - 1]` 是长度为 `len` 的递增子序列里，结尾的 `b` 位置最小者在 `pairs` 中的下标。
    let mut tails: Vec<usize> = Vec::new();
    let mut previous: Vec<Option<usize>> = Vec::with_capacity(pairs.len());
    for (n, &(_, j)) in pairs.iter().enumerate() {
        let len = tails.partition_point(|&t| pairs[t].1 < j);
        previous.push(len.checked_sub(1).map(|l| tails[l]));
        if len == tails.len() {
            tails.push(n);
        } else {
            tails[len] = n;
        }
    }
    let mut chain = Vec::with_capacity(tails.len());
    let mut at = tails.last().copied();
    while let Some(n) = at {
        chain.push(pairs[n]);
        at = previous[n];
    }
    chain.reverse();
    chain
}

/// 用 Myers 差分算法求 `a` 与 `b` 不同的区间，按位置从前往后排列。
///
/// 差异行数超过 [`MAX_EDITS`] 或本次工作量超过 `max_work` 时返回 `None`。本次实际的工作量
/// 累加到 `spent`，无论成功与否。
fn myers<T: PartialEq>(a: &[T], b: &[T], max_work: usize, spent: &mut usize) -> Option<Vec<Hunk>> {
    let (n, m) = (a.len() as isize, b.len() as isize);
    let limit = (a.len() + b.len()).min(MAX_EDITS) as isize;
    let offset = limit + 1;
    let mut v = vec![0isize; 2 * limit as usize + 3];
    // 依次保存第 `d` 步之后各对角线 `k`（-d 至 d）的终点 `x`，第 `d` 步的数据从下标 `d²` 开始。
    let mut trace: Vec<i32> = Vec::new();
    let mut work = 0;
    let mut found = None;

    for d in 0..=limit {
        for k in (-d..=d).step_by(2) {
            let index = (k + offset) as usize;
            let down = k == -d || (k != d && v[index - 1] < v[index + 1]);
            let start = if down { v[index + 1] } else { v[index - 1] + 1 };
            let (mut x, mut y) = (start, start - k);
            while x < n && y < m && a[x as usize] == b[y as usize] {
                x += 1;
                y += 1;
            }
            work += (x - start) as usize + 1;
            v[index] = x;
            if x >= n && y >= m {
                found = Some(d);
            }
        }
        trace.extend((-d..=d).map(|k| v[(k + offset) as usize] as i32));
        if found.is_some() {
            break;
        }
        if work > max_work {
            *spent += work;
            return None;
        }
    }
    *spent += work;
    let edits = found?;

    // 从终点回溯，每一步对应删除 `a` 的一行或插入 `b` 的一行。
    let mut steps = Vec::with_capacity(edits as usize);
    let (mut x, mut y) = (n, m);
    for d in (1..=edits).rev() {
        let previous = |k: isize| trace[((d - 1) * (d - 1) + k + d - 1) as usize] as isize;
        let k = x - y;
        let down = k == -d || (k != d && previous(k - 1) < previous(k + 1));
        let prev_k = if down { k + 1 } else { k - 1 };
        let prev_x = previous(prev_k);
        let prev_y = prev_x - prev_k;
        steps.push((prev_x as usize, prev_y as usize, down));
        (x, y) = (prev_x, prev_y);
    }

    let mut hunks: Vec<Hunk> = Vec::new();
    for (x, y, insert) in steps.into_iter().rev() {
        let (end_a, end_b) = if insert { (x, y + 1) } else { (x + 1, y) };
        match hunks.last_mut() {
            Some((ra, rb)) if ra.end == x && rb.end == y => {
                ra.end = end_a;
                rb.end = end_b;
            }
            _ => hunks.push((x..end_a, y..end_b)),
        }
    }
    Some(hunks)
}

mod compact;
mod staging;

pub use staging::{StageLine, drop_hunk, stage, staged_picks, take_hunk, unstage};

#[cfg(test)]
mod tests;
