//! 图块按整页物理尺寸划分，低分辨率图块与精细图块共用缓存。

use super::*;
use winc_preview::image::Pixels;

// 每个在途请求预留一个最大图块，完成后转入缓存。
const TOTAL: usize = 64 << 20;
pub(super) const SLOTS: usize = 8;
const CACHE: usize = TOTAL - SLOTS * TILE as usize * TILE as usize * 4;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct Tile {
    pub snapshot: u64,
    pub index: usize,
    pub size: [u32; 2],
    pub rect: [u32; 4],
}

impl Tile {
    /// 返回紧密排列的像素字节数。
    pub fn bytes(self) -> usize {
        self.rect[2] as usize * self.rect[3] as usize * 4
    }

    /// 相邻图块共用取整后的物理边界。
    pub fn destination(self, page: Rect, dpr: f32) -> Rect {
        let [x, y, w, h] = self.rect;
        let edge = |base: f32, at: u32, span: f32, total: u32| {
            ((base * dpr).round()
                + (at as f64 * f64::from((span * dpr).round()) / f64::from(total)).round() as f32)
                / dpr
        };
        let left = |at| edge(page.x, at, page.w, self.size[0]);
        let top = |at| edge(page.y, at, page.h, self.size[1]);
        Rect::new(left(x), top(y), left(x + w) - left(x), top(y + h) - top(y))
    }
}

struct Entry {
    used: u64,
    pixels: Pixels,
}

#[derive(Default)]
pub(super) struct Cache {
    items: HashMap<Tile, Entry>,
    age: VecDeque<Tile>,
    bytes: usize,
    frame: u64,
}

impl Cache {
    /// 绘制只更新代次，回收时优先淘汰两帧内没有命中的图块。
    pub fn advance(&mut self) {
        self.frame += 1
    }

    fn evict(&mut self) -> bool {
        let count = self.age.len();
        for _ in 0..count {
            let Some(old) = self.age.pop_front() else {
                return false;
            };
            if self
                .items
                .get(&old)
                .is_some_and(|e| e.used.saturating_add(1) < self.frame)
            {
                self.items.remove(&old);
                self.bytes -= old.bytes();
                return true;
            }
            self.age.push_back(old);
        }
        false
    }

    /// 淘汰不再使用的图块，返回剩余额度是否足够放入 `tile`。
    pub(super) fn room(&mut self, tile: Tile) -> bool {
        while self.bytes + tile.bytes() > CACHE || self.items.len() >= 512 {
            if !self.evict() {
                return false;
            }
        }
        true
    }

    /// 可见集合占满预算时拒绝预取，避免正在使用的图块互相逐出。
    pub fn insert(&mut self, tile: Tile, pixels: Pixels) -> bool {
        if self.items.contains_key(&tile) {
            return true;
        }
        if !self.room(tile) {
            return false;
        }
        self.bytes += tile.bytes();
        self.age.push_back(tile);
        self.items.insert(
            tile,
            Entry {
                used: self.frame.saturating_sub(2),
                pixels,
            },
        );
        true
    }

    /// 原地迁移未改变的图块，保留淘汰顺序和占用额度。
    pub(super) fn migrate(&mut self, old: u64, new: u64, same: impl Fn(usize) -> Option<usize>) {
        for tile in &mut self.age {
            if tile.snapshot == old
                && let Some(index) = same(tile.index)
                && let Some(entry) = self.items.remove(tile)
            {
                tile.snapshot = new;
                tile.index = index;
                self.items.insert(*tile, entry);
            }
        }
    }

    /// 关闭视图时一并归还字节额度。
    pub fn forget(&mut self, snapshot: u64) {
        self.discard(|t| t.snapshot == snapshot);
    }

    /// 删除符合条件的图块并归还字节额度。
    pub(super) fn discard(&mut self, gone: impl Fn(&Tile) -> bool) {
        self.age.retain(|t| !gone(t));
        self.items.retain(|t, _| {
            if gone(t) {
                self.bytes -= t.bytes();
                false
            } else {
                true
            }
        });
    }
}

#[derive(Clone, Copy)]
pub(super) struct Demand {
    pub tile: Tile,
    pub scale: f64,
    pub dpr: f32,
    priority: f32,
}

/// 按绘制顺序记录页底和缓存中的图块。
pub(super) type Scene = Vec<(Option<Tile>, Rect)>;

/// 等待新版本的可见图块全部就绪的最长时间，超过后新版本有一个图块就绪即替换旧画面。
const HOLD: Duration = Duration::from_secs(1);

/// 新版本就绪前继续显示的旧画面。
pub(super) struct Held {
    pub scene: Scene,
    /// 绘制旧画面时的视口和像素比例。
    area: Rect,
    dpr: f32,
    /// 新版本首次排版后的横向位置、纵向位置和缩放比例。
    start: Option<(f64, f64, f64)>,
    /// 等待期间视口有过滚动、缩放或尺寸变化。
    moved: bool,
    /// 停止等待全部可见图块的时刻，到期后为 `None`。
    pub until: Option<Instant>,
}

impl Held {
    pub fn new(scene: Scene, port: &Port) -> Self {
        Self {
            scene,
            area: port.area,
            dpr: port.dpr,
            start: None,
            moved: false,
            until: Some(Instant::now() + HOLD),
        }
    }

    /// 记录视口的变化，返回旧画面随滚动平移的距离，对齐到物理像素。
    pub fn follow(&mut self, port: &Port) -> (f32, f32) {
        // 首页上方的留白变化时内容保持在原位，不算滚动。
        let now = (port.x, port.y - port.head, port.scale);
        let start = *self.start.get_or_insert(now);
        if self.area != port.area || self.dpr != port.dpr || start.2 != now.2 {
            self.moved = true;
            return (0., 0.);
        }
        let snap = |d: f64| (d as f32 * port.dpr).round() / port.dpr;
        let shift = (snap(start.0 - now.0), snap(start.1 - now.1));
        self.moved |= shift != (0., 0.);
        shift
    }

    /// 是否继续显示旧画面，`any` 表示新版本已有可见的图块。
    pub fn wait(&self, raster: &Raster, any: bool) -> bool {
        raster.waiting && !raster.broken && (!any || !self.moved && self.until.is_some())
    }

    /// 又有新版本时继续等待，新版本的滚动范围改变位置不算滚动。
    pub fn restart(&mut self) {
        if !self.moved {
            self.start = None;
        }
    }
}

impl Cache {
    /// 仅重绘缓存仍持有的图块，整个画面平移 `shift`。
    pub(super) fn replay(
        &mut self,
        scene: &Scene,
        shift: (f32, f32),
        mut paint: impl FnMut(Rect, Option<&Pixels>),
    ) {
        for &(tile, r) in scene {
            let r = Rect::new(r.x + shift.0, r.y + shift.1, r.w, r.h);
            if let Some(t) = tile {
                if let Some(entry) = self.items.get_mut(&t) {
                    entry.used = self.frame;
                    paint(r, Some(&entry.pixels));
                }
            } else {
                paint(r, None);
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Raster {
    /// 单个窗格按优先级截取的图块需求。
    pub local: Vec<Demand>,
    /// 当前快照中不能使用矢量格式的页号。
    pub unsupported: std::collections::HashSet<usize>,
    pub wanted: Vec<Demand>,
    pub failed: Vec<(Tile, Instant)>,
    /// 最近绘制的窗格中有尚未就绪的可见图块。
    waiting: bool,
    /// 最近绘制的窗格中有无法绘制的可见图块。
    broken: bool,
    ready: Vec<(Tile, Rect)>,
}

impl Raster {
    /// 每个窗格独立选取图块，合并后再按可见性和距离调度。
    pub(super) fn collect(&mut self) {
        self.wanted.extend_from_slice(&self.local);
    }

    /// 优先请求各窗格可见的图块。
    pub(super) fn prioritise(&mut self) {
        self.wanted
            .sort_unstable_by(|a, b| a.priority.total_cmp(&b.priority));
    }

    pub(super) fn reject(&mut self, tile: Tile, now: Instant) {
        if self.failed.len() == 64 {
            self.failed.remove(0);
        }
        self.failed.push((tile, now + Duration::from_secs(5)));
        self.wanted.retain(|t| t.tile != tile);
    }
}

impl Views {
    /// 按裁剪区覆盖的完整图块计费，包含跨过视口边缘的部分。
    pub(super) fn visible_density(&self) -> f32 {
        let mut density = self
            .mounts
            .iter()
            .flat_map(|m| std::iter::once(&m.port).chain(m.parked.iter().map(|p| &p.1)))
            .filter(|p| p.seen)
            .fold(1_f32, |d, p| d.max(p.dpr));
        for _ in 0..16 {
            let mut pixels = 0_u64;
            let mut count = 0_u64;
            for m in &self.mounts {
                let Some(book) = &m.book else { continue };
                for port in std::iter::once(&m.port)
                    .chain(m.parked.iter().map(|p| &p.1))
                    .filter(|p| p.seen)
                {
                    for &i in &port.visible {
                        let page = port.rect(book, i);
                        let clip = port.clip.intersect(page);
                        if clip.w <= 0. || clip.h <= 0. {
                            continue;
                        }
                        let d = density.min(port.dpr).min(PIXEL as f32 / page.w.max(page.h));
                        let span = |at: f32, length: f32, size: f32| {
                            let start = (at * d).max(0.) as u64 / u64::from(TILE);
                            let end = (((at + length) * d).ceil() as u64).div_ceil(u64::from(TILE));
                            (end * u64::from(TILE))
                                .min((size * d).ceil() as u64)
                                .saturating_sub(start * u64::from(TILE))
                        };
                        let w = span(clip.x - page.x, clip.w, page.w);
                        let h = span(clip.y - page.y, clip.h, page.h);
                        pixels += w * h;
                        let side = u64::from(if m.spec.file { TILE } else { INLINE });
                        count += w.div_ceil(side) * h.div_ceil(side);
                    }
                }
            }
            if pixels * 4 <= CACHE as u64 && count <= 512 {
                break;
            }
            density *= 0.75;
        }
        density
    }
}

impl Mount {
    /// 图块是否仍在某个窗格保留的旧画面中。
    pub(super) fn holds(&self, tile: &Tile) -> bool {
        std::iter::once(&self.port)
            .chain(self.parked.iter().map(|p| &p.1))
            .filter_map(|p| p.fallback.as_ref())
            .any(|old| old.scene.iter().any(|s| s.0.as_ref() == Some(tile)))
    }

    /// 归还已停止显示的旧画面 `old` 中旧版本图块的额度，其他窗格仍在显示的除外。
    pub(super) fn release(&self, old: &Held, cache: &mut Cache) {
        let gone: std::collections::HashSet<Tile> = (old.scene.iter())
            .filter_map(|s| s.0)
            .filter(|t| t.snapshot != self.snapshot && !self.holds(t))
            .collect();
        cache.discard(|t| gone.contains(t));
    }

    /// 停止显示各窗格保留的旧画面。
    pub(super) fn release_all(&mut self, cache: &mut Cache) {
        for i in 0..=self.parked.len() {
            let port = match i {
                0 => &mut self.port,
                _ => &mut self.parked[i - 1].1,
            };
            if let Some(old) = port.fallback.take() {
                self.release(&old, cache);
            }
        }
    }

    /// 先收集命中的图块，再按覆盖范围选择要绘制的分辨率。
    pub fn raster(
        &mut self,
        cache: &mut Cache,
        mut paint: impl FnMut(usize, Rect, Option<&Pixels>),
    ) {
        let Some(book) = &self.book else { return };
        let port = &mut self.port;
        let clip = port.clip;
        let extra = clip.h / 2.;
        let top = if port.down { clip.y } else { clip.y - extra };
        let bottom = if port.down {
            clip.bottom() + extra
        } else {
            clip.bottom()
        };
        let side = if self.spec.file { TILE } else { INLINE };
        let dpr = port.dpr;
        // 可见图块留出边界与预取空间，防止高分辨率视口连续逐出自身图块。
        let area = f64::from(clip.w) * f64::from(clip.h);
        let density = f64::from(dpr.min(self.density)).min(((TOTAL / 8) as f64 / area).sqrt());
        let exact = port.scale * density;
        let raster = &mut self.raster;
        if exact != port.current {
            port.previous = port.stable;
            port.current = exact;
        }
        if port.settle.is_none() {
            port.stable = exact
        }
        raster.local.clear();
        (raster.waiting, raster.broken) = (false, false);
        port.scene.clear();
        port.visible.clear();
        let mut drawn = 0;
        let ready = &mut raster.ready;
        let mut remaining = 512;
        let first = port.first(book, top);
        for i in first..book.pages.len().min(first + 64) {
            let page = port.rect(book, i);
            if page.y >= bottom {
                break;
            }
            let seen = page.bottom() > clip.y && page.y < clip.bottom();
            if seen {
                port.visible.push(i);
                if self.live.is_some() {
                    port.scene.push((None, page));
                }
                paint(i, page, None);
            }
            let p = book.pages[i];
            let longest = p.width.max(p.height);
            let edge = if self.spec.vector && !self.spec.raster {
                winc_preview::svg::MAX_EDGE
            } else {
                PIXEL
            };
            let sharp = exact.min(f64::from(edge) / longest);
            let coarse = sharp.min(f64::from(side) / longest);
            let size = |scale: f64| {
                [p.width, p.height].map(|v| (v * scale).round().clamp(1., f64::from(PIXEL)) as u32)
            };
            ready.clear();
            let mut complete = true;
            let mut covered = false;
            let mut sharp_start = 0;
            let coarse_only = size(sharp) == size(coarse);
            let mut fallback = None;
            for (pass, scale) in [coarse, port.previous, sharp].into_iter().enumerate() {
                if pass == 1 && (!seen || scale <= coarse || size(scale) == size(sharp)) {
                    continue;
                }
                if pass == 2 {
                    if coarse_only {
                        continue;
                    }
                    sharp_start = ready.len();
                    if port.settle.is_some() {
                        raster.waiting |= seen;
                        complete = false;
                        continue;
                    }
                }
                if page.w <= 0.0 || page.h <= 0.0 {
                    continue;
                }
                let size = size(scale);
                let [w, h] = size;
                let grid = |offset: f32, len: f32, n: u32| {
                    ((offset / len * n as f32).max(0.) as u32 / n.min(side)) * n.min(side)
                };
                let x0 = grid(clip.x - page.x, page.w, w);
                let y0 = grid((if pass == 1 { clip.y } else { top }) - page.y, page.h, h);
                let mut checked = 0;
                'rows: for y in (y0..h).step_by(side as usize) {
                    for x in (x0..w).step_by(side as usize) {
                        checked += 1;
                        if checked > 256 || remaining == 0 {
                            complete = false;
                            break 'rows;
                        }
                        remaining -= 1;
                        let tile = Tile {
                            snapshot: self.snapshot,
                            index: i,
                            size,
                            rect: [x, y, side.min(w - x), side.min(h - y)],
                        };
                        let dst = tile.destination(page, dpr);
                        if dst.y >= bottom {
                            break 'rows;
                        }
                        if dst.x >= clip.right() {
                            break;
                        }
                        let hit = dst.intersect(clip);
                        let visible = hit.w > 0. && hit.h > 0.;
                        if cache.items.contains_key(&tile) {
                            if visible {
                                ready.push((tile, dst));
                                covered = true;
                            }
                            continue;
                        }
                        if pass == 2 && visible {
                            complete = false
                        }
                        if pass == 0 && !coarse_only {
                            fallback = Some(tile)
                        }
                        let failed = raster.failed.iter().any(|(t, _)| *t == tile);
                        if visible && (pass == 2 || pass == 0 && coarse_only) {
                            if failed || !self.spec.raster && raster.unsupported.contains(&i) {
                                raster.broken = true;
                            } else {
                                raster.waiting = true;
                            }
                        }
                        if pass == 1 || failed {
                            continue;
                        }
                        let distance = (dst.x + dst.w / 2. - clip.x - clip.w / 2.).abs()
                            + (dst.y + dst.h / 2. - clip.y - clip.h / 2.).abs();
                        let priority = distance
                            + if !visible {
                                1e8
                            } else if pass == 0 && !covered {
                                0.
                            } else {
                                1e6
                            };
                        let at = raster.local.partition_point(|d| d.priority <= priority);
                        if at < 64 {
                            if raster.local.len() == 64 {
                                raster.local.pop();
                            }
                            raster.local.insert(
                                at,
                                Demand {
                                    tile,
                                    scale,
                                    dpr,
                                    priority,
                                },
                            );
                        }
                    }
                }
            }
            // 精细图块覆盖视口时只绘制一层，透明区域不会叠加旧像素。
            if complete && let Some(tile) = fallback {
                raster.local.retain(|d| d.tile != tile)
            }
            for &(tile, dst) in ready.iter().skip(if complete { sharp_start } else { 0 }) {
                if drawn >= 256 {
                    return;
                }
                if let Some(entry) = cache.items.get_mut(&tile) {
                    if tile.size == size(sharp) {
                        entry.used = cache.frame;
                    }
                    if self.live.is_some() {
                        port.scene.push((Some(tile), dst));
                    }
                    drawn += 1;
                    paint(i, dst, Some(&entry.pixels));
                }
            }
        }
    }
}
