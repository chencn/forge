//! 输入框：文字、光标、选区、撤销和输入历史。
//!
//! 查找、替换、跳转、快速打开、全局搜索和设置中的单行输入都使用 [`TextField`]。
//! 提交信息这类多行输入由 [`TextField::multiline`] 创建，文字中可以包含换行符，
//! 绘制时按可用宽度折行。文字中的位置（光标、选区两端）均为 UTF-8 字节偏移，并且总落在字符边界上；
//! 光标按字素（grapheme）移动。接受位置的接口先把 `pos` 限制在文字长度以内，再退到最近的有效边界，
//! 越界时不会 panic。

mod rows;
use cpui_render::Rect;
pub(crate) use rows::{Rows, Starts};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Weak};
use unicode_segmentation::UnicodeSegmentation;
use winc_core::movement::{WordClass, word_class};

/// 撤销栈最多保留的步数（步）。
///
/// 超过该步数时丢弃最旧的一步，最近的一步总是保留。该值与 [`UNDO_BYTES`] 共同约束撤销栈的
/// 内存占用，取值按一次编辑会话中需要回退的修改次数取自调参：连续键入超过 100 个字素后，
/// 更早的步骤被回退的情况很少出现。
const UNDO_LIMIT: usize = 100;
/// 撤销栈中各步文字合计允许占用的最大字节数（1 MiB）。
///
/// 超过该字节数时丢弃最旧的步，最近的一步总是保留。每一步保存的是修改前的整段文字，撤销栈的
/// 占用因此是文字长度的 [`UNDO_LIMIT`] 倍，需要单独的字节上限；该上限由 [`UNDO_LIMIT`] 与
/// 单次粘贴的文字长度共同约束，取值取自调参：文字为百字节量级时，撤销栈的占用不影响帧时间。
const UNDO_BYTES: usize = 1 << 20;
/// 输入历史最多保留的条数（条）。
///
/// 超过该条数时丢弃最旧的一条。该值取自调参：查找、替换等单行输入中，连续翻阅超过 50 条的
/// 情况很少出现。
const HISTORY_LIMIT: usize = 50;

/// 光标移动和删除的单位。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    /// 一个字素。
    Char,
    /// 一个词：连续的同类字素算一个词。
    Word,
    /// 到行首或行尾；单行输入框中即到文字开头或末尾，多行输入框中到光标所在的显示行的两端。
    Line,
    /// 到段首或段尾：按换行符划分的一段的两端；单行输入框中即到文字开头或末尾。
    Paragraph,
}

/// 页面输入框共享初值和待发送的快照，第一次编辑时才分离文字。
#[derive(Debug, Clone)]
enum Buffer {
    Local(String),
    /// 共享文字和允许保留的字符数上限。
    Shared(Arc<String>, usize),
}

impl std::ops::Deref for Buffer {
    type Target = str;

    fn deref(&self) -> &str {
        match self {
            Self::Local(text) => text,
            Self::Shared(value, _) => value,
        }
    }
}

/// 后台确认没有图片时，输入框和等待投递的快照一起切换到文字分支。
#[derive(Debug)]
pub(crate) struct DeferredEdit(Arc<PendingPaste>);

/// 只有后台批次持有粘贴本身。排队的事件只共享最终决定，不延长撤销占位的寿命。
#[derive(Debug, Default)]
struct PendingPaste {
    applied: Arc<AtomicBool>,
}

/// 只为可能回退为文字的粘贴保留另一种结果。每个进程同时最多两次粘贴，
/// 原有文本和历史共享，候选不持有布局，批次被取消时弱引用失效。
#[derive(Debug, Clone)]
struct Alternative {
    edit: Weak<PendingPaste>,
    /// 替换为相同文字时只收起选区，不产生输入事件。
    initial: Option<Arc<String>>,
    /// 粘贴位置之前的公共前缀长度，重复字符不能把插入点推到末尾。
    prefix: usize,
    suffix: usize,
    field: TextField,
}

/// 快照只保留各分支的文字，不持有输入框或历史。
#[derive(Debug, Clone)]
pub(crate) struct FieldValue {
    pub(crate) text: Arc<String>,
    pub(crate) deferred_only: bool,
    alternatives: Vec<(Arc<AtomicBool>, FieldValue)>,
}

impl PartialEq for FieldValue {
    fn eq(&self, other: &Self) -> bool {
        self.text == other.text
    }
}

impl From<Arc<String>> for FieldValue {
    fn from(text: Arc<String>) -> Self {
        Self {
            text,
            deferred_only: false,
            alternatives: Vec::new(),
        }
    }
}

impl FieldValue {
    pub(crate) fn applies(&self) -> bool {
        !self.deferred_only
            || self
                .alternatives
                .iter()
                .any(|(edit, _)| edit.load(Ordering::Relaxed))
    }

    pub(crate) fn into_text(self) -> Arc<String> {
        for (edit, value) in self.alternatives {
            if edit.load(Ordering::Relaxed) {
                return value.into_text();
            }
        }
        self.text
    }

    pub(crate) fn make_single_line(&mut self) {
        if self.text.contains('\n') {
            self.text = Arc::new(self.text.replace('\n', " "));
        }
        for (_, value) in &mut self.alternatives {
            value.make_single_line();
        }
    }
}

/// 各窗口页面输入框的撤销和重做记录共用字节上限。
const PAGE_HISTORY: usize = 32 << 20;
static HISTORY_BYTES: AtomicUsize = AtomicUsize::new(0);

#[derive(Debug)]
struct Charge(usize);

impl Drop for Charge {
    fn drop(&mut self) {
        HISTORY_BYTES.fetch_sub(self.0, Ordering::Relaxed);
    }
}

/// 输入框的状态：文字、光标、选区、撤销栈和输入历史。
#[derive(Debug, Clone)]
pub struct TextField {
    text: Buffer,
    alternatives: Box<[Alternative]>,
    /// 光标位置（字节偏移）。
    caret: usize,
    /// 选区的另一端（字节偏移）；与 `caret` 相等时没有选区。
    anchor: usize,
    /// 允许输入的字符的过滤函数；键入、粘贴和输入法提交的文字都经过该函数过滤。
    accept: fn(char) -> bool,
    /// 是否允许多行（文字中可以包含 `\n`）。
    multiline: bool,
    /// 是否保留粘贴的文字中的制表符。为 `false` 时制表符与其他控制字符一样被过滤。
    tabs: bool,
    /// 是否遮盖文字：绘制为圆点，不允许复制和剪切。
    masked: bool,
    /// 撤销栈，最近的一步在末尾。
    undo: Vec<Snapshot>,
    /// 重做栈，最近撤销的一步在末尾。
    redo: Vec<Snapshot>,
    /// 上一次修改是否为键入单个字素；为 `true` 时，下一次键入的字符合并进同一步撤销。
    typing: bool,
    history: History,
    /// 光标位于折行处时是否显示在上一行的末尾；为 `false` 时显示在下一行的开头。
    ///
    /// 折行处是同一个字节偏移，在两个显示行上各有一个位置。移到行尾时置位，光标以其他方式
    /// 移动或文字变化时清除。
    upstream: bool,
    /// 连续上下移动时保持的 x 坐标（逻辑像素，相对文字起点）；经过较短的行之后仍回到该列。
    ///
    /// 光标以其他方式移动或文字变化时清除。
    goal_x: Option<f32>,
    /// 上一次绘制时记录的几何，供鼠标点击和拖选使用。
    pub view: FieldView,
}

/// 输入历史，最旧的在前，不重复。
#[derive(Debug, Clone, Default)]
struct History {
    /// 历史条目。
    entries: Vec<String>,
    /// 正在查看的条目下标（从 0 起）；没有翻阅历史时为 `None`。
    cursor: Option<usize>,
}

impl History {
    /// 记录一条历史：先移除相同条目，再追加为最新一条，并结束翻阅历史的状态。
    ///
    /// 空文字不记录。
    fn record(&mut self, text: &str) {
        self.cursor = None;

        if text.is_empty() {
            return;
        }

        self.entries.retain(|e| e != text);

        if self.entries.len() >= HISTORY_LIMIT {
            self.entries.remove(0);
        }

        self.entries.push(text.to_owned());
    }

    /// 当前文字不在历史中时先记录，以便翻阅时能找到该条目。
    fn keep(&mut self, current: &str) {
        if !self.entries.iter().any(|e| e == current) {
            self.record(current);
        }
    }

    /// 返回前一条（更旧的）历史，跳过与当前文字相同的条目；已经是最旧的一条时返回 `None`。
    fn previous(&mut self, current: &str) -> Option<String> {
        self.keep(current);
        let mut i = self.cursor.unwrap_or(self.entries.len()).checked_sub(1)?;

        if self.entries[i] == current {
            i = i.checked_sub(1)?;
        }

        self.cursor = Some(i);
        Some(self.entries[i].clone())
    }

    /// 返回后一条（更新的）历史。
    ///
    /// 超过最新的一条（或没有在翻阅历史）时返回空文字，即清空输入。
    fn next(&mut self, current: &str) -> String {
        self.keep(current);
        let mut i = self.cursor.map_or(self.entries.len(), |i| i + 1);

        if self.entries.get(i).is_some_and(|e| e == current) {
            i += 1;
        }

        self.cursor = (i < self.entries.len()).then_some(i);
        self.entries.get(i).cloned().unwrap_or_default()
    }
}

/// 撤销栈中的一个快照：某一时刻的文字、光标和选区另一端。
#[derive(Debug, Clone)]
enum Snapshot {
    Edit {
        text: Buffer,
        _charge: Option<Arc<Charge>>,
        caret: usize,
        anchor: usize,
    },
    /// 等待图片判定时，第一次撤销作用于粘贴，不能撤掉粘贴前的输入。
    Paste(Weak<PendingPaste>),
}

impl Snapshot {
    fn live(&self) -> bool {
        !matches!(self, Self::Paste(edit) if edit.strong_count() == 0)
    }

    fn bytes(&self) -> usize {
        match self {
            Self::Edit { text, .. } => text.len(),
            Self::Paste(_) => 0,
        }
    }

    fn push(stack: &mut Vec<Self>, text: Buffer, caret: usize, anchor: usize) {
        let charge = match &text {
            Buffer::Local(_) => None,
            Buffer::Shared(value, _) => {
                let bytes = value.capacity() + size_of::<Self>() + 64;
                let charge = Charge(bytes);
                if HISTORY_BYTES.fetch_add(bytes, Ordering::Relaxed) + bytes > PAGE_HISTORY {
                    // 缺少中间步骤时不能跨过该次修改撤销。
                    stack.clear();
                    return;
                }
                Some(Arc::new(charge))
            }
        };
        stack.push(Self::Edit {
            text,
            caret,
            anchor,
            _charge: charge,
        });
    }
}

/// 多行输入框折行后的文字和组字位置。
#[derive(Debug, Clone)]
pub(crate) struct AreaWrap<R = Vec<usize>> {
    /// 排版用的文字：输入法组字中的文字插在光标处。
    pub(crate) display: String,
    /// 已经排好并可绘制的文字范围终点。
    pub(crate) end: usize,
    /// 组字中的文字的字节数。
    pub(crate) preedit: usize,
    /// 每个显示行的起点（`display` 里的字节偏移）。
    pub(crate) row_starts: R,
    /// 组字文字的起点和终点，各记录行号和横坐标。
    pub(crate) preedit_span: ((u32, f32), (u32, f32)),
    /// 组字期间的光标位置，输入法要求隐藏时为 `None`。
    pub(crate) caret: Option<(u32, f32)>,
}

impl<R: Starts> AreaWrap<R> {
    /// 折行以后有几行。
    pub(crate) fn lines(&self) -> usize {
        self.row_starts.count()
    }
}

/// 绘制时记录的几何，供鼠标点击和拖选使用。
#[derive(Debug, Clone, Default)]
pub struct FieldView {
    /// 页面输入框的详细坐标由布局持有，布局回收后自动失效。
    pub(crate) cached: std::sync::Weak<FieldView>,
    /// 输入框的绘制区域。
    pub area: Rect,
    /// 文字起点的 x 坐标（逻辑像素），已减去横向滚动量。
    pub origin: f32,
    /// 横向滚动量（逻辑像素）；文字比输入框宽时，滚动使光标始终可见。
    pub scroll: f32,
    /// 每个字素边界的（字节偏移，相对文字起点的 x 坐标），从 0 到文字末尾。
    pub stops: Vec<(usize, f32)>,
    /// 多行输入框：每个边界在第几个显示行（与 `stops` 一一对应）；单行输入框为空。
    pub rows: Vec<u32>,
    /// 多行输入框仅保存可见区坐标时，仍保留已排版的总行数。
    pub(crate) laid_rows: u32,
    /// 多行输入框：因宽度不足而折行的各显示行的末尾，每项是（显示行号，折行处的字节偏移，
    /// 该行末尾的 x 坐标）。
    ///
    /// 折行处的边界在 `stops` 中归入下一行的开头；光标位于上一行末尾时按本表定位
    /// （见 [`TextField::move_caret`]）。
    pub ends: Vec<(u32, usize, f32)>,
    /// 多行输入框：第 0 个显示行的顶边（已减去纵向滚动量）。
    pub top: f32,
    /// 多行输入框：行高。
    pub line_height: f32,
    /// 单行输入框的测量缓存：`stops` 是按哪段文字、多大的字号量出来的。
    ///
    /// 两者都没变时下一帧直接用 `stops`，不再逐个字素测量；多行输入框不使用，值为 `None`。
    pub measured: Option<(String, f32)>,
    /// 多行输入框的滚动跟随状态：上次绘制时的（光标位置，显示文字的长度）。
    ///
    /// 两者都没变时纵向滚动量保持不变，用户可以用滚轮把光标滚出可见区域；任何一个变了，
    /// 滚动量回到光标所在的行。
    pub follow: Option<(usize, usize)>,
    /// 单行输入框被滚轮滚动时的（光标位置，文字的长度）。
    ///
    /// 两者都没变时横向滚动量不跟随光标，光标可以滚出可见区域；任何一个变了，回到跟随光标。
    pub wheeled: Option<(usize, usize)>,
}

impl FieldView {
    /// 保留当前窗格的滚动位置，坐标表由窗格布局持有。
    pub(crate) fn linked(geometry: &std::sync::Arc<Self>) -> Self {
        Self {
            cached: std::sync::Arc::downgrade(geometry),
            area: geometry.area,
            origin: geometry.origin,
            top: geometry.top,
            scroll: geometry.scroll,
            line_height: geometry.line_height,
            follow: geometry.follow,
            wheeled: geometry.wheeled,
            ..Self::default()
        }
    }

    /// 最后一行的序号，未排版时为零。
    pub(crate) fn last_row(&self) -> u32 {
        let cached = self.cached.upgrade();
        let view = cached.as_deref().unwrap_or(self);
        view.rows
            .last()
            .copied()
            .unwrap_or(0)
            .max(view.laid_rows.saturating_sub(1))
    }

    fn in_row(&self, row: u32) -> &[(usize, f32)] {
        let start = self.rows.partition_point(|&r| r < row);
        let end = start + self.rows[start..].partition_point(|&r| r == row);
        &self.stops[start..end]
    }

    fn end(&self, row: u32) -> Option<(usize, f32)> {
        let i = self.ends.partition_point(|&(r, ..)| r < row);
        self.ends
            .get(i)
            .filter(|(r, ..)| *r == row)
            .map(|&(_, pos, x)| (pos, x))
    }

    /// 返回输入框内横坐标 `x`（逻辑像素）处最近的字素边界的字节偏移。
    pub fn position_at(&self, x: f32) -> usize {
        if let Some(view) = self.cached.upgrade() {
            return view.position_at(x);
        }
        let x = x - self.origin;
        self.stops
            .iter()
            .min_by(|a, b| (a.1 - x).abs().total_cmp(&(b.1 - x).abs()))
            .map_or(0, |&(pos, _)| pos)
    }

    /// 返回距输入框内点 `(x, y)`（逻辑像素坐标）最近的字素边界的字节偏移。
    ///
    /// 多行输入框先按 `y` 确定显示行，再在该行内按 `x` 查找；单行输入框只按 `x` 查找。
    pub fn position_at_point(&self, x: f32, y: f32) -> usize {
        if let Some(view) = self.cached.upgrade() {
            return view.position_at_point(x, y);
        }
        if self.rows.is_empty() || self.line_height <= 0.0 {
            return self.position_at(x);
        }
        let last = self.rows.last().copied().unwrap_or(0);
        let row = (((y - self.top) / self.line_height).floor().max(0.0) as u32).min(last);
        self.nearest_in_row(row, x - self.origin).unwrap_or(0)
    }

    /// 返回多行输入框中第 `row` 个显示行内距 `x`（相对文字起点，逻辑像素）最近的边界。
    fn nearest_in_row(&self, row: u32, x: f32) -> Option<usize> {
        self.in_row(row)
            .iter()
            .min_by(|a, b| (a.1 - x).abs().total_cmp(&(b.1 - x).abs()))
            .map(|&(pos, _)| pos)
    }

    /// 返回第 `row` 个显示行内距 `x` 最近的光标位置：（字节偏移，是否位于该行因折行而成的末尾）。
    ///
    /// 与 [`Self::nearest_in_row`] 相比多一个候选位置：该行因宽度不足而折行时的行尾。
    fn nearest_place(&self, row: u32, x: f32) -> Option<(usize, bool)> {
        if let Some(view) = self.cached.upgrade() {
            return view.nearest_place(row, x);
        }
        let inner = self.in_row(row).iter().map(|&(pos, at)| (pos, at, false));
        let end = self.end(row).map(|(pos, at)| (pos, at, true));
        inner
            .chain(end)
            .min_by(|a, b| (a.1 - x).abs().total_cmp(&(b.1 - x).abs()))
            .map(|(pos, _, end)| (pos, end))
    }

    /// 返回第 `row` 个显示行两端的光标位置：`forward` 为 `true` 时取行尾，否则取行首。
    ///
    /// 返回（字节偏移，是否位于该行因折行而成的末尾）；`row` 不存在时返回 `None`。
    fn row_edge(&self, row: u32, forward: bool) -> Option<(usize, bool)> {
        if let Some(view) = self.cached.upgrade() {
            return view.row_edge(row, forward);
        }
        if forward && let Some((pos, _)) = self.end(row) {
            return Some((pos, true));
        }
        let inner = self.in_row(row);
        let stop = if forward { inner.last() } else { inner.first() };
        stop.map(|&(pos, _)| (pos, false))
    }

    /// 返回多行输入框中 `pos` 所在的显示行号和该处的 x 坐标（逻辑像素，相对文字起点）。
    ///
    /// `pos` 不在字素边界上时取其后第一个边界。
    pub fn row_and_x(&self, pos: usize) -> Option<(u32, f32)> {
        if let Some(view) = self.cached.upgrade() {
            return view.row_and_x(pos);
        }
        let i = self.stops.partition_point(|&(p, _)| p < pos);
        Some((*self.rows.get(i)?, self.stops.get(i)?.1))
    }

    /// 返回字节偏移 `pos` 相对文字起点的 x 坐标（逻辑像素）。
    ///
    /// `pos` 没有恰好对应的字素边界时取其后第一个边界。
    pub fn x_of(&self, pos: usize) -> f32 {
        if let Some(view) = self.cached.upgrade() {
            return view.x_of(pos);
        }
        let i = self.stops.partition_point(|&(p, _)| p < pos);
        self.stops.get(i).or(self.stops.last()).map_or(0.0, |s| s.1)
    }
}

impl Default for TextField {
    fn default() -> Self {
        Self::with_filter(|_| true)
    }
}

/// 返回字素按词移动时所属的类别（取首个字符的类别）；连续的同类字素算一个词。
pub(crate) fn class_of(grapheme: &str) -> WordClass {
    grapheme.chars().next().map_or(WordClass::Punct, word_class)
}

impl TextField {
    /// 滚轮横向滚动单行输入框 `delta`（逻辑像素，正数露出后面的文字）。
    ///
    /// 下一帧绘制时限制在文字范围内。
    pub fn wheel_scroll(&mut self, delta: f32) {
        self.view.scroll += delta;
        self.view.wheeled = Some((self.caret(), self.text().len()));
    }

    /// 创建只接受 `accept` 返回 `true` 的字符的输入框。控制字符和换行符不接受（多行输入框见
    /// [`Self::multiline`]，制表符见 [`Self::keeping_tabs`]）。
    pub fn with_filter(accept: fn(char) -> bool) -> Self {
        Self {
            text: Buffer::Local(String::new()),
            alternatives: Box::default(),
            caret: 0,
            anchor: 0,
            accept,
            undo: Vec::new(),
            redo: Vec::new(),
            typing: false,
            history: History::default(),
            upstream: false,
            goal_x: None,
            view: FieldView::default(),
            multiline: false,
            tabs: false,
            masked: false,
        }
    }

    /// 保留键入、粘贴的文字中的制表符，例如查找缩进的代码时。绘制时制表符显示为空格。
    pub fn keeping_tabs(mut self) -> Self {
        self.tabs = true;
        self
    }

    /// 创建遮盖文字的输入框，用于密码和口令。
    pub fn masked() -> Self {
        Self {
            masked: true,
            ..Self::default()
        }
    }

    /// 是否遮盖文字。
    pub fn is_masked(&self) -> bool {
        self.masked
    }

    /// 创建多行输入框：文字中可以换行，粘贴的多行文字按原样保留（换行符统一为 `\n`）。
    pub fn multiline() -> Self {
        Self {
            multiline: true,
            ..Self::default()
        }
    }

    /// 是否为多行输入框。
    pub fn is_multiline(&self) -> bool {
        self.multiline
    }

    /// 返回光标所在的显示行号和 x 坐标（逻辑像素，相对文字起点），按上一次绘制时的几何计算。
    ///
    /// 光标位于折行处并显示在上一行末尾时，返回上一行的行号和行尾的坐标。输入框尚未绘制过、
    /// 或不是多行输入框时返回 `None`。
    pub fn caret_place(&self) -> Option<(u32, f32)> {
        if self.caret_upstream() {
            let cache = self.view.cached.upgrade();
            let ends = &cache.as_deref().unwrap_or(&self.view).ends;
            let i = ends.partition_point(|&(_, pos, _)| pos < self.caret);
            if let Some(&(row, pos, x)) = ends.get(i)
                && pos == self.caret
            {
                return Some((row, x));
            }
        }
        self.view.row_and_x(self.caret)
    }

    /// 光标位于折行处时是否显示在上一行的末尾。
    pub fn caret_upstream(&self) -> bool {
        self.upstream
    }

    /// 在多行输入框中把光标上移或下移一个显示行，见 [`Self::move_rows`]。
    pub fn move_vertical(&mut self, down: bool, extend: bool) -> bool {
        self.move_rows(if down { 1 } else { -1 }, extend)
    }

    /// 在多行输入框中把光标上移或下移一页：一页的行数为可见的整行数，至少一行。
    pub fn move_page(&mut self, down: bool, extend: bool) -> bool {
        let visible = if self.view.line_height > 0.0 {
            (self.view.area.h / self.view.line_height).floor().max(1.0) as i64
        } else {
            1
        };
        self.move_rows(if down { visible } else { -visible }, extend)
    }

    /// 在多行输入框中把光标移动 `delta` 个显示行：正数向下，负数向上。
    ///
    /// 连续移动时保持最初的 x 坐标。目标行超出第一行时光标移到文字开头，超出最后一行时移到
    /// 文字末尾。`extend` 为 `true` 时扩展选区。折行位置按上一次绘制时记录的几何计算。
    ///
    /// 返回光标是否移动。
    pub fn move_rows(&mut self, delta: i64, extend: bool) -> bool {
        let Some((row, x)) = self.caret_place() else {
            return false;
        };
        let before = (self.caret, self.upstream);
        let x = self.goal_x.unwrap_or(x);
        let last = self.view.last_row();
        let target = i64::from(row) + delta;
        if target < 0 {
            self.set_caret(0, extend);
        } else if target > i64::from(last) {
            self.set_caret(self.text.len(), extend);
        } else if let Some((pos, end)) = self.view.nearest_place(target as u32, x) {
            self.set_caret(pos, extend);
            self.upstream = end;
        }
        self.goal_x = Some(x);
        before != (self.caret, self.upstream)
    }

    /// 把光标移到文字开头（`forward` 为 `false`）或末尾；`extend` 为 `true` 时扩展选区。
    pub fn move_to_edge(&mut self, forward: bool, extend: bool) {
        let pos = if forward { self.text.len() } else { 0 };
        self.set_caret(pos, extend);
    }

    /// 返回光标所在行的行首（`forward` 为 `false`）或行尾：（字节偏移，是否位于折行而成的行尾）。
    ///
    /// 多行输入框绘制过之后按显示行计算；尚未绘制、或是单行输入框时按换行符划分的行计算。
    fn line_edge(&self, forward: bool) -> (usize, bool) {
        let place = self.caret_place().filter(|_| self.multiline);
        place
            .and_then(|(row, _)| self.view.row_edge(row, forward))
            .filter(|&(pos, _)| self.text.is_char_boundary(pos))
            .unwrap_or_else(|| (self.boundary(self.caret, Unit::Line, forward), false))
    }

    /// 页面输入框以共享文字开始编辑。
    pub(crate) fn shared(mut self, value: Arc<String>, limit: usize) -> Self {
        self.clear_undo();
        self.text = Buffer::Shared(value, limit);
        self
    }

    /// 组字覆盖选区时以选区起点为锚定位和滚动，绘制后恢复原有选区方向。
    pub(crate) fn with_selection_start<T>(&mut self, f: impl FnOnce(&mut Self) -> T) -> T {
        let (from, _) = self.selection();
        if self.caret == from {
            return f(self);
        }
        let (caret, anchor, upstream, goal_x) =
            (self.caret, self.anchor, self.upstream, self.goal_x);
        self.caret = from;
        self.anchor = caret;
        self.upstream = false;
        let out = f(self);
        self.caret = caret;
        self.anchor = anchor;
        self.upstream = upstream;
        self.goal_x = goal_x;
        out
    }

    /// 返回可交给后台编码的文字快照。
    pub(crate) fn snapshot(&self) -> Arc<String> {
        match &self.text {
            Buffer::Shared(value, _) => value.clone(),
            Buffer::Local(text) => Arc::new(text.clone()),
        }
    }

    fn invalidate_geometry(&mut self) {
        self.view.cached = Default::default();
        self.view.rows.clear();
        self.view.ends.clear();
        self.view.stops.clear();
        self.view.measured = None;
        self.view.follow = None;
        self.view.wheeled = None;
    }

    /// 使用共享文字替换页面输入框，保留撤销记录。
    pub(crate) fn set_shared(&mut self, value: Arc<String>) {
        self.cancel_deferred_edits();
        self.select_all();
        if self.text() != value.as_str() {
            let new = Buffer::Shared(value, self.limit());
            let old = std::mem::replace(&mut self.text, new);
            self.remember_edit(old);
            self.invalidate_geometry();
        }
        self.set_caret(self.text.len(), false);
    }

    pub(crate) fn field_value(&self) -> FieldValue {
        FieldValue {
            text: self.snapshot(),
            deferred_only: false,
            alternatives: self
                .alternatives
                .iter()
                .filter_map(|a| Some((a.edit.upgrade()?.applied.clone(), a.field.field_value())))
                .collect(),
        }
    }

    /// 在两种可能的文字上执行同一次按键。退格、分词和撤销均由原有编辑逻辑决定，
    /// 不根据最终字节位置推测用户删了什么，也不缓存无限增长的按键序列。
    pub(crate) fn edit(&mut self, edit: &dyn Fn(&mut Self) -> bool) -> (bool, bool) {
        if self.alternatives.is_empty() {
            return (edit(self), false);
        }
        let mut alternatives = std::mem::take(&mut self.alternatives);
        let (start, end) = self.selection();
        let len = self.text.len();
        let changed = edit(self);
        let mut deferred = false;
        for a in &mut alternatives {
            let left = end <= a.prefix && a.field.selection().1 == end;
            let (current, later) = a.field.edit(edit);
            if changed {
                // 两侧同位置的修改跟随所在的前缀或后缀。紧接粘贴键入时，两侧光标在后缀起点。
                let delta = self.text.len() as isize - len as isize;
                if left {
                    a.prefix = a.prefix.saturating_add_signed(delta);
                } else {
                    // 原选区可能仍在可见分支，文字分支已经用粘贴内容替换了它。
                    let tail = a.suffix.max(len - start);
                    a.suffix = tail.saturating_add_signed(delta);
                }
            }
            deferred |= current || later;
        }
        self.alternatives = alternatives;
        (changed, deferred)
    }

    pub(crate) fn cancel_deferred_edits(&mut self) {
        self.alternatives = Box::default();
    }

    pub(crate) fn begin_deferred_edit(&mut self, text: &str) -> Option<DeferredEdit> {
        let text = self.filtered(text, self.limit());
        if text.is_empty() {
            return None;
        }
        let edit = DeferredEdit(Arc::default());
        self.preview_paste(&edit, &text);
        Some(edit)
    }

    fn preview_paste(&mut self, edit: &DeferredEdit, text: &str) {
        let mut previous = std::mem::take(&mut self.alternatives).into_vec();
        previous.retain(|a| a.edit.strong_count() != 0);
        for a in &mut previous {
            a.field.preview_paste(edit, text);
        }
        let (from, to) = self.selection();
        let room = self.room(text);
        let end = text.char_indices().nth(room).map_or(text.len(), |(i, _)| i);
        if end != 0 {
            self.undo.retain(Snapshot::live);
            self.redo.retain(Snapshot::live);
            let view = std::mem::take(&mut self.view);
            let mut field = self.clone();
            self.view = view;
            let initial = if field.insert_filtered(&text[..end], false) {
                self.undo.push(Snapshot::Paste(Arc::downgrade(&edit.0)));
                self.typing = false;
                Some(field.snapshot())
            } else {
                None
            };
            previous.push(Alternative {
                edit: Arc::downgrade(&edit.0),
                initial,
                prefix: from,
                suffix: self.text.len() - to,
                field,
            });
        }
        self.alternatives = previous.into_boxed_slice();
    }

    /// 批次按发起顺序完成。选择文字分支时它已经包含其后的编辑和下一次粘贴。
    pub(crate) fn finish_deferred_edit(
        &mut self,
        edit: DeferredEdit,
        apply: bool,
    ) -> Option<FieldValue> {
        let at = self
            .alternatives
            .iter()
            .position(|a| a.edit.as_ptr() == Arc::as_ptr(&edit.0))?;
        let mut alternatives = std::mem::take(&mut self.alternatives).into_vec();
        let mut selected = alternatives.remove(at);
        self.alternatives = alternatives.into_boxed_slice();
        if !apply {
            return None;
        }
        edit.0.applied.store(true, Ordering::Relaxed);
        selected.field.view = std::mem::take(&mut self.view);
        *self = selected.field;
        self.invalidate_geometry();
        selected.initial.map(FieldValue::from)
    }

    /// 返回输入框的文字。
    pub fn text(&self) -> &str {
        &self.text
    }

    /// 返回光标位置（字节偏移）。
    pub fn caret(&self) -> usize {
        self.caret
    }

    /// 返回选区的（起点，终点）字节偏移，起点在前。
    pub fn selection(&self) -> (usize, usize) {
        (self.caret.min(self.anchor), self.caret.max(self.anchor))
    }

    /// 返回选区的文字；没有选区时返回空串。
    pub fn selected_text(&self) -> &str {
        let (from, to) = self.selection();
        &self.text[from..to]
    }

    /// 替换整个文字并全选，此后键入的文字替换选区；该操作可以撤销。
    ///
    /// 多行输入框会把 `\r\n` 和单独的 `\r` 统一为 `\n`（与 [`Self::insert`] 一致）。
    /// 文字与现有的相同时只全选，不记撤销步骤，也不清掉重做记录。
    pub fn set_text(&mut self, text: &str) {
        let text = if self.multiline {
            normalize_newlines(text)
        } else {
            std::borrow::Cow::Borrowed(text)
        };
        self.select_all();
        if text == self.text() {
            return;
        }
        self.replace_selection(&text, false);
        self.anchor = 0;
    }

    /// 清空撤销和重做记录，此前的修改不能再撤销。
    fn clear_undo(&mut self) {
        self.undo.clear();
        self.redo.clear();
        self.typing = false;
    }

    /// 鼠标位置来自当前可见文字。保留公共前后缀中的位置，跨过替换区的选择覆盖新内容。
    fn map_selection(&mut self) {
        for a in &mut self.alternatives {
            let before = &*self.text;
            let after = &mut a.field;
            if before == after.text() {
                after.anchor = self.anchor;
                after.caret = self.caret;
            } else {
                // 撤销、整段改写或两侧可用容量不同，实际一致的范围可能缩短。
                let prefix = before
                    .char_indices()
                    .zip(after.text.chars())
                    .take_while(|((i, x), y)| i + x.len_utf8() <= a.prefix && x == y)
                    .map(|((_, c), _)| c.len_utf8())
                    .sum::<usize>();
                let suffix = before
                    .char_indices()
                    .rev()
                    .zip(after.text[prefix..].chars().rev())
                    .take_while(|((i, x), y)| {
                        *i >= prefix && before.len() - i <= a.suffix && x == y
                    })
                    .map(|((_, c), _)| c.len_utf8())
                    .sum::<usize>();
                let map = |pos: usize| {
                    if pos <= prefix {
                        pos
                    } else {
                        after.text.len() - (before.len() - pos).min(suffix)
                    }
                };
                after.anchor = map(self.anchor);
                after.caret = map(self.caret);
            }
            after.typing = false;
            after.map_selection();
        }
    }

    /// 选中全部文字。
    pub fn select_all(&mut self) {
        for a in &mut self.alternatives {
            a.field.select_all();
        }
        self.anchor = 0;
        self.caret = self.text.len();
        self.typing = false;
        self.upstream = false;
        self.goal_x = None;
    }

    /// 选中 `pos` 所在的词（或一段连续的空白、标点）。
    pub fn select_word_at(&mut self, pos: usize) {
        let graphemes: Vec<_> = self.text.grapheme_indices(true).collect();
        // `pos` 在文字末尾时选中最后一个词。
        let Some(at) = graphemes
            .iter()
            .position(|&(start, g)| pos < start + g.len())
            .or(graphemes.len().checked_sub(1))
        else {
            return;
        };
        let class = class_of(graphemes[at].1);
        let same = |&&(_, g): &&(usize, &str)| class_of(g) == class;
        let first = at - graphemes[..at].iter().rev().take_while(same).count();
        let last = at + graphemes[at + 1..].iter().take_while(same).count();

        self.anchor = graphemes[first].0;
        self.caret = graphemes[last].0 + graphemes[last].1.len();
        self.map_selection();
        self.typing = false;
        self.upstream = false;
        self.goal_x = None;
    }

    /// 把光标移到 `pos`（字节偏移，来自鼠标点击）；`extend` 为 `true` 时保留选区的另一端。
    ///
    /// `pos` 来自上一次绘制时记录的字素边界。文字可能在该次绘制之后已经变化，因为键入和鼠标
    /// 事件在同一批事件中处理，期间没有重绘；`pos` 落在字符中间时退到该字符的开头，保证后续
    /// 按字节切分文字时不会 panic。
    pub fn set_caret(&mut self, pos: usize, extend: bool) {
        let mut pos = pos.min(self.text.len());
        while !self.text.is_char_boundary(pos) {
            pos -= 1;
        }
        self.caret = pos;

        if !extend {
            self.anchor = self.caret;
        }
        self.map_selection();

        self.typing = false;
        self.upstream = false;
        self.goal_x = None;
    }

    /// 按 `unit` 移动光标：`forward` 为 `true` 时朝文字末尾方向，否则朝开头方向。
    ///
    /// `extend` 为 `true` 时扩展选区。存在选区且不扩展选区时，按字符移动先把光标放到选区的
    /// 相应一端。多行输入框中按行移动以显示行为准：移到因折行而成的行尾时，光标显示在该行
    /// 末尾，不显示在下一行开头。
    pub fn move_caret(&mut self, unit: Unit, forward: bool, extend: bool) {
        if unit == Unit::Line {
            let (pos, end) = self.line_edge(forward);
            self.set_caret(pos, extend);
            self.upstream = end;
            return;
        }
        let (from, to) = self.selection();

        let target = if !extend && from != to && unit == Unit::Char {
            if forward { to } else { from }
        } else {
            self.boundary(self.caret, unit, forward)
        };

        self.set_caret(target, extend);
    }

    /// 键入或粘贴 `text`：按 `accept` 过滤后替换选区。
    ///
    /// 单行输入框只取第一个非空行；多行输入框保留换行符，`\r\n` 和单独的 `\r` 都转换为 `\n`。
    /// 制表符只在 [`Self::keeping_tabs`] 之后保留。
    ///
    /// 返回文字是否发生变化。
    pub fn insert(&mut self, text: &str) -> bool {
        let filtered = self.filtered(text, self.room(text));
        if filtered.is_empty() {
            return false;
        }
        let typing = self.caret == self.anchor && filtered.graphemes(true).nth(1).is_none();
        self.insert_filtered(&filtered, typing)
    }

    fn insert_filtered(&mut self, text: &str, typing: bool) -> bool {
        if text == self.selected_text() {
            self.set_caret(self.selection().1, false);
            return false;
        }
        self.replace_selection(text, typing)
    }

    fn limit(&self) -> usize {
        match self.text {
            Buffer::Shared(_, limit) => limit,
            Buffer::Local(_) => usize::MAX,
        }
    }

    /// 只在字节数可能超限时计数字符。先扣除未选中的部分，避免裁剪后缀或产生多余的撤销步骤。
    fn room(&self, text: &str) -> usize {
        let (from, to) = self.selection();
        if self.text.len() - (to - from) + text.len() <= self.limit() {
            return text.len();
        }
        self.limit()
            .saturating_sub(self.text[..from].chars().count() + self.text[to..].chars().count())
    }

    /// 异步粘贴也按操作发生时的选区应用与普通键入相同的过滤规则。
    fn filtered(&self, text: &str, limit: usize) -> String {
        let accept = self.accept;
        let tabs = self.tabs;
        let keep = |c: char| (c == '\t' && tabs) || (!c.is_control() && accept(c));
        if self.multiline {
            normalize_newlines(text)
                .chars()
                .filter(|&c| c == '\n' || keep(c))
                .take(limit)
                .collect()
        } else {
            // 含换行时取第一个非空行；不含换行时原样使用，键入的空格本身就是内容。
            let line = if text.contains(['\n', '\r']) {
                let mut lines = text.split(['\n', '\r']);
                lines.find(|l| !l.trim().is_empty()).unwrap_or_default()
            } else {
                text
            };
            line.chars().filter(|&c| keep(c)).take(limit).collect()
        }
    }

    /// 删除选区；没有选区时按 `unit` 删除一个单位（`forward` 为 `true` 时朝文字末尾方向，
    /// 否则朝开头方向）。
    ///
    /// 返回文字是否发生变化。
    pub fn delete(&mut self, unit: Unit, forward: bool) -> bool {
        if self.caret == self.anchor {
            self.anchor = match unit {
                Unit::Line => self.line_edge(forward).0,
                _ => self.boundary(self.caret, unit, forward),
            };
        }

        self.replace_selection("", false)
    }

    /// 用 `entries`（最旧的在前）换掉输入历史，结束翻阅历史的状态；超过上限时只留最新的。
    pub fn set_history(&mut self, entries: impl IntoIterator<Item = String>) {
        let mut entries: Vec<String> = entries.into_iter().filter(|e| !e.is_empty()).collect();
        let over = entries.len().saturating_sub(HISTORY_LIMIT);
        entries.drain(..over);
        self.history = History {
            entries,
            cursor: None,
        };
    }

    /// 把当前文字记入输入历史；查找、替换和关闭查找条时调用。
    pub fn remember(&mut self) {
        self.history.record(&self.text);
    }

    /// 是否正在翻阅输入历史（上一次修改文字来自 [`TextField::recall`]）。
    pub fn recalling(&self) -> bool {
        self.history.cursor.is_some()
    }

    /// 翻阅输入历史：`back` 为 `true` 时取更旧的一条，否则取更新的一条。
    ///
    /// 超过最新的一条时清空文字，光标放在末尾。该操作可以撤销。返回文字是否发生变化。
    pub fn recall(&mut self, back: bool) -> bool {
        let text = if back {
            self.history.previous(&self.text)
        } else {
            Some(self.history.next(&self.text))
        };

        match text {
            Some(text) if text != self.text() => {
                // `set_text` 会清除翻阅历史的下标，因此在调用前保存，调用后恢复。
                let cursor = self.history.cursor;
                self.set_text(&text);
                self.history.cursor = cursor;
                self.set_caret(self.text.len(), false);
                true
            }
            _ => false,
        }
    }

    /// 撤销一步；没有可撤销的内容时返回 `false`。
    pub fn undo(&mut self) -> bool {
        self.step(true)
    }

    /// 重做一步；没有可重做的内容时返回 `false`。
    pub fn redo(&mut self) -> bool {
        self.step(false)
    }

    /// 撤销或重做一步：从 `from` 栈取出快照，把当前状态压入 `to` 栈。
    fn step(&mut self, undo: bool) -> bool {
        let (from, to) = if undo {
            (&mut self.undo, &mut self.redo)
        } else {
            (&mut self.redo, &mut self.undo)
        };

        while from.last().is_some_and(|s| !s.live()) {
            from.pop();
        }
        let Some(snapshot) = from.pop() else {
            return false;
        };
        let Snapshot::Edit {
            text,
            caret,
            anchor,
            ..
        } = snapshot
        else {
            to.push(snapshot);
            return false;
        };
        let old = std::mem::replace(&mut self.text, text);
        Snapshot::push(to, old, self.caret, self.anchor);
        self.invalidate_geometry();
        self.caret = caret;
        self.anchor = anchor;
        self.typing = false;
        self.upstream = false;
        self.goal_x = None;
        true
    }

    /// 用 `text` 替换选区，光标停在新文字之后。
    ///
    /// `typing` 表示本次修改是键入单个字素；连续键入的内容合并为一步撤销。
    fn replace_selection(&mut self, text: &str, typing: bool) -> bool {
        self.replace(self.selection(), text, typing)
    }

    /// 整体改写文字，撤销时恢复改写前的选区。
    pub(crate) fn rewrite(&mut self, text: &str) -> bool {
        self.replace((0, self.text.len()), text, false)
    }

    fn remember_edit(&mut self, old: Buffer) {
        self.redo.clear();
        self.history.cursor = None;
        Snapshot::push(&mut self.undo, old, self.caret, self.anchor);
        let mut bytes: usize = self.undo.iter().map(Snapshot::bytes).sum();
        while self.undo.len() > 1 && (self.undo.len() > UNDO_LIMIT || bytes > UNDO_BYTES) {
            bytes -= self.undo.remove(0).bytes();
        }
    }

    fn replace(&mut self, (from, to): (usize, usize), text: &str, typing: bool) -> bool {
        if from == to && text.is_empty() {
            return false;
        }

        if !(typing && self.typing) {
            self.remember_edit(self.text.clone());
        }
        let buffer = match &mut self.text {
            Buffer::Local(value) => value,
            Buffer::Shared(value, _) => Arc::make_mut(value),
        };
        buffer.replace_range(from..to, text);
        self.invalidate_geometry();
        self.caret = from + text.len();
        self.anchor = self.caret;
        self.typing = typing;
        self.upstream = false;
        self.goal_x = None;
        true
    }

    /// 返回从 `pos` 起按 `unit` 移动一个单位后的字节偏移：`forward` 为 `true` 时朝文字末尾方向，
    /// 否则朝开头方向。
    ///
    /// `pos` 总在字符边界上（由 [`Self::set_caret`] 保证），按字节切片不会 panic。
    fn boundary(&self, pos: usize, unit: Unit, forward: bool) -> usize {
        let mut cursor = unicode_segmentation::GraphemeCursor::new(pos, self.text.len(), true);

        match (unit, forward) {
            (Unit::Line | Unit::Paragraph, true) if self.multiline => self.text[pos..]
                .find('\n')
                .map_or(self.text.len(), |i| pos + i),
            (Unit::Line | Unit::Paragraph, false) if self.multiline => {
                self.text[..pos].rfind('\n').map_or(0, |i| i + 1)
            }
            (Unit::Line | Unit::Paragraph, true) => self.text.len(),
            (Unit::Line | Unit::Paragraph, false) => 0,
            (Unit::Char, true) => cursor
                .next_boundary(&self.text, 0)
                .ok()
                .flatten()
                .unwrap_or(self.text.len()),
            (Unit::Char, false) => cursor
                .prev_boundary(&self.text, 0)
                .ok()
                .flatten()
                .unwrap_or(0),
            // 按词移动：先跳过空白类字素，再取同一类字素的末尾。
            (Unit::Word, true) => {
                let mut rest = self.text[pos..]
                    .grapheme_indices(true)
                    .skip_while(|&(_, g)| class_of(g) == WordClass::Space)
                    .peekable();
                let Some(&(_, first)) = rest.peek() else {
                    return self.text.len();
                };
                let class = class_of(first);
                rest.take_while(|&(_, g)| class_of(g) == class)
                    .last()
                    .map_or(self.text.len(), |(start, g)| pos + start + g.len())
            }
            (Unit::Word, false) => {
                let mut rest = self.text[..pos]
                    .grapheme_indices(true)
                    .rev()
                    .skip_while(|&(_, g)| class_of(g) == WordClass::Space)
                    .peekable();
                let Some(&(_, first)) = rest.peek() else {
                    return 0;
                };
                let class = class_of(first);
                rest.take_while(|&(_, g)| class_of(g) == class)
                    .last()
                    .map_or(0, |(start, _)| start)
            }
        }
    }
}

/// 将多行输入框文本中的 `\r\n` 和单独的 `\r` 统一为 `\n`。
fn normalize_newlines(text: &str) -> std::borrow::Cow<'_, str> {
    if text.contains('\r') {
        std::borrow::Cow::Owned(text.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        std::borrow::Cow::Borrowed(text)
    }
}

#[cfg(test)]
mod tests;
