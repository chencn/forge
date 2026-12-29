//! 插件页面中的图片：按内容散列缓存解码结果，在后台线程解码和按显示大小绘制，释放屏幕之外
//! 的数据，要用时从保留的字节重新解码。
//!
//! 排版只需要图片的宽高，绘制只需要显示大小的像素。图片的槽位按内容散列命名，不同插件、不同
//! 页面、不同节点中相同的图片共用一个槽位，矢量图的 `currentColor` 在解析时定下，槽位名里
//! 带着颜色。

use std::collections::{HashMap, HashSet};
use std::sync::{
    Arc, Mutex, OnceLock, PoisonError,
    atomic::{AtomicUsize, Ordering},
    mpsc,
};

use winc_editor::DocumentId;
use winc_preview::image::{self, Picture, Pixels};
use winc_preview::svg;
use winc_typeset::ImageSlot;

use crate::app::plugins::code::CodeProcesses;
use crate::app::plugins::pages::{Blob, MAX_PIXELS, MediaSource, PageTree, PluginPages};
use crate::app::preview::images::system_glyphs;
use crate::app::{App, UserEvent};
use crate::winc::WindowProxy;

/// 每张图保留的不同显示大小的数量。
pub(super) const SIZES: usize = 4;
/// 同时提交的解码和绘制任务总数。
pub(super) const JOBS: usize = 4;

/// 位图按内容散列索引，矢量图还计入前景色。
pub(crate) type ImageId = u128;

/// 一帧登记的各尺寸像素合计最多占用 128 MiB。
pub(super) const PIXEL_BYTES: usize = 128 << 20;

impl MediaSource {
    /// 排版和绘制共用同一份图片，只有交给后台时才需要持有字节。
    fn resolve<'a>(
        &'a self,
        doc: DocumentId,
        pages: &'a PluginPages,
        code: &'a CodeProcesses,
    ) -> Option<&'a Blob> {
        match self {
            Self::Blob(blob) => Some(blob),
            Self::Key(key, svg) => code
                .page_assets(pages.get(doc)?)?
                .get(key)
                .filter(|blob| !svg || blob.mime == "image/svg+xml"),
        }
    }
}

/// 低 32 位保存 SVG 解码所用的前景色，位图不依赖主题。
fn image_id(blob: &Blob, c: cpui_render::Color) -> ImageId {
    let colour = if blob.mime == "image/svg+xml" {
        u32::from_be_bytes([c.r, c.g, c.b, c.a].map(|v| (v * 255.0).round() as u8))
    } else {
        0
    };
    (u128::from(blob.hash) << 32) | u128::from(colour)
}

/// 槽位 `path` 是否已有像素。
fn painted(slots: &HashMap<ImageId, ImageSlot>, path: ImageId) -> bool {
    matches!(slots.get(&path), Some(ImageSlot::Ready { pixels, .. }) if !pixels.is_empty())
}

/// 页面中各处的图片，按文档顺序排列，内容变化时据此找到同一处的上一张图片。
#[derive(Default)]
struct Places {
    /// 所在节点的标识和图片的槽位。
    list: Vec<(Option<Arc<str>>, ImageId)>,
    /// 尚未画好的图片的槽位，以及画好之前代为显示的上一张图片的槽位。
    previous: HashMap<ImageId, ImageId>,
    /// 各动画最近画好的一帧，键为动画的焦点键。
    frames: HashMap<Arc<str>, ImageId>,
}

impl Places {
    /// 换成 `list`。去掉两端未变的部分后，剩余数量相同时逐个对应，标识不同的节点不对应。
    /// `painted` 返回槽位是否已有像素。
    fn replace(
        &mut self,
        list: Vec<(Option<Arc<str>>, ImageId)>,
        painted: impl Fn(ImageId) -> bool,
    ) {
        let old = std::mem::replace(&mut self.list, list);
        let kept = std::mem::take(&mut self.previous);
        self.frames.clear();
        let new = &self.list;
        let head = old.iter().zip(new).take_while(|(a, b)| a == b).count();
        let room = old.len().min(new.len()) - head;
        let tail = (old.iter().rev().zip(new.iter().rev()).take(room))
            .take_while(|(a, b)| a == b)
            .count();
        let aligned = old.len() == new.len();
        // 同一张图片在多处显示时，各处的上一张图片一致才能代为显示。
        let mut found: HashMap<ImageId, Option<ImageId>> = HashMap::new();
        for (at, (node, path)) in new.iter().enumerate() {
            if painted(*path) {
                continue;
            }
            let before = if at < head {
                old.get(at)
            } else if at >= new.len() - tail {
                old.get(at + old.len() - new.len())
            } else {
                old.get(at).filter(|(other, _)| aligned && other == node)
            };
            let previous = before.and_then(|(_, before)| {
                if before != path && painted(*before) {
                    Some(*before)
                } else {
                    kept.get(before).copied()
                }
            });
            found
                .entry(*path)
                .and_modify(|other| *other = other.filter(|_| *other == previous))
                .or_insert(previous);
        }
        self.previous = (found.into_iter())
            .filter_map(|(path, previous)| Some((path, previous?)))
            .filter(|(path, previous)| path != previous)
            .collect();
    }
}

/// 后台任务的结果。
enum Done {
    Painted,
    /// 槽位、解码结果。
    Loaded(ImageId, Result<Arc<Picture>, String>),
    /// 槽位、按显示大小（物理像素）绘制的像素。
    Drawn(ImageId, Arc<Pixels>),
    /// 重新解码失败的槽位。
    Undrawn(ImageId),
}

/// 登记显示尺寸的结果。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Registered {
    /// 新登记的尺寸。
    New,
    /// 本帧已登记，或由已登记的尺寸拉伸。
    Known,
    /// 超出本帧的像素额度。
    Refused,
}

/// 插件页面中图片的槽位和后台解码。
pub(crate) struct PageImages {
    /// 各槽位。
    slots: HashMap<ImageId, ImageSlot>,
    /// 本帧可提交的解码候选，优先给已知尺寸的图片绘制像素。
    pending: Vec<(ImageId, Blob)>,
    /// 当前布局中需要尺寸的图片，按文档登记。
    layouts: HashMap<DocumentId, HashSet<ImageId>>,
    docs: HashSet<DocumentId>,
    /// 本帧显示的各页面中的图片，没有图片的页面不登记。
    places: HashMap<DocumentId, Places>,
    shown: HashMap<ImageId, [(u32, u32); SIZES]>,
    remaining: usize,
    /// 上帧显示、刚加载或不再参与排版的图片，只有这些槽位需要核对。
    release: HashSet<ImageId>,
    /// 已交给后台的解码任务。
    loading: HashSet<ImageId>,
    jobs: usize,
    painting: OnceLock<Arc<AtomicUsize>>,
    sender: mpsc::Sender<Done>,
    receiver: mpsc::Receiver<Done>,
}

impl std::fmt::Debug for PageImages {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PageImages")
            .field("slots", &self.slots.len())
            .finish_non_exhaustive()
    }
}

impl Default for PageImages {
    fn default() -> Self {
        let (sender, receiver) = mpsc::channel();
        Self {
            slots: HashMap::new(),
            pending: Vec::new(),
            layouts: HashMap::new(),
            docs: HashSet::new(),
            places: HashMap::new(),
            shown: HashMap::new(),
            remaining: PIXEL_BYTES,
            release: HashSet::new(),
            loading: HashSet::new(),
            jobs: 0,
            painting: Default::default(),
            sender,
            receiver,
        }
    }
}

/// 插件图片解码与绘制专用线程池，避免占满全局保存/IO 工作池。
fn spawn_image_work(task: impl FnOnce() + Send + 'static) {
    type Job = Box<dyn FnOnce() + Send>;
    static POOL: OnceLock<mpsc::Sender<Job>> = OnceLock::new();
    let tx = POOL.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<Job>();
        let rx = Arc::new(Mutex::new(rx));
        for index in 0..2 {
            let rx = Arc::clone(&rx);
            let _ = std::thread::Builder::new()
                .name(format!("winc-plugin-image-{index}"))
                .spawn(move || {
                    loop {
                        let job = rx.lock().unwrap_or_else(PoisonError::into_inner).recv();
                        match job {
                            Ok(job) => job(),
                            Err(_) => break,
                        }
                    }
                });
        }
        tx
    });
    let _ = tx.send(Box::new(task));
}

/// 解码 `source` 中的图片。
fn decode(path: ImageId, source: &Blob) -> Result<Picture, String> {
    if source.mime == "image/svg+xml" {
        let text = std::str::from_utf8(&source.bytes).map_err(|e| e.to_string())?;
        return svg::load_tinted(
            text,
            None,
            Some(system_glyphs()),
            (path as u32).to_be_bytes(),
        );
    }
    image::load_bytes_within(&source.bytes, MAX_PIXELS)
}

impl PageImages {
    fn start(&mut self, proxy: Option<&WindowProxy>) {
        // 绘制任务可能已占用部分名额，剩余图片在下一帧仍可见时重新登记。
        for (path, source) in self.pending.drain(..).take(JOBS - self.jobs) {
            self.loading.insert(path);
            let (sender, proxy) = (self.sender.clone(), proxy.cloned());
            self.jobs += 1;
            spawn_image_work(move || {
                let result = decode(path, &source).map(Arc::new);
                if sender.send(Done::Loaded(path, result)).is_ok()
                    && let Some(proxy) = proxy
                {
                    let _ = proxy.send_event(UserEvent::ImageReady);
                }
            });
        }
    }

    /// 请求把槽位 `path` 的图片按 `size`（物理像素）绘制：已有这个大小的像素或正在绘制时不提交。
    /// 解码结果已经释放时先从保留的字节重新解码。超出本帧的像素额度时返回假。
    fn request_pixels(
        &mut self,
        path: &ImageId,
        size: (u32, u32),
        source: &Blob,
        proxy: Option<&WindowProxy>,
    ) -> bool {
        match self.register(*path, size) {
            Registered::New => {}
            Registered::Known => return true,
            Registered::Refused => return false,
        }
        let first = self.shown.get(path).is_some_and(|sizes| sizes[0] == size);
        let slot = self.slots.entry(*path).or_insert(ImageSlot::Loading);
        if matches!(slot, ImageSlot::Loading)
            && first
            && self.jobs + self.pending.len() < JOBS
            && !self.loading.contains(path)
        {
            self.pending.push((*path, source.clone()));
        }
        let ImageSlot::Ready {
            picture,
            pixels,
            drawing,
            ..
        } = slot
        else {
            return true;
        };
        if pixels.iter().any(|p| (p.width, p.height) == size) {
            return true;
        }
        if !drawing.is_empty() || self.jobs >= JOBS {
            return true;
        }
        self.jobs += 1;
        drawing.push(size);
        let picture = picture.take();
        let (sender, path) = (self.sender.clone(), *path);
        let proxy = proxy.cloned();
        let source = source.clone();
        spawn_image_work(move || {
            let picture = picture.map_or_else(|| decode(path, &source).map(Arc::new), Ok);
            let done = match picture {
                Ok(picture) => Done::Drawn(path, Arc::new(picture.render(size.0, size.1))),
                Err(_) => Done::Undrawn(path),
            };
            if sender.send(done).is_ok()
                && let Some(proxy) = proxy
            {
                let _ = proxy.send_event(UserEvent::ImageReady);
            }
        });
        true
    }

    /// 登记槽位 `path` 本帧用到的尺寸，计入本帧的像素额度。
    fn register(&mut self, path: ImageId, size: (u32, u32)) -> Registered {
        let bytes = size.0 as usize * size.1 as usize * 4;
        let sizes = self.shown.get(&path);
        if sizes.is_some_and(|sizes| sizes.contains(&size)) {
            return Registered::Known;
        }
        let Some(left) = self.remaining.checked_sub(bytes) else {
            return Registered::Refused;
        };
        let sizes = self.shown.entry(path).or_default();
        // 尺寸过多时拉伸已登记的尺寸。
        let Some(slot) = sizes.iter_mut().find(|s| **s == (0, 0)) else {
            return Registered::Known;
        };
        self.remaining = left;
        *slot = size;
        Registered::New
    }

    /// 返回页面 `doc` 中槽位 `path` 可以显示的像素，以及是否为这张图片：先取 `size` 尺寸的，再取
    /// 最近画好的，都没有时取同一处的上一张图片。代为显示的像素登记到本帧，保留到新的画好。
    fn pixels(
        &mut self,
        doc: DocumentId,
        path: ImageId,
        size: (u32, u32),
        allow_previous: bool,
    ) -> Option<(Arc<Pixels>, bool)> {
        let painted = |path: &ImageId| match self.slots.get(path) {
            Some(ImageSlot::Ready { pixels, .. }) => Some(pixels),
            _ => None,
        };
        let (own, found) = match painted(&path).filter(|pixels| !pixels.is_empty()) {
            Some(pixels) => (path, pixels),
            None if !allow_previous || matches!(self.slots.get(&path), Some(ImageSlot::Failed)) => {
                return None;
            }
            None => {
                let previous = self.places.get(&doc)?.previous.get(&path)?;
                (*previous, painted(previous)?)
            }
        };
        let exact = found.iter().find(|px| (px.width, px.height) == size);
        let px = Arc::clone(exact.or_else(|| found.first())?);
        if own != path || exact.is_none() {
            self.register(own, (px.width, px.height));
        }
        Some((px, own == path))
    }

    /// 不再为 `path` 显示上一张图片。
    fn settle(&mut self, path: ImageId) {
        for places in self.places.values_mut() {
            places.previous.remove(&path);
        }
    }

    /// 接收后台完成的结果，返回是否有变化。
    fn poll(&mut self, layouts: &mut crate::plugin_page::PageLayouts) -> bool {
        if self.jobs == 0
            && self
                .painting
                .get()
                .is_none_or(|n| n.load(Ordering::Acquire) == 0)
        {
            return false;
        }
        let mut changed = false;
        while let Ok(done) = self.receiver.try_recv() {
            changed = true;
            if !matches!(done, Done::Painted) {
                self.jobs -= 1;
            }
            match done {
                Done::Painted => {
                    if let Some(n) = self.painting.get() {
                        n.fetch_sub(1, Ordering::Release);
                    }
                }
                Done::Loaded(path, result) => {
                    self.loading.remove(&path);
                    // 读取期间槽位已被去掉，丢弃结果。
                    if !matches!(self.slots.get(&path), Some(ImageSlot::Loading)) {
                        continue;
                    }
                    let slot = match result {
                        Ok(picture) => ImageSlot::Ready {
                            width: picture.width,
                            height: picture.height,
                            density: picture.density,
                            picture: Some(picture),
                            pixels: Vec::new(),
                            drawing: Vec::new(),
                        },
                        Err(_) => {
                            self.settle(path);
                            ImageSlot::Failed
                        }
                    };
                    layouts.invalidate_image(path);
                    self.release.insert(path);
                    self.slots.insert(path, slot);
                }
                Done::Drawn(path, drawn) => {
                    if let Some(ImageSlot::Ready {
                        pixels, drawing, ..
                    }) = self.slots.get_mut(&path)
                    {
                        let size = (drawn.width, drawn.height);
                        if !drawing.contains(&size) {
                            continue;
                        }
                        self.release.insert(path);
                        drawing.retain(|&d| d != size);
                        pixels.retain(|p| (p.width, p.height) != size);
                        pixels.insert(0, drawn);
                        pixels.truncate(SIZES);
                        self.settle(path);
                    }
                }
                Done::Undrawn(path) => {
                    if let Some(slot @ ImageSlot::Ready { .. }) = self.slots.get_mut(&path) {
                        *slot = ImageSlot::Failed;
                        self.settle(path);
                        layouts.invalidate_image(path);
                        self.release.insert(path);
                    }
                }
            }
        }
        changed
    }

    /// 所有窗格和侧栏都绘制完后统一释放像素，避免不同页面互相清除缓存。
    fn finish(
        &mut self,
        proxy: Option<&WindowProxy>,
        layouts: &mut crate::plugin_page::PageLayouts,
    ) {
        self.layouts.retain(|doc, paths| {
            if self.docs.contains(doc) {
                return true;
            }
            self.release.extend(paths.drain());
            false
        });
        self.places.retain(|doc, _| self.docs.contains(doc));
        self.docs.clear();
        for path in self.release.drain() {
            let shown = self.shown.contains_key(&path);
            if !shown && !self.layouts.values().any(|paths| paths.contains(&path)) {
                if self.slots.remove(&path).is_some() {
                    layouts.invalidate_image(path);
                }
                continue;
            }
            if let Some(ImageSlot::Ready {
                picture, pixels, ..
            }) = self.slots.get_mut(&path)
            {
                pixels.retain(|px| {
                    (px.width <= 96 && px.height <= 96)
                        || self
                            .shown
                            .get(&path)
                            .is_some_and(|sizes| sizes.contains(&(px.width, px.height)))
                });
                *picture = None;
            }
        }
        self.start(proxy);
        self.release
            .extend(self.shown.drain().map(|(path, _)| path));
        self.remaining = PIXEL_BYTES;
    }
}

/// 页面绘制任务共享窗口额度，后台结果通过原有图片事件唤醒窗口。
pub(crate) struct Painting {
    count: Arc<AtomicUsize>,
    sender: mpsc::Sender<Done>,
    proxy: Option<WindowProxy>,
}
impl Painting {
    /// 是否还有空闲的后台任务位置。
    pub(crate) fn available(&self) -> bool {
        self.count.load(Ordering::Acquire) < JOBS
    }
    /// 任务满额时等上一个结果唤醒窗口后重试。
    pub(crate) fn start(&self, task: impl FnOnce() + Send + 'static) -> bool {
        if !self.available() {
            return false;
        }
        self.count.fetch_add(1, Ordering::Release);
        let sender = self.sender.clone();
        let proxy = self.proxy.clone();
        spawn_image_work(move || {
            task();
            if sender.send(Done::Painted).is_ok()
                && let Some(proxy) = proxy
            {
                let _ = proxy.send_event(UserEvent::ImageReady);
            }
        });
        true
    }
}

impl App {
    /// 按需取得代码着色与批注绘制共用的任务入口。
    pub(crate) fn page_painting(&self) -> Option<Painting> {
        let images = &self.plugins.as_ref()?.images;
        Some(Painting {
            count: images.painting.get_or_init(Default::default).clone(),
            sender: images.sender.clone(),
            proxy: self.link.proxy.clone(),
        })
    }

    /// 解析排版用的图片槽位名。
    pub(crate) fn page_image_id(&self, doc: DocumentId, source: &MediaSource) -> Option<ImageId> {
        let plugins = self.plugins.as_ref()?;
        let blob = source.resolve(doc, &plugins.pages, &plugins.code)?;
        Some(image_id(blob, self.palette.text))
    }

    /// 取出插件页面 `doc` 中图片 `source` 对应的原始字节。
    pub(in crate::app) fn page_image_blob(
        &self,
        doc: DocumentId,
        source: &MediaSource,
    ) -> Option<Blob> {
        let plugins = self.plugins.as_ref()?;
        source.resolve(doc, &plugins.pages, &plugins.code).cloned()
    }

    /// 右键点在插件页面 `doc` 的图片上时返回对应的菜单目标。
    pub(in crate::app) fn page_image_context_target(
        &self,
        doc: DocumentId,
        x: f32,
        y: f32,
    ) -> Option<crate::app::input::context_menu::MenuTarget> {
        self.hits
            .page_media
            .iter()
            .rev()
            .find(|(rect, d, _)| *d == doc && rect.contains(x, y))
            .map(|(_, _, source)| {
                crate::app::input::context_menu::MenuTarget::PageImage(doc, source.clone())
            })
    }

    /// 记录本帧显示的页面，在重排或页面重新出现后更新依赖的图片。
    pub(crate) fn page_image_layout(
        &mut self,
        layout: &crate::plugin_page::PageLayout,
        rebuilt: bool,
    ) {
        let Some(plugins) = self.plugins.as_mut() else {
            return;
        };
        let doc = layout.doc;
        plugins.images.docs.insert(doc);
        if !rebuilt && plugins.images.layouts.contains_key(&doc) {
            return;
        }
        let paths = layout
            .blocks
            .iter()
            .flat_map(|block| block.laid.images.keys().copied())
            .collect();
        let images = &mut plugins.images;
        if let Some(old) = images.layouts.insert(doc, paths)
            && let Some(current) = images.layouts.get(&doc)
        {
            images
                .release
                .extend(old.into_iter().filter(|path| !current.contains(path)));
        }
    }

    /// 页面 `doc` 的内容、图片库或配色变化后，记下 `tree` 中各处的图片和它们换掉的图片。
    pub(crate) fn track_page_images(&mut self, doc: DocumentId, tree: &PageTree) {
        let mut list = Vec::new();
        tree.each_image(&mut |node, source| {
            if let Some(path) = self.page_image_id(doc, source) {
                list.push((node.cloned(), path));
            }
        });
        let Some(plugins) = self.plugins.as_mut() else {
            return;
        };
        let images = &mut plugins.images;
        if list.is_empty() {
            images.places.remove(&doc);
            return;
        }
        let slots = &images.slots;
        (images.places.entry(doc).or_default()).replace(list, |path| painted(slots, path));
    }

    /// 排版页面 `doc` 时提供图片 `path` 尺寸的槽位，尚未解码时沿用同一处上一张图片的尺寸。
    pub(crate) fn page_image_size_slot(
        &self,
        doc: DocumentId,
        path: ImageId,
    ) -> Option<&ImageSlot> {
        let images = &self.plugins.as_ref()?.images;
        match images.slots.get(&path) {
            None | Some(ImageSlot::Loading) => {
                let previous = images.places.get(&doc)?.previous.get(&path)?;
                images.slots.get(previous)
            }
            slot => slot,
        }
    }

    /// 动画 `key` 换到帧 `source`：画好之前代为显示最近画好的一帧。
    pub(crate) fn track_page_frame(
        &mut self,
        doc: DocumentId,
        key: &Arc<str>,
        source: &MediaSource,
    ) {
        let Some(path) = self.page_image_id(doc, source) else {
            return;
        };
        let Some(images) = self.plugins.as_mut().map(|plugins| &mut plugins.images) else {
            return;
        };
        let painted = painted(&images.slots, path);
        let Some(places) = images.places.get_mut(&doc) else {
            return;
        };
        if painted {
            if places.frames.get(key) != Some(&path) {
                places.frames.insert(Arc::clone(key), path);
            }
        } else if let Some(&last) = places.frames.get(key) {
            places.previous.insert(path, last);
        }
    }

    /// 页面 `doc` 是否已有图片位置记录（切走标签释放后需要重新登记）。
    pub(crate) fn has_page_image_places(&self, doc: DocumentId) -> bool {
        self.plugins
            .as_ref()
            .is_some_and(|p| p.images.places.contains_key(&doc))
    }

    /// 返回图片 `path` 本帧可以显示的像素，见 `PageImages::pixels`。
    pub(crate) fn page_pixels(
        &mut self,
        doc: DocumentId,
        path: ImageId,
        size: (u32, u32),
        allow_previous: bool,
    ) -> Option<(Arc<Pixels>, bool)> {
        self.plugins
            .as_mut()?
            .images
            .pixels(doc, path, size, allow_previous)
    }

    /// 登记本帧用到的显示尺寸，缺少像素时直接从当前页面取图片字节。返回槽位，以及尺寸是否在本帧的
    /// 像素额度内。
    pub(crate) fn request_page_pixels(
        &mut self,
        doc: DocumentId,
        media: &MediaSource,
        size: (u32, u32),
    ) -> Option<(ImageId, bool)> {
        let plugins = self.plugins.as_mut()?;
        let blob = media.resolve(doc, &plugins.pages, &plugins.code)?;
        let path = image_id(blob, self.palette.text);
        let accepted = (plugins.images).request_pixels(&path, size, blob, self.link.proxy.as_ref());
        Some((path, accepted))
    }

    /// 在全部页面绘制完毕后释放不可见的图片，更新播放中的动画。
    pub(crate) fn finish_page_frame(&mut self) {
        let Some(plugins) = self.plugins.as_mut() else {
            return;
        };
        if !plugins.images.layouts.is_empty() || !plugins.images.slots.is_empty() {
            plugins
                .images
                .finish(self.link.proxy.as_ref(), &mut self.preview.pages);
        }
        plugins.timers.finish(&mut plugins.pages);
        self.finish_document_frame();
        if self.preview.pages.finish() {
            self.request_redraw();
        }
    }

    /// 接收后台完成的页面图片，有变化时重绘。
    pub(crate) fn poll_page_images(&mut self) {
        if let Some(plugins) = self.plugins.as_mut()
            && plugins.images.poll(&mut self.preview.pages)
        {
            self.request_redraw();
        }
    }

    /// 页面图片的槽位。
    pub(crate) fn page_image_slots(&self) -> Option<&HashMap<ImageId, ImageSlot>> {
        Some(&self.plugins.as_ref()?.images.slots)
    }
}
