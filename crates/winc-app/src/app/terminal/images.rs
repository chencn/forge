//! 终端内联图片（Kitty 图形协议）的解码、LRU 缓存与放置状态。
//!
//! 像素解码复用 `winc_preview::image`，单个终端标签的图片位图总内存受 [`MAX_TAB_IMAGE_BYTES`]
//! 限制；滚出回滚缓冲、收到 `a=d` 或清屏时立即释放不再被引用的位图。缩小绘制时惰性生成的
//! 缩略图（[`TermImage::scaled`]）计入同一上限。

use std::cell::RefCell;
use std::collections::HashMap;

use winc_preview::image::Pixels;
use winc_pty::protocol::{GraphicsEvent, ImageDelete, ImageFormat, ImagePlacement};

/// 单个终端标签最多保留的解码后位图字节数（16 MiB，含缩略图）。
const MAX_TAB_IMAGE_BYTES: usize = 16 << 20;
/// 单个终端标签最多保留的放置条目数。
const MAX_PLACEMENTS: usize = 2048;
/// 单张图片解压后的最大原始字节数（64 MiB）。
const MAX_INFLATED_BYTES: usize = 64 << 20;
/// 终端内联图片解码后保留的最大边长（像素）：终端面板尺寸远小于整屏图片预览，1600 可将 4K 图峰值内存降约 60%。
const MAX_EDGE: u32 = 1600;

/// 解码后缓存的终端图片。
pub(crate) struct TermImage {
    /// RGBA8 位图（不预乘 alpha）。
    pub pixels: Pixels,
    /// 原始图片像素宽高（解码时可能按 [`MAX_EDGE`] 等比缩小）。
    pub original: (u32, u32),
    /// 缩小绘制时按面积平均缓存的一份位图（仅当目标尺寸小于原图时填充，避免最近邻锯齿）。
    scaled: RefCell<Option<Pixels>>,
    /// 最近使用计数，用于 LRU 淘汰。
    used: u64,
}

impl TermImage {
    /// 返回适配物理像素尺寸 `(phys_w, phys_h)` 的位图：两边都不大于原图时按面积平均缓存一份，
    /// 缓存不会大于原图。
    pub(crate) fn blit_scaled(&self, phys_w: u32, phys_h: u32, draw: impl FnOnce(&Pixels)) {
        let (w, h) = (self.pixels.width, self.pixels.height);
        if phys_w <= w && phys_h <= h && (phys_w, phys_h) != (w, h) {
            let mut slot = self.scaled.borrow_mut();
            let hit = slot
                .as_ref()
                .is_some_and(|p| p.width == phys_w && p.height == phys_h);
            if !hit {
                *slot = Some(winc_preview::image::resize(&self.pixels, phys_w, phys_h));
            }
            if let Some(cached) = slot.as_ref() {
                draw(cached);
                return;
            }
        }
        draw(&self.pixels);
    }

    /// 释放缩略图缓存并返回释放的字节数。
    fn drop_scaled(&self) -> usize {
        let freed = self.scaled.borrow().as_ref().map_or(0, |p| p.rgba.len());
        *self.scaled.borrow_mut() = None;
        freed
    }
}

/// 一个终端标签的图片与放置状态。
#[derive(Default)]
pub(crate) struct TermImages {
    images: HashMap<u32, TermImage>,
    placements: Vec<ImagePlacement>,
    /// `images` 中所有位图占用的字节总数。
    bytes: usize,
    clock: u64,
}

impl TermImages {
    /// 当前是否没有任何放置（无图片时绘制路径直接跳过）。
    pub(crate) fn is_empty(&self) -> bool {
        self.placements.is_empty()
    }

    /// 处理一条来自 `winc-pty` 的图形协议事件。
    pub(crate) fn apply(&mut self, event: GraphicsEvent) {
        match event {
            GraphicsEvent::Transmit {
                id,
                format,
                compressed,
                width,
                height,
                data,
                placement,
            } => {
                if let Some((pixels, original)) =
                    decode_image(format, compressed, width, height, &data)
                {
                    self.insert_image(id, pixels, original);
                    if let Some(p) = placement {
                        self.insert_placement(p);
                    }
                }
            }
            GraphicsEvent::Place(p) => {
                if self.images.contains_key(&p.image_id) {
                    self.insert_placement(p);
                }
            }
            GraphicsEvent::Delete(del) => self.delete(del),
        }
    }

    /// 回滚缓冲头部前进到 `oldest_line` 后，淘汰已完全滚出历史的主屏放置和因此不再被引用的
    /// 位图。
    pub(crate) fn prune_history(&mut self, oldest_line: u64) {
        if self.placements.is_empty() {
            return;
        }
        let removed: Vec<_> = self
            .placements
            .extract_if(.., |p| {
                !p.alt && p.line.saturating_add(u64::from(p.rows.max(1))) <= oldest_line
            })
            .map(|p| p.image_id)
            .collect();
        self.prune_ids(&removed);
    }

    /// 按 `z` 升序遍历当前屏幕（`alt`）且匹配 `below_text` 层级的有效放置，零堆分配。
    pub(crate) fn iter_visible(
        &self,
        alt: bool,
        below_text: bool,
    ) -> impl Iterator<Item = (&ImagePlacement, &TermImage)> {
        self.placements
            .iter()
            .filter(move |p| p.alt == alt && (p.z < 0) == below_text)
            .filter_map(|p| self.images.get(&p.image_id).map(|img| (p, img)))
    }

    fn tick(&mut self) -> u64 {
        self.clock = self.clock.wrapping_add(1);
        self.clock
    }

    fn insert_image(&mut self, id: u32, pixels: Pixels, original: (u32, u32)) {
        let used = self.tick();
        let added = pixels.rgba.len();
        if let Some(old) = self.images.insert(
            id,
            TermImage {
                pixels,
                original,
                scaled: RefCell::new(None),
                used,
            },
        ) {
            self.bytes = self.bytes.saturating_sub(old.pixels.rgba.len());
        }
        self.bytes = self.bytes.saturating_add(added);
        self.evict_lru(id);
    }

    fn insert_placement(&mut self, placement: ImagePlacement) {
        if placement.placement_id != 0 {
            self.placements.retain(|p| {
                !(p.image_id == placement.image_id && p.placement_id == placement.placement_id)
            });
        }
        let used = self.tick();
        if let Some(img) = self.images.get_mut(&placement.image_id) {
            img.used = used;
        }
        let pos = self.placements.partition_point(|p| p.z <= placement.z);
        self.placements.insert(pos, placement);
        if self.placements.len() > MAX_PLACEMENTS {
            let overflow = self.placements.len() - MAX_PLACEMENTS;
            let removed: Vec<_> = self
                .placements
                .drain(..overflow)
                .map(|p| p.image_id)
                .collect();
            self.prune_ids(&removed);
        }
    }

    fn delete(&mut self, del: ImageDelete) {
        let mut affected = Vec::new();
        let mut retain = |keep: &mut dyn FnMut(&ImagePlacement) -> bool| {
            self.placements.retain(|p| {
                let ok = keep(p);
                if !ok {
                    affected.push(p.image_id);
                }
                ok
            });
        };
        match del {
            ImageDelete::All { alt, free } => {
                retain(&mut |p| p.alt != alt);
                if free {
                    // 按 Kitty 规范，`d=A` 释放全部已无放置引用的图片数据。
                    self.prune_unreferenced();
                }
            }
            ImageDelete::ById {
                id,
                placement_id,
                free,
            } => {
                retain(&mut |p| {
                    !(p.image_id == id && (placement_id == 0 || p.placement_id == placement_id))
                });
                if free {
                    affected.push(id);
                    self.prune_ids(&affected);
                }
            }
            ImageDelete::AtCursor {
                alt,
                line,
                col,
                free,
            } => {
                retain(&mut |p| !covers_cell(p, alt, line, col));
                if free {
                    self.prune_ids(&affected);
                }
            }
            ImageDelete::AtCell {
                alt,
                line,
                col,
                z,
                free,
            } => {
                retain(&mut |p| {
                    !(covers_cell(p, alt, line, col) && z.is_none_or(|target| p.z == target))
                });
                if free {
                    self.prune_ids(&affected);
                }
            }
            ImageDelete::ByCol { alt, col, free } => {
                retain(&mut |p| !covers_col(p, alt, col));
                if free {
                    self.prune_ids(&affected);
                }
            }
            ImageDelete::ByRow { alt, line, free } => {
                retain(&mut |p| !covers_row(p, alt, line));
                if free {
                    self.prune_ids(&affected);
                }
            }
            ImageDelete::ByZ { alt, z, free } => {
                retain(&mut |p| !(p.alt == alt && p.z == z));
                if free {
                    self.prune_ids(&affected);
                }
            }
            ImageDelete::ClearScreen { alt } => {
                retain(&mut |p| p.alt != alt);
                self.prune_ids(&affected);
            }
        }
    }

    /// 只回收 `ids` 中已经没有任何放置引用的图片，不影响其他通过 `a=t` 预加载的图片。
    fn prune_ids(&mut self, ids: &[u32]) {
        for &id in ids {
            if !self.placements.iter().any(|p| p.image_id == id)
                && let Some(removed) = self.images.remove(&id)
            {
                self.bytes = self.bytes.saturating_sub(removed.pixels.rgba.len());
            }
        }
    }

    fn evict_lru(&mut self, keep: u32) {
        while self.bytes > MAX_TAB_IMAGE_BYTES && self.images.len() > 1 {
            let Some((&oldest_id, _)) = self
                .images
                .iter()
                .filter(|&(&id, _)| id != keep)
                .min_by_key(|(_, img)| img.used)
            else {
                break;
            };
            if let Some(removed) = self.images.remove(&oldest_id) {
                self.bytes = self.bytes.saturating_sub(removed.pixels.rgba.len());
                self.placements.retain(|p| p.image_id != oldest_id);
            }
        }
        // 仍然超限时，释放所有图片的缩略图缓存（不影响原图显示，下次绘制时按需重建）。
        if self.bytes > MAX_TAB_IMAGE_BYTES {
            for img in self.images.values() {
                img.drop_scaled();
            }
        }
    }

    fn prune_unreferenced(&mut self) {
        let mut live = std::collections::HashSet::with_capacity(self.placements.len());
        for p in &self.placements {
            live.insert(p.image_id);
        }
        self.images.retain(|id, img| {
            let keep = live.contains(id);
            if !keep {
                self.bytes = self.bytes.saturating_sub(img.pixels.rgba.len());
            }
            keep
        });
    }
}

fn covers_row(p: &ImagePlacement, alt: bool, line: u64) -> bool {
    p.alt == alt && line >= p.line && line < p.line.saturating_add(u64::from(p.rows.max(1)))
}

fn covers_col(p: &ImagePlacement, alt: bool, col: u16) -> bool {
    p.alt == alt && col >= p.col && col < p.col.saturating_add(p.cols.max(1))
}

fn covers_cell(p: &ImagePlacement, alt: bool, line: u64, col: u16) -> bool {
    covers_row(p, alt, line) && covers_col(p, alt, col)
}

fn decode_image(
    format: ImageFormat,
    compressed: bool,
    width: u32,
    height: u32,
    data: &[u8],
) -> Option<(Pixels, (u32, u32))> {
    let owned;
    let raw = if compressed {
        owned = winc_preview::image::inflate_zlib(data, MAX_INFLATED_BYTES).ok()?;
        &owned[..]
    } else {
        data
    };

    match format {
        ImageFormat::Png => {
            let pixels = winc_preview::image::decode_bytes(raw).ok()?;
            let orig = (pixels.width, pixels.height);
            Some((shrink_if_needed(pixels), orig))
        }
        ImageFormat::Rgba => {
            let count = usize::try_from(u64::from(width).checked_mul(u64::from(height))?).ok()?;
            let expected = count.checked_mul(4)?;
            if count == 0 || expected > MAX_INFLATED_BYTES || raw.len() < expected {
                return None;
            }
            let pixels = Pixels {
                width,
                height,
                rgba: raw[..expected].to_vec(),
            };
            Some((shrink_if_needed(pixels), (width, height)))
        }
        ImageFormat::Rgb => {
            let count = usize::try_from(u64::from(width).checked_mul(u64::from(height))?).ok()?;
            let expected = count.checked_mul(3)?;
            if count == 0 || count.checked_mul(4)? > MAX_INFLATED_BYTES || raw.len() < expected {
                return None;
            }
            let mut rgba = Vec::with_capacity(count * 4);
            for &[r, g, b] in raw[..expected].as_chunks::<3>().0 {
                rgba.extend_from_slice(&[r, g, b, 255]);
            }
            let pixels = Pixels {
                width,
                height,
                rgba,
            };
            Some((shrink_if_needed(pixels), (width, height)))
        }
    }
}

fn shrink_if_needed(pixels: Pixels) -> Pixels {
    let long = pixels.width.max(pixels.height);
    if long <= MAX_EDGE {
        return pixels;
    }
    let scale = f64::from(MAX_EDGE) / f64::from(long);
    let w = (f64::from(pixels.width) * scale).round().max(1.0) as u32;
    let h = (f64::from(pixels.height) * scale).round().max(1.0) as u32;
    winc_preview::image::resize(&pixels, w, h)
}
