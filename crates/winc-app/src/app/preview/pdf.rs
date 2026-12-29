//! PDF 预览的状态：渲染线程、各页大小、渲染好的页和滚动位置。
//!
//! 每个正在显示的 PDF 有一个渲染线程：文档在该线程中打开，一次渲染一页。绘制时只请求视口内和视口
//! 附近的页（`App::request_pdf_pages`），离视口中线近的先渲染：不再需要的页从缓存中移除，排队但已不
//! 需要的请求跳过。切换标签或文件被修改时结束线程。缩略图栏中的页同样按需渲染，排在正文的页之后。
//!
//! 各文件的阅读位置（[`Place`]）在切换标签、关闭标签后保留，并记入 `State::places`，再次打开时回到
//! 原处。

use crate::app::ScrollTarget;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, mpsc};

use cpui_render::Rect;
use winc_editor::{DocumentId, Unsupported};
use winc_preview::image::Pixels;
use winc_preview::pdf::{Document, OutlineItem, PageSize};
use winit::keyboard::{Key, NamedKey};

use crate::app::animation::{Clock, PDF_MOTION};
use crate::app::{App, UserEvent};

mod tools;

/// 方向键每次滚动的距离（逻辑像素）：约为正文三行的高度。
const ARROW_STEP: f32 = 48.0;

/// 页面列四周的留白（逻辑像素），与 Markdown 预览的留白相同。
const PAD: f32 = 32.0;
/// 相邻两页之间的间距（逻辑像素），为页面列留白 [`PAD`] 的一半。
pub(crate) const GAP: f32 = 16.0;
/// 缩放倍数为 1 时页面的最大显示宽度（逻辑像素）：A4 页在该宽度下放大约 1.45 倍，10.5 磅的
/// 正文约为 15 逻辑像素，便于阅读；更宽的编辑区不再放大。
pub(crate) const MAX_PAGE_WIDTH: f32 = 860.0;
/// 可选的缩放倍数，1 为适应宽度。
const ZOOMS: [f32; 7] = [0.5, 0.67, 0.8, 1.0, 1.25, 1.5, 2.0];
/// 最小和最大的缩放倍数。
pub(crate) const ZOOM_RANGE: (f32, f32) = (0.5, 2.0);
/// 一页位图的像素数上限（约 68 MB）：放大后超过它的倍数不可选。
///
/// 取 2 倍屏上最宽的 A4 页放大到 2 倍时的大小（3440 × 4866）。
const MAX_PAGE_PIXELS: f64 = 17_000_000.0;
/// 触控板捏合累计到该比例时缩放一档；PDF 预览与图片预览共用。
pub(in crate::app::preview) const PINCH_STEP: f32 = 0.2;

/// 深色主题重着色用的（底色 RGB，前景色 RGB）。
type DarkTheme = ([u8; 3], [u8; 3]);

/// 将颜色转为 8 位 RGB，用于在深色主题下重着色 PDF 页面。
fn theme_rgb(color: cpui_render::Color) -> [u8; 3] {
    let ch = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    [ch(color.r), ch(color.g), ch(color.b)]
}

/// 在后台渲染线程上按保持色相的亮度反转原地重着色 PDF 页面位图到深色主题的 `bg..fg`。
///
/// 每个像素保留 HSL 色相与饱和度并反转亮度（`L' = 1 - L`，各通道偏移 `255 - max - min`），
/// 再线性映射到 `bg..fg`，使白纸贴合编辑器底色、黑字贴合正文前景色，彩色内容保持原有色相。
fn recolor_dark_in_place(pixels: &mut Pixels, bg: [u8; 3], fg: [u8; 3]) {
    let map = |c: i32, lo: u8, hi: u8| -> u8 {
        let (lo, hi) = (i32::from(lo), i32::from(hi));
        (lo + ((hi - lo) * c + 127) / 255).clamp(0, 255) as u8
    };
    for px in pixels.rgba.as_chunks_mut::<4>().0 {
        let (r, g, b) = (i32::from(px[0]), i32::from(px[1]), i32::from(px[2]));
        let hi = r.max(g).max(b);
        let lo = r.min(g).min(b);
        let delta = 255 - hi - lo;
        px[0] = map(r + delta, bg[0], fg[0]);
        px[1] = map(g + delta, bg[1], fg[1]);
        px[2] = map(b + delta, bg[2], fg[2]);
    }
}

/// 各页在内容中的位置（逻辑像素，相对内容左上角），以及内容的宽度和高度。
///
/// 页面都按最宽的一页缩放到同一比例：倍数 `zoom` 为 1 时最宽的页适应宽度 `width`，不超过
/// [`MAX_PAGE_WIDTH`]。放大后比 `width` 宽的页可以横向滚动。
pub(crate) fn page_rects(pages: &[PageSize], width: f32, zoom: f32) -> (Vec<Rect>, f32, f32) {
    let widest = pages.iter().map(|p| p.width).fold(0.0, f64::max).max(1.0);
    let shown = (width - PAD * 2.0).clamp(1.0, MAX_PAGE_WIDTH) * zoom;
    let content = width.max(shown + PAD * 2.0);
    let scale = f64::from(shown) / widest;
    let mut y = PAD;
    let rects = pages
        .iter()
        .map(|page| {
            let (w, h) = ((page.width * scale) as f32, (page.height * scale) as f32);
            let rect = Rect::new((content - w) / 2.0, y, w, h);
            y += h + GAP;
            rect
        })
        .collect();
    (rects, content, y - GAP + PAD)
}

/// 阅读位置：视口顶边所在的页（页号从 0 起），以及视口顶边到该页顶边的距离与页高之比。
///
/// 按页内比例记录，窗口宽度或缩放倍数改变后仍对应同一处内容。视口顶边位于第一页上方的留白
/// 内时比例小于 0，位于两页之间的间距内时比例大于 1。
pub(crate) type Place = (usize, f32);

/// 返回滚动位置 `scroll` 在各页位置 `rects` 下对应的阅读位置；没有页时返回 `None`。
fn place_at(rects: &[Rect], scroll: f32) -> Option<Place> {
    let page = rects.partition_point(|r| r.y <= scroll).saturating_sub(1);
    let rect = rects.get(page)?;
    Some((page, (scroll - rect.y) / rect.h.max(1.0)))
}

/// 阅读位置 `place` 是否位于文档开头：此时与未记录位置相同，不必保存。
fn at_start((page, at): Place) -> bool {
    page == 0 && at <= 0.0
}

/// 分页渲染的文档：PDF 或 PPTX 演示文稿，共用渲染线程、缩略图栏与缩放浏览。
enum PagedDocument {
    Pdf(Document),
    Pptx(Box<winc_preview::pptx::Deck>),
}

impl PagedDocument {
    fn pages(&self) -> &[PageSize] {
        match self {
            PagedDocument::Pdf(doc) => doc.pages(),
            PagedDocument::Pptx(deck) => deck.pages(),
        }
    }

    fn render(&self, index: usize, width: u32, height: u32) -> Result<Pixels, String> {
        match self {
            PagedDocument::Pdf(doc) => doc.render(index, width, height),
            PagedDocument::Pptx(deck) => deck.render(index, width, height),
        }
    }
}

/// 在渲染线程上打开 PDF 或 PPTX 文件 `path`，目录读出后传入 `outline`。
///
/// 远端主机上的文件只读一次（[`winc_preview::pdf::read`]），文档和目录共用；读取失败时目录为空。
/// Windows 上本机的文件同样读进内存再打开：按路径打开时系统占用文件，预览期间 LaTeX、Typst
/// 无法重新生成它。读不进内存（超过大小上限等）时仍按路径打开，打不开的原因由系统给出。
fn open_document(
    path: &Path,
    is_pptx: bool,
    glyphs: Arc<dyn winc_preview::svg::Glyphs>,
    outline: impl FnOnce(Vec<OutlineItem>) + Send + 'static,
) -> Result<PagedDocument, String> {
    if is_pptx {
        let deck = winc_preview::pptx::Deck::open(path, glyphs)?;
        outline(deck.outline());
        return Ok(PagedDocument::Pptx(Box::new(deck)));
    }
    let spawn = |task: Box<dyn FnOnce() + Send>| {
        let _ = (std::thread::Builder::new())
            .name("winc-pdf-outline".to_owned())
            .spawn(task);
    };
    let remote = winc_backend::is_remote(path);
    if remote || cfg!(windows) {
        match winc_preview::pdf::read(path) {
            Ok(bytes) => {
                // 转为 `Arc<[u8]>` 会复制一份。
                let bytes = Arc::new(bytes);
                let shared = Arc::clone(&bytes);
                spawn(Box::new(move || {
                    outline(winc_preview::pdf::outline(&shared))
                }));
                return Document::from_bytes(&bytes).map(PagedDocument::Pdf);
            }
            Err(reason) if remote => {
                outline(Vec::new());
                return Err(reason);
            }
            Err(_) => {}
        }
    }
    let file = path.to_owned();
    spawn(Box::new(move || {
        outline(winc_preview::pdf::read_outline(&file))
    }));
    Document::open(path).map(PagedDocument::Pdf)
}

/// 右下角工具栏上的按钮。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PdfTool {
    /// 显示或隐藏缩略图栏。
    Thumbnails,
    /// 缩小一档。
    ZoomOut,
    /// 当前倍数，点击后还原为适应宽度。
    ZoomReset,
    /// 放大一档。
    ZoomIn,
    /// 在深色主题下切换页面是否按深色重着色（关闭时保持白底原色）。
    Colors,
}

/// 缩放的过渡：从倍数 `from` 到 [`PdfPreview::zoom`]，期间第 `page` 页内相对位置 `at` 处
/// 保持在正文区域内的 `anchor`（逻辑像素，相对正文区域左上角）。
#[derive(Debug, Clone, Copy)]
pub(crate) struct ZoomMotion {
    pub(crate) from: f32,
    pub(crate) clock: Clock,
    pub(crate) page: usize,
    pub(crate) at: (f32, f32),
    pub(crate) anchor: (f32, f32),
}

/// 渲染线程的请求：页号（从 0 起）、位图大小（物理像素）、是否为缩略图及深色主题色。
struct Request {
    page: usize,
    width: u32,
    height: u32,
    thumb: bool,
    dark: Option<DarkTheme>,
}

/// 从排队的请求 `pending` 中取出最先要渲染的一个：在 `wanted`（当前需要的（页号，位图宽度）及其
/// 次序）中次序最小的。已不需要的请求一并移除，与取出的请求相同的重复请求也移除。
fn take_next(
    pending: &mut VecDeque<Request>,
    wanted: &HashMap<(usize, u32), usize>,
) -> Option<Request> {
    let rank = |r: &Request| wanted.get(&(r.page, r.width)).copied();
    pending.retain(|r| rank(r).is_some());
    let at = (0..pending.len()).min_by_key(|&i| rank(&pending[i]))?;
    let next = pending.remove(at)?;
    pending.retain(|r| {
        (r.page, r.width, r.thumb, r.dark) != (next.page, next.width, next.thumb, next.dark)
    });
    Some(next)
}

/// 渲染线程送回的结果，带有打开时的序号：序号与当前序号不同时说明文档已经更换，结果丢弃。
enum Done {
    /// 打开的结果：各页大小，或失败的原因。
    Opened(u64, Result<Vec<PageSize>, String>),
    /// 渲染完的一页：页号、请求的位图宽度、是否为缩略图、深色主题色，以及位图或失败的原因。
    Rendered(
        u64,
        usize,
        u32,
        bool,
        Option<DarkTheme>,
        Result<Arc<Pixels>, String>,
    ),
    /// 读出的目录（书签）；没有目录、读不出来时为空。
    Outline(u64, Vec<OutlineItem>),
}

/// 当前标签的 PDF 预览。
pub(crate) struct PdfPreview {
    /// 上一帧绘制的区域（窗口坐标）；不显示时为空矩形。
    pub area: Rect,
    /// 上一帧显示的（当前页，总页数），当前页从 0 起；不显示时为 `None`。
    pub page: Option<(usize, usize)>,
    /// 预览的文档及其版本号（`revision`）；文档或版本改变时重新打开。
    doc: Option<(DocumentId, u64)>,
    /// 预览的文档的路径；没有文档时为 `None`。
    path: Option<PathBuf>,
    /// 当前文档在上一帧的阅读位置；尚未排版时为 `None`。
    place: Option<Place>,
    /// 打开文档后待恢复的阅读位置，首次排版时生效。
    restore: Option<Place>,
    /// 本次运行中预览过的各文件的阅读位置，不含当前文档；切换标签或关闭标签时记入。
    places: HashMap<PathBuf, Place>,
    /// 当前打开的序号，每次重新打开加一，用来丢弃旧线程送回的结果。
    generation: u64,
    /// 向渲染线程发请求；丢弃时线程结束，文档随之关闭。
    requests: Option<mpsc::Sender<Request>>,
    /// 当前需要的（页号，位图宽度）及其次序（从 0 起，越小越先渲染）：渲染线程每次取次序最小的
    /// 请求，不在其中的请求跳过（见 [`take_next`]）。每帧绘制时更新。
    wanted: Arc<Mutex<HashMap<(usize, u32), usize>>>,
    /// 已发给渲染线程、尚未送回的（页号，位图宽度）。
    requested: HashSet<(usize, u32)>,
    sender: mpsc::Sender<Done>,
    receiver: mpsc::Receiver<Done>,
    /// 打开的结果：各页大小（点），或失败的原因；尚未打开完时为 `None`。
    pub pages: Option<Result<Arc<[PageSize]>, String>>,
    /// 目录（书签），在侧栏的大纲里列出；尚未读完时为 `None`，读完没有目录时为空。
    pub outline: Option<Arc<[OutlineItem]>>,
    /// 渲染好的页：页号到位图，只保留当前需要的页。
    pub rendered: HashMap<usize, Arc<Pixels>>,
    /// 同一文档重新打开前的页和缩略图：（页号，是否为缩略图）到位图，新的渲染好之前先显示。
    pub previous: HashMap<(usize, bool), Arc<Pixels>>,
    /// 同一文档是否正在重新打开：期间继续显示原来的页，不发渲染请求。
    pub(super) reopening: bool,
    /// 当前渲染所用的深色主题色（背景、前景）；浅色主题时为 `None`。
    dark_theme: Option<DarkTheme>,
    /// 渲染失败的（页号，位图宽度）和原因：在页面上显示原因，不再重复请求；位图宽度改变（窗口
    /// 缩放）或重新打开文档时重试。
    pub failed: HashMap<(usize, u32), String>,
    /// 滚动位置（逻辑像素，内容顶部到视口顶部的距离）。
    pub scroll: f32,
    /// 上一帧排出的内容总高度（逻辑像素），滚动时按它限制范围。
    pub height: f32,
    /// 缩放倍数（见 `ZOOMS`）；换文档时保留，重启后恢复为 1。
    pub zoom: f32,
    /// 横向滚动位置和上一帧排出的内容宽度（逻辑像素）；页面比区域宽时可以横向滚动。
    pub scroll_x: f32,
    pub width: f32,
    /// 触控板捏合累计的缩放比例，见 `PINCH_STEP`。
    pinch: f32,
    /// 进行中的缩放过渡。
    pub(crate) zoom_motion: Option<ZoomMotion>,
    /// 缩略图栏正在滑入（真）或滑出，及其时钟。
    pub(crate) strip_motion: Option<(bool, Clock)>,
    /// 上一帧缩略图栏的区域（窗口坐标）；不显示时为空矩形。
    pub strip: Rect,
    /// 渲染好的缩略图：页号到位图，只保留缩略图栏当前需要的页。
    pub thumbs: HashMap<usize, Arc<Pixels>>,
    /// 缩略图栏的滚动位置和内容总高度（逻辑像素）。
    pub strip_scroll: f32,
    pub strip_height: f32,
    /// 上一帧的当前页（视口中线所在的页）；改变时缩略图栏滚动到该页。
    pub current: usize,
    /// 右下角工具栏的显示状态。
    pub(crate) tools: tools::Tools,
    /// LaTeX 分栏上一次对齐时的（文档、PDF 的序号、左侧的滚动位置）。换文档时保留。
    pub(super) synced: Option<(DocumentId, u64, u64)>,
    /// 右上角 LaTeX 编译状态的宽度（逻辑像素），没有显示时为 `None`。换文档时保留。
    pub(super) status_width: Option<f32>,
    /// 编译状态换了文字后宽度的过渡：（起始宽度、目标宽度、时钟）。
    pub(crate) status_motion: Option<(f32, f32, Clock)>,
}

impl Default for PdfPreview {
    fn default() -> Self {
        let (sender, receiver) = mpsc::channel();
        PdfPreview {
            doc: None,
            path: None,
            place: None,
            restore: None,
            places: HashMap::new(),
            generation: 0,
            requests: None,
            wanted: Arc::default(),
            requested: HashSet::new(),
            sender,
            receiver,
            pages: None,
            outline: None,
            rendered: HashMap::new(),
            previous: HashMap::new(),
            reopening: false,
            dark_theme: None,
            failed: HashMap::new(),
            scroll: 0.0,
            area: Rect::default(),
            page: None,
            height: 0.0,
            zoom: 1.0,
            scroll_x: 0.0,
            width: 0.0,
            pinch: 0.0,
            zoom_motion: None,
            strip_motion: None,
            strip: Rect::default(),
            thumbs: HashMap::new(),
            strip_scroll: 0.0,
            strip_height: 0.0,
            current: 0,
            tools: tools::Tools::default(),
            synced: None,
            status_width: None,
            status_motion: None,
        }
    }
}

impl Drop for PdfPreview {
    fn drop(&mut self) {
        // 不等渲染线程：它可能正在读远端的大文件，而窗格在界面线程上关闭。请求通道随之关闭，
        // 清空需要的页后，线程读完或画完手上的一页即结束。
        self.wanted
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }
}

impl PdfPreview {
    /// 正在预览的文件和它此刻的阅读位置。
    pub(super) fn current_place(&self) -> Option<(&PathBuf, &Place)> {
        self.path.as_ref().zip(self.place.as_ref())
    }

    /// 和 `other` 交换各文件的阅读位置。
    pub(super) fn trade_places(&mut self, other: &mut PdfPreview) {
        std::mem::swap(&mut self.places, &mut other.places);
    }

    /// 同步深色主题重着色所用的背景色和前景色；主题变化时清空已缓存位图，由渲染线程在后台重新着色。
    pub(crate) fn sync_dark_theme(
        &mut self,
        theme: Option<(cpui_render::Color, cpui_render::Color)>,
    ) {
        let theme = theme.map(|(bg, fg)| (theme_rgb(bg), theme_rgb(fg)));
        if self.dark_theme != theme {
            self.dark_theme = theme;
            self.rendered.clear();
            self.previous.clear();
            self.thumbs.clear();
            self.requested.clear();
        }
    }

    /// 是否有可释放的已渲染正文页或缩略图位图。
    pub(crate) fn has_reclaimable_bitmaps(&self) -> bool {
        !self.rendered.is_empty() || !self.thumbs.is_empty() || !self.previous.is_empty()
    }

    /// 释放已渲染的正文页与缩略图位图，保留已打开的文档、目录与阅读位置；再次绘制时按视口重绘。
    pub(crate) fn release_bitmaps(&mut self) {
        self.rendered.clear();
        self.previous.clear();
        self.thumbs.clear();
        self.requested.clear();
        self.wanted
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }

    /// 结束渲染线程，释放各页的位图，回到没有文档的状态；当前文档的阅读位置记入 `places`。
    fn reset(&mut self) {
        if let (Some(path), Some(place)) = (self.path.take(), self.place.take()) {
            self.places.insert(path, place);
        }
        self.restore = None;
        self.doc = None;
        self.requests = None;
        self.generation += 1;
        self.requested.clear();
        if let Ok(mut wanted) = self.wanted.lock() {
            wanted.clear();
        }
        self.pages = None;
        self.outline = None;
        self.rendered.clear();
        self.previous.clear();
        self.reopening = false;
        self.failed.clear();
        self.scroll = 0.0;
        self.height = 0.0;
        self.scroll_x = 0.0;
        self.pinch = 0.0;
        self.zoom_motion = None;
        self.thumbs.clear();
        self.strip_scroll = 0.0;
        self.strip_height = 0.0;
        self.current = 0;
        self.tools = tools::Tools::default();
    }

    /// 同一文档的内容已改变，准备重新打开：结束渲染线程，已显示的页、目录和滚动位置保留到
    /// 新的内容打开。
    fn reopen(&mut self) {
        self.requests = None;
        self.generation += 1;
        self.requested.clear();
        (self.wanted.lock())
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        self.failed.clear();
        if matches!(self.pages, Some(Err(_))) {
            self.pages = None;
        }
        self.reopening = true;
    }

    /// 收下打开的结果。重新打开时原来的位图留到新的渲染好，下次排版时回到原来的阅读位置。
    fn opened(&mut self, pages: Result<Arc<[PageSize]>, String>) {
        if std::mem::take(&mut self.reopening) {
            let pages = self.rendered.drain().map(|(page, px)| ((page, false), px));
            self.previous.extend(pages);
            let thumbs = self.thumbs.drain().map(|(page, px)| ((page, true), px));
            self.previous.extend(thumbs);
            self.restore = self.restore.or(self.place);
            self.height = 0.0;
        }
        if pages.is_err() {
            self.requests = None;
            self.previous.clear();
        }
        self.pages = Some(pages);
    }

    /// 文件 `path` 的目录：正在预览的就是它、并且已经读完时才有。
    pub(crate) fn outline_of(&self, path: Option<&Path>) -> Option<Arc<[OutlineItem]>> {
        (self.path.as_deref() == path)
            .then(|| self.outline.clone())
            .flatten()
    }

    fn current_rects(&self) -> Option<Vec<Rect>> {
        let Some(Ok(pages)) = self.pages.as_ref() else {
            return None;
        };
        Some(page_rects(pages, self.body().w, self.zoom).0)
    }

    /// 滚动到第 `page` 页（从 0 起）内比例 `top` 处，上方留出页间距。
    ///
    /// 尚未完成本次排版（`height == 0`）时暂存为待恢复位置，待 `lay_out` 算出总高度后再定位，
    /// 避免在 `max_scroll() == 0` 时被截断回第一页。
    pub(crate) fn scroll_to_place(&mut self, page: usize, top: f32) -> bool {
        if self.height > 0.0 {
            let Some(rect) = self
                .current_rects()
                .and_then(|rects| rects.get(page).copied())
            else {
                return false;
            };
            self.scroll = (rect.y + top * rect.h - GAP).clamp(0.0, self.max_scroll());
            return true;
        }
        let Some(Ok(pages)) = self.pages.as_ref() else {
            return false;
        };
        if page >= pages.len() {
            return false;
        }
        self.restore = Some((page, top));
        true
    }

    /// 窗口坐标 (`x`, `y`) 落在哪一页（从 0 起）的哪里（横、纵占页宽、页高的比例）。
    pub(crate) fn page_at(&self, x: f32, y: f32) -> Option<(usize, f32, f32)> {
        let body = self.body();
        let (cx, cy) = (x - body.x + self.scroll_x, y - body.y + self.scroll);
        let rects = self.current_rects()?;
        let (page, rect) = (rects.iter().enumerate()).find(|(_, r)| r.contains(cx, cy))?;
        Some((page, (cx - rect.x) / rect.w, (cy - rect.y) / rect.h))
    }

    /// 最大滚动位置（逻辑像素）。
    pub(crate) fn max_scroll(&self) -> f32 {
        (self.height - self.area.h).max(0.0)
    }

    /// 正文所在的区域：预览区域去掉缩略图栏。
    fn body(&self) -> Rect {
        let (area, left) = (self.area, self.strip.w);
        Rect::new(area.x + left, area.y, area.w - left, area.h)
    }

    /// 排出各页在倍数 `zoom` 下的位置，记下内容的宽度和高度，并限制滚动范围；`width` 为正文
    /// 区域的宽度。返回各页的位置，以及最终倍数与本帧倍数之比（过渡期间不为 1）。
    ///
    /// 缩放过渡期间倍数逐帧变化，锚点处的内容保持不动。打开文档后首次排版时滚动到待恢复的
    /// 阅读位置；每次排版后记下当前的阅读位置。绘制时调用。
    pub(crate) fn lay_out(&mut self, pages: &[PageSize], width: f32) -> (Vec<Rect>, f32) {
        let motion = self.zoom_motion;
        let zoom = motion.map_or(self.zoom, |m| m.clock.between(m.from, self.zoom));
        let (rects, content, height) = page_rects(pages, width, zoom);
        (self.width, self.height) = (content, height);
        // 记录的页号超出页数（文件已被替换）时不恢复。
        if let Some((page, at)) = self.restore.take()
            && let Some(rect) = rects.get(page)
        {
            self.scroll = rect.y + at * rect.h;
        }
        if let Some(m) = motion {
            self.hold(&rects, m.page, m.at, m.anchor);
        }
        self.scroll = self.scroll.clamp(0.0, self.max_scroll());
        self.scroll_x = self.scroll_x.clamp(0.0, (content - width).max(0.0));
        self.place = place_at(&rects, self.scroll);
        (rects, self.zoom / zoom)
    }

    /// 滚动到第 `page` 页内相对位置 `at` 处位于 `anchor`（相对正文区域左上角）的位置。
    fn hold(&mut self, rects: &[Rect], page: usize, at: (f32, f32), anchor: (f32, f32)) {
        if let Some(page) = rects.get(page) {
            self.scroll = page.y + at.1 * page.h - anchor.1;
            self.scroll_x = page.x + at.0 * page.w - anchor.0;
        }
    }

    /// 是否还在等渲染线程的结果（测试中等待用）。
    #[cfg(all(test, any(target_os = "macos", windows)))]
    pub(crate) fn is_busy(&self) -> bool {
        self.requests.is_some()
            && (self.reopening || self.pages.is_none() || !self.requested.is_empty())
    }
}

impl App {
    /// 当前标签是可以预览的 PDF 时，按需要打开渲染线程；不再显示 PDF 时结束线程、释放位图。
    ///
    /// 每次绘制前调用。
    pub(crate) fn advance_pdf(&mut self) {
        // 打开的 PDF/PPTX 文件按文档的版本，LaTeX 编译出的 PDF 按编译的序号重新打开。
        let active = self
            .editor
            .active()
            .filter(|d| {
                d.unsupported
                    .as_ref()
                    .is_some_and(Unsupported::reads_as_pages)
            })
            .map(|d| {
                (
                    d.id,
                    d.revision,
                    d.path.clone(),
                    d.unsupported == Some(Unsupported::Pptx),
                )
            })
            .or_else(|| {
                (self.latex_pdf()).map(|(id, path, serial)| (id, serial, Some(path), false))
            });
        let pdf = &mut self.preview.pdf;
        let Some((id, revision, Some(path), is_pptx)) = active else {
            if pdf.doc.is_some() {
                pdf.reset();
            }
            return;
        };
        if pdf.doc == Some((id, revision)) {
            return;
        }
        // 同一文档的版本改变（磁盘上的文件被修改）时保留显示的内容和滚动位置。换文档时回到该
        // 文件上次的阅读位置，本次运行中没有预览过的文件取上次记下的位置。
        let same = pdf.doc.map(|(d, _)| d) == Some(id);
        if same && pdf.path.as_ref() == Some(&path) {
            pdf.reopen();
            pdf.doc = Some((id, revision));
        } else {
            let scroll = same.then_some(pdf.scroll);
            let saved = match scroll {
                Some(_) => None,
                None => (pdf.places.get(&path).copied()).or_else(|| self.saved_pdf_place(&path)),
            };
            let pdf = &mut self.preview.pdf;
            pdf.reset();
            pdf.scroll = scroll.unwrap_or(0.0);
            pdf.restore = saved;
            pdf.path = Some(path.clone());
            pdf.doc = Some((id, revision));
            if scroll.is_none() {
                self.reveal_pdf_tools();
            }
        }
        let pdf = &mut self.preview.pdf;
        let (requests, queue) = mpsc::channel::<Request>();
        pdf.requests = Some(requests);
        let (generation, sender, wanted, proxy) = (
            pdf.generation,
            pdf.sender.clone(),
            Arc::clone(&pdf.wanted),
            self.link.proxy.clone(),
        );
        let notify = move || {
            if let Some(proxy) = &proxy {
                let _ = proxy.send_event(UserEvent::ImageReady);
            }
        };
        let (outline_sender, outline_notify) = (pdf.sender.clone(), notify.clone());
        let outline = move |items| {
            if outline_sender
                .send(Done::Outline(generation, items))
                .is_ok()
            {
                outline_notify();
            }
        };
        let glyphs = super::images::system_glyphs();
        // 系统的 PDF 对象只能在打开它的线程上使用：文档在线程里打开，请求通道关闭时线程结束。
        let spawned = std::thread::Builder::new()
            .name("winc-pdf".to_owned())
            .spawn(move || {
                let document = match open_document(&path, is_pptx, glyphs, outline) {
                    Ok(document) => document,
                    Err(reason) => {
                        let _ = sender.send(Done::Opened(generation, Err(reason)));
                        notify();
                        return;
                    }
                };
                let pages = document.pages().to_vec();
                if sender.send(Done::Opened(generation, Ok(pages))).is_err() {
                    return;
                }
                notify();
                let mut pending: VecDeque<Request> = VecDeque::new();
                loop {
                    if pending.is_empty() {
                        match queue.recv() {
                            Ok(request) => pending.push_back(request),
                            Err(_) => return,
                        }
                    }
                    pending.extend(queue.try_iter());
                    let next = {
                        let wanted = wanted.lock().unwrap_or_else(PoisonError::into_inner);
                        take_next(&mut pending, &wanted)
                    };
                    let Some(request) = next else {
                        continue;
                    };
                    let pixels = document
                        .render(request.page, request.width, request.height)
                        .map(|mut pixels| {
                            if let Some((bg, fg)) = request.dark {
                                recolor_dark_in_place(&mut pixels, bg, fg);
                            }
                            Arc::new(pixels)
                        });
                    let (page, width, thumb, dark) =
                        (request.page, request.width, request.thumb, request.dark);
                    let done = Done::Rendered(generation, page, width, thumb, dark, pixels);
                    if sender.send(done).is_err() {
                        return;
                    }
                    notify();
                }
            });
        if spawned.is_err() {
            pdf.opened(Err(winc_i18n::t!("preview-pdf-render-failed").to_owned()));
        }
    }

    /// 返回上次记下的、文件 `path` 的阅读位置。
    fn saved_pdf_place(&self, path: &Path) -> Option<Place> {
        self.state.place_of(path)?.view
    }

    /// 返回本次运行中预览过的各 PDF 文件此刻的阅读位置；位于文档开头的为 `None`，不必记。
    pub(in crate::app) fn pdf_places_now(&self) -> Vec<(PathBuf, Option<Place>)> {
        let pdf = &self.preview.pdf;
        // 其他窗格里正在预览的文件同样记它此刻的位置。
        let others = self.parked_previews().filter_map(|p| p.pdf_place());
        let current = pdf.current_place().into_iter().chain(others);
        let places = pdf.places.iter().chain(current);
        let places: BTreeMap<&PathBuf, Place> = places.map(|(path, at)| (path, *at)).collect();
        (places.into_iter())
            .map(|(path, at)| (path.clone(), Some(at).filter(|at| !at_start(*at))))
            .collect()
    }

    /// 收下渲染线程送回的结果。
    pub(crate) fn poll_pdf(&mut self) {
        let mut changed = false;
        while let Ok(done) = self.preview.pdf.receiver.try_recv() {
            let pdf = &mut self.preview.pdf;
            match done {
                Done::Opened(generation, opened) if generation == pdf.generation => {
                    pdf.opened(opened.map(Arc::from));
                    changed = true;
                }
                Done::Outline(generation, items) if generation == pdf.generation => {
                    pdf.outline = Some(Arc::from(items));
                    self.outline_source_changed();
                    changed = true;
                }
                Done::Rendered(generation, page, width, thumb, dark, pixels)
                    if generation == pdf.generation && dark == pdf.dark_theme =>
                {
                    pdf.requested.remove(&(page, width));
                    pdf.previous.remove(&(page, thumb));
                    match pixels {
                        Ok(pixels) => {
                            pdf.failed.remove(&(page, width));
                            let cache = if thumb {
                                &mut pdf.thumbs
                            } else {
                                &mut pdf.rendered
                            };
                            cache.insert(page, pixels);
                        }
                        Err(reason) => {
                            pdf.failed.insert((page, width), reason);
                        }
                    }
                    changed = true;
                }
                _ => {}
            }
        }
        if changed {
            self.request_redraw();
        }
    }

    /// 这一帧需要的页和缩略图：（页号，位图宽度，位图高度），单位为物理像素，各自按渲染的先后
    /// 排列；缩略图排在全部正文的页之后。
    ///
    /// 不在其中的从缓存中移除，也不再渲染；缺少的交给渲染线程。绘制时调用。
    pub(crate) fn request_pdf_pages(
        &mut self,
        pages: &[(usize, u32, u32)],
        thumbs: &[(usize, u32, u32)],
    ) {
        let pdf = &mut self.preview.pdf;
        if pdf.reopening {
            return;
        }
        let key = |&(page, width, _): &(usize, u32, u32)| (page, width);
        let small: HashSet<(usize, u32)> = thumbs.iter().map(key).collect();
        pdf.thumbs
            .retain(|&page, pixels| small.contains(&(page, pixels.width)));
        // 尺寸不符的旧位图留到新的渲染完成：缩放后先缩放显示旧位图，不出现空白。
        pdf.rendered
            .retain(|page, _| pages.iter().any(|(wanted, ..)| wanted == page));
        pdf.previous.retain(|&(page, thumb), _| {
            let shown = if thumb { thumbs } else { pages };
            shown.iter().any(|&(wanted, ..)| wanted == page)
        });
        let mut ranks: HashMap<(usize, u32), usize> = HashMap::with_capacity(pages.len());
        for (rank, entry) in pages.iter().chain(thumbs).enumerate() {
            ranks.entry(key(entry)).or_insert(rank);
        }
        pdf.requested.retain(|key| ranks.contains_key(key));
        pdf.failed.retain(|key, _| ranks.contains_key(key));
        *pdf.wanted.lock().unwrap_or_else(PoisonError::into_inner) = ranks;
        let Some(requests) = pdf.requests.as_ref() else {
            return;
        };
        let all = (pages.iter().map(|page| (page, false))).chain(thumbs.iter().map(|t| (t, true)));
        for (&(page, width, height), thumb) in all {
            let key = (page, width);
            let cache = if thumb { &pdf.thumbs } else { &pdf.rendered };
            let ready = cache.get(&page).is_some_and(|p| p.width == width);
            // 失败过的页不再请求，否则每一帧都会重新渲染。
            if ready || pdf.requested.contains(&key) || pdf.failed.contains_key(&key) {
                continue;
            }
            if requests
                .send(Request {
                    page,
                    width,
                    height,
                    thumb,
                    dark: pdf.dark_theme,
                })
                .is_ok()
            {
                pdf.requested.insert(key);
            }
        }
    }

    /// 处理 PDF 预览中的按键：上下方向键滚动一小段，`PageUp`、`PageDown`、空格滚动一屏，
    /// `Home`、`End` 到开头、结尾。返回是否处理；当前标签不是 PDF 时返回 `false`。
    pub(in crate::app) fn pdf_key(&mut self, key: &Key) -> bool {
        // 分栏时键盘编辑左侧的源码。
        let whole = (self.editor.active()).is_some_and(|d| {
            d.unsupported
                .as_ref()
                .is_some_and(Unsupported::reads_as_pages)
                || d.preview_mode() == winc_editor::PreviewMode::Preview
        });
        if self.preview.pdf.doc.is_none() || !whole {
            return false;
        }
        // 翻一屏时与上一屏重叠一段，翻页后仍能看到上一屏末尾的内容。
        let page = (self.preview.pdf.area.h - ARROW_STEP * 2.0).max(ARROW_STEP);
        let y = self.preview.pdf.scroll;
        // 方向键逐段滚动，直接到达；翻页和到两端的跳转平滑滚动。
        match key {
            Key::Named(NamedKey::ArrowUp) => self.scroll_pdf(ARROW_STEP),
            Key::Named(NamedKey::ArrowDown) => self.scroll_pdf(-ARROW_STEP),
            Key::Named(NamedKey::PageUp) => self.glide_pane_to(ScrollTarget::Pdf, y - page),
            Key::Named(NamedKey::PageDown | NamedKey::Space) => {
                self.glide_pane_to(ScrollTarget::Pdf, y + page);
            }
            Key::Named(NamedKey::Home) => self.glide_pane_to(ScrollTarget::Pdf, 0.0),
            Key::Named(NamedKey::End) => self.glide_pane_to(ScrollTarget::Pdf, f32::MAX),
            _ => return false,
        }
        self.request_redraw();
        true
    }

    /// 把 PDF 预览滚动 `dy`（逻辑像素，向下滚动为负）。
    pub(crate) fn scroll_pdf(&mut self, dy: f32) {
        self.scroll_pdf_by(0.0, dy);
    }

    /// 把 PDF 预览横向滚动 `dx`、竖直滚动 `dy`（逻辑像素，向右、向下滚动为负）。
    pub(crate) fn scroll_pdf_by(&mut self, dx: f32, dy: f32) {
        let pdf = &mut self.preview.pdf;
        pdf.scroll = (pdf.scroll - dy).clamp(0.0, pdf.max_scroll());
        let across = (pdf.width - pdf.body().w).max(0.0);
        pdf.scroll_x = (pdf.scroll_x - dx).clamp(0.0, across);
        self.request_redraw();
    }

    /// 鼠标是否位于 PDF 的正文上（不含缩略图栏）。
    pub(in crate::app) fn on_pdf_body(&self) -> bool {
        let (x, y) = self.pointer.mouse;
        self.preview.pdf.doc.is_some() && self.preview.pdf.body().contains(x, y)
    }

    /// 把 PDF 放大（`up` 为真）、缩小一档，或还原为适应宽度（`None`），返回当前是否在预览 PDF。
    ///
    /// `anchor`（窗口坐标）处的内容保持在原位，为 `None` 时取正文区域的中心。位图超过
    /// `MAX_PAGE_PIXELS` 的倍数不可选。
    pub(in crate::app) fn zoom_pdf(
        &mut self,
        up: Option<bool>,
        anchor: Option<(f32, f32)>,
    ) -> bool {
        let Some(Ok(pages)) = self.preview.pdf.pages.clone() else {
            return self.preview.pdf.doc.is_some();
        };
        let body = self.preview.pdf.body();
        let scale = self
            .frame
            .renderer
            .as_ref()
            .map_or(1.0, |renderer| renderer.scale());
        let old = self.preview.pdf.zoom;
        let fits = |zoom: &f32| {
            let (rects, ..) = page_rects(&pages, body.w, *zoom);
            let pixels = |r: &Rect| f64::from(r.w * scale) * f64::from(r.h * scale);
            *zoom <= 1.0 || rects.iter().map(pixels).fold(0.0, f64::max) <= MAX_PAGE_PIXELS
        };
        let next = match up {
            Some(true) => ZOOMS.into_iter().find(|zoom| *zoom > old).filter(fits),
            Some(false) => ZOOMS.into_iter().rev().find(|zoom| *zoom < old),
            None => Some(1.0),
        };
        let zoom = next.unwrap_or(old);
        if zoom != old {
            // 记下锚点所在的页和它在页内的相对位置，缩放后（过渡期间逐帧）把同一处放回锚点。
            let (ax, ay) = anchor.unwrap_or((body.x + body.w / 2.0, body.y + body.h / 2.0));
            let anchor = (ax - body.x, ay - body.y);
            let (before, ..) = self.preview.pdf.lay_out(&pages, body.w);
            let (cx, cy) = (
                self.preview.pdf.scroll_x + anchor.0,
                self.preview.pdf.scroll + anchor.1,
            );
            let page = before.iter().rposition(|r| r.y <= cy).unwrap_or(0);
            if let Some(r) = before.get(page) {
                let at = ((cx - r.x) / r.w.max(1.0), (cy - r.y) / r.h.max(1.0));
                let from =
                    (self.preview.pdf.zoom_motion).map_or(old, |m| m.clock.between(m.from, old));
                self.preview.pdf.zoom = zoom;
                // 有过渡时由每帧的排版推进；没有时立即到位。
                self.preview.pdf.zoom_motion = self.clock(PDF_MOTION).map(|clock| ZoomMotion {
                    from,
                    clock,
                    page,
                    at,
                    anchor,
                });
                if self.preview.pdf.zoom_motion.is_none() {
                    let (after, ..) = page_rects(&pages, body.w, zoom);
                    self.preview.pdf.hold(&after, page, at, anchor);
                    self.preview.pdf.lay_out(&pages, body.w);
                }
            }
        }
        let percent = (self.preview.pdf.zoom * 100.0).round().to_string();
        self.flash(winc_i18n::t!("preview-pdf-zoom", zoom = percent));
        self.request_redraw();
        true
    }

    /// 处理触控板捏合 `delta`（放大为正）：鼠标在 PDF 的正文上时，累计满一档缩放一次。
    pub(crate) fn pdf_pinch(&mut self, delta: f32) {
        if !self.on_pdf_body() {
            return;
        }
        self.preview.pdf.pinch += delta;
        if self.preview.pdf.pinch.abs() >= PINCH_STEP {
            let up = self.preview.pdf.pinch > 0.0;
            self.preview.pdf.pinch = 0.0;
            self.zoom_pdf(Some(up), Some(self.pointer.mouse));
        }
    }

    /// 把缩略图栏滚动 `dy`（逻辑像素，向下滚动为负）。
    pub(crate) fn scroll_pdf_strip(&mut self, dy: f32) {
        let pdf = &mut self.preview.pdf;
        let max = (pdf.strip_height - pdf.strip.h).max(0.0);
        pdf.strip_scroll = (pdf.strip_scroll - dy).clamp(0.0, max);
        self.request_redraw();
    }

    /// 把 PDF 预览滚动到第 `page` 页（从 0 起）内比例 `top` 处（到页面上沿的距离与页高之比），
    /// 上方留出页间距；点击大纲里的书签时调用。`top` 为 0 时与点击缩略图相同。
    pub(in crate::app) fn scroll_pdf_to_place(&mut self, page: usize, top: f32) {
        let Some(rects) = self.preview.pdf.current_rects() else {
            return;
        };
        if let Some(rect) = rects.get(page) {
            self.scroll_pdf_to((rect.y + top * rect.h - GAP).max(0.0));
        }
    }

    /// 各位置 `marks`（页、页内比例；页为 `usize::MAX` 的不算）中已经读到的最后一项的序号：
    /// 位置不低于视口上沿（留出跳转时的页间距）。滚到底时视口里露出的都算读到，末尾的几项
    /// 滚不到上沿。
    pub(in crate::app) fn pdf_reached(
        &self,
        marks: impl DoubleEndedIterator<Item = (usize, f32)> + ExactSizeIterator,
    ) -> Option<usize> {
        let pdf = &self.preview.pdf;
        let rects = pdf.current_rects()?;
        let max = pdf.max_scroll();
        let probe = if max > 0.0 && pdf.scroll >= max - 1.0 {
            pdf.scroll + pdf.body().h
        } else {
            pdf.scroll + GAP + 1.0
        };
        let mut marks = marks;
        marks.rposition(|(page, top)| {
            (rects.get(page)).is_some_and(|rect| rect.y + top * rect.h <= probe)
        })
    }

    /// 把 PDF 预览滚动到位置 `to`（逻辑像素）；点击缩略图时调用。
    pub(in crate::app) fn scroll_pdf_to(&mut self, to: f32) {
        self.glide_pane_to(ScrollTarget::Pdf, to);
        self.request_redraw();
    }

    /// 显示或隐藏缩略图栏（带滑入、滑出的过渡），并记入状态文件。
    pub(in crate::app) fn toggle_pdf_thumbnails(&mut self) {
        self.update_state(move |state| state.pdf_thumbnails_hidden = !state.pdf_thumbnails_hidden);
        let shown = !self.state.pdf_thumbnails_hidden;
        self.preview.pdf.strip_motion = self.clock(PDF_MOTION).map(|clock| (shown, clock));
        self.request_redraw();
    }

    /// 在深色主题下切换 PDF 页面是否按深色重着色（关闭时保持白底原色，避免内嵌照片反色），并记入状态文件。
    pub(in crate::app) fn toggle_pdf_colors(&mut self) {
        self.update_state(move |state| state.pdf_original_colors = !state.pdf_original_colors);
        self.request_redraw();
    }

    /// 处理点击右下角工具栏上的按钮 `tool`。
    pub(in crate::app) fn press_pdf_tool(&mut self, tool: PdfTool) {
        match tool {
            PdfTool::Thumbnails => self.toggle_pdf_thumbnails(),
            PdfTool::ZoomOut => drop(self.zoom_pdf(Some(false), None)),
            PdfTool::ZoomReset => drop(self.zoom_pdf(None, None)),
            PdfTool::ZoomIn => drop(self.zoom_pdf(Some(true), None)),
            PdfTool::Colors => self.toggle_pdf_colors(),
        }
    }

    /// 测试中等渲染线程完成打开和已发出的渲染请求，并收下结果；目录也一并等到。
    #[cfg(all(test, any(target_os = "macos", windows)))]
    pub(crate) fn wait_for_pdf(&mut self) {
        self.advance_pdf();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let busy =
            |pdf: &PdfPreview| pdf.is_busy() || (pdf.requests.is_some() && pdf.outline.is_none());
        while busy(&self.preview.pdf) && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(5));
            self.poll_pdf();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scroll_to_place_defers_until_layout_when_height_is_unset() {
        let mut pdf = PdfPreview::default();
        let pages: Arc<[PageSize]> = Arc::from([
            PageSize {
                width: 600.0,
                height: 800.0,
            },
            PageSize {
                width: 600.0,
                height: 800.0,
            },
            PageSize {
                width: 600.0,
                height: 800.0,
            },
        ]);
        pdf.pages = Some(Ok(Arc::clone(&pages)));
        pdf.area = Rect::new(0.0, 0.0, 500.0, 600.0);
        // 打开/重编译后尚未排版：height 为 0，不应被 max_scroll() == 0 截断回第一页。
        assert!(pdf.scroll_to_place(2, 0.25));
        let (rects, _) = pdf.lay_out(&pages, 500.0);
        let expected = (rects[2].y + 0.25 * rects[2].h).clamp(0.0, pdf.max_scroll());
        assert!((pdf.scroll - expected).abs() < 0.01);
        assert!(pdf.scroll > rects[1].y);
    }
}
