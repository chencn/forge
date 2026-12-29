//! 文档视图由标签、节点和进程代次共同持有，按可见范围请求不可变快照。

mod annotations;
mod canvas;
mod geometry;
mod gesture;
mod objects;
mod paint;
use annotations::EditorState;
pub(crate) use annotations::{Button, PALETTE, SEP_HEIGHT, Tool, Toolbar};
pub(crate) use canvas::CanvasSpec;
pub(super) use canvas::{
    capability as canvas_capability, declaration as canvas_declaration, redraw as canvas_redraw,
};
use objects::{Layer, Mark};
mod input;
pub(super) mod live;
mod mapping;
mod scheduler;
mod text;
mod tiles;
mod vector;
pub(super) mod wire;

use super::*;
use crate::app::plugins::pages::{DocumentSpec, NodeKind, PluginPage};
use geometry::{Book, Port};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    mpsc,
};
use tiles::{Cache, Demand, Raster};
use winc_editor::panes::PaneId;
use wire::{Answer, Lease};

pub(super) const FILE: usize = 256 << 20;
const PAGES: usize = 4096;
const SIDE: f64 = 1_000_000.;
const PIXEL: u32 = 131072;
const TILE: u32 = 512;
const INLINE: u32 = 256;
const LAYER: usize = 524288;
const TEXT: usize = 262144;
const CLUSTERS: usize = 65536;
const LINKS: usize = 4096;
const PARALLEL: u8 = 4;
const MOUNTS: usize = 32;
const LAYOUT_SECONDS: u64 = 60;
const EDIT_SECONDS: u64 = 30;
const READ_SECONDS: u64 = 5;
const GRACE_SECONDS: u64 = 120;
const INCOMPLETE: &str = "{\"incomplete\":true}\n";
const JOURNAL_BYTES: usize = saving::MAX_CHECKPOINT - INCOMPLETE.len();
const HIDDEN_SECONDS: u64 = 300;
/// 嵌入页面的视图高度的下限和上限。
const HEIGHTS: (u64, u64) = (96, 4096);

fn number(n: u64) -> Json {
    Json::Number(n as f64)
}
fn string(s: &str) -> Json {
    Json::String(s.into())
}
fn includes(v: &Json, name: &str) -> bool {
    v.as_array()
        .is_some_and(|a| a.iter().any(|v| v.as_str() == Some(name)))
}

/// 可以显示文档视图和画布的位置。
fn placements() -> Json {
    Json::Array(
        ["tab", "sidebar", "section", "panel", "dock", "preview"]
            .map(string)
            .to_vec(),
    )
}

/// 读取嵌入高度，没有声明时为 `Some(None)`，超出范围时为 `None`。
fn height(v: &Json) -> Option<Option<u16>> {
    match v.get("height") {
        None => Some(None),
        h => messages::integer(h, HEIGHTS.0 as f64, HEIGHTS.1 as f64).map(|h| Some(h as u16)),
    }
}

/// 协商文档视图的显示位置、图层、批注编辑与源位置映射能力。
pub(super) fn capability() -> Json {
    let features = vec![
        string("text"),
        string("links"),
        string("annotations"),
        string("sourceMap"),
    ];
    Json::object([
        ("version", number(1)),
        ("placements", placements()),
        ("features", Json::Array(features)),
        (
            "formats",
            Json::Array(vec![
                string("rgbaFile"),
                string("rgbaBase64"),
                string("svg"),
            ]),
        ),
        (
            "limits",
            Json::object([
                ("mounts", number(MOUNTS as u64)),
                ("layoutSeconds", number(LAYOUT_SECONDS)),
                ("editSeconds", number(EDIT_SECONDS)),
                ("readSeconds", number(READ_SECONDS)),
                ("cancelGraceSeconds", number(GRACE_SECONDS)),
                ("hiddenSeconds", number(HIDDEN_SECONDS)),
                ("pages", number(PAGES as u64)),
                ("pageSide", Json::Number(SIDE)),
                ("pixelSide", number(PIXEL.into())),
                ("tileSide", number(TILE.into())),
                ("inlineTileSide", number(INLINE.into())),
                ("tileRequests", number(PARALLEL.into())),
                ("layerBytes", number(LAYER as u64)),
                ("pageTextBytes", number(TEXT as u64)),
                ("pageClusters", number(CLUSTERS as u64)),
                ("pageLinks", number(LINKS as u64)),
                ("pageObjects", number(2048)),
                ("strokePoints", number(4096)),
                ("textBoxCharacters", number(10000)),
                ("fileBytes", number(FILE as u64)),
            ]),
        ),
    ])
}

/// 校验节点并选择双方支持的传输格式。
pub(super) fn declaration(
    v: &Json,
    icon: impl FnMut(&Json) -> Option<pages::ButtonImage>,
) -> Option<DocumentSpec> {
    if v.get("version") != Some(&number(1)) || v.get("children").is_some() {
        return None;
    }
    let formats = v.get("formats")?;
    let file = includes(formats, "rgbaFile");
    let raster = file || includes(formats, "rgbaBase64");
    let vector =
        includes(formats, "svg") && (!raster || formats.as_array()?.first()?.as_str()? == "svg");
    if !raster && !vector {
        return None;
    }
    for list in [Some(formats), v.get("features")].into_iter().flatten() {
        if !list.as_array()?.iter().all(|v| v.as_str().is_some()) {
            return None;
        }
    }
    let has = |name| v.get("features").is_some_and(|v| includes(v, name));
    let height = height(v)?;
    let parallel = match v.get("maxTileRequests") {
        None => PARALLEL,
        n => messages::integer(n, 1., messages::MAX_INTEGER)?.min(PARALLEL.into()) as u8,
    };
    let layout_revision = match v.get("layoutRevision") {
        None => 0,
        n => messages::integer(n, 0., messages::MAX_INTEGER)?,
    };
    let tools = match v.get("tools") {
        Some(list) if has("annotations") => Tool::read(list, icon)?,
        _ => None,
    };
    Some(DocumentSpec {
        tools,
        file,
        height,
        parallel,
        layout_revision,
        text: has("text"),
        links: has("links"),
        source_map: has("sourceMap"),
        vector,
        raster,
    })
}

pub(super) fn serial() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

impl DocumentSpec {
    fn compatible(&self, other: &Self) -> bool {
        self.file == other.file
            && self.raster == other.raster
            && self.vector == other.vector
            && self.text == other.text
            && self.links == other.links
            && self.source_map == other.source_map
            && self.tools.is_some() == other.tools.is_some()
    }
}

enum Retry {
    Busy(Instant, Duration),
    Capacity,
}

struct SavedPorts {
    tools: Option<(Arc<[Tool]>, usize)>,
    offsets: Vec<(PaneId, f32, f64, f64)>,
}
struct Mount {
    plugin: Arc<str>,
    launch: u64,
    doc: DocumentId,
    id: Arc<str>,
    view: u64,
    snapshot: u64,
    spec: DocumentSpec,
    book: Option<Book>,
    live: Option<Box<live::Live>>,
    error: Option<Arc<str>>,
    failed: bool,
    retired: bool,
    alive: Arc<()>,
    pane: PaneId,
    density: f32,
    parked: Vec<(PaneId, Port)>,
    port: Port,
    raster: Raster,
    visible: Vec<usize>,
    seen: bool,
    shown: bool,
    hidden_since: Option<Instant>,
    retry: Option<Retry>,
    released: u64,
    text: text::State,
    edit: Option<Box<EditorState>>,
    origin: Option<workspace::Receipt>,
}

impl Mount {
    fn matches(&self, page: &PluginPage) -> bool {
        let PageState::Ready(tree) = &page.state else {
            return false;
        };
        !self.retired
            && !page.detached()
            && page.plugin == *self.plugin
            && tree.find(&self.id).is_some_and(
                |node| matches!(&node.kind,NodeKind::DocumentView(spec) if self.spec.compatible(spec)),
            )
    }
}

#[derive(Clone, Copy)]
enum Kind {
    Layout,
    Map(mapping::Query),
    Tile(Demand),
    Vector(usize),
    Layer(text::Key),
    Objects(usize, u64, usize),
    Edit(u64, u64),
    Revert(u64, u64),
    Frame(canvas::Shot),
}

enum Stage {
    Preparing,
    Sent,
    Decoding,
}

struct Job {
    snapshot: u64,
    revision: Option<u64>,
    layout_revision: u64,
    token: u64,
    view: u64,
    plugin: Arc<str>,
    launch: u64,
    id: u64,
    kind: Kind,
    stage: Stage,
    cancelled: bool,
    lease: Option<Lease>,
    version: Option<fs::Metadata>,
    source: Option<(PathBuf, workspace::Receipt)>,
    until: Instant,
    expiry_read: Option<u64>,
}

enum Done {
    Prepared(Lease),
    Decoded(Answer),
    Failed,
}

/// 同一窗口内的调度额度与缓存由全部可见视口共享。
pub(super) struct Views {
    mounts: Vec<Mount>,
    density: f32,
    saved_ports: HashMap<(DocumentId, Arc<str>), SavedPorts>,
    jobs: Vec<Job>,
    cache: Cache,
    vectors: vector::Pages,
    layers: text::Layers,
    tx: mpsc::Sender<(u64, Done)>,
    rx: mpsc::Receiver<(u64, Done)>,
    work: Option<text::Work>,
    focus: Option<u64>,
    drag: Option<input::Gesture>,
    pressure: Option<f64>,
    ink: paint::Cache,
    canvases: Vec<canvas::Canvas>,
    /// 正在拖动的画布。
    pressed: Option<u64>,
    /// 当前触控板手势所属的页面和画布，以及手势是否用于缩放。
    wheel: Option<(DocumentId, u64, bool)>,
}

impl std::fmt::Debug for Views {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Views")
            .field("mounts", &self.mounts.len())
            .field("jobs", &self.jobs.len())
            .finish()
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Barrier {
    pub view: u64,
    pub snapshot: u64,
    pub version: u64,
    pub rejected: u64,
    pub ready: bool,
    pub valid: bool,
}

impl Views {
    pub(super) fn protected(&self, doc: DocumentId, tree: &PageTree) -> bool {
        self.mounts.iter().any(|m| {
            m.doc == doc
                && m.edit.as_ref().is_some_and(|e| {
                    e.history.dirty || e.pending() || e.revert.is_some() || e.bar.busy
                })
                && !tree.find(&m.id).is_some_and(
                    |node| matches!(&node.kind,NodeKind::DocumentView(s) if m.spec.compatible(s)),
                )
        })
    }
    pub(super) fn barrier(&self, doc: DocumentId) -> Option<Barrier> {
        let m = self
            .mounts
            .iter()
            .find(|m| m.doc == doc && !m.retired && m.edit.is_some())?;
        let e = m.edit.as_ref()?;
        Some(Barrier {
            view: m.view,
            snapshot: m.snapshot,
            version: e.history.version,
            rejected: e.rejected,
            ready: !e.pending(),
            valid: !e.uncertain
                && !m.failed
                && e.revert.is_none()
                && m.origin
                    .as_ref()
                    .is_some_and(workspace::Receipt::workspace_valid),
        })
    }
    pub(super) fn reported(&mut self, doc: DocumentId, dirty: bool, version: Option<u64>) -> bool {
        let Some(m) = self
            .mounts
            .iter_mut()
            .find(|m| m.doc == doc && !m.retired && m.edit.is_some())
        else {
            return true;
        };
        let Some(e) = &mut m.edit else { return true };
        let job = self
            .jobs
            .iter()
            .find(|j| j.view == m.view && matches!(j.kind, Kind::Edit(..)) && !j.cancelled);
        if job.is_some_and(|j| matches!(j.stage, Stage::Sent)) {
            return false;
        }
        version.is_some_and(|n| {
            e.report(
                n,
                dirty,
                job.is_some_and(|j| matches!(j.stage, Stage::Decoding)),
            )
        })
    }
    pub(super) fn recovery(&self, doc: DocumentId) -> Option<Arc<str>> {
        let e = self
            .mounts
            .iter()
            .find(|m| m.doc == doc && !m.retired && m.edit.is_some())?
            .edit
            .as_ref()?;
        let mut text = String::new();
        let mut incomplete = e.incomplete;
        for entry in &e.journal {
            text.push_str(entry);
            text.push('\n');
        }
        // 退出时保留已提交但尚未确认的笔迹，不能混进已确认的记录或自动重放。
        let mut caption = e
            .caption
            .as_deref()
            .or_else(|| e.submitted.as_ref().map(|(_, c)| &**c));
        for (i, op) in e.queue.iter().enumerate() {
            let entry = op.clone().recovery();
            let prefix = r#"{"pending":true,"operation":"#;
            if text.len() + prefix.len() + entry.len() + 2 > JOURNAL_BYTES {
                incomplete = true;
                break;
            }
            text.push_str(prefix);
            text.push_str(&entry);
            text.push_str("}\n");
            if e.submitted
                .as_ref()
                .is_some_and(|(n, _)| *n == e.seq + i as u64 + 1)
            {
                caption = None;
            }
        }
        if let Some(c) = caption {
            let input = c.input.field.text();
            if text.len() + input.len() <= JOURNAL_BYTES {
                text.push_str(input)
            } else {
                incomplete = true;
            }
        }
        if incomplete {
            text.insert_str(0, INCOMPLETE);
        }
        (!text.is_empty()).then(|| text.into())
    }
    pub(super) fn saved(&mut self, doc: DocumentId, version: u64, bound: &workspace::Receipt) {
        for m in &mut self.mounts {
            if m.doc == doc
                && let Some(e) = &mut m.edit
            {
                m.origin = Some(bound.clone());
                e.published = Some(version);
                // 发布前已发出的编辑应答可能仍基于旧磁盘版本。
                e.crossed_save =
                    self.jobs.iter().any(|j| {
                        j.view == m.view && matches!(j.kind, Kind::Edit(..)) && !j.cancelled
                    }) && e.after_reply.is_none();
                e.after_reply = None;
                if e.history.version > version {
                    e.history.dirty = true;
                }
                if e.history.version == version {
                    e.incomplete = false;
                    e.history.dirty = false;
                    e.journal.clear()
                }
            }
        }
    }
    /// 发布成功后立即标记已替换的节点，后续同名节点不能复用旧会话。
    pub(super) fn reconcile(&mut self, page: &PluginPage) {
        self.reconcile_canvases(page);
        self.saved_ports.retain(|(doc, id), _| {
            *doc != page.doc
                || matches!(&page.state,PageState::Ready(tree) if tree.find(id).is_some())
        });
        for m in self.mounts.iter_mut().filter(|m| m.doc == page.doc) {
            if !m.matches(page) {
                m.retired = true
            } else if let PageState::Ready(tree) = &page.state
                && let Some(NodeKind::DocumentView(spec)) = tree.find(&m.id).map(|node| &node.kind)
            {
                if m.spec.tools != spec.tools
                    && let (Some(e), Some(tools)) = (&mut m.edit, &spec.tools)
                {
                    let active = e.bar.tools[e.bar.active].kind;
                    e.bar.active = tools.iter().position(|t| t.kind == active).unwrap_or(0);
                    e.bar.focus = None;
                    e.bar.tools = tools.clone();
                }
                // 新的排版编号解除容量限制和失败状态，忙碌时的重试间隔不变。
                if m.live.is_some() && m.spec.layout_revision != spec.layout_revision {
                    m.failed = false;
                    if matches!(m.retry, Some(Retry::Capacity)) {
                        m.retry = None;
                    }
                }
                m.spec = spec.clone();
            }
        }
    }
}

impl Default for Views {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            mounts: Vec::new(),
            density: f32::MAX,
            saved_ports: Default::default(),
            jobs: Vec::new(),
            cache: Cache::default(),
            vectors: Default::default(),
            layers: Default::default(),
            tx,
            rx,
            work: None,
            focus: None,
            drag: None,
            pressure: None,
            ink: Default::default(),
            canvases: Vec::new(),
            pressed: None,
            wheel: None,
        }
    }
}

/// 一次裁剪绘制中可见的内容。
#[derive(Clone)]
pub(crate) enum Status {
    /// 正在准备快照。
    Loading,
    /// 已有布局。
    Ready,
    /// 无法显示快照。
    Failed,
    /// 插件返回的错误。
    Message(Arc<str>),
}

/// 一次裁剪绘制中的纸张、图块或文字标记。
pub(crate) enum Paint<'a> {
    /// 纸张，或者尚未绘制图块的图片。
    Page { picture: bool },
    /// 不可变像素。
    Pixels(&'a winc_preview::image::Pixels),
    /// 选区、普通匹配或当前匹配。
    Mark(bool, bool),
}

impl App {
    /// 切换窗格时同步页面滚动条和文档的命中区域，侧栏始终使用同一视口。
    ///
    /// 文档首次进入窗格时沿用原窗格的阅读位置和缩放。前台窗格没有该文档的标签时视口不变。
    pub(in crate::app) fn select_document_pane(&mut self) {
        let Some(plugins) = self.plugins.as_mut() else {
            return;
        };
        let Some(views) = plugins.code.views.as_mut() else {
            return;
        };
        let panes = &self.editor.panes;
        for m in &mut views.mounts {
            if m.pane == panes.focused && m.parked.is_empty() || m.retired {
                continue;
            }
            let Some(page) = plugins.pages.get_mut(m.doc).filter(|p| !p.docked()) else {
                continue;
            };
            // 预览页面自身没有标签，以源文档的标签为准。
            let tab = page.preview.as_ref().map_or(m.doc, |source| source.doc);
            let here = self.editor.tabs().iter().any(|doc| doc.id == tab);
            let behind =
                |pane| (panes.others.iter()).any(|p| p.id == pane && p.tabs.contains(&tab));
            // 窗格失去标签后，其视口随之丢弃。
            m.parked
                .retain(|&(id, _)| here && id == panes.focused || behind(id));
            if !here || m.pane == panes.focused {
                continue;
            }
            m.port.offset = page.view.offset(&m.id, f32::MAX, false);
            let next = m
                .parked
                .iter()
                .position(|(id, _)| *id == panes.focused)
                .map_or_else(|| m.port.copied(), |i| m.parked.swap_remove(i).1);
            if behind(m.pane) {
                m.parked
                    .push((m.pane, std::mem::replace(&mut m.port, next)));
            } else {
                m.port = next;
            }
            m.pane = panes.focused;
            // 恢复已绘制的视口不改变页面内容和命中版本。
            if let Some(offset) = page.view.offsets.get_mut(&m.id) {
                *offset = m.port.offset;
            } else if m.port.offset > 0. {
                page.view.offsets.insert(m.id.clone(), m.port.offset);
            }
        }
    }

    /// 仅在存在文档视图或画布时按窗格判定触摸目标。
    pub(in crate::app) fn has_document_views(&self) -> bool {
        self.views()
            .is_some_and(|v| !v.mounts.is_empty() || !v.canvases.is_empty())
    }

    fn views(&self) -> Option<&Views> {
        self.plugins.as_ref()?.code.views.as_deref()
    }
    fn views_mut(&mut self) -> Option<&mut Views> {
        self.plugins.as_mut()?.code.views.as_deref_mut()
    }

    /// 仅在首次可见时挂载，后续绘制只更新视口与可见需求。
    pub(crate) fn paint_document(
        &mut self,
        doc: DocumentId,
        id: &Arc<str>,
        spec: &DocumentSpec,
        position: (Rect, Rect, f32),
        mut draw: impl FnMut(Rect, Paint<'_>),
    ) -> Option<(f32, f32, Status)> {
        let (area, clip, dpr) = position;
        if let Some(v) = self.views()
            && v.mounts.len() >= MOUNTS
            && !v.mounts.iter().any(|m| m.doc == doc && m.id == *id)
            && let Some(i) = v.mounts.iter().position(|m| m.releasable(self))
            && let Some(mut views) = self.plugins.as_mut()?.code.views.take()
        {
            views.remove(self, i);
            self.plugins.as_mut()?.code.views = Some(views);
        }
        let plugins = self.plugins.as_mut()?;
        let page = plugins.pages.get_mut(doc)?;
        let launch = plugins.code.running.get(&page.plugin).map(|p| p.generation);
        let views = plugins.code.views.get_or_insert_with(Default::default);
        let at = views.mounts.iter().position(|m| {
            m.doc == doc
                && m.id == *id
                && (page.detached() || Some(m.launch) == launch)
                && m.spec.compatible(spec)
                && !m.retired
        });
        let at = if let Some(i) = at {
            i
        } else {
            if page.detached()
                || views.mounts.len() >= MOUNTS
                    && views
                        .mounts
                        .iter()
                        .filter(|m| {
                            !m.retired
                                && plugins
                                    .code
                                    .running
                                    .get(&*m.plugin)
                                    .is_some_and(|p| p.generation == m.launch)
                        })
                        .count()
                        >= MOUNTS
            {
                return None;
            }
            let view = serial();
            let mut port = Port::default();
            let mut parked = Vec::new();
            if let Some(saved) = views.saved_ports.get_mut(&(doc, id.clone())) {
                for (pane, offset, x, zoom) in saved.offsets.drain(..) {
                    let p = Port {
                        offset,
                        x,
                        zoom,
                        ..Default::default()
                    };
                    if pane == self.editor.panes.focused {
                        page.view.offsets.insert(id.clone(), offset);
                        port = p;
                    } else if self.editor.panes.tree.contains(pane) {
                        parked.push((pane, p))
                    }
                }
            }
            views.mounts.push(Mount {
                plugin: Arc::from(page.plugin.as_str()),
                launch: launch?,
                doc,
                id: id.clone(),
                spec: spec.clone(),
                edit: None,
                origin: None,
                view,
                snapshot: serial(),
                book: None,
                live: page
                    .preview
                    .as_ref()
                    .map(|s| Box::new(live::Live::new(s.doc))),
                error: None,
                failed: false,
                retired: false,
                alive: Arc::new(()),
                pane: self.editor.panes.focused,
                parked,
                port,
                density: views.density,
                raster: Raster::default(),
                visible: Vec::new(),
                seen: false,
                shown: false,
                hidden_since: None,
                retry: None,
                released: 0,
                text: Default::default(),
            });
            views.mounts.len() - 1
        };
        let m = &mut views.mounts[at];
        if !m.seen {
            m.raster.wanted.clear();
            m.visible.clear();
        }
        m.seen = true;
        m.port.seen = true;
        m.port.clip = clip;
        let Some(book) = &m.book else {
            return Some((
                0.,
                0.,
                if m.live.as_ref().is_some_and(|l| l.has_error()) {
                    Status::Ready
                } else if m.failed {
                    m.error.clone().map_or(Status::Failed, Status::Message)
                } else {
                    Status::Loading
                },
            ));
        };
        m.port.dpr = dpr;
        m.density = views.density;
        let max = if m.port.area.w == 0. {
            f32::MAX
        } else {
            m.port.max
        };
        let bar = self.layout.search;
        let over = bar.intersect(area);
        // 查找条只画在前台窗格中。
        let covered = if !self.panes.drawing_background && over.w > 0. && over.h > 0. {
            bar.bottom() - area.y
        } else {
            0.
        };
        let head = spec.height.is_none();
        m.port.sync(
            book,
            area,
            page.view.offset(id, max, false),
            (covered, head),
        );
        let scroll = m.port.y as f32;
        let max = m.port.max;
        page.view.sync_offset(id, scroll, max, false);
        let picture = book.picture;
        let mut put = |r, p: Option<&winc_preview::image::Pixels>| {
            draw(r, p.map_or(Paint::Page { picture }, Paint::Pixels))
        };
        let replacing = m.port.fallback.is_some();
        m.raster(&mut views.cache, |_, r, p| {
            if !replacing {
                put(r, p)
            }
        });
        m.visible.extend_from_slice(&m.port.visible);
        m.raster.collect();
        if let Some(mut old) = m.port.fallback.take() {
            let shift = old.follow(&m.port);
            if old.wait(&m.raster, m.port.scene.iter().any(|s| s.0.is_some())) {
                views.cache.replay(&old.scene, shift, put);
                m.port.fallback = Some(old);
                return Some((scroll, max, Status::Ready));
            }
            m.release(&old, &mut views.cache);
            views.cache.replay(&m.port.scene, (0., 0.), put);
        }
        m.highlights(&mut views.layers, |r, a, b| draw(r, Paint::Mark(a, b)));
        Some((
            scroll,
            max,
            if m.failed {
                m.error.clone().map_or(Status::Failed, Status::Message)
            } else {
                Status::Ready
            },
        ))
    }
}
