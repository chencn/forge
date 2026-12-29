//! 图片、矢量图和动画节点的内容：图片的字节与散列、点击区域，以及动画的帧和播放方式。

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

/// 一张图片解码前允许的最大字节数。按 base64 编码后为 4 000 000 字节，
/// 留出 4 MiB 消息中 JSON 其余部分的空间。
pub(crate) const MAX_IMAGE: usize = 3_000_000;
/// 一个 SVG 文本允许的最大字节数（2 MiB）。
pub(crate) const MAX_SVG: usize = 2 << 20;
/// 一张图片允许的最大像素数（宽乘高），头部标明的像素数超过它时不解码。
pub(crate) const MAX_PIXELS: u64 = winc_preview::image::PAGE_PIXELS;
/// 图片和动画显示框的边长上限（逻辑像素）。
pub(crate) const MAX_BOX: u16 = 4096;
/// 一个图片节点最多的点击区域数。
pub(crate) const MAX_HOTSPOTS: usize = 1000;
/// 一个动画最多的帧数。
pub(crate) const MAX_FRAMES: usize = 500;
/// 动画每帧停留的最短时间（毫秒）。
pub(crate) const MIN_FRAME_MS: u32 = 16;
/// 没有给出时动画每帧停留的时间（毫秒）。
pub(crate) const DEFAULT_FRAME_MS: u32 = 100;

/// 一张图片的字节，附带内容散列和是否为 SVG 文本。散列在读取线程中算好。
#[derive(Clone)]
pub(crate) struct Blob {
    /// 字节和格式标记的散列，相同内容的图片散列相同。
    pub hash: u64,
    /// 读取时核对过的 MIME 类型。
    pub mime: &'static str,
    /// 图片的原始字节。
    pub bytes: Arc<[u8]>,
}

impl Blob {
    /// 由图片字节和 MIME 类型创建。
    pub(crate) fn new(bytes: Vec<u8>, mime: &'static str) -> Self {
        let mut hasher = DefaultHasher::new();
        mime.hash(&mut hasher);
        bytes.hash(&mut hasher);
        Self {
            hash: hasher.finish(),
            mime,
            bytes: bytes.into(),
        }
    }
}

impl std::fmt::Debug for Blob {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Blob")
            .field("hash", &self.hash)
            .field("mime", &self.mime)
            .field("len", &self.bytes.len())
            .finish()
    }
}

impl PartialEq for Blob {
    fn eq(&self, other: &Self) -> bool {
        self.hash == other.hash && self.mime == other.mime && self.bytes.len() == other.bytes.len()
    }
}

impl Eq for Blob {}

impl Hash for Blob {
    fn hash<H: Hasher>(&self, state: &mut H) {
        state.write_u64(self.hash);
    }
}

/// 图片的来源。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum MediaSource {
    /// 插件用 `winc/putImage` 事先送来的图片，值为键和是否只接受 SVG。
    Key(Arc<str>, bool),
    /// 节点自带的图片。
    Blob(Blob),
}

/// 图片上的一个点击区域，坐标为节点逻辑尺寸中的整数像素。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Hotspot {
    /// 左边。
    pub x: i32,
    /// 上沿。
    pub y: i32,
    /// 宽度，至少为 1。
    pub w: i32,
    /// 高度，至少为 1。
    pub h: i32,
    /// 悬停时的提示。
    pub tip: Option<Arc<str>>,
    /// 点击时发回插件的标识。
    pub id: Option<Arc<str>>,
}

/// 一个 `image` 或 `svg` 节点，也是动画的一帧。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Media {
    /// 图片的来源。
    pub source: MediaSource,
    /// 插件给出的显示宽度（逻辑像素）。
    pub width: Option<u32>,
    /// 插件给出的显示高度（逻辑像素）。
    pub height: Option<u32>,
    /// 图片无法显示时的替代文字。
    pub alt: String,
    /// 点击区域。
    pub hotspots: Arc<[Hotspot]>,
}

impl Media {
    /// 替代文字和点击区域提示的字符数，计入页面的文字总量。
    pub(crate) fn text_len(&self) -> usize {
        let tips = (self.hotspots.iter())
            .filter_map(|hotspot| hotspot.tip.as_deref())
            .map(|tip| tip.chars().count())
            .sum::<usize>();
        self.alt.chars().count() + tips
    }
}

/// 动画播放到最后一帧之后的行为。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Repeat {
    /// 回到第一帧继续。
    Loop,
    /// 停在最后一帧。
    Once,
    /// 倒着播回第一帧，再正着播，如此往复。
    Reflect,
}

/// 一个 `animation` 节点。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Anim {
    /// 各帧，至少一帧。
    pub frames: Arc<[Media]>,
    /// 各帧停留的毫秒数，只有一项时各帧相同，帧数多于项数时用最后一项。
    pub durations: Arc<[u32]>,
    /// 各帧的显示文字，缺失的标签使用帧序号。
    pub labels: Arc<[Arc<str>]>,
    /// 插件提供的标签字符数。
    pub label_chars: usize,
    /// 播放到最后一帧之后的行为。
    pub repeat: Repeat,
    /// 显示时是否自动开始播放。
    pub autoplay: bool,
    /// 插件给出的显示宽度（逻辑像素）。
    pub width: Option<u32>,
    /// 插件给出的显示高度（逻辑像素）。
    pub height: Option<u32>,
}

impl Anim {
    /// 第 `frame` 帧停留的毫秒数。
    pub(crate) fn duration(&self, frame: usize) -> u32 {
        let last = self.durations.len().saturating_sub(1);
        self.durations
            .get(frame.min(last))
            .copied()
            .unwrap_or(DEFAULT_FRAME_MS)
    }
}
