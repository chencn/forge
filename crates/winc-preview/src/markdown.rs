//! Markdown 预览的文档结构：pulldown-cmark 解析（CommonMark 加 GFM 扩展：表格、任务列表、
//! 删除线、脚注、`> [!NOTE]` 提示块），转成排版要用的块和行内文字。
//!
//! 这里只描述内容，不涉及字号、颜色和坐标。解析在后台线程进行，每个顶层块带内容哈希，未变化的
//! 块沿用上次的排版结果。HTML 只认常见的标签：其余去掉标签、只留文字，HTML 注释不显示。

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::path::Path;

use pulldown_cmark::{Alignment, BlockQuoteKind, Event, HeadingLevel, Tag, TagEnd};

/// 行内图片在 [`Inline::text`] 里占的字符；第 n 个此字符对应 [`Inline::images`] 的第 n 项。
pub const IMAGE_MARK: char = '\u{FFFC}';

/// 容器块的最大嵌套层数（层）：引用、列表和列表项、脚注、`<details>` 各算一层。
///
/// 解析结果的处理按层递归（收缩容量、调整原文位置、比较、释放，以及预览的排版和绘制），数万层
/// `>` 会导致栈溢出、进程中止。超过上限的引用、列表、`<details>` 结束时不再嵌套一层，其中的块
/// 直接放进外层容器，文字仍然显示。依据 Markdown 解析器 markdown-it 的 `maxNesting` 默认值。
const MAX_NESTING: usize = 100;

/// 是否为 Markdown 文件（按扩展名判断）。
pub fn is_markdown(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        ["md", "markdown", "mdown", "mkd", "mkdn"]
            .iter()
            .any(|m| e.eq_ignore_ascii_case(m))
    })
}

/// 一个叶子块（见 [`Markdown::leaves`]）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeafRange {
    /// 在原文中的字节范围。
    pub range: Range<usize>,
    /// 是否为正文（段落、标题）：正文中回车另起一段、列表续一项；代码块、公式、表格、HTML 块中
    /// 回车只是换行。
    pub prose: bool,
    /// 是否为表格：可编辑的预览中按单元格编辑。
    pub table: bool,
}

/// 解析完成的 Markdown 文档。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Markdown {
    /// 顶层的块，依次排列；脚注的内容统一放在最后。
    pub blocks: Vec<Block>,
    /// 每个顶层块的内容哈希，与 `blocks` 一一对应。
    pub hashes: Vec<u64>,
    /// 每个顶层块的起始行号（从 0 起），与 `blocks` 一一对应，单调不减；分栏预览时两侧按它对齐
    /// 滚动。
    ///
    /// 移到最后的脚注算在原文末尾。
    pub lines: Vec<usize>,
    /// 每个顶层块在原文中的字节范围，与 `blocks` 一一对应；块里记下的原文位置（见
    /// [`SourceMap`]）都相对于范围的起点。
    ///
    /// 移到最后的脚注是脚注定义所在的范围，分隔线是原文末尾的空范围。
    pub ranges: Vec<Range<usize>>,
    /// 各叶子块（段落、标题、代码块、公式、分隔线、表格、HTML 块）按起点排列，互不重叠。
    ///
    /// 可编辑的预览中，光标所在的叶子块显示原文。
    pub leaves: Vec<LeafRange>,
    /// 原文的字节数：与当前文档的长度相比，得出解析之后又改了多少。
    pub len: usize,
    /// 原文是否包含链接引用定义（`[id]: url`）：存在时局部重解析回退全文解析。
    has_link_defs: bool,
    /// 原文中与其他块相互影响的范围：脚注引用，以及 HTML 标签的对齐、样式或锚点延续到其他块时
    /// 经过的各块。改动涉及这些范围时局部重解析回退全文解析。
    linked: Vec<Range<usize>>,
    /// 文档中的链接引用定义（用于可编辑预览单段重排时解析引用式链接与图片）。
    pub link_defs: Option<std::sync::Arc<str>>,
    /// 文档是否包含 `[TOC]` / `[[TOC]]` 目录占位：存在时编辑标题回退全文解析。
    has_toc: bool,
    /// 是否已通过 [`Markdown::with_blank_lines`] 插入块间空行段落。
    blank_lines: bool,
    /// 解析选项，局部重解析沿用。
    options: Options,
}

/// 文字与原文的对照：文字中的字节偏移对应原文中的哪个字节偏移。
///
/// 按文字的先后记下若干段：每段文字与原文逐字节相同；由原文生成的文字（软换行换成的空格、
/// emoji、脚注编号）记一个对应点。[`SourceMap::source`] 中不在任何一段里的文字对应前一段的
/// 末尾，[`SourceMap::char_source`] 中只有对应点之后的文字有位置。
#[derive(Debug, Default, Clone, PartialEq, Eq, Hash)]
pub struct SourceMap(Vec<Anchor>);

/// [`SourceMap`] 的一段：文字从 `text` 起、原文从 `source` 起的 `len` 个字节相同；`len` 为 0
/// 时只是一个对应点。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Anchor {
    text: u32,
    source: u32,
    len: u32,
}

/// 在脚注 `number` 的内容末尾加一个跳回正文引用处的 ↩。
///
/// 该字符接在最后一段之后；最后一块不是段落时另起一段。
fn backlink(blocks: &mut Vec<Block>, number: &str) {
    if !matches!(blocks.last(), Some(Block::Paragraph(_))) {
        blocks.push(Block::Paragraph(Inline::default()));
    }
    let Some(Block::Paragraph(inline)) = blocks.last_mut() else {
        return;
    };
    if !inline.text.is_empty() {
        inline.push(" ", Style::default());
    }
    inline.links.push(format!("#fnref-{number}"));
    let link = u16::try_from(inline.links.len()).unwrap_or(u16::MAX);
    inline.push(
        "↩",
        Style {
            link,
            ..Style::default()
        },
    );
}

/// 一个块。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Block {
    /// 段落。
    Paragraph(Inline),
    /// 标题，级别 1 至 6。
    Heading(u8, Inline),
    /// 代码块。
    Code {
        /// 围栏后面写的第一个词；没有写语言时为空。
        lang: String,
        /// 代码，末尾不带换行。
        text: String,
        /// 代码与原文的对照，原文位置相对所在顶层块的起点；HTML 的 `<pre>` 中没有对照。
        map: SourceMap,
    },
    /// 引用；GFM 的 `> [!NOTE]` 这类提示块带上种类。
    Quote(Option<Alert>, Vec<Block>),
    /// 列表：有序列表的起始编号，无序列表为 `None`。
    List(Option<u64>, Vec<Item>),
    /// 表格：各列的对齐方式、各行单元格、第一行是不是表头（Markdown 的表格总是，HTML 写的
    /// 看第一行是不是 `<th>`）。
    Table(Vec<Align>, Vec<Vec<Inline>>, bool),
    /// 单独成行的公式（`$$…$$`、```` ```math ````）：LaTeX 原文（见 [`math`]）和公式在原文中的
    /// 起点（字节偏移，解析完成后相对所在的顶层块）。
    Math(String, usize),
    /// 分隔线和它在原文中的起点（字节偏移，解析完成后相对所在的顶层块）；HTML 的 `<hr>`、
    /// 脚注之前生成的分隔线没有对应的原文，为 `None`。
    Rule(Option<usize>),
    /// 一条脚注：编号（按正文里第一次引用的先后）和内容。
    Footnote(String, Vec<Block>),
    /// HTML 的 `<details>`：点标题（`<summary>`，没写时是「Details」）展开、收起的一块。
    Details {
        /// 是否写了 `open` 属性；带 `open` 时一开始就是展开的。
        open: bool,
        /// 标题。
        summary: Inline,
        /// 展开时显示的内容。
        blocks: Vec<Block>,
    },
}

/// 列表里的一项。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Item {
    /// 任务列表的勾选状态；不是任务时为 `None`。
    pub task: Option<bool>,
    /// 勾选框 `[ ]` 在原文中的位置（字节偏移，相对顶层块的开头）。
    ///
    /// 点击预览中的勾选框时据此修改原文；不是任务项时为 0。
    pub task_source: usize,
    /// 内容。
    pub blocks: Vec<Block>,
    /// 记号之后没有空格的空项（原文只有 `-`、`1.`）：按文字显示记号，不画圆点和序号。
    ///
    /// 输入记号后再输入空格才成为列表项；`blocks` 是记号原文构成的一个段落。
    pub bare: bool,
}

/// 表格一列的对齐方式；HTML 的 `align="center"` 等写法也归到这里的各变体。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Align {
    /// 没有指定对齐方式，按左对齐显示。
    #[default]
    None,
    /// 左对齐。
    Left,
    /// 居中。
    Center,
    /// 右对齐。
    Right,
}

/// GFM 的提示块种类（`> [!NOTE]` 等）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Alert {
    /// `[!NOTE]`。
    Note,
    /// `[!TIP]`。
    Tip,
    /// `[!IMPORTANT]`。
    Important,
    /// `[!WARNING]`。
    Warning,
    /// `[!CAUTION]`。
    Caution,
}

/// 一段行内文字：文字本身，加上按顺序覆盖全部文字的样式段。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Inline {
    /// 文字；软换行已换成空格，硬换行是 `\n`，图片是 [`IMAGE_MARK`]。
    pub text: String,
    /// 样式段：每段到 `end`（字节偏移，不含）为止，前一段的 `end` 是这一段的起点。
    pub runs: Vec<Run>,
    /// 链接地址，[`Style::link`] 从 1 起指向这里。
    pub links: Vec<String>,
    /// 链接标题（Markdown 的 `[text](url "title")` 或 HTML 的 `title` 属性），与 `links` 同序；
    /// 全部链接均无标题时为空，不分配额外内存。
    pub link_titles: Vec<Option<String>>,
    /// 行内自定义颜色（非预乘 RGBA），[`Style::color`] 和 [`Style::background`] 从 1 起指向这里；
    /// 段落无自定义颜色时为空，不分配额外内存。
    pub colors: Vec<[u8; 4]>,
    /// 图片，按在文字里出现的先后。
    pub images: Vec<Image>,
    /// 段落、标题的对齐：外面包着 `<p align="center">`、`<div align="center">` 这类 HTML 时
    /// 不为 [`Align::None`]（README 顶部居中的图标、徽章常用这种写法）。
    pub align: Align,
    /// 文字与原文的对照，原文位置相对于 [`Inline::source`]；由原文生成的文字（列表、表格之外
    /// 自动加的标题、front matter 的表格）为空。
    pub map: SourceMap,
    /// HTML 写的锚点（`<a id="…">`、`<a name="…">`，转成小写）：排版时记在这段文字所在块的
    /// 上边缘，链接 `#…` 可以转到这里。
    pub ids: Vec<String>,
    /// 这段文字最靠前的原文位置（字节偏移，相对所在顶层块的起点，见 [`Markdown::ranges`]）。
    ///
    /// 不计入哈希：排版缓存按内容取用，同样的文字挪了位置仍然命中，取出时再按记录的原文
    /// 位置偏移。
    pub source: usize,
}

impl Hash for Inline {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.text.hash(state);
        self.runs.hash(state);
        self.links.hash(state);
        self.link_titles.hash(state);
        self.colors.hash(state);
        self.images.hash(state);
        self.align.hash(state);
        self.map.hash(state);
        self.ids.hash(state);
    }
}

/// 一段同样式的文字，范围见 [`Inline::runs`]。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Run {
    /// 这一段的终点（字节偏移，不含）。
    pub end: usize,
    /// 样式。
    pub style: Style,
}

/// 行内样式。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Style {
    /// [`Style::STRONG`] 等标志位。
    pub flags: u16,
    /// 所在链接在 [`Inline::links`] 中的序号加 1；不是链接时为 0。
    pub link: u16,
    /// 自定义文字前景色在 [`Inline::colors`] 中的序号加 1；使用主题默认色时为 0。
    pub color: u16,
    /// 自定义文字背景色在 [`Inline::colors`] 中的序号加 1；无自定义背景色时为 0。
    pub background: u16,
}

impl Style {
    /// 粗体。
    pub const STRONG: u16 = 1;
    /// 斜体。
    pub const EMPHASIS: u16 = 1 << 1;
    /// 删除线。
    pub const STRIKE: u16 = 1 << 2;
    /// 行内代码。
    pub const CODE: u16 = 1 << 3;
    /// 脚注引用（上标的编号）。
    pub const NOTE: u16 = 1 << 4;
    /// 上标（HTML 的 `<sup>`）。
    pub const SUP: u16 = 1 << 5;
    /// 下标（HTML 的 `<sub>`）。
    pub const SUB: u16 = 1 << 6;
    /// 行内公式：这一段文字是 LaTeX 原文，排版时按 [`math::parse`] 排成公式。
    pub const MATH: u16 = 1 << 7;
    /// 下划线（HTML 的 `<u>`、`<ins>`）。
    pub const UNDERLINE: u16 = 1 << 8;
    /// 荧光笔底色（HTML 的 `<mark>`）。
    pub const MARK: u16 = 1 << 9;
    /// 小一号的字（HTML 的 `<small>`）。
    pub const SMALL: u16 = 1 << 10;
    /// Markdown 的标记（`**`、`[`、`](网址)`、`` ` ``、`#` 等）。
    ///
    /// 可编辑的预览中，光标所在段落内光标接触到的元素显示其标记，以次要色排版（见 [`reveal`]）。
    pub const SYNTAX: u16 = 1 << 11;

    /// 是否带有标志 `flag`。
    pub fn has(self, flag: u16) -> bool {
        self.flags & flag != 0
    }
}

/// 一张图片。
#[derive(Debug, Default, Clone, PartialEq, Eq, Hash)]
pub struct Image {
    /// 地址：相对路径、绝对路径或网址，不解析、不转义。
    pub url: String,
    /// 替代文字：图片无法显示时显示的文字。
    pub alt: String,
    /// 图片标题（Markdown 的 `![alt](url "title")` 或 HTML 的 `title` 属性），悬停时提示。
    pub title: Option<String>,
    /// 写明的宽度：HTML 的 `width`、`style="width: …"`，或替代文字末尾的 `|300`。
    pub width: Option<Length>,
    /// 写明的高度（像素）：HTML 的 `height`、`style="height: …"`，或替代文字末尾的 `|300x200`。
    pub height: Option<u32>,
    /// `style="zoom: …"` 写明的缩放比例（百分数），只在没有写明宽高时生效。
    pub zoom: Option<u32>,
    /// 深色外观时换用的地址：`<picture>` 里 `media="(prefers-color-scheme: dark)"` 的
    /// `<source>` 的地址（README 常这样为深色主题配一张图）。
    pub dark: Option<String>,
}

/// HTML 里写的宽度。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Length {
    /// 像素（`width="200"`、`width="200px"`）。
    Px(u32),
    /// 占一行宽度的百分比，取值单位是万分之一（`width="49.45%"` 为 4945）。
    ///
    /// 用这种写法可以让几张图并排显示。
    Percent(u32),
}

impl Inline {
    /// 为未经转换的文字建立与原文逐字节对应的位置。
    pub fn map_verbatim(&mut self, start: usize) {
        self.source = start;
        self.map = SourceMap::default();
        self.map.push(0, 0, self.text.len());
    }

    /// 依次返回各样式段的字节范围和样式。
    pub fn runs(&self) -> impl Iterator<Item = (Range<usize>, Style)> + '_ {
        let mut start = 0;
        self.runs.iter().map(move |run| {
            let range = start..run.end;
            start = run.end;
            (range, run.style)
        })
    }

    /// 文字中第 `at` 个字节在原文中的位置（字节偏移，相对所在顶层块的起点）；没有对照时
    /// 为 `None`。
    pub fn source_of(&self, at: usize) -> Option<usize> {
        self.map.source(at).map(|s| s + self.source)
    }

    /// 返回文字中第 `at` 个字节在所在顶层块原文中的位置，见 [`SourceMap::char_source`]。
    pub fn char_source_of(&self, at: usize) -> Option<usize> {
        self.map.char_source(at).map(|s| s + self.source)
    }

    /// 是否没有可显示的内容（只有空白，且不含行内代码）。
    pub fn is_blank(&self) -> bool {
        self.text.trim().is_empty() && !self.runs.iter().any(|run| run.style.has(Style::CODE))
    }

    fn push(&mut self, text: &str, style: Style) {
        if text.is_empty() {
            return;
        }
        self.text.push_str(text);
        match self.runs.last_mut() {
            Some(last) if last.style == style => last.end = self.text.len(),
            _ => self.runs.push(Run {
                end: self.text.len(),
                style,
            }),
        }
    }

    /// 去掉开头和末尾的空白（HTML 里常见，分段处的换行和缩进），行内代码的首尾空白保留。
    fn trim(mut self) -> Inline {
        let mut code = self
            .runs()
            .filter(|(_, style)| style.has(Style::CODE))
            .map(|(range, _)| range);
        let first = code.next();
        let last_end = code.last().or_else(|| first.clone()).map_or(0, |r| r.end);
        let first_start = first.map_or(usize::MAX, |r| r.start);
        let start = (self.text.len() - self.text.trim_start().len()).min(first_start);
        let end = self.text.trim_end().len().max(last_end).max(start);
        if start == 0 && end == self.text.len() {
            return self;
        }
        let text = self.text[start..end].to_owned();
        self.map.replace(0..start, 0);
        self.map.truncate(text.len());
        let runs = self
            .runs()
            .filter_map(|(range, style)| {
                let (from, to) = (range.start.max(start), range.end.min(end));
                (from < to).then(|| Run {
                    end: to - start,
                    style,
                })
            })
            .collect();
        self.text = text;
        self.runs = runs;
        self
    }
}

/// 解析 `text`，软换行显示为换行。
pub fn parse(text: &str) -> Markdown {
    parse_with(text, SoftBreaks::Lines)
}

/// 解析 `text`，按 `options` 显示；只给出软换行的显示方式时也可以直接传 [`SoftBreaks`]。
pub fn parse_with(text: &str, options: impl Into<Options>) -> Markdown {
    budget::build(text, options.into(), usize::MAX)
        .unwrap_or_default()
        .finish(text)
}

/// 正在收集行内文字的块。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Leaf {
    Paragraph,
    Heading(u8),
    /// 表格的一个单元格。
    Cell,
    /// 紧凑列表的一项里直接写的文字（没有 `Paragraph` 包着），当作段落。
    Loose,
    /// `<details>` 的标题。
    Summary,
}

/// 还没结束的容器块。
#[derive(Debug)]
enum Container {
    Quote(Option<Alert>, Vec<Block>),
    List(Option<u64>, Vec<Item>),
    /// 列表的一项：勾选状态、勾选框在原文中的位置（见 [`Item::task_source`]）和内容。
    Item(Option<(bool, usize)>, Vec<Block>),
    Footnote(String, Vec<Block>),
    /// `<details>`：有没有 `open`、标题、里面的块。
    Details(bool, Option<Inline>, Vec<Block>),
    /// 各列对齐、已经结束的行、正在填的一行、第一行是不是表头。
    Table(Vec<Align>, Vec<Vec<Inline>>, Vec<Inline>, bool),
}

/// 解析过程中逐步收集块和行内文字的状态。
#[derive(Debug, Default)]
struct Builder<'s> {
    placed: usize,
    /// 原文。
    source: &'s str,
    /// 当前事件在原文中的范围（`start..end`），以及在其中已经对照到哪里（见 [`locate`]）。
    start: usize,
    cursor: usize,
    end: usize,
    /// 最近一个软换行在原文中的位置：换成的换行或空格对应这里。
    soft_at: usize,
    /// 解析选项。
    options: Options,
    /// 正在收集的代码块与原文的对照。
    code_map: SourceMap,
    root: Vec<Block>,
    stack: Vec<Container>,
    /// 还没结束的 Markdown 容器各自在 `stack` 中的层数（从 1 起），由外到内。其余是 HTML 标签
    /// 打开的容器。
    marked: Vec<usize>,
    inline: Option<(Leaf, Inline)>,
    /// 行内样式的栈：强调、链接等开始时压入，结束时弹出。
    styles: Vec<Style>,
    /// 正在收集替代文字的图片。
    image: Option<Image>,
    /// 正在收集的代码块：语言和代码。
    code: Option<(String, String)>,
    /// 正在收集的 HTML 块。
    html: Option<String>,
    /// 当前 HTML 块中已读到的 `<img>` 个数。
    html_images: usize,
    /// 正文里引用过的脚注标签，按第一次引用的先后；编号是位置加 1。
    notes: Vec<String>,
    /// 脚注的内容和定义所在的原文范围，放到文档最后。
    footnotes: Vec<(String, Vec<Block>, Range<usize>)>,
    /// 包着当前内容的 HTML 标签（`<p>`、`<div>`、`<center>`、`<h1>`……）各自的对齐，一层一层。
    aligns: Vec<Align>,
    /// 刚才有一个软换行，还没写入：段落里照原文换行；标题等处两边都是中日韩文字时不加，否则加
    /// 一个空格。
    soft: bool,
    /// `<picture>` 里浅色、深色外观的 `<source>` 写的地址，留给后面的 `<img>`。
    sources: (Option<String>, Option<String>),
    /// 正在填的 HTML 表格单元格是 `<th>`（或者正在写 `<dt>`），压了一层粗体，结束时弹出。
    cell_style: bool,
    /// 单元格里的标题开始时 `styles` 的层数和单元格文字的长度，标题或单元格结束时退回这一层样式，
    /// 其间的文字成为单元格的锚点。
    cell_heading: Option<(usize, usize)>,
    /// 正在收集的代码块是文件开头的 YAML front matter。
    front: bool,
    /// 当前顶层块在原文里的起点（字节偏移）。
    start_at: usize,
    /// 各顶层块在原文中的范围，与 `root` 一一对应。
    ranges: Vec<Range<usize>>,
    /// 各叶子块，见 [`Markdown::leaves`]。
    leaves: Vec<LeafRange>,
    /// 正在收集的行内文字所在叶子块的范围：参与收集的各事件的范围合起来。
    ///
    /// 紧凑列表的一项没有段落事件，范围只能这样得到。
    leaf: Option<Range<usize>>,
    /// 正在处理 HTML 块：块里排出的段落、表格不单独记为叶子块，整个 HTML 块是一个。
    in_html: bool,
    /// 还没有落到段落或标题上的锚点（见 [`Inline::ids`]）：写在段落之外，或者所在的段落没有
    /// 文字，记到下一个段落或标题上。
    ids: Vec<String>,
    /// 见 [`Markdown::linked`]。
    linked: Vec<Range<usize>>,
    /// 上一个块结束时是否有延续到其后的 HTML 状态（见 [`Builder::link_open_html`]）。
    html_open: bool,
}

impl Builder<'_> {
    fn style(&self) -> Style {
        self.styles.last().copied().unwrap_or_default()
    }

    fn push_style(&mut self, flags: u16, link: Option<u16>) {
        self.push_inline_style(flags, link, None, None);
    }

    fn push_inline_style(
        &mut self,
        flags: u16,
        link: Option<u16>,
        color: Option<[u8; 4]>,
        background: Option<[u8; 4]>,
    ) {
        let mut style = self.style();
        style.flags |= flags;
        if let Some(link) = link {
            style.link = link;
        }
        if let Some(rgba) = color {
            style.color = self.intern_color(rgba);
        }
        if let Some(rgba) = background {
            style.background = self.intern_color(rgba);
        }
        self.styles.push(style);
    }

    /// 把颜色 `rgba` 去重写入当前行内文字的颜色表，返回 1 起序号（超出 `u16::MAX` 时返回 0）。
    fn intern_color(&mut self, rgba: [u8; 4]) -> u16 {
        let colors = &mut self.inline().colors;
        if let Some(i) = colors.iter().position(|&c| c == rgba) {
            return u16::try_from(i + 1).unwrap_or(0);
        }
        if colors.len() >= usize::from(u16::MAX) {
            return 0;
        }
        colors.push(rgba);
        colors.len() as u16
    }

    /// 当前行内文字；不在段落、标题或单元格里时（紧凑列表的一项）新开一段。
    fn inline(&mut self) -> &mut Inline {
        &mut self
            .inline
            .get_or_insert_with(|| (Leaf::Loose, Inline::default()))
            .1
    }

    fn text(&mut self, text: &str, flags: u16) {
        if let Some(image) = &mut self.image {
            image.alt.push_str(text);
        } else if let Some((_, code)) = &mut self.code {
            let at = code.len();
            code.push_str(text);
            locate(
                &mut self.code_map,
                at,
                text,
                self.source,
                &mut self.cursor,
                self.end,
            );
        } else if let Some(html) = &mut self.html {
            html.push_str(text);
        } else {
            self.resolve_soft(text.chars().next());
            let mut style = self.style();
            style.flags |= flags;
            let inline = &mut self
                .inline
                .get_or_insert_with(|| (Leaf::Loose, Inline::default()))
                .1;
            let at = inline.text.len();
            inline.push(text, style);
            locate(
                &mut inline.map,
                at,
                text,
                self.source,
                &mut self.cursor,
                self.end,
            );
        }
    }

    /// 写入前面的软换行，`next` 是其后的第一个字（见 [`Builder::soft`]）。
    fn resolve_soft(&mut self, next: Option<char>) {
        if !std::mem::take(&mut self.soft) {
            return;
        }
        let style = self.style();
        let soft_at = self.soft_at;
        let lines = self.options.soft_breaks == SoftBreaks::Lines
            && matches!(self.inline, Some((Leaf::Paragraph | Leaf::Loose, _)));
        let inline = self.inline();
        let joined =
            inline.text.chars().next_back().is_some_and(is_cjk) && next.is_some_and(is_cjk);
        let text = match (lines, joined) {
            (true, _) => "\n",
            (false, true) => return,
            (false, false) => " ",
        };
        inline.map.push(inline.text.len(), soft_at, 0);
        inline.push(text, style);
    }

    /// 结束一个容器块（引用、列表、`<details>`）。
    ///
    /// 已经嵌套了 [`MAX_NESTING`] 层时不再嵌套，其中的块直接放进外层容器；叶子块的位置在开始时
    /// 已经记录，不再重复记录。
    fn push_container(&mut self, block: Block) {
        if self.stack.len() < MAX_NESTING {
            return self.place(block);
        }
        let blocks = match block {
            Block::Quote(_, blocks) => blocks,
            Block::List(_, items) => items.into_iter().flat_map(|item| item.blocks).collect(),
            Block::Details {
                summary, blocks, ..
            } => std::iter::once(Block::Paragraph(summary))
                .chain(blocks)
                .collect(),
            block => vec![block],
        };
        for block in blocks {
            self.place(block);
        }
    }

    /// 将原文 `range` 逐字作为一个段落放入当前容器，不带样式。
    ///
    /// 用于后面没有空格的块标记（`-`、`1.`、`#`、`>`）：输入空格之前按文字显示。
    fn literal(&mut self, range: Range<usize>) {
        let mut inline = Inline::default();
        inline.push(&self.source[range.clone()], Style::default());
        inline.map.push(0, range.start, range.len());
        self.leaf = Some(range);
        self.push_block(Block::Paragraph(inline));
        self.leaf = None;
    }

    /// 列表项的内容只有 `[ ]`、`[x]` 时按任务项处理：勾选框之后尚未输入文字。
    ///
    /// 解析器要求勾选框之后有内容才识别任务项；输入 `- [ ]` 后即显示勾选框，无需先输入文字。
    fn bare_task(&mut self) {
        let Some(Container::Item(task @ None, blocks)) = self.stack.last_mut() else {
            return;
        };
        let [Block::Paragraph(inline)] = blocks.as_slice() else {
            return;
        };
        let checked = match inline.text.trim() {
            "[ ]" => false,
            "[x]" | "[X]" => true,
            _ => return,
        };
        let item = &self.source[self.start..self.end.max(self.start)];
        let Some(at) = item.find('[') else {
            return;
        };
        *task = Some((checked, self.start + at));
        blocks.clear();
        if !self.in_html {
            self.leaves.pop();
        }
    }

    /// 在当前容器中放一个空段落，原文位置为 `at`：没有内容的列表项、引用中光标据此定位。
    fn anchor(&mut self, at: usize) {
        let mut inline = Inline::default();
        inline.map.push(0, at, 0);
        self.leaf = Some(at..at);
        self.push_block(Block::Paragraph(inline));
        self.leaf = None;
    }

    /// 当前块的原文第一行是否只由标记字符 `mark` 组成（后面没有空格）；是则返回这些字符的范围。
    fn bare_marks(&self, mark: u8) -> Option<Range<usize>> {
        let block = &self.source[self.start..self.end.max(self.start)];
        let line = block.lines().next().unwrap_or_default();
        let marks = line.trim_start();
        let end = self.start + line.len();
        (!marks.is_empty() && marks.bytes().all(|b| b == mark) && !self.in_html)
            .then(|| end - marks.len()..end)
    }

    fn push_block(&mut self, block: Block) {
        let table = matches!(block, Block::Table(..));
        let leaf = match block {
            Block::Paragraph(_) | Block::Heading(..) => self.leaf.clone().map(|r| (r, true)),
            Block::Code { .. } | Block::Math(..) | Block::Rule(_) | Block::Table(..) => {
                Some((self.start..self.end, false))
            }
            _ => None,
        };
        if let Some((range, prose)) = leaf.filter(|_| !self.in_html) {
            self.leaves.push(LeafRange {
                range,
                prose,
                table,
            });
        }
        self.place(block);
    }

    /// 把块放进最内层的容器；没有打开的容器时作为顶层块。
    fn place(&mut self, block: Block) {
        self.placed += 1;
        match self.stack.last_mut() {
            Some(
                Container::Quote(_, blocks)
                | Container::Item(_, blocks)
                | Container::Footnote(_, blocks)
                | Container::Details(_, _, blocks),
            ) => blocks.push(block),
            // 列表和表格里直接只会有项和行；HTML 单元格中需单独成块的图、列表和引用也放在顶层。
            Some(Container::List(..) | Container::Table(..)) | None => {
                self.root.push(block);
                self.ranges.push(self.start_at..self.end.max(self.start_at));
            }
        }
    }

    fn finish_inline(&mut self) {
        self.end_cell_heading();
        self.soft = false;
        for style in &mut self.styles {
            style.color = 0;
            style.background = 0;
        }
        let Some((leaf, mut inline)) = self.inline.take() else {
            return;
        };
        emoji::shortcodes(&mut inline);
        autolink::autolink(&mut inline);
        mark::apply(&mut inline, self.source);
        if leaf != Leaf::Cell && inline.align == Align::None {
            inline.align = self.aligns.last().copied().unwrap_or_default();
        }
        // 段落、标题收下之前没有落下的锚点；其余位置的锚点留给下一个段落或标题。
        if matches!(leaf, Leaf::Paragraph | Leaf::Loose | Leaf::Heading(_)) {
            let waiting = std::mem::take(&mut self.ids);
            inline.ids.splice(0..0, waiting);
        } else if leaf != Leaf::Cell {
            self.ids.append(&mut inline.ids);
        }
        match leaf {
            Leaf::Paragraph | Leaf::Loose => {
                if !inline.is_blank() || !inline.images.is_empty() {
                    self.push_block(Block::Paragraph(inline));
                } else {
                    self.ids.append(&mut inline.ids);
                }
            }
            // 只有 `#`、后面没有空格：按文字显示，输入空格后才成为标题。
            Leaf::Heading(level) => match self.bare_marks(b'#') {
                Some(range) if inline.is_blank() && inline.images.is_empty() => {
                    self.literal(range);
                }
                _ => self.push_block(Block::Heading(level, inline)),
            },
            Leaf::Summary => match self.stack.last_mut() {
                Some(Container::Details(_, summary, _)) => *summary = Some(inline),
                _ => self.push_block(Block::Paragraph(inline)),
            },
            Leaf::Cell => {
                if let Some(Container::Table(_, _, row, _)) = self.stack.last_mut() {
                    row.push(inline);
                }
            }
        }
        self.leaf = None;
    }

    /// 正在填表格的一个单元格。
    fn in_cell(&self) -> bool {
        matches!(self.inline, Some((Leaf::Cell, _)))
    }

    /// 单元格里另起一行：还没有文字时去掉开头的空白，已经在行首时不变。
    fn cell_line(&mut self) {
        self.soft = false;
        let inline = self.inline();
        if inline.is_blank() {
            inline.text.clear();
            inline.runs.clear();
            inline.map = SourceMap::default();
        } else if !inline.text.ends_with('\n') {
            self.text("\n", 0);
        }
    }

    /// 单元格里的标题开始：另起一行，加粗到标题结束。
    fn start_cell_heading(&mut self) {
        self.end_cell_heading();
        self.cell_line();
        self.cell_heading = Some((self.styles.len(), self.inline().text.len()));
        self.push_style(Style::STRONG, None);
    }

    /// 单元格里的标题结束，其中没有写结束标签的样式一并结束，标题的锚点留在单元格上。
    fn end_cell_heading(&mut self) {
        if let Some((depth, start)) = self.cell_heading.take() {
            self.styles.truncate(depth);
            if let Some((Leaf::Cell, inline)) = &mut self.inline {
                let title = inline.text.get(start..).unwrap_or_default();
                inline.ids.push(slug(title.trim()));
            }
        }
    }

    /// 单元格里的代码块（`lang` 为 math 时是公式），单独占若干行。`map` 是代码与原文的对照。
    fn cell_code(&mut self, lang: &str, code: &str, mut map: SourceMap) {
        self.cell_line();
        map.truncate(code.len());
        let plain = self.style();
        let with = |flag| Style {
            flags: plain.flags | flag,
            ..plain
        };
        let inline = self.inline();
        let at = inline.text.len();
        if lang.eq_ignore_ascii_case("math") {
            inline.push(code, with(Style::MATH));
        } else {
            // 换行不带代码样式，每行代码各有左右留白，起点对齐。
            for line in code.split_inclusive('\n') {
                let text = line.trim_end_matches('\n');
                inline.push(text, with(Style::CODE));
                inline.push(&line[text.len()..], plain);
            }
        }
        for a in map.0 {
            inline
                .map
                .push(at + a.text as usize, a.source as usize, a.len as usize);
        }
        self.cell_line();
    }

    fn start_leaf(&mut self, leaf: Leaf) {
        self.finish_inline();
        self.inline = Some((leaf, Inline::default()));
    }

    pub(super) fn start_link(&mut self, url: String, title: Option<String>) {
        let inline = self.inline();
        inline.links.push(url);
        if let Some(title) = title.filter(|t| !t.is_empty()) {
            let i = inline.links.len() - 1;
            inline.link_titles.resize(i + 1, None);
            inline.link_titles[i] = Some(title);
        }
        let link = u16::try_from(inline.links.len()).unwrap_or(u16::MAX);
        self.push_style(0, Some(link));
    }

    fn push_image(&mut self, image: Image) {
        let at = self.start;
        self.push_image_at(image, at);
    }

    /// 加入一张图片，`at` 是其原文的开头（`![` 或 `<img` 处）。
    pub(super) fn push_image_at(&mut self, image: Image, at: usize) {
        self.resolve_soft(Some(IMAGE_MARK));
        let style = self.style();
        let inline = self.inline();
        inline.images.push(image);
        inline.map.push(inline.text.len(), at, 0);
        inline.push(IMAGE_MARK.encode_utf8(&mut [0; 4]), style);
    }

    /// 记下与其他块相互影响的原文范围，与上一个相接时合并。
    fn link_range(&mut self, range: Range<usize>) {
        match self.linked.last_mut() {
            Some(last) if range.start <= last.end => {
                *last = last.start.min(range.start)..last.end.max(range.end);
            }
            _ => self.linked.push(range),
        }
    }

    /// 原文 `range` 处理完、没有正在收集的行内文字时调用：HTML 标签的对齐、样式或锚点延续到其后，
    /// 或者从之前延续到这里时，记下这段范围。
    fn link_open_html(&mut self, range: Range<usize>) {
        let open = self.aligns.last().is_some_and(|a| *a != Align::None)
            || self.style() != Style::default()
            || !self.ids.is_empty()
            || self.sources != (None, None);
        if std::mem::replace(&mut self.html_open, open) || open {
            self.link_range(range);
        }
    }

    fn finish_blocks(&mut self, source: &str) -> usize {
        self.end_html(0);
        let main = self.root.len();
        if !self.footnotes.is_empty() {
            self.root.push(Block::Rule(None));
            self.ranges.push(source.len()..source.len());
            let mut footnotes = std::mem::take(&mut self.footnotes);
            // 按正文里第一次引用的先后排；没有被引用的放在最后。
            footnotes.sort_by_key(|(label, _, _)| {
                self.notes
                    .iter()
                    .position(|l| l == label)
                    .unwrap_or(usize::MAX)
            });
            for (label, mut blocks, range) in footnotes {
                let number = match self.notes.iter().position(|l| *l == label) {
                    Some(i) => {
                        let number = (i + 1).to_string();
                        backlink(&mut blocks, &number);
                        number
                    }
                    None => label,
                };
                self.root.push(Block::Footnote(number, blocks));
                self.ranges.push(range);
            }
        }
        main
    }

    fn finish(mut self, source: &str) -> Markdown {
        let main = self.finish_blocks(source);
        let has_toc = toc::contents(&mut self.root[..main], |_, _| true).unwrap_or(false);
        for (block, range) in self.root.iter_mut().zip(&self.ranges) {
            rebase(block, range.start);
        }
        shrink::shrink(&mut self.root);
        self.ranges.shrink_to_fit();
        let mut lines = Vec::with_capacity(self.root.len());
        let (mut line, mut counted) = (0, 0);
        for i in 0..self.root.len() {
            // 脚注没有记起点：算在末尾。起点不会往回走，取不小于上一个的值。
            let at = if i < main {
                self.ranges[i].start
            } else {
                source.len()
            };
            let at = at.max(counted);
            line += memchr::memchr_iter(b'\n', &source.as_bytes()[counted..at]).count();
            counted = at;
            lines.push(line);
        }
        // 原文也计入哈希：只改了标记（列表记号、缩进）时内容不变，块里记下的原文位置却变了。
        let hashes = self
            .root
            .iter()
            .zip(&self.ranges)
            .map(|(block, range)| block_hash(block, source.get(range.clone())))
            .collect();
        // 按起点排好，去掉落在前一个里面的（HTML 块里写的 Markdown 段落）。
        self.leaves
            .sort_by_key(|l| (l.range.start, std::cmp::Reverse(l.range.end)));
        let mut leaves: Vec<LeafRange> = Vec::with_capacity(self.leaves.len());
        for leaf in self.leaves {
            if leaves
                .last()
                .is_none_or(|last| leaf.range.start >= last.range.end)
            {
                leaves.push(leaf);
            }
        }
        let has_link_defs = incremental::has_link_ref_defs(source);
        let link_defs = has_link_defs.then(|| collect_link_defs(source)).flatten();
        Markdown {
            blocks: self.root,
            hashes,
            lines,
            ranges: self.ranges,
            leaves,
            len: source.len(),
            has_link_defs,
            linked: self.linked,
            link_defs,
            has_toc,
            blank_lines: false,
            options: self.options,
        }
    }

    /// 结束第 `depth` 层之上没有写结束标签的 HTML 容器，内容按顺序收下。
    fn end_html(&mut self, depth: usize) {
        if !self.in_cell() {
            self.finish_inline();
        }
        let in_html = std::mem::replace(&mut self.in_html, true);
        while self.stack.len() > depth {
            self.end_any();
        }
        self.in_html = in_html;
    }

    fn end_any(&mut self) {
        let tag = match self.stack.last() {
            Some(Container::Quote(..)) => TagEnd::BlockQuote(None),
            Some(Container::List(..)) => TagEnd::List(false),
            Some(Container::Item(..)) => TagEnd::Item,
            Some(Container::Footnote(..)) => TagEnd::FootnoteDefinition,
            Some(Container::Table(..)) => {
                self.end_html_row();
                TagEnd::Table
            }
            Some(Container::Details(..)) => return self.end_details(),
            None => return,
        };
        self.end(tag);
    }
}

/// 计算顶层块及其对应原文的哈希：只改了标记（列表记号、缩进）时内容不变，块里记下的
/// 原文位置却变了，因此将原文一并计入。
pub(super) fn block_hash(block: &Block, source: Option<&str>) -> u64 {
    let mut hasher = DefaultHasher::new();
    block.hash(&mut hasher);
    source.hash(&mut hasher);
    hasher.finish()
}

/// 给标题生成锚点的规则：转成小写，空格换成 `-`，去掉其他标点（保留 `-`、`_`）。
pub fn slug(text: &str) -> String {
    text.chars()
        .filter_map(|c| {
            if c == ' ' {
                Some('-')
            } else if c.is_alphanumeric() || c == '-' || c == '_' {
                Some(c)
            } else {
                None
            }
        })
        .flat_map(char::to_lowercase)
        .collect()
}

/// 把 `block` 里记下的原文位置改为相对于原文第 `start` 个字节（所在顶层块的起点）；
/// 行内文字的对照再改为相对于该段文字最靠前的位置（见 [`Inline::source`]）。
fn rebase(block: &mut Block, start: usize) {
    let inline = |inline: &mut Inline| {
        if let Some(first) = inline.map.first() {
            inline.source = first.saturating_sub(start);
            inline.map.rebase(first);
        } else {
            inline.source = inline.source.saturating_sub(start);
        }
    };
    let blocks = |blocks: &mut Vec<Block>| blocks.iter_mut().for_each(|b| rebase(b, start));
    match block {
        Block::Paragraph(i) | Block::Heading(_, i) => inline(i),
        Block::Code { map, .. } => map.rebase(start),
        Block::Quote(_, b) | Block::Footnote(_, b) => blocks(b),
        Block::List(_, items) => items.iter_mut().for_each(|item| {
            item.task_source = item.task_source.saturating_sub(start);
            blocks(&mut item.blocks);
        }),
        Block::Table(_, rows, _) => rows.iter_mut().flatten().for_each(inline),
        Block::Details {
            summary, blocks: b, ..
        } => {
            inline(summary);
            blocks(b);
        }
        Block::Math(_, source) | Block::Rule(Some(source)) => {
            *source = source.saturating_sub(start);
        }
        Block::Rule(None) => {}
    }
}

fn heading_level(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

/// 中日韩文字和全角标点。
pub(crate) fn is_cjk(c: char) -> bool {
    matches!(c as u32,
        0x2E80..=0x9FFF | 0xAC00..=0xD7AF | 0xF900..=0xFAFF | 0xFE30..=0xFE4F | 0xFF00..=0xFFEF
        | 0x20000..=0x2FA1F)
}

fn alert(kind: BlockQuoteKind) -> Alert {
    match kind {
        BlockQuoteKind::Note => Alert::Note,
        BlockQuoteKind::Tip => Alert::Tip,
        BlockQuoteKind::Important => Alert::Important,
        BlockQuoteKind::Warning => Alert::Warning,
        BlockQuoteKind::Caution => Alert::Caution,
    }
}

fn align(align: Alignment) -> Align {
    match align {
        Alignment::None => Align::None,
        Alignment::Left => Align::Left,
        Alignment::Center => Align::Center,
        Alignment::Right => Align::Right,
    }
}

mod autolink;
/// 从整份文档提取 `CommonMark` 链接引用定义，供可编辑预览单段重排时解析引用式链接与图片。
fn collect_link_defs(source: &str) -> Option<std::sync::Arc<str>> {
    let parser = pulldown_cmark::Parser::new_ext(source, options());
    let defs = parser.reference_definitions();
    let mut out = String::new();
    for (label, def) in defs.iter() {
        if !out.is_empty() {
            out.push('\n');
        }
        out.push('[');
        out.push_str(label.as_ref());
        out.push_str("]: <");
        out.push_str(&def.dest);
        out.push('>');
        if let Some(title) = &def.title {
            out.push_str(" \"");
            for c in title.chars() {
                if c == '"' || c == '\\' {
                    out.push('\\');
                }
                out.push(c);
            }
            out.push('"');
        }
    }
    (!out.is_empty()).then(|| std::sync::Arc::from(out))
}

mod blank;
mod budget;
pub mod cells;
mod delims;
mod emoji;
mod emphasis;
pub mod enter;
mod events;
pub mod format;
pub mod from_html;
mod front;
mod html;
mod incremental;
mod item;
mod list;
mod mark;
mod parse_options;
pub use budget::{parse_bounded_at, storage};
mod shrink;
mod source;
pub mod syntax;
mod table_math;
mod toc;
pub(crate) use html::named_entity;
use source::locate;
use syntax::{link_url, options};
pub mod math;
pub mod mermaid;
pub mod numbers;
pub mod paragraph;
pub mod resize;
mod sections;
pub use list::{ListItems, OrderedList, split_list_items};
pub use parse_options::{Options, SoftBreaks};
pub use sections::Section;
pub mod reveal;
#[cfg(test)]
mod tests;
pub mod words;
