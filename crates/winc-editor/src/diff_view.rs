//! 并排差异视图的数据：两侧的文本、各段改动、两侧各自的显示行，以及每段改动内的逐词标记。
//!
//! 两侧各自排列显示行，不插入占位空行：一段改动左侧占 `a` 行、右侧占 `b` 行，界面在两侧之间绘制
//! 连接带。滚动位置是两侧共用的坐标（[`DiffView::row_at`]）：未改动的内容两侧逐行对应，每段改动
//! 按行数较多的一侧计算。长段未改动的内容默认折叠，只保留改动前后各 [`CONTEXT`] 行。

use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;

use ropey::Rope;
use winc_core::Lines;
use winc_core::diff::{self, LineHunk};
use winc_core::text::{self, MAX_LINE_CHARS};
use winc_core::wrap::Breaks;
use winc_syntax::{Highlighter, Language};

use crate::document::starts_quoted;
use crate::editing::folding::line_breaks;
use crate::editing::scopes::{self, FoldRange, Scope, ScopeMemo};
pub use crate::git::{BlameSource, BlameVersion};

mod inline;
mod layout;
pub use inline::{InlineMarks, inline_marks, mark_span, marks_cover_line};

/// 改动前后各自保留的未改动行数（行）。
///
/// 取自调参：取值过小时，改动邻接的语句和块头被折叠，无法判断改动的上下文；取值过大时，长段未改动
/// 内容显示的行数随之增加，折叠节省的显示行变少。作用范围是每段改动两侧的未改动内容，只影响折叠
/// 后显示的行数，不参与两侧对齐的计算。
pub const CONTEXT: usize = 4;
/// 自动换行的行数上限（行）：任一侧的行数超过该值时不自动换行。
///
/// 依据实测：整篇断行约每 20 万行耗时 115 ms，每次编辑都要重新断行，行数更多时输入出现明显延迟。
pub const WRAP_LINES: usize = 200_000;

/// 差异的一侧。
#[derive(Debug)]
pub struct DiffSide {
    /// 显示在该侧上方的标题，例如「HEAD」「暂存区」「工作区」「磁盘上的版本」。
    pub title: String,
    /// 该侧的全部文本。
    pub text: Rope,
    /// 该侧对应的磁盘文件；内容不来自磁盘（某个提交、暂存区中的版本）时为 `None`。
    pub path: Option<PathBuf>,
    /// 该侧对应的版本中是否不存在该文件（尚未添加、已删除）。
    ///
    /// 为 `true` 时文本为空，标题已说明原因，界面不再显示「空文件」。
    pub missing: bool,
    /// 该侧可以逐行追溯时的来源；不是 Git 中的版本（比较两个文件、合并冲突）时为 `None`。
    pub blame: Option<BlameSource>,
    /// 语法着色的增量状态，绘制时推进。
    pub highlighter: Highlighter,
    /// 文字的版本号：右侧随工作区文件改变时加 1，使按内容缓存的结果失效。
    revision: u64,
    /// 粘滞滚动查找外层块时记录的结果，见 [`ScopeMemo`]。
    sticky_memo: ScopeMemo,
    /// 可折叠代码块的缓存：（文字版本号，Tab 宽度，块）。
    fold_cache: Option<(u64, usize, Arc<[FoldRange]>)>,
}

impl DiffSide {
    /// 用标题、文本和对应的文件创建一侧，按 `language` 着色。
    pub fn new(
        title: impl Into<String>,
        text: &str,
        path: Option<PathBuf>,
        language: &'static Language,
    ) -> DiffSide {
        DiffSide {
            title: title.into(),
            text: Rope::from_str(text),
            path,
            missing: false,
            blame: None,
            highlighter: Highlighter::new(language),
            revision: 0,
            sticky_memo: ScopeMemo::default(),
            fold_cache: None,
        }
    }

    /// 设置该侧对应的文件在该版本中是否不存在（见 [`DiffSide::missing`]）。
    pub fn with_missing(mut self, missing: bool) -> DiffSide {
        self.missing = missing;
        self
    }

    /// 设置逐行追溯的来源（见 [`BlameSource`]）；版本中不存在该文件时不追溯。
    pub fn with_blame(mut self, source: BlameSource) -> DiffSide {
        self.blame = (!self.missing).then_some(source);
        self
    }

    /// 文字的版本号：文字每变一次加 1。
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// 返回该侧自上而下显示 `rows` 各行时固定在顶部的块（从外层到内层，最多 `max` 个），以及
    /// 高亮是否已推算到位；参数与返回值的含义同 [`crate::Document::sticky_scopes`]。
    pub fn sticky_scopes(
        &mut self,
        rows: &[usize],
        partial: bool,
        max: usize,
        tab_width: usize,
    ) -> (Vec<Scope>, bool) {
        // 判断块是否在字符串中，需要 `rows` 及其下方 `SCAN_DOWN` 行的高亮状态，先推算到那里。
        let last = rows.last().copied().unwrap_or(0) + scopes::SCAN_DOWN;
        let settled = (self.highlighter).prepare(&self.text, last);
        let language = self.highlighter.language();
        let (text, highlighter) = (&self.text, &mut self.highlighter);
        let mut quoted = |line| starts_quoted(highlighter, text, line);
        let memo = self.sticky_memo.records(self.revision, tab_width);
        let found = scopes::sticky(
            text,
            language,
            rows,
            partial,
            max,
            tab_width,
            &mut quoted,
            memo,
        );
        if !settled {
            self.sticky_memo.discard();
        }
        (found, settled)
    }

    /// 返回包含第 `line` 行的块的层数，即该行显示在固定行下方时顶部固定的行数。
    pub fn scope_depth(&mut self, line: usize, tab_width: usize) -> usize {
        if line >= self.text.len_lines() {
            return 0;
        }
        let settled = (self.highlighter).prepare(&self.text, line);
        let language = self.highlighter.language();
        let (text, highlighter) = (&self.text, &mut self.highlighter);
        let mut quoted = |line| starts_quoted(highlighter, text, line);
        let memo = self.sticky_memo.records(self.revision, tab_width);
        let depth = scopes::depth(text, language, line, tab_width, &mut quoted, memo);
        if !settled {
            self.sticky_memo.discard();
        }
        depth
    }
}

/// 一侧的一个显示行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SideRow {
    /// 该侧的一行（或自动换行后的一段）。
    ///
    /// `hunk` 是该行所在的改动（`DiffView::hunks` 的下标）；未改动的行为 `None`。
    Line {
        /// 行号（从 0 起）。
        line: usize,
        /// 所在改动的下标。
        hunk: Option<usize>,
        /// 自动换行时的段号（从 0 起）；不换行时为 0。
        part: usize,
    },
    /// 折叠的一段未改动的行。
    ///
    /// `gap` 是未改动内容的段号（第一段改动之前为 0），`lines` 是该侧被折叠的行。
    /// 两侧同一段的行数相同。
    Fold {
        /// 未改动内容的段号（从 0 起）。
        gap: usize,
        /// 该侧被折叠的行。
        lines: Range<usize>,
    },
}

/// 左侧的下标（`old` 一侧）。
pub const LEFT: usize = 0;
/// 右侧的下标（`new` 一侧）。
pub const RIGHT: usize = 1;

/// 两侧比较的结果：各段改动、逐词标记、按块提交用的 key。
///
/// 只依赖两侧的文本，可以在后台计算后交给 [`DiffView::apply`]。
#[derive(Debug, Clone)]
pub struct Compared {
    hunks: Vec<LineHunk>,
    inline: Vec<Option<InlineMarks>>,
    keys: Vec<u64>,
    indent_heuristic: bool,
}

impl Compared {
    /// 比较 `old` 和 `new`（默认启用缩进启发式）。
    pub fn new(old: &Rope, new: &Rope) -> Compared {
        Self::new_with(old, new, true)
    }

    /// 比较 `old` 和 `new`，`indent_heuristic` 为真时按缩进启发式切分纯新增/纯删除。
    ///
    /// 按块提交用的 key 直接由比较时切分的行计算（切分方式同 `diff::pick_changes`），不必把每段
    /// 改动的每一行另行复制为 `String`。
    pub fn new_with(old: &Rope, new: &Rope, indent_heuristic: bool) -> Compared {
        let (a, b) = (old.to_string(), new.to_string());
        let hunks = diff::line_hunks_with(&a, &b, indent_heuristic);
        let inline = hunks.iter().map(|h| inline_marks(old, new, h)).collect();
        let (la, lb) = (diff::lines(&a), diff::lines(&b));
        let keys = hunks
            .iter()
            .map(|h| {
                diff::hunk_key(
                    la[h.old.clone()].iter().copied(),
                    lb[h.new.clone()].iter().copied(),
                )
            })
            .collect();
        Compared {
            hunks,
            inline,
            keys,
            indent_heuristic,
        }
    }

    /// 返回计算该结果时使用的缩进启发式开关。
    pub fn indent_heuristic(&self) -> bool {
        self.indent_heuristic
    }
}

/// 单栏时（以及并排且两侧按改动对齐时）滚动位置与各侧显示行之间的换算表。
///
/// 从差异中取出后单独持有：绘制时需要同时修改差异两侧的着色状态。
#[derive(Debug, Clone)]
pub struct UnifiedMap(Arc<[(f64, [f64; 2])]>);

impl UnifiedMap {
    /// 返回第 `side` 侧显示行 `row` 对应的滚动位置。
    ///
    /// 每段改动先排左侧的行，再排右侧的行。该侧在一段改动中没有行时，取该段改动的结尾。
    pub fn pos_of(&self, side: usize, row: f64) -> f64 {
        let i = self.0.partition_point(|k| k.1[side] <= row);
        if i % 2 == 1 {
            let (start, from) = self.0[i - 1];
            let (_, to) = self.0[i];
            let before = if side == RIGHT {
                to[LEFT] - from[LEFT]
            } else {
                0.0
            };
            return start + before + row - from[side];
        }
        let (at, last) = i
            .checked_sub(1)
            .map_or((0.0, 0.0), |i| (self.0[i].0, self.0[i].1[side]));
        at + row - last
    }

    /// 并排且两侧按改动对齐时（见 [`DiffView::aligned`]），第 `side` 侧显示行 `row` 的位置。
    ///
    /// 每段改动占两侧中较多的行数，两侧都从这一段的开头排起，较短的一侧在下面留空；改动之外
    /// 两侧逐行对应。
    pub fn aligned_pos(&self, side: usize, row: f64) -> f64 {
        let i = self.0.partition_point(|k| k.1[side] <= row);
        let (at, last) = i
            .checked_sub(1)
            .map_or((0.0, 0.0), |i| (self.0[i].0, self.0[i].1[side]));
        at + row - last
    }
}

/// 差异中只读一侧的选区，只支持选中和复制。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReadSelection {
    /// 所在的一侧：[`LEFT`] 或 [`RIGHT`]。
    pub side: usize,
    /// 起点和终点（该侧文本的字符偏移）。
    pub range: (usize, usize),
}

/// 图片差异中一侧的预览内容。
#[derive(Debug)]
pub enum ImageSide {
    /// 该版本没有这个文件。
    Missing,
    /// 该版本中的图片无法显示。
    Unavailable(String),
    /// 解码后的图片。
    Picture(winc_preview::image::Picture),
}

impl ImageSide {
    /// 返回解码成功的图片。
    pub fn picture(&self) -> Option<&winc_preview::image::Picture> {
        match self {
            Self::Picture(picture) => Some(picture),
            _ => None,
        }
    }
}

/// 图片文件的并排差异，按修改前、修改后的顺序保存。
#[derive(Debug)]
pub struct ImageDiff {
    /// 两个版本的图片。
    pub sides: [ImageSide; 2],
    /// 两个版本的文件内容完全相同。
    pub same: bool,
    /// 按适应窗格缩放；关闭时按原始像素尺寸定位。
    pub fit: bool,
}

/// 两个文件的比较来源。版本包含文档标识，关闭再打开时也能判断内容是否需要更新。
#[derive(Debug)]
pub struct FilePair {
    /// 左侧和右侧对应的文档路径。
    pub paths: [PathBuf; 2],
    /// 两侧当前显示内容的文档标识和版本，尚未关联文档时为 `None`。
    pub versions: [Option<(crate::DocumentId, u64)>; 2],
}

/// 并排差异视图。
#[derive(Debug)]
pub struct DiffView {
    /// 左侧：改动前的内容。
    pub old: DiffSide,
    /// 右侧：改动后的内容。
    pub new: DiffSide,
    /// 文件比较的两侧来源。
    pub file_pair: Option<FilePair>,
    /// 各段改动，按位置排列。
    pub hunks: Vec<LineHunk>,
    /// 每段改动的逐词标记，下标同 `hunks`；纯新增、纯删除、超过 `INLINE_LIMIT` 的改动为 `None`。
    pub inline: Vec<Option<InlineMarks>>,
    /// 两侧各自的显示行：`rows[LEFT]`、`rows[RIGHT]`。
    pub rows: [Vec<SideRow>; 2],
    /// 每段改动在两侧占用的显示行，下标同 `hunks`；该侧没有行时为插入位置上的空区间。
    pub hunk_rows: [Vec<Range<usize>>; 2],
    /// 各折叠行在两侧的显示行：（左侧，右侧），按位置排列。
    pub fold_rows: Vec<(usize, usize)>,
    /// 已展开、可以重新折叠的各段未改动内容：（段号，重新折叠后第一个隐藏的行在右侧的显示行）。
    ///
    /// 界面在该显示行上绘制收起标记。
    pub open_folds: Vec<(usize, usize)>,
    /// 滚动位置的分段点：（滚动位置，[左侧显示行，右侧显示行]）。改动的两端和两侧断行数
    /// 不同的未改动行各有分段点，见 [`DiffView::row_at`]。绘制时共享此表，避免逐帧复制。
    knots: Arc<[(f64, [f64; 2])]>,
    /// 各段改动的起始分段点在 `knots` 中的下标，结束点紧随其后。
    hunk_knots: Vec<usize>,
    /// 是否折叠长段未改动的内容。
    collapse: bool,
    /// 是否按缩进启发式切分纯新增/纯删除（`editor.diffIndentHeuristic`）。
    indent_heuristic: bool,
    /// 是否单栏显示：未改动的行只显示一次，每段改动先排左侧的行，再排右侧的行。
    unified: bool,
    /// 自动换行的（[左侧断行宽度，右侧断行宽度]，Tab 宽度），单位是显示列。
    /// 单栏时两侧使用较小宽度；不换行时为 `None`。
    wrap: Option<([usize; 2], usize)>,
    /// 是否用标签显示不可见的控制字符。
    render_controls: bool,
    /// 两侧共用的宽字符步进。
    advance: text::Advance,
    /// 最近一次跳转到的改动序号，以及跳转后的滚动位置。
    ///
    /// 滚动位置未变时，「上一处」「下一处」和当前序号按该记录计算：最后几段改动无法滚动到顶部
    /// （编辑区滚过末行时只保留四成屏高），按滚动位置计算会得到前一段；用户滚动后改按滚动位置
    /// 计算当前序号，不再使用该记录。
    pub focus: Option<(usize, f64)>,
    /// 已展开的未改动内容，元素是各段的段号。
    expanded: Vec<usize>,
    /// 收起的代码块，见 `code_folds` 模块。
    code_folds: Vec<code_folds::CodeFold>,
    /// 两侧被代码折叠隐藏的行，按开头排序、互不相交；排列显示行时由 `code_folds` 算出。
    code_hidden: [Vec<Range<usize>>; 2],
    /// 右侧需要保持显示的行；所在的未改动内容中只显示这些行，其余部分仍然折叠。
    ///
    /// 用「»」还原一段改动后，还原的行不再有改动，不应立即被折叠，也不应因此展开整段内容。
    pinned: Option<Range<usize>>,
    /// 已计算的最长一行的显示宽度缓存：（列宽规则，显示列数）。
    ///
    /// 内容不变时，滚动无需每次重新扫描全文。
    widest: std::cell::Cell<Option<(text::CellRule, usize)>>,
    /// 右侧内容所取自的文档版本号（[`crate::Document::revision`]）；右侧是磁盘内容时为
    /// `None`。
    ///
    /// 版本号变化时用 [`DiffView::set_new_text`] 重新比较。
    pub source: Option<u64>,
    /// 光标所在的文件侧。输入交给该侧对应的文档。
    pub editing: Option<usize>,
    /// 尚未交给源文档的选区。
    ///
    /// 没有时为 `None`。
    pub read_selection: Option<ReadSelection>,
    /// 每段改动的 [`diff::hunk_key`]，下标同 `hunks`：按块提交时据此识别取消勾选的改动。
    pub keys: Vec<u64>,
    /// 差异对应的仓库内文件路径（写法同仓库状态中的路径）；不是 Git 差异时为 `None`。
    ///
    /// 按块提交时据此找到提交视图中的文件。
    pub repo_path: Option<PathBuf>,
    /// 只读快照对应的文件路径，例如历史版本或与自身比较的文件（见 [`DiffView::file_path`]）。
    pub snapshot_path: Option<PathBuf>,
    /// 标题栏上方的提交说明条：差异来自日志里的提交时有。
    pub banner: Option<DiffBanner>,
    /// 提交说明条下面左侧文件栏展开时的宽度（逻辑像素）；没有文件栏时为 0。
    pub panel: f32,
    /// 文件栏露出的比例：收起为 0，展开为 1，展开、收起途中在两者之间。
    pub panel_shown: f32,
    /// 左、右两侧是否显示逐行追溯一栏（只有设置了 [`DiffSide::blame`] 的一侧能显示）。
    pub blamed: [bool; 2],
    /// 并排时两侧是否按改动对齐（见 [`UnifiedMap::aligned_pos`]），而不是在视口中线对齐。
    ///
    /// 每段改动在较短的一侧留空，整段内容不随滚动错位。多个文件的差异上下排在一起时总是如此，
    /// 单个文件的差异按设置（[`crate::Editor::diff_aligned`]）；[`DiffView::inherit`] 不沿用。
    pub aligned: bool,
    /// 图片文件的并排预览：两侧是修改前后的图片；文字差异时为 `None`。
    pub image: Option<Box<ImageDiff>>,
}

/// 差异标题栏上方的提交说明条的内容。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffBanner {
    /// 提交号，比较两个版本时是「旧…新」。
    pub version: String,
    /// 提交说明的第一行；比较两个版本时为空。
    pub subject: String,
    /// 作者和时间；比较两个版本时为空。
    pub detail: String,
}

impl DiffView {
    /// 比较 `old` 和 `new` 两侧，创建差异视图并排列两侧的显示行。
    ///
    /// 长段未改动的内容默认折叠。
    pub fn new(old: DiffSide, new: DiffSide) -> DiffView {
        Self::new_with(old, new, true)
    }

    /// 同 [`DiffView::new`]，按 `indent_heuristic` 决定是否启用缩进启发式。
    pub fn new_with(old: DiffSide, new: DiffSide, indent_heuristic: bool) -> DiffView {
        let Compared {
            hunks,
            inline,
            keys,
            ..
        } = Compared::new_with(&old.text, &new.text, indent_heuristic);
        let mut view = DiffView {
            old,
            new,
            file_pair: None,
            hunks,
            inline,
            rows: [Vec::new(), Vec::new()],
            hunk_rows: [Vec::new(), Vec::new()],
            fold_rows: Vec::new(),
            open_folds: Vec::new(),
            knots: Arc::from([]),
            hunk_knots: Vec::new(),
            collapse: true,
            indent_heuristic,
            unified: false,
            wrap: None,
            render_controls: true,
            advance: text::Advance::GRID,
            focus: None,
            expanded: Vec::new(),
            code_folds: Vec::new(),
            code_hidden: [Vec::new(), Vec::new()],
            pinned: None,
            widest: std::cell::Cell::new(None),
            source: None,
            editing: None,
            read_selection: None,
            keys,
            repo_path: None,
            snapshot_path: None,
            banner: None,
            panel: 0.0,
            panel_shown: 1.0,
            blamed: [false; 2],
            aligned: false,
            image: None,
        };
        view.layout();
        view
    }

    /// 把右侧替换为 `text`（编辑器中的修改）并重新比较。
    ///
    /// 改动的段数不变时，已展开的折叠保持展开。
    pub fn set_new_text(&mut self, text: Rope) {
        let compared = Compared::new_with(&self.old.text, &text, self.indent_heuristic);
        self.apply(text, compared);
    }

    /// 把右侧替换为 `text`；`compared` 是在后台针对同一份 `text` 计算的比较结果。
    pub fn apply(&mut self, text: Rope, compared: Compared) {
        self.replace_new(text);
        self.take_compared(compared);
    }

    /// 替换两侧中给出的一侧或两侧（`None` 的一侧不变）；`compared` 是在后台针对替换后的
    /// 两侧计算的比较结果。
    pub fn apply_sides(&mut self, old: Option<Rope>, new: Option<Rope>, compared: Compared) {
        if let Some(old) = old {
            self.replace_old(old);
        }
        if let Some(new) = new {
            self.replace_new(new);
        }
        self.take_compared(compared);
    }

    /// 把右侧的文本换成 `text`，更新高亮、折叠和固定显示的行，不重新比较。
    fn replace_new(&mut self, text: Rope) {
        let first = first_difference(&self.new.text, &text);
        self.new.highlighter.invalidate_from(first);
        self.new.sticky_memo.edited(self.new.revision, first);
        self.new.revision += 1;
        self.new.fold_cache = None;
        let delta = text.len_lines() as isize - self.new.text.len_lines() as isize;
        self.follow_code_edit(RIGHT, first, delta);
        // 固定显示的行随上方增删的行移动：改动始于其上方时整体移动，始于其中间时只移动下边界。
        // 按一处连续的修改估算（输入、粘贴、撤销均属此类），足以使这些行保持在原来的内容上。
        if let Some(pinned) = &mut self.pinned {
            let shift = |line: usize| line.saturating_add_signed(delta).max(first);
            if first < pinned.start {
                *pinned = shift(pinned.start)..shift(pinned.end);
            } else if first < pinned.end {
                pinned.end = shift(pinned.end).max(pinned.start);
            }
        }
        self.new.text = text;
        // 右侧已替换为编辑器中的内容，文件必然存在，即使内容为空。
        self.new.missing = false;
    }

    /// 把左侧替换为 `text` 并重新比较：左侧是暂存区的差异在暂存一段之后使用。
    pub fn set_old_text(&mut self, text: Rope) {
        let compared = Compared::new_with(&text, &self.new.text, self.indent_heuristic);
        self.replace_old(text);
        self.take_compared(compared);
    }

    /// 切换缩进启发式并按新开关重新比较两侧；开关未变时不做任何事。
    pub fn set_indent_heuristic(&mut self, on: bool) {
        if self.indent_heuristic == on {
            return;
        }
        self.indent_heuristic = on;
        let compared = Compared::new_with(&self.old.text, &self.new.text, on);
        self.take_compared(compared);
    }

    /// 返回当前视图使用的缩进启发式开关。
    pub fn indent_heuristic(&self) -> bool {
        self.indent_heuristic
    }

    /// 把左侧的文本换成 `text`，更新高亮和折叠，不重新比较。
    fn replace_old(&mut self, text: Rope) {
        let first = first_difference(&self.old.text, &text);
        self.old.highlighter.invalidate_from(first);
        self.old.sticky_memo.edited(self.old.revision, first);
        self.old.revision += 1;
        self.old.fold_cache = None;
        let delta = text.len_lines() as isize - self.old.text.len_lines() as isize;
        self.follow_code_edit(LEFT, first, delta);
        self.old.text = text;
        self.old.missing = false;
    }

    /// 采用一侧替换后的比较结果 `compared`：改动的段数变化时，已展开的折叠和聚焦的改动作废。
    fn take_compared(&mut self, compared: Compared) {
        if compared.hunks.len() != self.hunks.len() {
            self.expanded.clear();
            self.focus = None;
        }
        self.hunks = compared.hunks;
        self.inline = compared.inline;
        self.keys = compared.keys;
        self.widest.set(None);
        self.layout();
    }

    /// 沿用 `old` 的界面状态（重新比较后替换旧视图时使用）。
    ///
    /// 沿用光标是否在右侧、是否折叠等设置；改动的段数不变时，已展开的折叠保持展开。
    pub fn inherit(&mut self, old: &DiffView) {
        if self.image.is_some() {
            if self.file_path() == old.file_path()
                && let (Some(image), Some(old)) = (&mut self.image, &old.image)
            {
                image.fit = old.fit;
            }
            return;
        }
        self.editing = old.editing.filter(|&side| {
            self.side(side).path == old.side(side).path
                && self.editable_path(side) == old.editable_path(side)
        });
        self.pinned.clone_from(&old.pinned);
        // 选区所在一侧的文件和文本都未变时，选区仍然有效。
        self.read_selection = old.read_selection.filter(|s| {
            self.side(s.side).path == old.side(s.side).path
                && self.side(s.side).text == old.side(s.side).text
        });
        if self.repo_path.is_none() {
            self.repo_path.clone_from(&old.repo_path);
        }
        self.collapse = old.collapse;
        self.unified = old.unified;
        self.wrap = old.wrap;
        self.render_controls = old.render_controls;
        self.advance = old.advance;
        self.keep_blame(old);
        if old.hunks.len() == self.hunks.len() {
            self.expanded = old.expanded.clone();
        }
        self.keep_code_folds(old);
        self.layout();
    }

    /// 同一个标签换成这个差异时，沿用原差异 `old` 逐行追溯的开关：开着时两侧中能追溯的都打开。
    pub fn keep_blame(&mut self, old: &DiffView) {
        let on = old.blamed.contains(&true);
        self.blamed = [LEFT, RIGHT].map(|s| on && self.side(s).blame.is_some());
    }

    /// 是否用标签显示不可见的控制字符。
    pub fn render_controls(&self) -> bool {
        self.render_controls
    }

    /// 返回按 `tab_width` 与当前控制字符显示开关构成的列宽规则。
    pub fn cell_rule(&self, tab_width: usize) -> text::CellRule {
        text::CellRule::new(tab_width, self.render_controls).with_advance(self.advance)
    }

    /// 更新两侧的宽字符步进，并重新计算断行与滚动宽度。
    pub fn set_advance(&mut self, advance: text::Advance) {
        if self.advance != advance {
            self.advance = advance;
            self.widest.set(None);
            if self.wrap.is_some() {
                self.layout();
            }
        }
    }

    /// 设置是否用标签显示不可见的控制字符；开启自动换行时重新计算各行分段。
    pub fn set_render_controls(&mut self, on: bool) {
        if self.render_controls == on {
            return;
        }
        self.render_controls = on;
        self.widest.set(None);
        if self.wrap.is_some() {
            self.layout();
        }
    }

    /// 设置自动换行：`wrap` 是（[左侧断行宽度，右侧断行宽度]，Tab 宽度），单位是显示列，
    /// `None` 表示不换行。
    ///
    /// 任一侧超过 [`WRAP_LINES`] 行时不换行：每次编辑都要重新断行。设置变化时返回 `true`。
    pub fn set_wrap(&mut self, wrap: Option<([usize; 2], usize)>) -> bool {
        let lines = self.old.text.len_lines().max(self.new.text.len_lines());
        let wrap = wrap.filter(|_| lines <= WRAP_LINES);
        if self.wrap == wrap {
            return false;
        }
        self.wrap = wrap;
        self.layout();
        true
    }

    /// 第 `side` 侧自动换行的（断行宽度，Tab 宽度），单位是显示列；不换行时为 `None`。
    pub fn wrap(&self, side: usize) -> Option<(usize, usize)> {
        self.wrap.map(|(widths, tab)| {
            let width = if self.unified {
                widths[LEFT].min(widths[RIGHT])
            } else {
                widths[side]
            };
            (width, tab)
        })
    }

    /// 是否自动换行。
    pub fn is_wrapping(&self) -> bool {
        self.wrap.is_some()
    }

    /// 返回第 `side` 侧第 `line` 行的分段；不换行时只有一段。
    pub fn breaks(&self, side: usize, line: usize) -> Breaks {
        let text = if side == LEFT {
            &self.old.text
        } else {
            &self.new.text
        };
        match self.wrap(side) {
            Some((width, tab_width)) if line < text.len_lines() => {
                let gaps = winc_core::text::Gaps::NONE;
                let rule = self.cell_rule(tab_width);
                line_breaks(text, line, (width, rule), MAX_LINE_CHARS, gaps)
            }
            _ => Breaks::default(),
        }
    }

    /// 返回第 `side` 侧第 `line` 行第 `col` 个字符所在的显示行；该行被折叠时返回所在的折叠行。
    pub fn row_of_col(&self, side: usize, line: usize, col: usize) -> usize {
        let row = self.row_of(side, line);
        match self.rows[side].get(row) {
            Some(SideRow::Line { line: at, .. }) if *at == line => {
                row + self.breaks(side, line).row_of(col)
            }
            _ => row,
        }
    }

    /// 把第 `side` 侧显示行内的定点位置换算为整行的定点位置。
    ///
    /// 超出该段时停在该段最后一个字符之前，不进入下一段。
    pub fn line_x_units(&self, side: usize, row: usize, units: usize) -> usize {
        let (Some((_, tab_width)), Some(SideRow::Line { line, part, .. })) =
            (self.wrap(side), self.rows[side].get(row))
        else {
            return units;
        };
        let breaks = self.breaks(side, *line);
        if breaks.starts.is_empty() {
            return units;
        }
        let text = if side == LEFT {
            &self.old.text
        } else {
            &self.new.text
        };
        let chars: Vec<char> = text
            .line(*line)
            .chars()
            .take_while(|c| *c != '\n' && *c != '\r')
            .take(MAX_LINE_CHARS)
            .collect();
        let rule = self.cell_rule(tab_width);
        let range = breaks.range(*part, chars.len());
        let segment = text::RowX::of(
            &chars[range.clone()],
            breaks.indent_units(*part),
            rule,
            text::Gaps::NONE,
        );
        let mut col = range.start + segment.col_at(units);
        if range.end < chars.len() {
            col = col.min(range.end.saturating_sub(1).max(range.start));
        }
        text::text_units(chars[..col].iter().copied(), 0, rule)
    }

    /// 返回指定字符在差异显示行中的定点位置。
    pub fn row_x_units(&self, side: usize, line: usize, col: usize, tab_width: usize) -> usize {
        let text = &self.side(side).text;
        if line >= text.len_lines() {
            return 0;
        }
        let breaks = self.breaks(side, line);
        let slice = text.line(line);
        winc_core::wrap::row_units(
            slice,
            &breaks,
            col.min(slice.len_chars()),
            self.cell_rule(tab_width),
            text::Gaps::NONE,
        )
    }

    /// 返回右侧的显示行数。
    pub fn row_count(&self) -> usize {
        self.rows[RIGHT].len()
    }

    /// 返回可滚动的行数，即滚动位置的总长（见 [`DiffView::row_at`]）。
    ///
    /// 每段改动按行数较多的一侧计算，不只按右侧。
    pub fn scroll_rows(&self) -> usize {
        self.knots
            .last()
            .map_or(self.rows[RIGHT].len(), |&(pos, rows)| {
                (pos + (self.rows[RIGHT].len() as f64 - rows[RIGHT])).ceil() as usize
            })
    }

    /// 返回滚动位置 `pos` 对应的第 `side` 侧显示行（可以是小数）。
    ///
    /// 滚动位置是两侧共用的坐标：未改动的内容两侧逐行对应，每段改动占两侧中较多的行数，较短的
    /// 一侧按比例移动（为 0 行时保持不动）。如果只按右侧的行数滚动，左侧删除的长段在右侧只占
    /// 一个点，滚动时会被直接越过，超过半屏的部分无法显示。
    pub fn row_at(&self, side: usize, pos: f64) -> f64 {
        if self.unified {
            return self.unified_row_at(side, pos);
        }
        if self.aligned {
            return self.aligned_row_at(side, pos);
        }
        // 分段点按滚动位置排序：二分查找第一个不小于 `pos` 的分段点，在它与前一个之间插值。
        let i = self.knots.partition_point(|k| k.0 < pos);
        let from = self.knot(side, i);
        let Some(&(at, rows)) = self.knots.get(i) else {
            return from.1 + (pos - from.0);
        };
        let to = (at, rows[side]);
        let t = if to.0 > from.0 {
            (pos - from.0) / (to.0 - from.0)
        } else {
            1.0
        };
        from.1 + (to.1 - from.1) * t
    }

    /// 返回第 `i` 个分段点的前一个（滚动位置，第 `side` 侧的显示行）；`i` 为 0 时返回起点。
    fn knot(&self, side: usize, i: usize) -> (f64, f64) {
        i.checked_sub(1)
            .and_then(|i| self.knots.get(i))
            .map_or((0.0, 0.0), |&(at, rows)| (at, rows[side]))
    }

    /// 返回第 `side` 侧显示行 `row` 对应的滚动位置，是 [`DiffView::row_at`] 的逆运算。
    ///
    /// 该侧在一段改动中没有行（0 行）时取该段改动的开头。
    pub fn pos_of(&self, side: usize, row: f64) -> f64 {
        if self.unified {
            return self.unified_map().pos_of(side, row);
        }
        if self.aligned {
            return self.unified_map().aligned_pos(side, row);
        }
        // 每一侧的显示行同样随分段点递增：二分查找第一个不小于 `row` 的分段点。
        let i = self.knots.partition_point(|k| k.1[side] < row);
        let from = self.knot(side, i);
        let Some(&(at, rows)) = self.knots.get(i) else {
            return from.0 + (row - from.1);
        };
        let to = (at, rows[side]);
        if to.1 > from.1 {
            return from.0 + (row - from.1) / (to.1 - from.1) * (to.0 - from.0);
        }
        from.0
    }

    /// 计算滚动位置为 `pos`、可见 `visible` 行时第 `side` 侧的滚动位置（显示行）。
    ///
    /// 两侧在同一对齐点上对齐：滚过半屏后对齐点位于视图中间；距开头不足半屏时对齐点随之上移，
    /// 位于开头时对齐点在顶边，两侧都停在第一行。
    pub fn side_scroll(&self, side: usize, pos: f64, visible: f64) -> f64 {
        if self.shares_scroll() {
            return self.row_at(side, pos);
        }
        let anchor = pos.min(visible / 2.0).max(0.0);
        let center = self.row_at(side, pos + anchor);
        (center - anchor).clamp(0.0, self.rows[side].len() as f64)
    }

    /// 返回第 `side` 侧顶部显示 `row` 时的滚动位置，是 [`DiffView::side_scroll`] 的逆运算。
    ///
    /// 距开头不足半屏时对齐点随滚动移动，没有直接的反算公式，因此改用二分查找。
    pub fn pos_of_top(&self, side: usize, row: f64, visible: f64) -> f64 {
        if self.shares_scroll() {
            return self.pos_of(side, row);
        }
        let half = visible / 2.0;
        let pos = self.pos_of(side, row + half) - half;
        if pos >= half {
            return pos;
        }
        let (mut low, mut high) = (0.0, half.max(0.0));
        for _ in 0..24 {
            let mid = (low + high) / 2.0;
            if self.side_scroll(side, mid, visible) < row {
                low = mid;
            } else {
                high = mid;
            }
        }
        high
    }

    /// 是否为文字并排且两侧按改动对齐：[`DiffView::aligned`] 在单栏或图片差异时不起作用。
    pub fn is_aligned(&self) -> bool {
        self.image.is_none() && self.aligned && !self.unified
    }

    /// 两侧是否共用滚动位置：单栏只有一列，按改动对齐时两侧同高，都不在视图中线对齐。
    ///
    /// 此时一行到顶边的距离是 [`DiffView::pos_of`] 与滚动位置之差，包括其间留空的行。
    pub fn shares_scroll(&self) -> bool {
        self.is_unified() || self.is_aligned()
    }

    /// 返回滚动位置 `pos` 处有行的一侧，两侧都有时为右侧。
    ///
    /// 例如一段改动左侧 10 行、右侧 3 行：并排时后 7 行只有左侧有。
    pub fn side_at(&self, pos: f64) -> usize {
        if self.is_unified() {
            return self
                .unified_row(pos as usize)
                .map_or(RIGHT, |(side, _)| side);
        }
        let i = self.knots.partition_point(|k| k.0 <= pos);
        let (at, from) = self.knot(RIGHT, i);
        match self.knots.get(i) {
            Some((_, to)) if pos - at >= to[RIGHT] - from => LEFT,
            _ => RIGHT,
        }
    }

    /// 是否单栏显示。
    pub fn is_unified(&self) -> bool {
        self.image.is_none() && self.unified
    }

    /// 切换单栏显示与并排显示。
    ///
    /// 滚动位置的换算方式随之改变，调用方负责换算滚动位置。
    pub fn set_unified(&mut self, on: bool) {
        if self.image.is_none() && self.unified != on {
            self.unified = on;
            self.layout();
        }
    }

    /// 两侧按改动对齐时（[`DiffView::aligned`]），第 `side` 侧落在位置 `from..to` 之间的
    /// 显示行（含露出一部分的行）。
    pub fn aligned_rows(&self, side: usize, from: f64, to: f64) -> Range<usize> {
        let map = self.unified_map();
        let at = |row: usize| map.aligned_pos(side, row as f64);
        let len = self.rows[side].len();
        // 位置随行号递增：二分找第一个下沿超过 `from` 的行。
        let (mut start, mut hi) = (0, len);
        while start < hi {
            let mid = (start + hi) / 2;
            if at(mid) + 1.0 <= from {
                start = mid + 1;
            } else {
                hi = mid;
            }
        }
        let end = (start..len).find(|&row| at(row) >= to).unwrap_or(len);
        start..end
    }

    /// 返回单栏时滚动位置与各侧显示行之间的换算表。
    pub fn unified_map(&self) -> UnifiedMap {
        UnifiedMap(self.knots.clone())
    }

    /// 返回单栏第 `index` 个显示行（从 0 起）对应的（所在侧，该侧的显示行）。
    ///
    /// 未改动的行和折叠行计入右侧。超出最后一行时返回 `None`。
    pub fn unified_row(&self, index: usize) -> Option<(usize, usize)> {
        let pos = index as f64;
        let i = self.knots.partition_point(|k| k.0 <= pos);
        let (side, row) = if i % 2 == 1 {
            let (start, from) = self.knots[i - 1];
            let (_, to) = self.knots[i];
            let (old, offset) = (to[LEFT] - from[LEFT], pos - start);
            if offset < old {
                (LEFT, from[LEFT] + offset)
            } else {
                (RIGHT, from[RIGHT] + offset - old)
            }
        } else {
            let (at, row) = self.knot(RIGHT, i);
            (RIGHT, row + pos - at)
        };
        let row = row as usize;
        (row < self.rows[side].len()).then_some((side, row))
    }

    /// 返回单栏时滚动位置 `pos` 对应的第 `side` 侧显示行；位于另一侧的行上时取该侧的下一行。
    fn unified_row_at(&self, side: usize, pos: f64) -> f64 {
        let i = self.knots.partition_point(|k| k.0 <= pos);
        if i % 2 == 1 {
            let (start, from) = self.knots[i - 1];
            let (_, to) = self.knots[i];
            let (old, offset) = (to[LEFT] - from[LEFT], pos - start);
            return if side == LEFT {
                from[LEFT] + offset.min(old)
            } else {
                from[RIGHT] + (offset - old).max(0.0)
            };
        }
        let (at, row) = self.knot(side, i);
        row + pos - at
    }

    /// 返回两侧按改动对齐时（[`DiffView::aligned`]）滚动位置 `pos` 对应的第 `side` 侧显示行，
    /// 位于较短一侧的留空处时取该侧的下一行。
    fn aligned_row_at(&self, side: usize, pos: f64) -> f64 {
        let i = self.knots.partition_point(|k| k.0 <= pos);
        let (at, from) = self.knot(side, i);
        let row = from + pos - at;
        self.knots.get(i).map_or(row, |(_, to)| row.min(to[side]))
    }

    /// 返回滚动位置为 `pos`、可见 `visible` 行时，距顶边 `below` 行（可以是小数）处对应的
    /// 第 `side` 侧显示行。按改动对齐时，位于留空处取上下相邻的一行。
    pub fn row_under(&self, side: usize, pos: f64, visible: f64, below: f64) -> usize {
        let row = if self.unified {
            self.row_at(side, (pos + below).floor())
        } else if self.aligned {
            return self.aligned_row_under(side, pos, visible, below);
        } else {
            self.side_scroll(side, pos, visible) + below
        };
        row.floor().max(0.0) as usize
    }

    /// 两侧按改动对齐时的 [`DiffView::row_under`]。
    ///
    /// 位于较短一侧的留空处时，在上下相邻的两行中优先取露出的一行，都露出或都没有露出时取较近
    /// 的一行。下面是折叠行时取上面的一行。
    fn aligned_row_under(&self, side: usize, pos: f64, visible: f64, below: f64) -> usize {
        let at = pos + below;
        let row = self.aligned_row_at(side, at).floor().max(0.0) as usize;
        let i = self.knots.partition_point(|k| k.0 <= at);
        let (start, from) = self.knot(side, i);
        let Some(&(end, to)) = self.knots.get(i) else {
            return row;
        };
        // 留空从该侧在这一段的最后一行之下开始，到这一段的结尾。
        let gap = start + to[side] - from;
        let is_line = |row: usize| matches!(self.rows[side].get(row), Some(SideRow::Line { .. }));
        if at < gap || row == 0 || !is_line(row - 1) {
            return row;
        }
        let (above_shown, below_shown) = (gap > pos, end < pos + visible);
        let nearer_above = if above_shown == below_shown {
            at - gap < end - at
        } else {
            above_shown
        };
        let folded = matches!(self.rows[side].get(row), Some(SideRow::Fold { .. }));
        if folded || nearer_above { row - 1 } else { row }
    }

    /// 计算滚动位置为 `pos`、可见 `visible` 行时左侧的滚动位置，换算方式同
    /// [`DiffView::side_scroll`]。
    pub fn left_scroll(&self, pos: f64, visible: f64) -> f64 {
        self.side_scroll(LEFT, pos, visible)
    }

    /// 返回第 `side` 侧第 `line` 行所在的显示行；该行被折叠时返回所在的折叠行。
    ///
    /// 文件以换行符结尾时，末尾的空行不参与比较、没有对应的显示行，视为位于最后一个显示行之后。
    pub fn row_of(&self, side: usize, line: usize) -> usize {
        let line = self.visible_code_line(side, line);
        // 显示行按行号排序，因此使用二分查找：编辑时每帧都要按光标所在的行查找一次。
        self.rows[side].partition_point(|row| match row {
            SideRow::Line { line: l, .. } => *l < line,
            SideRow::Fold { lines, .. } => lines.end <= line,
        })
    }

    /// 返回右侧第 `line` 行所在的显示行，查找方式同 [`DiffView::row_of`]。
    pub fn row_of_new(&self, line: usize) -> usize {
        self.row_of(RIGHT, line)
    }

    /// 返回第 `side` 侧显示行 `row` 的行号；该显示行是折叠行或超出范围时返回 `None`。
    pub fn line_at(&self, side: usize, row: usize) -> Option<usize> {
        match self.rows[side].get(row)? {
            SideRow::Line { line, .. } => Some(*line),
            SideRow::Fold { .. } => None,
        }
    }

    /// 使右侧 `lines` 范围内的行（连同上下各 [`CONTEXT`] 行）保持显示，
    /// 所在未改动内容的其余部分仍然折叠。
    ///
    /// `lines` 为空时显示该位置上下各 [`CONTEXT`] 行。
    pub fn pin_new(&mut self, lines: Range<usize>) {
        self.pinned = Some(lines);
        self.layout();
    }

    /// 展开第 `side` 侧第 `line` 行所在的折叠；该行未被折叠时不做改动。
    pub fn reveal_line(&mut self, side: usize, line: usize) {
        if self.reveal_code_line(side, line) {
            self.layout();
        }
        let row = self.row_of(side, line);
        if let Some(SideRow::Fold { gap, .. }) = self.rows[side].get(row) {
            let gap = *gap;
            self.expand(gap);
        }
    }

    /// 返回第 `side` 侧。
    pub fn side(&self, side: usize) -> &DiffSide {
        if side == LEFT { &self.old } else { &self.new }
    }

    /// 返回第 `side` 侧（[`LEFT`] 或 [`RIGHT`]）的可变借用。
    pub fn side_mut(&mut self, side: usize) -> &mut DiffSide {
        if side == LEFT {
            &mut self.old
        } else {
            &mut self.new
        }
    }

    /// 可供编辑的一侧对应的文件。Git 的历史版本和暂存区没有可写的路径。
    pub fn editable_path(&self, side: usize) -> Option<&std::path::Path> {
        if self.side(side).missing {
            return None;
        }
        match &self.file_pair {
            Some(pair) => Some(&pair.paths[side]),
            None if side == RIGHT => self.new.path.as_deref(),
            None => None,
        }
    }

    /// 当前接收编辑命令的源文件。
    pub fn editing_path(&self) -> Option<&std::path::Path> {
        self.editable_path(self.editing?)
    }

    /// 返回只读一侧的光标：（所在侧，字符偏移），位于选区的终点。
    ///
    /// 没有选区，或该侧没有内容（文件不存在、已删除）时返回 `None`。
    pub fn read_caret(&self) -> Option<(usize, usize)> {
        let selection = self.read_selection?;
        let len = self.side(selection.side).text.len_chars();
        (len > 0).then(|| (selection.side, selection.range.1.min(len)))
    }

    /// 返回只读一侧选中的文本；没有选中内容时返回 `None`。
    pub fn read_selected(&self) -> Option<String> {
        let selection = self.read_selection?;
        let text = &self.side(selection.side).text;
        let (a, b) = selection.range;
        let (from, to) = (a.min(b), a.max(b).min(text.len_chars()));
        (from < to).then(|| text.slice(from..to).to_string())
    }

    /// 返回左侧第 `line` 行在右侧对应的行。
    ///
    /// 改动中的行按在该段中的位置对应，超出右侧该段时取其最后一行。右侧删除了该段时取删除处
    /// 的行。右侧不存在该文件时行号不变。
    pub fn new_line_of(&self, line: usize) -> usize {
        if self.new.missing {
            return line;
        }
        let at = self.hunks.partition_point(|h| h.old.end <= line);
        if let Some(h) = self.hunks.get(at).filter(|h| h.old.contains(&line)) {
            let last = h.new.end.saturating_sub(1).max(h.new.start);
            return (h.new.start + line - h.old.start).min(last);
        }
        match at.checked_sub(1).map(|i| &self.hunks[i]) {
            Some(h) => h.new.end + line - h.old.end,
            None => line,
        }
    }

    /// 返回第 `hunk` 段改动左侧的文本（含换行符），用于把右侧的该段还原。
    pub fn old_lines(&self, hunk: usize) -> String {
        let Some(h) = self.hunks.get(hunk) else {
            return String::new();
        };
        let mut out = String::new();
        for line in h.old.clone() {
            out.extend(self.old.text.line(line).chunks());
        }
        out
    }

    /// 是否有一侧完全为空：文件不在 `HEAD` 中（新文件）、已在工作区中删除，
    /// 或该版本本身是空文件。
    ///
    /// 此时整个文件是一处改动。
    pub fn one_side_empty(&self) -> bool {
        self.old.text.len_chars() == 0 || self.new.text.len_chars() == 0
    }

    /// 返回差异所比较的文件路径，供标签的图标和提示使用；没有对应文件时（如合并冲突两侧的
    /// 文本）返回 `None`。
    ///
    /// 依次取只读快照的路径、仓库文件的路径、右侧和左侧的文件路径。
    pub fn file_path(&self) -> Option<&std::path::Path> {
        (self.snapshot_path.as_deref())
            .or(self.repo_path.as_deref())
            .or(self.new.path.as_deref())
            .or(self.old.path.as_deref())
    }

    /// 返回差异所对应的磁盘文件：右侧的文件，右侧的内容不来自磁盘时取左侧的文件。
    ///
    /// 两侧的内容都不来自磁盘时（历史版本之间的差异、已删除的文件）返回 `None`。
    pub fn disk_path(&self) -> Option<&std::path::Path> {
        self.new.path.as_deref().or(self.old.path.as_deref())
    }

    /// 两侧是否没有改动；逐行比较时不区分换行符的写法，只有换行符不同时同样为 `true`。
    pub fn is_identical(&self) -> bool {
        match &self.image {
            Some(image) => image.same,
            None => self.hunks.is_empty(),
        }
    }

    /// 返回（新增行数，删除行数），即右侧改动中的行数与左侧改动中的行数。
    pub fn stats(&self) -> (usize, usize) {
        self.hunks.iter().fold((0, 0), |(add, del), h| {
            (add + h.new.len(), del + h.old.len())
        })
    }

    /// 是否折叠长段未改动的内容。
    pub fn collapses(&self) -> bool {
        self.collapse
    }

    /// 折叠长段未改动的内容、且各段并未全部逐段展开，标题栏上的开关据此显示「展开」。
    ///
    /// 可折叠的段已全部展开时为 `false`：此时界面上没有折叠的内容。
    pub fn shows_folds(&self) -> bool {
        self.collapse && (!self.fold_rows.is_empty() || self.open_folds.is_empty())
    }

    /// 设置是否折叠长段未改动的内容，返回切换前右侧显示行 `row` 的内容
    /// 在切换后所在的显示行，使视图保持在原处。
    pub fn set_collapse(&mut self, on: bool, row: usize) -> usize {
        self.refold(row, |view| {
            view.collapse = on;
            view.expanded.clear();
        })
    }

    /// 折叠全部未改动的长段，包括已逐段展开的；返回值同 [`Self::set_collapse`]。
    pub fn fold_all(&mut self, row: usize) -> usize {
        self.set_collapse(true, row)
    }

    /// 展开全部未改动的长段，各段仍可逐段重新折叠；返回值同 [`Self::set_collapse`]。
    pub fn unfold_all(&mut self, row: usize) -> usize {
        self.refold(row, |view| {
            view.collapse = true;
            view.expanded = (0..=view.hunks.len()).collect();
        })
    }

    /// 重新折叠已展开的第 `gap` 段未改动内容；返回值同 [`Self::set_collapse`]。
    pub fn fold(&mut self, gap: usize, row: usize) -> usize {
        self.refold(row, |view| view.expanded.retain(|g| *g != gap))
    }

    /// 展开第 `gap` 段未改动内容的折叠。
    pub fn expand(&mut self, gap: usize) {
        if !self.expanded.contains(&gap) {
            self.expanded.push(gap);
            self.layout();
        }
    }

    /// 返回折叠第 `gap` 段未改动内容时两侧被隐藏的行：`[左侧, 右侧]`，两侧行数相同。
    ///
    /// 该段不存在或长度不足以折叠时返回 `None`。不计固定显示的行。
    pub fn fold_lines(&self, gap: usize) -> Option<[Range<usize>; 2]> {
        if gap > self.hunks.len() {
            return None;
        }
        let (a, b) = match gap.checked_sub(1).map(|i| &self.hunks[i]) {
            Some(h) => (h.old.end, h.new.end),
            None => (0, 0),
        };
        let a_end = match self.hunks.get(gap) {
            Some(h) => h.old.start,
            None => line_total(&self.old.text),
        };
        let len = a_end - a;
        let head = if gap == 0 { 0 } else { CONTEXT };
        let tail = if gap == self.hunks.len() { 0 } else { CONTEXT };
        (len > head + tail + 1).then(|| [a + head..a + len - tail, b + head..b + len - tail])
    }

    /// 第 `gap` 段未改动内容是否已展开且可以重新折叠。
    pub fn is_open(&self, gap: usize) -> bool {
        self.open_folds.iter().any(|(g, _)| *g == gap)
    }

    /// 返回第 `side` 侧第 `line` 行所在的未改动内容的段号；该行位于某段改动中时返回 `None`。
    pub fn gap_of(&self, side: usize, line: usize) -> Option<usize> {
        let lines = |h: &LineHunk| {
            if side == LEFT {
                h.old.clone()
            } else {
                h.new.clone()
            }
        };
        let gap = self.hunks.partition_point(|h| lines(h).end <= line);
        (self.hunks.get(gap))
            .is_none_or(|h| line < lines(h).start)
            .then_some(gap)
    }

    /// 以 `change` 修改折叠状态并重新排列显示行，返回修改前右侧显示行 `row` 的内容在修改后所在的
    /// 显示行，使视图保持在原处。固定显示的行随之取消。
    fn refold(&mut self, row: usize, change: impl FnOnce(&mut Self)) -> usize {
        let anchor = match self.rows[RIGHT].get(row) {
            Some(SideRow::Line { line, .. }) => *line,
            Some(SideRow::Fold { lines, .. }) => lines.start,
            None => usize::MAX,
        };
        change(self);
        self.pinned = None;
        self.layout();
        self.row_of_new(anchor)
            .min(self.row_count().saturating_sub(1))
    }

    /// 返回右侧显示行 `row` 之后（不含）下一段改动的起始显示行；之后没有改动时返回 `None`。
    pub fn next_hunk(&self, row: usize) -> Option<usize> {
        self.hunk_rows[RIGHT]
            .iter()
            .map(|r| r.start)
            .find(|&r| r > row)
    }

    /// 返回右侧显示行 `row` 之前（不含）上一段改动的起始显示行；之前没有改动时返回 `None`。
    pub fn previous_hunk(&self, row: usize) -> Option<usize> {
        self.hunk_rows[RIGHT]
            .iter()
            .rev()
            .map(|r| r.start)
            .find(|&r| r < row)
    }

    /// 返回滚动位置为 `scroll`（见 [`DiffView::row_at`]）时的当前改动序号。
    ///
    /// 跳转后尚未滚动时为跳转到的改动，否则取屏幕第四行所在或之前最近的改动。没有改动时返回
    /// `None`。
    pub fn current_hunk(&self, scroll: f64) -> Option<usize> {
        match self.focus {
            Some((hunk, at)) if at == scroll && hunk < self.hunks.len() => Some(hunk),
            _ => self.hunk_at_pos(scroll.max(0.0) + 3.0),
        }
    }

    /// 返回滚动位置 `pos` 所在或之前最近的改动序号（从 0 起）；之前没有改动时返回 0。
    pub fn hunk_at_pos(&self, pos: f64) -> Option<usize> {
        if self.hunks.is_empty() {
            return None;
        }
        let n = self
            .hunk_knots
            .partition_point(|&i| self.knots[i].0 <= pos.floor());
        Some(n.saturating_sub(1))
    }

    /// 返回第 `hunk` 段改动开头的滚动位置。
    pub fn hunk_pos(&self, hunk: usize) -> f64 {
        self.hunk_knots.get(hunk).map_or(0.0, |&i| self.knots[i].0)
    }

    /// 返回第 `hunk` 段改动占用的滚动位置范围。
    pub fn hunk_span(&self, hunk: usize) -> Range<f64> {
        let end = self
            .hunk_knots
            .get(hunk)
            .map_or(0.0, |&i| self.knots[i + 1].0);
        self.hunk_pos(hunk)..end
    }

    /// 返回右侧显示行 `row` 所在或之前最近的改动序号（从 0 起）；之前没有改动时返回 0。
    pub fn hunk_at(&self, row: usize) -> Option<usize> {
        if self.hunks.is_empty() {
            return None;
        }
        let i = self.hunk_rows[RIGHT].partition_point(|r| r.start <= row);
        Some(i.saturating_sub(1))
    }

    /// 返回两侧最长一行的定点宽度，用于限制横向滚动。
    ///
    /// 按列宽规则缓存。
    pub fn widest_units(&self, tab_width: usize) -> usize {
        let rule = self.cell_rule(tab_width);
        if let Some((cached, units)) = self.widest.get()
            && cached == rule
        {
            return units;
        }
        let units = self.measure_widest_units(rule);
        self.widest.set(Some((rule, units)));
        units
    }

    fn measure_widest_units(&self, rule: text::CellRule) -> usize {
        let widest = |text: &Rope| {
            let mut widest = 0;
            let _ = text.visit_lines(0, text::MAX_LINE_BYTES, |_, _, content| {
                widest = widest.max(text::text_units(
                    content.chars().take(MAX_LINE_CHARS),
                    0,
                    rule,
                ));
                std::ops::ControlFlow::Continue(())
            });
            widest
        };
        widest(&self.old.text).max(widest(&self.new.text))
    }

    /// 把第 `side` 侧第 `line` 行的各段追加到 `rows`。
    fn push_line(&self, rows: &mut Vec<SideRow>, side: usize, line: usize, hunk: Option<usize>) {
        if self.code_hidden(side, line) {
            return;
        }
        let parts = self.breaks(side, line).rows();
        rows.extend((0..parts).map(|part| SideRow::Line { line, hunk, part }));
    }
}

/// 返回 `a` 与 `b` 第一处不同所在的行号（`a` 中）；完全相同时返回 `a` 末尾所在的行号。
fn first_difference(a: &Rope, b: &Rope) -> usize {
    let mut chars = 0;
    let (mut x, mut y) = (a.chunks(), b.chunks());
    let (mut ca, mut cb) = (x.next().unwrap_or(""), y.next().unwrap_or(""));
    loop {
        if ca.is_empty() {
            match x.next() {
                Some(c) => ca = c,
                None => break,
            }
            continue;
        }
        if cb.is_empty() {
            match y.next() {
                Some(c) => cb = c,
                None => break,
            }
            continue;
        }
        let n = ca.len().min(cb.len());
        let same = ca.as_bytes()[..n]
            .iter()
            .zip(&cb.as_bytes()[..n])
            .take_while(|(p, q)| p == q)
            .count();
        // 回退到字符边界后再统计字符数。
        let mut same = same;
        while !ca.is_char_boundary(same) {
            same -= 1;
        }
        chars += ca[..same].chars().count();
        if same < n {
            break;
        }
        ca = &ca[n..];
        cb = &cb[n..];
    }
    a.char_to_line(chars.min(a.len_chars()))
}

/// 返回参与比较的行数；文本以换行符结尾时，末尾的空行不计入（差分不把该空行视为一行）。
fn line_total(text: &Rope) -> usize {
    let count = text.len_lines();
    let trailing = text.len_chars() > 0 && matches!(text.char(text.len_chars() - 1), '\n' | '\r');
    if trailing || text.len_chars() == 0 {
        count - 1
    } else {
        count
    }
}

mod code_folds;

#[cfg(test)]
mod tests;
