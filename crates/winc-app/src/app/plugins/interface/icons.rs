//! 读取插件自带的 SVG 图标，在后台将其栅格化为不透明度蒙版。

use cpui_render::Color;
use winc_preview::{image::Pixels, svg::Drawing};

use super::*;

const ICON_LIMIT: u32 = 16 * 1024;
pub(crate) const ICON_EDGE: f32 = 16.0;

#[derive(Debug)]
struct Svg {
    text: String,
    hash: u64,
    drawing: Drawing,
    id: u64,
    bytes: usize,
    last: Mutex<Option<(u32, std::sync::Weak<Pixels>)>>,
}

/// 图标某一尺寸和颜色的位图状态。
#[derive(Debug, Clone)]
pub(crate) enum IconPixels {
    /// 可以绘制。
    Ready(Arc<Pixels>),
    /// 正在后台绘制，完成后窗口重绘。
    Pending,
    /// 无法绘制，调用方改用替代内容。
    Failed,
}

/// 可按尺寸和颜色复用的插件图标。
#[derive(Debug, Clone)]
pub(crate) struct Icon(Arc<Svg>);

impl Eq for Icon {}

impl std::hash::Hash for Icon {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        state.write_u64(self.0.hash);
    }
}

impl PartialEq for Icon {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || self.0.text == other.0.text
    }
}

impl Icon {
    /// 原文和解析后图元的存储用量。
    pub(crate) fn bytes(&self) -> usize {
        self.0.bytes
    }

    /// 在插件目录中解析图标。
    pub(in crate::app::plugins) fn of(folder: &Path, icon: &ButtonIcon) -> Option<Self> {
        match icon {
            ButtonIcon::File(path) => Self::load(folder, path),
            ButtonIcon::Builtin(name) => {
                let mut text = String::new();
                super::builtin_icon(name)?.write_svg(&mut text).ok()?;
                Self::parse(text)
            }
        }
    }

    fn load(folder: &Path, path: &Path) -> Option<Self> {
        let dest = folder.join(path);
        let mut file = folder.to_path_buf();
        for part in path.components() {
            file.push(part);
            let metadata = fs::symlink_metadata(&file).ok()?;
            if if file == dest {
                !metadata.is_file()
            } else {
                !metadata.is_dir()
            } {
                return None;
            }
        }
        let (bytes, _) = fs::read_range(&file, 0, ICON_LIMIT + 1).ok()?;
        if bytes.len() > ICON_LIMIT as usize {
            return None;
        }
        Self::parse(String::from_utf8(bytes).ok()?)
    }

    /// 返回 [`Icon::load`] 无法读取图标文件 `path` 的原因。
    fn unusable(folder: &Path, path: &Path) -> String {
        match fs::symlink_metadata(folder.join(path)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                t!("settings-plugin-icon-missing").to_owned()
            }
            Ok(metadata) if metadata.is_file() && metadata.len > u64::from(ICON_LIMIT) => {
                t!("settings-plugin-icon-too-large", limit = ICON_LIMIT / 1024)
            }
            Ok(metadata) if metadata.is_file() => t!("settings-plugin-icon-invalid").to_owned(),
            _ => t!("settings-plugin-icon-not-file").to_owned(),
        }
    }

    fn parse(text: String) -> Option<Self> {
        const MAX_ICON_STORAGE: usize = 512 * 1024;
        let drawing = Drawing::parse_icon(&text).ok()?;
        if !drawing.width.is_finite()
            || !drawing.height.is_finite()
            || drawing.storage() > MAX_ICON_STORAGE
        {
            return None;
        }
        use std::hash::{Hash, Hasher};
        let mut hash = std::hash::DefaultHasher::new();
        text.hash(&mut hash);
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        Some(Self(Arc::new(Svg {
            id: NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            bytes: size_of::<Svg>() + 32 + text.capacity() + drawing.storage(),
            hash: hash.finish(),
            text,
            drawing,
            last: Mutex::default(),
        })))
    }

    /// 工具栏和页面共用仍在使用的同尺寸蒙版，图标本身不持有像素。
    pub(super) fn mask(&self, edge: u32) -> Arc<Pixels> {
        let mut last = self
            .0
            .last
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((size, weak)) = &*last
            && *size == edge
            && let Some(pixels) = weak.upgrade()
        {
            return pixels;
        }
        let svg = &self.0.drawing;
        let longest = svg.width.max(svg.height);
        let dimension = |side: f32| ((side / longest) * edge as f32).round().max(1.0) as u32;
        let (width, height) = (dimension(svg.width), dimension(svg.height));
        let pixels = Arc::new(svg.render(width, height));
        *last = Some((edge, Arc::downgrade(&pixels)));
        pixels
    }

    /// 立即生成着色的位图，不经过共用的缓存（仅用于 macOS 离屏系统菜单图标）。
    #[cfg(target_os = "macos")]
    pub(in crate::app::plugins) fn tinted_now(&self, edge: u32, colour: Color) -> Pixels {
        tinted(&self.mask(edge.clamp(1, 256)), colour)
    }

    /// 仍在使用的 `edge` 尺寸蒙版。后台正在绘制蒙版时不等待，返回 `None`。
    fn live_mask(&self, edge: u32) -> Option<Arc<Pixels>> {
        let last = self.0.last.try_lock().ok()?;
        let (size, weak) = last.as_ref()?;
        (*size == edge).then(|| weak.upgrade())?
    }

    /// 根据当前显示比例在后台生成蒙版和着色结果。已有同尺寸的蒙版时立即着色。未完成时由窗口
    /// 接收重绘请求。
    pub(crate) fn coloured(&self, app: &App, edge: u32, colour: Color) -> IconPixels {
        self.raster(app, edge, Some(colour))
    }

    /// 按图标自身的颜色在后台生成位图，其余同 [`Icon::coloured`]。
    pub(crate) fn natural(&self, app: &App, edge: u32) -> IconPixels {
        self.raster(app, edge, None)
    }

    fn raster(&self, app: &App, edge: u32, colour: Option<Color>) -> IconPixels {
        let Some(plugins) = &app.plugins else {
            return IconPixels::Failed;
        };
        let cache = plugins.interface.rasters.get_or_init(Default::default);
        let edge = edge.clamp(1, 256);
        let tint = colour.map(|c| [c.r, c.g, c.b, c.a].map(f32::to_bits));
        let key = (self.0.id, edge, tint);
        let mut store = cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let rasters = &mut *store;
        let frame = app.frame.presented;
        if let Some(entry) = rasters.ready.get_mut(&key) {
            entry.frame = frame;
            return IconPixels::Ready(entry.pixels.clone());
        }
        if rasters.pending.contains(&key) {
            return IconPixels::Pending;
        }
        let mask = self.live_mask(edge);
        if mask.is_none() && rasters.pending.len() >= 4 {
            return IconPixels::Pending;
        }
        let cost = 512 + edge as usize * edge as usize * 8;
        if !rasters.reserve(key, frame, cost) {
            return IconPixels::Failed;
        }
        let paint = move |mask: Arc<Pixels>| Raster {
            pixels: match colour {
                Some(colour) => Arc::new(tinted(&mask, colour)),
                None => Arc::clone(&mask),
            },
            _mask: mask,
            cost,
            frame,
        };
        if let Some(mask) = mask {
            let raster = paint(mask);
            let pixels = Arc::clone(&raster.pixels);
            rasters.ready.insert(key, raster);
            return IconPixels::Ready(pixels);
        }
        let window = app.window.handle.as_ref().map(Arc::downgrade);
        rasters.pending.insert(key);
        let cache = Arc::clone(cache);
        let icon = self.clone();
        winc_editor::background::spawn(move || {
            let raster = paint(icon.mask(edge));
            let mut rasters = cache
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            rasters.pending.remove(&key);
            rasters.ready.insert(key, raster);
            drop(rasters);
            if let Some(window) = window.and_then(|w| w.upgrade()) {
                window.request_redraw();
            }
        });
        IconPixels::Pending
    }
}

type RasterKey = (u64, u32, Option<[u32; 4]>);

#[derive(Debug)]
struct Raster {
    // 同尺寸的其他颜色通过图标内的弱引用取得此蒙版。
    _mask: Arc<Pixels>,
    pixels: Arc<Pixels>,
    cost: usize,
    frame: usize,
}

#[derive(Debug, Default)]
pub(super) struct Rasters {
    ready: std::collections::HashMap<RasterKey, Raster>,
    order: std::collections::VecDeque<RasterKey>,
    pending: HashSet<RasterKey>,
    bytes: usize,
}

impl Rasters {
    /// 按正方形上界预留两份像素，保留本帧和上一帧访问的条目。
    fn reserve(&mut self, key: RasterKey, frame: usize, cost: usize) -> bool {
        for _ in 0..self.order.len().min(32) {
            if self.bytes + cost <= 32 << 20 {
                break;
            }
            let Some(old) = self.order.pop_front() else {
                break;
            };
            if let Some(raster) = self.ready.get(&old)
                && frame.saturating_sub(raster.frame) > 1
            {
                self.bytes -= raster.cost;
                self.ready.remove(&old);
            } else {
                self.order.push_back(old);
            }
        }
        if self.bytes + cost > 32 << 20 {
            return false;
        }
        self.bytes += cost;
        self.order.push_back(key);
        true
    }
}

fn load_svg_icons<'a>(
    folder: &Path,
    paths: impl Iterator<Item = Option<&'a Path>>,
    max_bytes: Option<usize>,
    problems: &mut Vec<String>,
) -> Vec<Option<Icon>> {
    let mut by_path = BTreeMap::new();
    let mut used = 0usize;
    paths
        .map(|path| {
            let path = path?;
            by_path
                .entry(path)
                .or_insert_with(|| {
                    let Some(icon) = Icon::load(folder, path) else {
                        problems.push(t!(
                            "settings-plugin-button-icon",
                            path = path.to_string_lossy(),
                            reason = Icon::unusable(folder, path)
                        ));
                        return None;
                    };
                    if let Some(limit) = max_bytes {
                        let bytes = icon.bytes();
                        if used.saturating_add(bytes) > limit {
                            problems.push(t!(
                                "settings-plugin-button-icon",
                                path = path.to_string_lossy(),
                                reason = t!("settings-plugin-icon-too-large", limit = limit / 1024)
                            ));
                            return None;
                        }
                        used += bytes;
                    }
                    Some(icon)
                })
                .clone()
        })
        .collect()
}

pub(in crate::app::plugins) fn load_icons(folder: &Path, plugin: &mut Plugin) -> Vec<Option<Icon>> {
    let mut problems = Vec::new();
    let paths = plugin.buttons.iter().map(|button| match &button.icon {
        Some(ButtonIcon::File(path)) => Some(path.as_path()),
        _ => None,
    });
    let icons = load_svg_icons(folder, paths, None, &mut problems);
    plugin.problems.extend(problems);
    icons
}

/// 读取各文件图标条目的 SVG 文件，顺序同清单中的条目。无法读取或超出单个插件内存预算的图标
/// 记为插件的问题。
pub(in crate::app::plugins) fn load_file_icons(
    folder: &Path,
    plugin: &mut Plugin,
) -> Vec<Option<Icon>> {
    const MAX_PLUGIN_FILE_ICON_BYTES: usize = 8 * 1024 * 1024;
    let mut problems = Vec::new();
    let paths = plugin
        .file_icons
        .iter()
        .map(|entry| Some(entry.icon.as_path()));
    let icons = load_svg_icons(
        folder,
        paths,
        Some(MAX_PLUGIN_FILE_ICON_BYTES),
        &mut problems,
    );
    plugin.problems.extend(problems);
    icons
}

/// 读取各页面的 SVG 图标，顺序同清单中的页面。没有 SVG 图标的页面为 `None`，无法读取的图标
/// 记为插件的问题。
pub(in crate::app::plugins) fn load_page_icons(
    folder: &Path,
    plugin: &mut Plugin,
) -> Vec<Option<Icon>> {
    let mut problems = Vec::new();
    let paths = plugin.pages.iter().map(|page| match &page.icon {
        Some(ButtonIcon::File(path)) => Some(path.as_path()),
        _ => None,
    });
    let icons = load_svg_icons(folder, paths, None, &mut problems);
    plugin.problems.extend(problems);
    icons
}

/// 一批已经栅格化的插件图标。
#[derive(Debug)]
pub struct IconResult {
    pub(super) requested: Instant,
    pub(super) masks: [Vec<Option<Arc<Pixels>>>; ButtonLocation::COUNT],
}

pub(in crate::app::plugins) fn tinted(mask: &Pixels, color: Color) -> Pixels {
    let rgb = [color.r, color.g, color.b].map(|part| (part * 255.0).round() as u8);
    let mut rgba = Vec::with_capacity(mask.rgba.len());
    for pixel in mask.rgba.as_chunks::<4>().0 {
        rgba.extend_from_slice(&[
            rgb[0],
            rgb[1],
            rgb[2],
            (pixel[3] as f32 * color.a).round() as u8,
        ]);
    }
    Pixels {
        width: mask.width,
        height: mask.height,
        rgba,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_icons_limit_size_reject_symlinks_and_reuse_raster() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 20 10">
            <path fill="red" d="M0 0H20V10H0Z"/>
        </svg>"#;
        let name = Path::new("valid.svg");
        fs::write(root.join(name), svg.as_bytes()).unwrap();
        let icon = Icon::load(root, name).unwrap();
        let mask = icon.mask(16);
        assert_eq!((mask.width, mask.height), (16, 8));
        assert!(Arc::ptr_eq(&mask, &icon.mask(16)));
        let color = tinted(&mask, Color::hex(0x1188ee));
        assert_eq!(color.rgba[0..4], [0x11, 0x88, 0xee, 255]);
        let exact = format!("{svg:width$}", width = ICON_LIMIT as usize);
        fs::write(root.join(name), exact.as_bytes()).unwrap();
        assert!(Icon::load(root, name).is_some());
        let oversized = exact + " ";
        fs::write(root.join(name), oversized.as_bytes()).unwrap();
        assert!(Icon::load(root, name).is_none());
        fs::write(root.join(name), b"<svg").unwrap();
        assert!(Icon::load(root, name).is_none());
        assert!(Icon::load(root, Path::new("missing.svg")).is_none());

        #[cfg(unix)]
        {
            fs::write(root.join(name), svg.as_bytes()).unwrap();
            std::os::unix::fs::symlink(root.join(name), root.join("link.svg")).unwrap();
            assert!(Icon::load(root, Path::new("link.svg")).is_none());
            let sub = root.join("sub");
            fs::create_dir_all(&sub).unwrap();
            fs::write(sub.join(name), svg.as_bytes()).unwrap();
            std::os::unix::fs::symlink(sub, root.join("link")).unwrap();
            assert!(Icon::load(root, Path::new("link/valid.svg")).is_none());
        }
    }
}
