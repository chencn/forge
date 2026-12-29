//! 按页校验标量偏移和字素边界。逻辑顺序用于复制，视觉位置用于命中和高亮。

use super::*;
use std::collections::HashSet;
use unicode_segmentation::UnicodeSegmentation;

const CACHE_BYTES: usize = 16 << 20;
const GEOMETRY_BYTES: usize = 13 << 20;
const MAX_LAYERS: usize = 128;

mod search;
pub(super) use search::{CopyJob, Query, Work};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Key {
    pub index: usize,
    pub start: usize,
    pub geometry: bool,
}

#[derive(Clone, PartialEq)]
pub(super) enum Link {
    /// 由插件处理的页面内链接。
    Id(Arc<str>),
    Url(Arc<str>),
    Page(usize, f32, f32),
}

pub(super) struct Glyph {
    pub start: usize,
    pub end: usize,
    pub line: u64,
    pub bounds: Rect,
    pub vertical: bool,
    pub reverse: bool,
}

type Point = (usize, usize);
pub(super) type Selection = (Point, Point);

#[derive(Default)]
pub(super) struct State {
    pub selection: Option<Selection>,
    pub partial: Option<(Key, Box<Layer>)>,
    unavailable: HashSet<usize>,
    pub copy: Option<CopyJob>,
    pub query: Option<Query>,
    pub urgent: Option<usize>,
    pub epoch: u64,
    pub search_id: u64,
}

#[derive(Default)]
pub(super) struct Layer {
    pub raw: String,
    pub offsets: Vec<u32>,
    pub glyphs: Vec<Glyph>,
    pub links: Vec<(Rect, Link)>,
    geometry: bool,
    next: Option<usize>,
    rounds: usize,
    bytes: usize,
    order: Vec<usize>,
    bottom: Vec<f32>,
    last_target: Option<usize>,
}

fn offset(value: Option<&Json>) -> Option<usize> {
    messages::integer(value, 0., TEXT as f64).map(|v| v as usize)
}

fn coord(v: &Json) -> Option<f32> {
    v.as_number()
        .filter(|n| n.abs() <= SIDE * 2.)
        .map(|n| n as f32)
}

fn quad(v: &Json) -> Option<[f32; 8]> {
    let a = v.as_array()?;
    if a.len() != 8 {
        return None;
    }
    let mut q = [0.; 8];
    for (x, v) in q.iter_mut().zip(a) {
        *x = coord(v)?;
    }
    Some(q)
}

fn bounds(q: [f32; 8]) -> Option<Rect> {
    let (mut x, mut y, mut u, mut v) = (q[0], q[1], q[0], q[1]);
    for [a, b] in q.as_chunks::<2>().0 {
        x = x.min(*a);
        y = y.min(*b);
        u = u.max(*a);
        v = v.max(*b);
    }
    (x < u && y < v).then_some(Rect::new(x, y, u - x, v - y))
}

fn cluster(v: &[Json], q: [f32; 8]) -> Option<Rect> {
    match v {
        [_, points] => bounds(quad(points)?),
        [_, a, b] => {
            let (a, b) = (coord(a)?, coord(b)?);
            let (dx, dy) = (q[2] - q[0], q[3] - q[1]);
            let length = dx.hypot(dy);
            if length == 0. || a > b {
                return None;
            }
            let (x, y) = (dx / length, dy / length);
            bounds([
                q[0] + x * a,
                q[1] + y * a,
                q[0] + x * b,
                q[1] + y * b,
                q[6] + x * b,
                q[7] + y * b,
                q[6] + x * a,
                q[7] + y * a,
            ])
        }
        _ => None,
    }
}

impl Layer {
    /// 按标量偏移拼接分块，收到末块后建立空间索引。
    pub fn extend(&mut self, v: &Json, k: Key, pages: usize) -> Option<()> {
        if offset(v.get("start"))? != k.start || self.offsets.len() != k.start || self.rounds >= 256
        {
            return None;
        }
        self.rounds += 1;
        let text = v.get("text")?.as_str()?;
        if text.len() + self.raw.len() > TEXT {
            return None;
        }
        let base = self.raw.len();
        self.offsets
            .extend(text.char_indices().map(|(i, _)| (i + base) as u32));
        self.raw.push_str(text);
        let end = self.offsets.len();
        self.next = match v.get("next")? {
            Json::Null => None,
            n if end > k.start && offset(Some(n))? == end => Some(end),
            _ => return None,
        };
        self.geometry = k.geometry && (k.start == 0 || self.geometry);
        if self.geometry {
            let mut last = k.start;
            for r in v.get("runs")?.as_array()? {
                let mut start = offset(r.get("start"))?;
                let limit = offset(r.get("end"))?;
                if start < last || limit > end || limit <= start {
                    return None;
                }
                let direction = r.get("direction")?.as_str()?;
                let vertical = matches!(direction, "ttb" | "btt");
                if !vertical && !matches!(direction, "ltr" | "rtl") {
                    return None;
                }
                let reverse = matches!(direction, "rtl" | "btt");
                let line = messages::integer(r.get("line"), 0., messages::MAX_INTEGER)?;
                messages::integer(r.get("level"), 0., 255.)?;
                let q = quad(r.get("quad")?)?;
                bounds(q)?;
                for c in r.get("clusters")?.as_array()? {
                    let a = c.as_array()?;
                    let end = offset(a.first())?;
                    if end <= start || end > limit || self.glyphs.len() >= CLUSTERS {
                        return None;
                    }
                    // 零宽字符保留逻辑偏移，不参与命中。
                    if let [_, a, b] = a
                        && coord(a)? == coord(b)?
                    {
                        start = end;
                        continue;
                    }
                    self.glyphs.push(Glyph {
                        start,
                        end,
                        line,
                        bounds: cluster(a, q)?,
                        vertical,
                        reverse,
                    });
                    start = end;
                }
                if start != limit {
                    return None;
                }
                last = limit;
            }
            for l in v.get("links").map_or(Some(&[][..]), Json::as_array)? {
                let (a, b) = (offset(l.get("start"))?, offset(l.get("end"))?);
                if a < k.start || a > b || b > end || self.links.len() >= LINKS {
                    return None;
                }
                let rect = bounds(quad(l.get("quad")?)?)?;
                let t = l.get("target")?;
                let link = match t.get("kind")?.as_str()? {
                    "id" => {
                        let Some(id) = t
                            .get("id")
                            .and_then(Json::as_str)
                            .filter(|s| messages::valid_id(s))
                        else {
                            continue;
                        };
                        self.bytes += id.len() + 32;
                        Link::Id(Arc::from(id))
                    }
                    "url" => {
                        let s = t.get("url")?.as_str()?;
                        if s.chars().count() > 2048
                            || s.chars().any(char::is_control)
                            || !crate::system::openable_url(s)
                        {
                            continue;
                        }
                        self.bytes += s.len() + 32;
                        Link::Url(Arc::from(s))
                    }
                    "page" => {
                        let t = t.get("position").unwrap_or(t);
                        let index =
                            messages::integer(t.get("index"), 0., pages.checked_sub(1)? as f64)?
                                as usize;
                        self.last_target = self.last_target.max(Some(index));
                        Link::Page(index, coord(t.get("x")?)?, coord(t.get("y")?)?)
                    }
                    _ => continue,
                };
                self.links.push((rect, link));
            }
        }
        if self.cost() > GEOMETRY_BYTES {
            self.text_only();
        }
        if self.next.is_none() {
            self.offsets.push(self.raw.len() as u32);
            self.offsets.shrink_to_fit();
            self.raw.shrink_to_fit();
            // 按完整页的字素边界向外对齐，合并跨区块或跨文字段的重叠范围。
            let mut boundaries = self.raw.graphemes(true).map(|g| g.chars().count());
            let (mut left, mut right) = (0, 0);
            for glyph in &mut self.glyphs {
                while right <= glyph.start {
                    left = right;
                    right += boundaries.next()?;
                }
                glyph.start = left;
                while right < glyph.end {
                    left = right;
                    right += boundaries.next()?;
                }
                glyph.end = right;
            }
            self.glyphs.dedup_by(|next, prev| {
                if next.start >= prev.end {
                    return false;
                }
                prev.end = next.end;
                prev.bounds = enclosing(prev.bounds, next.bounds);
                true
            });
            self.order = (0..self.glyphs.len()).collect();
            self.order.sort_unstable_by(|&a, &b| {
                let x = &self.glyphs[a];
                let y = &self.glyphs[b];
                x.bounds
                    .y
                    .total_cmp(&y.bounds.y)
                    .then(x.line.cmp(&y.line))
                    .then_with(|| x.bounds.x.total_cmp(&y.bounds.x))
            });
            let mut bottom = f32::NEG_INFINITY;
            for &i in &self.order {
                bottom = bottom.max(self.glyphs[i].bounds.bottom());
                self.bottom.push(bottom);
            }
            if self.cost() > GEOMETRY_BYTES {
                self.text_only();
            }
        }
        Some(())
    }

    fn text_only(&mut self) {
        self.geometry = false;
        self.glyphs = Vec::new();
        self.links = Vec::new();
        self.order = Vec::new();
        self.bottom = Vec::new();
        self.last_target = None;
        self.bytes = 0;
    }

    fn cost(&self) -> usize {
        self.bytes
            + self.raw.capacity()
            + self.offsets.capacity() * 4
            + self.glyphs.capacity() * size_of::<Glyph>()
            + self.links.capacity() * size_of::<(Rect, Link)>()
            + self.order.capacity() * size_of::<usize>()
            + self.bottom.capacity() * 4
            + 256
    }

    /// 将逻辑标量偏移转换为字节偏移。
    pub fn byte(&self, n: usize) -> Option<usize> {
        Some(*self.offsets.get(n)? as usize)
    }
    /// 返回当前页的标量总数。
    pub fn count(&self) -> usize {
        self.offsets.len().saturating_sub(1)
    }

    /// 截取跨页选区落在当前页内的部分，超出页尾的位置按页尾计算。
    pub fn slice(&self, index: usize, (a, b): Selection) -> Option<&str> {
        let start = if index == a.0 { a.1 } else { 0 };
        let end = if index == b.0 { b.1 } else { usize::MAX };
        let at = |n: usize| self.byte(n.min(self.count()));
        self.raw.get(at(start)?..at(end)?)
    }

    fn visible(&self, top: f32, bottom: f32) -> impl Iterator<Item = &Glyph> {
        let start = self.bottom.partition_point(|&y| y < top);
        self.order[start..]
            .iter()
            .map(|&i| &self.glyphs[i])
            .take_while(move |g| g.bounds.y <= bottom)
    }

    /// 在纵向索引附近有界搜索距离最近的字形。
    pub fn nearest(&self, x: f32, y: f32) -> Option<&Glyph> {
        let distance = |g: &Glyph| {
            let r = g.bounds;
            let dx = x - x.clamp(r.x, r.right());
            let dy = y - y.clamp(r.y, r.bottom());
            if g.vertical {
                dx.abs() * 4. + dy.abs()
            } else {
                dy.abs() * 4. + dx.abs()
            }
        };
        let at = self.order.partition_point(|&i| self.glyphs[i].bounds.y < y);
        self.order[at.saturating_sub(2048)..]
            .iter()
            .take(4096)
            .map(|&i| &self.glyphs[i])
            .min_by(|a, b| distance(a).total_cmp(&distance(b)))
    }
}

#[derive(Default)]
pub(super) struct Layers {
    items: HashMap<(u64, usize), (u64, Arc<Layer>)>,
    visible: Vec<(u64, usize)>,
    protected: HashSet<(u64, usize)>,
    deferred: HashSet<(u64, usize)>,
    bytes: usize,
}

impl Layers {
    /// 可见集合改变后重新分配几何额度，另留两个完整正文层的空间。
    pub(super) fn reserve(&mut self, mounts: &[Mount]) {
        let visible = mounts
            .iter()
            .filter(|m| m.shown)
            .flat_map(|m| m.visible.iter().map(move |&i| (m.snapshot, i)));
        if visible.clone().eq(self.visible.iter().copied()) {
            return;
        }
        self.visible.clear();
        self.visible.extend(visible);
        self.protected.clear();
        self.protected.extend(self.visible.iter().copied());
        self.deferred.clear();
    }

    /// 复用文字层前核对内部链接仍指向有效页号。
    pub(super) fn migrate(
        &mut self,
        old: u64,
        new: u64,
        same: impl Fn(usize) -> Option<usize>,
        pages: usize,
    ) {
        let keys: Vec<_> = self
            .items
            .iter()
            .filter_map(|(&(s, i), (_, l))| {
                (s == old && l.last_target.is_none_or(|j| j < pages)).then_some(())?;
                Some((i, same(i)?))
            })
            .collect();
        for (i, index) in keys {
            if let Some(entry) = self.items.remove(&(old, i)) {
                self.items.insert((new, index), entry);
            }
        }
    }

    /// 按快照和页号查找已经完成的文字层。
    pub fn get(&self, m: &Mount, index: usize) -> Option<&Arc<Layer>> {
        self.items.get(&(m.snapshot, index)).map(|(_, layer)| layer)
    }
    /// 清除指定快照占用的文字缓存。
    pub fn forget(&mut self, snapshot: u64) {
        self.deferred.retain(|&(s, _)| s != snapshot);
        self.items.retain(|&(s, _), (_, l)| {
            if s == snapshot {
                self.bytes -= l.cost();
                false
            } else {
                true
            }
        })
    }
    fn insert(&mut self, snapshot: u64, i: usize, mut l: Box<Layer>) {
        if let Some((_, old)) = self.items.remove(&(snapshot, i)) {
            self.bytes -= old.cost()
        }
        let pinned = |k: &(u64, usize), layer: &Layer| layer.geometry && self.protected.contains(k);
        let mut geometry = 0;
        let mut count = 0;
        let mut reserved = 0;
        let mut visible = 0;
        if l.geometry {
            for (key, (_, layer)) in &self.items {
                if layer.geometry {
                    geometry += layer.cost();
                    count += 1;
                    if pinned(key, layer) {
                        reserved += layer.cost();
                        visible += 1;
                    }
                }
            }
            if reserved + l.cost() > GEOMETRY_BYTES || visible >= MAX_LAYERS - 2 {
                self.deferred.insert((snapshot, i));
                l.text_only();
            }
        }
        loop {
            let trim_geometry =
                l.geometry && (geometry + l.cost() > GEOMETRY_BYTES || count >= MAX_LAYERS - 2);
            if !trim_geometry
                && self.items.len() < MAX_LAYERS
                && self.bytes + l.cost() <= CACHE_BYTES
            {
                break;
            }
            let Some((&key, _)) = self
                .items
                .iter()
                .filter(|(key, (_, layer))| {
                    (!trim_geometry || layer.geometry) && !pinned(key, layer)
                })
                .min_by_key(|(_, e)| e.0)
            else {
                return;
            };
            if let Some((_, old)) = self.items.remove(&key) {
                self.bytes -= old.cost();
                if l.geometry && old.geometry {
                    count -= 1;
                    geometry -= old.cost();
                }
            }
        }
        self.bytes += l.cost();
        self.items.insert((snapshot, i), (serial(), Arc::from(l)));
    }
}

impl Mount {
    /// 按阅读顺序返回非空选区。
    pub fn range(&self) -> Option<Selection> {
        self.text
            .selection
            .and_then(|(a, b)| (a != b).then_some((a.min(b), a.max(b))))
    }

    /// 优先完成分块、复制与查找，再请求可见页的几何信息。
    pub fn layer_need(&self, layers: &Layers) -> Option<Key> {
        let book = self.book.as_ref()?;
        if !book.text && !book.links {
            return None;
        }
        if let Some((k, _)) = &self.text.partial {
            return Some(*k);
        }
        let want = |i, geometry| {
            !self.text.unavailable.contains(&i)
                && layers.get(self, i).is_none_or(|l| geometry && !l.geometry)
        };
        let explicit = self
            .text
            .copy
            .as_ref()
            .map(|c| c.index)
            .into_iter()
            .chain(self.text.query.as_ref().and_then(Query::needed))
            .find(|&i| want(i, false));
        if let Some(index) = explicit {
            return Some(Key {
                index,
                start: 0,
                geometry: false,
            });
        }
        let index = self
            .text
            .urgent
            .into_iter()
            .chain(self.visible.iter().copied())
            .find(|&i| want(i, true) && !layers.deferred.contains(&(self.snapshot, i)))?;
        Some(Key {
            index,
            start: 0,
            geometry: true,
        })
    }

    /// 保留尚未完成的页，仅在收到末块后发布。
    pub fn accept(&mut self, layer: Box<Layer>, k: Key, layers: &mut Layers) {
        if k.geometry && layer.next.is_none() && self.text.urgent == Some(k.index) {
            self.text.urgent = None
        }
        if let Some(start) = layer.next {
            self.text.partial = Some((Key { start, ..k }, layer));
        } else {
            self.text.epoch = serial();
            if k.geometry && !layer.geometry {
                layers.deferred.insert((self.snapshot, k.index));
            }
            layers.insert(self.snapshot, k.index, layer);
        }
    }

    /// 记录无法读取的页面，避免反复请求。
    pub fn unavailable(&mut self, k: Key, app: &mut App) {
        if self.text.unavailable.is_empty() {
            app.notify(NoticeKind::Error, t!("plugin-view-text"))
        }
        self.text.unavailable.insert(k.index);
        self.text.partial = None;
    }

    /// 仅标记可见区域内的选区和查找结果。
    pub fn highlights(&self, layers: &mut Layers, mut mark: impl FnMut(Rect, bool, bool)) {
        let Some(book) = &self.book else { return };
        let scale = self.port.scale as f32;
        let mut budget = 2048;
        let mut inspected = CLUSTERS;
        let mut cursor = 0;
        for &i in &self.port.visible {
            let Some((used, l)) = layers.items.get_mut(&(self.snapshot, i)) else {
                continue;
            };
            *used = serial();
            let range = self.range();
            let page = self.port.rect(book, i);
            if let Some((index, n, link)) = &self.port.link
                && *index == i
                && let Some((r, target)) = l.links.get(*n)
                && target == link
            {
                mark(
                    Rect::new(
                        page.x + r.x * scale,
                        page.y + r.y * scale,
                        r.w * scale,
                        r.h * scale,
                    ),
                    false,
                    true,
                );
            }
            if range.is_none() && self.text.query.is_none() {
                continue;
            }
            let mut pending: Option<(Rect, u64, bool, bool, bool)> = None;
            for g in l
                .visible(
                    (self.port.clip.y - page.y) / scale,
                    (self.port.clip.bottom() - page.y) / scale,
                )
                .take(inspected)
            {
                inspected -= 1;
                let selected = range.is_some_and(|(a, b)| a < (i, g.end) && (i, g.start) < b);
                let found = self
                    .text
                    .query
                    .as_ref()
                    .and_then(|q| q.hit(i, g, &mut cursor));
                if selected || found.is_some() {
                    let r = g.bounds;
                    let current = found == Some(true);
                    if let Some((prev, line, vertical, sel, hit)) = &mut pending
                        && (*line, *vertical, *sel, *hit) == (g.line, g.vertical, selected, current)
                        && adjacent(*prev, r, g.vertical)
                    {
                        *prev = enclosing(*prev, r);
                        continue;
                    }
                    if let Some((p, _, _, s, h)) =
                        pending.replace((r, g.line, g.vertical, selected, current))
                    {
                        mark(
                            Rect::new(
                                page.x + p.x * scale,
                                page.y + p.y * scale,
                                p.w * scale,
                                p.h * scale,
                            ),
                            s,
                            h,
                        );
                        budget -= 1;
                        if budget == 0 {
                            return;
                        }
                    }
                }
            }
            if let Some((p, _, _, s, h)) = pending {
                mark(
                    Rect::new(
                        page.x + p.x * scale,
                        page.y + p.y * scale,
                        p.w * scale,
                        p.h * scale,
                    ),
                    s,
                    h,
                );
                budget -= 1;
                if budget == 0 {
                    return;
                }
            }
        }
    }
}

/// 页面换序后复制仍取对应正文，尺寸变化或链接目标消失时不沿用旧层。
#[test]
fn reordered_pages_keep_only_matching_text_and_valid_targets() {
    let spec = declaration(
        &Json::object([
            ("version", number(1)),
            ("formats", Json::Array(vec![string("rgbaBase64")])),
            (
                "features",
                Json::Array(vec![string("text"), string("links")]),
            ),
        ]),
        |_| None,
    )
    .unwrap();
    let page = |stamp: &str, w| {
        Json::object([
            ("width", number(w)),
            ("height", number(100)),
            ("stamp", string(stamp)),
        ])
    };
    let book = |pages| Book::read(&Json::object([("pages", Json::Array(pages))]), &spec).unwrap();
    let old = book(vec![
        page("甲", 10),
        page("乙", 10),
        page("丙", 10),
        page("丁", 10),
    ]);
    let new = book(vec![page("乙", 20), page("丙", 10), page("甲", 10)]);
    let mut layers = Layers::default();
    for (i, raw) in ["甲", "乙", "丙"].into_iter().enumerate() {
        layers.insert(
            1,
            i,
            Box::new(Layer {
                raw: raw.into(),
                offsets: vec![0, 3],
                geometry: true,
                last_target: (i == 2).then_some(3),
                ..Layer::default()
            }),
        );
    }
    layers.migrate(1, 2, |i| old.unchanged(&new, i), new.pages.len());
    layers.forget(1);
    assert_eq!(layers.items.len(), 1);
    assert_eq!(
        layers.items[&(2, 2)].1.slice(2, ((2, 0), (2, 1))),
        Some("甲")
    );
}

fn enclosing(a: Rect, b: Rect) -> Rect {
    let x = a.x.min(b.x);
    let y = a.y.min(b.y);
    Rect::new(
        x,
        y,
        a.right().max(b.right()) - x,
        a.bottom().max(b.bottom()) - y,
    )
}

fn adjacent(a: Rect, b: Rect, vertical: bool) -> bool {
    let gap_x = a.x.max(b.x) - a.right().min(b.right());
    let gap_y = a.y.max(b.y) - a.bottom().min(b.bottom());
    if vertical {
        gap_x < 0. && gap_y <= a.w.min(b.w) * 0.25
    } else {
        gap_y < 0. && gap_x <= a.h.min(b.h) * 0.25
    }
}
