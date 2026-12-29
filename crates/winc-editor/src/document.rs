//! 文档：文本、选区、撤销历史、高亮状态，以及对应的磁盘文件。
//!
//! 主要类型是 [`Document`]。文本存放在 [`Content`] 中：普通文件是 `rope`，大文件按需读取磁盘。
//! 列对齐、折叠、粘滞滚动等派生数据按 `revision` 判断缓存是否失效。本模块还负责读写磁盘文件（编码、
//! 换行风格、BOM）和检查外部修改。

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::io::{self, BufReader, Read, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use winc_backend::fs::Stamp;

use ropey::Rope;
use winc_core::edit::{EditKind, Transaction};
use winc_core::selection::merge;
use winc_core::text::{Aligned, CellLayout, CellRule, ColumnWidths, Columns, Fields};
use winc_core::transform::{JsonError, JsonLayout};
use winc_core::{History, Indent, LineEnding, Lines, Selection, diff, indent, transform};
use winc_i18n::t;
use winc_syntax::{Highlighter, Token, TokenContext};

use crate::Command;
use crate::diff_view::DiffView;
use crate::editing::cursors::others;
use crate::editing::folding::{Folds, LineWindow, Tracked, WindowKey, WrapCancel, WrapKey};
use crate::editing::long_lines::WholeLines;
use crate::editing::modal::Marks;
use crate::editing::scopes::{self, FoldRange, ImportRule, Scope, ScopeMemo};
use crate::navigation::bookmarks::Bookmarks;
use content::Content;
use editorconfig::FileConfig;
pub use edits::ByteEdit;
use edits::EditLog;
pub(crate) use edits::{Measured, measure};
use encoding::{self as charset, Encoding, UTF8_BOM, utf16_text, utf16_unmarked};
use large::LargeText;
use winc_preview::image::Picture;
use winc_preview::table::Table;

mod brackets;
mod changed;
mod columns;
pub(crate) mod content;
mod defaults;
pub use defaults::LanguageDefaults;
pub(crate) mod diagnostics;
pub(crate) mod disk;
pub mod editorconfig;
mod edits;
pub mod encoding;
mod ghost;
pub use ghost::GhostText;
mod indentation;
mod language;
pub(crate) use language::make_highlighter;
pub(crate) mod lsp;
mod parked;
pub(crate) use parked::Parked;
pub(crate) mod large;
mod preview;
pub(crate) mod progress;
mod provisional;
mod replaced;
pub(crate) mod swatches;
#[cfg(test)]
mod tests;

use disk::load;
pub(crate) use winc_config::files::sync_dir;

/// 保存和撤销写入时保留的文档格式。
#[derive(Debug, Clone)]
pub struct SaveFormat {
    pub(crate) encoding: Encoding,
    line_ending: LineEnding,
    utf16_bom: bool,
    chosen: Option<Encoding>,
    escape_origin: Option<Arc<charset::EscapeOrigin>>,
}

impl SaveFormat {
    /// 是否与 `other` 写出相同的编码和 UTF-16 BOM。
    pub fn same_encoding(&self, other: &Self) -> bool {
        (self.encoding, self.utf16_bom) == (other.encoding, other.utf16_bom)
    }

    /// 即使关闭文档，恢复基线也会继续持有转义原貌。
    pub fn retained_bytes(&self) -> usize {
        self.escape_origin
            .as_ref()
            .map_or(0, |origin| origin.retained_bytes())
    }

    /// 返回保存所用的编码。
    pub fn encoding(&self) -> Encoding {
        self.encoding
    }
}

/// 文档的标识，在同一个 [`crate::Editor`] 内唯一。
///
/// 界面按（文档、版本）缓存绘制结果，因此标识在进程内不会复用。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DocumentId(pub u64);

/// 打开文件失败的原因。
#[derive(Debug)]
pub enum OpenError {
    /// 读取文件时的 I/O 错误，例如文件不存在或没有读权限。
    Io(io::Error),
    /// 内容是二进制文件（开头 `BINARY_SNIFF` 字节内含 NUL），不能作为文本打开。
    ///
    /// 值为文件大小（字节）。
    Binary(u64),
    /// 文件超过 `OPEN_LIMIT`，值为文件大小（字节）。
    TooLarge(u64),
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            OpenError::Io(e) => write!(f, "{e}"),
            OpenError::Binary(_) => f.write_str(t!("editor-open-binary")),
            OpenError::TooLarge(size) => f.write_str(&t!(
                "editor-open-too-large",
                size = size >> 20,
                limit = OPEN_LIMIT >> 30
            )),
        }
    }
}

impl std::error::Error for OpenError {}

/// 编辑区中显示的图像的状态：解码或绘制中、已就绪，或失败原因。
#[derive(Debug, Clone)]
pub enum PictureState {
    /// 已交给后台线程解码（图片）或绘制（SVG）。
    Loading,
    /// 已生成可直接显示的位图。
    Ready(Arc<Picture>),
    /// 生成失败的原因（例如 SVG 语法错误）。
    Failed(String),
}

/// 表格读取的状态，见 [`TableView`]。
#[derive(Debug, Clone)]
pub enum TableState {
    /// 已交给后台线程读取。
    Loading,
    /// 已读取的表格。
    Ready(Arc<Table>),
    /// 读取失败的原因（例如文件损坏）。
    Failed(String),
}

/// 后台按读取时的条件算好的可见行。
#[derive(Debug)]
pub struct TableRows {
    /// 工作表的序号（从 0 起）。
    pub sheet: usize,
    /// 计算所用的筛选与排序条件。
    pub filter: winc_preview::table::SheetFilter,
    /// 可见行映射，见 [`TableView::visible_rows`]。
    pub rows: Option<Arc<[usize]>>,
}

/// 编辑区中只读的表格：xlsx 工作簿，或切换到预览、分栏的 csv、tsv。
#[derive(Debug, Clone)]
pub struct TableView {
    /// 读取的状态。
    pub state: TableState,
    /// 显示的表格依据的文档版本号（`revision`）：落后于文档时重新读取表格。
    pub revision: u64,
    /// 显示的是第几张工作表（从 0 起）。
    pub sheet: usize,
    /// 横向、纵向的滚动位置（逻辑像素）。纵向用 `f64`：行数很多时总高度超出 `f32` 能精确
    /// 表示的范围。
    pub scroll: (f32, f64),
    /// 选中的单元格：起点（按下处，或按住 `⇧` 之前所在的单元格）和当前格，均为（行号，列号）。
    ///
    /// 选区是以两者为对角的区域，打开时选中 A1。
    pub selection: ((usize, usize), (usize, usize)),
    /// 当前格卡片（完整显示单元格中未显示全的文字）的滚动位置（逻辑像素）。
    pub card_scroll: f32,
    /// 当前格的卡片是否已按 Esc 收起；切换到另一格时重新显示。
    pub card_closed: bool,
    /// 底部工作表标签栏的横向滚动位置（逻辑像素）。
    pub bar_scroll: f32,
    /// 当前工作表的标签是否已滚入标签栏的可见范围。
    pub bar_revealed: bool,
    /// 各工作表的筛选与排序条件（工作表序号 -> 条件），仅作用于预览，不修改源文件。
    pub filters: std::collections::HashMap<usize, winc_preview::table::SheetFilter>,
    /// 当前工作表应用筛选/排序后的可见行映射（显示行号 -> 原始行号）；未启用筛选排序时为 `None`。
    pub visible_rows: Option<Arc<[usize]>>,
    /// 可见行映射的变化次数：筛选、排序、切换工作表或重新读取后递增，供查找等缓存判断是否过期。
    pub generation: u64,
}

impl TableView {
    /// 待读取的表格，依据文档版本 `revision`。
    fn loading(revision: u64) -> Box<Self> {
        Box::new(Self {
            state: TableState::Loading,
            revision,
            sheet: 0,
            scroll: (0.0, 0.0),
            selection: ((0, 0), (0, 0)),
            card_scroll: 0.0,
            card_closed: false,
            bar_scroll: 0.0,
            bar_revealed: false,
            filters: std::collections::HashMap::new(),
            visible_rows: None,
            generation: 0,
        })
    }

    /// 返回已读取的表格；尚未读完或读取失败时返回 `None`。
    pub fn table(&self) -> Option<&Arc<Table>> {
        match &self.state {
            TableState::Ready(table) => Some(table),
            _ => None,
        }
    }

    /// 返回当前显示的总行数（含表头）。
    pub fn display_row_count(&self, sheet: &winc_preview::table::Sheet) -> usize {
        self.visible_rows
            .as_ref()
            .map_or_else(|| sheet.row_count(), |rows| rows.len())
    }

    /// 将显示行号映射为原始工作表中的行号。
    pub fn sheet_row(&self, display_row: usize) -> usize {
        self.visible_rows.as_ref().map_or(display_row, |rows| {
            rows.get(display_row).copied().unwrap_or(display_row)
        })
    }

    /// 当前工作表是否处于筛选或排序状态。
    pub fn is_filtered_or_sorted(&self) -> bool {
        self.visible_rows.is_some()
    }

    /// 返回当前工作表的筛选与排序条件（若有）。
    pub fn active_filter(&self) -> Option<&winc_preview::table::SheetFilter> {
        self.filters.get(&self.sheet)
    }

    /// 按当前工作表的筛选与排序条件重建可见行映射，并修正越界的选区。
    pub fn rebuild_visible_rows(&mut self) {
        let rows = self
            .table()
            .and_then(|t| t.sheets.get(self.sheet))
            .and_then(|sheet| {
                self.filters
                    .get(&self.sheet)
                    .and_then(|f| f.compute_rows(sheet))
            });
        self.show_rows(rows.map(Arc::from));
    }

    /// 采用可见行映射 `rows`，并修正越界的选区。
    fn show_rows(&mut self, rows: Option<Arc<[usize]>>) {
        self.visible_rows = rows;
        let max_row = self
            .table()
            .and_then(|t| t.sheets.get(self.sheet))
            .map(|s| self.display_row_count(s).saturating_sub(1))
            .unwrap_or(0);
        self.selection.0.0 = self.selection.0.0.min(max_row);
        self.selection.1.0 = self.selection.1.0.min(max_row);
        self.generation = self.generation.wrapping_add(1);
    }
}

/// 阅读标签的内容：由界面在后台取回，取回之前和未能取回时编辑区显示相应的说明。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reading {
    /// 正在取回。
    Loading,
    /// 已取回的 Markdown 原文，排版后显示。
    Ready(Arc<str>),
    /// 未能取回。
    Failed,
    /// 插件页面：内容由插件进程提供，由界面绘制。
    Page,
}

/// 可预览文件的种类，见 `Document::preview_kind`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewKind {
    /// SVG：预览为绘制出的图像（`Document::picture`）。
    Svg,
    /// Markdown：预览为排版后的文档，由界面解析和排版。
    Markdown,
    /// csv、tsv：预览为表格（`Document::table`）。
    Table,
    /// LaTeX：预览只读。
    Latex,
    /// Mermaid：整个文件按一张图排版，预览只读。
    Mermaid,
}

impl PreviewKind {
    /// 全部种类。
    pub const ALL: [PreviewKind; 5] = [
        PreviewKind::Svg,
        PreviewKind::Markdown,
        PreviewKind::Table,
        PreviewKind::Latex,
        PreviewKind::Mermaid,
    ];

    /// 是否按 Markdown 预览排版（Markdown，以及转换成 Markdown 的 LaTeX、Mermaid）。
    pub fn typeset(self) -> bool {
        matches!(
            self,
            PreviewKind::Markdown | PreviewKind::Latex | PreviewKind::Mermaid
        )
    }

    /// 返回语言 `language` 的文本可以预览成哪一种；不能预览的语言返回 `None`。
    pub fn of(language: &winc_syntax::Language) -> Option<PreviewKind> {
        match language.id {
            "svg" => Some(PreviewKind::Svg),
            "markdown" => Some(PreviewKind::Markdown),
            "csv" | "tsv" => Some(PreviewKind::Table),
            "latex" => Some(PreviewKind::Latex),
            "mermaid" => Some(PreviewKind::Mermaid),
            _ => None,
        }
    }
}

/// 可预览文件（SVG、Markdown）的显示方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewMode {
    /// 只显示源代码。
    Source,
    /// 左侧显示源代码（可以继续编辑），右侧随文字实时预览。
    Split,
    /// 只显示预览，文档暂时只读。
    Preview,
}

/// 没有文本内容的标签：图片，或无法作为文本显示的文件。
///
/// 图片在编辑区显示预览；其余文件在编辑区说明原因，并给出可执行的操作。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unsupported {
    /// 图片：编辑区显示预览图（见 `Document::picture`）。
    Image,
    /// xlsx 工作簿：编辑区显示表格（见 `Document::table`）。
    Workbook,
    /// SQLite 数据库：编辑区以只读表格显示各张数据表（见 `Document::table`）。
    Sqlite,
    /// docx 文字文档：编辑区显示转换成 Markdown 后排版的阅读视图，由界面读取和转换。
    Docx,
    /// pptx 演示文稿：编辑区逐页渲染为幻灯片视图（与 [`Unsupported::Pdf`] 共用分页浏览）。
    Pptx,
    /// EPUB 电子书：与 [`Unsupported::Docx`] 相同，显示转换成 Markdown 后排版的阅读视图。
    Epub,
    /// PDF：编辑区逐页显示，由界面读取和渲染。
    Pdf,
    /// 二进制文件或不支持的文本编码，值为文件大小（字节）。
    Binary(u64),
    /// 文件超过 `OPEN_LIMIT`，值为文件大小（字节）。
    TooLarge(u64),
    /// 无法读取，例如没有权限或文件不存在；内容是显示给用户的原因。
    Unreadable(String),
}

impl Unsupported {
    /// 是否显示转换成 Markdown 后排版的阅读视图（docx、EPUB）。
    pub fn reads_as_markdown(&self) -> bool {
        matches!(self, Unsupported::Docx | Unsupported::Epub)
    }

    /// 是否逐页渲染为分页阅读视图（PDF、pptx）。
    pub fn reads_as_pages(&self) -> bool {
        matches!(self, Unsupported::Pdf | Unsupported::Pptx)
    }
}

impl From<OpenError> for Unsupported {
    fn from(error: OpenError) -> Self {
        match error {
            OpenError::Binary(size) => Unsupported::Binary(size),
            OpenError::TooLarge(size) => Unsupported::TooLarge(size),
            OpenError::Io(e) => Unsupported::Unreadable(match e.kind() {
                io::ErrorKind::NotFound => t!("editor-unreadable-not-found").to_owned(),
                io::ErrorKind::PermissionDenied => t!("editor-unreadable-permission").to_owned(),
                _ => t!("editor-unreadable-failed", error = e.to_string()),
            }),
        }
    }
}

impl std::fmt::Display for Unsupported {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Unsupported::Image => f.write_str(t!("editor-unsupported-image")),
            Unsupported::Workbook => f.write_str(t!("editor-unsupported-workbook")),
            Unsupported::Sqlite => f.write_str(t!("editor-unsupported-sqlite")),
            Unsupported::Docx => f.write_str(t!("editor-unsupported-docx")),
            Unsupported::Pptx => f.write_str(t!("editor-unsupported-pptx")),
            Unsupported::Epub => f.write_str(t!("editor-unsupported-epub")),
            Unsupported::Pdf => f.write_str(t!("editor-unsupported-pdf")),
            Unsupported::Binary(size) => {
                f.write_str(&t!("editor-unsupported-binary", size = size_text(*size)))
            }
            Unsupported::TooLarge(size) => f.write_str(&t!(
                "editor-unsupported-too-large",
                size = format!("{:.1}", *size as f64 / (1u64 << 30) as f64),
                limit = OPEN_LIMIT >> 30
            )),
            Unsupported::Unreadable(reason) => {
                f.write_str(&t!("editor-unsupported-unreadable", reason = reason))
            }
        }
    }
}

/// 把文件大小格式化为「2.4 MB」形式的文字：不足 1 KB 时写字节数，否则按 1000 进位并保留一位小数。
pub fn size_text(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1000 {
        return t!("editor-size-bytes", count = bytes);
    }
    let mut size = bytes as f64 / 1000.0;
    let mut unit = 0;
    while size >= 999.95 && unit + 1 < UNITS.len() {
        size /= 1000.0;
        unit += 1;
    }
    format!("{size:.1} {}", UNITS[unit])
}

impl From<io::Error> for OpenError {
    fn from(e: io::Error) -> Self {
        OpenError::Io(e)
    }
}

/// 检查外部修改后的处理结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiskChange {
    /// 磁盘文件没有变化，或者变化与本事件无关。
    Unchanged,
    /// 文档没有未保存的修改，已经按磁盘内容重新加载。
    Reloaded,
    /// 文件仅在末尾追加了内容（例如日志）：只把追加的部分接入文档末尾，
    /// 撤销记录、光标、折叠保持不变。
    Appended,
    /// 磁盘文件和文档都有修改，保留文档中的内容。
    Conflict,
}

/// 按（版本、Tab 宽度）缓存的列对齐结果；`None` 表示不对齐。
type ColumnsCache = ((u64, usize), Option<Arc<Columns>>);

/// 按（版本、词法版本、Tab 宽度）缓存的整个文件可折叠的块，共享给每次折叠命令，不必复制。
type FoldCache = ((u64, u64, usize), Rc<[FoldRange]>);

/// 按列对齐 CSV、TSV 的文件大小上限（字节，2 MiB）。
///
/// 输入时只重新测量改动的行（[`ColumnWidths`]），但删除某一列最宽的字段或更换文件时需要测量
/// 整个文件，耗时随文件大小线性增长，2 MiB 的文件约需数毫秒。超过上限的文件只着色、不对齐。
const ALIGN_MAX: usize = 2 << 20;

use changed::changed_lines;
pub(crate) use winc_search::OPEN_LIMIT;
pub use winc_search::{LARGE_FILE, looks_binary};

/// 本机上的文件 `path` 是否超过 [`LARGE_FILE`]、按大文件打开；远端的文件不查询，返回 `false`。
pub fn opens_as_large(path: &Path) -> bool {
    !winc_backend::is_remote(path)
        && winc_backend::fs::metadata(path).is_ok_and(|m| m.len > LARGE_FILE)
}
/// 一次复制的最大字节数（字节，64 MiB）。
///
/// 大文件全选后复制会把整个文件读进内存，因此需要限制。
pub const COPY_LIMIT: u64 = 64 << 20;
/// 按 `#!` 行识别语言时读取首行的最大长度（字符，256）。
///
/// 识别只匹配行首的解释器名与参数，常见的 `#!/usr/bin/env -S python3 -u` 一类行长度为几十个字符，
/// 该上限在此基础上留出余量，同时限制超长首行复制到字符串的开销。超过该长度的部分不参与识别。
const SHEBANG_CHARS: usize = 256;
/// 一次编辑涉及的选区的最大字节数（字节，16 MiB）。
///
/// 删除的内容要保存在撤销记录里，选区过大会使内存占用随之增长。
pub const EDIT_LIMIT: u64 = 16 << 20;
/// 分析文档中指定的行，供搜索结果和文件预览显示。
pub fn line_highlight_tokens(
    text: &ropey::Rope,
    language: &'static winc_syntax::Language,
    lines: &[usize],
) -> Vec<Vec<Token>> {
    let mut highlighter = Highlighter::new(language);
    if let Some(&last) = lines.last() {
        highlighter.prepare_exact_range(text, 0..last.saturating_add(1));
    }
    lines
        .iter()
        .map(|&line| {
            let mut tokens = Vec::new();
            highlighter.tokens(text, line, &mut tokens);
            tokens
        })
        .collect()
}

pub(crate) use winc_search::BINARY_SNIFF;

/// 一个打开的文档：文本、选区、撤销历史、高亮状态，以及对应的磁盘文件。
///
/// 文本可能来自 `rope`（普通文件）或按需读取的磁盘文件（大文件），见 [`Content`]。文本每变化
/// 一次 `revision` 加 1，所有按内容缓存的派生数据（列对齐、折叠、粘滞滚动）都以它为准。
pub struct Document {
    /// 文档标识，在同一个 `Editor` 内唯一。
    pub id: DocumentId,
    /// 对应的磁盘文件；未命名文档和输出标签没有路径。
    pub path: Option<PathBuf>,
    /// 打开此标签时选用的、与文档路径写法不同的路径（例如指向该文件的符号链接），供文件树定位；
    /// 与文档路径相同时为 `None`。可能已经失效，使用前核对它仍指向该文档。
    pub opened_path: Option<PathBuf>,
    /// 当前选区；`anchor` 与 `head` 相同时表示光标。
    ///
    /// 有多个光标时是其中的主选区，其余的见 `Document::extra`。
    pub selection: Selection,
    /// 修改代码片段时记录的字符范围。
    pub(crate) snippet_edits: Option<Vec<crate::snippet::Edit>>,
    /// 连续上下移动光标时保持的显示列（从 0 起）；其他命令会将其重置。
    pub goal_cell: Option<usize>,
    /// 撤销与重做栈，同时记录内容是否已保存。
    pub history: History,
    /// 撤销历史中各个整体替换的版本号和为它保存的文本（见 `replaced` 模块）。
    replaced: Vec<(u64, Content)>,
    /// 逐行的词法高亮状态。
    pub highlighter: Highlighter,
    /// 括号对解析结果。只在需要绘制括号对引导线时构建（见 [`Document::update_brackets`]）。
    brackets: Option<Box<winc_syntax::Brackets>>,
    /// 文件的换行风格；新插入的换行使用同一风格。
    pub line_ending: LineEnding,
    /// 文件的编码；保存时按它写回。
    pub encoding: Encoding,
    /// UTF-16 文件是否原本带有字节顺序标记。
    pub(crate) utf16_bom: bool,
    /// 从文件内容检测出的缩进；无法检测（新文件、没有缩进）时为 `None`，此时使用语言的默认值。
    pub detected_indent: Option<Indent>,
    /// `.editorconfig` 对该文件的设置，优先于检测出的缩进。
    pub editorconfig: FileConfig,
    /// 在状态栏为该文件选择的缩进，优先于 `.editorconfig` 和检测出的缩进。
    ///
    /// 仅在本次打开期间有效，不写入任何文件。
    pub indent_override: Option<Indent>,
    /// 在状态栏为该文件选择的 Tab 显示宽度（显示列）。
    pub tab_width_override: Option<usize>,
    /// 是否只读：预览图、二进制文件、含无法解码字节的文件都是只读。
    pub readonly: bool,
    /// 用户是否把文档设为只读：不接受编辑，已有的修改仍可保存。
    locked: bool,
    /// 标签是否固定：固定的标签排在最左边，批量关闭时保留。
    pinned: bool,
    /// 用户是否锁定了 Markdown 预览里的编辑：只在只看预览时有效，换到源代码或分栏即解除。
    preview_locked: bool,
    /// 所在的窗口是否把全部文档设为只读（见 [`Editor::set_all_locked`](crate::Editor)）。
    all_locked: bool,
    /// 无法显示的文件：标签中只显示原因。
    ///
    /// 此时文本为空，文档只读。
    pub unsupported: Option<Unsupported>,
    /// 编辑区显示图像而不是文本时的图像：图片文件，或切换到预览的 SVG。
    pub picture: Option<PictureState>,
    /// 编辑区显示的表格：xlsx 工作簿，或仅预览的 csv、tsv；分栏时表格显示在右侧。
    pub table: Option<Box<TableView>>,
    /// 编辑区显示并排差异而不是文本，差异由 `DiffView` 管理。
    ///
    /// 此类文档只读，没有对应的文件。
    pub diff: Option<Box<DiffView>>,
    /// 编辑区显示 Git 日志而不是文本，日志由 `LogView` 管理。
    ///
    /// 只读、没有对应的文件。
    pub log: Option<Box<crate::git::log::LogView>>,
    /// 编辑区按十六进制显示文件的字节，而不是文本；只读，文本为空。
    pub hex: Option<Box<crate::hex::HexView>>,
    /// 编辑区显示终端而不是文本；会话由界面层管理，没有对应的文件。
    pub terminal: bool,
    /// 终端标签里显示整个运行工具窗口（「运行」页签）而不是单个 shell 会话；
    /// 仍由界面层的终端栏管理，标签图标和标题与普通终端不同。
    pub run_pane: bool,
    /// 切换到预览之前的 `readonly`：SVG 的预览期间强制只读，切回源代码时恢复该值。
    readonly_before_preview: bool,
    /// 分栏预览（`PreviewMode::Split`）：文本仍然显示，右侧的预览由界面管理。
    split: bool,
    /// 是否为 Markdown 仅预览模式：编辑区绘制排版后的文档，光标所在的块显示原文，可以直接编辑。
    ///
    /// SVG 的预览使用 `picture`。
    rendered: bool,
    /// 不对应文件的只读标签（格式化工具的输出、安装说明）的标题。
    pub title: Option<String>,
    /// 未命名文档在标签上显示的名字（见 [`Document::make_untitled`]）；为 `None` 时显示
    /// `untitled`。有路径时不使用。
    pub untitled_name: Option<String>,
    /// 未命名文档的初始文本是否为空。
    empty_origin: bool,
    /// 阅读标签的内容：编辑区显示排版后的 Markdown，没有可切换的源代码，文本为空。
    pub reading: Option<Reading>,
    /// 文本每变化一次加 1，搜索结果等缓存据此判断是否失效。
    pub revision: u64,
    /// 接入语言服务器时的待同步改动与诊断。未接入时为 `None`。
    pub(crate) lsp: Option<Box<lsp::Attached>>,
    /// 仅在窗口有插件订阅文档时登记。
    pub(crate) plugin_watch: Option<Box<crate::plugin_events::Watch>>,
    /// 语言服务器的内联提示与颜色色块，随修改移动。
    pub(crate) inlays: lsp::Inlays,
    /// 插件给出的幽灵文本建议。没有时为 `None`。
    ghost: Option<GhostText>,
    /// 颜色色块已扫描的行及当时的版本号。
    pub(crate) swatch_scan: swatches::SwatchScan,
    /// 运行命令得到的诊断，与语言服务器的状态分开保存。没有时为 `None`。
    pub(crate) run: Option<Box<diagnostics::RunDiagnostics>>,
    /// 内联提示每变化一次加 1：提示改变行宽而不改变文本，按版本号缓存的行宽据此一并失效。
    inlay_epoch: u64,
    /// 滚动位置的首行（行，从 0 起，可以是小数，用于平滑滚动）。
    pub scroll_line: f64,
    /// 横向滚动的偏移（像素）。
    pub scroll_x: f32,
    /// 语言服务器给出的联动编辑范围，见 [`Document::set_linked`]。
    pub(crate) linked: Option<crate::editing::linked::Linked>,
    /// 主选区以外的其余选区（多光标）。
    pub(crate) extra: crate::editing::cursors::Extra,
    /// 撤销多光标操作的历史，以及键盘列选择正在框选的区域。
    pub(crate) cursor_memory: crate::editing::cursors::CursorMemory,
    /// 扩大选区时逐层记录的（扩大前，扩大后）选区；缩小选区时据此回退。
    pub(crate) grown: Vec<(Selection, Selection)>,
    /// 已折叠的块。
    pub(crate) folds: Folds,
    /// 书签，按行号从小到大排列；文本变化时随之移动。
    pub(crate) bookmarks: Bookmarks,
    /// 模态编辑层的标记与修改列表；文本变化时随之移动。
    pub(crate) marks: Marks,
    /// 其他窗格里这个文档的视图状态；文本变化时随之移动。
    pub(crate) parked: Parked,
    /// CSV、TSV 是否按列对齐显示（见 [`Editor::set_align_columns`](crate::Editor)）。
    align_columns: bool,
    /// 是否用标签显示不可见的控制字符（见 [`Editor::set_render_controls`](crate::Editor)）。
    render_controls: bool,
    /// 当前字体的宽字符步进。
    advance: winc_core::text::Advance,
    /// 窗口给出的各语言编辑器默认值，以及按当前语言查得的一项。
    defaults: defaults::Defaults,
    /// 表格的分隔符（[`Document::delimiter`]），按（版本、语言）缓存。
    delimiter_memo: Cell<Option<(u64, &'static str, Option<char>)>>,
    /// CSV、TSV 按列对齐时每一列的起始位置，按（版本、Tab 宽度）缓存。
    columns: Option<ColumnsCache>,
    /// 上一次测量列宽时的文字和各列宽度；文字变化时只重新测量改动的行。
    column_widths: Option<(ropey::Rope, ColumnWidths)>,
    /// 表格中从引号内开始的各行，见 [`Document::open_field`]。
    open_lines: RefCell<Option<columns::OpenLines>>,
    /// 整个文件可折叠的块，按（版本、词法版本、Tab 宽度）缓存。
    pub(crate) fold_cache: Option<FoldCache>,
    /// 当前语言的导入折叠规则和它按版本缓存的查询结果。
    pub(crate) import_rule: Option<ImportRule>,
    /// 粘滞滚动上一次向上查找的结果，键为（版本、Tab 宽度）；键不变时下一次直接复用。
    sticky_memo: ScopeMemo,
    /// 当前窗格里该文档的自动换行覆盖，随 [`Parked`] 按窗格切换；未指定时沿用窗口和语言默认值。
    pub(crate) word_wrap_override: Option<bool>,
    /// 后台断行需要的设置；`None` 表示当前的断行结果可用或不需要换行。
    pub(crate) wrap_wanted: Option<WrapKey>,
    /// 已交给后台、尚未收到结果的断行设置。
    pub(crate) wrap_pending: Option<WrapKey>,
    /// 当前后台断行任务的取消令牌，被替换或文档释放时自动取消任务。
    pub(crate) wrap_cancel: Option<WrapCancel>,
    /// 影响断行结果但未递增 `revision` 的布局变化计数（如切换整行显示、后台断行期间内联提示变化）。
    pub(crate) wrap_epoch: u64,
    /// 最近使用的长行行内窗口（见 [`Document::line_window`]），最近使用的排在最后。
    pub(crate) windows: Mutex<Vec<(WindowKey, Arc<LineWindow>)>>,
    /// 显示整行的行及其列索引，见 [`Document::shows_whole_line`]。
    pub(crate) whole: WholeLines,
    /// 最近的若干次改动，见 [`Document::unchanged_lines_since`]、[`Document::byte_edit_since`]。
    edits: EditLog,
    /// 文档的文本：`rope`，或按需读取磁盘的大文件。
    pub(crate) text: Content,
    /// 最近一次读写时磁盘文件的修改时间。
    disk_mtime: Option<Stamp>,
    source: Option<loaded::Source>,
    /// 最近一次读写时磁盘文件的大小（字节，含 BOM），用于判断文件是否只在末尾追加了内容。
    disk_len: u64,
    /// 磁盘文件已被其他程序修改，而文档也有未保存的修改：任何一边的内容都不能被静默覆盖。
    ///
    /// 保存或重新加载后清除。
    conflict: bool,
    /// 文档对应的磁盘文件是否已被删除；重新保存或磁盘文件恢复存在后清除。
    deleted_on_disk: bool,
    /// 是否为恢复会话时尚未读取的标签（见 `Document::pending`）：文本为空、只读，切换到该标签
    /// 时由 `crate::Editor::load` 替换为已读取的文档。
    pending: bool,
    /// 尚未读取的文档在读取时是否把二进制内容也按文本读入（「以文本方式打开」）。
    pending_as_text: bool,
    /// 尚未读取的文档读取时是否打开成十六进制视图。
    pending_hex: bool,
    /// 尚未读取的文档读取时文件不存在是否成为新文件（见 `Document::new_file`）。
    pending_new: bool,
    /// 用户通过「通过编码重新打开」选的编码：之后从磁盘重新读取时按它解码，不再识别编码，也不
    /// 再判断是否二进制。
    chosen: Option<Encoding>,
    /// 语言是否经 [`Document::choose_language`] 指定，而不是按文件名识别：为真时现场和备份记下
    /// 该语言，下次启动时恢复。
    language_chosen: bool,
    /// 备份中待按窗口关联查找的语言标识。
    pub(crate) restored_language: Option<Box<str>>,
    /// 按 Unicode 转义读入时各行原来的写法：保存时未修改的行按它写回。
    escape_origin: Option<std::sync::Arc<charset::EscapeOrigin>>,
}

mod loaded;
use loaded::Loaded;

impl Document {
    /// 创建内容为空、没有路径的文档。
    pub fn empty(id: DocumentId) -> Self {
        Self::from_text(id, "")
    }

    /// 复制一份用于新窗口打开的文档副本，保留当前文本内容、未保存状态、语言、编码与视图位置。
    ///
    /// 尚未读取的文件、非文本视图和没有修改的大文件由目标窗口重新打开。
    /// 无法复制文本或没有可重新打开的路径时返回 `None`。
    pub fn clone_for_window(&self, id: DocumentId) -> Option<Self> {
        let mode = self.preview_mode();
        let text = self.edits_text() || mode == PreviewMode::Preview;
        if self.pending || !text || (self.is_large() && !self.is_dirty()) {
            let path = self.path.clone()?;
            let mut copy = Self::pending(id, path);
            copy.opened_path = self.opened_path.clone();
            copy.chosen = self.chosen;
            copy.pending_as_text = self.pending_as_text;
            copy.pending_hex = self.pending_hex || self.hex.is_some();
            copy.pending_new = self.pending_new;
            copy.selection = self.selection;
            copy.scroll_line = self.scroll_line;
            copy.scroll_x = self.scroll_x;
            if self.language_chosen {
                copy.choose_language(self.highlighter.language());
            }
            return Some(copy);
        }
        let mut copy = Self::from_content(id, replaced::snapshot(&self.text)?);
        copy.path = self.path.clone();
        copy.opened_path = self.opened_path.clone();
        copy.untitled_name = self.untitled_name.clone();
        copy.empty_origin = self.empty_origin;
        copy.selection = self.selection;
        copy.scroll_line = self.scroll_line;
        copy.scroll_x = self.scroll_x;
        copy.line_ending = self.line_ending;
        copy.encoding = self.encoding;
        copy.utf16_bom = self.utf16_bom;
        copy.chosen = self.chosen;
        copy.escape_origin = self.escape_origin.clone();
        copy.detected_indent = self.detected_indent;
        copy.editorconfig = self.editorconfig.clone();
        copy.indent_override = self.indent_override;
        copy.tab_width_override = self.tab_width_override;
        copy.readonly = !self.text_editable();
        copy.locked = self.locked;
        copy.highlighter = Highlighter::new(self.highlighter.language());
        copy.language_chosen = self.language_chosen;
        copy.set_preview_mode(mode);
        copy.preview_locked = self.preview_locked;
        copy.disk_mtime = self.disk_mtime;
        copy.source = self.source.clone();
        copy.disk_len = self.disk_len;
        copy.conflict = self.conflict;
        copy.deleted_on_disk = self.deleted_on_disk;
        if self.is_dirty() {
            copy.history.mark_unsaved();
        }
        Some(copy)
    }

    /// 用给定文本创建没有路径的文档，换行风格取默认值。
    pub fn from_text(id: DocumentId, text: &str) -> Self {
        Self::from_content(id, Content::Rope(Rope::from_str(text)))
    }

    /// 用已有的内容 `text` 创建没有路径的文档，换行风格取默认值。
    fn from_content(id: DocumentId, text: Content) -> Self {
        Self {
            id,
            path: None,
            opened_path: None,
            selection: Selection::default(),
            snippet_edits: None,
            goal_cell: None,
            history: History::default(),
            replaced: Vec::new(),
            highlighter: Highlighter::new(winc_syntax::detect("")),
            brackets: None,
            line_ending: LineEnding::default(),
            encoding: Encoding::Utf8,
            utf16_bom: false,
            detected_indent: None,
            editorconfig: FileConfig::default(),
            indent_override: None,
            tab_width_override: None,
            readonly: false,
            locked: false,
            pinned: false,
            preview_locked: false,
            all_locked: false,
            unsupported: None,
            picture: None,
            table: None,
            diff: None,
            log: None,
            hex: None,
            terminal: false,
            run_pane: false,
            readonly_before_preview: false,
            split: false,
            rendered: false,
            title: None,
            untitled_name: None,
            empty_origin: text.rope().is_some_and(|rope| rope.len_chars() == 0),
            reading: None,
            revision: 0,
            lsp: None,
            plugin_watch: None,
            inlays: Default::default(),
            ghost: None,
            swatch_scan: Default::default(),
            run: None,
            inlay_epoch: 0,
            scroll_line: 0.0,
            scroll_x: 0.0,
            linked: None,
            extra: Default::default(),
            cursor_memory: Default::default(),
            grown: Vec::new(),
            folds: Folds::default(),
            bookmarks: Bookmarks::default(),
            marks: Marks::default(),
            parked: Parked::default(),
            align_columns: true,
            render_controls: true,
            advance: winc_core::text::Advance::GRID,
            defaults: defaults::Defaults::default(),
            delimiter_memo: Cell::new(None),
            columns: None,
            column_widths: None,
            open_lines: RefCell::new(None),
            fold_cache: None,
            import_rule: None,
            sticky_memo: ScopeMemo::default(),
            word_wrap_override: None,
            wrap_wanted: None,
            wrap_pending: None,
            wrap_cancel: None,
            wrap_epoch: 0,
            windows: Mutex::new(Vec::new()),
            whole: WholeLines::default(),
            edits: EditLog::default(),
            text,
            disk_mtime: None,
            source: None,
            disk_len: 0,
            conflict: false,
            deleted_on_disk: false,
            pending: false,
            pending_as_text: false,
            pending_hex: false,
            pending_new: false,
            chosen: None,
            language_chosen: false,
            restored_language: None,
            escape_origin: None,
        }
    }

    /// 读取 `path` 并创建文档。
    ///
    /// # Errors
    ///
    /// 文件不存在或没有读权限时返回 [`OpenError::Io`]；内容是二进制时返回
    /// [`OpenError::Binary`]；超过 `OPEN_LIMIT` 时返回 [`OpenError::TooLarge`]。
    pub fn open(id: DocumentId, path: PathBuf) -> Result<Self, OpenError> {
        Self::open_with(id, path, false)
    }

    /// 把二进制文件当作文本打开（「以文本方式打开」），只读。
    ///
    /// # Errors
    ///
    /// 与 [`Document::open`] 相同，但不会因为内容是二进制而返回 [`OpenError::Binary`]；
    /// 文件大小上限仍然生效。
    pub fn open_binary(id: DocumentId, path: PathBuf) -> Result<Self, OpenError> {
        Self::open_with(id, path, true)
    }

    /// 读取搜索预览的文字，只建立内容和着色缓存。
    ///
    /// # Errors
    ///
    /// 文件无法读取、超出大小限制或为二进制文件时返回错误。
    pub fn read_search_preview(path: &Path) -> Result<Self, OpenError> {
        let text = load(path, false)?.text;
        let first = text.line_prefix(0, SHEBANG_CHARS * 4);
        let first: String = first.slice().chars().take(SHEBANG_CHARS).collect();
        let name = crate::display_name(path);
        let language = winc_syntax::detect_with_first_line(&name, &first);
        let mut preview = Self::empty(DocumentId(0));
        preview.text = text;
        preview.highlighter = Highlighter::new(language);
        Ok(preview)
    }

    fn open_with(id: DocumentId, path: PathBuf, allow_binary: bool) -> Result<Self, OpenError> {
        let loaded = load(&path, allow_binary)?;
        let mut document = Document::empty(id);
        document.editorconfig = editorconfig::lookup(&path);
        document.set_content(loaded);
        document.set_file_path(path);
        Ok(document)
    }

    /// 创建只读、不对应文件的输出标签，标签上显示 `title`，内容为 `text`。
    pub fn output(id: DocumentId, title: &str, text: &str) -> Self {
        let mut document = Document::from_text(id, text);
        document.title = Some(title.to_owned());
        document.readonly = true;
        document
    }

    /// 把输出标签转为可编辑的未命名文档，标签上仍显示原来的标题。
    ///
    /// 当前内容作为保存基线：不修改时关闭不询问是否保存。不是输出标签时不做处理。
    pub fn make_untitled(&mut self) {
        if self.reading.is_some() || self.diff.is_some() || self.log.is_some() || self.terminal {
            return;
        }
        if let Some(title) = self.title.take() {
            self.plugin_changed();
            self.untitled_name = Some(title);
            self.empty_origin = self.text.end_pos() == 0;
            self.readonly = false;
        }
    }

    /// 把 [`Document::make_untitled`] 转出的未命名文档恢复为只读的输出标签。
    pub fn make_output(&mut self) {
        if self.path.is_none()
            && let Some(name) = self.untitled_name.take()
        {
            self.plugin_changed();
            self.title = Some(name);
            self.readonly = true;
        }
    }

    /// 创建只读、不对应文件的阅读标签，标签上显示 `title`，内容为 `reading`。
    pub fn reading(id: DocumentId, title: &str, reading: Reading) -> Self {
        let mut document = Document::from_text(id, "");
        document.title = Some(title.to_owned());
        document.readonly = true;
        // 页面内容由进程保管，空文本缓冲区不表示页面没有修改。
        if reading == Reading::Page {
            document.empty_origin = false;
        }
        document.reading = Some(reading);
        document
    }

    /// 创建只读、不对应文件的文档，与 `text` 共用同一份文本（克隆只增加引用计数）。
    pub fn snapshot(id: DocumentId, text: Rope) -> Self {
        let mut document = Document::from_content(id, Content::Rope(text));
        document.readonly = true;
        document
    }

    /// 创建并排差异的标签，标签上显示 `title`。
    ///
    /// 文本是右侧的内容，与差异视图共用同一份 `rope`（克隆只增加引用计数，不复制文本）。文档
    /// 只读，没有对应的文件。
    pub fn diff(id: DocumentId, title: &str, view: DiffView) -> Self {
        let mut document = Document::from_content(id, Content::Rope(view.new.text.clone()));
        document.title = Some(title.to_owned());
        document.readonly = true;
        document.diff = Some(Box::new(view));
        document
    }

    /// 创建 Git 日志的标签，标签上显示 `title`。
    ///
    /// 没有文本，只读。
    pub fn log(id: DocumentId, title: &str, view: crate::git::log::LogView) -> Self {
        let mut document = Document::from_text(id, "");
        document.title = Some(title.to_owned());
        document.readonly = true;
        document.log = Some(Box::new(view));
        document
    }

    /// 创建终端标签，标题为 `title`；没有文本和文件，会话由界面层管理。
    pub fn terminal(id: DocumentId, title: &str) -> Self {
        let mut document = Self::empty(id);
        document.title = Some(title.to_owned());
        document.readonly = true;
        document.terminal = true;
        document
    }

    /// 创建运行工具窗口的页签，标题为 `title`；没有文本和文件，
    /// 各运行会话由界面层的终端栏管理。
    pub fn run_pane_tab(id: DocumentId, title: &str) -> Self {
        let mut document = Self::terminal(id, title);
        document.run_pane = true;
        document
    }

    /// 创建对应文件已不在磁盘上的文档：内容为空，未保存的内容只能从备份恢复
    /// （见 [`Document::restore_unsaved`]）。
    ///
    /// `mtime` 是文件存在时的修改时间（记录在备份中）。有值时文件按已删除处理
    /// （[`Document::deleted_on_disk`]），自动保存不重建该文件，用户手动保存时才重新创建。
    pub fn missing(id: DocumentId, path: PathBuf, mtime: Option<Stamp>) -> Self {
        let mut document = Document::empty(id);
        document.set_path(path);
        document.disk_mtime = mtime;
        document
    }

    /// 向只读的输出标签（标准输入、格式化工具的输出）末尾追加文本。
    ///
    /// 追加不进入撤销记录，也不算修改。内容不是 `rope`（大文件）时不做改动。
    pub fn append_output(&mut self, text: &str) {
        let Content::Rope(rope) = &mut self.text else {
            return;
        };
        let line = rope.len_lines() - 1;
        let end = rope.len_chars();
        rope.insert(end, text);
        self.highlighter.invalidate_from(line);
        self.revision += 1;
        self.note_edit(line, end);
        self.appended(line);
    }

    /// 创建无法打开的文件对应的文档：只记录路径和原因 `reason`，文本为空，文档只读。
    pub fn unsupported(id: DocumentId, path: PathBuf, reason: Unsupported) -> Self {
        let mut document = Document::empty(id);
        document.set_path(path);
        document.readonly = true;
        document.unsupported = Some(reason);
        document
    }

    /// 返回文档的文本。
    pub fn text(&self) -> &Content {
        &self.text
    }

    /// 按 Unicode 转义显示时各行原来的写法，供后台任务按保存规则还原文件字节。
    pub fn escape_origin(&self) -> Option<std::sync::Arc<charset::EscapeOrigin>> {
        self.escape_origin.clone()
    }

    /// 是否按大文件方式打开（原文留在磁盘上）。
    pub fn is_large(&self) -> bool {
        self.text.is_large()
    }

    /// 用户是否把文档设为只读。
    pub fn is_locked(&self) -> bool {
        self.locked
    }

    /// 用户能否切换文档的只读状态：因自身的状态而只读的文档不能。
    pub fn can_lock(&self) -> bool {
        !self.readonly
    }

    /// 标签是否固定。
    pub fn is_pinned(&self) -> bool {
        self.pinned
    }

    /// 固定或取消固定标签；标签的位置由 [`Editor::pin_tab`](crate::Editor) 调整。
    pub fn set_pinned(&mut self, pinned: bool) {
        self.pinned = pinned;
    }

    /// 由用户把文档设为只读或恢复为可以编辑。
    pub fn set_locked(&mut self, locked: bool) {
        self.locked = locked;
    }

    /// 是否正在只看 Markdown 的预览、可以锁定预览里的编辑：文档自身可以编辑，窗口也没有把全部
    /// 文档设为只读。
    pub fn preview_lockable(&self) -> bool {
        self.rendered
            && self.preview_kind() == Some(PreviewKind::Markdown)
            && self.can_lock()
            && !self.all_locked
    }

    /// 预览里的编辑是否被锁定（见 [`Document::preview_lockable`]）。
    pub fn is_preview_locked(&self) -> bool {
        self.preview_locked
    }

    /// 锁定或恢复预览里的编辑；换到源代码或分栏时自动恢复。
    pub fn set_preview_locked(&mut self, locked: bool) {
        self.preview_locked = locked;
    }

    /// 所在的窗口是否把全部文档设为只读。
    pub(crate) fn all_locked(&self) -> bool {
        self.all_locked
    }

    /// 随窗口把文档设为只读或恢复；与文档自己的只读（[`set_locked`](Self::set_locked)）各自独立。
    pub(crate) fn set_all_locked(&mut self, locked: bool) {
        self.all_locked = locked;
    }

    /// 是否被用户或预览模式锁定为只读。
    pub(crate) fn is_user_locked(&self) -> bool {
        self.locked || self.all_locked || (self.preview_locked && self.rendered)
    }

    /// 是否是仅因「存在超长行」而只读打开的 UTF-8 大文件（不含用户锁定、预览、二进制等情况）。
    pub(crate) fn is_overlong_large_only(&self) -> bool {
        matches!(&self.text, Content::Large(large) if large.has_overlong_lines() && large.is_utf8())
            && !self.pending
            && self.unsupported.is_none()
            && !self.previewing()
            && self.title.is_none()
            && self.hex.is_none()
            && self.encoding != Encoding::Binary
            && !self.is_user_locked()
    }

    /// 返回文档不能编辑的原因（显示给用户）；可以编辑时返回 `None`。
    pub fn readonly_reason(&self) -> Option<&'static str> {
        let overlong = || {
            matches!(&self.text, Content::Large(large) if large.has_overlong_lines())
                .then(|| t!("editor-readonly-long-lines"))
        };
        let locked = || self.locked.then(|| t!("editor-readonly-locked"));
        let all = || self.all_locked.then(|| t!("editor-readonly-all"));
        let preview =
            || (self.preview_locked && self.rendered).then(|| t!("editor-readonly-preview-locked"));
        self.unwritable_reason()
            .or_else(overlong)
            .or_else(locked)
            .or_else(all)
            .or_else(preview)
    }

    /// 应用不由用户发起的事务（磁盘上的新内容、备份中的内容），不受用户设置的只读限制。
    pub(crate) fn apply_unlocked(&mut self, transaction: Transaction) {
        let held = (self.locked, self.all_locked);
        (self.locked, self.all_locked) = (false, false);
        self.apply(transaction);
        (self.locked, self.all_locked) = held;
    }

    /// 返回文档因自身的状态而只读的原因（显示给用户），此时也不能保存。
    ///
    /// 不包括用户设置的只读。
    pub fn unwritable_reason(&self) -> Option<&'static str> {
        match &self.text {
            _ if !self.readonly => None,
            _ if self.pending => Some(t!("editor-readonly-pending")),
            _ if self.unsupported.is_some() => Some(t!("editor-readonly-unsupported")),
            _ if self.previewing() => Some(t!("editor-readonly-previewing")),
            _ if self.title.is_some() => Some(t!("editor-readonly-tab")),
            _ if self.hex.is_some() => Some(t!("editor-readonly-hex")),
            _ if self.encoding == Encoding::Binary => Some(t!("editor-readonly-binary")),
            Content::Large(large) if large.has_overlong_lines() => {
                (!self.is_dirty()).then(|| t!("editor-readonly-long-lines"))
            }
            _ => Some(t!("editor-readonly-not-utf8")),
        }
    }

    /// 返回不能执行编辑命令 `command` 的原因（显示给用户）；可以执行时返回 `None`。
    pub fn edit_blocked(&self, command: &Command) -> Option<&'static str> {
        if !command.is_edit() {
            return None;
        }

        if let Some(reason) = self.readonly_reason() {
            return Some(reason);
        }

        // 作用于整个文件的命令需要读取并改写整个文件，大文件不支持。
        let whole_file = match command {
            Command::TrimTrailingWhitespace => true,
            &Command::UnescapeUnicode { whole } | &Command::EscapeUnicode { whole } => whole,
            Command::SortLines { .. }
            | Command::RemoveDuplicateLines
            | Command::RemoveBlankLines => {
                winc_core::transform::sorts_whole_file(&self.text, self.selection)
            }
            _ => false,
        };
        if whole_file && self.is_large() {
            return Some(t!("editor-large-whole-file"));
        }

        if matches!(command, Command::Undo | Command::Redo) {
            return None;
        }
        self.oversized_blocked(command)
    }

    /// 返回按 `layout` 美化或压缩 JSON（[`Command::ReformatJson`]）时第一个无法转换的选区的原因，
    /// 先看主选区；都能转换时返回 `None`。
    pub fn json_problem(&self, layout: JsonLayout) -> Option<JsonError> {
        let (unit, line_ending) = (self.indent().unit(), self.line_ending.as_str());
        let whole = self.json_whole_file();
        self.all_selections().find_map(|selection| {
            transform::reformat_json(&self.text, selection, layout, unit, line_ending, whole).err()
        })
    }

    /// 没有选区时美化、压缩 JSON 是否检查整个文件。
    ///
    /// 大文件和超过 [`EDIT_LIMIT`] 的文件不检查，只看光标所在的行。
    pub(crate) fn json_whole_file(&self) -> bool {
        !self.is_large() && self.text.byte_len(0, self.text.end_pos()) <= EDIT_LIMIT
    }

    /// 将词法分析推进到第 `line` 行。运行时语言仍在编译、高亮暂不可用时返回 `false`。
    pub fn prepare_highlight(&mut self, line: usize) -> bool {
        self.highlighter.prepare(&self.text, line)
    }

    /// 分析绘制范围内可以从文档开头精确推算的行，返回值同 [`Self::prepare_highlight`]。
    pub fn prepare_highlight_range(&mut self, range: Range<usize>) -> bool {
        self.highlighter.prepare_exact_range(&self.text, range)
    }

    /// 按需分析第 `line` 行，将行内着色范围写入 `out`。
    pub fn highlight_tokens(&mut self, line: usize, out: &mut Vec<Token>) {
        self.highlighter.tokens(&self.text, line, out);
    }

    /// 将已分析的行内着色范围写入 `out`，尚未分析时返回 `false`。
    pub fn known_highlight_tokens(&self, line: usize, out: &mut Vec<Token>) -> bool {
        self.highlighter.known_tokens(line, out)
    }

    /// 返回编辑区显示 `rows` 各行时固定在顶部的块（粘滞滚动，从外层到内层，最多 `max` 个），
    /// 以及高亮是否已推算到位。
    ///
    /// `rows` 是编辑区从上到下显示的行号（从 0 起）；`partial` 表示滚动停在某一行的中间。
    /// 第二个返回值为 `false` 时，高亮尚不可用（例如运行时语言仍在编译），字符串中的行可能被当作
    /// 代码，需要在下一帧重新计算。
    pub fn sticky_scopes(
        &mut self,
        rows: &[usize],
        partial: bool,
        max: usize,
        tab_width: usize,
    ) -> (Vec<Scope>, bool) {
        // 判断块是否在字符串中，需要 `rows` 及其下方 `SCAN_DOWN` 行（查找块末尾的范围）的高亮状态，
        // 因此先把高亮推算到那里；编辑区绘制时只推算到第一行。高亮尚不可用时 `settled` 为
        // `false`，下一帧重新计算。
        let last = rows.last().copied().unwrap_or(0) + scopes::SCAN_DOWN;
        let settled = self.prepare_highlight(last);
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
        // 高亮尚未推算到位时，字符串中的行可能被当作代码，本次结果不缓存到下一帧。
        if !settled {
            self.sticky_memo.discard();
        }
        (found, settled)
    }

    /// 返回包含第 `line` 行的块的层数，即粘滞滚动时顶部需要固定的行数。
    pub fn scope_depth(&mut self, line: usize, tab_width: usize) -> usize {
        let settled = self.prepare_highlight(line);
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

    /// 返回位置 `from` 到 `to` 之间的文本（字符偏移），用于复制；
    /// 超过 [`COPY_LIMIT`] 字节时返回 `None`。
    pub fn text_range(&self, from: usize, to: usize) -> Option<String> {
        self.text.text_range(from, to, COPY_LIMIT)
    }

    /// 标签上显示的名字：输出标签用 `title`，否则用文件名；未命名文档有 `untitled_name` 时优先
    /// 使用它，否则提取正文首个有效行作为标题，无有效内容时回退为 `untitled`。
    pub fn name(&self) -> Cow<'_, str> {
        if let Some(title) = &self.title {
            return Cow::Borrowed(title);
        }
        if let Some(name) = self.path.as_deref().and_then(Path::file_name) {
            return name.to_string_lossy();
        }
        if let Some(name) = &self.untitled_name {
            return Cow::Borrowed(name);
        }
        match self.text.untitled_title() {
            Some(title) => Cow::Owned(title),
            None => Cow::Borrowed("untitled"),
        }
    }

    /// 是否有未保存的修改。
    pub fn is_dirty(&self) -> bool {
        self.history.is_dirty()
            && !(self.path.is_none() && self.empty_origin && self.text.end_pos() == 0)
    }

    /// 最近一次读写时磁盘文件的修改时间。
    pub fn disk_mtime(&self) -> Option<Stamp> {
        self.disk_mtime
    }

    /// 恢复备份中上次未保存的内容，返回备份写入后磁盘文件是否被外部修改；无法恢复时返回 `None`。
    ///
    /// 调用前文档应已按磁盘上当前的内容打开。恢复时把内容替换为 `text`，记为一次修改，⌘Z 可回到
    /// 磁盘上的内容。`mtime` 与当前修改时间不同且恢复后有未保存的修改时，说明备份之后文件被其他
    /// 程序修改过，此时标记为冲突并返回 `Some(true)`；`conflict` 表示备份时已处于冲突中。只读或
    /// 大文件时不做改动并返回 `None`。
    pub fn restore_unsaved(
        &mut self,
        text: &str,
        mtime: Option<Stamp>,
        selection: Selection,
        conflict: bool,
    ) -> Option<bool> {
        let Content::Rope(rope) = &self.text else {
            return None;
        };
        if !self.text_editable() {
            return None;
        }

        let old = rope.to_string();
        if old != text {
            let changes = diff::line_changes(&old, text);
            let before = self.selection;
            // 只看预览期间文档暂时只读，替换内容时临时解除。
            let readonly = std::mem::replace(&mut self.readonly, false);
            self.apply_unlocked(Transaction::new(changes, before, before, EditKind::Other));
            self.readonly = readonly;
        }
        self.selection = selection.clamped(self.text.end_pos());

        let changed = conflict || (self.disk_mtime.is_some() && mtime != self.disk_mtime);
        if changed && self.is_dirty() {
            self.conflict = true;
        }
        Some(changed && self.is_dirty())
    }

    /// 恢复没有磁盘基线的备份内容（未命名文档或磁盘文件已删除的文档），返回是否冲突。
    ///
    /// 直接将 `text` 设为当前内容并保持撤销栈为空，撤销不会清空恢复出的内容，同时标记为未保存，
    /// 直到用户手动保存（或清空未命名文档）。`conflict` 表示备份时已处于冲突中，恢复后有未保存的
    /// 修改时标记为冲突并返回 `Some(true)`。只读或大文件时不做改动并返回 `None`。
    pub fn restore_draft(
        &mut self,
        text: &str,
        selection: Selection,
        conflict: bool,
    ) -> Option<bool> {
        if self.readonly || self.is_large() {
            return None;
        }

        let rope = Rope::from_str(text);
        let line_ending = LineEnding::detect(&rope);
        self.replace_text(Content::Rope(rope), line_ending);
        self.history.clear();
        self.forget_replaced();
        if !text.is_empty() || self.path.is_some() {
            self.history.mark_unsaved();
        }
        self.selection = selection.clamped(self.text.end_pos());
        self.goal_cell = None;
        self.after_change(0);
        let conflict = conflict && self.is_dirty();
        if conflict {
            self.conflict = true;
        }
        Some(conflict)
    }

    /// 应用一个事务并记入撤销栈。
    ///
    /// 只读文档忽略。
    pub fn apply(&mut self, transaction: Transaction) {
        self.apply_as(transaction, false);
    }

    /// 应用一个事务，并入撤销栈顶的撤销单元（见 `History::amend`）。
    ///
    /// 只读文档忽略。
    pub fn amend(&mut self, transaction: Transaction) {
        self.apply_as(transaction, true);
    }

    /// [`Document::apply`] 与 [`Document::amend`] 的实现。
    fn apply_as(&mut self, transaction: Transaction, amend: bool) {
        if self.readonly || self.locked || self.all_locked {
            return;
        }
        let transaction = self.leave_provisional_for(transaction);

        let measured = self.measure_change(&transaction.changes, false);

        transaction.apply(&mut Tracked {
            text: &mut self.text,
            folds: &mut self.folds,
            bookmarks: &mut self.bookmarks,
            whole: &mut self.whole,
            marks: &mut self.marks,
            parked: &mut self.parked,
            lsp: &mut self.lsp,
            inlays: &mut self.inlays,
            run: &mut self.run,
            snippet: &mut self.snippet_edits,
            hold: false,
        });
        self.selection = transaction.after.clamped(self.text.end_pos());
        let extra = transaction.extra_after.clone();

        if !transaction.changes.is_empty() {
            let first = transaction.first_offset();
            if amend {
                self.history.amend(transaction);
            } else {
                self.history.push(transaction);
            }
            self.forget_replaced();
            self.changed(first, measured);
        }
        // 事务不含其余选区时，文本改动后其余选区随版本号变化自动失效；含其余选区时按事务恢复。
        if !extra.is_empty() {
            self.restore_extra(extra);
        }
    }

    /// 处理文本变化的后续工作：让变化所在行起的高亮失效，递增 `revision`，刷新折叠。
    ///
    /// `first_offset` 是第一处变化的位置（字符偏移）。
    pub(crate) fn after_change(&mut self, first_offset: usize) {
        let line = self.text.line_of(first_offset);
        self.highlighter.invalidate_from(line);
        self.finish_change(first_offset, line, None);
    }

    fn finish_change(
        &mut self,
        first_offset: usize,
        line: usize,
        inserted: Option<std::ops::Range<usize>>,
    ) {
        self.plugin_changed();
        self.sticky_memo.edited(self.revision, line);
        self.revision += 1;
        self.note_edit(line, first_offset);
        self.refresh_folds();
        self.follow_ghost(inserted);
        // 正在预览的 SVG 内容变化（例如文件被外部修改后重新读取）时，按新内容重新绘制。
        if self.picture.is_some() {
            self.picture = Some(PictureState::Loading);
        }
    }
}

/// 从文件开头起精确分析到第 `line` 行，不能精确分析时返回 `false`。
///
/// 一次分析的字节数有上限，因此每隔若干行推进一次。已分析过的行只检查缓存。
pub(crate) fn prepare_exact_to(
    highlighter: &mut Highlighter,
    text: &impl Lines,
    line: usize,
) -> bool {
    (0..line).step_by(64).chain([line]).all(|line| {
        highlighter.prepare(text, line);
        let context = highlighter.token_context(line);
        context.is_some_and(TokenContext::is_exact)
    })
}

/// 行首是否处于跨行结构中。
pub(crate) fn starts_quoted(highlighter: &mut Highlighter, text: &impl Lines, line: usize) -> bool {
    if highlighter.known_quoted(line).is_none() {
        highlighter.prepare(text, line);
    }
    highlighter.known_quoted(line).unwrap_or(false)
}
