//! 画布节点显示插件绘制的整幅图片，一帧应答之前收到的输入合并到下一次请求。

mod input;

use super::*;
use crate::app::plugins::code::messages::Reason;
use input::Queue;
use winc_preview::image::Pixels;

/// 图片单边的像素上限。
const EDGE: u32 = 8192;
/// 一帧图片的字节数上限。
const BYTES: usize = 64 << 20;
/// 单个窗口内全部画布缓存像素的总字节上限，超出时按最久未显示优先释放隐藏画布。
const TOTAL_BYTES: usize = 256 << 20;
/// 应答正文中能够容纳的图片字节数。
const INLINE_BYTES: usize = 760 << 10;
/// 一个窗口同时保留的画布数。
const CANVASES: usize = 32;

/// 画布节点协商后的显示参数。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct CanvasSpec {
    /// 嵌入高度，独占页面时留空。
    pub height: Option<u16>,
    /// 使用本机文件传递像素。
    pub file: bool,
    /// 没有按下按键时也发送指针移动。
    pub hover: bool,
    /// 辅助功能使用的名称。
    pub label: Option<Arc<str>>,
}

/// 协商画布的显示位置、传输格式和各项限制。
pub(in crate::app::plugins::code) fn capability() -> Json {
    Json::object([
        ("version", number(1)),
        ("placements", placements()),
        (
            "formats",
            Json::Array(vec![string("rgbaFile"), string("rgbaBase64")]),
        ),
        (
            "limits",
            Json::object([
                ("canvases", number(pages::MAX_VIEWS.into())),
                ("minHeight", number(HEIGHTS.0)),
                ("maxHeight", number(HEIGHTS.1)),
                ("label", number(nodes::MAX_TOOLTIP as u64)),
                ("pixelSide", number(EDGE.into())),
                ("frameBytes", number(BYTES as u64)),
                ("inlineFrameBytes", number(INLINE_BYTES as u64)),
                ("events", number(input::EVENTS as u64)),
                ("firstFrameSeconds", number(LAYOUT_SECONDS)),
                ("frameSeconds", number(READ_SECONDS)),
                ("cancelGraceSeconds", number(GRACE_SECONDS)),
                ("hiddenSeconds", number(HIDDEN_SECONDS)),
            ]),
        ),
    ])
}

/// 校验节点并选择双方支持的传输格式。
pub(in crate::app::plugins::code) fn declaration(v: &Json) -> Option<CanvasSpec> {
    if v.get("version") != Some(&number(1)) || v.get("children").is_some() {
        return None;
    }
    let formats = v.get("formats")?;
    if !formats.as_array()?.iter().all(|v| v.as_str().is_some()) {
        return None;
    }
    let file = includes(formats, "rgbaFile");
    if !file && !includes(formats, "rgbaBase64") {
        return None;
    }
    let label = match v.get("label") {
        None => None,
        Some(text) => Some(messages::plain(text.as_str()?, nodes::MAX_TOOLTIP, false)),
    };
    Some(CanvasSpec {
        height: height(v)?,
        file,
        hover: v.get("hover").map_or(Some(false), Json::as_bool)?,
        label: label.filter(|s| !s.trim().is_empty()).map(Arc::from),
    })
}

/// 读取 `winc/redrawCanvas` 的参数。
pub(in crate::app::plugins::code) fn redraw(params: &Json) -> Result<messages::Inbound, Reason> {
    let bad = |field| Reason::BadParams {
        method: "winc/redrawCanvas",
        field,
    };
    let text = |field| params.get(field).and_then(Json::as_str);
    Ok(messages::Inbound::RedrawCanvas {
        page: text("page").ok_or_else(|| bad("page"))?.to_owned(),
        tab: messages::read_tab(params).ok_or_else(|| bad("tab"))?,
        id: text("id")
            .filter(|id| messages::valid_id(id))
            .ok_or_else(|| bad("id"))?
            .to_owned(),
    })
}

/// 图片的像素尺寸，以及每个逻辑像素对应的图片像素数。
type Size = ([u32; 2], f64);

/// 画布在屏幕上的像素尺寸，超出上限时按比例缩小。
fn fit(area: Rect, dpr: f32, file: bool) -> Size {
    let dpr = f64::from(dpr);
    let [w, h] = [area.w, area.h].map(|v| (f64::from(v) * dpr).round().max(1.));
    let room = if file { BYTES } else { INLINE_BYTES } / 4;
    let shrink = (f64::from(EDGE) / w.max(h))
        .min((room as f64 / (w * h)).sqrt())
        .min(1.);
    ([w, h].map(|v| (v * shrink).max(1.) as u32), dpr * shrink)
}

/// 一次请求的图片尺寸和传输方式。
#[derive(Clone, Copy)]
pub(super) struct Shot {
    size: Size,
    file: bool,
    /// 当前没有可以沿用的图片。
    pub(super) initial: bool,
}

impl Shot {
    /// 读取应答中的图片，内容没有变化时为 `Some(None)`。
    pub(super) fn read(
        self,
        result: &Json,
        token: u64,
        lease: Option<Lease>,
    ) -> Option<Option<Pixels>> {
        if result.get("unchanged") == Some(&Json::Bool(true)) {
            return (!self.initial).then_some(None);
        }
        let side = |key, max: u32| messages::integer(result.get(key), 1., max.into());
        let width = side("width", self.size.0[0])? as u32;
        let height = side("height", self.size.0[1])? as u32;
        let pixels = wire::read_pixels(result, token, lease, self.file, width, height)?;
        Some(Some(pixels))
    }
}

pub(super) struct Canvas {
    plugin: Arc<str>,
    launch: u64,
    doc: DocumentId,
    id: Arc<str>,
    pub(super) view: u64,
    spec: CanvasSpec,
    picture: Option<Pixels>,
    error: Option<Arc<str>>,
    /// 最近一次绘制所需的尺寸。
    wanted: Size,
    /// 最近一次请求的尺寸，需要重新请求时留空。
    asked: Option<Size>,
    /// 本帧的绘制范围、裁剪范围与显示比例，前台窗格排在最前。
    places: Vec<(Rect, Rect, f32)>,
    seen: bool,
    shown: bool,
    hidden_since: Option<Instant>,
    /// 插件要求重新绘制。
    redraw: bool,
    /// 最近收到的图片已经显示。
    painted: bool,
    retired: bool,
    retry: Option<(Instant, Duration)>,
    input: Queue,
}

impl Canvas {
    fn due(&self, now: Instant) -> bool {
        self.shown
            && !self.retired
            && self.retry.is_none_or(|(at, _)| at <= now)
            && (self.asked != Some(self.wanted)
                || self.input.waiting()
                || self.redraw && self.painted)
    }

    /// 间隔逐次加倍后重新请求。
    pub(super) fn backoff(&mut self, now: Instant) {
        let delay = (self.retry).map_or(Duration::from_millis(250), |(_, delay)| {
            (delay * 2).min(Duration::from_secs(8))
        });
        self.retry = Some((now + delay, delay));
        self.asked = None;
    }

    /// 显示失败原因，尺寸变化、新的输入或插件的要求会再次请求。
    fn fail(&mut self, size: Size, reason: Option<&str>) {
        self.asked = Some(size);
        self.error = Some(reason.unwrap_or(t!("plugin-canvas-failed")).into());
    }
}

impl Views {
    /// 页面内容更新后，保留标识不变的画布。
    pub(super) fn reconcile_canvases(&mut self, page: &PluginPage) {
        for c in self.canvases.iter_mut().filter(|c| c.doc == page.doc) {
            let node = match &page.state {
                PageState::Ready(tree) => tree.find(&c.id).map(|node| &node.kind),
                _ => None,
            };
            match node {
                Some(NodeKind::Canvas(spec)) if c.spec.file == spec.file => c.spec = spec.clone(),
                _ => c.retired = true,
            }
        }
    }

    /// 撤销画布未完成的请求和进行中的拖动。
    fn halt_canvas(&mut self, app: &mut App, at: usize, now: Instant) {
        let c = &mut self.canvases[at];
        let live = |j: &&mut Job| j.view == c.view && !j.cancelled;
        for job in self.jobs.iter_mut().filter(live) {
            job.cancel(app, now);
            c.asked = None;
        }
        if c.error.is_some() {
            c.asked = None;
        }
        if self.wheel.is_some_and(|(_, view, _)| view == c.view) {
            self.wheel = None;
        }
        if self.pressed == Some(c.view) {
            c.input.interrupt();
            self.pressed = None;
            if app.pointer.drag == Drag::PageCanvas {
                app.pointer.drag = Drag::None;
            }
        }
    }

    fn remove_canvas(&mut self, app: &mut App, at: usize, now: Instant) {
        self.halt_canvas(app, at, now);
        self.canvases.swap_remove(at);
    }

    pub(super) fn release_canvases(&mut self, app: &mut App, doc: DocumentId) {
        for at in (0..self.canvases.len()).rev() {
            if self.canvases[at].doc == doc {
                self.remove_canvas(app, at, Instant::now());
            }
        }
    }

    /// 本帧未绘制的画布停止请求。
    pub(super) fn finish_canvases(&mut self, app: &mut App) {
        for at in 0..self.canvases.len() {
            let c = &mut self.canvases[at];
            let was = std::mem::replace(&mut c.shown, std::mem::take(&mut c.seen));
            if c.shown {
                c.hidden_since = None;
            } else if was {
                let now = Instant::now();
                c.hidden_since = Some(now);
                c.places.clear();
                self.halt_canvas(app, at, now);
            }
        }
    }

    /// 移除失效的画布，结束中断的拖动并释放长期隐藏的图片。
    pub(super) fn tend_canvases(
        &mut self,
        app: &mut App,
        now: Instant,
        due: &mut impl FnMut(Instant),
    ) {
        let unseen = !self.canvases.is_empty() && app.unseen();
        for at in (0..self.canvases.len()).rev() {
            let c = &mut self.canvases[at];
            let ready = app
                .plugin_page(c.doc)
                .is_some_and(|p| !p.detached() && matches!(p.state, PageState::Ready(_)));
            let launch = (app.plugins.as_ref())
                .and_then(|p| p.code.running.get(&*c.plugin))
                .map(|p| p.generation);
            if c.retired || !ready || launch != Some(c.launch) {
                self.remove_canvas(app, at, now);
                continue;
            }
            if let Some((at, _)) = c.retry.filter(|(at, _)| *at > now) {
                due(at);
            }
            if unseen {
                c.hidden_since.get_or_insert(now);
            }
            if let Some(hidden) = c.hidden_since {
                let release = hidden + Duration::from_secs(HIDDEN_SECONDS);
                if now >= release {
                    c.picture = None;
                    c.asked = None;
                    c.hidden_since = None;
                } else {
                    due(release);
                }
            }
            let dropped = self.pressed == Some(c.view) && app.pointer.drag != Drag::PageCanvas;
            if unseen {
                self.halt_canvas(app, at, now);
            } else if dropped {
                c.input.interrupt();
                self.pressed = None;
            }
        }
    }

    /// 为需要新图片的画布各发起一个请求。
    pub(super) fn start_canvases(
        &mut self,
        app: &mut App,
        now: Instant,
        due: &mut impl FnMut(Instant),
    ) {
        if self.canvases.is_empty() || app.unseen() {
            return;
        }
        for at in 0..self.canvases.len() {
            let c = &self.canvases[at];
            if c.due(now)
                && !self.jobs.iter().any(|j| j.view == c.view && !j.cancelled)
                && !self.crowded(&c.plugin)
            {
                due(self
                    .start_canvas(app, at, now)
                    .unwrap_or(now + Duration::from_millis(120)));
            }
        }
    }

    fn start_canvas(&mut self, app: &mut App, at: usize, now: Instant) -> Option<Instant> {
        let c = &self.canvases[at];
        let shot = Shot {
            size: c.wanted,
            file: c.spec.file,
            initial: c.picture.is_none(),
        };
        let code = &mut app.plugins.as_mut()?.code;
        let process = code.running.get_mut(&*c.plugin)?;
        let owner = (&c.plugin, c.launch, c.view, 0);
        let mut job = Job::new(process, owner, Kind::Frame(shot), now)?;
        if shot.file {
            let [w, h] = shot.size.0;
            let reservation = code.reserve_stage(w as usize * h as usize * 4)?;
            self.worker(app.link.proxy.clone(), job.token, false, move || {
                Lease::reserved(None, reservation).ok().map(Done::Prepared)
            });
        } else if !self.send_frame(app, &mut job) {
            return None;
        }
        let until = job.until;
        self.jobs.push(job);
        Some(until)
    }

    /// 发送请求并附上到此刻为止的输入。
    pub(super) fn send_frame(&mut self, app: &mut App, job: &mut Job) -> bool {
        let Kind::Frame(shot) = job.kind else {
            return false;
        };
        let Some(c) = self.canvases.iter_mut().find(|c| c.view == job.view) else {
            return false;
        };
        let Some(page) = app.plugin_page(c.doc) else {
            return false;
        };
        let target = if shot.file {
            let Some(target) = job.lease.as_ref().and_then(|l| l.json(job.token, false)) else {
                return false;
            };
            Some(target)
        } else {
            None
        };
        let ([width, height], scale) = shot.size;
        let mut fields = vec![
            ("page", string(&page.page)),
            ("tab", number(c.doc.0)),
            ("id", string(&c.id)),
            ("width", number(width.into())),
            ("height", number(height.into())),
            ("scale", Json::Number(scale)),
            ("initial", Json::Bool(shot.initial)),
            ("events", c.input.send()),
        ];
        if let Some(target) = target {
            fields.extend([("format", string("rgbaFile")), ("target", target)]);
        } else {
            fields.push(("format", string("rgbaBase64")));
        }
        job.arm(app, &self.jobs);
        let message = job.message("winc/canvasFrame", fields);
        if !job.post(app, message) {
            if let Some(c) = self.canvases.iter_mut().find(|c| c.view == job.view) {
                c.input.restore();
            }
            return false;
        }
        if let Some(c) = self.canvases.iter_mut().find(|c| c.view == job.view) {
            c.asked = Some(shot.size);
            c.redraw = false;
        }
        true
    }

    /// 窗口内全部画布像素总量超出 [`TOTAL_BYTES`] 时，按隐藏最久优先释放其他画布的像素。
    fn trim_canvas_pictures(&mut self, keep: u64) {
        let mut total: usize = self
            .canvases
            .iter()
            .filter_map(|c| c.picture.as_ref().map(|p| p.rgba.len()))
            .sum();
        while total > TOTAL_BYTES {
            let victim = self
                .canvases
                .iter()
                .enumerate()
                .filter(|(_, c)| c.view != keep && c.picture.is_some() && !c.shown && !c.seen)
                .min_by_key(|(_, c)| c.hidden_since)
                .map(|(i, _)| i);
            let Some(i) = victim else {
                break;
            };
            if let Some(px) = self.canvases[i].picture.take() {
                total = total.saturating_sub(px.rgba.len());
                self.canvases[i].asked = None;
                self.canvases[i].hidden_since = None;
            }
        }
    }

    /// 请求未能发出时显示失败原因。
    pub(super) fn reject_frame(&mut self, app: &mut App, view: u64, shot: Shot) {
        if let Some(c) = self.canvases.iter_mut().find(|c| c.view == view) {
            c.fail(shot.size, None);
            app.request_redraw();
        }
    }

    pub(super) fn complete_frame(&mut self, app: &mut App, mut job: Job, shot: Shot, done: Done) {
        let Some(c) = self.canvases.iter_mut().find(|c| c.view == job.view) else {
            return;
        };
        match done {
            Done::Prepared(lease) => {
                job.lease = Some(lease);
                self.jobs.push(job);
                return;
            }
            Done::Decoded(Answer::Frame(picture)) => {
                c.input.delivered();
                c.retry = None;
                let recovered = c.error.take().is_some();
                if picture.is_none() && !recovered {
                    return;
                }
                if picture.is_some() {
                    c.picture = picture;
                    c.painted = false;
                    let keep = c.view;
                    self.trim_canvas_pictures(keep);
                }
            }
            Done::Decoded(Answer::Error(_, Some(code))) if code == f64::from(host::BUSY) => {
                c.input.restore();
                c.backoff(Instant::now());
                return;
            }
            Done::Decoded(Answer::Rejected(reason)) => {
                c.fail(shot.size, Some(&reason));
                job.log_rejection(app, &reason);
            }
            _ => {
                c.fail(shot.size, None);
                job.log_rejection(app, t!("plugin-view-invalid"));
            }
        }
        app.request_redraw();
    }
}

impl App {
    /// 首次可见时登记画布，用 `draw` 绘制最近的图片。
    pub(crate) fn paint_canvas(
        &mut self,
        doc: DocumentId,
        id: &Arc<str>,
        spec: &CanvasSpec,
        (area, clip, dpr): (Rect, Rect, f32),
        draw: impl FnOnce(&Pixels),
    ) -> Option<Status> {
        let plugins = self.plugins.as_mut()?;
        let page = plugins.pages.get(doc).filter(|page| !page.detached())?;
        let launch = plugins.code.running.get(&page.plugin)?.generation;
        let views = plugins.code.views.get_or_insert_with(Default::default);
        let wanted = fit(area, dpr, spec.file);
        let same = |c: &Canvas| c.doc == doc && c.id == *id && c.launch == launch && !c.retired;
        let at = if let Some(at) = views.canvases.iter().position(same) {
            at
        } else {
            if views.canvases.iter().filter(|c| !c.retired).count() >= CANVASES {
                let hidden = |c: &&mut Canvas| !c.retired && !c.shown && !c.seen;
                views.canvases.iter_mut().find(hidden)?.retired = true;
            }
            views.canvases.push(Canvas {
                plugin: Arc::from(page.plugin.as_str()),
                launch,
                doc,
                id: id.clone(),
                view: serial(),
                spec: spec.clone(),
                picture: None,
                error: None,
                wanted,
                asked: None,
                places: Vec::new(),
                seen: false,
                shown: false,
                hidden_since: None,
                redraw: false,
                painted: false,
                retired: false,
                retry: None,
                input: Queue::default(),
            });
            views.canvases.len() - 1
        };
        let c = &mut views.canvases[at];
        if !std::mem::replace(&mut c.seen, true) {
            c.places.clear();
        }
        if self.panes.drawing_background && !c.places.is_empty() {
            c.places.push((area, clip, dpr));
        } else {
            c.places.insert(0, (area, clip, dpr));
            c.wanted = wanted;
        }
        c.painted = true;
        if let Some(picture) = &c.picture {
            draw(picture);
        }
        Some(match &c.error {
            Some(error) => Status::Message(error.clone()),
            None if c.picture.is_none() => Status::Loading,
            None => Status::Ready,
        })
    }

    /// 处理 `winc/redrawCanvas`，请求期间收到的多次要求只再请求一次。
    pub(in crate::app::plugins::code) fn redraw_canvas(
        &mut self,
        plugin: &str,
        name: &str,
        tab: Option<u64>,
        id: &str,
    ) {
        let Some(plugins) = self.plugins.as_mut() else {
            return;
        };
        let Some(views) = plugins.code.views.as_deref_mut() else {
            return;
        };
        for c in &mut views.canvases {
            if *c.plugin == *plugin
                && *c.id == *id
                && tab.is_none_or(|tab| tab == c.doc.0)
                && (plugins.pages.get(c.doc)).is_some_and(|page| page.page == name)
            {
                c.redraw = true;
            }
        }
    }
}

#[cfg(test)]
mod tests;
