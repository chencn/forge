//! 批注与纸张共用裁剪区。缓存已完成的绘制，只追加笔迹尾部。

use super::*;
use cpui_render::{Capture, Color, Font, Frame, LineCap, LineJoin, Path, Stroke, StrokeStyle};
use objects::Point;
use unicode_segmentation::UnicodeSegmentation;
mod caption;
mod ink;
pub(super) use caption::Layout;

/// 文字批注中不能留在行尾的开始标点。
const OPENING: &str = "（［｛《〈【〔〖「『“‘([{";
/// 文字批注中不能放在行首的结束标点。
const CLOSING: &str = "，。！？：；、％）］｝》〉】〕〗」』”’…,.!?:%)]}";

#[derive(Default)]
pub(super) struct Cache {
    view: u64,
    area: Rect,
    x: f64,
    y: f64,
    scale: f64,
    prefix: usize,
    pixels: Capture,
    grid: ink::Grid,
}

impl Cache {
    /// 将批注网格推进到下一绘制代次。
    pub(super) fn advance(&mut self) {
        self.grid.advance();
    }
    pub fn forget(&mut self, view: u64, snapshot: u64) {
        if self.view == view || self.view == 0 {
            self.pixels = Default::default();
            self.invalidate(view);
        }
        self.grid.forget(snapshot);
    }
    pub fn invalidate(&mut self, view: u64) {
        if self.view == view {
            self.view = 0;
            self.prefix = 0
        }
    }
}

struct Canvas<'a, 'b> {
    frame: &'a mut Frame<'b>,
    page: Rect,
    clip: Rect,
    scale: f64,
}
impl Canvas<'_, '_> {
    fn pos(&self, (x, y): Point) -> (f32, f32) {
        (
            self.page.x + (x * self.scale) as f32,
            self.page.y + (y * self.scale) as f32,
        )
    }
    fn bounds(&self, mark: &Mark, delta: Point) -> Rect {
        let [x, y, w, h] = mark.rect;
        let (x, y) = self.pos((x + delta.0, y + delta.1));
        Rect::new(x, y, (w * self.scale) as f32, (h * self.scale) as f32)
    }
    /// 当前缩放下的线宽，文字批注为字号。
    fn weight(&self, m: &Mark) -> f32 {
        (m.weight * self.scale).clamp(0.5, 2048.) as f32
    }
    fn draw(&mut self, m: &Mark, delta: Point, range: std::ops::Range<usize>) {
        let r = self.bounds(m, delta);
        let width = self.weight(m);
        let hit = r.inset(-width, -width).intersect(self.clip);
        if hit.w <= 0. || hit.h <= 0. {
            return;
        }
        let c = Color::hex(m.rgb).alpha(m.opacity as f32);
        let clip = self.clip;
        if m.kind == "text" {
            let look = caption::Lettering::new(self.frame, width);
            let clip = clip.intersect(r);
            let mut y = r.y;
            for paragraph in m.text.split('\n') {
                let more = caption::wrap(self.frame, look.font, paragraph, r.w, |frame, line| {
                    let at = (r.x, y + look.ascent);
                    frame.text(look.font, at, &paragraph[line], c, clip);
                    y += look.line;
                    y <= clip.bottom()
                });
                if !more {
                    break;
                }
            }
            return;
        }
        use Stroke::Line;
        let mut parts = [Line(0., 0., 0., 0.); 64];
        if m.kind == "ellipse" {
            let (x, y) = (r.x + r.w / 2., r.y + r.h / 2.);
            let mut p = (x + r.w / 2., y);
            for (i, l) in parts.iter_mut().enumerate() {
                let (sin, cos) = ((i + 1) as f32 * std::f32::consts::TAU / 64.).sin_cos();
                let next = (x + cos * r.w / 2., y + sin * r.h / 2.);
                *l = Line(p.0, p.1, next.0, next.1);
                p = next
            }
            self.frame.stroke(&parts, width, c, clip);
        } else if m.kind == "rectangle" {
            let (x, y, u, v) = (r.x, r.y, r.right(), r.bottom());
            self.frame.stroke(
                &[
                    Line(x, y, u, y),
                    Line(u, y, u, v),
                    Line(u, v, x, v),
                    Line(x, v, x, y),
                ],
                width,
                c,
                clip,
            );
        } else {
            let samples = &m.samples[range];
            if samples.is_empty() {
                return;
            }
            let mut last = self.pos((samples[0].0 + delta.0, samples[0].1 + delta.1));
            if samples.len() == 1 {
                self.frame.rect_clipped(
                    Rect::new(last.0 - width / 2., last.1 - width / 2., width, width),
                    width / 2.,
                    c,
                    clip,
                );
                return;
            }
            if m.stroke() {
                let mut path = Path::new();
                let mut prev_bucket = None;
                let flush = |frame: &mut Frame<'_>, path: &mut Path, bucket: usize| {
                    let w = width * (bucket + 1) as f32 / 10.;
                    let style = StrokeStyle::new(w)
                        .cap(LineCap::Round)
                        .join(LineJoin::Round);
                    frame.stroke_path(path, style, c, clip);
                    *path = Path::new();
                };
                for &(x, y, p) in &samples[1..] {
                    let (u, v) = self.pos((x + delta.0, y + delta.1));
                    let i = if m.kind == "highlighter" {
                        9
                    } else {
                        (p.unwrap_or(1.) * 10.).round().clamp(1., 10.) as usize - 1
                    };
                    if prev_bucket != Some(i) {
                        if let Some(old) = prev_bucket {
                            flush(self.frame, &mut path, old);
                        }
                        path.move_to(last.0, last.1);
                        prev_bucket = Some(i);
                    }
                    path.line_to(u, v);
                    last = (u, v);
                }
                if let Some(old) = prev_bucket {
                    flush(self.frame, &mut path, old);
                }
                return;
            }
            let mut n = 0;
            for &(x, y, _) in &samples[1..] {
                let (u, v) = self.pos((x + delta.0, y + delta.1));
                let (a, b) = last;
                parts[n] = Line(a, b, u, v);
                n += 1;
                if m.kind == "arrow" {
                    let (dx, dy) = (u - a, v - b);
                    let k = (8f32.max(width * 4.) / dx.hypot(dy).max(0.01)).min(0.45);
                    for sign in [-0.5, 0.5] {
                        parts[n] = Line(u, v, u - (dx + sign * dy) * k, v - (dy - sign * dx) * k);
                        n += 1
                    }
                }

                last = (u, v);
            }
            if n != 0 {
                self.frame.stroke(&parts[..n], width, c, clip)
            }
        }
    }
    fn handles(&mut self, m: &Mark, d: Point, c: Color) {
        let r = self.bounds(m, d).inset(-3., -3.);
        let (x, y, u, v) = (r.x, r.y, r.right(), r.bottom());
        outline(self.frame, r, c, self.clip);
        for (x, y) in [(x, y), (u, y), (u, v), (x, v)] {
            self.frame
                .rect_clipped(Rect::new(x - 3., y - 3., 6., 6.), 1., c, self.clip)
        }
    }
}

/// 沿 `r` 的边缘绘制细线边框。
fn outline(frame: &mut Frame<'_>, r: Rect, c: Color, clip: Rect) {
    use Stroke::Line;
    let (x, y, u, v) = (r.x, r.y, r.right(), r.bottom());
    let lines = [
        Line(x, y, u, y),
        Line(u, y, u, v),
        Line(u, v, x, v),
        Line(x, v, x, y),
    ];
    frame.stroke(&lines, 1., c, clip);
}

impl App {
    pub(crate) fn ink_toolbar(&mut self, doc: DocumentId, id: &str) -> Option<(u64, Toolbar)> {
        let busy = self.page_request_pending(doc);
        let m = self
            .views_mut()?
            .mounts
            .iter_mut()
            .find(|m| m.doc == doc && &*m.id == id && !m.retired)?;
        let e = m.edit.as_mut()?;
        if let Some(book) = &m.book {
            e.bar.show_zoom(m.port.zoom, book.zoom_range());
            let current = m.port.first(book, m.port.area.y + m.port.area.h * 0.5);
            e.bar.show_page(current + 1, book.pages.len());
        }
        e.bar.undo = e.history.undo || !e.queue.is_empty();
        e.bar.redo = e.history.redo;
        e.bar.busy = busy;
        e.bar.dirty = e.history.dirty || e.pending();
        e.bar.locked = m.failed || e.uncertain || e.revert.is_some();
        Some((m.view, e.bar.clone()))
    }

    /// 绘制视图 `view` 的批注，`active` 表示正在输入的文字批注有键盘焦点，`background` 表示绘制
    /// 的是后台窗格。
    pub(crate) fn paint_ink(
        &mut self,
        view: u64,
        frame: &mut Frame<'_>,
        (active, background): (bool, bool),
    ) {
        let accent = self.palette.accent;
        let Some(tasks) = self.page_painting() else {
            return;
        };
        let Some(v) = self.views_mut() else { return };
        let Some(m) = v.mounts.iter_mut().find(|m| m.view == view) else {
            return;
        };
        let (Some(book), Some(e)) = (&m.book, m.edit.as_mut()) else {
            return;
        };
        let port = &m.port;
        let cache = &mut v.ink;
        let clip = port.clip;
        let stroke = e
            .drag
            .as_ref()
            .filter(|d| !d.moving && !d.erase && d.mark.stroke());
        let count = stroke.map_or(0, |d| d.mark.samples.len());
        let tiled = e.layers.values().map(|l| l.bytes).sum::<usize>() > 65536;
        let density = port.dpr.min(v.density);
        let keep = count >= 65
            && !tiled
            && stroke.is_none_or(|d| d.mark.opacity >= 1.0)
            && clip.w * clip.h * port.dpr * port.dpr <= 6_000_000.
            && m.text.query.is_none()
            && m.text.selection.is_none()
            && m.port.link.is_none()
            && e.drag.as_ref().is_none_or(|d| !d.moving && !d.erase);
        let reuse = keep
            && cache.view == view
            && cache.scale == port.scale
            && cache.area == port.area
            && cache.x == port.x
            && cache.y == port.y
            && cache.prefix <= count
            && cache.pixels.covers(clip, port.dpr);
        if reuse {
            frame.restore(&cache.pixels, accent.alpha(0.))
        } else {
            cache.view = 0;
            cache.prefix = 0
        }
        let end = count.saturating_sub(1) / 64 * 64;
        let mut input = None;
        for &i in &port.visible {
            let page = port.rect(book, i);
            let mut canvas = Canvas {
                frame,
                page,
                clip: page.intersect(clip),
                scale: port.scale,
            };
            if let Some(c) = e.caption.as_ref().filter(|c| c.index == i) {
                let place = (canvas.bounds(&c.mark, (0., 0.)), canvas.clip);
                input = Some((place, canvas.weight(&c.mark)));
            }
            if !reuse {
                if let Some(l) = e.layers.get(&i) {
                    if tiled && page.w > 0.0 && page.h > 0.0 {
                        let density = density.min(PIXEL as f32 / page.w.max(page.h));
                        cache
                            .grid
                            .draw(&mut canvas, &tasks, e, l, (m.snapshot, i), density);
                    } else {
                        for item in &l.items {
                            let hidden = e.drag.as_ref().is_some_and(|d| d.mark.id == item.id)
                                || e.caption.as_ref().is_some_and(|c| c.mark.id == item.id)
                                || e.queue
                                    .iter()
                                    .any(|op| op.mark.as_ref().is_some_and(|m| m.id == item.id));
                            if !hidden {
                                canvas.draw(item, (0., 0.), 0..item.samples.len())
                            }
                        }
                    }
                }
                for op in e
                    .queue
                    .iter()
                    .filter(|op| op.index == i && op.kind != "remove")
                {
                    if let Some(m) = &op.mark {
                        canvas.draw(m, op.delta, 0..m.samples.len())
                    }
                }
            }
            if let Some(d) = stroke.filter(|d| d.index == i)
                && keep
                && end > cache.prefix
            {
                canvas.draw(&d.mark, d.delta, cache.prefix..end + 1)
            }
        }
        if keep && (!reuse || end != cache.prefix) {
            cache.view = view;
            cache.scale = port.scale;
            cache.area = port.area;
            cache.x = port.x;
            cache.y = port.y;
            cache.prefix = end;
            frame.capture_into(clip, &mut cache.pixels)
        }
        if let Some(d) = &e.drag {
            let page = port.rect(book, d.index);
            let mut c = Canvas {
                frame,
                page,
                clip: page.intersect(clip),
                scale: port.scale,
            };
            if !d.erase {
                let first = if keep { end } else { 0 };
                if first == 0 || first + 1 < d.mark.samples.len() {
                    c.draw(&d.mark, d.delta, first..d.mark.samples.len())
                }
                if d.moving {
                    c.handles(&d.mark, d.delta, accent)
                } else if d.mark.kind == "text" {
                    let r = c.bounds(&d.mark, d.delta).inset(-3., -3.);
                    outline(c.frame, r, accent, c.clip)
                }
            }
        } else if let Some((i, m)) = &e.selected {
            let page = port.rect(book, *i);
            Canvas {
                frame,
                page,
                clip: page.intersect(clip),
                scale: port.scale,
            }
            .handles(m, (0., 0.), accent)
        }
        if let Some((place, size)) = input
            && let Some(mut c) = e.caption.take()
        {
            c.draw(self, frame, place, size, (active, background));
            if let Some(m) = self
                .views_mut()
                .and_then(|v| v.mounts.iter_mut().find(|m| m.view == view))
                && let Some(e) = &mut m.edit
            {
                e.caption = Some(c)
            }
        }
    }
}
