//! 自动换行：各行的断行位置、显示行与文本位置的换算、按显示行上下移动，以及行首、行尾命令。

use super::*;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use winc_core::text::{CellRule, Gaps, MAX_CONTROL_CELLS, RowX, SUB};

use crate::LargeText;
use crate::document::content::Content;

/// 读取第 `line` 行最多 `limit` 个字符所需的文本（`limit == usize::MAX` 时读整行），
/// 避免在 `LargeText` 上为只需要前缀的操作把数 MB 超长行整行读入内存。
fn bounded_line<'a>(text: &'a impl Lines, line: usize, limit: usize) -> winc_core::Line<'a> {
    if limit == usize::MAX {
        text.line_content(line)
    } else {
        text.line_prefix(line, limit.saturating_mul(4))
    }
}

/// 返回第 `line` 行按 `width` 个显示列断开的结果，各字符之前另有虚拟宽度 `gaps`。
///
/// 只处理开头 `limit` 个字符（见 [`Document::wrap_limit`]）。
pub(crate) fn line_breaks(
    text: &impl Lines,
    line: usize,
    (width, rule): (usize, CellRule),
    limit: usize,
    gaps: Gaps<'_>,
) -> Breaks {
    let content = bounded_line(text, line, limit);
    let slice = content.slice();
    if !gaps.is_empty() {
        let chars: Vec<char> = slice.chars().take(limit).collect();
        return wrap::breaks_gapped(&chars, width, rule, gaps);
    }
    breaks_of(slice.len_chars(), || slice.chars(), width, rule, limit)
}

/// 返回一行文字按 `width` 个显示列断开的结果：`chars` 每次调用都从行首起依次给出该行的字符，
/// `len` 是字符数的上界。
///
/// 只处理开头 `limit` 个字符。
pub(super) fn breaks_of<I: Iterator<Item = char>>(
    len: usize,
    chars: impl Fn() -> I,
    width: usize,
    rule: CellRule,
    limit: usize,
) -> Breaks {
    // 先做粗略估计：按单个字符的最大宽度估算仍可容纳的行无需逐字符测量。
    let room = width.max(1).saturating_mul(SUB);
    if len.saturating_mul(rule.max_step_units()) <= room {
        return Breaks::default();
    }
    // 该上界偏保守（Tab 宽度越大，越容易判为不可容纳），而多数行实际可以容纳：因此遍历时累计
    // 宽度，确认不可容纳时才取出字符精确计算，避免为同一行建立两次字符表。
    let mut units = 0;
    let mut behind = winc_core::text::Behind::default();
    let fits = chars().take(limit).all(|c| {
        units += behind.units(c, units, rule);
        units <= room
    });
    if fits {
        return Breaks::default();
    }
    let chars: Vec<char> = chars().take(limit).collect();
    wrap::breaks(&chars, width, rule)
}

/// 返回第 `line` 行按 `width` 个显示列断开的结果，以及参与断行的字符数（字符）；各字符之前另有
/// 虚拟宽度 `gaps`。
pub(super) fn measure_line(
    text: &impl Lines,
    line: usize,
    (width, rule): (usize, CellRule),
    limit: usize,
    gaps: Gaps<'_>,
) -> (Breaks, usize) {
    let len = bounded_line(text, line, limit).slice().len_chars();
    let breaks = line_breaks(text, line, (width, rule), limit, gaps);
    (breaks, len.min(limit))
}

/// 返回 `lines` 范围内（超出末尾的部分忽略）各行的断行结果：被断成多段的行各自额外占用的显示行数，
/// 以及长行的行内断点索引。
///
/// 按顺序遍历各行：逐行按行号定位的开销与行数成正比，10 万行约 20 ms。
/// 每行最多取 `limits` 给出的字符数，与 [`line_breaks`] 处理的字符相同；不设上限
/// （`usize::MAX`，整行断开）的行为长行建立行内索引。
pub(crate) fn wrapped_lines(
    text: &impl Lines,
    lines: std::ops::Range<usize>,
    width: usize,
    rule: CellRule,
    limits: Limits<'_>,
) -> WrapRows {
    wrapped_lines_with(text, lines, width, rule, limits, false, None)
}

fn wrapped_lines_with(
    text: &impl Lines,
    lines: std::ops::Range<usize>,
    width: usize,
    rule: CellRule,
    limits: Limits<'_>,
    index_truncated: bool,
    cancel: Option<&AtomicBool>,
) -> WrapRows {
    let mut rows = WrapRows::default();
    if lines.start >= text.line_count() {
        return rows;
    }
    text.visit_lines(lines.start, limits.cap(), |line, _, content| {
        if line >= lines.end || cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return ControlFlow::Break(());
        }
        let limit = limits.of(line);
        let gaps = limits.gaps(line);
        // 普通字符占的显示列数不超过它的 UTF-8 字节数（Tab 与按标签显示的控制字符除外），
        // 按上界可容纳的行无需逐字符测量。
        let tabs = content.bytes().filter(|&b| b == b'\t').count();
        let control_extra = if rule.controls {
            // C0/DEL（1 字节）最多多占 `MAX_CONTROL_CELLS - 1` 列，C1（首字节 0xC2，2 字节）
            // 最多多占 1 列，统一按 `MAX_CONTROL_CELLS - 1` 计上界。
            let controls = content
                .bytes()
                .filter(|&b| (b < 0x20 && b != b'\t') || b == 0x7f || b == 0xc2)
                .count();
            controls * (MAX_CONTROL_CELLS - 1)
        } else {
            0
        };
        let cells = content.len()
            + tabs * rule.tab_width.saturating_sub(1)
            + control_extra
            + gaps.before(usize::MAX);
        if cells <= width {
            return ControlFlow::Continue(());
        }
        // 有内联提示的行不超过 `MAX_LINE_CHARS` 个字符，按整行的字符表断开。
        if !gaps.is_empty() {
            let chars: Vec<char> = content.chars().take(limit).collect();
            let count = wrap::breaks_gapped(&chars, width, rule, gaps).rows();
            if count > 1 {
                rows.extra.push((line, count - 1));
            }
            return ControlFlow::Continue(());
        }
        // 只统计段数并记录行内索引需要的断点，不为整行建立字符表和全部断点。
        let whole = limit == usize::MAX;
        let text = match whole {
            true => content,
            false => {
                (content.char_indices().nth(limit)).map_or(content, |(end, _)| &content[..end])
            }
        };
        let truncated = !whole && text.len() < content.len();
        let record_long = whole || (index_truncated && truncated);
        let (mut count, mut stops) = (1, Vec::new());
        let indent = wrap::each_break(text, width, rule, |start| {
            if record_long && count % ROW_STRIDE == 0 {
                stops.push(start);
            }
            count += 1;
        });
        if count > 1 {
            rows.extra.push((line, count - 1));
        }
        if (whole && count > ROW_STRIDE) || (index_truncated && truncated && count > 1) {
            rows.long.push(LongRows {
                line,
                len: text.chars().count(),
                indent,
                stops,
            });
        }
        ControlFlow::Continue(())
    });
    rows
}

/// 后台断行的设置：结果只在文档仍按同一设置换行、版本与布局计数也未变时采用。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WrapKey {
    /// 断行宽度（显示列）。
    width: usize,
    /// 列宽计算规则。
    rule: CellRule,
    /// 开始计算时的文档版本号。
    revision: u64,
    /// 开始计算时的断行布局计数（见 [`Document::wrap_epoch`]）。
    epoch: u64,
}

/// 后台断行取消令牌：被替换或文档关闭时自动通知后台任务尽快中止。
pub(crate) struct WrapCancel(Arc<AtomicBool>);

impl Drop for WrapCancel {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// 全局串行锁：同一时刻最多运行一个后台断行任务，避免多文件/分栏同时打满 CPU。
static WRAP_RUN: Mutex<()> = Mutex::new(());

/// 后台断行的只读文本来源：大文件复用文件句柄，大行数 `Rope` 复用 O(1) 克隆的持久化树。
enum WrapSource {
    Large(LargeText),
    Rope {
        rope: ropey::Rope,
        limit: usize,
        whole: WholeLines,
        inlays: Inlays,
    },
}

impl WrapSource {
    fn split_bounds(&self, threads: usize) -> Vec<usize> {
        match self {
            Self::Large(text) => split_bounds(text, threads),
            Self::Rope { rope, .. } => split_bounds(rope, threads),
        }
    }

    fn wrap_range(
        &self,
        range: std::ops::Range<usize>,
        width: usize,
        rule: CellRule,
        cancel: &AtomicBool,
    ) -> WrapRows {
        match self {
            Self::Large(text) => {
                wrapped_lines_with(text, range, width, rule, WHOLE, false, Some(cancel))
            }
            Self::Rope {
                rope,
                limit,
                whole,
                inlays,
            } => {
                let limits = Limits {
                    base: *limit,
                    whole: Some(whole),
                    inlays: Some(inlays),
                };
                wrapped_lines_with(rope, range, width, rule, limits, false, Some(cancel))
            }
        }
    }
}

/// 按字符位置把 `text` 切成若干连续的行范围边界，使各份文字量相近。
fn split_bounds(text: &impl Lines, threads: usize) -> Vec<usize> {
    let lines = text.line_count();
    // 份数多于线程数，线程完成一份后再取下一份：性能核与能效核速度不同，
    // 每个线程只分配一份时总耗时取决于最慢的核心。
    let parts = (threads * WRAP_JOB_SHARES).min(lines.div_ceil(WRAP_JOB_LINES).max(1));
    // 按字符位置等分，使各段的文字量相近：超长行可达数 MB，按行数等分会使各段相差悬殊。
    let total = text.end_pos();
    let mut bounds: Vec<usize> = (0..parts)
        .map(|k| text.line_of(total / parts * k))
        .collect();
    bounds[0] = 0;
    bounds.push(lines);
    bounds.dedup();
    bounds
}

/// 后台断行任务：在后台把全文逐行断开（[`WrapJob::run`]），完成后交给
/// [`Document::finish_wrap`]。
pub struct WrapJob {
    /// 只读文本快照，后台读取不影响界面上的编辑。
    source: WrapSource,
    key: WrapKey,
    cancel: Arc<AtomicBool>,
}

/// [`WrapJob`] 的结果。
pub struct WrapResult {
    key: WrapKey,
    rows: WrapRows,
    cancelled: bool,
}

/// [`Document::finish_wrap`] 的采用结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FinishWrap {
    /// 任务已取消或设置/版本已过时，未采用。
    Ignored,
    /// 已安装到当前前台窗格。
    Live,
    /// 已安装到后台停靠的窗格（分栏显示同一文档时）。
    Parked,
}

impl WrapJob {
    /// 把全文分成若干份并行断行，返回各行的断行结果；若中途被取消则返回已取消标记。
    ///
    /// 全局串行执行且线程数限制在 `(cores / 2).clamp(1, 4)`，避免多文件同时打满整机 CPU。
    pub fn run(self) -> WrapResult {
        let cancelled = || WrapResult {
            key: self.key,
            rows: WrapRows::default(),
            cancelled: true,
        };
        if self.cancel.load(Ordering::Relaxed) {
            return cancelled();
        }
        let _run_guard = WRAP_RUN.lock().unwrap_or_else(PoisonError::into_inner);
        if self.cancel.load(Ordering::Relaxed) {
            return cancelled();
        }
        let WrapKey { width, rule, .. } = self.key;
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
        let threads = (cores / 2).clamp(1, 4);
        let bounds = self.source.split_bounds(threads);
        let count = bounds.len() - 1;
        let source = Arc::new(self.source);
        let cancel = Arc::clone(&self.cancel);
        let pieces = crate::background::split(count, threads, move |i| {
            if cancel.load(Ordering::Relaxed) {
                return WrapRows::default();
            }
            let range = bounds[i]..bounds[i + 1];
            source.wrap_range(range, width, rule, &cancel)
        });
        if self.cancel.load(Ordering::Relaxed) {
            return cancelled();
        }
        let mut rows = WrapRows::default();
        for piece in pieces {
            rows.extra.extend(piece.extra);
            rows.long.extend(piece.long);
        }
        WrapResult {
            key: self.key,
            rows,
            cancelled: false,
        }
    }
}

/// 大文件换行时各行都按整行断开。
const WHOLE: Limits<'static> = Limits {
    base: usize::MAX,
    whole: None,
    inlays: None,
};

/// `Rope` 文档启用后台断行的行数阈值（行）：达到该行数时改走并行 [`WrapJob`] + 视口预断行，
/// 避免打开或调整窗口宽度时在界面线程上同步扫描全文件造成掉帧。
const WRAP_ASYNC_LINES: usize = 16_384;

/// 后台断行时每个线程平均分到的份数（份）。
///
/// 份越小负载越均衡，但每份都要定位一次段首；取 8 时收尾阶段的不均衡不超过总量的
/// 1/(8 × 线程数)。
const WRAP_JOB_SHARES: usize = 8;

/// 后台断行时每段至少包含的行数（行）：行数很少时只用一个线程。
///
/// 每段都要按行号定位一次段首；该值只用于避免把很少的行分给多个线程，
/// 分段的耗时与断行本身相比可以忽略。
const WRAP_JOB_LINES: usize = 64;

/// 后台断行完成之前预先断开的行数上限（行），见 [`Document::preview_wrap`]。
///
/// 预先断开在界面线程上进行，每 MB 文字约需 4 ms。短行时该行数足以覆盖两屏；
/// 长行时通常一至两行即可填满所需的显示行。
const PREVIEW_LINES: usize = 256;

/// 主线程预断行单行最多扫描的字符数，避免超级长行（如数 MB 的 SQL INSERT）卡死界面主线程。
const PREVIEW_MAX_CHARS: usize = 64 * 1024;

/// 缓存的行内窗口数（个）。
///
/// 一帧内编辑区、选区、光标和缩略图各读取屏幕上长行的一至两个窗口；缓存最近使用的窗口，
/// 使同一帧内和相邻两帧之间不重复读取。
const WINDOW_CACHE: usize = 8;

/// 一行中相邻若干段的文字与断点，见 [`Document::line_window`]。
#[derive(Debug)]
pub struct LineWindow {
    /// 窗口的第一段在该行中的段号（从 0 起）。
    pub part: usize,
    /// 窗口的第一个字符在该行中的字符序号（从 0 起）。
    pub col: usize,
    /// 窗口内的文字。
    pub text: String,
    /// 窗口内的字符，与 `text` 相同。
    pub chars: Vec<char>,
    /// 窗口内各段的断点，位置相对窗口的开头。
    pub breaks: Breaks,
    /// 窗口是否延伸到该行参与断行的最后一个字符。
    pub ends: bool,
}

impl LineWindow {
    /// 返回该行第 `part` 段在窗口中的字符范围（相对窗口的开头）和定点缩进宽度，
    /// `part` 不在窗口内时取窗口中最近的一段。
    pub fn row(&self, part: usize) -> (std::ops::Range<usize>, usize) {
        let local = part.saturating_sub(self.part).min(self.breaks.rows() - 1);
        let range = self.breaks.range(local, self.chars.len());
        (range, self.breaks.indent_units(local))
    }

    /// 是否第 `part` 段为该行的最后一段。
    pub fn is_last(&self, part: usize) -> bool {
        self.ends && part + 1 >= self.part + self.breaks.rows()
    }
}

/// 行内窗口缓存的键：（行号，版本号，断行宽度，列宽规则，第一块，最后一块，索引的字符数）。
///
/// 预先断行时只索引长行的开头，与完整结果的字符数不同。没有行内索引的行，字符数为 0。
pub(crate) type WindowKey = (usize, u64, usize, CellRule, usize, usize, usize);

impl Document {
    /// 当前文档的全文断行是否改走后台任务（大文件或行数达到 [`WRAP_ASYNC_LINES`] 的 `Rope` 文档）。
    fn wraps_in_background(&self) -> bool {
        self.is_large() || self.text.line_count() >= WRAP_ASYNC_LINES
    }

    /// 设置自动换行并在需要时重新计算，返回设置后是否换行。
    ///
    /// `width` 是一行可容纳的显示列数，`None` 表示不换行。宽度、Tab 宽度、控制字符显示开关变化，
    /// 或重新读取文件、改名后整体重新计算。按列对齐的 CSV 不换行。
    ///
    /// 大文件及大行数文档的全文断行在后台计算（[`Document::take_wrap_job`]）：计算完成之前沿用原有的
    /// 断行结果，原先未换行时暂不换行，可由 [`Document::preview_wrap`] 预先断开屏幕上的行。
    pub fn ensure_wrap(&mut self, width: Option<usize>, tab_width: usize) -> bool {
        let width = width.filter(|_| self.shows_text() && self.columns(tab_width).is_none());
        let rule = self.cell_rule(tab_width);
        let fresh = match (self.folds.wrap(), width) {
            (None, None) => true,
            (Some(w), Some(width)) => {
                let same = w.width == width && w.rule == rule;
                !w.partial && same && w.revision == self.revision && w.epoch == self.wrap_epoch
            }
            _ => false,
        };
        if fresh {
            self.wrap_wanted = None;
        } else if let (Some(width), true) = (width, self.wraps_in_background()) {
            self.wrap_wanted = Some(WrapKey {
                width,
                rule,
                revision: self.revision,
                epoch: self.wrap_epoch,
            });
        } else {
            self.wrap_wanted = None;
            let revision = self.revision;
            let epoch = self.wrap_epoch;
            let limits = Limits {
                base: self.wrap_limit(),
                whole: Some(&self.whole),
                inlays: Some(&self.inlays),
            };
            self.folds.set_wrap(
                &self.text,
                width.map(|w| (w, rule)),
                limits,
                (revision, epoch),
            );
        }
        self.cancel_obsolete_wrap();
        self.is_wrapping()
    }

    /// 若存在正在进行或待启动的后台断行，递增 `wrap_epoch` 并取消已过时的后台任务，
    /// 使下一次 [`Document::take_wrap_job`] 使用最新的整行展开与内联提示快照。
    pub(crate) fn invalidate_pending_wrap(&mut self) {
        if self.wrap_wanted.is_none()
            && self.wrap_pending.is_none()
            && self.parked.next_wrap_wanted().is_none()
        {
            return;
        }
        self.wrap_epoch += 1;
        if let Some(wrap) = self.folds.wrap_mut()
            && !wrap.partial
        {
            wrap.epoch = self.wrap_epoch;
        }
        if let Some(key) = &mut self.wrap_wanted {
            key.epoch = self.wrap_epoch;
        }
        self.parked.clear_wrap_wanted();
        self.cancel_obsolete_wrap();
    }

    /// 如果正在运行的后台断行任务已不再被当前窗格或任何停靠窗格需要，立即取消它。
    pub(crate) fn cancel_obsolete_wrap(&mut self) {
        let Some(pending) = self.wrap_pending else {
            return;
        };
        let still_needed =
            self.wrap_wanted == Some(pending) || self.parked.has_wrap_wanted(pending);
        if !still_needed {
            self.wrap_pending = None;
            self.wrap_cancel = None;
        }
    }

    /// 更换宽字符步进或整行显示开关时同步更新当前的断行结果或后台请求。
    pub(crate) fn refresh_wrap(&mut self) {
        let wanted = self.wrap_wanted.map(|key| (key.width, key.rule.tab_width));
        if let Some((width, tab)) = wanted.or_else(|| self.wrap_width()) {
            self.ensure_wrap(Some(width), tab);
        }
    }

    /// 返回需要在后台运行的断行任务；没有需要计算的断行，或已有任务尚未完成时返回 `None`。
    ///
    /// 同一文档同一时间只运行一个任务：全文断行需要数秒，编辑期间每次按键都会改变版本号，
    /// 为每个版本各启动一个任务会使多个任务同时读取整个文件。上一个任务完成
    /// （[`Document::finish_wrap`]）后，下一次调用按最新的设置和版本返回新的任务。
    pub fn take_wrap_job(&mut self) -> Option<WrapJob> {
        if self.wrap_pending.is_some() {
            return None;
        }
        let key = self
            .wrap_wanted
            .or_else(|| self.parked.next_wrap_wanted())?;
        let source = match &self.text {
            Content::Large(large) => WrapSource::Large(large.try_clone().ok()?),
            Content::Rope(rope) => WrapSource::Rope {
                rope: rope.clone(),
                limit: self.wrap_limit(),
                whole: self.whole.snapshot_for_wrap(),
                inlays: self.inlays.snapshot_for_wrap(),
            },
        };
        let cancel = Arc::new(AtomicBool::new(false));
        self.wrap_pending = Some(key);
        self.wrap_cancel = Some(WrapCancel(Arc::clone(&cancel)));
        Some(WrapJob {
            source,
            key,
            cancel,
        })
    }

    /// 采用后台计算完成的断行结果：按匹配的窗格安装到前台或后台停靠窗格。
    ///
    /// 任务被取消、或结果对应的设置或文档版本已经过时时不采用。
    pub fn finish_wrap(&mut self, result: WrapResult) -> FinishWrap {
        if self.wrap_pending == Some(result.key) {
            self.wrap_pending = None;
            self.wrap_cancel = None;
        }
        if result.cancelled
            || result.key.revision != self.revision
            || result.key.epoch != self.wrap_epoch
        {
            return FinishWrap::Ignored;
        }
        let make_wrap = |limit| Wrap {
            width: result.key.width,
            rule: result.key.rule,
            limit,
            extra: result.rows.extra,
            parked_rows: None,
            long: result.rows.long,
            partial: false,
            revision: result.key.revision,
            epoch: result.key.epoch,
        };
        if self.wrap_wanted == Some(result.key) {
            self.wrap_wanted = None;
            let wrap = make_wrap(self.wrap_limit());
            if self.parked.has_wrap_wanted(result.key) {
                self.parked.install_parked_wrap(result.key, wrap.clone());
            }
            self.folds.install_wrap(wrap);
            return FinishWrap::Live;
        }
        if self.parked.has_wrap_wanted(result.key) {
            let wrap = make_wrap(self.wrap_limit());
            if self.parked.install_parked_wrap(result.key, wrap) {
                return FinishWrap::Parked;
            }
        }
        FinishWrap::Ignored
    }

    /// 在后台断行完成前预先断开第 `first` 行起的若干行，使屏幕上的文字立即换行；
    /// 返回是否替换了断行结果。
    ///
    /// 只断开从 `first` 起合计至少 `rows` 个显示行的行，最多 `PREVIEW_LINES` 行；单行按剩余可见
    /// 区域设上限（最多 `PREVIEW_MAX_CHARS` 字符），避免超长行在主线程上整行扫描卡死界面。
    pub fn preview_wrap(&mut self, first: usize, rows: usize) -> bool {
        let Some(key) = self.wrap_wanted else {
            return false;
        };
        let same = |w: &Wrap| {
            (w.width, w.rule, w.revision, w.epoch) == (key.width, key.rule, key.revision, key.epoch)
        };
        if self
            .folds
            .wrap()
            .is_some_and(|w| (!w.partial && w.rule.advance == key.rule.advance) || same(w))
        {
            return false;
        }
        let end = (first + PREVIEW_LINES).min(self.text.line_count());
        let mut preview = WrapRows::default();
        let mut shown = 0;
        for line in first..end {
            if shown >= rows {
                break;
            }
            let remaining = rows.saturating_sub(shown).max(1);
            let cap = remaining
                .saturating_mul(key.width.max(1))
                .saturating_mul(2)
                .clamp(4096, PREVIEW_MAX_CHARS);
            let line_limit = self.wrap_limit_of(line);
            let limits = Limits {
                base: cap.min(line_limit),
                whole: None,
                inlays: Some(&self.inlays),
            };
            let part = wrapped_lines_with(
                &self.text,
                line..line + 1,
                key.width,
                key.rule,
                limits,
                line_limit == usize::MAX,
                None,
            );
            shown += 1 + part.extra.first().map_or(0, |&(_, extra)| extra);
            preview.extra.extend(part.extra);
            preview.long.extend(part.long);
        }
        self.folds.install_wrap(Wrap {
            width: key.width,
            rule: key.rule,
            limit: self.wrap_limit(),
            extra: preview.extra,
            parked_rows: None,
            long: preview.long,
            partial: true,
            revision: key.revision,
            epoch: key.epoch,
        });
        true
    }

    /// 是否正在等待后台断行的结果。
    pub fn wrap_pending(&self) -> bool {
        self.wrap_wanted.is_some()
    }

    /// 返回按整行断开的第 `line` 行中覆盖第 `parts` 段的窗口。
    ///
    /// 只用于按整行断开（[`Document::wrap_limit`] 不设上限）的文档中被断开的行；其他情况，以及断行
    /// 结果尚未与当前文字同步时返回 `None`，调用方按行首的 [`MAX_LINE_CHARS`] 个字符和
    /// [`Document::line_breaks`] 处理。有行内索引的长行，窗口从 `parts` 之前最近的索引记录处开始，
    /// 到 `parts` 之后最近的记录处或行尾结束，开销与行的长度无关；没有行内索引的行窗口为整行。
    pub fn line_window(
        &self,
        line: usize,
        parts: std::ops::Range<usize>,
    ) -> Option<Arc<LineWindow>> {
        let wrap = self.folds.wrap().filter(|w| w.revision == self.revision)?;
        if self.wrap_limit_of(line) != usize::MAX || !wrap.breaks_line(line) {
            return None;
        }
        let long = wrap.long_rows(line);
        let stops = long.map_or(&[][..], |l| &l.stops[..]);
        let blocks = stops.len();
        let last = (parts.end.max(parts.start + 1) - 1) / ROW_STRIDE;
        let (first, last) = ((parts.start / ROW_STRIDE).min(blocks), last.min(blocks));
        let len = long.map_or(0, |l| l.len);
        let key = (line, self.revision, wrap.width, wrap.rule, first, last, len);
        let mut cache = self
            .windows
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(i) = cache.iter().position(|(k, _)| *k == key) {
            let entry = cache.remove(i);
            let window = entry.1.clone();
            cache.push(entry);
            return Some(window);
        }
        let from = first.checked_sub(1).map_or(0, |i| stops[i]);
        let text = match long {
            Some(long) => {
                let to = stops.get(last).copied().unwrap_or(long.len);
                let start = self.text.line_start(line);
                self.text.substring(start + from, start + to)
            }
            None => self.text.line_content(line).slice().to_string(),
        };
        let chars: Vec<char> = text.chars().collect();
        let breaks = match long {
            Some(long) if first > 0 => {
                wrap::breaks_from(&chars, wrap.width, wrap.rule, long.indent)
            }
            _ => wrap::breaks(&chars, wrap.width, wrap.rule),
        };
        let window = Arc::new(LineWindow {
            part: first * ROW_STRIDE,
            col: from,
            text,
            chars,
            breaks,
            ends: last == blocks,
        });
        if cache.len() >= WINDOW_CACHE {
            cache.remove(0);
        }
        cache.push((key, window.clone()));
        Some(window)
    }

    /// 返回第 `line` 行中含第 `part` 段的窗口：长行只含相邻的若干段，其他行为整行（最多
    /// [`Document::wrap_limit`] 个字符）。
    fn window_at(&self, line: usize, part: usize) -> Arc<LineWindow> {
        if let Some(window) = self.line_window(line, part..part + 1) {
            return window;
        }
        let limit = self.wrap_limit_of(line);
        let content = bounded_line(&self.text, line, limit);
        let text: String = content.slice().chars().take(limit).collect();
        Arc::new(LineWindow {
            part: 0,
            col: 0,
            chars: text.chars().collect(),
            text,
            breaks: self.line_breaks(line),
            ends: true,
        })
    }

    /// 返回第 `line` 行的第 `col` 个字符所在的段号（从 0 起）。
    pub fn part_of(&self, line: usize, col: usize) -> usize {
        let long = (self.folds.wrap())
            .filter(|w| w.revision == self.revision)
            .and_then(|w| w.long_rows(line));
        if let Some(long) = long {
            let part = long.stops.partition_point(|&s| s <= col) * ROW_STRIDE;
            if let Some(window) = self.line_window(line, part..part + 1) {
                let local = col.saturating_sub(window.col).min(window.chars.len());
                return window.part + window.breaks.row_of(local);
            }
        }
        self.line_breaks(line).row_of(col)
    }

    /// 每行参与断行和绘制的字符数上限（字符）。
    ///
    /// 普通文档只处理每行开头 [`MAX_LINE_CHARS`] 个字符，限制压缩过的代码等超长行的开销。
    /// 大文件中的超长行（如逐条拼接的 `INSERT`）是需要阅读的内容，按整行断开；
    /// 绘制与定位只读取屏幕上的若干段（[`Document::line_window`]）。
    pub fn wrap_limit(&self) -> usize {
        if self.is_large() {
            usize::MAX
        } else {
            MAX_LINE_CHARS
        }
    }

    /// 第 `line` 行参与断行和绘制的字符数上限：显示整行的行不设上限，其余同
    /// [`Document::wrap_limit`]。
    pub fn wrap_limit_of(&self, line: usize) -> usize {
        if self.shows_whole_line(line) {
            usize::MAX
        } else {
            self.wrap_limit()
        }
    }

    /// 返回第 `line` 行是否有行内断点索引（超长折行，绘制与缩略图直接走 [`Document::line_window`]）。
    pub fn has_long_rows(&self, line: usize) -> bool {
        self.folds
            .wrap()
            .filter(|w| w.revision == self.revision)
            .is_some_and(|w| w.long_rows(line).is_some())
    }

    /// 是否已开启自动换行。
    pub fn is_wrapping(&self) -> bool {
        self.folds.is_wrapping()
    }

    /// 返回自动换行的（断行宽度，Tab 宽度），单位为显示列；不换行时返回 `None`。
    pub fn wrap_width(&self) -> Option<(usize, usize)> {
        self.folds.wrap().map(|w| (w.width, w.rule.tab_width))
    }

    /// 返回第 `line` 行的断行结果；不换行或可以容纳时只有一段。
    ///
    /// 绘制时每个可见行会调用多次：记录中该行未被断开时直接返回，不再逐字符测量。结果含整行的
    /// 全部断点，开销与行的长度成正比；按整行断开的长行应改用 [`Document::line_window`]、
    /// [`Document::part_of`]。记录与文字不同步（版本不一致，等待 `ensure_wrap` 重算）时按当前
    /// 文字计算，只处理行首的 [`MAX_LINE_CHARS`] 个字符：此时没有可用的行内索引。
    pub fn line_breaks(&self, line: usize) -> Breaks {
        let (text, count) = (&self.text, self.text.line_count());
        match self.folds.wrap() {
            // 断行表只给本行分配了 1 个显示行时绝不再折行，避免渲染出的续行覆盖下方各行。
            Some(w) if !w.breaks_line(line) => Breaks::default(),
            Some(w) if w.revision == self.revision && line < count => {
                let gaps = self.inlay_gaps(line);
                line_breaks(
                    text,
                    line,
                    (w.width, w.rule),
                    self.wrap_limit_of(line),
                    gaps,
                )
            }
            Some(w) if line < count => line_breaks(
                text,
                line,
                (w.width, w.rule),
                w.limit.min(MAX_LINE_CHARS),
                self.inlay_gaps(line),
            ),
            _ => Breaks::default(),
        }
    }

    /// 第 `line` 行是否为有行内索引的长行（见 [`Document::line_window`]）。
    pub fn is_long_line(&self, line: usize) -> bool {
        (self.folds.wrap())
            .filter(|w| w.revision == self.revision)
            .is_some_and(|w| w.long_rows(line).is_some())
    }

    /// 返回第 `line` 行占用的显示行数。
    pub fn rows_of(&self, line: usize) -> usize {
        self.folds.rows_of(line)
    }

    /// 返回第 `row` 个显示行对应的（行号，段号），均从 0 起；超出时返回最后一行的最后一段。
    pub fn line_and_part(&self, row: usize) -> (usize, usize) {
        let last = self.text.line_count().saturating_sub(1);
        match self.folds.line_and_part(row) {
            (line, part) if line <= last => (line, part),
            _ => (last, self.folds.rows_of(last).saturating_sub(1)),
        }
    }

    /// 返回第 `row` 个显示行的位置范围：第一个字符的位置，以及最后一个字符之后的位置。
    pub(crate) fn row_bounds(&self, row: usize) -> (usize, usize) {
        let (line, part) = self.line_and_part(row);
        let window = self.window_at(line, part);
        let (range, _) = window.row(part);
        let start = self.text.line_start(line) + window.col;
        (start + range.start, start + range.end)
    }

    /// 返回从位置 `pos` 上下移动 `delta` 个显示行之后的位置，保持在显示行内的同一显示列；
    /// 越过首尾时停在第一个或最后一个显示行。不换行时返回 `None`。
    pub fn display_vertical(&self, pos: usize, delta: isize) -> Option<usize> {
        let tab_width = self.folds.wrap()?.rule.tab_width;
        let (line, col) = self.text.pos_to_line_col(pos);
        let part = self.part_of(line, col);
        let window = self.window_at(line, part);
        let (range, indent) = window.row(part);
        let end = col.saturating_sub(window.col).clamp(range.start, range.end);
        let rule = self
            .cell_rule(tab_width)
            .with_advance(winc_core::text::Advance::GRID);
        let units = RowX::segment(
            &window.chars[range.start..end],
            indent,
            rule,
            self.inlay_gaps(line),
            window.col + range.start,
        )
        .end();
        let last = self.row_count().saturating_sub(1);
        let row = (self.folds.row_of(line) + part)
            .saturating_add_signed(delta)
            .min(last);
        let row = self
            .folds
            .skip_ghost_row(row as isize, delta)
            .clamp(0, last as isize) as usize;
        Some(self.row_hit(row, units, rule, false))
    }

    /// 返回字符在显示行内的定点位置，长行只读取所在窗口。
    pub fn x_in_row_units(&self, line: usize, col: usize, tab_width: usize) -> usize {
        if self.rows_of(line) == 1 {
            return self.col_to_x(line, col, tab_width);
        }
        let part = self.part_of(line, col);
        let window = self.window_at(line, part);
        let (range, indent) = window.row(part);
        let end = col.saturating_sub(window.col).clamp(range.start, range.end);
        self.row_units(line, &window, range.start..end, indent, tab_width)
    }

    /// 返回位置 `pos`（字符偏移）所在的显示行号（从 0 起）。
    pub fn row_at(&self, pos: usize) -> usize {
        let (line, col) = self.text.pos_to_line_col(pos);
        self.folds.row_of(line) + self.part_of(line, col)
    }

    /// 返回第 `row` 个显示行中距行首 `cell` 个显示列处的位置（字符偏移）；
    /// 落在一个字符中间时取较近的一侧。
    ///
    /// 不是该行最后一段时，结果最多取到该段最后一个字符之前，否则光标会绘制在下一段的开头。
    pub fn pos_in_row(&self, row: usize, cell: usize, tab_width: usize) -> usize {
        self.row_hit(
            row,
            cell * SUB,
            self.cell_rule(tab_width)
                .with_advance(winc_core::text::Advance::GRID),
            false,
        )
    }

    /// 返回显示行内距离定点位置最近的光标位置。
    pub fn pos_in_row_x(&self, row: usize, x: usize, tab_width: usize) -> usize {
        self.row_hit(row, x, self.cell_rule(tab_width), false)
    }

    /// 返回显示行内覆盖定点位置的字符位置。
    pub fn pos_under_x(&self, row: usize, x: usize, tab_width: usize) -> usize {
        self.row_hit(row, x, self.cell_rule(tab_width), true)
    }

    fn row_hit(&self, row: usize, x: usize, rule: CellRule, under: bool) -> usize {
        if self
            .folds
            .ghost_rows()
            .is_some_and(|range| range.contains(&row))
            && let Some(ghost) = self.ghost()
        {
            return ghost.at;
        }
        let (line, part) = self.line_and_part(row);
        let window = self.window_at(line, part);
        let (range, indent) = window.row(part);
        let last = window.is_last(part);
        let gaps = self.inlay_gaps(line);
        let offset = window.col + range.start;
        let layout = RowX::segment(&window.chars[range.clone()], indent, rule, gaps, offset);
        let mut col = range.start
            + if under {
                layout.col_under(x)
            } else {
                layout.segment_col(x, gaps, offset)
            };
        if !last {
            col = col.min(range.end.saturating_sub(1)).max(range.start);
        }
        let pos = self.text.line_col_to_pos(line, window.col + col);
        winc_core::movement::snap_to_grapheme(&self.text, pos)
    }

    /// 将段内定点位置换算为行号和整行内的定点位置，供列选择使用。
    ///
    /// 与 [`Self::pos_in_row`] 不同，行的最后一段中超出行尾的列予以保留。
    pub fn column_in_row_units(&self, row: usize, x: usize, tab_width: usize) -> (usize, usize) {
        let (line, col) = self
            .text
            .pos_to_line_col(self.pos_in_row_x(row, x, tab_width));
        let at = self.col_to_x(line, col, tab_width);
        let (_, part) = self.line_and_part(row);
        let window = self.window_at(line, part);
        if !window.is_last(part) {
            return (line, at);
        }
        let (range, indent) = window.row(part);
        let end = self.row_units(line, &window, range, indent, tab_width);
        (line, at + x.saturating_sub(end))
    }

    /// 自动换行时上下移动 `delta` 个显示行，返回（新位置（字符偏移），目标显示列 `goal`），
    /// 保持在同一显示列上；不换行时返回 `None`。
    pub(crate) fn wrapped_vertical(&self, delta: isize) -> Option<(usize, usize)> {
        let wrap = self.folds.wrap()?;
        let tab_width = wrap.rule.tab_width;
        let head = self.selection.head;
        let (line, col) = self.text.pos_to_line_col(head);
        let part = self.part_of(line, col);
        let goal = self
            .goal_cell
            .unwrap_or_else(|| self.x_in_row_units(line, col, tab_width));
        let row = self.folds.skip_ghost_row(
            self.folds.row_of(line) as isize + part as isize + delta,
            delta,
        );
        if row < 0 {
            return Some((0, goal));
        }
        if row as usize >= self.row_count() {
            return Some((self.text.end_pos(), goal));
        }
        Some((self.pos_in_row_x(row as usize, goal, tab_width), goal))
    }

    /// 返回段内指定范围的末尾定点位置，包含缩进和内联提示。
    fn row_units(
        &self,
        line: usize,
        window: &LineWindow,
        chars: std::ops::Range<usize>,
        indent: usize,
        tab_width: usize,
    ) -> usize {
        let offset = window.col + chars.start;
        let layout = winc_core::text::Units {
            rule: self.cell_rule(tab_width),
            gaps: self.inlay_gaps(line),
        };
        layout.end_units(window.chars[chars].iter().copied(), indent, offset)
    }

    /// 返回自动换行时「行首」「行尾」命令（`end` 为 `true` 时是行尾）的目标位置（字符偏移）。
    ///
    /// 目标先取当前段的首尾，已位于该处时取整行的首尾；应由普通的行首、行尾命令处理时返回
    /// `None`。
    pub(crate) fn wrapped_home_end(&self, end: bool) -> Option<usize> {
        self.folds.wrap()?;
        let head = self.selection.head;
        let (line, col) = self.text.pos_to_line_col(head);
        if self.rows_of(line) == 1 {
            return None;
        }
        let part = self.part_of(line, col);
        let window = self.window_at(line, part);
        let (range, _) = window.row(part);
        let range = window.col + range.start..window.col + range.end;
        let start = self.text.line_start(line);
        if end {
            // 最后一段按普通行尾处理。其他段停在最后一个字符之前（再向后光标会绘制在下一段开头），
            // 已位于该处时才移到行尾。
            if window.is_last(part) {
                return None;
            }
            let stop =
                winc_core::movement::snap_to_grapheme(&self.text, start + range.end - 1) - start;
            return Some(if col == stop {
                self.text.line_end(line)
            } else {
                start + stop
            });
        }
        (part > 0 && col != range.start).then_some(start + range.start)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DocumentId;
    use crate::panes::PaneId;

    fn large_doc(name: &str, body: &str) -> (Document, std::path::PathBuf) {
        let dir = crate::test_util::scratch(name);
        let path = dir.join("sample.sql");
        std::fs::write(&path, body).unwrap();
        let large = LargeText::open(std::fs::File::open(&path).unwrap()).unwrap();
        let mut doc = Document::empty(DocumentId(1));
        doc.text = Content::Large(Box::new(large));
        (doc, dir)
    }

    #[test]
    fn wrap_job_cancels_when_width_changes() {
        let line = "x".repeat(200);
        let body = format!("{line}\n").repeat(200);
        let (mut doc, dir) = large_doc("wrap-cancel", &body);

        doc.ensure_wrap(Some(40), 4);
        let old_job = doc.take_wrap_job().expect("first wrap job");

        // 宽度变更后旧任务自动取消，并可立即拿到新宽度的任务。
        doc.ensure_wrap(Some(80), 4);
        let old_result = old_job.run();
        assert!(old_result.cancelled);
        assert_eq!(doc.finish_wrap(old_result), FinishWrap::Ignored);

        let new_job = doc.take_wrap_job().expect("new wrap job");
        let new_result = new_job.run();
        assert!(!new_result.cancelled);
        assert_eq!(doc.finish_wrap(new_result), FinishWrap::Live);
        assert!(!doc.wrap_pending());
        assert_eq!(doc.wrap_width(), Some((80, 4)));

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn preview_wrap_caps_super_long_line_and_keeps_unwrapped_lines_single_row() {
        let long_line = "a".repeat(200_000);
        let tail = format!("{}\n", "c".repeat(400)).repeat(160);
        let body = format!("{long_line}\n{tail}");
        let (mut doc, dir) = large_doc("wrap-preview-cap", &body);

        doc.ensure_wrap(Some(40), 4);
        assert!(doc.preview_wrap(0, 30));

        let long = doc
            .folds
            .wrap()
            .and_then(|w| w.long_rows(0))
            .expect("truncated super-long line should record LongRows");
        assert!(long.len <= PREVIEW_MAX_CHARS);
        assert!(long.len < 200_000);

        let window = doc.line_window(0, 0..1).expect("bounded window");
        assert!(window.chars.len() <= long.len);

        // 视口外尚未预断行的长行保持单行显示，即使版本号变化也不返回多段断点。
        assert_eq!(doc.rows_of(150), 1);
        assert_eq!(doc.line_breaks(150).rows(), 1);
        doc.revision += 1;
        assert_eq!(doc.rows_of(150), 1);
        assert_eq!(doc.line_breaks(150).rows(), 1);

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn split_pane_large_file_wrap_finishes_both_panes_without_thrashing() {
        let line = "b".repeat(240);
        let body = format!("{line}\n").repeat(80);
        let (mut doc, dir) = large_doc("wrap-split-panes", &body);
        let pane_a = PaneId(1);
        let pane_b = PaneId(2);

        doc.claim_view(pane_a);
        doc.ensure_wrap(Some(40), 4);
        let job_a = doc.take_wrap_job().expect("pane A job");

        // 切到 B 窗格并请求不同宽度：不取消 A 窗格仍在需要的任务。
        doc.show_in(pane_b, Some(pane_a));
        doc.ensure_wrap(Some(60), 4);
        assert!(doc.take_wrap_job().is_none());

        // A 的任务完成时直接安装到停靠的 A 窗格，不再丢弃。
        let res_a = job_a.run();
        assert!(!res_a.cancelled);
        assert_eq!(doc.finish_wrap(res_a), FinishWrap::Parked);

        // 接着立即为 B 窗格启动并完成断行。
        let job_b = doc.take_wrap_job().expect("pane B job");
        assert_eq!(doc.finish_wrap(job_b.run()), FinishWrap::Live);
        assert_eq!(doc.wrap_width(), Some((60, 4)));
        assert!(!doc.wrap_pending());

        // 切回 A 窗格时，A 的断行已是完整的，不再重复启动后台任务。
        doc.show_in(pane_a, None);
        doc.ensure_wrap(Some(40), 4);
        assert_eq!(doc.wrap_width(), Some((40, 4)));
        assert!(!doc.wrap_pending());
        assert!(doc.take_wrap_job().is_none());

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn high_line_count_rope_uses_async_wrap_job_matching_sync_results() {
        let long = "x".repeat(120);
        let short = "short line";
        let mut body = String::with_capacity(WRAP_ASYNC_LINES * 16);
        for i in 0..WRAP_ASYNC_LINES {
            if i % 64 == 0 {
                body.push_str(&long);
            } else {
                body.push_str(short);
            }
            body.push('\n');
        }
        let mut doc = Document::from_text(DocumentId(1), &body);
        assert!(!doc.is_large());

        // 达到阈值后 ensure_wrap 走后台任务，preview_wrap 立即断开可见区。
        doc.ensure_wrap(Some(40), 4);
        assert!(doc.wrap_pending());
        assert!(doc.preview_wrap(0, 40));
        assert_eq!(doc.rows_of(0), 3);
        assert_eq!(doc.rows_of(WRAP_ASYNC_LINES - 64), 1);

        let job = doc.take_wrap_job().expect("async rope wrap job");
        let res = job.run();
        assert!(!res.cancelled);
        assert_eq!(doc.finish_wrap(res), FinishWrap::Live);
        assert!(!doc.wrap_pending());

        // 与同步 wrapped_lines 的断行结果完全一致。
        let expected = wrapped_lines(
            &doc.text,
            0..usize::MAX,
            40,
            doc.cell_rule(4),
            Limits {
                base: doc.wrap_limit(),
                whole: Some(&doc.whole),
                inlays: Some(&doc.inlays),
            },
        );
        let installed = doc.folds.wrap().expect("installed wrap");
        assert!(!installed.partial);
        assert_eq!(installed.extra, expected.extra);
        assert_eq!(doc.rows_of(WRAP_ASYNC_LINES - 64), 3);
    }

    #[test]
    fn async_rope_wrap_cancels_on_edit_and_whole_lines_toggle() {
        let over_limit = "w".repeat(MAX_LINE_CHARS + 200);
        let mut body = format!("{over_limit}\n");
        body.push_str(&"a\n".repeat(WRAP_ASYNC_LINES));
        let mut doc = Document::from_text(DocumentId(1), &body);

        // 1. 编辑取消过时任务并忽略其结果。
        doc.ensure_wrap(Some(40), 4);
        let stale_job = doc.take_wrap_job().expect("initial rope wrap job");
        doc.selection = Selection::point(0);
        doc.execute(crate::Command::Insert("z".into()), 40, 4);
        doc.ensure_wrap(Some(40), 4);
        let stale_res = stale_job.run();
        assert!(stale_res.cancelled);
        assert_eq!(doc.finish_wrap(stale_res), FinishWrap::Ignored);

        let job = doc.take_wrap_job().expect("refreshed rope wrap job");
        assert_eq!(doc.finish_wrap(job.run()), FinishWrap::Live);
        let rows_truncated = doc.rows_of(0);

        // 2. 切换 show_whole_lines(true) 也走后台任务，完成后第 0 行按整行断开。
        assert!(doc.show_whole_lines(true));
        assert!(doc.wrap_pending());
        let whole_job = doc.take_wrap_job().expect("whole-lines rope wrap job");
        assert_eq!(doc.finish_wrap(whole_job.run()), FinishWrap::Live);
        assert!(!doc.wrap_pending());
        assert!(doc.rows_of(0) > rows_truncated);
    }
}
