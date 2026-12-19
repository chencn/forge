//! 侧栏的全局搜索面板：条件输入、后台搜索、结果列表和跨文件替换。
//!
//! [`GlobalSearch`] 保存输入框、选项、折叠状态和选中的行；搜索交给 [`ProjectSearch`] 在后台
//! 进行，结果按版本号增量更新到列表。替换前先在 [`ReplacePreview`] 中确认，再改写文件或已打开
//! 的文档。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use cpui_render::Rect;
use winc_core::text::line_slice;
use winc_editor::{
    DocumentId, LineMatch, ProjectSearch, Query, ReplacePreview, replace_in_document,
    replace_in_file, untitled_id,
};
use winc_i18n::t;

use super::*;
use crate::app::animation::Presence;
use crate::app::input::context_menu::MenuCommand;
use crate::layout::{PanelButton, PanelParts, PanelTool, RowAction, SidebarView};

mod motion;
mod open;
mod tree;

pub use motion::ResultMotion;
pub(crate) use tree::{ResultLayout, ResultTree};

/// 搜索条件变化之后到开始搜索之间的等待时间。
///
/// 取 300 ms：连续键入时只在停顿之后搜索一次，避免每输入一个字符就重新搜索整个目录。
pub const SEARCH_DELAY: Duration = Duration::from_millis(300);

/// 用方向键浏览结果时打开匹配的防抖间隔。
pub const BROWSE_DELAY: Duration = Duration::from_millis(75);

/// 结果列表中的一行：目录（以树形显示时），文件，或文件中的一处匹配。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResultRow {
    /// 目录行，参数为目录在树中的序号（见 [`ResultTree::dirs`]）。
    Dir(usize),
    /// 文件行，参数为文件在结果中的序号（从 0 起）。
    File(usize),
    /// 文件中的一处匹配，参数依次为文件序号和该文件内的匹配序号（均从 0 起）。
    Match(usize, usize),
}

impl ResultRow {
    /// 返回这一行所属文件在结果中的序号；目录行为 `None`。
    pub fn file(self) -> Option<usize> {
        match self {
            ResultRow::File(f) | ResultRow::Match(f, _) => Some(f),
            ResultRow::Dir(_) => None,
        }
    }
}

/// 跨文件替换的统计。
#[derive(Debug, Default)]
struct ReplaceTally {
    /// 有替换的文件数。
    files: usize,
    /// 替换的总处数。
    count: usize,
    /// 有替换且已打开的文件数：替换在文档中进行，尚未保存。
    opened: usize,
    /// 替换失败的文件，每项是文件名和原因（显示给用户的文字）。
    failed: Vec<String>,
}

impl ReplaceTally {
    /// 记录文件 `path` 的替换结果：成功时为替换的处数，失败时为原因；`open` 表示文件已打开。
    fn add(&mut self, path: &Path, result: Result<usize, String>, open: bool) {
        match result {
            Ok(n) => {
                self.files += usize::from(n > 0);
                self.count += n;
                self.opened += usize::from(open && n > 0);
            }
            Err(e) => {
                let name = winc_editor::display_name(path);
                let message = t!("workspace-replace-failed-file", name = name, error = e);
                self.failed.push(message);
            }
        }
    }
}

/// 全局搜索面板的状态。
pub struct GlobalSearch {
    /// 后台项目搜索引擎，同时保存搜索结果。
    pub engine: ProjectSearch,
    /// 查找输入框。
    pub query: TextField,
    /// 替换输入框。
    pub replace: TextField,
    /// 「包含」文件的 glob 输入框。
    pub include: TextField,
    /// 「排除」文件的 glob 输入框。
    pub exclude: TextField,
    /// 是否区分大小写。
    pub case_sensitive: bool,
    /// 是否全字匹配。
    pub whole_word: bool,
    /// 是否按正则表达式搜索。
    pub regex: bool,
    /// 是否也搜索被忽略的文件。
    pub include_ignored: bool,
    /// 是否只在打开的文件（包括未命名的文档）中搜索，见 `App::open_search_documents`。
    pub open_only: bool,
    /// 「包含」里的文件掩码是否暂不应用：输入框里的文字保留，再打开即恢复。
    pub mask_off: bool,
    /// 查找、替换输入框的文字折成的行数。
    pub field_lines: (usize, usize),
    /// 输入框高度的过渡：开始时查找、替换输入框的高度和时钟；不在过渡时为 `None`。
    pub field_motion: Option<(f32, f32, crate::app::animation::Clock)>,
    /// 替换行是否展开。
    pub replace_open: bool,
    /// 「包含」「排除」输入框是否展开。
    pub details_open: bool,
    /// 替换行展开、收起的动画。
    pub(in crate::app) replace_fx: Presence,
    /// 「包含」「排除」两行展开、收起的动画。
    pub(in crate::app) details_fx: Presence,
    /// 是否已记录初始的展开状态。
    ///
    /// 第一帧只记录两行是否展开，不播放动画：恢复上次会话时两行已处于展开状态。
    fx_primed: bool,
    /// 目录、文件折叠或展开的动画；不在动画中时为 `None`。
    pub motion: Option<ResultMotion>,
    /// 已折叠的目录和文件（绝对路径）。
    pub collapsed: HashSet<PathBuf>,
    /// 结果的显示方式：列表或树形，每帧绘制前按状态文件和设置更新（`App::sync_result_rows`）。
    pub(crate) layout: ResultLayout,
    /// 以树形显示时结果排成的树；以列表显示时为 `None`。
    pub(crate) tree: Option<ResultTree>,
    /// 结果列表的纵向滚动位置（逻辑像素）。
    pub scroll: f32,
    /// 选中的一行：文件路径和该文件中第几处匹配（`None` 表示文件行）；目录行是目录的路径。
    ///
    /// 按路径记录，搜索过程中陆续插入的文件不会使选中的行变成别的。
    pub selected: Option<(PathBuf, Option<usize>)>,
    /// 条件变化后开始搜索的时刻。
    pub due: Option<Instant>,
    /// 方向键浏览结果的防抖：截止时刻，以及其间是否换过选中项、到时需要打开。
    pub browse: Option<(Instant, bool)>,
    /// 正在后台写回磁盘的跨文件替换：接收统计结果的通道，以及开始替换时结果列表中的总处数。
    replacing: Option<(mpsc::Receiver<ReplaceTally>, usize)>,
    /// 正在后台替换的单个未打开文件：每个文件一个通道，接收路径和替换的处数（或失败的原因）。
    row_replacing: Vec<mpsc::Receiver<(PathBuf, Result<usize, String>)>>,
    /// 展开后的结果行；结果、显示方式或折叠状态变化时重新生成。
    rows: Vec<ResultRow>,
    /// 生成 `rows` 时结果的版本号和显示方式。
    rows_key: Option<(u64, ResultLayout)>,
    /// 替换预览用的正则，按搜索条件和替换文字缓存。
    preview: Option<(Query, String, ReplacePreview)>,
    /// 鼠标停着的文件行名字放不下时，这一行写全名（每帧绘制前计算）。
    pub(crate) overflow: Option<ResultOverflow>,
    /// 各文件行名字随鼠标展开、收回的过渡，与文件树相同，按文件路径区分。
    pub(crate) names: crate::app::TreeLabels,
    /// 「在编辑器中打开结果」生成的标签页对应的跳转表。
    pub(crate) result_editors: HashMap<DocumentId, SearchEditorLinks>,
}

/// 结果标签页对应的逐行跳转表。
///
/// 绑定创建时的文档版本号：文档被编辑后行号可能偏移，不再继续按旧行号跳转。
#[derive(Debug, Clone)]
pub(crate) struct SearchEditorLinks {
    pub revision: u64,
    pub lines: Vec<Option<SearchEditorTarget>>,
}

/// 结果标签页中一行对应的原始位置。
#[derive(Debug, Clone)]
pub(crate) struct SearchEditorTarget {
    /// 原始文件的路径；未命名文档为结果中的键。
    pub path: PathBuf,
    /// 原始文件中的行号（从 0 起）；为 `None` 时是文件分组标题行，只打开文件本身。
    pub line: Option<usize>,
    /// 结果行中原文起点的字符偏移（含行号前缀）；使用截断预览时为 `None`。
    pub text_col: Option<usize>,
}

impl Default for GlobalSearch {
    fn default() -> Self {
        Self {
            engine: ProjectSearch::default(),
            query: TextField::multiline().keeping_tabs(),
            replace: TextField::multiline().keeping_tabs(),
            include: TextField::default(),
            exclude: TextField::default(),
            case_sensitive: false,
            whole_word: false,
            regex: false,
            include_ignored: false,
            open_only: false,
            mask_off: false,
            field_lines: (0, 0),
            field_motion: None,
            replace_open: false,
            details_open: false,
            replace_fx: Presence::default(),
            details_fx: Presence::default(),
            fx_primed: false,
            motion: None,
            collapsed: HashSet::new(),
            layout: ResultLayout::default(),
            tree: None,
            scroll: 0.0,
            selected: None,
            due: None,
            browse: None,
            replacing: None,
            row_replacing: Vec::new(),
            rows: Vec::new(),
            rows_key: None,
            preview: None,
            overflow: None,
            names: crate::app::TreeLabels::default(),
            result_editors: HashMap::new(),
        }
    }
}

/// 搜索结果中写全名的文件行，见 [`GlobalSearch::overflow`]。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ResultOverflow {
    /// 第几个结果行（[`GlobalSearch::rows`] 的下标）。
    pub index: usize,
    /// 伸出侧栏的那一段；全名在侧栏里写得下、只需让开按钮时为 `None`。
    pub spill: Option<Rect>,
    /// 跟在全名之后的「替换」（替换行展开时才有）和「从结果中移除」按钮的终点位置。
    pub actions: (Option<Rect>, Rect),
}

/// 查找、替换输入框最多显示的行数（取自调参）；更长的文字在框内滚动。
const FIELD_MAX_LINES: usize = 6;
/// 查找、替换输入框每多一行增加的高度（逻辑像素），与折行的行高相同。
const FIELD_LINE: f32 = 20.0;

impl GlobalSearch {
    /// 返回查找、替换输入框当前的高度，过渡途中是过渡到的位置。
    pub(crate) fn field_heights(&self) -> (f32, f32) {
        let (query, replace) = self.settled_field_heights();
        self.field_motion
            .map_or((query, replace), |(from_q, from_r, clock)| {
                (clock.between(from_q, query), clock.between(from_r, replace))
            })
    }

    /// 返回查找、替换输入框按行数应有的高度。
    pub(crate) fn settled_field_heights(&self) -> (f32, f32) {
        let height = |lines: usize| {
            let extra = lines.clamp(1, FIELD_MAX_LINES) - 1;
            crate::layout::PANEL_FIELD + extra as f32 * FIELD_LINE
        };
        (height(self.field_lines.0), height(self.field_lines.1))
    }

    /// 「包含」里有文件掩码且正在应用。
    pub fn mask_applied(&self) -> bool {
        !self.mask_off && !self.include.text().is_empty()
    }

    /// 返回由输入框和选项组成的当前搜索条件。
    pub fn current_query(&self) -> Query {
        Query {
            text: self.query.text().to_owned(),
            case_sensitive: self.case_sensitive,
            whole_word: self.whole_word,
            regex: self.regex,
            include_ignored: self.include_ignored,
            include: if self.mask_off {
                String::new()
            } else {
                self.include.text().to_owned()
            },
            exclude: self.exclude.text().to_owned(),
            required: String::new(),
        }
    }

    /// 返回展开后的结果行。
    pub fn rows(&self) -> &[ResultRow] {
        &self.rows
    }

    /// 结果（后台新增文件、替换、移除）或显示方式变化时重新生成结果行。
    pub fn sync_rows(&mut self) {
        if self.rows_key != Some((self.engine.version(), self.layout)) {
            self.rebuild_rows();
        }
    }

    /// 返回替换行展开的比例：0 为收起，1 为完全展开，介于两者之间表示动画进行中。
    pub fn replace_share(&self) -> f32 {
        self.replace_fx.share(self.replace_open)
    }

    /// 返回「包含」「排除」两行展开的比例：0 为收起，1 为完全展开，介于两者之间表示动画进行中；
    /// 比例的计算方式与 [`Self::replace_share`] 相同。
    pub fn details_share(&self) -> f32 {
        self.details_fx.share(self.details_open)
    }

    /// 替换行或「包含」「排除」两行是否正在展开或收起。
    pub fn rows_moving(&self) -> bool {
        self.replace_fx.moving() || self.details_fx.moving()
    }

    /// 折叠状态变化后重新生成结果行。
    ///
    /// 进行中的折叠动画按旧的结果行绘制，因此重新生成结果行时同时取消该动画。
    pub fn rebuild_rows(&mut self) {
        self.motion = None;
        let key = (self.engine.version(), self.layout);
        // 树只在结果或显示方式变了时重排：折叠时目录的序号不变，动画沿用旧的结果行。
        if self.rows_key != Some(key) {
            self.sync_tree();
        }
        self.rows_key = Some(key);
        self.rows.clear();

        if self.tree.is_some() {
            self.push_tree_rows();
        } else {
            for (f, file) in self.engine.results.iter().enumerate() {
                self.rows.push(ResultRow::File(f));

                if !self.collapsed.contains(&file.path) {
                    self.rows
                        .extend((0..file.matches.len()).map(|m| ResultRow::Match(f, m)));
                }
            }
        }
        // 结果大幅减少（清空、更换查找内容）后不保留上一次的容量；结果陆续送达、行数增长时
        // 不收缩。
        if self.rows.len() * 4 < self.rows.capacity() {
            self.rows.shrink_to_fit();
        }
    }

    /// 返回选中的那一行在结果行中的序号；没有选中时返回 `None`。
    pub fn selected_row(&self) -> Option<usize> {
        let (path, m) = self.selected.as_ref()?;
        let row = match self.engine.results.iter().position(|r| &r.path == path) {
            Some(f) => match m {
                Some(m) => ResultRow::Match(f, *m),
                None => ResultRow::File(f),
            },
            None => {
                let dirs = &self.tree.as_ref()?.dirs;
                ResultRow::Dir(dirs.iter().position(|d| &d.path == path)?)
            }
        };
        self.rows.iter().position(|&r| r == row)
    }

    /// 选中第 `index` 个结果行；`index` 超出范围时清除选中。
    pub fn select_row(&mut self, index: usize) {
        self.selected = self.rows.get(index).and_then(|&row| {
            let path = self.row_path(row)?.to_path_buf();
            Some(match row {
                ResultRow::Match(_, m) => (path, Some(m)),
                ResultRow::Dir(_) | ResultRow::File(_) => (path, None),
            })
        });
    }

    /// 能折叠的各行的路径：文件，以树形显示时还有目录。
    fn foldable_paths(&self) -> impl Iterator<Item = &PathBuf> {
        let dirs = self.tree.as_ref().map_or(&[][..], |t| &t.dirs[..]);
        (self.engine.results.iter().map(|f| &f.path)).chain(dirs.iter().map(|d| &d.path))
    }

    /// 是否所有文件（以树形显示时还有目录）都已折叠；没有结果时为 `false`。
    pub fn all_collapsed(&self) -> bool {
        !self.engine.results.is_empty() && self.foldable_paths().all(|p| self.collapsed.contains(p))
    }

    /// 返回替换预览；搜索条件或替换文字变化时才重新编译正则。
    ///
    /// 还没有搜索过（没有查询条件）时返回 `None`。
    pub fn preview(&mut self) -> Option<&ReplacePreview> {
        let query = self.engine.query()?;
        let replacement = self.replace.text();
        let stale = self
            .preview
            .as_ref()
            .is_none_or(|(q, r, _)| q != query || r != replacement);

        if stale {
            let preview = ReplacePreview::new(query, replacement);
            self.preview = Some((query.clone(), replacement.to_owned(), preview));
        }

        self.preview.as_ref().map(|(_, _, p)| p)
    }

    /// 返回上一次 [`GlobalSearch::preview`] 算好的替换预览，不检查是否过时。
    ///
    /// 绘制结果列表时每帧先调用一次 `preview` 更新，各行再用它读出，不必每行比较一遍条件。
    pub fn cached_preview(&self) -> Option<&ReplacePreview> {
        self.preview.as_ref().map(|(_, _, p)| p)
    }
}

impl App {
    /// 返回侧栏中顶栏以下的区域，搜索面板绘制在这里。
    pub(crate) fn panel_rect(&self) -> Rect {
        let s = self.layout.sidebar;
        let top = self.layout.sidebar_header.y;
        Rect::new(s.x, top, s.w, (s.bottom() - top).max(0.0))
    }

    /// 返回搜索面板各部分的布局。
    pub(crate) fn panel_parts(&self) -> PanelParts {
        let g = &self.panels.global;
        // 搜完了没有结果时不写统计行，结果列表里居中写「没有找到结果」（`draw_empty_state`）。
        let summary =
            (!g.query.text().is_empty() && !self.no_search_results()) || g.engine.error().is_some();
        let (replace, details) = (g.replace_share(), g.details_share());
        PanelParts::new(
            self.panel_rect(),
            replace,
            details,
            summary,
            g.field_heights(),
            self.editor.workspace.is_some(),
        )
    }

    /// 记下查找、替换输入框折成的行数；变化时框高从当前高度过渡到新高度。
    pub(crate) fn set_search_field_lines(&mut self, lines: (usize, usize)) {
        if lines == self.panels.global.field_lines {
            return;
        }
        let settled = self.panels.global.settled_field_heights();
        let (from_q, from_r) = self.panels.global.field_heights();
        self.panels.global.field_lines = lines;
        // 行数变了、高度不变（超过最多行数之后）时不用过渡。
        if self.panels.global.settled_field_heights() == settled {
            return;
        }
        let clock = self.clock(crate::app::animation::TREE_ANIMATION);
        self.panels.global.field_motion = clock.map(|c| (from_q, from_r, c));
        self.clamp_results_scroll();
    }

    /// 在每帧绘制前检查替换行与「包含」「排除」两行的展开状态，变化时开始展开或收起的动画。
    ///
    /// 与 [`App::track_modules`] 相同，按上一帧的状态比较，切换开关的代码无需各自记录。
    pub(in crate::app) fn track_search_rows(&mut self) {
        let g = &self.panels.global;
        let changed = g.replace_fx.changed(g.replace_open) || g.details_fx.changed(g.details_open);
        let primed = std::mem::replace(&mut self.panels.global.fx_primed, true);
        let clock = if primed && changed {
            self.clock(TREE_ANIMATION)
        } else {
            None
        };
        let g = &mut self.panels.global;
        g.replace_fx.track(g.replace_open, clock);
        g.details_fx.track(g.details_open, clock);
    }

    /// 是否已搜索完成但没有任何结果，且没有出错。
    pub(crate) fn no_search_results(&self) -> bool {
        let g = &self.panels.global;
        !g.query.text().is_empty()
            && g.engine.total() == 0
            && !g.engine.is_running()
            && g.due.is_none()
            && g.engine.error().is_none()
    }

    /// 搜索控件是否正在显示：侧栏正在显示搜索视图。
    pub(crate) fn panel_shown(&self) -> bool {
        self.panels.sidebar.view == SidebarView::Search && self.layout.sidebar.right() > 0.0
    }

    /// 把侧栏切换到视图 `view`（文件树或搜索）。
    pub(in crate::app) fn set_sidebar_view(&mut self, view: SidebarView) {
        if self.panels.sidebar.view == view {
            return;
        }

        let from = std::mem::replace(&mut self.panels.sidebar.view, view);
        self.panels.sidebar.view_slide = self
            .clock(crate::app::animation::VIEW_SLIDE)
            .map(|clock| (from, clock));
        self.finish_name_input();
        self.relayout();

        // 切回文件树时，按设置定位从搜索中打开的当前文件，滚动文件树使其可见。
        if view == SidebarView::Files {
            self.clamp_tree_scroll();
            self.auto_reveal_active();
        }
        // 其他位置的状态和增删行数只在提交视图里看得见，看不见的时候没有读。
        if view == SidebarView::Commit {
            self.git_read_summaries();
            self.git_count_lines();
        }

        self.request_redraw();
    }

    /// 把侧栏切换到文件树，并把焦点交给文件树（`⇧⌘E`）。
    pub(in crate::app) fn show_files(&mut self) {
        self.set_sidebar_view(SidebarView::Files);

        if !self.panels.sidebar.visible {
            self.set_sidebar(true);
        }

        self.set_focus(Focus::Tree);
        self.request_redraw();
    }

    /// 把侧栏切换到搜索面板，并把焦点放进查找输入框（`⇧⌘F` / `⇧⌘H`）。
    ///
    /// 焦点在编辑区、有合适的选区（没有选区时为光标所在的词）时，用它作为查找内容（见
    /// [`Self::files_search_seed`]）。`replace` 为 `true` 时同时展开替换行；此时如果已有查找内容，
    /// 焦点放进替换输入框。没有打开目录时只在打开的文件中搜索。
    pub(in crate::app) fn open_global_search(&mut self, replace: bool) {
        let seed = self.files_search_seed();
        self.show_global_search(replace, seed);
    }

    /// 同 [`Self::open_global_search`]，查找内容换成 `seed`；为 `None` 时沿用上一次的查询并全选。
    ///
    /// 点击侧栏的搜索按钮时不预填：只是切到这一页。
    pub(in crate::app) fn show_global_search(&mut self, replace: bool, seed: Option<String>) {
        self.set_sidebar_view(SidebarView::Search);
        self.sync_search_history_fields();

        if !self.panels.sidebar.visible {
            self.set_sidebar(true);
        }

        if let Some(seed) = seed
            && seed != self.panels.global.query.text()
        {
            self.panels.global.query.remember();
            let q = self.panels.global.query.text().to_owned();
            self.record_search_history(&q);
            self.panels.global.query.set_text(&seed);
            self.global_changed(true);
        } else {
            self.panels.global.query.select_all();
        }

        if replace {
            self.panels.global.replace_open = true;
        }

        let focus = if replace && !self.panels.global.query.text().is_empty() {
            self.panels.global.replace.select_all();
            Focus::GlobalReplace
        } else {
            Focus::GlobalQuery
        };
        self.set_focus(focus);
        self.ime.field_preedit.clear();
        self.relayout();
        self.reset_blink();
        self.request_redraw();
    }

    /// 处理查找条件的变化：`now` 为 `true` 时立即搜索，否则等待 [`SEARCH_DELAY`] 之后再搜索。
    ///
    /// 查找内容删空时立即搜索：统计行随输入框清空而消失，结果列表须在同一帧清除，
    /// 避免延迟期间仍显示旧结果。
    pub(in crate::app) fn global_changed(&mut self, now: bool) {
        if now || self.panels.global.query.text().is_empty() {
            self.run_global_search();
        } else {
            self.panels.global.due = Some(Instant::now() + SEARCH_DELAY);
        }

        self.request_redraw();
    }

    /// 按输入框中的条件从头搜索整个目录，或只搜打开的文件（见 [`Self::searches_open_only`]）。
    pub(in crate::app) fn run_global_search(&mut self) {
        self.panels.global.due = None;

        let root = self.editor.root().map(Path::to_path_buf);
        let query = self.panels.global.current_query();

        // 有未保存修改的文档按内存中的内容搜索。
        let dirty = self.dirty_ropes();

        let proxy = self.link.proxy.clone();
        let wake = move || {
            if let Some(proxy) = &proxy {
                let _ = proxy.send_event(UserEvent::Searched);
            }
        };

        (self.panels.global.engine).set_extra_folders(self.extra_folders());
        if self.searches_open_only() {
            let (files, untitled) = self.open_search_documents();
            let engine = &mut self.panels.global.engine;
            engine.start_in_open(root.as_deref(), &query, files, untitled, wake);
        } else if let Some(root) = root {
            self.panels.global.engine.start(&root, &query, dirty, wake);
        }
        self.panels.global.scroll = 0.0;
        self.panels.global.selected = None;
        self.panels.global.rebuild_rows();
        self.request_redraw();
    }

    /// 文件被改名、移动或删除之后调用，有结果时按当前条件重新搜索一遍。
    ///
    /// 结果中仍记录着旧路径：点击会打开不存在的文件，替换也会作用到旧路径上。
    pub(in crate::app) fn files_changed_under_results(&mut self) {
        if self.panels.global.engine.query().is_some() {
            self.run_global_search();
        }
    }

    /// 处理后台搜索的进展：有新结果时重新生成结果行并重绘。
    ///
    /// 后台重新搜索一批文件后，选中的那一处可能已经不在结果中：改为选中原位置上的行，与替换、
    /// 移除结果之后相同（见 [`Self::after_results_changed`]）。
    pub(in crate::app) fn poll_global(&mut self) {
        let selected = self.panels.global.selected_row();
        if self.panels.global.engine.poll() {
            self.sync_result_rows();
            if let Some(index) = selected
                && self.panels.global.selected_row().is_none()
            {
                self.after_results_changed(index);
            }
            self.clamp_results_scroll();
            self.request_redraw();
        }
    }

    /// 返回结果列表的最大滚动位置（逻辑像素）；末尾多留一行（`TREE_ROW`）空白。
    pub(in crate::app) fn results_max_scroll(&self) -> f32 {
        let rows = self.panels.global.rows().len() as f32;
        ((rows + 1.0) * TREE_ROW - self.panel_parts().results.h).max(0.0)
    }

    fn clamp_results_scroll(&mut self) {
        self.panels.global.scroll = self
            .panels
            .global
            .scroll
            .clamp(0.0, self.results_max_scroll());
    }

    /// 返回窗口纵坐标 `y`（逻辑像素）处的结果行序号；没有对应的行时返回 `None`。
    pub(in crate::app) fn result_row_at(&self, y: f32) -> Option<usize> {
        let results = self.panel_parts().results;
        let index = ((y - results.y + self.panels.global.scroll) / TREE_ROW).floor();
        (index >= 0.0 && (index as usize) < self.panels.global.rows().len())
            .then_some(index as usize)
    }

    /// 返回第 `index` 个结果行的「替换」（替换行展开时才有）和「从结果中移除」按钮：写全名的
    /// 那一行在全名之后，其余在行的右端。
    pub(crate) fn result_actions(&self, index: usize) -> (Option<Rect>, Rect) {
        match self.panels.global.overflow {
            Some(overflow) if overflow.index == index => overflow.actions,
            _ => crate::layout::row_actions(
                self.result_row_rect(index),
                self.panels.global.replace_open,
            ),
        }
    }

    /// `y` 是否在写全名的结果行的高度内：该行覆盖在滚动条和分隔条之上。
    pub(crate) fn over_result_overflow_row(&self, y: f32) -> bool {
        self.panel_shown()
            && (self.panels.global.overflow)
                .map(|o| self.result_row_rect(o.index))
                .is_some_and(|row| (row.y..row.bottom()).contains(&y))
    }

    /// (`x`, `y`) 是否在写全名的结果行伸出侧栏的那一段内。
    pub(in crate::app) fn in_result_overflow(&self, x: f32, y: f32) -> bool {
        self.panel_shown()
            && (self.panels.global.overflow)
                .and_then(|o| o.spill)
                .is_some_and(|r| r.contains(x, y))
    }

    /// 返回第 `index` 个结果行在窗口中的矩形。
    pub(crate) fn result_row_rect(&self, index: usize) -> Rect {
        let results = self.panel_parts().results;
        let y = results.y + index as f32 * TREE_ROW - self.panels.global.scroll;
        Rect::new(results.x, y, results.w, TREE_ROW)
    }

    /// 滚动结果列表，使第 `index` 个结果行进入可见范围。
    pub(in crate::app) fn scroll_result_into_view(&mut self, index: usize) {
        let h = self.panel_parts().results.h;
        let y = index as f32 * TREE_ROW;
        let before = self.panels.global.scroll;
        self.panels.global.scroll = scroll_to_show(self.panels.global.scroll, y, y + TREE_ROW, h);
        self.clamp_results_scroll();
        self.glide_pane(ScrollTarget::Results, before);
    }

    /// 处理搜索面板上按钮 `button` 的点击。
    pub(in crate::app) fn press_panel_button(&mut self, button: PanelButton) {
        let g = &mut self.panels.global;

        match button {
            PanelButton::OpenFolder => self.pick_search_folder(),
            // 没有打开目录时这些按钮不显示或置灰：只能搜打开的文件，也没有对话框的范围。
            PanelButton::Ignored
            | PanelButton::OpenOnly
            | PanelButton::Tool(PanelTool::OpenDialog)
                if self.editor.workspace.is_none() => {}
            PanelButton::Tool(PanelTool::Refresh) => self.run_global_search(),
            PanelButton::Tool(PanelTool::Clear) => {
                g.engine.clear();
                g.query.remember();
                g.query.set_text("");
                g.rebuild_rows();
                g.selected = None;
                g.scroll = 0.0;
                g.due = None;
                self.set_focus(Focus::GlobalQuery);
            }
            PanelButton::Tool(PanelTool::OpenInEditor) => self.open_search_results_in_editor(),
            PanelButton::Tool(PanelTool::OpenDialog) => self.open_search_dialog_from_panel(),
            PanelButton::Tool(PanelTool::Layout) => self.toggle_search_tree(),
            PanelButton::Tool(PanelTool::CollapseAll) => self.toggle_all_results(),
            PanelButton::Expand => {
                g.replace_open = !g.replace_open;
                let focus = if g.replace_open {
                    Focus::GlobalReplace
                } else {
                    Focus::GlobalQuery
                };
                self.set_focus(focus);
            }
            PanelButton::History => self.open_search_history(true),
            PanelButton::Case => {
                g.case_sensitive = !g.case_sensitive;
                self.global_changed(true);
            }
            PanelButton::Word => {
                g.whole_word = !g.whole_word;
                self.global_changed(true);
            }
            PanelButton::Regex => {
                g.regex = !g.regex;
                self.global_changed(true);
            }
            PanelButton::Ignored => {
                g.include_ignored = !g.include_ignored;
                self.global_changed(true);
            }
            PanelButton::OpenOnly => {
                g.open_only = !g.open_only;
                self.global_changed(true);
            }
            PanelButton::Mask => {
                g.mask_off = !g.mask_off;
                self.global_changed(true);
            }
            PanelButton::Details => {
                g.details_open = !g.details_open;

                if g.details_open {
                    self.set_focus(Focus::GlobalInclude);
                }
            }
            PanelButton::ReplaceAll => self.ask_replace_all(),
        }

        self.clamp_results_scroll();
        self.reset_blink();
        self.request_redraw();
    }

    /// 弹出确认框，用户确认后执行全部替换。
    ///
    /// 未打开的文件会直接写回磁盘且无法撤销，因此须先确认；确认后经事件循环进入
    /// [`App::replace_all_confirmed`]。搜索未完成、结果被截断或不全、没有结果时不弹出确认框，
    /// 改为在状态栏提示原因。
    pub(in crate::app) fn ask_replace_all(&mut self) {
        let g = &self.panels.global;

        if g.replacing.is_some() {
            self.flash(t!("workspace-replace-all-busy"));
        } else if g.due.is_some() || g.engine.is_running() {
            self.flash(t!("workspace-replace-all-searching"));
        } else if g.engine.is_truncated() {
            self.flash(t!(
                "workspace-replace-all-too-many",
                max = winc_editor::MAX_RESULTS
            ));
        } else if g.engine.gave_up() {
            self.flash(t!("editor-replace-all-gave-up"));
        } else if g.engine.remote_failed() {
            self.flash(t!("workspace-replace-all-remote-failed"));
        } else if g.engine.total() == 0 {
            self.flash(t!("workspace-replace-all-nothing"));
        } else {
            self.confirm_replace_all();
        }

        self.request_redraw();
    }

    /// 弹出全部替换的确认框。
    ///
    /// 主文本写明文件数、匹配数和替换文字，说明文本提示操作无法撤销。
    /// 「替换」为默认按钮（`↩`），「取消」对应 `Esc`。
    fn confirm_replace_all(&mut self) {
        let total = self.panels.global.engine.total();
        if self.window.handle.is_some() {
            use crate::app::AlertButton;
            let files = self.panels.global.engine.results.len();
            let replacement = self.panels.global.replace.text();
            let message = if replacement.is_empty() {
                t!(
                    "workspace-replace-all-confirm-delete",
                    files = files,
                    total = total
                )
            } else {
                // 替换文字完整显示、不截短，便于用户核对；过长时提示框自动折行。
                t!(
                    "workspace-replace-all-confirm",
                    files = files,
                    total = total,
                    replacement = replacement
                )
            };
            let buttons = vec![
                AlertButton::new(t!("workspace-replace-all-button")),
                AlertButton::cancel(t!("common-cancel")),
            ];
            let warning = t!("workspace-replace-all-warning");
            self.show_alert(&message, warning, buttons, None, move |index, _| {
                (index == 0).then_some(UserEvent::ReplaceAllConfirmed(total))
            });
            return;
        }

        // 没有窗口（测试中）时直接替换。
        self.replace_all_confirmed(total);
    }

    /// 处理确认框上的全部替换确认。
    ///
    /// 仅当结果与弹出确认框时相同（期间没有重新搜索、总处数不变）时替换；
    /// 否则在状态栏说明原因，不替换用户未确认的结果。
    pub(in crate::app) fn replace_all_confirmed(&mut self, total: usize) {
        let g = &self.panels.global;
        if g.due.is_some() || g.engine.is_running() || g.engine.total() != total {
            self.flash(t!("workspace-replace-all-changed"));
            return;
        }
        self.replace_all_global();
    }

    /// 替换结果列表中剩余的全部匹配，在状态栏提示结果，之后重新搜索。
    ///
    /// 已打开的文件在文档中替换，在界面线程完成；没有打开的文件需要逐个读取、写回磁盘，文件数可达
    /// 数千个，在后台完成，结束后由 [`App::poll_replace_all`] 提示结果。
    pub(in crate::app) fn replace_all_global(&mut self) {
        let Some(query) = self.panels.global.engine.query().cloned() else {
            return;
        };
        // 只替换结果列表中剩余的匹配；用户已从结果中移除的不替换。结果替换完就作废（最后重新
        // 搜索），直接取走，不复制；引擎随即清空，结果行跟着重排，即使之后没能重新搜索也不会
        // 指向已取走的结果。
        let expected = self.panels.global.engine.total();
        let files_left = std::mem::take(&mut self.panels.global.engine.results);
        self.panels.global.engine.clear();
        self.panels.global.rebuild_rows();
        let replacement = self.panels.global.replace.text().to_owned();
        self.panels.global.replace.remember();

        let mut tally = ReplaceTally::default();
        let mut closed = Vec::new();
        for file in files_left {
            match self.document_at(&file.path) {
                Some(doc) => {
                    let result = replace_in_document(doc, &query, &replacement, &file.matches)
                        .map_err(str::to_owned);
                    tally.add(&file.path, result, true);
                }
                // 已经关闭的未命名文档没有可以替换的内容。
                None if untitled_id(&file.path).is_some() => {}
                None => closed.push(file),
            }
        }
        if closed.is_empty() {
            self.sync_lsp_documents();
            self.finish_replace_all(tally, expected);
            return;
        }

        let (sender, receiver) = mpsc::channel();
        self.panels.global.replacing = Some((receiver, expected));
        self.spawn_then(UserEvent::Replaced, move || {
            for file in &closed {
                let result = replace_in_file(&file.path, &query, &replacement, &file.matches);
                tally.add(&file.path, result, false);
            }
            let _ = sender.send(tally);
        });
    }

    /// 收取后台完成的替换，提示结果：单个文件的替换（[`App::replace_row`]）和跨文件替换。
    pub(in crate::app) fn poll_replace_all(&mut self) {
        let mut rows = Vec::new();
        self.panels
            .global
            .row_replacing
            .retain(|receiver| match receiver.try_recv() {
                Ok(done) => {
                    rows.push(done);
                    false
                }
                Err(mpsc::TryRecvError::Empty) => true,
                Err(mpsc::TryRecvError::Disconnected) => false,
            });
        for (path, result) in rows {
            self.row_replaced(path, result);
        }

        let Some((receiver, expected)) = &self.panels.global.replacing else {
            return;
        };
        let Ok(tally) = receiver.try_recv() else {
            return;
        };
        let expected = *expected;
        self.panels.global.replacing = None;
        self.finish_replace_all(tally, expected);
    }

    /// 提示跨文件替换的结果 `tally`，之后重新搜索；`expected` 是替换前结果列表中的总处数。
    fn finish_replace_all(&mut self, tally: ReplaceTally, expected: usize) {
        let ReplaceTally {
            files,
            count,
            opened,
            failed,
        } = tally;
        let mut message = t!("workspace-replace-all-done", files = files, count = count);

        if opened > 0 {
            message.push_str(&t!("workspace-replace-all-unsaved", opened = opened));
        }

        let stale = expected.saturating_sub(count);
        if failed.is_empty() && stale > 0 {
            message.push_str(&t!("workspace-replace-all-stale", stale = stale));
        }

        // 部分文件未能写入时在右上角提示，状态栏的消息容易错过。
        match failed.first() {
            Some(first) => {
                message.push_str(&t!(
                    "workspace-replace-all-failed",
                    count = failed.len(),
                    error = first.as_str()
                ));
                self.notify(NoticeKind::Warning, message);
            }
            None => self.flash(message),
        }
        self.run_global_search();
    }

    /// 替换文件 `path` 中 `matches` 对应的匹配：已打开的文件改在文档里，没有打开的写回磁盘。
    ///
    /// 成功时返回替换的处数，以及文件是否已打开。
    ///
    /// # Errors
    ///
    /// 替换失败时（例如文件无法读写）返回失败原因。
    fn replace_in_path(
        &mut self,
        path: &Path,
        query: &Query,
        replacement: &str,
        matches: &[LineMatch],
    ) -> Result<(usize, bool), String> {
        match self.document_at(path) {
            Some(doc) => replace_in_document(doc, query, replacement, matches)
                .map(|n| (n, true))
                .map_err(str::to_owned),
            None => replace_in_file(path, query, replacement, matches).map(|n| (n, false)),
        }
    }

    /// 替换第 `index` 个结果行：目录行替换其中各个文件剩余的全部匹配，文件行替换该文件中剩余的
    /// 全部匹配，匹配行只替换这一处。
    fn replace_row(&mut self, index: usize) {
        let Some(&row) = self.panels.global.rows().get(index) else {
            return;
        };
        let Some(query) = self.panels.global.engine.query().cloned() else {
            return;
        };
        let g = &self.panels.global;
        let targets: Vec<(PathBuf, Vec<LineMatch>, Option<usize>)> = match row {
            ResultRow::Match(f, m) => {
                let file = &g.engine.results[f];
                vec![(file.path.clone(), vec![file.matches[m].clone()], Some(m))]
            }
            ResultRow::Dir(_) | ResultRow::File(_) => (g.row_files(row).into_iter())
                .map(|f| &g.engine.results[f])
                .map(|file| (file.path.clone(), file.matches.clone(), None))
                .collect(),
        };
        let replacement = self.panels.global.replace.text().to_owned();
        for (path, matches, m) in targets {
            self.replace_matches((&query, &replacement), path, matches, m);
        }
        self.after_results_changed(index);
    }

    /// 替换文件 `path` 中的 `matches`：`m` 是只替换其中一处时它的序号。
    ///
    /// 已打开的文件在文档中替换。没有打开的文件需要读取、替换并写回磁盘（最大可达 4 GB），
    /// 在后台进行：这些匹配先从结果中移除，完成后由 [`App::row_replaced`] 提示结果，
    /// 并在后台重新搜索该文件。
    fn replace_matches(
        &mut self,
        (query, replacement): (&Query, &str),
        path: PathBuf,
        matches: Vec<LineMatch>,
        m: Option<usize>,
    ) {
        if self.document_at(&path).is_none() {
            // 已经关闭的未命名文档：没有可以替换的内容，移出结果。
            if untitled_id(&path).is_some() {
                self.panels.global.engine.remove_file(&path);
                return;
            }
            match m {
                None => self.panels.global.engine.remove_file(&path),
                Some(m) => self.panels.global.engine.remove_match(&path, m),
            }
            let (sender, receiver) = mpsc::channel();
            self.panels.global.row_replacing.push(receiver);
            let (query, replacement) = (query.clone(), replacement.to_owned());
            self.spawn_then(UserEvent::Replaced, move || {
                let result = replace_in_file(&path, &query, &replacement, &matches);
                let _ = sender.send((path, result));
            });
            return;
        }
        let result = self
            .replace_in_path(&path, query, replacement, &matches)
            .map(|(n, _)| n > 0);

        match result {
            Ok(true) => {}
            Ok(false) => self.flash(t!("workspace-replace-stale")),
            Err(e) => self.notify(
                NoticeKind::Error,
                t!("workspace-replace-failed", error = e.to_string()),
            ),
        }

        // 只重新搜索这一个文件，避免结果列表被整个清空再重建。
        let rope = self.result_rope(&path);
        self.panels.global.engine.refresh_file(&path, rope.as_ref());
    }

    /// 后台替换完没有打开的文件 `path`：替换失败或匹配已经过时时提示，之后在后台重新搜索该文件。
    fn row_replaced(&mut self, path: PathBuf, result: Result<usize, String>) {
        match result {
            Ok(0) => self.flash(t!("workspace-replace-stale")),
            Ok(_) => {}
            Err(e) => self.notify(NoticeKind::Error, t!("workspace-replace-failed", error = e)),
        }
        self.panels.global.engine.refresh_files([(path, None)]);
        self.request_redraw();
    }

    /// 把第 `index` 个结果行从结果中移除（不改文件），用于全部替换前排除不想修改的位置；目录行
    /// 移除其中的各个文件。
    pub(in crate::app) fn dismiss_row(&mut self, index: usize) {
        let Some(&row) = self.panels.global.rows().get(index) else {
            return;
        };
        let g = &mut self.panels.global;
        let paths: Vec<PathBuf> = (g.row_files(row).into_iter())
            .map(|f| g.engine.results[f].path.clone())
            .collect();
        for path in paths {
            match row {
                ResultRow::Match(_, m) => g.engine.remove_match(&path, m),
                ResultRow::Dir(_) | ResultRow::File(_) => g.engine.remove_file(&path),
            }
        }

        self.after_results_changed(index);
    }

    /// 处理 `paths` 中的文件在磁盘上的变化（被其他程序修改或删除）。
    ///
    /// 只重新搜索结果中包含的文件，已删除的从结果中移除。不在结果中的文件（包括新建的文件
    /// 和内容改变后才匹配的文件）不处理，需要时由用户手动重新搜索。重新搜索在后台进行，搜完
    /// 由 [`Self::poll_global`] 更新结果列表；整体搜索进行中时不处理，规则见
    /// [`winc_editor::ProjectSearch::refresh_files`]。
    pub(super) fn results_touched(&mut self, paths: &[PathBuf]) {
        // 切换分支时一次可能变化上千个文件，结果中也可能有上千个文件：用集合查找，避免逐对比较。
        let in_results: HashSet<&Path> = self
            .panels
            .global
            .engine
            .results
            .iter()
            .map(|f| f.path.as_path())
            .collect();
        let touched: Vec<PathBuf> = paths
            .iter()
            .filter(|p| in_results.contains(p.as_path()))
            .cloned()
            .collect();
        if touched.is_empty() {
            return;
        }
        let files: Vec<_> = touched
            .into_iter()
            .map(|path| {
                let rope = self.dirty_rope(&path);
                (path, rope)
            })
            .collect();
        self.panels.global.engine.refresh_files(files);
        self.request_redraw();
    }

    /// 结果行数变化之后：重新生成结果行，并选中原位置（序号 `index`，超出时取最后一行）上的行。
    fn after_results_changed(&mut self, index: usize) {
        self.panels.global.rebuild_rows();
        let rows = self.panels.global.rows().len();

        if rows == 0 {
            self.panels.global.selected = None;
        } else {
            self.panels.global.select_row(index.min(rows - 1));
        }

        self.clamp_results_scroll();
        self.request_redraw();
    }

    /// 处理对第 `index` 个结果行的单击：目录、文件行折叠或展开（按住 ⌥ 时目录里的各级一起），
    /// 匹配行打开文件并选中该处。
    pub(in crate::app) fn click_result(&mut self, index: usize, double: bool) {
        self.set_focus(Focus::Results);
        self.panels.global.select_row(index);

        match self.panels.global.rows().get(index) {
            Some(&ResultRow::Dir(_) | &ResultRow::File(_)) => {
                let collapse = !self.result_row_collapsed(index);
                let deep = self.pointer.modifiers.alt_key();
                self.fold_result_row(index, collapse, deep);
            }
            Some(&ResultRow::Match(..)) => self.open_result(index, double, double),
            None => {}
        }

        self.request_redraw();
    }

    /// 打开第 `index` 个结果行所在的文件；是匹配行时选中该处（见 [`App::select_target`]）并滚动
    /// 到中间。
    ///
    /// `focus_editor` 为 `false` 时焦点留在结果列表。`keep` 为 `false` 且启用了预览标签时在预览
    /// 标签中打开：逐条查看结果时复用同一个标签；双击、回车和菜单命令在普通标签中打开。
    pub(in crate::app) fn open_result(&mut self, index: usize, focus_editor: bool, keep: bool) {
        let Some(&row) = self.panels.global.rows().get(index) else {
            return;
        };
        // 目录行没有可以打开的文件。
        let Some(f) = row.file() else {
            return;
        };
        let file = &self.panels.global.engine.results[f];
        let path = file.path.clone();
        let target = match row {
            ResultRow::Match(_, m) => file.matches.get(m).map(|m| (m.line, m.cols.clone())),
            ResultRow::Dir(_) | ResultRow::File(_) => None,
        };

        let then = move |app: &mut App| {
            let Some((line, cols)) = target else {
                return;
            };
            app.center_line(line);

            if let Some(doc) = app.editor.active() {
                let text = doc.text();
                let line = line.min(text.line_count().saturating_sub(1));
                let start = text.line_start(line);
                let len = text.line_len(line);
                // 跨行匹配的结尾超出所在行，因此结尾位置不按行长截断。
                let end = (start + cols.end).min(text.end_pos());
                app.select_target(start + cols.start.min(len), end);
            }
        };
        if untitled_id(&path).is_some() {
            self.open_untitled_result(&path, then);
        } else if keep {
            self.open_path_then(&path, then);
        } else {
            self.preview_path_then(&path, then);
        }

        let focus = if focus_editor {
            Focus::Editor
        } else {
            Focus::Results
        };
        self.set_focus(focus);
        self.request_redraw();
    }

    /// 第 `line` 行不在可见范围内时，滚动到使它位于中间。
    fn center_line(&mut self, line: usize) {
        self.scroll_to_line(line, 0.5, true);
    }

    /// 在结果列表中移动选中的行，`delta` 为移动的行数（正数向下，负数向上），到两端后绕回。
    ///
    /// `open` 为 `true` 时同时打开选中的匹配。
    pub(in crate::app) fn step_result(&mut self, delta: isize, open: bool) {
        let rows = self.panels.global.rows().len();

        if rows == 0 {
            return;
        }

        let index = match self.panels.global.selected_row() {
            Some(i) => (i as isize + delta).rem_euclid(rows as isize) as usize,
            None if delta < 0 => rows - 1,
            None => 0,
        };

        self.panels.global.select_row(index);
        self.scroll_result_into_view(index);

        if open && matches!(self.panels.global.rows()[index], ResultRow::Match(..)) {
            self.open_result(index, false, false);
        }

        self.request_redraw();
    }

    /// 选中第 `index` 个结果行并滚动到可见；超出范围时停在最后一行，不绕回。
    ///
    /// 供 `Home`、`End`、`PageUp`、`PageDown` 使用，行为与文件树相同。
    pub(in crate::app) fn jump_result(&mut self, index: usize) {
        let rows = self.panels.global.rows().len();
        if rows == 0 {
            return;
        }
        let index = index.min(rows - 1);
        self.panels.global.select_row(index);
        self.scroll_result_into_view(index);
        self.browse_result();
        self.request_redraw();
    }

    /// 用方向键选中结果后显示选中的匹配，焦点留在结果列表；连续按键时只打开第一次和最后一次。
    pub(in crate::app) fn browse_result(&mut self) {
        let now = Instant::now();
        let quiet = self.panels.global.browse.is_none_or(|(due, _)| now >= due);
        self.panels.global.browse = Some((now + BROWSE_DELAY, !quiet));
        if quiet {
            self.show_selected_result();
        }
    }

    /// 防抖到期时打开最后选中的匹配；返回下一次需要唤醒的时刻。
    pub(in crate::app) fn poll_browse(&mut self, now: Instant) -> Option<Instant> {
        let (due, pending) = self.panels.global.browse?;
        if now < due {
            return Some(due);
        }
        self.panels.global.browse = None;
        if pending && self.focus == Focus::Results {
            self.show_selected_result();
        }
        None
    }

    /// 在预览标签（未开启时为普通标签）中打开选中的匹配，焦点留在结果列表。
    fn show_selected_result(&mut self) {
        let selected = self.panels.global.selected_row();
        if let Some(i) = selected
            && matches!(self.panels.global.rows().get(i), Some(ResultRow::Match(..)))
        {
            self.open_result(i, false, false);
        }
    }

    /// 处理 `⌘↓` / `⌘↑`（Windows、Linux 上为 `Ctrl`）：焦点移到面板中的下一个或上一个输入框，
    /// 最后一个输入框之后是结果列表，到两端后不绕回。
    pub(in crate::app) fn step_panel_focus(&mut self, backwards: bool) {
        let fields = self.panel_fields();
        let Some(at) = fields.iter().position(|&f| f == self.focus) else {
            return;
        };
        let next = if backwards {
            at.checked_sub(1)
        } else {
            Some(at + 1)
        };
        let Some(&focus) = next.and_then(|i| fields.get(i)) else {
            return;
        };
        self.ime.field_preedit.clear();
        self.set_focus(focus);
        if focus == Focus::Results && self.panels.global.selected_row().is_none() {
            let rows = self.panels.global.rows();
            let first = rows.iter().position(|r| matches!(r, ResultRow::Match(..)));
            self.jump_result(first.unwrap_or(0));
        }
        self.reset_blink();
        self.request_redraw();
    }

    /// 返回结果列表翻一页移动的行数。
    ///
    /// 取可见整行数减一，使上一页的最后一行在翻页后仍然可见。
    pub(in crate::app) fn result_page(&self) -> usize {
        let visible = (self.panel_parts().results.h / TREE_ROW).floor() as usize;
        visible.saturating_sub(1).max(1)
    }

    /// 跳到下一处匹配（`backwards` 为 `true` 时为上一处），跳过目录行和文件行（`F4` / `⇧F4`）。
    ///
    /// 已折叠的目录和文件会先全部展开。
    pub(in crate::app) fn next_result(&mut self, backwards: bool) {
        if self.panels.global.engine.results.is_empty() {
            return;
        }

        // 已折叠的目录、文件中的匹配也必须能跳到，因此先全部展开。
        if !self.panels.global.collapsed.is_empty() {
            self.panels.global.collapsed.clear();
            self.panels.global.rebuild_rows();
        }

        let delta = if backwards { -1 } else { 1 };
        // 跳过目录行和文件行，停在下一处匹配上；结果里至少有一处匹配，最多绕一圈。
        for _ in 0..self.panels.global.rows().len() {
            self.step_result(delta, false);
            let g = &self.panels.global;
            if let Some(i) = g.selected_row()
                && matches!(g.rows()[i], ResultRow::Match(..))
            {
                break;
            }
        }

        if let Some(index) = self.panels.global.selected_row() {
            self.open_result(index, false, false);
        }
    }

    /// 输入框中的条件是否与当前结果不一致（条件已修改但尚未搜索）。
    fn global_stale(&self) -> bool {
        let g = &self.panels.global;
        g.due.is_some() || g.engine.query() != Some(&g.current_query())
    }

    /// 处理查找输入框中的 `↩` / `⇧↩`：跳到下一处、上一处，焦点留在输入框。
    ///
    /// 条件改了还没有搜索时，先搜索。
    pub(in crate::app) fn step_from_field(&mut self, backwards: bool) {
        if self.global_stale() {
            self.run_global_search();
            return;
        }

        let focus = self.focus;
        self.next_result(backwards);
        self.set_focus(focus);
    }

    /// 处理替换输入框中的 `↩`：选中的是一处匹配时替换它并跳到下一处；没有选中匹配时只选中下一处，
    /// 再次执行才替换，使用户先看到再替换。
    ///
    /// 焦点留在替换输入框。
    pub(in crate::app) fn replace_from_field(&mut self) {
        if self.global_stale() {
            self.run_global_search();
            return;
        }

        let focus = self.focus;
        let selected = self.panels.global.selected_row();

        match selected.map(|i| (i, self.panels.global.rows()[i])) {
            Some((index, ResultRow::Match(..))) => {
                self.replace_row(index);

                // 替换后原位置上是下一处匹配；该文件的匹配都已替换时，
                // 原位置可能是下一个文件的文件行。
                match self.panels.global.selected_row() {
                    Some(i) if matches!(self.panels.global.rows()[i], ResultRow::Match(..)) => {
                        self.open_result(i, false, false);
                    }
                    Some(_) => self.next_result(false),
                    None => {}
                }
            }
            _ => self.next_result(false),
        }

        self.set_focus(focus);
    }

    /// 执行结果行菜单里的命令 `command`：作用于文件 `path` 的文件行（`m` 为 `None`），或其中
    /// 第 `m` 处匹配。
    ///
    /// 弹出菜单以后结果变了、这一行已经不在时什么也不做。
    pub(in crate::app) fn run_search_result_command(
        &mut self,
        command: MenuCommand,
        path: PathBuf,
        m: Option<usize>,
    ) {
        self.panels.global.selected = Some((path.clone(), m));
        let Some(index) = self.panels.global.selected_row() else {
            return;
        };
        match command {
            MenuCommand::OpenFiles => self.open_result(index, true, true),
            MenuCommand::CopyPath | MenuCommand::CopyRelativePath => {
                self.copy_path(&path, command == MenuCommand::CopyRelativePath);
            }
            MenuCommand::CopyFileName => self.copy_file_names(&[path]),
            MenuCommand::RevealInTree => {
                self.show_files();
                self.reveal_path(&path);
            }
            MenuCommand::Copy => self.copy_result_line(index),
            MenuCommand::CopyAllSearchResults => self.copy_all_global_search_results(),
            MenuCommand::ReplaceResult(_) => self.replace_row(index),
            MenuCommand::DismissResult => self.dismiss_row(index),
            MenuCommand::OpenSearchInEditor => self.open_search_results_in_editor(),
            _ => {}
        }
    }

    /// 把当前全局搜索结果的全部匹配行（同一行多处匹配仅输出一次）复制到剪贴板。
    pub(in crate::app) fn copy_all_global_search_results(&mut self) {
        let text = self.collect_engine_lines(&self.panels.global.engine);
        self.copy_search_text(text);
    }

    /// 把非空的搜索结果文本写入剪贴板并给出轻提示。
    pub(super) fn copy_search_text(&mut self, text: String) {
        if text.is_empty() {
            return;
        }
        self.set_clipboard(text, false);
        self.flash(t!("workspace-search-line-copied"));
    }

    /// 把第 `index` 个结果行（匹配行）所在那一行的文字复制到剪贴板，不带行尾。
    ///
    /// 预览去掉了行首空白、可能截去两端，所以取原文：文件打开着时取文档里的（可能还没保存），
    /// 否则读磁盘上的文件；都取不到（超大文件、刚被删掉）时才用预览。
    fn copy_result_line(&mut self, index: usize) {
        let Some(&ResultRow::Match(f, m)) = self.panels.global.rows().get(index) else {
            return;
        };
        let file = &self.panels.global.engine.results[f];
        let found = &file.matches[m];
        let text = self
            .line_text(&file.path, found.line)
            .unwrap_or_else(|| found.preview.clone());
        self.set_clipboard(text, false);
        self.flash(t!("workspace-search-line-copied"));
    }

    /// 将当前全局搜索结果按文件与行号整理后打开到新的可编辑未命名标签页，便于二次搜索、编辑或保存。
    ///
    /// 已打开文档和较小的本地文件会读出完整行文（避免日志长行被侧栏预览截断），远端或超大文件
    /// 回退到预览文本，不阻塞界面线程。
    pub(in crate::app) fn open_search_results_in_editor(&mut self) {
        if !self
            .panels
            .global
            .engine
            .results
            .iter()
            .any(|f| !f.matches.is_empty())
        {
            return;
        }
        let query = self.panels.global.query.text().to_owned();
        let (text, targets) = self.format_engine_results(&self.panels.global.engine, &query);
        self.open_formatted_search_results(&query, &text, targets);
    }

    /// 将已整理好的搜索结果文本打开到新的可编辑未命名标签页，并记录各行对应的原始位置。
    pub(super) fn open_formatted_search_results(
        &mut self,
        query: &str,
        text: &str,
        targets: Vec<Option<SearchEditorTarget>>,
    ) {
        let title = search_editor_title(query);
        let index = self.editor.open_untitled_with(&title, text);
        let doc = &self.editor.documents[index];
        let (id, revision) = (doc.id, doc.revision);
        let open: HashSet<DocumentId> = self.editor.documents.iter().map(|d| d.id).collect();
        self.panels
            .global
            .result_editors
            .retain(|doc_id, _| open.contains(doc_id));
        if !targets.is_empty() {
            self.panels.global.result_editors.insert(
                id,
                SearchEditorLinks {
                    revision,
                    lines: targets,
                },
            );
        }
        self.set_focus(Focus::Editor);
        self.relayout();
        self.ensure_caret_visible();
        self.request_redraw();
    }

    /// 返回当前结果标签页中字符位置 `pos` 所在行对应的原始文件、行号和列号；文档已被编辑、
    /// 不是结果标签页或该行不可跳转时返回 `None`。
    pub(in crate::app) fn search_result_target_at(
        &self,
        pos: usize,
    ) -> Option<(PathBuf, Option<usize>, usize)> {
        let doc = self.editor.active()?;
        let links = self
            .panels
            .global
            .result_editors
            .get(&doc.id)
            .filter(|links| links.revision == doc.revision)?;
        let (line, col) = doc.text().pos_to_line_col(pos);
        let target = links.lines.get(line)?.as_ref()?;
        let col = match (target.line, target.text_col) {
            (Some(_), Some(start)) => col.saturating_sub(start),
            _ => 0,
        };
        Some((target.path.clone(), target.line, col))
    }

    /// 打开结果标签页中一行对应的原始文件；有行号时把光标放到第 `line` 行第 `col` 列（从 0 起）。
    pub(in crate::app) fn open_search_result_target(
        &mut self,
        path: &Path,
        line: Option<usize>,
        col: usize,
    ) {
        let then = move |app: &mut App| {
            if let Some(line) = line {
                app.jump_to(line, col, 0);
            }
        };
        if untitled_id(path).is_some() {
            self.open_untitled_result(path, then);
        } else {
            self.open_path_then(path, then);
        }
    }

    /// 将搜索结果整理为按文件分组、行号右对齐的纯文本（同一行多处匹配仅输出一次），同时返回
    /// 每一行对应的原始位置。
    pub(super) fn format_engine_results(
        &self,
        engine: &ProjectSearch,
        query: &str,
    ) -> (String, Vec<Option<SearchEditorTarget>>) {
        use std::fmt::Write;

        let files = engine
            .results
            .iter()
            .filter(|f| !f.matches.is_empty())
            .count();
        let total: usize = engine.results.iter().map(|f| f.matches.len()).sum();
        let more = if engine.is_truncated() || engine.gave_up() || engine.remote_failed() {
            "+"
        } else {
            ""
        };
        let summary = t!(
            "workspace-search-summary",
            files = files,
            total = total,
            more = more
        );
        let mut out = String::new();
        let mut targets = Vec::new();
        let single = query.replace('\r', "").replace('\n', "↵");
        if single.is_empty() {
            let _ = writeln!(out, "# {summary}");
        } else {
            let _ = writeln!(out, "# {summary} — {single}");
        }
        targets.push(None);
        let mut budget = EXPORT_MAX_TOTAL_BYTES;
        for file in &engine.results {
            if file.matches.is_empty() {
                continue;
            }
            out.push('\n');
            targets.push(None);
            let _ = writeln!(out, "{}:", file.relative);
            targets.push(Some(SearchEditorTarget {
                path: file.path.clone(),
                line: None,
                text_col: None,
            }));
            let max_line = file.matches.last().map_or(1, |m| m.line + 1);
            let width = max_line.to_string().len().max(2);
            self.visit_file_match_lines(file, &mut budget, |line_idx, text, full| {
                let prefix = format!("  {:>width$}: ", line_idx + 1);
                let _ = writeln!(out, "{prefix}{text}");
                targets.push(Some(SearchEditorTarget {
                    path: file.path.clone(),
                    line: Some(line_idx),
                    text_col: full.then_some(prefix.len()),
                }));
            });
        }
        (out, targets)
    }

    /// 收集搜索结果中全部匹配行的原文（同一行多处匹配仅输出一次），按换行拼接。
    pub(in crate::app) fn collect_engine_lines(&self, engine: &ProjectSearch) -> String {
        let mut out = String::new();
        let mut budget = EXPORT_MAX_TOTAL_BYTES;
        for file in &engine.results {
            if file.matches.is_empty() {
                continue;
            }
            self.visit_file_match_lines(file, &mut budget, |_, text, _| {
                if !out.is_empty() {
                    out.push('\n');
                }
                out.push_str(text);
            });
        }
        out
    }

    /// 按行去重遍历 `file` 中的所有匹配行，优先取已打开文档或小文件的完整原文，否则回退到预览；
    /// 回调第三个参数表示是否为完整行文（未因侧栏预览被截断）。
    fn visit_file_match_lines(
        &self,
        file: &winc_editor::FileResult,
        budget: &mut u64,
        mut emit: impl FnMut(usize, &str, bool),
    ) {
        let open_doc = self.result_document(&file.path);
        let disk_text = if open_doc.is_none()
            && untitled_id(&file.path).is_none()
            && !winc_backend::is_remote(&file.path)
        {
            winc_backend::fs::metadata(&file.path)
                .ok()
                .filter(|meta| meta.len <= EXPORT_MAX_FILE_BYTES && meta.len <= *budget)
                .and_then(|meta| {
                    let bytes = winc_backend::fs::read(&file.path).ok()?;
                    *budget = budget.saturating_sub(meta.len);
                    Some(winc_editor::encoding::decode_unknown(&bytes).0)
                })
        } else {
            None
        };
        let disk_lines: Option<Vec<&str>> = disk_text.as_deref().map(|t| t.lines().collect());
        let mut last_line = None;
        for m in &file.matches {
            if last_line == Some(m.line) {
                continue;
            }
            last_line = Some(m.line);
            let line = if let Some(doc) = open_doc {
                let text = doc.text();
                (m.line < text.line_count()).then(|| {
                    text.line_prefix(m.line, winc_core::text::MAX_LINE_BYTES)
                        .slice()
                        .to_string()
                })
            } else if let Some(lines) = &disk_lines {
                lines.get(m.line).map(|s| (*s).to_owned())
            } else {
                None
            };
            let full = line.is_some();
            let text = line.as_deref().unwrap_or(&m.preview);
            emit(m.line, text, full);
        }
    }

    /// 返回文件 `path` 第 `line` 行（从 0 起）的文字，不带行尾；见 [`Self::copy_result_line`]。
    pub(super) fn line_text(&self, path: &Path, line: usize) -> Option<String> {
        if let Some(doc) = self.result_document(path) {
            let rope = doc.text().rope()?;
            return (line < rope.len_lines()).then(|| line_slice(rope, line).to_string());
        }
        // 未命名文档的键不是路径，不读磁盘。
        if untitled_id(path).is_some() {
            return None;
        }
        let bytes = winc_backend::fs::read(path).ok()?;
        let (text, _) = winc_editor::encoding::decode_unknown(&bytes);
        text.lines().nth(line).map(str::to_owned)
    }

    /// 处理第 `index` 个结果行上悬停时出现的按钮 `action` 的点击。
    pub(in crate::app) fn press_row_action(&mut self, index: usize, action: RowAction) {
        match action {
            RowAction::Replace => self.replace_row(index),
            RowAction::Dismiss => self.dismiss_row(index),
        }
    }

    /// 返回侧栏中可依次用 `Tab` 切换的焦点：输入框，以及有结果时的结果列表。
    fn panel_fields(&self) -> Vec<Focus> {
        let g = &self.panels.global;
        let mut fields = vec![Focus::GlobalQuery];

        if g.replace_open {
            fields.push(Focus::GlobalReplace);
        }

        if g.details_open {
            fields.extend([Focus::GlobalInclude, Focus::GlobalExclude]);
        }

        if !g.rows().is_empty() {
            fields.push(Focus::Results);
        }

        fields
    }

    /// 处理 `Tab` / `⇧Tab`：在面板的输入框和结果列表之间切换焦点。
    pub(in crate::app) fn cycle_panel_focus(&mut self, backwards: bool) {
        let fields = self.panel_fields();
        let at = fields.iter().position(|&f| f == self.focus).unwrap_or(0);
        let n = fields.len() as isize;
        let next = (at as isize + if backwards { -1 } else { 1 }).rem_euclid(n);
        self.set_focus(fields[next as usize]);

        if self.focus == Focus::Results && self.panels.global.selected.is_none() {
            self.panels.global.select_row(0);
        }

        self.ime.field_preedit.clear();
        self.reset_blink();
        self.request_redraw();
    }
}

/// 导出或复制搜索结果时，单个离线文件与一次操作读取原文的字节上限。
const EXPORT_MAX_FILE_BYTES: u64 = 8 * 1024 * 1024;
const EXPORT_MAX_TOTAL_BYTES: u64 = 32 * 1024 * 1024;

/// 生成搜索结果标签页的标题：把多行查询压为单行，并在过长时截断。
fn search_editor_title(query: &str) -> String {
    const MAX_CHARS: usize = 24;
    let single = query.replace(['\r', '\n'], " ");
    let trimmed = single.trim();
    if trimmed.is_empty() {
        return t!("workspace-sidebar-search").to_owned();
    }
    let mut chars = trimmed.chars();
    let short: String = chars.by_ref().take(MAX_CHARS).collect();
    let shown = if chars.next().is_some() {
        format!("{short}…")
    } else {
        short
    };
    t!("workspace-search-editor-title", query = shown)
}

#[cfg(test)]
#[test]
fn open_search_results_in_editor_preserves_full_lines_and_deduplicates_matches() {
    use winc_editor::{FileResult, LineMatch};

    let dir = tempfile::tempdir().unwrap();
    let app_log = dir.path().join("app.log");
    let long_tail = format!("{} status=500", "x".repeat(200));
    let full_line = format!("ERROR: upstream ERROR {long_tail}");
    std::fs::write(&app_log, format!("{}{full_line}\n", "\n".repeat(11))).unwrap();

    let mut app = App::for_test(
        winc_editor::Editor::default(),
        winc_config::Config::default(),
    );
    app.panels.global.query.set_text("ERROR");
    app.panels.global.engine.results = vec![
        FileResult {
            path: app_log,
            relative: "logs/app.log".into(),
            matches: vec![
                LineMatch {
                    line: 11,
                    cols: 0..5,
                    preview: "ERROR: upstream ERROR xxx…".into(),
                    highlight: 0..5,
                },
                LineMatch {
                    line: 11,
                    cols: 16..21,
                    preview: "ERROR: upstream ERROR xxx…".into(),
                    highlight: 16..21,
                },
            ],
            lossy: false,
        },
        FileResult {
            path: dir.path().join("missing.log"),
            relative: "logs/missing.log".into(),
            matches: vec![LineMatch {
                line: 4,
                cols: 0..5,
                preview: "ERROR: fallback preview".into(),
                highlight: 0..5,
            }],
            lossy: false,
        },
    ];

    app.open_search_results_in_editor();
    let doc = app.editor.active().unwrap();
    assert!(!doc.readonly);
    assert!(!doc.is_dirty());
    assert_eq!(
        doc.name(),
        t!("workspace-search-editor-title", query = "ERROR")
    );
    let summary = t!(
        "workspace-search-summary",
        files = 2usize,
        total = 3usize,
        more = ""
    );
    let text = doc.text().substring(0, doc.text().end_pos());
    assert_eq!(
        text,
        format!(
            "# {summary} — ERROR\n\nlogs/app.log:\n  12: {full_line}\n\nlogs/missing.log:\n   5: ERROR: fallback preview\n"
        )
    );
}
