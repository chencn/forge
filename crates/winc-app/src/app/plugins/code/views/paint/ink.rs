//! 以页面为原点绘制透明批注图块，滚动时只补绘新进入视口的部分。

use super::*;
use crate::app::plugins::page_images::Painting;
use cpui_render::Renderer;
use std::sync::{OnceLock, Weak};

const LIMIT: usize = 64 << 20;
type Image = OnceLock<Option<Vec<u8>>>;

struct Entry {
    layer: Weak<Layer>,
    hidden: Arc<[Arc<str>]>,
    retries: u8,
    image: Arc<Image>,
    fallback: Option<Arc<Image>>,
    used: u64,
}

impl Entry {
    fn ready_image(&self) -> Option<&Arc<Image>> {
        if matches!(self.image.get(), Some(Some(_))) {
            Some(&self.image)
        } else {
            self.fallback.as_ref()
        }
    }
}

#[derive(Default)]
pub(super) struct Grid {
    items: HashMap<(tiles::Tile, u64), Entry>,
    bytes: usize,
    frame: u64,
}

fn hidden(edit: &EditorState) -> impl Iterator<Item = &Arc<str>> + Clone {
    edit.drag
        .iter()
        .filter(|d| d.moving || d.erase)
        .map(|d| &d.mark.id)
        .chain(edit.caption.iter().map(|c| &c.mark.id))
        .chain(
            edit.queue
                .iter()
                .filter(|op| op.kind != "add")
                .filter_map(|op| op.mark.as_ref().map(|m| &m.id)),
        )
}

impl Grid {
    /// 标记一轮可见图块查询结束。
    pub(super) fn advance(&mut self) {
        self.frame += 1;
    }

    pub(super) fn forget(&mut self, snapshot: u64) {
        self.items.retain(|(tile, _), _| {
            if tile.snapshot == snapshot {
                self.bytes -= tile.bytes();
                false
            } else {
                true
            }
        })
    }
    fn room(&mut self, bytes: usize) -> bool {
        if self.items.len() >= 512 || self.bytes + bytes > LIMIT {
            self.items.retain(|(tile, _), entry| {
                if entry.used + 1 < self.frame || entry.layer.strong_count() == 0 {
                    self.bytes -= tile.bytes();
                    return false;
                }
                true
            });
        }
        self.items.len() < 512 && self.bytes + bytes <= LIMIT
    }

    /// 每帧只查询可见网格，任务满额时由完成事件触发后续绘制。
    pub(super) fn draw(
        &mut self,
        canvas: &mut Canvas<'_, '_>,
        tasks: &Painting,
        edit: &EditorState,
        layer: &Arc<Layer>,
        page: (u64, usize),
        density: f32,
    ) {
        let r = canvas.page;
        let clip = canvas.clip;
        let size = |v: f32| (v * density).ceil().clamp(1., PIXEL as f32) as u32;
        let (w, h) = (size(r.w), size(r.h));
        let scale = canvas.scale * f64::from(density);
        let origin = |d: f32| (d * density).max(0.) as u32 / TILE * TILE;
        let mut remaining = 256;
        for y in (origin(clip.y - r.y)..h).step_by(TILE as usize) {
            for x in (origin(clip.x - r.x)..w).step_by(TILE as usize) {
                if remaining == 0 {
                    return;
                }
                remaining -= 1;
                let tile = tiles::Tile {
                    snapshot: page.0,
                    index: page.1,
                    size: [w, h],
                    rect: [x, y, TILE.min(w - x), TILE.min(h - y)],
                };
                let dst = tile.destination(r, canvas.frame.scale());
                if dst.y >= clip.bottom() {
                    return;
                }
                if dst.x >= clip.right() {
                    break;
                }
                let [_, _, width, height] = tile.rect;
                let key = (tile, scale.to_bits());
                let mut retries = 0;
                let mut drew_fallback = false;
                if let Some(entry) = self.items.get_mut(&key)
                    && entry
                        .layer
                        .upgrade()
                        .is_some_and(|old| Arc::ptr_eq(&old, layer))
                    && entry.hidden.iter().eq(hidden(edit))
                {
                    entry.used = self.frame;
                    if let Some(Some(bytes)) = entry.image.get() {
                        canvas.frame.pixels_scaled(dst, width, height, bytes, clip);
                        entry.fallback = None;
                    } else if let Some(Some(bytes)) =
                        entry.fallback.as_ref().and_then(|img| img.get())
                    {
                        canvas.frame.pixels_scaled(dst, width, height, bytes, clip);
                        drew_fallback = true;
                    }
                    if !matches!(entry.image.get(), Some(None))
                        || entry.retries >= 2
                        || !tasks.available()
                    {
                        if matches!(entry.image.get(), Some(None)) && entry.retries >= 2 {
                            entry.fallback = None;
                        }
                        continue;
                    }
                    retries = entry.retries + 1;
                }
                let prev_ready = self.items.get(&key).and_then(Entry::ready_image).cloned();
                if !drew_fallback
                    && let Some(Some(bytes)) = prev_ready.as_ref().and_then(|img| img.get())
                {
                    canvas.frame.pixels_scaled(dst, width, height, bytes, clip);
                }
                if !tasks.available() {
                    if let Some(entry) = self.items.get_mut(&key) {
                        entry.used = self.frame;
                    }
                    continue;
                }
                let removed = self.items.remove(&key);
                if removed.is_some() {
                    self.bytes -= tile.bytes();
                }
                if !self.room(tile.bytes()) {
                    if let Some(old) = removed {
                        self.bytes += tile.bytes();
                        self.items.insert(key, old);
                    }
                    continue;
                }
                let entry = Entry {
                    layer: Arc::downgrade(layer),
                    hidden: hidden(edit).cloned().collect(),
                    retries,
                    image: Arc::new(OnceLock::new()),
                    fallback: prev_ready,
                    used: self.frame,
                };
                let result = entry.image.clone();
                let skip = entry.hidden.clone();
                let source = layer.clone();
                if tasks.start(move || {
                    let _ = result.set(render(tile, scale, &source, &skip));
                }) {
                    self.bytes += tile.bytes();
                    self.items.insert(key, entry);
                }
            }
        }
    }
}

fn render(tile: tiles::Tile, scale: f64, layer: &Layer, hidden: &[Arc<str>]) -> Option<Vec<u8>> {
    let [x, y, w, h] = tile.rect;
    let mut renderer = Renderer::offscreen(w as f32, h as f32, 1., Color::hex(0xffffff)).ok()?;
    renderer.set_transparent(true);
    renderer.draw(|frame| {
        let mut canvas = Canvas {
            clip: frame.bounds(),
            frame,
            scale,
            page: Rect::new(
                -(x as f32),
                -(y as f32),
                tile.size[0] as f32,
                tile.size[1] as f32,
            ),
        };
        for item in &layer.items {
            if !hidden.contains(&item.id) {
                canvas.draw(item, (0., 0.), 0..item.samples.len())
            }
        }
    });
    let mut rgba = Vec::with_capacity(tile.bytes());
    for pixel in &renderer.snapshot()?.pixels {
        let [a, r, g, b] = pixel.to_be_bytes();
        let channel = |v: u8| ((u16::from(v) * 255) / u16::from(a.max(1))).min(255) as u8;
        rgba.extend_from_slice(&[channel(r), channel(g), channel(b), a]);
    }
    Some(rgba)
}
