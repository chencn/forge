//! 插件页面的布局：把节点树排成行，文字按宽度折行，相邻的按钮排在同一排。顶层节点分成块，
//! 每块的排版结果按内容散列缓存，整页的结果按页面缓存。

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use cpui_render::{Font, Rect};
use winc_editor::DocumentId;
use winc_preview::markdown::Block;
use winc_typeset::{LaidBlock, Memo};

mod bars;
mod center;
mod scroll;
pub(crate) use bars::PageBars;
mod code;
mod controls;
mod flow;
mod grow;
mod item_tree;
mod media;
mod memory;
mod rich;
mod selection;
mod typeset;

pub(crate) use code::{CodeLines, code_line, code_size};
pub(crate) use controls::{COMPACT_CHEVRON, COMPACT_GAP, COMPACT_ICON, COMPACT_PAD};
pub(crate) use flow::TAB_PAD;
pub(crate) use item_tree::TreeRows;
pub(crate) use rich::{RichLines, TONE_PAD, rich_font, rich_line};
pub(crate) use selection::PagePoint;
pub(crate) use typeset::TypesetRow;

mod progress;
use crate::app::plugins::page_images::ImageId;
use crate::app::plugins::pages::controls::{Caption, HIGH, Widget};
use crate::app::plugins::pages::{Anim, ImageRef, Media, MediaSource};
use crate::app::plugins::pages::{LinkTarget, PageTree, PageView, TextTarget, Tone};
use crate::app::plugins::pages::{MAX_DEPTH, PageState, PluginPage};
use flow::{Flow, between, block_key, block_ranges, gap_kind};
use progress::{Lines, Progress};

/// 正文列的最大宽度（逻辑像素）。
const MAX_WIDTH: f32 = 720.0;
/// 页面不窄于 600 逻辑像素时，正文列两侧的留白。
const SIDE_PAD: f32 = 32.0;
/// 页面较窄时正文列两侧的留白。
const SIDE_PAD_NARROW: f32 = 12.0;
/// 标签和预览中页面上下的留白。
const TAB_PAGE_PAD: f32 = 16.0;
/// 编辑区右边的面板中页面底部的留白（与窄页左右留白对称；顶部与窗口顶栏按钮居中对齐）。
const PANEL_PAGE_PAD: f32 = 12.0;
/// 终端停靠栏中页面上下的留白。
const DOCK_PAGE_PAD: f32 = 8.0;
/// 标题的字号比正文大多少（逻辑像素）。
const HEADING_GROW: f32 = 6.0;
/// 正文的行高与字号之比。
const TEXT_LEADING: f32 = 1.55;
/// 标题的行高与字号之比。
const HEADING_LEADING: f32 = 1.4;
/// 按钮的高度（逻辑像素）。
pub(crate) const BUTTON_H: f32 = 28.0;
/// 紧凑药丸标签按钮的高度（逻辑像素）。
pub(crate) const CHIP_H: f32 = 24.0;
/// 代码块的水平和垂直内边距（逻辑像素），与卡片 10/8 网格一致。
pub(crate) const CODE_PAD_X: f32 = 10.0;
pub(crate) const CODE_PAD_Y: f32 = 8.0;
/// 左侧竖线引导轨容器的左缩进（逻辑像素），与披露箭头及 16px 工具图标文字齐平。
pub(crate) const RAIL_PAD: f32 = 30.0;
/// 轻量内联披露折叠标题的高度（逻辑像素），与单行交互工具行保持一致（28px）。
pub(crate) const DISCLOSURE_H: f32 = 28.0;
pub(crate) const TAB_H: f32 = 30.0;
/// 列表相邻两项之间的间距（逻辑像素）。
pub(crate) const LIST_GAP: f32 = 4.0;
/// 列表记号与项文字之间的间距（逻辑像素）。
pub(crate) const LIST_MARKER_GAP: f32 = 8.0;
/// 进度条的高度（逻辑像素）。
pub(crate) const PROGRESS_H: f32 = 6.0;
/// 当前帧没有显示的布局数上限。
const CACHED: usize = 4;

/// 排版时量取文字宽度和多行输入框高度的一方。
pub(crate) trait PageMeasure {
    /// 一段文字在字体 `font` 下的宽度（逻辑像素）。
    fn text(&mut self, font: Font, text: &str) -> f32;
    /// 标识为 `id` 的多行输入框在宽度 `width` 下按内容折行后的高度（逻辑像素）。
    fn field(&mut self, id: &str, width: f32) -> f32;
    /// 命名图片按实际内容核对版本。
    fn asset(&self, _name: &str) -> Option<u64> {
        None
    }
    /// 登记图片，返回按密度换算后的逻辑尺寸和解码是否失败。
    fn image(&mut self, _source: &MediaSource) -> (Option<(f32, f32)>, bool) {
        (None, false)
    }
    /// 取出这个块排版依赖的图片。
    fn take_images(&mut self) -> HashMap<ImageId, MediaSource> {
        HashMap::new()
    }
    /// 排出 `job` 中的各块，结果与 `job.blocks` 一一对应，排版缓存用 `memo`。
    fn typeset(&mut self, job: &TypesetJob<'_>, memo: &mut Memo) -> Vec<LaidBlock>;
}

/// 请排版引擎排出的一串 Markdown 块。
pub(crate) struct TypesetJob<'a> {
    /// 要排的各块。
    pub blocks: &'a [Block],
    /// 折叠块的出现次序。
    pub repeats: &'a [u32],
    /// 在读取线程上解析的图片引用。
    pub images: &'a [ImageRef],
    /// 块的宽度（逻辑像素）。
    pub width: f32,
    /// 正文字号（逻辑像素）。
    pub size: f32,
    /// 点过、和原文开合相反的折叠块。
    pub toggled: &'a HashSet<u64>,
}

/// 列表中的一项。
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ListItem {
    /// 记号：圆点或序号。
    pub marker: String,
    /// 折行后的各行文字。
    pub lines: Lines,
}

/// 标签条上的一个标题，位置相对标签条的左上角。
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct TabTitle {
    /// 标题文字。
    pub text: String,
    /// 标题的标识，见 [`crate::app::plugins::pages::title_mark`]。
    pub mark: u64,
    /// 左边的位置（逻辑像素）。
    pub x: f32,
    /// 上沿的位置（逻辑像素），标题放不下一排时换到下一排。
    pub y: f32,
    /// 宽度（逻辑像素）。
    pub w: f32,
}

/// 页面中一行的内容。
#[derive(Debug, Clone)]
pub(crate) enum RowKind {
    /// 视口内自行滚动的文档。
    DocumentView(Arc<str>, crate::app::plugins::pages::DocumentSpec),
    /// 由插件绘制的画布。
    Canvas(Arc<str>, crate::app::plugins::code::views::CanvasSpec),
    /// 可激活节点的完整范围，排在内容之前，包含内边距和行间空白。
    Activation(Arc<str>),
    /// 标题，值为折行后的各行文字。
    Heading(Lines),
    /// 段落，值为折行后的各行文字。
    Text(Lines),
    /// 次要颜色的段落，值为折行后的各行文字。
    Muted(Lines),
    /// 带样式的段落。
    Rich(RichLines),
    /// 代码块，值为各行（每行是按位置排列的着色段）及可选的右侧行内动作按钮。
    Code(CodeLines, Option<crate::app::plugins::pages::CodeAction>),
    /// 链接。
    Link {
        /// 折行后的各行文字。
        lines: Lines,
        /// 键盘焦点键。
        key: Arc<str>,
        /// 点击时的去向。
        target: LinkTarget,
    },
    /// 列表。
    List {
        /// 各项。
        items: Vec<ListItem>,
        /// 记号一列的宽度，项文字从这里起排。
        indent: f32,
    },
    /// 进度条或行内旋转加载指示器。
    Progress {
        /// 进度，千分之几；为 `None` 时表示不确定进度的加载条。
        permille: Option<u16>,
        /// 条上方折行后的说明，没有说明时为空。
        caption: Lines,
        /// 条或转圈的色调。
        tone: Option<Tone>,
        /// 是否绘制为行内原生旋转圆弧。
        spinner: bool,
        /// 细加载条是否铺满面板左右边缘。
        bleed: bool,
    },
    /// 独立裁剪的容器，子行纵坐标从内边距下沿算起。
    Container {
        /// 滚动到末尾时是否跟随新增内容。
        end: bool,
        /// 是否占满剩余高度，高度由 `grow` 模块在整页排好后确定。
        grow: bool,
        /// 占满剩余高度的容器内容不足时纵向居中：已经加到子行纵坐标上的位移。
        middle: Option<f32>,
        /// 点击整个范围时发回插件的标识，范围内的控件仍按自己的方式响应。
        click: Option<Arc<str>>,
        /// 是否用选中行的底色绘制，只用于非卡片容器。
        selected: bool,
        /// 仅在指针悬停或内部控件聚焦时绘制内容。
        hover_reveal: bool,
        /// 接收放下的文件时发回插件的标识。
        drop: Option<Arc<str>>,
        /// 卡片的选中状态。
        card: Option<bool>,
        /// 是否用无边框轻底色表面绘制。
        surface: bool,
        /// 是否用左侧 1px 细竖线引导轨样式绘制。
        rail: bool,
        /// 是否作为悬浮弹层绘制在锚点上方，不占据文档流高度。
        float_above: bool,
        /// 展开收起过渡比例（1.0 为完全展开，< 1.0 时裁剪并淡入淡出）。
        reveal: f32,
        /// 上下内边距。
        pad: f32,
        /// 可滚动容器的标识。
        key: Option<Arc<str>>,
        /// 背景图的来源和显示尺寸（逻辑像素），固定在容器可见区域的正中。
        backdrop: Option<(MediaSource, (f32, f32))>,
        /// 是否含占满正文列的树形列表，见 [`TreeRows::full`]。
        full: bool,
        /// 子行及其纵向索引。
        content: Arc<Laid>,
    },
    /// 按钮。
    Button {
        /// 点击时发回插件的标识。
        id: Arc<str>,
        /// 按钮文字。
        text: String,
        /// 已解析的图标。
        icon: Option<crate::app::plugins::pages::ButtonImage>,
        /// 是否只绘制图标。
        compact: bool,
        /// 是否用强调色绘制。
        primary: bool,
        /// 是否用轻量无底色样式绘制（悬停时显现底色）。
        subtle: bool,
        /// 是否用紧凑药丸标签样式绘制。
        chip: bool,
        /// 药丸标签右侧是否绘制内联关闭「×」记号。
        dismiss: bool,
        /// 是否不可点击。
        disabled: bool,
        /// 悬停时的提示。
        tip: Option<Arc<str>>,
    },
    /// 输入框。
    Input {
        /// 说明和可用状态。
        caption: Caption,
        /// 说明占用的宽度。
        label: f32,
        /// 输入框标识。
        id: Arc<str>,
        /// 没有文字时显示的提示。
        placeholder: String,
        /// 是否接收粘贴的图片和放下的文件。
        images: bool,
    },
    /// 交互控件、左侧说明的宽度和每行按钮数。
    Control {
        /// 控件标识。
        id: Arc<str>,
        /// 说明和可用状态。
        caption: Caption,
        /// 说明占用的宽度。
        label: f32,
        /// 渲染时的控件取值。
        widget: Widget,
        /// 每行选项数。
        columns: usize,
    },
    /// 分隔线。
    Separator {
        /// 是否铺满面板左右边缘。
        bleed: bool,
    },
    /// 排版引擎排好的一块 Markdown、公式或表格。
    Typeset(TypesetRow),
    /// 图片和热点坐标的缩放比例。
    Media(Media, f32),
    /// 动画的焦点键、内容、图片宽度和热点坐标的缩放比例。
    Anim(Arc<str>, Anim, f32, f32),
    /// 标签组的标签条。
    TabStrip {
        /// 标签组的焦点键。
        key: Arc<str>,
        /// 各标题。
        titles: Vec<TabTitle>,
        /// 打开的标签页。
        open: Option<u16>,
        /// 底部分隔线是否铺满面板左右边缘。
        bleed: bool,
        /// 底部分隔线上是否绘制加载进度滑条。
        loading: bool,
        /// 每个标签右侧是否绘制内联关闭按钮。
        closable: bool,
    },
    /// 折叠面板中的一个标题。
    AccordionHead {
        /// 折叠面板的焦点键。
        key: Arc<str>,
        /// 第几个子节点的标题。
        index: u16,
        /// 是否为轻量无底色披露行样式。
        subtle: bool,
        /// 标题文字。
        title: String,
        /// 标题的标识，见 [`crate::app::plugins::pages::title_mark`]。
        mark: u64,
        /// 这个子节点是否打开。
        open: bool,
        /// 键盘是否作用于这个子节点，焦点在折叠面板上时它显示焦点。
        cursor: bool,
    },
    /// 树形列表的标识和各行。
    Tree(Arc<str>, TreeRows),
}

/// 页面中的一行，位置相对所在块的左上角。
#[derive(Debug, Clone)]
pub(crate) struct PageRow {
    /// 所属节点在顶层块中的位置，无标识的行沿用所属容器。
    anchor: Option<u16>,
    /// 左边距正文列左沿的距离（逻辑像素）。
    pub x: f32,
    /// 上沿距所在块上沿的距离（逻辑像素）。
    pub y: f32,
    /// 行的高度（逻辑像素）。
    pub h: f32,
    /// 行的宽度（逻辑像素），按钮为按钮的宽度，链接为最长一行的宽度，居中容器中的文字也是，
    /// 其余为所在列的宽度。
    pub w: f32,
    /// 行的内容。
    pub kind: RowKind,
    target: Option<Arc<TextTarget>>,
}

impl PageRow {
    /// 这一行是否含焦点键为 `key` 的可聚焦节点。
    pub(crate) fn holds(&self, key: &str) -> bool {
        match &self.kind {
            RowKind::Button {
                id,
                disabled: false,
                ..
            } => **id == *key,
            RowKind::Input { id, caption, .. } => !caption.disabled && **id == *key,
            RowKind::Control {
                id,
                caption,
                widget,
                ..
            } => {
                !caption.disabled
                    && (**id == *key || widget.range() && key.strip_suffix(HIGH) == Some(id))
            }
            RowKind::Activation(own)
            | RowKind::Anim(own, ..)
            | RowKind::Tree(own, _)
            | RowKind::Canvas(own, _)
            | RowKind::Link { key: own, .. }
            | RowKind::TabStrip { key: own, .. } => **own == *key,
            RowKind::AccordionHead {
                key: own, cursor, ..
            } => *cursor && **own == *key,
            RowKind::Rich(lines) => lines.focused_span(key).is_some(),
            RowKind::Typeset(row) => row.links.iter().any(|(_, k)| &**k == key),
            _ => false,
        }
    }

    /// 焦点键为 `key` 的节点在这一行中的上沿和高度（相对所在块的上沿），这一行不含它时为
    /// `None`。Markdown 中的链接只占它所在的那几行。
    fn focus_box(&self, key: &str, option: Option<u16>) -> Option<(f32, f32)> {
        if let (Some(at), RowKind::Control { id, columns, .. }) = (option, &self.kind)
            && &**id == key
        {
            return Some((
                self.y + (usize::from(at) / columns) as f32 * BUTTON_H,
                BUTTON_H,
            ));
        }
        if let RowKind::TabStrip {
            key: id,
            titles,
            open: Some(at),
            ..
        } = &self.kind
            && &**id == key
        {
            let title = titles.get(usize::from(*at))?;
            return Some((self.y + title.y, TAB_H));
        }
        if let RowKind::Rich(lines) = &self.kind {
            let span = lines.focused_span(key)?;
            let at = lines.first_line(span)?;
            let pad = if lines.tone.is_some() { TONE_PAD } else { 0.0 };
            let h = (self.h - 2.0 * pad) / lines.len() as f32;
            return Some((self.y + pad + h * at as f32, h));
        }
        if let RowKind::Anim(id, ..) = &self.kind {
            return (&**id == key).then_some((self.y + self.h - BUTTON_H, BUTTON_H));
        }
        if let RowKind::Typeset(row) = &self.kind {
            let (at, _) = row.links.iter().find(|(_, k)| &**k == key)?;
            let winc_typeset::Item::Link { rect, .. } = row.laid.items.get(*at)? else {
                return None;
            };
            return Some((self.y + rect.y, rect.h));
        }
        self.holds(key).then_some((self.y, self.h))
    }
}

/// 相邻两行之间按种类而定的间距类别。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Gap {
    /// 按钮。
    Button,
    /// 标题。
    Heading,
    /// 其余节点。
    Other,
}

/// 有标识的节点按文档顺序登记，容器路径记录各层的行号加一。
#[derive(Debug, Clone)]
struct Position {
    id: Arc<str>,
    row: u16,
    y: f32,
    h: f32,
    route: [u16; MAX_DEPTH],
}

/// 一个块排好的各行。
#[derive(Debug, Clone)]
pub(crate) struct Laid {
    widths: Vec<Option<f32>>,
    anchors: Vec<Position>,
    fields: Vec<FieldSlot>,
    sections: Vec<u64>,
    /// 各行，位置相对块的上沿。
    pub rows: Vec<PageRow>,
    /// 按绘制顺序分组的纵向范围，横排子列的行可以重叠。
    bounds: Vec<(f32, f32)>,
    /// 这个块依赖的图片，重用排版结果时一并保留。
    pub images: HashMap<ImageId, MediaSource>,
    /// 块的高度（逻辑像素）。
    pub h: f32,
}

impl Laid {
    fn bounds(rows: &[PageRow]) -> Vec<(f32, f32)> {
        if rows.len() <= 16 {
            return Vec::new();
        }
        let leaves = rows.len().div_ceil(16).next_power_of_two();
        let mut bounds = vec![(f32::INFINITY, f32::NEG_INFINITY); leaves * 2];
        for (slot, group) in bounds[leaves..].iter_mut().zip(rows.chunks(16)) {
            for row in group {
                slot.0 = slot.0.min(row.y);
                slot.1 = slot.1.max(row.y + row.h);
            }
        }
        for at in (1..leaves).rev() {
            let (a, b) = (bounds[2 * at], bounds[2 * at + 1]);
            bounds[at] = (a.0.min(b.0), a.1.max(b.1));
        }
        bounds
    }

    /// 按原绘制顺序访问与视口相交的行。
    pub(crate) fn visible(&self, top: f32, bottom: f32, mut draw: impl FnMut(&PageRow)) {
        self.visit(1, top, bottom, &mut |_, row| draw(row));
    }

    fn visit(&self, at: usize, top: f32, bottom: f32, draw: &mut impl FnMut(usize, &PageRow)) {
        if let Some(&(lo, hi)) = self.bounds.get(at)
            && (lo >= bottom || hi <= top)
        {
            return;
        }
        let leaves = (self.bounds.len() / 2).max(1);
        if at < leaves {
            self.visit(at * 2, top, bottom, draw);
            self.visit(at * 2 + 1, top, bottom, draw);
        } else {
            let first = (at - leaves) * 16;
            for (i, row) in self.rows[first..(first + 16).min(self.rows.len())]
                .iter()
                .enumerate()
            {
                if row.y < bottom && row.y + row.h > top {
                    draw(first + i, row);
                }
            }
        }
    }

    /// 按文档顺序遍历各级容器内的行，用于核对排版缓存和链接。
    pub(crate) fn all_rows(&self) -> impl Iterator<Item = &PageRow> + Clone {
        let mut rows = self.rows.iter();
        let mut parents = Vec::new();
        std::iter::from_fn(move || {
            loop {
                if let Some(row) = rows.next() {
                    if let RowKind::Container { content, .. } = &row.kind {
                        parents.push(rows.clone());
                        rows = content.rows.iter();
                    }
                    return Some(row);
                }
                rows = parents.pop()?;
            }
        })
    }

    /// 各行用到的排版缓存条目，见 [`Memo::sweep`]。
    fn memo_keys(&self) -> impl Iterator<Item = &[u64]> + Clone {
        self.all_rows().filter_map(|row| match &row.kind {
            RowKind::Typeset(row) => Some(&*row.laid.memo),
            _ => None,
        })
    }
}

/// 排版引擎的排版缓存，包一层以便布局派生 `Debug`。
#[derive(Default)]
struct PageMemo(Memo);

impl std::fmt::Debug for PageMemo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PageMemo")
            .field("entries", &self.0.len())
            .finish()
    }
}

/// 页面中的一个块：一个顶层节点，或相邻的一串顶层按钮。
#[derive(Debug, Clone)]
pub(crate) struct TopBlock {
    first: usize,
    media: Option<u64>,
    hash: u64,
    /// 上沿距正文列上沿的距离（逻辑像素）。
    pub y: f32,
    /// 排好的各行。
    pub laid: Arc<Laid>,
}

/// 截短后的标签：可用宽度的位模式和是否从末尾截短，然后是原文和截短的结果。
pub(crate) type Labels = HashMap<(u32, bool), HashMap<String, String>>;

/// 决定排版结果的字体参数：正文字号和界面字体的一项度量。字体设置改变时布局随之重排。
pub(crate) type PageFont = [f32; 2];

/// 布局所依据的内容和尺寸，相同时布局仍然有效。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct LayoutKey {
    /// 内容的版本号。
    pub revision: u64,
    /// 显示状态的版本号。
    pub view: u64,
    /// 正文列的宽度（逻辑像素）。
    pub width: f32,
    /// 字体参数。
    pub font: PageFont,
    /// 配色的标识：排版引擎把颜色算进了排版结果，换配色时随之重排。
    pub theme: u64,
    /// 进程图片库的版本号。
    pub images: u64,
    /// 页面有 grow 容器时可用的内容高度（逻辑像素），没有时为 `None`。
    pub height: Option<f32>,
}

/// 排版时一个多行输入框的宽度和高度。
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct FieldSlot {
    /// 输入框标识。
    pub id: Arc<str>,
    /// 宽度（逻辑像素）。
    pub width: f32,
    /// 按内容折行后的高度（逻辑像素）。
    pub h: f32,
}

/// 多行输入框的排版结果。
#[derive(Debug)]
pub(crate) struct FieldLines {
    /// 绘制字体。
    pub font: Font,
    /// 组字起点、光标位置和文字。
    pub preedit: Option<(usize, Option<usize>, String)>,
    /// 折好的行。
    pub wrap: crate::field::AreaWrap<crate::field::Rows>,
    /// 按字节起点缓存字素宽度。
    pub widths: std::collections::VecDeque<f32>,
    /// 已生成坐标的可见行和光标邻域。
    pub spans: Option<[(usize, usize); 2]>,
    /// 下一次绘制需要覆盖的行数。
    pub needed: usize,
    /// 断行稳定后可以接回的末段。
    pub tail: Option<Box<FieldTail>>,
}

/// 旧行首在新文字中的偏移，断行稳定后复用。
#[derive(Debug)]
pub(crate) struct FieldTail {
    /// 可复用行的起点。
    pub starts: crate::field::Rows,
}

/// 代码框的着色，由后台任务计算，算完之前沿用按编辑位置移动的上一次结果。
#[derive(Debug)]
pub(crate) struct CellTokens {
    /// 所着色的文字版本。
    pub revision: u64,
    /// 所着色的语言。
    pub language: Arc<str>,
    /// 所着色的文字，过长而不着色时为空。
    pub text: Arc<String>,
    /// 后台任务是否已提交，任务满额时在以后的帧中重试。
    pub started: bool,
    /// 后台任务写入的逐字节词法类别。
    pub result: Arc<std::sync::OnceLock<Vec<winc_syntax::TokenKind>>>,
    /// 结果写入之前使用的逐字节词法类别。
    pub interim: Vec<winc_syntax::TokenKind>,
}

/// 由窗格布局持有的输入框绘制缓存。
#[derive(Debug, Default)]
pub(crate) struct FieldPaint {
    /// 此输入框在标签中的位置。
    pub index: usize,
    /// 折行结果。
    pub lines: Option<Box<FieldLines>>,
    /// 按文字版本、宽度、字体、缩放和字宽复用高度。
    pub measured: Option<(u64, f32, Font, f32, f32, f32)>,
    /// 本帧需要详细坐标。
    pub used: bool,
    /// 代码框的着色。
    pub tokens: Option<CellTokens>,
    /// 上次在各层容器内定位的文字版本、光标位置和折行方向。
    pub follow: Option<(u64, usize, bool)>,
    /// 窗格持有几何，输入框只持有弱引用。
    pub geometry: Option<Arc<crate::field::FieldView>>,
}

/// 一个页面的布局。
#[derive(Debug)]
pub(crate) struct PageLayout {
    /// 页面所在标签的文档标识。
    pub doc: DocumentId,
    /// 绘制该布局的编辑区窗格，侧栏和面板中的页面为 `None`。
    pub pane: Option<winc_editor::panes::PaneId>,
    /// 后台窗格保留独立的宽度和输入几何。
    pub background: Option<winc_editor::panes::PaneId>,
    /// 内容左沿、页面原点及绘制比例。
    pub placement: (f32, f32, f32),
    /// 各输入框的绘制缓存。
    pub wraps: HashMap<String, FieldPaint>,
    /// 仅保存当前布局中需要截短的标签，按可用宽度、截法和原文查找。
    pub labels: Labels,
    /// 滑块和播放控件的读数按取值缓存。
    pub readouts: HashMap<Arc<str>, (crate::app::plugins::pages::controls::Thumbs, String)>,
    /// 绘制时可见项序号的缓冲区。
    pub shown: Vec<u32>,
    /// 排版所依据的内容和尺寸。
    pub key: LayoutKey,
    /// 仅遍历上次和本次可见或有焦点的输入框。
    pub resident: Vec<Arc<str>>,
    /// 最后一次核对的输入版本。
    pub edit: u64,
    /// 上次绘制时接收输入的控件。
    pub typing: Option<Arc<str>>,
    /// 布局与详细坐标保留的字节数。
    storage: usize,
    geometry_bytes: Arc<usize>,
    details: usize,
    /// 各块，按位置从上到下排列。
    pub blocks: Vec<TopBlock>,
    /// 可以重用的块，键为块的内容散列。
    cache: HashMap<u64, Arc<Laid>>,
    sections: HashMap<u64, typeset::Section>,
    named: HashMap<Arc<str>, Option<u64>>,
    /// 剩余排版块在下一帧继续。
    pub pending: bool,
    /// 分帧更新期间保留上一帧完整块和高度，避免页面闪烁截断。
    frozen: Option<(Vec<TopBlock>, f32)>,
    /// 该版本的可见布局超过窗口额度。
    pub too_large: bool,
    progress: Progress,
    dependencies: HashMap<ImageId, Vec<u64>>,
    drawn: bool,
    /// 排版引擎的排版缓存，宽度、字体和配色都不变时跨次排版保留。
    memo: PageMemo,
    /// 全部块的总高度（逻辑像素），不含上下留白。
    pub height: f32,
    /// 上次绘制时内容滚动的上限（逻辑像素）。
    pub max_scroll: f32,
    /// 上次绘制时的视口高度和页面顶部的留白。
    pub viewport: (f32, f32),
    /// 页面和各层容器的可见滚动条。
    pub bars: PageBars,
}

/// 返回页面区域 `area` 中正文列的左边和宽度（逻辑像素）。
pub(crate) fn page_column(area: Rect, wide: bool, panel: bool) -> (f32, f32) {
    let pad = if !panel && area.w >= 600.0 {
        SIDE_PAD
    } else {
        SIDE_PAD_NARROW
    };
    let width = (area.w - pad * 2.0)
        .clamp(1.0, if wide || panel { 1200.0 } else { MAX_WIDTH })
        .floor();
    let left = (area.x + (area.w - width) / 2.0).round();
    (left, width)
}

/// 返回页面 `page` 内容顶部和底部的留白 `(top, bottom)`（逻辑像素），随页面所在的位置取值。
/// 侧栏视图和收缩栏的内容紧接标题行，与文件树到标题行的间距相同；编辑区右边的面板首行与窗口
/// 顶栏水平对齐（顶部留白匹配 `TOP_BAR` 中按钮的居中偏移），底部与窄页左右留白对称。
pub(crate) fn page_pad(page: &PluginPage) -> (f32, f32) {
    if page.sidebar || page.section {
        let pad = winc_theme::SIDEBAR_LIST_GAP;
        (pad, pad)
    } else if page.panel {
        (
            ((winc_theme::TOP_BAR - BUTTON_H) / 2.0).round(),
            PANEL_PAGE_PAD,
        )
    } else if page.dock {
        (DOCK_PAGE_PAD, DOCK_PAGE_PAD)
    } else {
        (TAB_PAGE_PAD, TAB_PAGE_PAD)
    }
}

/// 返回字号为 `size` 的正文一行的高度（逻辑像素）。
pub(crate) fn text_line(size: f32) -> f32 {
    (size * TEXT_LEADING).round()
}

/// 返回正文字号为 `size` 时标题的字号（逻辑像素）。
pub(crate) fn heading_size(size: f32) -> f32 {
    size + HEADING_GROW
}

/// 返回正文字号为 `size` 时标题一行的高度（逻辑像素）。
pub(crate) fn heading_line(size: f32) -> f32 {
    (heading_size(size) * HEADING_LEADING).round()
}

impl PageLayout {
    /// 绘制与滚动使用的块列表：分帧排版未完成时沿用上一帧完整内容。
    pub(crate) fn display_blocks(&self) -> &[TopBlock] {
        self.frozen
            .as_ref()
            .map_or(&self.blocks, |(blocks, _)| blocks)
    }

    /// 绘制与滚动使用的总高度：分帧排版未完成时沿用上一帧完整高度。
    pub(crate) fn display_height(&self) -> f32 {
        self.frozen.as_ref().map_or(self.height, |(_, h)| *h)
    }

    /// 图片库变化后只核对本布局引用的名称。
    pub(crate) fn refresh_assets(&mut self, revision: u64, measure: &dyn PageMeasure) {
        if self.key.images != revision
            && self
                .named
                .iter()
                .all(|(name, old)| measure.asset(name) == *old)
        {
            self.key.images = revision;
        }
    }

    /// 按 `key` 中的宽度和字体排出内容 `tree`，标签组按显示状态 `view` 打开子节点。
    ///
    /// `old` 是这个页面上一次的布局，宽度和字体相同时内容散列未变的块直接重用。
    pub(crate) fn new(
        doc: DocumentId,
        (tree, view): (&PageTree, &PageView),
        key: LayoutKey,
        old: Option<PageLayout>,
        measure: &mut dyn PageMeasure,
    ) -> PageLayout {
        let mut old = old;
        let mut progress = Progress::default();
        let mut partial = None;
        let prev_frozen = old.as_mut().and_then(|layout| {
            let same = layout.key.width == key.width
                && layout.key.font == key.font
                && layout.key.theme == key.theme;
            let content_changed = layout.key.revision != key.revision
                || layout.key.view != key.view
                || layout.key.images != key.images;
            if !same {
                None
            } else if layout.pending {
                layout.frozen.take()
            } else if content_changed {
                Some((std::mem::take(&mut layout.blocks), layout.height))
            } else {
                None
            }
        });
        if let Some(layout) = &mut old
            && layout.pending
            && layout.key.width == key.width
            && layout.key.font == key.font
            && layout.key.theme == key.theme
            && let Some(block) = layout.blocks.pop()
            && let Some(laid) = Arc::into_inner(block.laid)
        {
            progress = std::mem::take(&mut layout.progress);
            partial = Some((block.hash, laid));
        }
        let (mut cache, mut memo, sections) = match old {
            Some(old)
                if old.key.width == key.width
                    && old.key.font == key.font
                    && old.key.theme == key.theme =>
            {
                (old.cache, old.memo, old.sections)
            }
            _ => (HashMap::new(), PageMemo::default(), HashMap::new()),
        };
        memo.0.prepare(winc_typeset::memo_key(|hasher| {
            use std::hash::Hash;
            (key.width.to_bits(), key.font.map(f32::to_bits), key.theme).hash(hasher);
        }));
        let mut flow = Flow {
            m: measure,
            view,
            memo: &mut memo.0,
            size: key.font[0],
            width: key.width,
            fields: Vec::new(),
            anchors: Vec::new(),
            anchor: None,
            route: [0; MAX_DEPTH],
            sections,
            used: Vec::new(),
            progress: Progress::default(),
            widths: Vec::new(),
            width_at: 0,
            remaining: 512,
            pending: false,
            grows: false,
            center: false,
            row: None,
        };
        let mut named = HashMap::new();
        let mut live = HashSet::new();
        let mut fresh: HashMap<u64, Arc<Laid>> = HashMap::new();
        let mut blocks = Vec::new();
        let mut dependencies: HashMap<ImageId, Vec<u64>> = HashMap::new();
        let (mut y, mut prev) = (0.0, None);
        let mut ends = Vec::new();
        for range in block_ranges(&tree.roots) {
            let start = range.start;
            let hash = block_key(
                &tree.roots,
                range.clone(),
                view,
                &mut |source| match source {
                    MediaSource::Key(name, _) => named
                        .entry(name.clone())
                        .or_insert_with(|| flow.m.asset(name))
                        .unwrap_or_default(),
                    MediaSource::Blob(blob) => blob.hash,
                },
            );
            let (first, last) = (
                gap_kind(&tree.roots[range.start]),
                gap_kind(&tree.roots[range.end - 1]),
            );
            let reused = fresh
                .get(&hash)
                .or_else(|| cache.get(&hash))
                .filter(|laid| {
                    laid.fields
                        .iter()
                        .all(|s| flow.m.field(&s.id, s.width) == s.h)
                });
            let laid = match reused {
                Some(laid) => Arc::clone(laid),
                None => {
                    // 高度变化时复用同一内容的子行，仅更新输入框高度和各行位置。
                    let previous = if partial
                        .as_ref()
                        .is_some_and(|(old_hash, _)| *old_hash == hash)
                    {
                        flow.progress = std::mem::take(&mut progress);
                        partial.take().map(|(_, laid)| laid)
                    } else {
                        cache.remove(&hash).and_then(Arc::into_inner)
                    };
                    let images = previous.map(|mut laid| {
                        let images = std::mem::take(&mut laid.images);
                        flow.widths = std::mem::take(&mut laid.widths);
                        flow.progress.recover(laid);
                        images
                    });
                    let mut laid = flow.block(&tree.roots, range);
                    if let Some(images) = images {
                        laid.images.extend(images);
                    }
                    Arc::new(laid)
                }
            };
            for path in laid.images.keys() {
                dependencies.entry(*path).or_default().push(hash);
            }
            live.extend(laid.sections.iter().copied());
            if !flow.pending {
                fresh.insert(hash, Arc::clone(&laid));
            }
            if let Some(prev) = prev {
                y += between(prev, first);
            }
            let h = laid.h;
            ends.push((first, last));
            blocks.push(TopBlock {
                first: start,
                media: tree.roots[start]
                    .has_images()
                    .then_some(tree.roots[start].hash),
                hash,
                y,
                laid,
            });
            y += h;
            prev = Some(last);
            if flow.pending {
                break;
            }
        }
        let pending = flow.pending;
        if let Some(room) = key.height {
            y = grow::fit_blocks(&mut blocks, &ends, room);
            if (y - room).abs() < 0.01 {
                y = room;
            }
            if !pending {
                for block in blocks.iter().filter(|block| grow::grows(block)) {
                    fresh.insert(block.hash, Arc::clone(&block.laid));
                }
            }
        }
        let progress = if pending {
            flow.progress
        } else {
            Progress::default()
        };
        let mut sections = flow.sections;
        sections.retain(|key, _| live.contains(key));
        memo.0
            .sweep(fresh.values().flat_map(|laid| laid.memo_keys()));
        let mut layout = PageLayout {
            doc,
            pane: None,
            background: None,
            placement: (0.0, 0.0, 1.0),
            wraps: HashMap::new(),
            labels: HashMap::new(),
            readouts: HashMap::new(),
            shown: Vec::new(),
            key,
            resident: Vec::new(),
            typing: None,
            edit: view.edit.0,
            storage: 0,
            geometry_bytes: Default::default(),
            details: 0,
            blocks,
            dependencies,
            drawn: false,
            cache: fresh,
            named,
            pending,
            frozen: if pending { prev_frozen } else { None },
            too_large: false,
            progress,
            sections,
            memo,
            height: y,
            max_scroll: 0.0,
            viewport: (0.0, 0.0),
            bars: PageBars::default(),
        };
        layout.account(tree);
        layout
    }
}

/// 各个页面最近一次排好的布局。
#[derive(Debug, Default)]
pub(crate) struct PageLayouts {
    entries: Vec<PageLayout>,
    charged: HashSet<usize>,
}

impl PageLayouts {
    /// 取出页面 `doc` 的布局，绘制后用 [`PageLayouts::put`] 放回。
    pub(crate) fn take(
        &mut self,
        doc: DocumentId,
        background: Option<winc_editor::panes::PaneId>,
    ) -> Option<PageLayout> {
        let index = self
            .entries
            .iter()
            .position(|layout| layout.doc == doc && layout.background == background)?;
        Some(self.entries.remove(index))
    }

    /// 绘制结束后再清理本帧未用的布局。
    pub(crate) fn put(&mut self, mut layout: PageLayout) {
        layout.finish_fields();
        layout.drawn = true;
        self.entries.push(layout);
    }

    /// 清理离屏布局后，只有可继续排版的可见输入框才需要下一帧。
    pub(crate) fn finish(&mut self) -> bool {
        let mut resume = self.evict();
        let mut drop = self
            .entries
            .iter()
            .filter(|l| !l.drawn)
            .count()
            .saturating_sub(CACHED);
        self.entries.retain_mut(|layout| {
            if !layout.drawn && drop != 0 {
                drop -= 1;
                return false;
            }
            if !layout.drawn {
                layout.bars = PageBars::default();
            } else {
                resume |= layout.resident.iter().any(|id| {
                    layout.wraps.get(&**id).is_some_and(|field| {
                        field.wrapping()
                            && field
                                .lines
                                .as_ref()
                                .is_some_and(|lines| lines.wrap.lines() < lines.needed)
                    })
                });
            }
            layout.drawn = false;
            true
        });
        resume
    }

    /// 仅使使用该图片尺寸的布局及其对应块失效。
    pub(crate) fn invalidate_image(&mut self, path: ImageId) {
        for layout in &mut self.entries {
            if let Some(keys) = layout.dependencies.get(&path) {
                layout.key.revision = 0;
                let mut clear_frozen = false;
                for key in keys {
                    layout.cache.remove(key);
                    if layout.pending && layout.blocks.last().is_some_and(|b| b.hash == *key) {
                        layout.pending = false;
                        clear_frozen = true;
                        layout.progress = Progress::default();
                    }
                }
                if clear_frozen {
                    layout.clear_frozen();
                }
            }
        }
    }

    /// 立即释放被替换的内嵌图片，保留其他顶层块和正在续排的行。
    pub(crate) fn replace_media(&mut self, doc: DocumentId, new: &PageTree) {
        for layout in self.entries.iter_mut().filter(|l| l.doc == doc) {
            let mut last = layout.blocks.len();
            let mut changed = false;
            layout.blocks.retain(|block| {
                last -= 1;
                let at = block.first;
                if let Some(hash) = block.media
                    && (at >= new.roots.len() || hash != new.roots[at].hash)
                {
                    layout.cache.remove(&block.hash);
                    changed = true;
                    if last == 0 && layout.pending {
                        layout.pending = false;
                        layout.progress = Progress::default();
                    }
                    return false;
                }
                true
            });
            let frozen_stale = layout.frozen.as_ref().is_some_and(|(blocks, _)| {
                blocks.iter().any(|b| {
                    b.media
                        .is_some_and(|h| b.first >= new.roots.len() || h != new.roots[b.first].hash)
                })
            });
            if changed || frozen_stale {
                layout.clear_frozen();
            }
        }
    }

    /// 各窗格归还布局时同时归还所占额度。
    pub(crate) fn retire(&mut self, doc: DocumentId, mut retire: impl FnMut(usize, PageLayout)) {
        for i in (0..self.entries.len()).rev() {
            if self.entries[i].doc == doc {
                let layout = self.entries.remove(i);
                retire(
                    layout.storage + layout.details + *layout.geometry_bytes,
                    layout,
                );
            }
        }
    }

    /// 仅在布局版本与当前窗格页面相符时使用缓存的文字坐标；刚点击切换到后台窗格尚未重绘时回退到该窗格的后台布局。
    pub(crate) fn text_layout(
        &mut self,
        doc: DocumentId,
        pane: Option<winc_editor::panes::PaneId>,
        background: Option<winc_editor::panes::PaneId>,
        revision: u64,
        view: u64,
    ) -> Option<&mut PageLayout> {
        let matches = |l: &PageLayout| {
            l.doc == doc && l.pane == pane && l.key.revision == revision && l.key.view == view
        };
        let index = self
            .entries
            .iter()
            .rposition(|l| matches(l) && l.background == background)
            .or_else(|| self.entries.iter().rposition(matches))?;
        Some(&mut self.entries[index])
    }

    /// 返回指定窗格上页面 `doc` 的布局。
    pub(crate) fn layout_for_pane(
        &self,
        doc: DocumentId,
        pane: Option<winc_editor::panes::PaneId>,
        background: Option<winc_editor::panes::PaneId>,
    ) -> Option<&PageLayout> {
        self.entries
            .iter()
            .rev()
            .find(|l| l.doc == doc && l.pane == pane && l.background == background)
            .or_else(|| {
                self.entries
                    .iter()
                    .rev()
                    .find(|l| l.doc == doc && l.pane == pane)
            })
    }

    /// 返回指定窗格上页面 `doc` 内容滚动的上限（逻辑像素），还没有绘制过时为 0。
    pub(crate) fn max_scroll_for_pane(
        &self,
        doc: DocumentId,
        pane: Option<winc_editor::panes::PaneId>,
        background: Option<winc_editor::panes::PaneId>,
    ) -> f32 {
        self.layout_for_pane(doc, pane, background)
            .map_or(0.0, |layout| layout.max_scroll)
    }

    /// 返回页面当前布局（优先前台布局，仅在后台窗格显示时回退到后台布局）。
    pub(crate) fn current(&self, doc: DocumentId) -> Option<&PageLayout> {
        self.entries
            .iter()
            .rev()
            .find(|layout| layout.doc == doc && layout.background.is_none())
            .or_else(|| self.entries.iter().rev().find(|layout| layout.doc == doc))
    }
}
