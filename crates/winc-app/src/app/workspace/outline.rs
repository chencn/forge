//! 文件视图底部的大纲：当前文档的函数、类型、标题等符号，按层级排成可以收起的树。
//!
//! 大纲是文件树下方可以展开、收起的区域：标题行始终在底部，展开时向上拉开符号列表；
//! 拖动标题行的上沿可以调整高度。符号由 [`winc_editor::symbols`] 逐行识别，
//! 没有可用的语言服务器符号时在后台提取，结果到达前列表保持原样。切换文档时立即开始提取；
//! 内容停止变化 [`OUTLINE_DELAY`] 后提取；尚未读完的文档（`Document::is_pending`）读完后再提取。
//!
//! 大纲也可以移到编辑区下方或右侧的辅助栏，成为其中的一个标签（`editor.outlinePosition`，见
//! [`super::aux_tabs`]）：标签就是它的标题，没有标题行，列表铺满面板。
//!
//! 收起的符号按名字记录，已保存的文件按路径区分，状态随目录的现场（`Session::outline`）保存。

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use winc_editor::DocumentId;
use winc_editor::symbols::{self, Symbol};
use winc_i18n::t;
use winit::keyboard::{Key, NamedKey};

use super::*;
use crate::app::animation::{Clock, TREE_ANIMATION};
use winc_layout::SidebarView;

/// 大纲标题行上下各留的空隙（逻辑像素）：列表间隔（`SIDEBAR_LIST_GAP`）的一半，与提交视图中
/// 储藏一组的标题相同，侧栏底部保存的各栏等高。上面是分隔线，下面是侧栏卡片的下沿或符号列表。
pub(crate) const OUTLINE_GAP: f32 = SIDEBAR_LIST_GAP / 2.0;
/// 标题行离大纲上沿的距离（逻辑像素）：上沿 1 像素的分隔线之下再留 [`OUTLINE_GAP`]。
pub(crate) const OUTLINE_TOP: f32 = 1.0 + OUTLINE_GAP;
/// 大纲标题行一栏的高度（逻辑像素）：分隔线和一行 `TREE_ROW`，标题上下各留 [`OUTLINE_GAP`]。
pub(crate) const OUTLINE_HEADER: f32 = OUTLINE_TOP + TREE_ROW + OUTLINE_GAP;
/// 第一次展开时符号列表的高度（逻辑像素）：十行。
pub(in crate::app) const OUTLINE_HEIGHT: f32 = 10.0 * TREE_ROW;
/// 拖动调整高度时，符号列表和上面的文件树各自至少保留的高度（逻辑像素）：三行，仍能看出列表
/// 里有几项。
pub(in crate::app) const OUTLINE_MIN: f32 = 3.0 * TREE_ROW;

/// 同一文档的内容变化后，到重新提取符号之间的等待时长。
///
/// 与全局搜索合并连续输入的延迟（`SEARCH_DELAY`）相同：连续键入时只在停顿之后提取一次。
pub(crate) const OUTLINE_DELAY: Duration = super::global::SEARCH_DELAY;

/// 大纲里可以点击的位置，绘制时记下矩形（见 [`OutlineState::hits`]）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutlineTarget {
    /// 一个符号所在的行，值为 [`OutlineState::items`] 的下标：跳转到该符号。
    Row(usize),
    /// 有下级的符号行首的箭头，值同上：收起或展开。
    Arrow(usize),
    /// 标题行：展开或收起大纲。
    Header,
    /// 标题行右端的「全部展开」「全部折叠」。
    FoldAll,
}

/// 一个符号的下级正在展开或收起：下级的行从它下面逐渐露出（或逐渐收回），再下面的行随之移动，
/// 它的箭头同时转向，与文件树里目录的展开、收起相同。
#[derive(Debug, Clone, Copy)]
pub struct OutlineFold {
    /// 展开或收起的符号（[`OutlineState::items`] 的下标）。
    pub symbol: usize,
    /// 是否为展开；`false` 表示收起。
    pub expanding: bool,
    /// 动画的时钟。
    pub clock: Clock,
}

impl OutlineFold {
    /// 下级已露出的比例：0 表示完全收起，1 表示完全展开。
    pub fn reveal(&self) -> f32 {
        let eased = self.clock.progress();
        if self.expanding { eased } else { 1.0 - eased }
    }
}

/// 绘制大纲列表时的各行：按展开后的样子排列，正在收起的下级仍在其中（见 [`OutlineFold`]）。
pub struct OutlineLayout {
    /// 各行的符号（[`OutlineState::items`] 的下标），按顺序排列。
    pub rows: Vec<usize>,
    /// 正在展开或收起的下级所占的行区间 `[起, 止)`；没有动画时为 `None`。
    pub block: Option<(usize, usize)>,
    /// 下级尚未露出的高度（逻辑像素）：其下方的行向上移动相应的距离。
    pub hidden: f32,
    /// 正在展开或收起的符号及其箭头转到的比例（0 朝右，1 朝下）。
    pub turning: Option<(usize, f32)>,
}

/// 大纲没有可列出的符号时的原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutlineEmpty {
    /// 没有打开的文档。
    NoFile,
    /// 当前标签不是文本（图片、差异、日志等），没有大纲。
    NotText,
    /// 当前文档为大文件，没有读入内存，不提取符号。
    TooLarge,
    /// 文档里没有识别出符号。
    NoSymbols,
    /// PDF 的目录还在读。
    Reading,
    /// PDF 没有目录（书签）。
    NoBookmarks,
    /// EPUB 没有目录。
    NoContents,
}

/// 大纲的状态。
pub struct OutlineState {
    /// 大纲是否展开。
    pub open: bool,
    /// 展开时符号列表的高度（逻辑像素），拖动标题行的上沿时改变。
    pub height: f32,
    /// 大纲在辅助栏中时，面板正在显示它的标签（而不是终端或结果标签）。
    pub in_panel: bool,
    /// 展开、收起的过渡：起点的列表高度与时钟；不在过渡中时为 `None`。
    pub motion: Option<(f32, Clock)>,
    /// 一个符号的下级正在展开或收起；没有时为 `None`。
    pub fold: Option<OutlineFold>,
    /// 最近一次开始提取的文档及其版本号（`revision`）；尚未提取时为 `None`。
    source: Option<(DocumentId, u64)>,
    /// 当前列出的符号属于哪个文档；换成另一个文档的符号时重置滚动和选中。
    shown: Option<DocumentId>,
    /// 后台正在提取的结果：（文档，版本号，符号）；没有进行中的提取时为 `None`。
    pending: Option<Receiver<(DocumentId, u64, Vec<Symbol>)>>,
    /// 最近一次看到的文档及其版本号，用于判断内容是否仍在变化。
    seen: Option<(DocumentId, u64)>,
    /// 内容变化后应当重新提取的时刻；没有等待中的提取时为 `None`。
    due: Option<Instant>,
    /// 当前文档的符号，按在文件中出现的顺序排列。
    pub items: Vec<Symbol>,
    /// 列出的内容的种类：决定点击一项时转到哪里、当前项怎样确定。
    pub kind: OutlineKind,
    /// EPUB 目录各项在预览中的高度（见 [`AnchorTops`]）；排版改变后在下一次查询时重新计算。
    anchor_tops: std::cell::RefCell<Option<AnchorTops>>,
    /// 各符号的路径（见 [`symbol_paths`]），随 `items` 一起更新，绘制时不再逐帧拼接。
    paths: Vec<String>,
    /// 没有符号时的原因；有符号时为 `None`。
    pub empty: Option<OutlineEmpty>,
    /// 各文档中已收起的符号的路径（见 [`symbol_paths`]）。
    ///
    /// 按名字而不按行号记录，编辑使符号移动位置后仍保持收起。文件首次列出符号时从目录的现场
    /// 读入，此后以本字段为准。
    collapsed: HashMap<OutlineDoc, HashSet<String>>,
    /// 当前列出的符号所属的文档，作为查询 `collapsed` 的键。
    shown_doc: Option<OutlineDoc>,
    /// 列表的滚动量（逻辑像素）。
    pub scroll: f32,
    /// 键盘选中的符号（[`OutlineState::items`] 的下标）；为 `None` 时选中光标所在的符号。
    pub selected: Option<usize>,
    /// 上次滚动到可见的光标所在符号：光标移到另一个符号时才再次滚动，用户滚动列表后不被拉回。
    revealed: Option<usize>,
}

impl Default for OutlineState {
    /// 尚未提取符号的状态：与没有打开文档时相同，写「未打开文件」。
    fn default() -> Self {
        OutlineState {
            open: false,
            height: OUTLINE_HEIGHT,
            in_panel: false,
            motion: None,
            fold: None,
            source: None,
            shown: None,
            pending: None,
            seen: None,
            due: None,
            items: Vec::new(),
            paths: Vec::new(),
            empty: Some(OutlineEmpty::NoFile),
            collapsed: HashMap::new(),
            shown_doc: None,
            scroll: 0.0,
            selected: None,
            revealed: None,
            kind: OutlineKind::Symbols,
            anchor_tops: std::cell::RefCell::new(None),
        }
    }
}

impl OutlineState {
    /// 恢复目录现场中记录的大纲展开状态，不播过渡动画。
    pub(in crate::app) fn restore(&mut self, open: bool) {
        self.open = open;
        self.motion = None;
    }
}

/// 记录收起状态时区分文档的键。
///
/// 已保存的文件按路径区分，关闭后重新打开、重新启动后仍能对应；未保存过的文档按文档标识区分。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum OutlineDoc {
    /// 磁盘上的文件。
    File(PathBuf),
    /// 未保存过的文档。
    Untitled(DocumentId),
}

/// 把 PDF 或 EPUB 的目录（各条的标题、层级和指向的页）换成大纲的各项：页记在 `line`（没有页
/// 时为 `usize::MAX`），上级是外一层最近的一条，收起状态按名字记录时与代码的符号相同。
fn contents_symbols<'a>(
    entries: impl Iterator<Item = (&'a str, usize, Option<usize>)>,
) -> Vec<Symbol> {
    let mut parents: Vec<String> = Vec::new();
    entries
        .map(|(title, level, page)| {
            parents.truncate(level);
            let symbol = Symbol {
                name: title.to_owned(),
                kind: symbols::SymbolKind::Heading,
                line: page.unwrap_or(usize::MAX),
                col: 0,
                container: parents.last().cloned(),
                depth: parents.len(),
                heading: 0,
            };
            parents.push(title.to_owned());
            symbol
        })
        .collect()
}

/// 大纲列出的内容的种类。
#[derive(Debug, Clone, PartialEq)]
pub enum OutlineKind {
    /// 文档中的符号：各项的 `line` 是起始行，点击时移动光标，当前项按光标所在的行确定。
    Symbols,
    /// PDF 的书签：各项的 `line` 是指向的页（从 0 起，没有页时为 `usize::MAX`）；值是各项在
    /// 页内的位置（到页面上沿的距离与页高之比，只指向整页时为 0）。
    Pages(Vec<f32>),
    /// EPUB 的目录：值是各项指向的锚点（指向书外时为 `None`），点击时预览转到该锚点。
    Anchors(Vec<Option<String>>),
}

/// EPUB 目录各项的锚点在预览中的高度（逻辑像素，相对内容顶部；找不到锚点时为 `None`），
/// 以及计算时的排版：解析结果的地址、排版条件、总高度（`f32` 的位）和块数，任一项变化即重算。
type AnchorTops = (
    (usize, crate::app::preview::markdown::laid::Key, u32, usize),
    Vec<Option<f32>>,
);

/// 返回各符号的路径：从最外层上级到自身的名字，以 `\u{1f}`（单元分隔符）连接。
///
/// 路径用于记住收起的符号；同名的同级符号共用一个路径，一起收起、展开。
fn symbol_paths(items: &[Symbol]) -> Vec<String> {
    let mut stack: Vec<&str> = Vec::new();
    items
        .iter()
        .map(|symbol| {
            stack.truncate(symbol.depth);
            stack.push(&symbol.name);
            stack.join("\u{1f}")
        })
        .collect()
}

/// 第 `i` 个符号是否有下级：下一个符号的层级比它深。
pub(crate) fn has_children(items: &[Symbol], i: usize) -> bool {
    let depth = items.get(i).map(|s| s.depth);
    items
        .get(i + 1)
        .is_some_and(|next| Some(next.depth) > depth)
}

impl App {
    /// 符号列表是否正在显示：在侧栏时侧栏可见、在文件视图，且大纲展开着（含展开、收起的途中）；
    /// 在辅助栏时它的标签显示着。
    pub(crate) fn outline_shown(&self) -> bool {
        let o = self.layout.outline;
        if self.outline_docked() {
            return o.w > 0.0 && o.h > 0.0;
        }
        self.layout.sidebar.right() > 0.0 && o.h > OUTLINE_HEADER
    }

    /// 大纲在辅助栏中显示时，列表铺满辅助标签所在面板标签栏以下的部分；在终端面板排好之后调用。
    pub(in crate::app) fn place_docked_outline(&mut self) {
        if !self.outline_docked() {
            return;
        }
        self.layout.outline = Rect::default();
        if !self.outline_tab_shown() {
            return;
        }
        let dock = self.aux_tab_dock(super::aux_tabs::AuxTab::Outline);
        let card = self.terminal_dock_card(dock);
        let top = card.y + crate::app::terminal::header_height(card);
        self.layout.outline = Rect::new(card.x, top, card.w, (card.bottom() - top).max(0.0));
    }

    /// 在文件树下面排出大纲，文件树让出这一段；不在文件视图时没有大纲。大纲在辅助栏时由
    /// [`Self::place_docked_outline`] 排出。
    ///
    /// 展开时列表高度取 [`OutlineState::height`]，并为文件树至少留下 `OUTLINE_MIN`；过渡途中按
    /// 时钟从起点的高度变到终点。
    pub(in crate::app) fn place_outline(&mut self) {
        if self.outline_docked() {
            return;
        }
        let l = &mut self.layout;
        l.outline = Rect::default();
        let off = self.config.outline == Some(false);
        if off || self.panels.sidebar.view != SidebarView::Files || l.tree.h <= 0.0 {
            return;
        }
        let room = (l.tree.h - OUTLINE_HEADER - OUTLINE_MIN).max(0.0);
        let o = &self.panels.outline;
        let target = if o.open {
            o.height.clamp(OUTLINE_MIN.min(room), room)
        } else {
            0.0
        };
        let body = o
            .motion
            .map_or(target, |(from, clock)| clock.between(from, target));
        let h = (OUTLINE_HEADER + body.min(room)).min(l.tree.h);
        l.outline = Rect::new(l.tree.x, l.tree.bottom() - h, l.tree.w, h);
        l.tree.h -= h;
    }

    /// 大纲的标题行；在辅助栏中时没有标题行（标签就是标题），高度为 0。
    pub(crate) fn outline_header(&self) -> Rect {
        let o = self.layout.outline;
        let h = if self.outline_docked() {
            0.0
        } else {
            OUTLINE_HEADER
        };
        Rect::new(o.x, o.y, o.w, h.min(o.h))
    }

    /// 拖动调整大纲高度的一条：标题行的上沿（上下各 3 逻辑像素）；大纲收起、不显示或在辅助栏
    /// 中（大小随面板）时为空。
    pub(crate) fn outline_divider(&self) -> Rect {
        let o = self.layout.outline;
        if !self.panels.outline.open || self.outline_docked() || o.h <= 0.0 || o.w <= 0.0 {
            return Rect::default();
        }
        Rect::new(o.x, o.y - 3.0, o.w, 6.0)
    }

    /// 开始拖动 [`Self::outline_divider`]：返回鼠标的纵坐标和符号列表现在的高度。
    pub(in crate::app) fn outline_drag_start(&self, y: f32) -> (f32, f32) {
        (y, self.outline_list().h)
    }

    /// 拖动 [`Self::outline_divider`]：按下时鼠标的纵坐标为 `start`、列表高度为 `size`，鼠标移到
    /// 纵坐标 `y`。向上拖动使大纲变高。
    pub(in crate::app) fn drag_outline_divider(&mut self, start: f32, size: f32, y: f32) {
        // 记下排版后实际的大小：超出范围时停在边界上，再往回拖立即生效。
        self.panels.outline.height = size - (y - start);
        self.relayout();
        self.panels.outline.height = self.outline_list().h;
        self.request_redraw();
    }

    /// 展开或收起文件树下方的大纲，从现在的高度过渡过去；收起时焦点在大纲上的交给文件树。大纲
    /// 在辅助栏中时没有展开、收起。
    pub(in crate::app) fn toggle_outline_section(&mut self) {
        if self.outline_docked() {
            return;
        }
        let from = self.outline_list().h;
        self.panels.outline.open = !self.panels.outline.open;
        self.panels.outline.motion = self.clock(TREE_ANIMATION).map(|clock| (from, clock));
        if !self.panels.outline.open && self.focus == Focus::Outline {
            self.set_focus(Focus::Tree);
        }
        self.relayout();
        self.sync_outline(Instant::now());
        self.remember_session();
        self.request_redraw();
    }

    /// 切换大纲的显示与隐藏（`⌘7` / `Alt+7`）：未显示时展开并聚焦大纲，已显示时收起大纲；
    /// 大纲在设置中关闭时只在状态栏说明。
    pub(in crate::app) fn show_outline(&mut self) {
        if self.config.outline == Some(false) {
            self.flash(t!("workspace-outline-off"));
            return;
        }
        if self.outline_docked() {
            if self.outline_tab_shown() {
                let dock = self.aux_tab_dock(AuxTab::Outline);
                self.set_dock_open(dock, false);
                if self.focus == Focus::Outline {
                    self.set_focus(Focus::Editor);
                }
                self.relayout();
                self.request_redraw();
            } else {
                self.show_outline_tab();
            }
            return;
        }
        if self.panels.sidebar.visible
            && self.panels.sidebar.view == SidebarView::Files
            && self.panels.outline.open
        {
            self.toggle_outline_section();
            if self.focus == Focus::Tree {
                self.set_focus(Focus::Editor);
            }
            return;
        }
        self.set_sidebar_view(SidebarView::Files);
        if !self.panels.sidebar.visible {
            self.set_sidebar(true);
        }
        if !self.panels.outline.open {
            self.toggle_outline_section();
        }
        self.set_focus(Focus::Outline);
        self.panels.outline.selected = None;
        self.sync_outline(Instant::now());
        self.request_redraw();
    }

    /// 按当前文档更新符号，返回下次需要检查的时刻。
    ///
    /// 文档切换后立即提取；同一文档的版本号变化后，等 [`OUTLINE_DELAY`] 内不再变化时提取。大纲
    /// 不显示时不提取，再次显示时按当时的文档更新。
    pub(crate) fn sync_outline(&mut self, now: Instant) -> Option<Instant> {
        if !self.outline_shown() {
            return None;
        }
        // 尚未读取完的文档内容为空，读完后版本号不变：等读完再提取，否则读完后不再更新。
        if self.editor.active().is_some_and(|doc| doc.is_pending()) {
            return None;
        }
        let current = self.editor.active().map(|doc| (doc.id, doc.revision));
        let o = &mut self.panels.outline;
        if current == o.source {
            o.due = None;
            return None;
        }
        let switched = current.map(|c| c.0) != o.source.map(|s| s.0);
        if !switched {
            if current != o.seen {
                o.seen = current;
                o.due = Some(now + OUTLINE_DELAY);
            }
            if let Some(due) = o.due.filter(|&due| now < due) {
                return Some(due);
            }
        }
        self.refresh_outline();
        None
    }

    /// EPUB 目录各项 `anchors` 中已经读到的最后一项的序号：锚点不低于视口上沿。滚到底时预览中
    /// 露出的都算读到，末尾的几项滚不到上沿。
    fn book_reached(&self, anchors: &[Option<String>]) -> Option<usize> {
        let md = &self.preview.markdown;
        let laid = md.layout.as_ref()?;
        let key = (
            laid.source,
            laid.key,
            laid.height.to_bits(),
            laid.blocks.len(),
        );
        let mut cache = self.panels.outline.anchor_tops.borrow_mut();
        if cache.as_ref().is_none_or(|(k, _)| *k != key) {
            let mut found: HashMap<&str, f32> = HashMap::new();
            for (entry, top) in laid.blocks.iter().zip(&laid.tops) {
                for (id, y, _) in &entry.block.anchors {
                    found.entry(id.as_str()).or_insert(top + y);
                }
            }
            let tops = anchors
                .iter()
                .map(|a| a.as_deref().and_then(|a| found.get(a).copied()));
            *cache = Some((key, tops.collect()));
        }
        let (_, tops) = cache.as_ref()?;
        let (scroll, max) = (md.scroll(), md.max_scroll());
        let probe = if max > 0.0 && scroll >= max - 1.0 {
            scroll + md.area.h
        } else {
            scroll + 1.0
        };
        tops.iter().rposition(|t| t.is_some_and(|y| y <= probe))
    }

    /// 立即同步确保当前文档的大纲已提取好（供状态栏文件大纲菜单使用，即使大纲面板未展开）。
    pub(in crate::app) fn ensure_outline_ready(&mut self) {
        self.poll_outline();
        let active = self.editor.active().map(|d| (d.id, d.revision));
        if active.is_some()
            && self.panels.outline.source == active
            && self.panels.outline.pending.is_none()
        {
            return;
        }
        self.refresh_outline_with(true);
    }

    /// 返回当前大纲为空时的提示文案。
    pub(crate) fn outline_empty_message(&self) -> &'static str {
        match self.panels.outline.empty.unwrap_or(OutlineEmpty::NoSymbols) {
            OutlineEmpty::NoFile => t!("workspace-outline-no-file"),
            OutlineEmpty::NotText => t!("workspace-outline-unsupported"),
            OutlineEmpty::TooLarge => t!("workspace-outline-too-large"),
            OutlineEmpty::NoSymbols => t!("workspace-outline-no-symbols"),
            OutlineEmpty::Reading => t!("workspace-outline-reading"),
            OutlineEmpty::NoBookmarks => t!("workspace-outline-no-bookmarks"),
            OutlineEmpty::NoContents => t!("workspace-outline-no-contents"),
        }
    }

    /// 返回大纲完整列表中当前光标或阅读位置所属项的下标（不考虑折叠状态）。
    pub(crate) fn outline_current_item(&self) -> Option<usize> {
        let all: Vec<usize> = (0..self.panels.outline.items.len()).collect();
        self.outline_current(&all)
    }

    /// 列出的内容来源变了（PDF、EPUB 的目录读完了）：下一帧重新提取。
    pub(in crate::app) fn outline_source_changed(&mut self) {
        self.panels.outline.source = None;
        self.request_redraw();
    }

    /// 重新提取当前文档的符号：文本在后台线程提取（没有事件循环的测试里直接提取），不是文本、
    /// 文件过大时直接换上说明；预览的 PDF 列出它的目录。
    fn refresh_outline(&mut self) {
        self.refresh_outline_with(false);
    }

    fn refresh_outline_with(&mut self, sync: bool) {
        let Some(doc) = self.editor.active() else {
            let o = &mut self.panels.outline;
            o.source = None;
            o.seen = None;
            o.due = None;
            o.pending = None;
            self.apply_outline(None, Vec::new(), Some(OutlineEmpty::NoFile));
            return;
        };
        let (id, revision) = (doc.id, doc.revision);
        let o = &mut self.panels.outline;
        o.source = Some((id, revision));
        o.seen = o.source;
        o.due = None;
        o.pending = None;
        o.anchor_tops.replace(None);
        o.kind = OutlineKind::Symbols;
        let paged = doc
            .unsupported
            .as_ref()
            .is_some_and(winc_editor::Unsupported::reads_as_pages);
        if paged {
            let path = doc.path.clone();
            let outline = self.preview.pdf.outline_of(path.as_deref());
            let empty = match outline.as_deref() {
                Some([]) => Some(OutlineEmpty::NoBookmarks),
                Some(_) => None,
                None => Some(OutlineEmpty::Reading),
            };
            let items = outline.as_deref().unwrap_or_default();
            let tops = items.iter().map(|i| i.top.unwrap_or(0.0)).collect();
            self.panels.outline.kind = OutlineKind::Pages(tops);
            let entries = items.iter().map(|i| (i.title.as_str(), i.level, i.page));
            self.apply_outline(Some(id), contents_symbols(entries), empty);
            return;
        }
        if doc.unsupported == Some(winc_editor::Unsupported::Epub) {
            let md = &self.preview.markdown;
            let current = md.doc == Some(id);
            let contents = current.then(|| md.contents.clone()).flatten();
            // 转换失败的书没有目录可读。
            let empty = match contents.as_deref() {
                Some([]) => Some(OutlineEmpty::NoContents),
                Some(_) => None,
                None if current && md.failed.is_some() => Some(OutlineEmpty::NotText),
                None => Some(OutlineEmpty::Reading),
            };
            let entries = contents.as_deref().unwrap_or_default();
            let anchors = entries.iter().map(|e| e.anchor.clone()).collect();
            self.panels.outline.kind = OutlineKind::Anchors(anchors);
            let rows =
                (entries.iter()).map(|e| (e.title.as_str(), e.level, e.anchor.as_ref().map(|_| 0)));
            self.apply_outline(Some(id), contents_symbols(rows), empty);
            return;
        }
        if let Some(items) = self.lsp_symbols(doc).map(<[Symbol]>::to_vec) {
            self.apply_outline(Some(id), items, None);
            return;
        }
        // Markdown 的预览也是可以编辑的文本，同样列出标题。
        let empty = if !doc.edits_text() {
            Some(OutlineEmpty::NotText)
        } else if doc.is_large() {
            Some(OutlineEmpty::TooLarge)
        } else {
            None
        };
        let rope = doc.text().rope().filter(|_| empty.is_none());
        let Some(rope) = rope.cloned() else {
            self.apply_outline(Some(id), Vec::new(), empty.or(Some(OutlineEmpty::TooLarge)));
            return;
        };
        let language = doc.highlighter.language();
        let proxy = (!sync).then(|| self.link.proxy.clone()).flatten();
        let Some(proxy) = proxy else {
            let items = symbols::symbols(&rope, language);
            self.apply_outline(Some(id), items, None);
            return;
        };
        // `Rope` 的克隆只复制根节点的引用，代价与文件长度无关。
        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(move || {
            let items = symbols::symbols(&rope, language);
            let _ = sender.send((id, revision, items));
            let _ = proxy.send_event(UserEvent::Outline);
        });
        self.panels.outline.pending = Some(receiver);
    }

    /// 收下后台提取好的符号；不是最近一次开始的提取（期间又切换了文档或修改了内容）时丢弃。
    pub(in crate::app) fn poll_outline(&mut self) {
        let Some(receiver) = self.panels.outline.pending.take() else {
            return;
        };
        match receiver.try_recv() {
            Ok((id, revision, items)) if self.panels.outline.source == Some((id, revision)) => {
                self.apply_outline(Some(id), items, None);
            }
            Ok(_) | Err(TryRecvError::Disconnected) => {}
            Err(TryRecvError::Empty) => self.panels.outline.pending = Some(receiver),
        }
    }

    /// 换上文档 `id` 的符号 `items`；`empty` 为没有符号时的原因，为 `None` 时按 `items` 是否为空
    /// 判断。换成另一个文档的符号时，滚动、选中和正在进行的展开收起一并重置。
    fn apply_outline(
        &mut self,
        id: Option<DocumentId>,
        items: Vec<Symbol>,
        empty: Option<OutlineEmpty>,
    ) {
        let doc = id.map(|id| {
            match self
                .editor
                .documents
                .iter()
                .find(|d| d.id == id)
                .and_then(|d| d.path.clone())
            {
                Some(path) => OutlineDoc::File(path),
                None => OutlineDoc::Untitled(id),
            }
        });
        // 文件首次列出符号时，从目录的现场读入上次的收起状态。
        if let Some(key @ OutlineDoc::File(path)) = &doc
            && !self.panels.outline.collapsed.contains_key(key)
        {
            let saved = self.saved_outline(path);
            self.panels.outline.collapsed.insert(key.clone(), saved);
        }
        let o = &mut self.panels.outline;
        let switched = o.shown != id;
        o.shown_doc = doc;
        o.empty = empty.or_else(|| items.is_empty().then_some(OutlineEmpty::NoSymbols));
        o.paths = symbol_paths(&items);
        o.items = items;
        o.shown = id;
        if switched {
            o.fold = None;
            o.scroll = 0.0;
            o.selected = None;
            o.revealed = None;
        } else {
            o.selected = o.selected.filter(|&i| i < o.items.len());
            o.fold = o.fold.filter(|f| f.symbol < o.items.len());
        }
        self.request_redraw();
    }

    /// 返回目录的现场中记录的、文件 `path` 的大纲里收起的符号。
    fn saved_outline(&self, path: &Path) -> HashSet<String> {
        self.current_session()
            .and_then(|s| s.outline.iter().find(|(file, _)| file == path))
            .map(|(_, symbols)| symbols.iter().cloned().collect())
            .unwrap_or_default()
    }

    /// 返回现场 `root`（见 [`App::session_key`]）中各文件的大纲里收起的符号，按路径排序，用于
    /// 保存现场。
    ///
    /// 以现场中已有的记录为基础，本次运行中列出过符号的文件改用当前状态；没有收起符号的文件
    /// 不记录。
    pub(in crate::app) fn outline_session(&self, root: &Path) -> Vec<(PathBuf, Vec<String>)> {
        let mut files: BTreeMap<PathBuf, Vec<String>> = self
            .state
            .session_for(root)
            .map(|s| s.outline.iter().cloned().collect())
            .unwrap_or_default();
        for (doc, set) in &self.panels.outline.collapsed {
            let OutlineDoc::File(path) = doc else {
                continue;
            };
            if !path.starts_with(root) {
                continue;
            }
            if set.is_empty() {
                files.remove(path);
            } else {
                let mut symbols: Vec<String> = set.iter().cloned().collect();
                symbols.sort_unstable();
                files.insert(path.clone(), symbols);
            }
        }
        files.into_iter().collect()
    }

    /// 第 `i` 个符号的路径是否记为已收起。
    fn path_collapsed(&self, i: usize) -> bool {
        let o = &self.panels.outline;
        let (Some(doc), Some(path)) = (&o.shown_doc, o.paths.get(i)) else {
            return false;
        };
        o.collapsed.get(doc).is_some_and(|set| set.contains(path))
    }

    /// 当前列出的各行：未被收起的上级挡住的符号（[`OutlineState::items`] 的下标），按顺序排列。
    pub(crate) fn outline_rows(&self) -> Vec<usize> {
        self.outline_rows_opening(None)
    }

    /// 绘制时的各行：下级正在展开或收起时，按展开后的样子排列，并给出动画中的那一段。
    pub(crate) fn outline_layout(&self) -> OutlineLayout {
        let Some(fold) = self
            .panels
            .outline
            .fold
            .filter(|f| f.symbol < self.panels.outline.items.len())
        else {
            return OutlineLayout {
                rows: self.outline_rows(),
                block: None,
                hidden: 0.0,
                turning: None,
            };
        };
        let rows = self.outline_rows_opening(Some(fold.symbol));
        let items = &self.panels.outline.items;
        let depth = items[fold.symbol].depth;
        let block = rows.iter().position(|&i| i == fold.symbol).map(|parent| {
            let count = rows[parent + 1..]
                .iter()
                .take_while(|&&i| items[i].depth > depth)
                .count();
            (parent + 1, parent + 1 + count)
        });
        let reveal = fold.reveal();
        let count = block.map_or(0, |(start, end)| end - start);
        OutlineLayout {
            rows,
            block,
            hidden: (1.0 - reveal) * count as f32 * TREE_ROW,
            turning: Some((fold.symbol, reveal)),
        }
    }

    /// 列出的各行，`opening` 指定的符号按展开着处理（它的下级正在收起时仍要绘制）。
    fn outline_rows_opening(&self, opening: Option<usize>) -> Vec<usize> {
        let o = &self.panels.outline;
        let mut rows = Vec::with_capacity(o.items.len());
        // 正在隐藏的下级：收起的符号的层级，比它深的符号不列出。
        let mut hidden_below: Option<usize> = None;
        for (i, symbol) in o.items.iter().enumerate() {
            if hidden_below.is_some_and(|depth| symbol.depth > depth) {
                continue;
            }
            hidden_below = None;
            rows.push(i);
            if Some(i) != opening && has_children(&o.items, i) && self.path_collapsed(i) {
                hidden_below = Some(symbol.depth);
            }
        }
        rows
    }

    /// 第 `i` 个符号是否已收起。
    pub(crate) fn outline_collapsed(&self, i: usize) -> bool {
        self.path_collapsed(i)
    }

    /// 光标所在的符号：起始行不晚于光标所在行的最后一个符号；它被收起的上级挡住时为该上级。
    /// PDF 和 EPUB 的目录按预览读到的位置：指向的位置已经到了视口上沿的最后一项。
    pub(crate) fn outline_current(&self, rows: &[usize]) -> Option<usize> {
        let doc = self.editor.active()?;
        let o = &self.panels.outline;
        let at = match &o.kind {
            OutlineKind::Symbols => {
                let line = doc.text().pos_to_line_col(doc.selection.head).0;
                o.items.iter().rposition(|s| s.line <= line)?
            }
            OutlineKind::Pages(tops) => {
                let marks = (o.items.iter().zip(tops)).map(|(s, &top)| (s.line, top));
                self.pdf_reached(marks)?
            }
            OutlineKind::Anchors(anchors) => self.book_reached(anchors)?,
        };
        // 被挡住的符号属于它前面最近的那个列出的符号（收起的上级）。
        rows.iter().rev().copied().find(|&i| i <= at)
    }

    /// 高亮的行：键盘选中的符号，没有时为光标所在的符号。
    pub(crate) fn outline_highlight(&self, rows: &[usize]) -> Option<usize> {
        let selected = self.panels.outline.selected.filter(|i| rows.contains(i));
        selected.or_else(|| self.outline_current(rows))
    }

    /// 符号列表的区域：标题行以下（在辅助栏中时没有标题行）；大纲收起时高度为 0。
    pub(crate) fn outline_list(&self) -> Rect {
        let o = self.layout.outline;
        let header = self.outline_header().h;
        Rect::new(o.x, o.y + header, o.w, o.h - header)
    }

    /// 列表的最大滚动量（逻辑像素）：内容比列表高时多留一行空白。
    pub(crate) fn outline_max_scroll(&self) -> f32 {
        let content = (self.outline_rows().len() as f32 + 1.0) * TREE_ROW;
        (content - self.outline_list().h).max(0.0)
    }

    /// 光标移到另一个符号时，把它所在的行滚动到可见；每帧绘制大纲之前调用。
    pub(crate) fn reveal_outline_current(&mut self) {
        let rows = self.outline_rows();
        let Some(current) = self.outline_current(&rows) else {
            return;
        };
        if self.panels.outline.revealed == Some(current) || self.panels.outline.selected.is_some() {
            return;
        }
        self.panels.outline.revealed = Some(current);
        if let Some(row) = rows.iter().position(|&i| i == current) {
            self.scroll_outline_to(row);
        }
    }

    /// 滚动列表使第 `row` 行完整可见；已经可见时不滚动。
    fn scroll_outline_to(&mut self, row: usize) {
        let list = self.outline_list();
        let max = self.outline_max_scroll();
        let top = row as f32 * TREE_ROW;
        let before = self.panels.outline.scroll;
        let o = &mut self.panels.outline;
        if top < o.scroll {
            o.scroll = top;
        } else if top + TREE_ROW > o.scroll + list.h {
            o.scroll = top + TREE_ROW - list.h;
        }
        o.scroll = o.scroll.clamp(0.0, max);
        self.glide_pane(ScrollTarget::Outline, before);
    }

    /// 收起或展开第 `i` 个符号。
    pub(in crate::app) fn toggle_outline(&mut self, i: usize) {
        let o = &mut self.panels.outline;
        let (Some(doc), Some(path)) = (o.shown_doc.clone(), o.paths.get(i)) else {
            return;
        };
        let set = o.collapsed.entry(doc).or_default();
        let expanding = set.remove(path);
        if !expanding {
            set.insert(path.clone());
        }
        let clock = self.clock(TREE_ANIMATION);
        self.panels.outline.fold = clock.map(|clock| OutlineFold {
            symbol: i,
            expanding,
            clock,
        });
        self.request_redraw();
    }

    /// 是否有展开着的、带下级的符号：有时「全部折叠」，否则「全部展开」。
    pub(crate) fn outline_any_expanded(&self) -> bool {
        (0..self.panels.outline.items.len())
            .any(|i| has_children(&self.panels.outline.items, i) && !self.outline_collapsed(i))
    }

    /// 全部折叠（有展开着的符号时）或全部展开。
    pub(in crate::app) fn fold_all_outline(&mut self) {
        let collapse = self.outline_any_expanded();
        let o = &mut self.panels.outline;
        let Some(doc) = o.shown_doc.clone() else {
            return;
        };
        let set = o.collapsed.entry(doc).or_default();
        for (i, path) in o.paths.iter().enumerate() {
            if !has_children(&o.items, i) {
                continue;
            }
            if collapse {
                set.insert(path.clone());
            } else {
                set.remove(path);
            }
        }
        o.selected = None;
        o.fold = None;
        self.panels.outline.scroll = self.panels.outline.scroll.min(self.outline_max_scroll());
        self.request_redraw();
    }

    /// 跳转到第 `i` 个符号并选中它的名字，焦点交给编辑区。
    pub(in crate::app) fn jump_to_outline(&mut self, i: usize) {
        let Some(symbol) = self.panels.outline.items.get(i) else {
            return;
        };
        let (line, col, len) = (symbol.line, symbol.col, symbol.name.chars().count());
        self.panels.outline.selected = None;
        self.panels.outline.revealed = Some(i);
        match &self.panels.outline.kind {
            OutlineKind::Symbols => self.jump_to(line, col, len),
            // PDF 的书签、EPUB 的目录：转到指向的位置；指向书外（网址、别的文件）的不动。
            OutlineKind::Pages(tops) => {
                if line != usize::MAX {
                    let top = tops.get(i).copied().unwrap_or(0.0);
                    self.set_focus(Focus::Editor);
                    self.scroll_pdf_to_place(line, top);
                }
            }
            OutlineKind::Anchors(anchors) => {
                if let Some(anchor) = anchors.get(i).cloned().flatten() {
                    self.set_focus(Focus::Editor);
                    self.jump_to_anchor(&anchor);
                }
            }
        }
    }

    /// 点击了大纲里的 `target`。
    pub(in crate::app) fn press_outline(&mut self, target: OutlineTarget) {
        match target {
            OutlineTarget::Row(i) => self.jump_to_outline(i),
            OutlineTarget::Arrow(i) => {
                self.set_focus(Focus::Outline);
                self.panels.outline.selected = Some(i);
                self.toggle_outline(i);
            }
            OutlineTarget::Header => self.toggle_outline_section(),
            OutlineTarget::FoldAll => self.fold_all_outline(),
        }
    }

    /// 焦点在大纲上时按下 `key`：上下键在行之间移动，左键收起或移到上级，右键展开或移到第一个
    /// 下级，回车跳转，`Esc` 把焦点还给编辑区。
    pub(in crate::app) fn outline_key(&mut self, key: &Key) {
        let rows = self.outline_rows();
        // 光标在第一个符号之前时没有高亮的行，移动选中项的键从第一行或最后一行开始。
        let Some(at) = self.outline_highlight(&rows) else {
            let row = match key {
                Key::Named(NamedKey::Escape) => return self.set_focus(Focus::Editor),
                Key::Named(NamedKey::ArrowUp | NamedKey::ArrowDown | NamedKey::Home) => 0,
                Key::Named(NamedKey::End) => rows.len().saturating_sub(1),
                _ => return,
            };
            if let Some(&target) = rows.get(row) {
                self.panels.outline.selected = Some(target);
                self.scroll_outline_to(row);
                self.request_redraw();
            }
            return;
        };
        let row = rows.iter().position(|&i| i == at).unwrap_or(0);
        let items = &self.panels.outline.items;
        let depth = items[at].depth;
        let target = match key {
            Key::Named(NamedKey::ArrowUp) => rows.get(row.wrapping_sub(1)).copied(),
            Key::Named(NamedKey::ArrowDown) => rows.get(row + 1).copied(),
            Key::Named(NamedKey::Home) => rows.first().copied(),
            Key::Named(NamedKey::End) => rows.last().copied(),
            Key::Named(NamedKey::ArrowLeft) => {
                if has_children(items, at) && !self.outline_collapsed(at) {
                    self.toggle_outline(at);
                    return;
                }
                // 上级：它前面最近的、层级更浅的符号。
                items[..at].iter().rposition(|s| s.depth < depth)
            }
            Key::Named(NamedKey::ArrowRight) => {
                if has_children(items, at) && self.outline_collapsed(at) {
                    self.toggle_outline(at);
                    return;
                }
                has_children(items, at).then_some(at + 1)
            }
            Key::Named(NamedKey::Enter) => {
                self.jump_to_outline(at);
                return;
            }
            Key::Named(NamedKey::Escape) => {
                self.set_focus(Focus::Editor);
                self.request_redraw();
                return;
            }
            _ => None,
        };
        if let Some(target) = target {
            self.panels.outline.selected = Some(target);
            let rows = self.outline_rows();
            if let Some(row) = rows.iter().position(|&i| i == target) {
                self.scroll_outline_to(row);
            }
            self.request_redraw();
        }
    }
}
