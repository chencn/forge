//! 页面内容的节点树：节点的种类、标识和散列，标识索引，以及按标识替换节点。

use std::borrow::Cow;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use cpui_render::Color;
use winc_theme::Palette;

mod memory;
mod storage;
use storage::Index;
pub(crate) use storage::Nodes;

use super::code::views::CanvasSpec;
use super::controls::{Caption, InputKeys, InputKind, Widget};
use super::item_tree::{ItemTree, MAX_TREE_ITEMS};
use super::media::{Anim, Media, MediaSource};
use super::typeset::{MAX_PAGE_CELLS, Typeset};
use super::{LinkTarget, URL_KEY};

/// 一个页面最多的节点数，嵌套的节点也计入。
pub(crate) const MAX_NODES: usize = 4096;
/// 一个页面最多的文档视图和画布的合计数。
pub(crate) const MAX_VIEWS: u16 = 8;
/// 容器（`box` 和 `tabs`）最多嵌套的层数。
pub(crate) const MAX_DEPTH: usize = 8;
/// 一个页面最多的控件数，含标识链接、标签组、动画和树形列表。
pub(crate) const MAX_CONTROLS: usize = 4096;
/// 每页可编辑代码框的数量上限。
pub(crate) const MAX_CODE_INPUTS: usize = 1024;
/// 每页普通输入框的数量上限。
pub(crate) const MAX_INPUTS: usize = 64;
/// 一个页面中全部节点的文字合计最多的字符数。
pub(crate) const MAX_PAGE_TEXT: usize = 1_000_000;
/// 页面中富文本、链接和图片元数据合计的字节上限。
pub(crate) const MAX_METADATA: usize = 8 << 20;
/// 没有标识的标签组的焦点键在 [`URL_KEY`] 之后的第二个字符，网址中不会有这个字符。
const PATH_KEY: char = '\u{1}';

/// 已经用过的内容版本号，每棵新的或改过的树取下一个，全窗口唯一。
static REVISIONS: AtomicU64 = AtomicU64::new(0);

/// 返回一个新的内容版本号。
pub(super) fn next_revision() -> u64 {
    REVISIONS.fetch_add(1, Ordering::Relaxed) + 1
}

/// 文字的提示色调：圆角的底色和进度条的颜色。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Tone {
    /// 说明。
    Info,
    /// 成功。
    Success,
    /// 警告。
    Warning,
    /// 错误。
    Error,
}

impl Tone {
    /// 按名称读取色调，名称未知时为 `None`。
    pub(crate) fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "info" => Self::Info,
            "success" => Self::Success,
            "warning" => Self::Warning,
            "error" => Self::Error,
            _ => return None,
        })
    }

    /// 色调在主题 `palette` 中的颜色。
    pub(crate) fn color(self, palette: &Palette) -> Color {
        match self {
            Self::Info => palette.accent,
            Self::Success => palette.git_added,
            Self::Warning => palette.warning,
            Self::Error => palette.error,
        }
    }
}

/// 文字段的颜色，绘制时才换成界面颜色。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum SpanColor {
    /// 终端 16 色之一，按主题的终端颜色绘制。
    Ansi(u8),
    /// 原样绘制的 `0xRRGGBB` 颜色。
    Rgb(u32),
}

impl SpanColor {
    /// 在主题 `palette` 中的颜色。
    pub(crate) fn color(self, palette: &Palette) -> Color {
        match self {
            Self::Ansi(n) => palette.ansi[usize::from(n) & 15],
            Self::Rgb(rgb) => Color::hex(rgb),
        }
    }
}

/// 一段文字的样式。
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub(crate) struct SpanStyle {
    /// 字色，没有时用正文色。
    pub fg: Option<SpanColor>,
    /// 底色。
    pub bg: Option<SpanColor>,
    /// 粗体。
    pub bold: bool,
    /// 斜体。
    pub italic: bool,
    /// 下划线。
    pub underline: bool,
    /// 删除线。
    pub strike: bool,
    /// 淡色：字色向底色调和一半。
    pub dim: bool,
    /// 点击时的去向。
    pub link: Option<LinkTarget>,
}

/// 富文本中的一段：从上一段的结尾到 `end`（字节）的文字使用 `style`。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Span {
    /// 这一段在全文中结束的字节位置。
    pub end: usize,
    /// 样式。
    pub style: SpanStyle,
}

/// 带样式的文字。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct RichText {
    /// 各段文字连在一起的全文，可以含换行。
    pub text: String,
    /// 显示时被替换的控制字符及其字节位置。
    pub controls: Vec<(u32, char)>,
    /// 各段，按位置排列，最后一段在全文的结尾结束。
    pub spans: Vec<Span>,
    /// 是否用等宽字体，按字折行。
    pub mono: bool,
    /// 没有字色的文字是否用次要颜色。
    pub muted: bool,
    /// 色调，有时文字带着色的圆角底色。
    pub tone: Option<Tone>,
}

impl RichText {
    /// 依次返回各段的字节范围和样式。
    pub(crate) fn runs(&self) -> impl Iterator<Item = (Range<usize>, &SpanStyle)> {
        let mut start = 0;
        self.spans.iter().map(move |span| {
            let range = start..span.end;
            start = span.end;
            (range, &span.style)
        })
    }
}

/// 代码块右上角的可选行内动作按钮（如复制到剪贴板、粘贴到终端）。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct CodeAction {
    /// 点击时发回插件的标识。
    pub id: Arc<str>,
    /// 图标。
    pub icon: super::ButtonImage,
    /// 悬停提示。
    pub tooltip: Option<Arc<str>>,
}

impl CodeAction {
    /// 动作按钮在堆上占用的字节数，供节点树和布局内存计量共用。
    pub(crate) fn bytes(&self) -> usize {
        self.id.len() + self.icon.bytes() + self.tooltip.as_ref().map_or(0, |t| t.len())
    }
}

/// 节点的种类和内容。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum NodeKind {
    /// 按视口请求的只读文档。
    DocumentView(super::DocumentSpec),
    /// 由插件绘制并接收输入的画布。
    Canvas(CanvasSpec),
    /// 标题。
    Heading(String),
    /// 按宽度换行的段落。
    Text(String),
    /// 用次要颜色绘制的段落。
    Muted(String),
    /// 带样式、等宽或色调的段落。
    Rich(RichText),
    /// 等宽的代码块。
    Code {
        /// 代码。
        text: String,
        /// 语言标识，没有指定时为空串。
        language: String,
        /// 右侧可选的紧凑图标按钮。
        action: Option<CodeAction>,
    },
    /// 链接。
    Link {
        /// 链接文字。
        text: String,
        /// 有地址时打开地址，否则发回节点标识。
        url: Option<String>,
    },
    /// 无序或有序的列表。
    List {
        /// 各项的文字。
        items: Vec<String>,
        /// 是否带序号。
        ordered: bool,
    },
    /// 进度条或转圈加载指示器。
    Progress {
        /// 进度，千分之几，范围 0 到 1000；为 `None` 时表示不确定进度的加载条。
        permille: Option<u16>,
        /// 条上方的说明，可以为空串。
        text: String,
        /// 条或转圈的色调，没有时用强调色（转圈默认用次要文字色）。
        tone: Option<Tone>,
        /// 是否显示为行内 16×20 原生旋转圆弧。
        spinner: bool,
        /// 细加载条是否铺满面板左右边缘。
        bleed: bool,
    },
    /// 按钮，点击时发回节点标识。
    Button {
        /// 按钮文字。
        text: String,
        /// 由读取线程解析的图标。
        icon: Option<super::ButtonImage>,
        /// 是否只显示图标。
        compact: bool,
        /// 是否用强调色绘制。
        primary: bool,
        /// 是否用轻量无底色样式绘制（悬停时显现底色）。
        subtle: bool,
        /// 是否用紧凑药丸标签样式绘制（自动换行、高度 24px）。
        chip: bool,
        /// 药丸标签右侧是否绘制内联关闭「×」记号。
        dismiss: bool,
        /// 是否不可点击。
        disabled: bool,
        /// 悬停时的提示。
        tooltip: Option<String>,
    },
    /// 带说明的交互控件。
    Control(Caption, Widget),
    /// 输入框。文字由 Winc 保管，见 [`super::PageField`]。
    Input {
        /// 输入框的说明和可用状态。
        caption: Caption,
        /// 文字类型。
        kind: InputKind,
        /// 代码框的语言标识，未指定语言时为空串，普通输入框为 `None`。
        language: Option<Arc<str>>,
        /// 插件给出的取值。
        value: Arc<String>,
        /// 没有文字时显示的提示，可以为空串。
        placeholder: String,
        /// 是否可以输入多行。
        multiline: bool,
        /// 多行输入框默认最少显示的行数（1 到 12）。
        min_lines: u8,
        /// 多行输入框中回车是否提交，此时 Shift+回车换行。
        enter_submits: bool,
        /// 获得焦点时不执行默认动作、改为通知插件的按键。
        keys: InputKeys,
        /// 是否接收粘贴的图片和放下的文件。
        images: bool,
    },
    /// 分隔线。
    Separator {
        /// 是否铺满面板左右边缘。
        bleed: bool,
    },
    /// Markdown、公式或表格，由排版引擎排版。
    Typeset(Typeset),
    /// 图片或 SVG。
    Media(Media),
    /// 逐帧播放的图片或 SVG，带播放条。
    Anim(Anim),
    /// 把子节点排成一列或一行的容器。
    Box {
        /// 双击或聚焦后按回车时通知插件。
        activate: bool,
        /// 点击容器内任意位置（子节点自己处理的除外）时按标识通知插件，有悬停底色和手形指针。
        click: bool,
        /// 非卡片容器是否用选中行的底色绘制，卡片的选中状态见 `card`。
        selected: bool,
        /// 是否接收放下的文件，需要标识。
        drop: bool,
        /// 是否横排。横排时放不下的子节点换到下一行。
        row: bool,
        /// 子节点之间的间距（逻辑像素），没有时按节点种类而定。
        gap: Option<u16>,
        /// 卡片的选中状态，普通容器没有此值。
        card: Option<bool>,
        /// 是否用无边框轻底色表面绘制。
        surface: bool,
        /// 是否用左侧 1px 细竖线引导轨样式绘制。
        rail: bool,
        /// 是否用左齐平紧凑行样式绘制（不缩进内容，悬停底色向外扩出）。
        flush: bool,
        /// 是否作为悬浮弹层绘制在锚点上方，不占据文档流高度。
        float_above: bool,
        /// 是否展开（为假时收起为零高度，配合标识平滑过渡）。
        open: bool,
        /// 容器的高度上限，单位为逻辑像素。
        max_height: Option<u32>,
        /// 滚动容器在末尾时随新增内容滚动。
        anchor_end: bool,
        /// 占满页面或外层容器中兄弟节点之后剩下的高度，内容在容器内滚动。
        grow: bool,
        /// 纵排的容器中子节点横向居中，占满剩余高度的容器中内容不足时纵向也居中。
        center: bool,
        /// 仅在指针悬停或内部控件聚焦时绘制内容，其余时候保留占位但不显示。
        hover_reveal: bool,
        /// 绘制在子节点之后、固定在容器可见区域正中的背景图，不参与交互和选择。
        backdrop: Option<Media>,
        /// 子节点。
        children: Nodes,
    },
    /// 每次只显示一个子节点的标签组或折叠面板。
    Tabs {
        /// 是否为折叠面板，否则为标签组。
        accordion: bool,
        /// 折叠面板是否使用轻量无底色披露行样式。
        subtle: bool,
        /// 标签条底部分隔线是否铺满面板左右边缘。
        bleed: bool,
        /// 标签条底部是否绘制平滑滑动的加载进度条。
        loading: bool,
        /// 标签条中每个标签右侧是否显示内联关闭按钮。
        closable: bool,
        /// 各子节点的标题。
        titles: Arc<Vec<String>>,
        /// 插件给出的打开的子节点，折叠面板可以都不打开。
        selected: Option<u16>,
        /// 子节点。
        children: Nodes,
    },
    /// 树形列表。
    Tree(ItemTree),
}

/// 页面中的一个节点。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PageNode {
    /// 节点在页面中的标识，页面内唯一，`winc/update` 据此找到节点。
    pub id: Option<Arc<str>>,
    /// 标识和内容（含子节点）的散列。
    pub hash: u64,
    payload: Arc<Payload>,
    totals: Totals,
}

/// 标识变化时仍可共用内容及其散列。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Payload {
    /// 种类和内容。
    pub kind: NodeKind,
    digest: u64,
    /// 只索引能够进入焦点顺序的文字段。
    pub(super) linked: Box<[usize]>,
    /// 本节点直接引用的图片名称，按名称去重。
    pub(in crate::app::plugins) names: Arc<[Arc<str>]>,
}

impl std::ops::Deref for PageNode {
    type Target = Payload;

    fn deref(&self) -> &Payload {
        &self.payload
    }
}

impl Hash for PageNode {
    fn hash<H: Hasher>(&self, state: &mut H) {
        state.write_u64(self.hash);
    }
}

impl From<NodeKind> for PageNode {
    fn from(kind: NodeKind) -> Self {
        Self::new(None, kind)
    }
}

impl PageNode {
    /// 创建标识为 `id` 的节点并算出散列。子节点的散列须已算好。
    pub(crate) fn new(id: Option<Arc<str>>, kind: NodeKind) -> Self {
        let mut node = Self {
            id,
            hash: 0,
            payload: Arc::new(Payload::new(kind)),
            totals: Totals::default(),
        };
        node.rehash();
        node
    }

    /// 按标识、内容和子节点的散列重新计算散列。
    pub(crate) fn rehash(&mut self) {
        let mut hasher = DefaultHasher::new();
        self.id.hash(&mut hasher);
        self.digest.hash(&mut hasher);
        self.hash = hasher.finish();
        self.totals = Totals::of(&self.kind);
        self.totals.metadata += Self::overhead(self.id.as_deref()) + size_of_val(&*self.linked);
        self.totals = self
            .totals
            .replace(Totals::default(), self.children().totals);
    }

    fn refresh_container(&mut self) {
        let payload = Arc::make_mut(&mut self.payload);
        let mut hash = DefaultHasher::new();
        payload.kind.hash(&mut hash);
        payload.digest = hash.finish();
        self.rehash();
    }

    fn identify(&mut self, id: Option<Arc<str>>) {
        self.totals.metadata = self.totals.metadata - Self::overhead(self.id.as_deref())
            + Self::overhead(id.as_deref());
        self.id = id;
        let mut hash = DefaultHasher::new();
        self.id.hash(&mut hash);
        self.digest.hash(&mut hash);
        self.hash = hash.finish();
    }

    /// 命名节点按标识和内容区分，匿名节点还计入所在位置。
    pub(crate) fn scope(&self, path: &[u16]) -> u64 {
        if self.id.is_some() {
            return self.hash;
        }
        let mut hasher = DefaultHasher::new();
        (self.hash, path).hash(&mut hasher);
        hasher.finish()
    }

    /// 解析后计入收件箱的额外字节数。
    pub(in crate::app::plugins) fn metadata_bytes(&self) -> usize {
        self.totals.metadata + self.totals.bytes + size_of::<PageTree>() + 256
    }

    /// 子树节点数。
    pub(in crate::app::plugins) fn nodes(&self) -> usize {
        self.totals.nodes
    }

    /// 替换含输入框的子树时，须及时清除移走的输入框状态。
    pub(in crate::app::plugins) fn has_inputs(&self) -> bool {
        self.totals.inputs != 0 || self.totals.code_inputs != 0
    }

    /// 子树中是否含内嵌图片或共享动画帧。
    pub(crate) fn has_images(&self) -> bool {
        self.totals.bytes != 0 || self.totals.animations != 0
    }

    /// 子节点，不是容器时为空。
    pub(crate) fn children(&self) -> &Nodes {
        match &self.kind {
            NodeKind::Box { children, .. } | NodeKind::Tabs { children, .. } => children,
            _ => {
                static EMPTY: Nodes = Nodes::EMPTY;
                &EMPTY
            }
        }
    }

    /// 子节点，可修改，不是容器时为 `None`。
    fn children_mut(&mut self) -> Option<&mut Nodes> {
        match &mut Arc::make_mut(&mut self.payload).kind {
            NodeKind::Box { children, .. } | NodeKind::Tabs { children, .. } => Some(children),
            _ => None,
        }
    }
}

impl NodeKind {
    /// 是否为容器。
    pub(crate) fn is_container(&self) -> bool {
        matches!(self, Self::Box { .. } | Self::Tabs { .. })
    }

    /// 是否接受双击和回车激活。
    pub(crate) fn activatable(&self) -> bool {
        matches!(
            self,
            Self::Box { activate: true, .. } | Self::Typeset(Typeset { activate: true, .. })
        )
    }

    /// 是否为点击整个范围发回标识的容器。
    pub(crate) fn clickable(&self) -> bool {
        matches!(self, Self::Box { click: true, .. })
    }

    /// 是否为计入 [`MAX_CONTROLS`] 的控件。
    pub(crate) fn is_control(&self) -> bool {
        self.activatable()
            || self.clickable()
            || matches!(
                self,
                Self::Button { .. }
                    | Self::Input { .. }
                    | Self::Control(..)
                    | Self::Tabs { .. }
                    | Self::Tree(_)
                    | Self::Anim(_)
                    | Self::Canvas(_)
                    | Self::Link { url: None, .. }
            )
    }

    /// 文档视图或画布的嵌入高度，铺满页面时为 `Some(None)`，其余节点为 `None`。
    pub(in crate::app::plugins) fn view_height(&self) -> Option<Option<u16>> {
        match self {
            Self::DocumentView(spec) => Some(spec.height),
            Self::Canvas(spec) => Some(spec.height),
            _ => None,
        }
    }

    /// 节点自身的文字（不含子节点）的字符数，计入页面的文字总量。
    pub(crate) fn text_len(&self) -> usize {
        let count = |text: &String| text.chars().count();
        match self {
            NodeKind::Heading(text) | NodeKind::Text(text) | NodeKind::Muted(text) => count(text),
            NodeKind::Rich(rich) => count(&rich.text),
            NodeKind::Code { text, .. }
            | NodeKind::Link { text, .. }
            | NodeKind::Progress { text, .. } => count(text),
            NodeKind::Button { text, tooltip, .. } => {
                count(text) + tooltip.as_ref().map_or(0, count)
            }
            NodeKind::List { items, .. } => items.iter().map(count).sum(),
            // 代码框的初始文字计入页面总量，普通输入框只计入说明和提示。
            NodeKind::Input {
                placeholder,
                caption,
                language,
                value,
                ..
            } => {
                count(placeholder) + caption.chars() + language.as_ref().map_or(0, |_| count(value))
            }
            NodeKind::Control(caption, widget) => {
                caption.chars()
                    + match widget {
                        Widget::Select { options, .. } => options.iter().map(count).sum(),
                        _ => 0,
                    }
            }
            NodeKind::Tabs { titles, .. } => titles.iter().map(count).sum(),
            NodeKind::Tree(tree) => tree.chars(),
            NodeKind::Typeset(typeset) => typeset.chars,
            NodeKind::Media(media) => media.text_len(),
            NodeKind::Anim(anim) => {
                anim.label_chars + anim.frames.iter().map(Media::text_len).sum::<usize>()
            }
            NodeKind::Box { backdrop, .. } => backdrop.as_ref().map_or(0, Media::text_len),
            NodeKind::DocumentView(_) | NodeKind::Canvas(_) | NodeKind::Separator { .. } => 0,
        }
    }

    /// 计入页面的文字段、链接和图片附属数据，内嵌图片的字节另计。
    pub(in crate::app::plugins) fn metadata(&self) -> usize {
        let source = |src: &MediaSource| match src {
            MediaSource::Key(name, _) => 48 + name.len(),
            MediaSource::Blob(_) => 16,
        };
        let media = |m: &Media| {
            size_of::<Media>()
                + source(&m.source)
                + m.alt.capacity()
                + size_of_val(m.hotspots.as_ref())
                + m.hotspots
                    .iter()
                    .flat_map(|h| [&h.id, &h.tip])
                    .flatten()
                    .map(|s| 16 + s.len())
                    .sum::<usize>()
        };
        self.storage()
            + match self {
                Self::Rich(rich) => {
                    rich.controls.capacity() * size_of::<(u32, char)>()
                        + rich.spans.capacity() * size_of::<Span>()
                        + rich
                            .spans
                            .iter()
                            .filter_map(|s| s.style.link.as_ref())
                            .map(|target| match target {
                                LinkTarget::Url(s) | LinkTarget::Click(s) => 16 + s.len(),
                            })
                            .sum::<usize>()
                }
                Self::Button {
                    icon: Some(icon), ..
                } => icon.bytes(),
                Self::Link { url: Some(url), .. } => url.capacity(),
                Self::Media(m) => media(m),
                Self::Box {
                    backdrop: Some(m), ..
                } => media(m),
                Self::Anim(a) => {
                    a.frames.iter().map(media).sum::<usize>()
                        + size_of_val(a.durations.as_ref())
                        + a.labels.iter().map(|s| 32 + s.len()).sum::<usize>()
                }
                Self::Typeset(t) => {
                    t.storage.1
                        + t.images
                            .iter()
                            .map(|image| {
                                size_of::<super::ImageRef>()
                                    + image.url.capacity()
                                    + source(&image.source)
                            })
                            .sum::<usize>()
                }
                _ => 0,
            }
    }

    /// 排版节点包含的块数。
    pub(in crate::app::plugins) fn blocks(&self) -> usize {
        match self {
            Self::Typeset(t) => t.storage.0,
            _ => 0,
        }
    }

    /// 节点中表格的单元格数，计入页面的单元格总量。
    pub(crate) fn cell_count(&self) -> usize {
        match self {
            NodeKind::Typeset(typeset) => typeset.cells,
            _ => 0,
        }
    }

    /// 树形列表的项数，计入页面的合计项数。
    pub(crate) fn item_count(&self) -> usize {
        match self {
            NodeKind::Tree(tree) => tree.items.len(),
            _ => 0,
        }
    }
}

/// 标签组的焦点键：有标识时为标识，否则为 [`URL_KEY`]、[`PATH_KEY`] 加上节点在树中的位置。
pub(crate) fn tabs_key<'a>(id: Option<&'a Arc<str>>, path: &[u16]) -> Cow<'a, str> {
    match id {
        Some(id) => Cow::Borrowed(id),
        None => {
            let mut key = format!("{URL_KEY}{PATH_KEY}");
            for (i, at) in path.iter().enumerate() {
                if i > 0 {
                    key.push('.');
                }
                key.push_str(&at.to_string());
            }
            Cow::Owned(key)
        }
    }
}

/// `winc/update` 没有生效的原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UpdateError {
    /// 页面中没有这个标识。
    Missing,
    /// 替换后页面会超出节点、层数、文字或控件的上限，值为新节点的节点数。
    TooLarge(usize),
}

/// 文本节点按标识定位，匿名节点另记树中路径。散列包含节点内容。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TextTarget {
    id: Option<Arc<str>>,
    path: Box<[u16]>,
    hash: u64,
}

impl TextTarget {
    /// 仅为可选文字建立定位信息。
    pub(crate) fn new(node: &PageNode, path: &[u16]) -> Option<Arc<Self>> {
        node.selectable()?;
        Some(Arc::new(Self {
            id: node.id.clone(),
            path: if node.id.is_some() {
                Box::default()
            } else {
                path.into()
            },
            hash: node.hash,
        }))
    }

    /// 删除前面的兄弟节点时，沿共享子树核对匿名节点的新位置。
    pub(super) fn refresh(target: &mut Arc<Self>, old: &PageTree, new: &PageTree) -> bool {
        if target.id.is_some() {
            return target.node(new).is_some();
        }
        let Some(original) = target.node(old) else {
            return false;
        };
        let mut before = &old.roots;
        let mut after = &new.roots;
        for (depth, &index) in target.path.iter().enumerate() {
            if before.len() == after.len() + 1
                && let Some(prev) = index.checked_sub(1)
            {
                let mut path = target.path.clone();
                path[depth] = prev;
                if node_at(&new.roots, &path).is_some_and(|n| std::ptr::eq(n, original)) {
                    Arc::make_mut(target).path = path;
                    return true;
                }
            }
            let i = usize::from(index);
            let Some((a, b)) = before.get(i).zip(after.get(i)) else {
                return false;
            };
            before = a.children();
            after = b.children();
        }
        target.node(new).is_some()
    }

    /// 核对当前节点，避免使用已经失效的字节位置。
    pub(crate) fn node<'a>(&self, tree: &'a PageTree) -> Option<&'a PageNode> {
        let node = match &self.id {
            Some(id) => tree.find(id)?,
            None => node_at(&tree.roots, &self.path)?,
        };
        (node.hash == self.hash).then_some(node)
    }
}

impl PageNode {
    /// 选区两端的字节偏移所依据的文字。
    pub(crate) fn selectable(&self) -> Option<&str> {
        match &self.kind {
            NodeKind::Text(text) | NodeKind::Muted(text) | NodeKind::Code { text, .. } => {
                Some(text)
            }
            NodeKind::Rich(rich) => Some(&rich.text),
            NodeKind::Typeset(t) => t.source.as_deref(),
            _ => None,
        }
    }
}

/// 页面的内容：顶层节点、标识索引、散列和版本号。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PageTree {
    /// 顶层的节点，自上而下排列。
    pub roots: Nodes,
    /// 是否使用宽正文列。
    pub wide: bool,
    /// 内容的版本号，每棵新的或改过的树各不相同，布局据此判断是否重排。
    pub revision: u64,
    /// 内容中是否有动画节点（含未显示的标签页中的），没有时不必为播放做任何事。
    pub animated: bool,
    /// 全部播放控件的标识，含未显示的子节点。
    pub players: Vec<Arc<str>>,
    /// 各标识所在的位置：从顶层起每一层的序号。
    ids: Index,
    totals: Totals,
    inputs: Vec<Arc<str>>,
}

impl PageTree {
    /// 由顶层节点创建内容，标识须已去重。
    pub(crate) fn new(roots: Vec<PageNode>) -> Self {
        let mut tree = Self {
            roots: roots.into(),
            wide: false,
            revision: 0,
            animated: false,
            players: Vec::new(),
            inputs: Vec::new(),
            ids: Index::default(),
            totals: Totals::default(),
        };
        let mut path = Vec::with_capacity(MAX_DEPTH + 1);
        for (at, node) in tree.roots.iter().enumerate() {
            tree.totals = tree.totals.replace(Totals::default(), node.totals);
            path.push(at as u16);
            index(
                node,
                &mut path,
                &mut tree.ids,
                &mut tree.players,
                &mut tree.inputs,
            );
            path.pop();
        }
        tree.finish();
        tree
    }

    /// 仅在比对整页渲染结果时合并顶层散列。
    pub(in crate::app::plugins) fn hash(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        self.wide.hash(&mut hasher);
        self.roots.hash(&mut hasher);
        hasher.finish()
    }

    /// 整页视图必须独占顶层。
    pub(in crate::app::plugins) fn valid_views(&self) -> bool {
        self.totals.views <= MAX_VIEWS
            && (self.totals.views == 0
                || self.roots.len() == 1
                || (self.roots.iter()).all(|n| n.kind.view_height() != Some(None)))
    }

    fn finish(&mut self) {
        self.animated = self.totals.animations > 0;
        self.revision = next_revision();
    }

    /// 按文档顺序返回输入框，包括隐藏的标签页中的输入框。
    pub(super) fn inputs(&self) -> impl Iterator<Item = (&str, &NodeKind)> {
        self.inputs
            .iter()
            .filter_map(|id| self.find(id).map(|node| (id.as_ref(), &node.kind)))
    }

    /// 按文档顺序返回树形列表和它的标识，包括隐藏的标签页中的。
    pub(super) fn item_trees(&self) -> Vec<(&Arc<str>, &ItemTree)> {
        fn collect<'a>(nodes: &'a Nodes, found: &mut Vec<(&'a Arc<str>, &'a ItemTree)>) {
            for node in nodes.iter().filter(|node| node.totals.controls != 0) {
                if let (NodeKind::Tree(tree), Some(id)) = (&node.kind, &node.id) {
                    found.push((id, tree));
                }
                collect(node.children(), found);
            }
        }
        let mut found = Vec::new();
        collect(&self.roots, &mut found);
        found
    }

    /// 按标识在索引中查找节点。
    pub(crate) fn find(&self, id: &str) -> Option<&PageNode> {
        node_at(&self.roots, self.ids.get(id)?)
    }

    /// 按文档顺序对内容中的每张图片调用 `f`，传入所在节点的标识和图片的来源。含未显示的标签页，
    /// 跳过没有图片的子树。
    pub(crate) fn each_image(&self, f: &mut dyn FnMut(Option<&Arc<str>>, &MediaSource)) {
        fn visit(nodes: &Nodes, f: &mut dyn FnMut(Option<&Arc<str>>, &MediaSource)) {
            for node in nodes.iter() {
                if !node.has_images() && node.totals.keyed == 0 {
                    continue;
                }
                let id = node.id.as_ref();
                match &node.kind {
                    NodeKind::Media(media)
                    | NodeKind::Box {
                        backdrop: Some(media),
                        ..
                    } => f(id, &media.source),
                    NodeKind::Anim(anim) => {
                        (anim.frames.iter()).for_each(|media| f(id, &media.source))
                    }
                    NodeKind::Typeset(typeset) => {
                        (typeset.images.iter()).for_each(|image| f(id, &image.source))
                    }
                    _ => {}
                }
                visit(node.children(), f);
            }
        }
        visit(&self.roots, f);
    }

    /// 返回节点在树中的位置，用于按文档顺序查找排版坐标。
    pub(crate) fn path(&self, id: &str) -> Option<&[u16]> {
        self.ids.get(id)
    }

    /// 匿名容器以位置为标识，只保留原位置仍在跟随末尾的容器偏移。
    pub(super) fn scroll_box(&self, key: &str) -> Option<&PageNode> {
        if !key.starts_with(URL_KEY) {
            return self.find(key);
        }
        let path = key.strip_prefix(URL_KEY)?.strip_prefix(PATH_KEY)?;
        let mut nodes = &self.roots;
        let mut found = None;
        for index in path.split('.').take(MAX_DEPTH) {
            let node = nodes.get(index.parse().ok()?)?;
            nodes = node.children();
            found = Some(node);
        }
        found.filter(|node| {
            node.id.is_none()
                && matches!(
                    node.kind,
                    NodeKind::Box {
                        anchor_end: true,
                        ..
                    }
                )
        })
    }

    /// 沿索引路径检查各级标签组，仅返回当前展开的节点。
    pub(in crate::app::plugins) fn visible(
        &self,
        id: &str,
        view: &super::PageView,
    ) -> Option<&PageNode> {
        let path = self.ids.get(id)?;
        let mut nodes = &self.roots;
        for (level, &at) in path.iter().enumerate() {
            let node = nodes.get(usize::from(at))?;
            let Some(&child) = path.get(level + 1) else {
                return Some(node);
            };
            if matches!(node.kind, NodeKind::Box { open: false, .. }) {
                return None;
            }
            if let NodeKind::Tabs {
                accordion,
                selected,
                children,
                ..
            } = &node.kind
            {
                let key = tabs_key(node.id.as_ref(), &path[..=level]);
                if view.open_child(&key, *accordion, *selected, children.len())
                    != Some(usize::from(child))
                {
                    return None;
                }
            }
            nodes = node.children();
        }
        None
    }

    /// 输入框初值的字符数在读取节点时计算。
    pub(super) fn initial_chars(&self, id: &str) -> usize {
        self.find(id).map_or(0, |node| node.totals.field_chars)
    }

    /// 标识是否属于指定的子树。
    pub(in crate::app::plugins) fn under(&self, root: &str, id: &str) -> bool {
        self.ids
            .get(root)
            .is_some_and(|path| self.ids.get(id).is_some_and(|p| p.starts_with(path)))
    }

    /// 是否有标识为 `id` 的节点。
    pub(crate) fn contains(&self, id: &str) -> bool {
        self.ids.contains_key(id)
    }

    /// 解析后计入收件箱的额外字节数。
    pub(in crate::app::plugins) fn metadata_bytes(&self) -> usize {
        self.totals.metadata + self.totals.bytes + size_of::<PageTree>() + 256
    }

    /// 布局中的文字副本和节点索引按页面用量预留。
    pub(crate) fn layout_bytes(&self) -> usize {
        self.totals.metadata * 2 + self.totals.nodes * 256
    }

    /// 树中是否引用了图片库中的名称。
    pub(in crate::app::plugins) fn has_keys(&self) -> bool {
        self.totals.keyed != 0
    }

    /// 标签切换内容时需要核对的节点数。
    pub(in crate::app::plugins) fn nodes(&self) -> usize {
        self.totals.nodes
    }

    /// 核对输入框时为控件状态、标识和临时索引预留空间。
    pub(in crate::app::plugins) fn input_bytes(&self) -> usize {
        self.totals.input_bytes
            + self.inputs.len() * (size_of::<super::PageField>() + size_of::<super::Slot>() + 384)
    }

    /// 静态文字与输入框初值分开计量，已存在的输入框按当前内容计量。
    pub(super) fn text_usage(&self) -> (usize, usize) {
        (
            self.totals.text - self.totals.code_chars,
            self.totals.field_chars,
        )
    }

    /// 当前内容中内嵌图片的字节数。
    pub(in crate::app::plugins) fn image_bytes(&self) -> usize {
        self.totals.bytes
    }

    /// 校验新子树的层数、标识及替换后的页面用量，返回替换后的图片字节数。
    ///
    /// # Errors
    ///
    /// 未找到目标或替换无效时返回原因。
    pub(in crate::app::plugins) fn check_update(
        &self,
        id: &str,
        node: Option<&PageNode>,
    ) -> Result<usize, UpdateError> {
        let path = self.ids.get(id).ok_or(UpdateError::Missing)?;
        let old = node_at(&self.roots, path).ok_or(UpdateError::Missing)?;
        let added = node.map_or_else(Totals::default, |n| n.totals);
        let mut sum = self.totals.replace(old.totals, added);
        if let Some(new) = node
            && new.id.as_deref().is_none_or(|own| self.outside(own, path))
        {
            sum.metadata =
                sum.metadata - PageNode::overhead(new.id.as_deref()) + PageNode::overhead(Some(id));
        }
        if !sum.fits() || node.is_some_and(|n| !self.accepts(n, path, path.len() - 1, id, true)) {
            return Err(UpdateError::TooLarge(added.nodes));
        }
        Ok(sum.bytes)
    }

    fn accepts(
        &self,
        node: &PageNode,
        path: &[u16],
        depth: usize,
        inherited: &str,
        root: bool,
    ) -> bool {
        if node.kind.is_container() && depth >= MAX_DEPTH {
            return false;
        }
        if node.kind.view_height() == Some(None) && (depth != 0 || self.roots.len() != 1) {
            return false;
        }
        let own = node.id.as_deref().filter(|id| !self.outside(id, path));
        let own = if root {
            own.or(Some(inherited))
        } else {
            own.filter(|id| *id != inherited)
        };
        match &node.kind {
            NodeKind::Input { .. } | NodeKind::Control(..)
                if own.is_some_and(|id| id.ends_with(super::controls::HIGH)) =>
            {
                return false;
            }
            NodeKind::Input { .. }
            | NodeKind::Control(..)
            | NodeKind::DocumentView(_)
            | NodeKind::Canvas(_)
            | NodeKind::Button { .. }
            | NodeKind::Tree(_)
            | NodeKind::Link { url: None, .. }
                if own.is_none() =>
            {
                return false;
            }
            _ => {}
        }
        let inherited = if root {
            own.unwrap_or(inherited)
        } else {
            inherited
        };
        node.children()
            .iter()
            .all(|n| self.accepts(n, path, depth + 1, inherited, false))
    }

    fn outside(&self, id: &str, path: &[u16]) -> bool {
        self.ids
            .get(id)
            .is_some_and(|other| !other.starts_with(path))
    }

    /// 直接移除标签组的子节点时，返回其焦点键、序号、剩余数量和折叠方式。
    pub(in crate::app::plugins) fn tab_removal(
        &self,
        id: &str,
    ) -> Option<(String, usize, usize, bool)> {
        let (at, path) = self.ids.get(id)?.split_last()?;
        let parent = node_at(&self.roots, path)?;
        let NodeKind::Tabs {
            children,
            accordion,
            ..
        } = &parent.kind
        else {
            return None;
        };
        Some((
            tabs_key(parent.id.as_ref(), path).into_owned(),
            usize::from(*at),
            children.len() - 1,
            *accordion,
        ))
    }

    /// 发布已经通过限额和标识校验的子树。
    ///
    /// # Errors
    ///
    /// 目标已经移除时返回错误。
    pub(in crate::app::plugins) fn publish(
        &mut self,
        id: &str,
        mut node: Option<Arc<PageNode>>,
    ) -> Result<(), UpdateError> {
        let mut path = self.ids.get(id).ok_or(UpdateError::Missing)?.to_vec();
        if let Some(new) = &mut node {
            let root = new
                .id
                .clone()
                .filter(|own| !self.outside(own, &path))
                .unwrap_or_else(|| Arc::from(id));
            if new.id.as_ref() != Some(&root) {
                let entry = Arc::make_mut(new);
                entry.identify(Some(root.clone()));
            }
            strip_ids(new, &|key| root.as_ref() == key || self.outside(key, &path));
        }
        let at = usize::from(path[0]);
        let before = self.roots[at].totals;
        let removing = node.is_none();
        let old = replace_at(&mut self.roots, &path, node).ok_or(UpdateError::Missing)?;
        let after = if removing && path.len() == 1 {
            Totals::default()
        } else {
            self.roots[at].totals
        };
        self.totals = self.totals.replace(before, after);
        unindex(&old, &mut self.ids);
        if old.totals.controls != 0 {
            self.players.retain(|id| self.ids.contains_key(id));
            self.inputs.retain(|id| self.ids.contains_key(id));
        }
        if removing {
            let level = path.len() - 1;
            let siblings =
                node_at(&self.roots, &path[..level]).map_or(&self.roots, PageNode::children);
            for sibling in siblings.iter().skip(usize::from(path[level])) {
                shift(sibling, level, &mut self.ids);
            }
        } else if let Some(new) = node_at(&self.roots, &path) {
            let counts = (self.players.len(), self.inputs.len());
            index(
                new,
                &mut path,
                &mut self.ids,
                &mut self.players,
                &mut self.inputs,
            );
            for (list, before) in [(&mut self.players, counts.0), (&mut self.inputs, counts.1)] {
                if list.len() != before {
                    list.sort_unstable_by(|a, b| self.ids.get(a).cmp(&self.ids.get(b)));
                }
            }
        }
        self.finish();
        Ok(())
    }
}

fn index(
    node: &PageNode,
    path: &mut Vec<u16>,
    ids: &mut Index,
    players: &mut Vec<Arc<str>>,
    inputs: &mut Vec<Arc<str>>,
) {
    if let Some(id) = &node.id {
        if matches!(node.kind, NodeKind::Control(_, Widget::Play { .. })) {
            players.push(id.clone());
        } else if matches!(node.kind, NodeKind::Input { .. }) {
            inputs.push(id.clone());
        }
        ids.insert(id.clone(), path.as_slice().into());
    }
    for (at, child) in node.children().iter().enumerate() {
        path.push(at as u16);
        index(child, path, ids, players, inputs);
        path.pop();
    }
}

/// 仅将被移除项之后的兄弟子树在该层的序号前移。
fn shift(node: &PageNode, level: usize, ids: &mut Index) {
    if let Some(path) = node.id.as_ref().and_then(|id| ids.get_mut(id)) {
        path[level] -= 1;
    }
    for child in node.children().iter() {
        shift(child, level, ids);
    }
}

fn unindex(node: &PageNode, ids: &mut Index) {
    if let Some(id) = &node.id {
        ids.remove(id);
    }
    for child in node.children().iter() {
        unindex(child, ids);
    }
}

/// 移除子节点后保留原来的选择。选中项被移除时折叠面板收起，普通标签改选相邻项。
pub(in crate::app::plugins) fn after_removal(
    value: Option<u16>,
    at: usize,
    count: usize,
    accordion: bool,
) -> Option<u16> {
    let index = usize::from(value?);
    if count == 0 || (accordion && index == at) {
        return None;
    }
    Some((index - usize::from(index > at)).min(count - 1) as u16)
}

/// 位置 `path` 上的节点。
fn node_at<'a>(nodes: &'a Nodes, path: &[u16]) -> Option<&'a PageNode> {
    let (&first, rest) = path.split_first()?;
    let node = nodes.get(usize::from(first))?;
    match rest.is_empty() {
        true => Some(node),
        false => node_at(node.children(), rest),
    }
}

/// 把位置 `path` 上的节点换成 `node`（为 `None` 时去掉），沿途各层重新计算散列，返回原来的
/// 节点。没有这个位置时不做改动。
fn replace_at(
    nodes: &mut Nodes,
    path: &[u16],
    node: Option<Arc<PageNode>>,
) -> Option<Arc<PageNode>> {
    let (&first, rest) = path.split_first()?;
    let at = usize::from(first);
    if rest.is_empty() {
        if at >= nodes.len() {
            return None;
        }
        return Some(match node {
            Some(node) => nodes.change(at, |old| std::mem::replace(old, node)),
            None => nodes.remove(at),
        });
    }
    nodes.get(at)?;
    nodes.change(at, |entry| {
        let parent = Arc::make_mut(entry);
        let remove = node.is_none() && rest.len() == 1;
        let old = replace_at(parent.children_mut()?, rest, node);
        if remove
            && old.is_some()
            && let NodeKind::Tabs {
                titles,
                selected,
                children,
                accordion,
                ..
            } = &mut Arc::make_mut(&mut parent.payload).kind
        {
            let at = usize::from(rest[0]);
            if at < titles.len() {
                Arc::make_mut(titles).remove(at);
            }
            *selected = after_removal(*selected, at, children.len(), *accordion);
        }
        parent.refresh_container();
        old
    })
}

/// 先在共享引用上检查冲突，仅复制通往冲突位置的分支。
fn strip_ids(node: &mut Arc<PageNode>, taken: &impl Fn(&str) -> bool) {
    for at in 0..node.children().len() {
        let mut child = node.children().shared(at);
        if child.id.as_deref().is_some_and(taken) {
            let entry = Arc::make_mut(&mut child);
            entry.identify(None);
        }
        strip_ids(&mut child, taken);
        if !std::ptr::eq(child.as_ref(), &node.children()[at])
            && let Some(children) = Arc::make_mut(node).children_mut()
        {
            children.change(at, |entry| *entry = child);
        }
    }
    if node.kind.is_container()
        && let Some(entry) = Arc::get_mut(node)
    {
        entry.refresh_container();
    }
}

/// 子树的累计用量。文字及图片只在创建相应节点时计量。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Totals {
    nodes: usize,
    controls: usize,
    inputs: usize,
    code_inputs: usize,
    text: usize,
    keyed: usize,
    input_bytes: usize,
    field_chars: usize,
    code_chars: usize,
    blocks: usize,
    cells: usize,
    items: usize,
    animations: usize,
    views: u16,
    bytes: usize,
    metadata: usize,
}

impl Totals {
    fn of(kind: &NodeKind) -> Self {
        let bytes = |source: &MediaSource| match source {
            MediaSource::Blob(blob) => blob.bytes.len(),
            MediaSource::Key(..) => 0,
        };
        Self {
            nodes: 1,
            controls: usize::from(kind.is_control()),
            inputs: usize::from(matches!(kind, NodeKind::Input { language: None, .. })),
            code_inputs: usize::from(matches!(
                kind,
                NodeKind::Input {
                    language: Some(_),
                    ..
                }
            )),
            metadata: kind.metadata(),
            text: kind.text_len(),
            keyed: usize::from(match kind {
                NodeKind::Media(m) => matches!(m.source, MediaSource::Key(..)),
                NodeKind::Box {
                    backdrop: Some(m), ..
                } => matches!(m.source, MediaSource::Key(..)),
                NodeKind::Anim(a) => a
                    .frames
                    .iter()
                    .any(|m| matches!(m.source, MediaSource::Key(..))),
                NodeKind::Typeset(t) => t
                    .images
                    .iter()
                    .any(|i| matches!(i.source, MediaSource::Key(..))),
                _ => false,
            }),
            field_chars: match kind {
                NodeKind::Input { value, .. } => value.chars().count(),
                _ => 0,
            },
            code_chars: match kind {
                NodeKind::Input {
                    value,
                    language: Some(_),
                    ..
                } => value.chars().count(),
                _ => 0,
            },
            input_bytes: match kind {
                NodeKind::Input { value, .. } => value.len(),
                _ => 0,
            },
            blocks: kind.blocks(),
            cells: kind.cell_count(),
            items: kind.item_count(),
            views: u16::from(kind.view_height().is_some()),
            animations: usize::from(matches!(kind, NodeKind::Anim(_))),
            bytes: match kind {
                NodeKind::Media(m) => bytes(&m.source),
                NodeKind::Box {
                    backdrop: Some(m), ..
                } => bytes(&m.source),
                NodeKind::Anim(a) => a.frames.iter().map(|m| bytes(&m.source)).sum(),
                NodeKind::Typeset(t) => t.images.iter().map(|m| bytes(&m.source)).sum(),
                _ => 0,
            },
        }
    }

    fn replace(self, old: Self, new: Self) -> Self {
        Self {
            nodes: self.nodes - old.nodes + new.nodes,
            controls: self.controls - old.controls + new.controls,
            inputs: self.inputs - old.inputs + new.inputs,
            code_inputs: self.code_inputs - old.code_inputs + new.code_inputs,
            metadata: self.metadata - old.metadata + new.metadata,
            text: self.text - old.text + new.text,
            keyed: self.keyed - old.keyed + new.keyed,
            field_chars: self.field_chars - old.field_chars + new.field_chars,
            code_chars: self.code_chars - old.code_chars + new.code_chars,
            input_bytes: self.input_bytes - old.input_bytes + new.input_bytes,
            blocks: self.blocks - old.blocks + new.blocks,
            cells: self.cells - old.cells + new.cells,
            items: self.items - old.items + new.items,
            views: self.views - old.views + new.views,
            animations: self.animations - old.animations + new.animations,
            bytes: self.bytes - old.bytes + new.bytes,
        }
    }

    fn fits(self) -> bool {
        self.views <= MAX_VIEWS
            && self.nodes <= MAX_NODES
            && self.metadata <= MAX_METADATA
            && self.text <= MAX_PAGE_TEXT
            && self.blocks <= super::MAX_BLOCKS
            && self.cells <= MAX_PAGE_CELLS
            && self.items <= MAX_TREE_ITEMS
            && self.controls <= MAX_CONTROLS
            && self.inputs <= MAX_INPUTS
            && self.code_inputs <= MAX_CODE_INPUTS
    }
}
