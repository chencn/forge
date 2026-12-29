//! 滚动请求只保留最近的目标。同步后同时记录两侧位置，避免反向触发。

use super::*;
use crate::app::preview::markdown::text_line;

/// 页面上的位置，坐标使用页面单位。
#[derive(Clone, Copy)]
pub(super) struct Point {
    index: usize,
    x: f64,
    y: f64,
}

impl Point {
    pub(super) fn read(v: &Json) -> Option<Self> {
        let coord = |key| v.get(key)?.as_number().filter(|n| (0.0..=SIDE).contains(n));
        Some(Self {
            index: messages::integer(v.get("index"), 0., PAGES as f64 - 1.)? as usize,
            x: coord("x")?,
            y: coord("y")?,
        })
    }

    pub(super) fn valid(self, book: &Book) -> bool {
        book.pages
            .get(self.index)
            .is_some_and(|page| self.x <= page.width && self.y <= page.height)
    }

    pub(super) fn offset(self, port: &Port, book: &Book) -> f64 {
        port.top(book, self.index) + self.y * port.scale
    }
}

#[derive(Clone, Copy)]
enum Target {
    Source(usize, usize),
    Output(Point),
}

/// 待处理的映射，序号标识最近一次操作。
#[derive(Clone, Copy)]
pub(super) struct Query {
    serial: u64,
    jump: bool,
    target: Target,
}

impl Query {
    /// 请求只发送起点，行号和列号从一开始。
    pub fn fields(self, fields: &mut Vec<(&str, Json)>, doc: DocumentId, revision: u64) {
        fields.push(("purpose", string(if self.jump { "jump" } else { "scroll" })));
        fields.push(match self.target {
            Target::Source(line, col) => (
                "source",
                Json::object([
                    ("document", number(doc.0)),
                    ("revision", number(revision)),
                    ("line", number(line as u64 + 1)),
                    ("column", number(col as u64 + 1)),
                ]),
            ),
            Target::Output(p) => (
                "position",
                Json::object([
                    ("index", number(p.index as u64)),
                    ("x", Json::Number(p.x)),
                    ("y", Json::Number(p.y)),
                ]),
            ),
        });
    }
}

/// 同一快照内的滚动位置、待发请求和相邻锚点。
#[derive(Default)]
pub(super) struct Mapping {
    /// 尚未发出的最近一次操作。
    pub pending: Option<Query>,
    next: Option<Instant>,
    current: u64,
    last: Option<(f64, f32, f32)>,
    /// 两侧最近一次对应或单独滚动预览时的编辑区行号，更换快照后保留。
    row: Option<f64>,
    anchors: Vec<(f64, Point)>,
    clicked: Option<Point>,
    cursor: Option<usize>,
    workspace: Option<workspace::Receipt>,
}

impl Mapping {
    /// 快照失效时丢弃对应关系，保留滚动频率限制和编辑区行号。
    pub fn reset(&mut self) {
        self.pending = None;
        self.current = 0;
        self.last = None;
        self.anchors.clear();
        self.clicked = None;
        self.cursor = None;
        self.workspace = None;
    }

    fn queue(&mut self, target: Target, jump: bool) {
        self.current = serial();
        self.pending = Some(Query {
            serial: self.current,
            target,
            jump,
        });
    }

    /// 显式跳转无需等待滚动间隔。
    /// 解析位置以及同一源文档的有限锚点。
    pub fn ready(&self, now: Instant) -> bool {
        self.pending
            .is_some_and(|q| q.jump || self.next.is_none_or(|at| now >= at))
    }

    /// 请求入队后才开始计算下一次滚动时间。
    pub fn sent(&mut self, q: Query, now: Instant) {
        self.pending = None;
        if !q.jump {
            self.next = Some(now + Duration::from_millis(50));
        }
    }

    fn interpolate(&self, port: &Port, book: &Book, source: bool, value: f64) -> Option<f64> {
        for pair in self.anchors.windows(2) {
            let point = |(line, p): (f64, Point)| {
                let y = p.offset(port, book);
                if source { (line, y) } else { (y, line) }
            };
            let (a, x) = point(pair[0]);
            let (b, y) = point(pair[1]);
            if a < b && x < y && (a..=b).contains(&value) {
                return Some(x + (value - a) / (b - a) * (y - x));
            }
        }
        None
    }
}

struct Source {
    version: Option<(u64, u64)>,
    file: Option<place::FileRef>,
    line: usize,
    col: usize,
}

/// 一次映射只能返回源位置或页面位置之一。
pub(super) struct Response {
    point: Option<Point>,
    source: Option<Source>,
    anchors: Vec<(f64, Point)>,
}

impl Response {
    pub fn read(v: &Json) -> Option<Self> {
        let n = |v: &Json, key| {
            messages::integer(v.get(key), 1., u32::MAX.into()).map(|n| n as usize - 1)
        };
        let source = if let Some(s) = v.get("source") {
            let (version, file) = if s.get("document") == Some(&Json::Null)
                && s.get("revision") == Some(&Json::Null)
            {
                (
                    None,
                    Some(place::read_file_ref(s, "winc/viewMap", None).ok()?),
                )
            } else {
                let id = |key| messages::integer(s.get(key), 0., messages::MAX_INTEGER);
                (Some((id("document")?, id("revision")?)), None)
            };
            Some(Source {
                version,
                file,
                line: n(s, "line")?,
                col: n(s, "column")?,
            })
        } else {
            None
        };
        let point = Point::read(v.get("position").unwrap_or(v));
        if point.is_some() == source.is_some() {
            return None;
        }
        let mut anchors = Vec::new();
        if let Some(list) = v
            .get("anchors")
            .and_then(Json::as_array)
            .filter(|a| a.len() <= 128)
        {
            for item in list {
                if item.get("document").is_some()
                    || item.get("revision").is_some()
                    || item.get("path").is_some()
                {
                    anchors.clear();
                    break;
                }
                n(item, "column")?;
                anchors.push((
                    n(item, "line")? as f64,
                    Point::read(item.get("position").unwrap_or(item))?,
                ));
            }
        }
        Some(Self {
            source,
            point,
            anchors,
        })
    }
}

fn output(port: &Port, book: &Book, layer: Option<&text::Layer>) -> Point {
    let i = port.first(book, port.clip.y);
    let page = book.pages[i];
    let y = ((port.y + f64::from(port.clip.y - port.area.y) - port.top(book, i)) / port.scale)
        .clamp(0., page.height);
    let mut point = Point {
        index: i,
        x: page.width / 2.,
        y,
    };
    if let Some(g) = layer.and_then(|l| l.nearest(0., y as f32)) {
        let r = g.bounds;
        point.x = f64::from(r.x + r.w * 0.5).clamp(0., page.width);
        point.y = f64::from(r.y + r.h * 0.5).clamp(0., page.height);
    }
    point
}

impl Mount {
    /// 只记录当前快照页面内的点击。
    pub(super) fn jump_at(&mut self, pos: (f32, f32)) -> bool {
        if self.live.is_none() {
            return false;
        }
        let Some((index, x, y)) = self.point(pos) else {
            return false;
        };
        let point = Point {
            index,
            x: x.into(),
            y: y.into(),
        };
        if let Some(l) = &mut self.live
            && l.published.is_some()
            && l.published == l.delivered
            && self.port.fallback.is_none()
            && self
                .book
                .as_ref()
                .is_some_and(|b| b.mapped && point.valid(b))
        {
            l.map.clicked = Some(point);
            l.map.queue(Target::Output(point), true);
            return true;
        }
        false
    }

    /// 对比两侧的滚动位置，优先采用缓存中的单调区间。
    pub(super) fn sync_mapping(
        &mut self,
        app: &mut App,
        layers: &text::Layers,
        now: Instant,
        due: &mut impl FnMut(Instant),
    ) {
        let Some(book) = self
            .book
            .as_ref()
            .filter(|b| b.mapped && self.shown && self.port.area.w > 0.)
        else {
            return;
        };
        let i = self.port.first(book, self.port.clip.y);
        let layer = layers.get(self, i);
        let Some(l) = &mut self.live else { return };
        let Some(doc) = app.editor.active().filter(|d| {
            d.id == l.doc && Some(d.revision) == l.published && l.published == l.delivered
        }) else {
            return;
        };
        let map = &mut l.map;
        let port = &self.port;
        let y = app
            .plugin_page(self.doc)
            .map_or(port.y as f32, |p| p.view.offset(&self.id, port.max, false));
        let row = doc.scroll_line;
        let cursor = doc.selection.head;
        let state = (row, y, port.max);
        let previous = map.last.replace(state);
        let moved = map.cursor.replace(cursor).is_some_and(|old| old != cursor);
        if moved && !map.pending.is_some_and(|q| q.jump) {
            map.current = 0;
            map.pending = None;
        }
        // 更换快照不算滚动，编辑区行号未变时预览留在原处。
        let still = previous.is_none() && map.row == Some(row);
        if previous != Some(state)
            && !still
            && app.layout.split.w > 0.
            && !map.pending.is_some_and(|q| q.jump)
        {
            map.current = 0;
            map.pending = None;
            let source = previous.is_none_or(|(old, _, max)| old != row || max != port.max);
            let max = app.max_scroll_line();
            let (first, last) = port.ends(book);
            if source {
                map.row = None;
                let line = text_line(doc, row);
                let offset = if row <= 0. {
                    Some(first)
                } else if row >= max {
                    Some(last)
                } else {
                    map.interpolate(port, book, true, line.into())
                };
                if let Some(offset) = offset {
                    self.align_output(app, offset);
                    return;
                }
                map.queue(Target::Source(line as usize, 0), false);
            } else {
                if port.y as f32 != y {
                    map.last = previous;
                    return;
                }
                map.row = Some(row);
                map.clicked = None;
                let line = if y <= first as f32 {
                    Some(0.)
                } else if y >= last as f32 {
                    Some(f64::from(text_line(doc, max)))
                } else {
                    map.interpolate(port, book, false, port.y)
                };
                if let Some(line) = line {
                    self.align_source(app, line as f32);
                    return;
                }
                map.queue(
                    Target::Output(output(port, book, layer.map(AsRef::as_ref))),
                    false,
                );
            }
        }
        if map.pending.is_some() {
            if !map.ready(now)
                && let Some(at) = map.next
            {
                due(at)
            }
            if map.pending.is_some_and(|q| q.jump)
                && let Some(p) = &app.plugins
            {
                map.workspace = Some(p.code.source.capture());
            }
        }
    }

    fn align_source(&mut self, app: &mut App, line: f32) {
        app.scroll_text_to(line);
        self.remember(app);
    }

    fn align_output(&mut self, app: &mut App, offset: f64) {
        let y = offset.clamp(0., f64::from(self.port.max));
        self.port.y = y;
        if let Some(page) = app.plugin_page_mut(self.doc) {
            page.view
                .set_offset(&self.id, y as f32, self.port.max, false);
        }
        self.remember(app);
        // 预览跟随编辑区时，更换快照后仍重新对齐。
        if let Some(l) = &mut self.live {
            l.map.row = None;
        }
    }

    fn remember(&mut self, app: &mut App) {
        if let Some(l) = &mut self.live
            && let Some(d) = app.editor.active()
        {
            l.map.last = Some((d.scroll_line, self.port.y as f32, self.port.max));
            l.map.row = Some(d.scroll_line);
            l.map.cursor = Some(d.selection.head);
        }
        app.request_redraw();
    }

    /// 核对文档、版本及操作序号后应用映射。
    pub(super) fn mapped(&mut self, app: &mut App, q: Query, r: Response) {
        let Some(l) = &mut self.live else { return };
        let Some(book) = &self.book else { return };
        let Some(doc) = app.editor.active().filter(|d| {
            d.id == l.doc && Some(d.revision) == l.published && l.published == l.delivered
        }) else {
            return;
        };
        if !self.shown || l.map.current != q.serial || app.preview_page() != Some(self.doc) {
            return;
        }
        let total = doc.text().line_count();
        match (q.target, r.point, r.source) {
            (Target::Source(..), Some(p), None) if p.valid(book) => {
                if !r.anchors.is_empty()
                    && r.anchors
                        .iter()
                        .all(|(line, p)| *line < total as f64 && p.valid(book))
                    && r.anchors.windows(2).all(|a| {
                        a[0].0 < a[1].0
                            && a[0].1.offset(&self.port, book) < a[1].1.offset(&self.port, book)
                    })
                {
                    l.map.anchors = r.anchors;
                }
                let offset = p.offset(&self.port, book);
                if q.jump {
                    self.port.jump = Some((p.index, p.x as f32, p.y as f32));
                }
                self.align_output(app, offset - if q.jump { 32. } else { 0. });
            }
            (Target::Output(_), None, Some(s)) => {
                if s.version != Some((doc.id.0, doc.revision))
                    && !(s.version.is_none() && s.file.is_some() && q.jump)
                {
                    return;
                }
                if s.file.is_none() && s.line >= total {
                    return;
                }
                if q.jump {
                    if !l
                        .map
                        .workspace
                        .as_ref()
                        .is_some_and(workspace::Receipt::valid)
                    {
                        return;
                    }
                    app.jump_preview_location(&self.plugin, s.line, s.col, s.file.as_ref());
                    self.remember(app);
                } else if app.layout.split.w > 0. {
                    self.align_source(app, s.line as f32);
                }
            }
            _ => {}
        }
    }
}

impl App {
    /// 将插入点映射到输出，或将最近点击的位置映射回源文档。
    pub(in crate::app) fn preview_jump(&mut self, forward: bool) {
        let Some(tab) = self.preview_page() else {
            return;
        };
        let Some(view) = self.active_view(tab) else {
            return;
        };
        let Some(d) = self.editor.active() else {
            return;
        };
        let (line, col) = d.text().pos_to_line_col(d.selection.head);
        let Some(v) = self.views_mut() else { return };
        let Some(m) = v.mounts.iter().find(|m| m.view == view) else {
            return;
        };
        let Some(book) = m.book.as_ref().filter(|b| b.mapped) else {
            return;
        };
        let i = m.port.first(book, m.port.clip.y);
        let pos = output(&m.port, book, v.layers.get(m, i).map(AsRef::as_ref));
        let Some(m) = v.mounts.iter_mut().find(|m| m.view == view) else {
            return;
        };
        let Some(l) = &mut m.live else { return };
        if l.delivered.is_none() || l.delivered != l.published {
            return;
        }
        let target = if forward {
            Target::Source(line, col)
        } else {
            Target::Output(l.map.clicked.unwrap_or(pos))
        };
        l.map.queue(target, true);
        let plugin = m.plugin.clone();
        self.code_interacted(&plugin);
        self.request_redraw();
    }
}
