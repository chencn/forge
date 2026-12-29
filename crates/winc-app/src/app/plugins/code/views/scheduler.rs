//! 已发送的请求在取消后保留额度，直至收到应答、宽限期结束或进程退出。

use super::*;
use crate::app::UserEvent;
use crate::app::plugins::logs::stamped;
use crate::winc::WindowProxy;

impl Drop for Job {
    fn drop(&mut self) {
        if let Some(lease) = self.lease.take() {
            winc_editor::background::spawn(move || drop(lease));
        }
    }
}

impl Kind {
    fn timeout(self) -> Duration {
        Duration::from_secs(match self {
            Self::Layout | Self::Revert(..) => LAYOUT_SECONDS,
            Self::Frame(shot) if shot.initial => LAYOUT_SECONDS,
            Self::Edit(..) => EDIT_SECONDS,
            _ => READ_SECONDS,
        })
    }
}

impl Job {
    fn allow_save(&mut self, pending: &[saving::Pending]) {
        if let Some(until) = pending
            .iter()
            .filter(|s| s.plugin == *self.plugin && s.destination().is_some())
            .map(|s| s.until)
            .max()
        {
            self.until = self.until.max(until + self.kind.timeout());
        }
    }

    /// 登记发给进程 `process` 的请求，`owner` 为插件、进程代次、视图和快照。进程未在运行或标识
    /// 用尽时为 `None`。
    pub(super) fn new(
        process: &mut Process,
        (plugin, launch, view, snapshot): (&Arc<str>, u64, u64, u64),
        kind: Kind,
        now: Instant,
    ) -> Option<Self> {
        if !process.running()
            || process.generation != launch
            || process.tokens >= messages::MAX_INTEGER as u64
        {
            return None;
        }
        process.tokens += 1;
        Some(Self {
            revision: None,
            layout_revision: 0,
            snapshot,
            view,
            plugin: plugin.clone(),
            launch,
            id: process.tokens,
            token: serial(),
            kind,
            stage: Stage::Preparing,
            cancelled: false,
            lease: None,
            version: None,
            source: None,
            until: now + kind.timeout(),
            expiry_read: None,
        })
    }

    pub(super) fn log_rejection(&self, app: &mut App, reason: &str) {
        app.code_log(
            &self.plugin,
            &stamped(&t!(
                "plugin-log-view-rejected",
                id = self.id.to_string(),
                reason = reason
            )),
        );
    }

    fn current(&self, app: &App) -> bool {
        app.plugins
            .as_ref()
            .and_then(|p| p.code.running.get(&*self.plugin))
            .is_some_and(|p| p.generation == self.launch && p.running())
    }

    /// 期限从现在算起，同一进程中排在前面的请求依次占用时间。
    pub(super) fn arm(&mut self, app: &App, jobs: &[Job]) {
        let now = Instant::now();
        let prior = jobs
            .iter()
            .filter(|j| {
                j.plugin == self.plugin
                    && j.launch == self.launch
                    && !j.cancelled
                    && matches!(j.stage, Stage::Sent)
            })
            .map(|j| j.kind.timeout())
            .sum::<Duration>();
        self.until = now + prior + self.kind.timeout();
        if let Some(p) = &app.plugins {
            self.allow_save(&p.code.saving);
        }
    }

    /// 发送正文 `body`，进程已更换或无法接收时返回 `false`。
    pub(super) fn post(&mut self, app: &mut App, body: String) -> bool {
        self.stage = Stage::Sent;
        app.plugins
            .as_mut()
            .and_then(|p| p.code.running.get_mut(&*self.plugin))
            .is_some_and(|p| p.generation == self.launch && p.send(body, Instant::now()))
    }

    fn send(&mut self, app: &mut App, m: &Mount, jobs: &[Job]) -> bool {
        self.arm(app, jobs);
        let Some(page) = app.plugin_page(m.doc) else {
            return false;
        };
        if !m.matches(page)
            || self
                .source
                .as_ref()
                .is_some_and(|(path, b)| !b.valid() || page.file.as_ref() != Some(path))
        {
            return false;
        }
        if let Kind::Edit(version, seq) = self.kind {
            let Some(op) = m.edit.as_ref().and_then(|e| e.queue.front()).cloned() else {
                return false;
            };
            let (id, view, snapshot) = (self.id, self.view, m.snapshot);
            self.stage = Stage::Sent;
            return app
                .plugins
                .as_mut()
                .and_then(|p| p.code.running.get_mut(&*self.plugin))
                .is_some_and(|p| {
                    p.generation == self.launch
                        && p.notify_with(op.bytes(), Instant::now(), move || {
                            op.request(id, view, snapshot, version, seq)
                        })
                });
        }
        let Some(body) = self.request(m, page) else {
            return false;
        };
        self.post(app, body)
    }

    /// 撤销未完成的请求，并释放尚未发布的排版快照。
    pub(super) fn cancel(&mut self, app: &mut App, now: Instant) {
        if self.cancelled {
            return;
        }
        if matches!(self.stage, Stage::Sent) && self.current(app) {
            self.until = now + Duration::from_secs(GRACE_SECONDS);
            app.code_send(
                &self.plugin,
                "$/cancelRequest",
                Json::object([("id", number(self.id))]),
            );
        }
        if self.revision.is_some() && matches!(self.kind, Kind::Layout) && self.current(app) {
            app.code_send(
                &self.plugin,
                "winc/releaseView",
                Json::object([
                    ("view", number(self.view)),
                    ("snapshot", number(self.snapshot)),
                ]),
            );
        }
        self.cancelled = true;
    }
}

impl Mount {
    pub(super) fn releasable(&self, app: &App) -> bool {
        !self.shown
            && !self.seen
            && app.composing_page() != Some(self.doc)
            && !app.page_request_pending(self.doc)
            && !app.page_messages_pending(self.doc)
            && !self.edit.as_ref().is_some_and(|e| {
                e.history.undo
                    || e.history.redo
                    || e.history.dirty
                    || e.pending()
                    || e.revert.is_some()
            })
            && !app
                .editor
                .page_index(self.doc)
                .is_some_and(|i| app.editor.documents[i].is_dirty())
            && !app
                .plugin_page(self.doc)
                .is_some_and(|p| p.detached() || p.fields_dirty)
    }

    fn backoff(&mut self, kind: Kind, now: Instant) {
        if let Kind::Map(q) = kind
            && let Some(live) = &mut self.live
        {
            live.map.pending.get_or_insert(q);
        }
        let delay = match self.retry {
            Some(Retry::Busy(_, d)) => (d * 2).min(Duration::from_secs(8)),
            _ => Duration::from_millis(250),
        };
        self.retry = Some(Retry::Busy(now + delay, delay));
        if matches!(kind, Kind::Layout)
            && let Some(live) = &mut self.live
        {
            live.retry();
        }
    }
    fn reject(&mut self, app: &mut App, kind: Kind, now: Instant) {
        match kind {
            Kind::Vector(index) => {
                self.raster.unsupported.insert(index);
                if !self.spec.raster && self.raster.unsupported.len() == 1 {
                    app.notify(NoticeKind::Error, t!("plugin-vector-unsupported"));
                }
            }
            Kind::Map(_) | Kind::Frame(_) => return,
            Kind::Layout if self.live.is_some() => self.layout_error(app, live::Failure::generic()),
            Kind::Layout => self.failed = true,
            Kind::Objects(index, ..) => {
                if let Some(e) = self.edit.as_mut() {
                    e.missing.insert(index);
                }
                app.notify(NoticeKind::Error, t!("plugin-view-failed"));
            }
            Kind::Revert(..) => {
                if let Some(e) = self.edit.as_mut() {
                    e.revert = None;
                    e.retrying = false;
                }
                app.notify(NoticeKind::Error, t!("plugin-page-conflict"));
            }
            Kind::Edit(..) => {
                if let Some(e) = self.edit.as_mut() {
                    e.uncertain = true;
                    e.revert = None;
                    e.rejected += 1;
                }
                self.sync_dirty(app);
                app.notify(NoticeKind::Error, t!("plugin-ink-unknown"));
            }
            Kind::Layer(k) => self.unavailable(k, app),
            Kind::Tile(d) => self.raster.reject(d.tile, now),
        }
        app.request_redraw();
    }
}

// 跨窗口限制阻塞读取数，线程结束或创建失败时归还额度。
struct RemoteRead;
static READERS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

impl Drop for RemoteRead {
    fn drop(&mut self) {
        READERS.fetch_sub(1, Ordering::Relaxed);
    }
}

impl Views {
    pub(super) fn worker(
        &self,
        proxy: Option<WindowProxy>,
        token: u64,
        remote: bool,
        task: impl FnOnce() -> Option<Done> + Send + 'static,
    ) -> bool {
        let tx = self.tx.clone();
        let run = move || {
            let result = task().unwrap_or(Done::Failed);
            if tx.send((token, result)).is_ok()
                && let Some(proxy) = proxy
            {
                let _ = proxy.send_event(UserEvent::ImageReady);
            }
        };
        if !remote {
            winc_editor::background::spawn(run);
            return true;
        }
        let active = READERS.fetch_add(1, Ordering::Relaxed);
        let permit = RemoteRead;
        if active >= 4 {
            return false;
        }
        std::thread::Builder::new()
            .name("winc-view-read".into())
            .spawn(move || {
                let _permit = permit;
                run();
            })
            .is_ok()
    }

    pub(super) fn remove(&mut self, app: &mut App, at: usize) {
        let mut m = self.mounts.swap_remove(at);
        m.clear_diagnostics(app);
        self.ink.forget(m.view, m.snapshot);
        if m.releasable(app) && app.plugin_page(m.doc).is_some_and(|page| m.matches(page)) {
            let offset = app.plugin_page(m.doc).map_or(m.port.offset, |page| {
                page.view.offset(&m.id, f32::MAX, false)
            });
            let mut offsets = vec![(m.pane, offset, m.port.x, m.port.zoom)];
            offsets.extend(m.parked.iter().map(|(id, p)| (*id, p.offset, p.x, p.zoom)));
            let tools = m.edit.as_ref().map(|e| (e.bar.tools.clone(), e.bar.active));
            self.saved_ports
                .insert((m.doc, m.id.clone()), SavedPorts { tools, offsets });
        }
        let released = serial();
        for waiting in self.mounts.iter_mut().filter(|w| w.plugin == m.plugin) {
            waiting.released = released;
            if matches!(waiting.retry, Some(Retry::Capacity)) {
                waiting.retry = None;
                waiting.failed = false;
                if let Some(live) = &mut waiting.live {
                    live.retry();
                }
            }
        }
        app.request_redraw();
        for j in self.jobs.iter_mut().filter(|j| j.view == m.view) {
            j.cancel(app, Instant::now())
        }
        if app
            .plugins
            .as_ref()
            .and_then(|p| p.code.running.get(&*m.plugin))
            .is_some_and(|p| p.generation == m.launch && p.running())
        {
            app.code_send(
                &m.plugin,
                "winc/releaseView",
                Json::object([("view", number(m.view))]),
            );
        }
        m.release_all(&mut self.cache);
        self.vectors.forget(m.snapshot);
        self.cache.forget(m.snapshot);
        self.layers.forget(m.snapshot);
        if self.focus == Some(m.view) {
            self.focus = None;
            self.drag = None
        }
    }

    fn full(&self) -> bool {
        self.jobs
            .iter()
            .filter(|j| !j.cancelled && !matches!(j.stage, Stage::Preparing))
            .count()
            >= 12
    }

    /// 窗口或插件 `plugin` 的请求额度已用完。
    pub(super) fn crowded(&self, plugin: &Arc<str>) -> bool {
        let count = |cancelled| {
            (self.jobs.iter())
                .filter(|j| j.plugin == *plugin && j.cancelled == cancelled)
                .count()
        };
        self.full() || count(false) >= 8 || count(true) >= 8
    }

    fn next(&self, m: &Mount, now: Instant) -> Option<Kind> {
        let same = |j: &&Job| j.plugin == m.plugin && !j.cancelled;
        if m.failed
            || matches!(m.retry, Some(Retry::Busy(at,_)) if at>now)
            || self.crowded(&m.plugin)
        {
            return None;
        }
        if let Some(e) = &m.edit
            && !self.jobs.iter().any(|j| {
                !j.cancelled
                    && j.view == m.view
                    && matches!(
                        j.kind,
                        Kind::Edit(..) | Kind::Objects(..) | Kind::Revert(..)
                    )
            })
            && let Some(kind) = e.need(&m.visible)
            && (!matches!(kind, Kind::Objects(..))
                || m.shown
                    && self
                        .jobs
                        .iter()
                        .filter(same)
                        .filter(|j| matches!(j.kind, Kind::Layer(_) | Kind::Objects(..)))
                        .count()
                        < 2)
        {
            return Some(kind);
        }
        if !m.shown || m.edit.as_ref().is_some_and(|e| e.revert.is_some()) {
            return None;
        }
        let ready = match m.retry {
            Some(Retry::Busy(at, _)) => now >= at,
            Some(Retry::Capacity) => false,
            None => true,
        };
        if let Some(live) = &m.live {
            if ready
                && live.delivered.is_some()
                && live.attempted != live.delivered.map(|r| (r, m.spec.layout_revision))
                && !m.edit.as_ref().is_some_and(|e| e.pending())
                && !self
                    .jobs
                    .iter()
                    .any(|j| !j.cancelled && j.view == m.view && matches!(j.kind, Kind::Layout))
                && self
                    .jobs
                    .iter()
                    .filter(same)
                    .filter(|j| matches!(j.kind, Kind::Layout))
                    .count()
                    < 2
            {
                return Some(Kind::Layout);
            }
            if let Some(q) = live.map.pending
                && live.map.ready(now)
                && !self
                    .jobs
                    .iter()
                    .any(|j| !j.cancelled && j.view == m.view && matches!(j.kind, Kind::Map(_)))
                && self
                    .jobs
                    .iter()
                    .filter(same)
                    .filter(|j| matches!(j.kind, Kind::Map(_)))
                    .count()
                    < 2
            {
                return Some(Kind::Map(q));
            }
            m.book.as_ref()?;
        } else if m.book.is_none() {
            return (ready
                && !self.jobs.iter().any(|j| !j.cancelled && j.view == m.view)
                && self
                    .jobs
                    .iter()
                    .filter(same)
                    .filter(|j| matches!(j.kind, Kind::Layout))
                    .count()
                    < 2)
            .then_some(Kind::Layout);
        }
        let tiles = self
            .jobs
            .iter()
            .filter(|j| !j.cancelled && matches!(j.kind, Kind::Tile(_) | Kind::Vector(_)));
        let layer = self
            .jobs
            .iter()
            .filter(same)
            .filter(|j| matches!(j.kind, Kind::Layer(_) | Kind::Objects(..)));
        let request = (layer.clone().count() < 2 && !layer.clone().any(|j| j.view == m.view))
            .then(|| m.layer_need(&self.layers))
            .flatten();
        if let Some(k) = request
            && !k.geometry
        {
            return Some(Kind::Layer(k));
        }
        let room = tiles.clone().filter(same).count() < usize::from(m.spec.parallel)
            && tiles
                .filter(|j| !matches!(j.stage, Stage::Preparing))
                .count()
                < tiles::SLOTS;
        let need = room
            .then(|| {
                m.raster.wanted.iter().find(|d| {
                    (m.spec.raster || !m.raster.unsupported.contains(&d.tile.index))
                        && !self.jobs.iter().filter(|j| !j.cancelled).any(|j| {
                            matches!(j.kind,Kind::Tile(t) if t.tile==d.tile)
                                || j.view == m.view
                                    && matches!(j.kind,Kind::Vector(i) if i==d.tile.index)
                        })
                })
            })
            .flatten();
        if let Some(d) = need
            && m.spec.vector
            && !m.raster.unsupported.contains(&d.tile.index)
            && d.tile.size.into_iter().max().unwrap_or(0) <= winc_preview::svg::MAX_EDGE
            && self.vectors.get(m.snapshot, d.tile.index).is_none()
        {
            return Some(Kind::Vector(d.tile.index));
        }
        if let Some(d) = need
            && m.visible.first() == Some(&d.tile.index)
            && !self
                .jobs
                .iter()
                .any(|j| !j.cancelled && j.view == m.view && matches!(j.kind, Kind::Tile(_)))
        {
            return Some(Kind::Tile(*d));
        }
        request
            .map(Kind::Layer)
            .or_else(|| need.copied().map(Kind::Tile))
    }

    fn start(&mut self, app: &mut App, at: usize, kind: Kind, now: Instant) -> bool {
        let m = &self.mounts[at];
        let Some(plugins) = app.plugins.as_mut() else {
            return false;
        };
        let Some(p) = plugins.code.running.get_mut(&*m.plugin) else {
            return false;
        };
        let layout = matches!(kind, Kind::Layout | Kind::Revert(..));
        let snapshot = if layout && m.live.is_some() {
            serial()
        } else {
            m.snapshot
        };
        let owner = (&m.plugin, m.launch, m.view, snapshot);
        let Some(mut job) = Job::new(p, owner, kind, now) else {
            return false;
        };
        let revision = m.live.as_ref().and_then(|l| l.delivered);
        job.revision = revision;
        job.layout_revision = m.spec.layout_revision;
        let page = plugins.pages.get(m.doc);
        let file = page.and_then(|page| page.file.as_ref()).filter(|_| layout);
        if let Kind::Tile(d) = kind
            && m.spec.vector
            && d.tile.size.into_iter().max().unwrap_or(0) <= winc_preview::svg::MAX_EDGE
            && let Some(drawing) = self.vectors.get(m.snapshot, d.tile.index)
        {
            job.stage = Stage::Decoding;
            self.worker(app.link.proxy.clone(), job.token, false, move || {
                let [w, h] = d.tile.size;
                Some(Done::Decoded(Answer::Pixels(
                    drawing.render_region((w, h), d.tile.rect),
                )))
            });
        } else if file.is_some() || matches!(kind, Kind::Tile(_)) && m.spec.file {
            let bytes = match kind {
                Kind::Tile(d) => d.tile.bytes(),
                _ => wire::input_size(page.and_then(|p| p.disk.as_ref())),
            };
            let input = if let Some(file) = file {
                let Ok(bound) = plugins.code.source.capture().bind(Some(file)) else {
                    return false;
                };
                if bound.session.is_some() {
                    job.until += wire::allowance(bytes);
                }
                job.source = Some((file.clone(), bound.clone()));
                let grants = plugins
                    .active
                    .code
                    .get(m.plugin.as_ref())
                    .map_or(&[][..], |c| &c.grants);
                let root = (!grants.contains(&Permission::AllFiles))
                    .then(|| {
                        crate::app::plugins::file_pages::editor_workspace_root_for(
                            &app.editor,
                            file,
                        )
                    })
                    .flatten();
                Some(wire::Input {
                    path: file.clone(),
                    root,
                    bound,
                    deadline: job.until,
                    alive: Arc::downgrade(&m.alive),
                })
            } else {
                None
            };
            let Some(reservation) = plugins.code.reserve_stage(bytes) else {
                return true;
            };
            let remote = input.as_ref().is_some_and(|i| i.bound.session.is_some());
            if !self.worker(app.link.proxy.clone(), job.token, remote, move || {
                Lease::reserved(input, reservation).ok().map(Done::Prepared)
            }) {
                return true;
            }
        } else if !job.send(app, m, &self.jobs) {
            return false;
        }
        if let Some(live) = &mut self.mounts[at].live {
            match kind {
                Kind::Layout => live.attempted = revision.map(|r| (r, job.layout_revision)),
                Kind::Map(q) => live.map.sent(q, now),
                _ => {}
            }
        }
        self.jobs.push(job);
        true
    }

    fn complete(&mut self, app: &mut App, token: u64, done: Done) {
        let Some(i) = self.jobs.iter().position(|j| j.token == token) else {
            return;
        };
        let mut job = self.jobs.swap_remove(i);
        if !job.cancelled
            && let Kind::Edit(_, seq) = job.kind
            && let Some(m) = self
                .mounts
                .iter_mut()
                .find(|m| m.view == job.view && m.launch == job.launch)
            && app
                .plugin_page(m.doc)
                .is_some_and(|p| p.detached() || !job.current(app))
            && let Some(e) = &mut m.edit
        {
            let doc = m.doc;
            app.mark_page_unsaved(doc);
            match done {
                Done::Decoded(Answer::Edited(change)) => {
                    e.complete_edit(seq, Some(change.history));
                    e.history.dirty = true;
                    e.record(change.record);
                }
                Done::Decoded(Answer::Rejected(_)) if !e.retrying => {
                    e.complete_edit(seq, None);
                }
                // 忙碌、解码失败和重试结果不明时，保留原操作及其后的撤销记录。
                // 已经脱离进程的页面在退出时已保存这份待确认的快照。
                _ => return,
            }
            if let Some(page) = app.plugin_page_mut(doc)
                && let pages::Editing::Detached(ink) = &mut page.editing
            {
                *ink = self.recovery(doc);
            }
            return;
        }
        if job.cancelled || !job.current(app) {
            return;
        }
        if let Kind::Frame(shot) = job.kind {
            return self.complete_frame(app, job, shot, done);
        }
        let Some(at) = self.mounts.iter().position(|m| m.view == job.view) else {
            return;
        };
        if matches!(
            done,
            Done::Decoded(Answer::Rejected(_) | Answer::Error(..)) | Done::Failed
        ) {
            let reason = match &done {
                Done::Decoded(Answer::Rejected(reason)) => reason.as_str(),
                Done::Decoded(Answer::Error(failure, _)) => failure.title.as_str(),
                _ => t!("plugin-view-invalid"),
            };
            job.log_rejection(app, reason);
        }
        if matches!(done, Done::Failed) && matches!(job.stage, Stage::Decoding) {
            job.cancel(app, Instant::now());
        }
        let doc = self.mounts[at].doc;
        let another = matches!(job.kind, Kind::Layout)
            && self
                .mounts
                .iter()
                .any(|m| m.view != job.view && m.doc == doc && !m.retired && m.edit.is_some());
        let Some(m) = self.mounts.get_mut(at) else {
            return;
        };
        if !app.plugin_page(m.doc).is_some_and(|page| m.matches(page)) {
            return;
        }
        if let Done::Prepared(lease) = done {
            job.version = lease.version;
            job.lease = Some(lease);
            self.jobs.push(job);
            return;
        } else if let Done::Decoded(answer) = done {
            if matches!(m.retry, Some(Retry::Busy(at, _)) if at <= Instant::now())
                && !matches!(&answer, Answer::Error(..))
            {
                m.retry = None;
            }
            self.ink.invalidate(m.view);
            match (answer, job.kind) {
                (Answer::Layout(mut book), _) => {
                    m.retry = None;
                    m.error = None;
                    let reverting = matches!(job.kind, Kind::Revert(..));
                    if book.history.is_some()
                        && (another || job.source.is_none() || m.live.is_some())
                    {
                        job.log_rejection(app, t!("plugin-view-invalid"));
                        job.cancel(app, Instant::now());
                        return m.reject(app, job.kind, Instant::now());
                    }
                    if let Kind::Revert(_, version) = job.kind
                        && book
                            .history
                            .is_none_or(|h| h.version <= version || h.undo || h.redo)
                    {
                        job.log_rejection(app, t!("plugin-view-invalid"));
                        return m.reject(app, job.kind, Instant::now());
                    }
                    if let Some((path, bound)) = &job.source {
                        let clean = app.editor.document(m.doc).is_some_and(|d| !d.is_dirty())
                            && !app.page_request_pending(m.doc);
                        let valid = bound.valid()
                            && app.plugin_page(m.doc).is_some_and(|p| {
                                p.file.as_ref() == Some(path)
                                    && p.disk.as_ref().is_some_and(|disk| {
                                        let Ok(mut current) = disk.try_lock() else {
                                            return false;
                                        };
                                        current.record_read(job.version, clean || reverting)
                                    })
                            });
                        if !valid {
                            job.log_rejection(app, t!("plugin-view-invalid"));
                            return m.reject(app, job.kind, Instant::now());
                        }
                        m.origin = Some(bound.clone());
                    }
                    if reverting || m.live.is_some() {
                        for other in self.jobs.iter_mut().filter(|j| j.view == m.view) {
                            other.cancel(app, Instant::now());
                        }
                        if self.drag.as_ref().is_some_and(|d| d.view == m.view) {
                            self.drag = None;
                        }
                        if !reverting && let Some(old) = &m.book {
                            let same = |i| old.unchanged(&book, i);
                            self.cache.migrate(m.snapshot, job.snapshot, same);
                            if old.text == book.text && old.links == book.links {
                                self.layers.migrate(
                                    m.snapshot,
                                    job.snapshot,
                                    same,
                                    book.pages.len(),
                                );
                            }
                        }
                        self.vectors.forget(m.snapshot);
                        self.layers.forget(m.snapshot);
                    }
                    if let Kind::Revert(snapshot, _) = job.kind {
                        app.code_send(
                            &m.plugin,
                            "winc/releaseView",
                            Json::object([
                                ("view", number(m.view)),
                                ("snapshot", number(m.snapshot)),
                            ]),
                        );
                        self.ink.forget(m.view, m.snapshot);
                        self.cache.forget(m.snapshot);
                        m.snapshot = snapshot;
                        m.visible.clear();
                        m.port = Port::default();
                        m.parked.clear();
                        m.text = Default::default();
                        m.raster = Default::default();
                    } else if m.live.is_some() {
                        m.publish(app, &job, &mut self.cache, &book);
                    }
                    if let Some((tools, history)) = m.spec.tools.clone().zip(book.history) {
                        // 新会话的批注版本从排版结果开始，不能沿用已释放会话的版本。
                        if !reverting
                            && !app.page_request_pending(m.doc)
                            && let Some(doc) = app.editor.document_mut(m.doc)
                            && !doc.is_dirty()
                        {
                            doc.revision = history.version;
                        }
                        let mut e = EditorState::new(tools, history, job.source.is_some());
                        if let Some((tools, active)) = self
                            .saved_ports
                            .remove(&(m.doc, m.id.clone()))
                            .and_then(|s| s.tools)
                            && tools
                                .iter()
                                .map(|t| t.kind)
                                .eq(e.bar.tools.iter().map(|t| t.kind))
                        {
                            e.bar.tools = tools;
                            e.bar.active = active;
                        }
                        if let Some(old) = m.edit.take() {
                            e.seq = old.seq;
                            e.bar.active = old.bar.active;
                            e.bar.tools = old.bar.tools
                        }
                        m.edit = Some(Box::new(e));
                        m.sync_dirty(app);
                    } else {
                        m.edit = None;
                    }
                    book.picture = app
                        .plugin_page(m.doc)
                        .and_then(|page| page.file.as_deref())
                        .is_some_and(crate::app::preview::images::is_picture_file);
                    m.book = Some(book);
                }
                (Answer::Rejected(reason), Kind::Edit(_, seq) | Kind::Revert(_, seq)) => {
                    if m.edit.as_ref().is_some_and(|e| e.retrying) {
                        return m.reject(app, job.kind, Instant::now());
                    }
                    if let Some(e) = m.edit.as_mut() {
                        if matches!(job.kind, Kind::Edit(..)) {
                            if e.complete_edit(seq, None)
                                && app.keyboard_page() == Some(m.doc)
                                && app.focus == Focus::Editor
                                && app.ime.field_preedit.is_empty()
                            {
                                self.focus = Some(m.view);
                                app.focus_caption(m.doc);
                            }
                            e.layers.clear();
                            e.selected = None;
                        }
                        e.rejected += 1;
                        e.revert = None;
                    }
                    m.sync_dirty(app);
                    app.notify(NoticeKind::Error, reason);
                }
                (Answer::Edited(change), Kind::Edit(_, seq)) => {
                    let Some(e) = m.edit.as_mut() else { return };
                    e.complete_edit(seq, Some(change.history));
                    if app.page_request_pending(m.doc) {
                        e.history.dirty = true;
                    }
                    e.record(change.record);
                    for i in change.invalidate {
                        e.layers.remove(&i);
                        e.missing.remove(&i);
                    }
                    e.selected = None;
                    if e.history.version == change.history.version
                        && let Some((index, layer)) = change.put
                        && m.visible.contains(&index)
                        && !e.store(index, layer)
                    {
                        job.log_rejection(app, t!("plugin-view-invalid"));
                        app.notify(NoticeKind::Error, t!("plugin-view-failed"))
                    }
                    m.sync_dirty(app);
                }
                (Answer::Objects(layer, i), Kind::Objects(..)) => {
                    if let Some(e) = &mut m.edit
                        && matches!(job.kind,Kind::Objects(_,v,_) if v==e.history.version)
                        && !e.store(i, layer)
                    {
                        job.log_rejection(app, t!("plugin-view-invalid"));
                        app.notify(NoticeKind::Error, t!("plugin-view-failed"));
                    }
                }
                (Answer::Rejected(_), _) => return m.reject(app, job.kind, Instant::now()),
                (Answer::Error(_, Some(code)), kind) if code == f64::from(host::BUSY) => {
                    m.backoff(kind, Instant::now());
                    if matches!(kind, Kind::Layout) {
                        for i in (0..self.mounts.len()).rev() {
                            let other = &self.mounts[i];
                            if other.plugin == job.plugin && other.releasable(app) {
                                self.remove(app, i);
                            }
                        }
                    }
                }
                (Answer::Error(error, code), Kind::Layout) => {
                    if code == Some(f64::from(host::TOO_LARGE)) {
                        if m.released > job.token {
                            if let Some(live) = &mut m.live {
                                live.retry();
                            }
                            return;
                        }
                        if let Some(i) = self.mounts.iter().position(|other| {
                            other.plugin == job.plugin
                                && other.view != job.view
                                && other.releasable(app)
                        }) {
                            self.mounts[at].backoff(job.kind, Instant::now());
                            self.remove(app, i);
                            return;
                        }
                        let m = &mut self.mounts[at];
                        // 排版期间编号已改变时，继续请求新的排版。
                        m.retry = (job.layout_revision == m.spec.layout_revision)
                            .then_some(Retry::Capacity);
                    } else {
                        m.retry = None;
                    }
                    self.mounts[at].layout_error(app, *error);
                }
                (Answer::Map(reply), Kind::Map(q)) => m.mapped(app, q, *reply),
                (Answer::Vector(page), Kind::Vector(index)) => {
                    self.vectors.insert(m.snapshot, index, page);
                }
                (Answer::Pixels(px), Kind::Tile(d)) => {
                    let visible = m.shown
                        && m.book.as_ref().is_some_and(|book| {
                            std::iter::once(&m.port)
                                .chain(m.parked.iter().map(|p| &p.1))
                                .any(|port| {
                                    if !port.shown {
                                        return false;
                                    }
                                    let hit = d
                                        .tile
                                        .destination(port.rect(book, d.tile.index), port.dpr)
                                        .intersect(port.clip);
                                    hit.w > 0. && hit.h > 0.
                                })
                        });
                    // 额度不足以同时容纳新旧两个版本时，放弃保留的旧画面。
                    if visible && !self.cache.room(d.tile) {
                        for other in &mut self.mounts {
                            other.release_all(&mut self.cache);
                        }
                    }
                    let m = &mut self.mounts[at];
                    if !self.cache.insert(d.tile, px) {
                        job.log_rejection(app, t!("plugin-view-invalid"));
                        m.raster.reject(d.tile, Instant::now());
                        app.request_redraw();
                        return;
                    }
                    m.raster.wanted.retain(|t| t.tile != d.tile);
                    if !visible {
                        return;
                    }
                }
                (Answer::Text(layer), Kind::Layer(k)) => {
                    let resolve = m.text.urgent == Some(k.index) && k.geometry;
                    m.accept(layer, k, &mut self.layers);
                    if resolve
                        && let Some(d) = &self.drag
                        && d.view == m.view
                        && matches!(app.pointer.drag,Drag::PageText{doc,code:None} if doc==m.doc)
                    {
                        m.select(
                            &self.layers,
                            app.pointer.mouse,
                            if d.moved { 1 } else { d.count },
                            d.moved,
                        );
                    }
                }
                _ => return,
            }
            app.request_redraw();
            return;
        }
        m.reject(app, job.kind, Instant::now());
    }

    fn tick(&mut self, app: &mut App, now: Instant) -> Option<Instant> {
        let mut wake = None;
        let mut due = |at: Instant| wake = Some(wake.map_or(at, |old: Instant| old.min(at)));
        for at in (0..self.mounts.len()).rev() {
            let m = &mut self.mounts[at];
            if app.plugin_page(m.doc).is_some_and(|page| page.detached()) && m.edit.is_some() {
                m.failed = true;
                continue;
            }
            if !app.plugin_page(m.doc).is_some_and(|page| m.matches(page))
                || app
                    .plugins
                    .as_ref()
                    .and_then(|p| p.code.running.get(&*m.plugin))
                    .is_none_or(|p| p.generation != m.launch)
            {
                self.remove(app, at);
                continue;
            }
            if let Some(hidden) = m.hidden_since
                && m.releasable(app)
            {
                let release = hidden + Duration::from_secs(HIDDEN_SECONDS);
                if now >= release {
                    self.remove(app, at);
                    continue;
                }
                due(release);
            }
            if m.live.is_some() {
                m.sync_live(app, &mut self.jobs, &self.layers, now, &mut due);
            }
            // 排版期间开始批注时，保留当前快照，待操作确认后重新排版。
            if let Some(live) = &mut m.live
                && m.edit.as_ref().is_some_and(|e| e.pending())
                && let Some(job) = self
                    .jobs
                    .iter_mut()
                    .find(|j| j.view == m.view && !j.cancelled && matches!(j.kind, Kind::Layout))
            {
                job.cancel(app, now);
                live.retry();
            }
            for port in std::iter::once(&mut m.port).chain(m.parked.iter_mut().map(|p| &mut p.1)) {
                if let Some(at) = port.settle {
                    if at <= now {
                        port.settle = None;
                        app.request_redraw()
                    } else {
                        due(at)
                    }
                }
                if let Some(old) = &mut port.fallback
                    && let Some(at) = old.until
                {
                    if at <= now {
                        old.until = None;
                        app.request_redraw()
                    } else {
                        due(at)
                    }
                }
            }
            m.raster.failed.retain(|(_, at)| {
                if *at > now {
                    due(*at);
                    true
                } else {
                    app.request_redraw();
                    false
                }
            });
        }
        self.tend_canvases(app, now, &mut due);
        for i in (0..self.jobs.len()).rev() {
            let j = &mut self.jobs[i];
            if matches!(j.stage, Stage::Decoding) && !j.cancelled {
                continue;
            }
            if !j.current(app) {
                if matches!(j.kind, Kind::Edit(..))
                    && !j.cancelled
                    && app
                        .plugins
                        .as_ref()
                        .and_then(|p| p.code.running.get(&*j.plugin))
                        .is_some_and(|p| p.generation == j.launch && p.receiving())
                {
                    continue;
                }
                self.jobs.swap_remove(i);
                continue;
            }
            let sent = matches!(j.stage, Stage::Sent);
            if !sent && j.cancelled {
                if j.lease.is_some() || now >= j.until {
                    self.jobs.swap_remove(i);
                } else {
                    due(j.until);
                }
                continue;
            }
            if sent
                && !j.cancelled
                && let Some(p) = &app.plugins
            {
                j.allow_save(&p.code.saving);
            }
            if j.until > now {
                due(j.until);
                continue;
            }
            if sent
                && !j.cancelled
                && let Some(p) = app
                    .plugins
                    .as_ref()
                    .and_then(|p| p.code.running.get(&*j.plugin))
                && let Some(peer) = &p.peer
                && p.read < *j.expiry_read.get_or_insert_with(|| peer.received())
            {
                due(now + documents::RETRY);
                continue;
            }
            app.code_log(
                &j.plugin,
                &stamped(&t!("plugin-log-view-expired", id = j.id.to_string())),
            );
            if j.cancelled {
                self.jobs.swap_remove(i);
                continue;
            }
            j.cancel(app, now);
            due(j.until);
            if let Some(m) = self.mounts.iter_mut().find(|m| m.view == j.view) {
                if sent
                    && matches!(j.kind, Kind::Edit(..) | Kind::Revert(..))
                    && let Some(e) = &mut m.edit
                {
                    // 重试沿用原版本和序号，不能将超时后收到的版本作为另一次编辑的起点。
                    e.retrying = true;
                }
                m.backoff(j.kind, now);
            } else if let Some(c) = self.canvases.iter_mut().find(|c| c.view == j.view) {
                c.backoff(now);
            }
        }
        let start = Instant::now();
        for i in 0..4 {
            let Ok((token, done)) = self.rx.try_recv() else {
                break;
            };
            self.complete(app, token, done);
            if i == 3 || start.elapsed() >= Duration::from_micros(100) {
                due(now);
                break;
            }
        }
        self.start_canvases(app, now, &mut due);
        // 文件准备完成后与其他请求共用窗口额度。等待期间继续持有原来的文件配额。
        while !self.full() {
            let room = self
                .jobs
                .iter()
                .filter(|j| {
                    !j.cancelled
                        && !matches!(j.stage, Stage::Preparing)
                        && matches!(j.kind, Kind::Tile(_) | Kind::Vector(_))
                })
                .count()
                < tiles::SLOTS;
            let Some(i) = self.jobs.iter().position(|j| {
                !j.cancelled
                    && matches!(j.stage, Stage::Preparing)
                    && j.lease.is_some()
                    && (room || !matches!(j.kind, Kind::Tile(_)))
            }) else {
                break;
            };
            let mut job = self.jobs.swap_remove(i);
            if let Kind::Frame(shot) = job.kind {
                if self.send_frame(app, &mut job) {
                    due(job.until);
                    self.jobs.push(job);
                } else {
                    self.reject_frame(app, job.view, shot);
                }
                continue;
            }
            let Some(m) = self.mounts.iter_mut().find(|m| m.view == job.view) else {
                continue;
            };
            if job.send(app, m, &self.jobs) {
                due(job.until);
                self.jobs.push(job);
            } else {
                m.reject(app, job.kind, now);
            }
        }
        self.advance_text(app, &mut due);
        let mut budget = 8;
        for at in 0..self.mounts.len() {
            if let Some(Retry::Busy(retry, _)) = self.mounts[at].retry
                && retry > now
            {
                due(retry);
            }
            while let Some(kind) = self.next(&self.mounts[at], now) {
                if budget == 0 {
                    due(now);
                    return wake;
                }
                budget -= 1;
                let before = self.jobs.len();
                if !self.start(app, at, kind, now) {
                    if matches!(kind, Kind::Edit(..) | Kind::Revert(..)) {
                        self.mounts[at].reject(app, kind, now)
                    } else {
                        self.mounts[at].failed = true;
                    }
                    app.request_redraw();
                    break;
                }
                if before == self.jobs.len() {
                    due(now + Duration::from_millis(120));
                    break;
                }
                if let Some(job) = self.jobs.last() {
                    due(job.until)
                }
            }
        }
        wake
    }
}

impl App {
    /// 标签关闭时取消未完成的请求并释放插件中的视图。
    pub(in crate::app::plugins) fn release_document_views(&mut self, doc: DocumentId) {
        if let Some(p) = self.plugins.as_mut() {
            p.code.staged.remove(&doc);
            if let Some(page) = p.pages.get(doc)
                && let Some(process) = p.code.running.get_mut(&page.plugin)
            {
                process.cancel_stage_read(doc);
            }
        }
        let Some(mut views) = self.plugins.as_mut().and_then(|p| p.code.views.take()) else {
            return;
        };
        for i in (0..views.mounts.len()).rev() {
            if views.mounts[i].doc == doc {
                views.remove(self, i)
            }
        }
        views.release_canvases(self, doc);
        views.saved_ports.retain(|(d, _), _| *d != doc);
        if let Some(p) = self.plugins.as_mut() {
            p.code.views = Some(views)
        }
    }

    /// 本帧未绘制的视口停止预取并交还缓存。
    pub(in crate::app::plugins) fn finish_document_frame(&mut self) {
        let Some(mut views) = self.plugins.as_mut().and_then(|p| p.code.views.take()) else {
            return;
        };
        let density = views.visible_density();
        let reduce = density < views.density;
        if views.density != density {
            views.density = density;
            self.request_redraw();
        }
        views.cache.advance();
        views.ink.advance();
        for m in &mut views.mounts {
            m.parked
                .retain(|(id, _)| self.editor.panes.tree.contains(*id));
            let mut released = Vec::new();
            for port in std::iter::once(&mut m.port).chain(m.parked.iter_mut().map(|p| &mut p.1)) {
                port.shown = std::mem::take(&mut port.seen);
                if reduce && port.shown && port.dpr > density {
                    m.raster.wanted.clear();
                }
                if !port.shown {
                    port.visible.clear();
                    if let Some(old) = port.fallback.take() {
                        released.push(old);
                    }
                }
            }
            for old in released {
                m.release(&old, &mut views.cache);
            }
            if !m.parked.is_empty() {
                m.visible.sort_unstable();
                m.visible.dedup();
                m.raster.prioritise();
            }
            let shown = std::mem::take(&mut m.seen);
            if shown {
                m.hidden_since = None;
            } else if m.shown {
                m.hidden_since = Some(Instant::now());
                views.ink.forget(m.view, m.snapshot);
                if let Some(e) = &mut m.edit {
                    e.layers.clear()
                }
                m.text.copy = None;
                m.text.query = None;
                m.text.urgent = None;
                m.text.partial = None;
                views.cache.forget(m.snapshot);
                views.layers.forget(m.snapshot);
                m.raster.wanted.clear();
                m.visible.clear();
            }
            if shown && let Some(e) = &mut m.edit {
                e.layers.retain(|i, _| m.visible.contains(i));
                e.missing.retain(|i| m.visible.contains(i));
            }
            m.shown = shown;
        }
        views.layers.reserve(&views.mounts);
        for job in &mut views.jobs {
            let mount = views.mounts.iter().find(|m| m.view == job.view);
            let obsolete = match job.kind {
                Kind::Edit(..) | Kind::Revert(..) | Kind::Frame(_) => false,
                Kind::Objects(i, ..) => !mount.is_some_and(|m| m.shown && m.visible.contains(&i)),
                Kind::Vector(i) => !mount
                    .is_some_and(|m| m.shown && m.raster.wanted.iter().any(|d| d.tile.index == i)),
                Kind::Layout | Kind::Map(_) => mount.is_some_and(|m| m.live.is_some() && !m.shown),
                Kind::Tile(d) => {
                    !mount.is_some_and(|m| m.raster.wanted.iter().any(|t| t.tile == d.tile))
                }
                Kind::Layer(k) => !mount.is_some_and(|m| {
                    m.shown
                        && (!k.geometry
                            || m.visible.contains(&k.index)
                            || m.text.urgent == Some(k.index))
                }),
            };
            if obsolete {
                if matches!(job.kind, Kind::Layer(_))
                    && let Some(m) = views.mounts.iter_mut().find(|m| m.view == job.view)
                {
                    m.text.partial = None
                }
                if matches!(job.kind, Kind::Layout)
                    && let Some(m) = views.mounts.iter_mut().find(|m| m.view == job.view)
                    && let Some(live) = &mut m.live
                {
                    live.attempted = None;
                }
                job.cancel(self, Instant::now());
            }
        }
        views.finish_canvases(self);
        if let Some(p) = self.plugins.as_mut() {
            p.code.views = Some(views)
        }
        if self.bars.find.open
            && !self.bars.search.query.is_empty()
            && self.document_count().is_none()
            && self.document_findable()
        {
            self.document_find(None);
        }
    }

    /// 处理有限数量的应答并返回最早的唤醒时间。
    pub(in crate::app::plugins::code) fn document_tick(&mut self, now: Instant) -> Option<Instant> {
        let mut views = self.plugins.as_mut()?.code.views.take()?;
        // 发送失败只记录进程状态，恢复视图所有权后由进程调度统一收集并处理。
        let wake = views.tick(self, now);
        if !views.jobs.is_empty()
            || !views.mounts.is_empty()
            || !views.canvases.is_empty()
            || !views.saved_ports.is_empty()
        {
            self.plugins.as_mut()?.code.views = Some(views)
        }
        // 批注会话开始或结束时工具栏随之出现或消失。
        if self
            .document_search_top()
            .is_some_and(|y| y != self.layout.search.y)
        {
            self.relayout();
        }
        wake
    }

    /// 只接收当前进程代次内已经发送的请求的应答。
    pub(in crate::app::plugins::code) fn view_reply(
        &mut self,
        plugin: &str,
        id: u64,
        body: Option<Arc<str>>,
    ) -> bool {
        let proxy = self.link.proxy.clone();
        let Some(plugins) = self.plugins.as_mut() else {
            return false;
        };
        let Some(views) = plugins.code.views.as_deref_mut() else {
            return false;
        };
        let Some(at) = views.jobs.iter().position(|j| {
            &*j.plugin == plugin
                && j.id == id
                && plugins
                    .code
                    .running
                    .get(plugin)
                    .is_some_and(|p| p.generation == j.launch)
        }) else {
            return false;
        };
        let j = &mut views.jobs[at];
        if !matches!(j.stage, Stage::Sent) {
            return true;
        }
        if !j.cancelled {
            j.allow_save(&plugins.code.saving);
        }
        if j.cancelled {
            views.jobs.swap_remove(at);
            self.code_log(
                plugin,
                &stamped(&t!("plugin-log-view-late", id = id.to_string())),
            );
            return true;
        }
        let m = views.mounts.iter_mut().find(|m| m.view == j.view);
        if m.is_none() && !matches!(j.kind, Kind::Frame(_)) {
            return true;
        }
        j.stage = Stage::Decoding;
        // 超限的成功应答不能当作插件拒绝操作，否则会丢弃尚未核实的修改。
        let Some(body) = body else {
            let _ = views.tx.send((j.token, Done::Failed));
            return true;
        };
        let (kind, token, lease) = (j.kind, j.token, j.lease.take());
        let (spec, partial, state) = m.map_or_else(Default::default, |m| {
            let partial = if matches!(kind, Kind::Layer(_)) {
                m.text.partial.take().map(|(_, l)| l)
            } else {
                None
            };
            let pages = m.book.as_ref().map_or(0, |b| b.pages.len());
            (m.spec.clone(), partial, (pages, m.edit_context(kind)))
        });
        views.worker(proxy, token, false, move || {
            wire::decode(&body, kind, token, lease, spec, partial, state).map(Done::Decoded)
        });
        true
    }
}
#[cfg(test)]
mod tests;
