//! 在后台读取刚打开的文件。
//!
//! 打开文件时标签立即出现（尚未读取，见 `Document::is_pending`），读取、解码、建立行索引都在后台
//! 进行，读好后换入标签；界面线程不等待磁盘，耗时再长窗口仍然响应。
//!
//! 当前标签正在读取时先不绘制新的一帧，超过 [`HOLD`] 仍未读好才绘制「正在读取」和读了多少，
//! 因为多数文件在两帧以内读完，界面上没有可见的停顿。之后要执行的动作先记下来，读好后由
//! [`App::when_loaded`] 执行。

use std::collections::HashMap;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use winc_editor::{LoadedFile, ReadProgress};

use super::*;
use crate::app::lsp::LspSource;
use crate::app::tickets::Tickets;

/// 当前标签正在读取时，最多保留上一帧不绘制多久。
///
/// 取 100 ms：RAIL 模型把 100 ms 以内的响应视为即时；超过该时长仍未读好时先绘制「正在读取」，
/// 让用户知道读取正在进行、可以切走。
const HOLD: Duration = Duration::from_millis(100);

/// 显示「正在读取」期间查看读取进度的间隔，进度条用同样的时长匀速移到新读到的位置。
const PROGRESS_STEP: Duration = Duration::from_millis(100);

/// 文件读好之后要执行的回调。
type Then = Box<dyn FnOnce(&mut App)>;

/// 后台读取完成的结果：标签、读取代号、文件内容。
type LoadBack = (DocumentId, u64, LoadedFile);

/// 在后台读取的、刚打开的文件。
pub(crate) struct Loads {
    /// 各标签在等待的那一次读取；同一个标签同时只读取一次。
    pub(in crate::app) tickets: Tickets<DocumentId>,
    /// 后台读取结果的通道：发送端交给工作线程，接收端由界面线程轮询。
    pub(in crate::app) results: (mpsc::Sender<LoadBack>, mpsc::Receiver<LoadBack>),
    /// 各标签读好之后要执行的动作。
    pub(in crate::app) then: Vec<(DocumentId, Then)>,
    /// 当前标签开始读取的时刻：到 [`HOLD`] 之前不绘制新的一帧。
    pub(in crate::app) since: Option<(DocumentId, Instant)>,
    /// 是否因正在读取而跳过了一帧：读取完成或到达 [`HOLD`] 时重绘。
    pub(in crate::app) held: bool,
    /// 各标签正在进行的读取的进度。
    pub(in crate::app) progress: HashMap<DocumentId, ReadProgress>,
    /// 「正在读取」的进度条。
    pub(in crate::app) bar: Option<ReadingBar>,
}

/// 「正在读取」的进度条：从 `from` 匀速移到 `to`；没有时钟（关闭了动画效果）时停在 `to`。
#[derive(Clone, Copy)]
pub(in crate::app) struct ReadingBar {
    id: DocumentId,
    from: f32,
    to: f32,
    pub(in crate::app) clock: Option<Clock>,
}

impl ReadingBar {
    /// 进度条此刻的位置（0 到 1）。
    fn value(&self) -> f32 {
        match self.clock {
            Some(clock) => self.from + (self.to - self.from) * clock.linear(),
            None => self.to,
        }
    }

    /// 移动结束后停在终点。
    pub(in crate::app) fn settle(&mut self) {
        if self.clock.is_some_and(|c| c.done()) {
            (self.from, self.clock) = (self.to, None);
        }
    }
}

impl Default for Loads {
    fn default() -> Self {
        Self {
            tickets: Tickets::default(),
            results: mpsc::channel(),
            then: Vec::new(),
            since: None,
            held: false,
            progress: HashMap::new(),
            bar: None,
        }
    }
}

impl App {
    /// 启动时没有读取的当前标签交给后台读取；`jumps` 中的文档读好以后跳到指定位置。
    pub(crate) fn load_at_launch(
        &mut self,
        jumps: Vec<(DocumentId, winc_editor::goto::TargetPos)>,
    ) {
        for index in 0..self.editor.documents.len() {
            let doc = &self.editor.documents[index];
            if !doc.is_pending() {
                self.config_opened(doc.id);
            }
        }
        for (id, pos) in jumps {
            let then: Then = Box::new(move |app| app.jump_to_target(pos));
            self.disk.loads.then.push((id, then));
        }
        self.load_active_in_background();
        self.watch_document_dirs();
    }

    /// 当前标签尚未读取、也没有正在进行的读取时，交给后台读取。
    pub(in crate::app) fn load_active_in_background(&mut self) {
        if let Some(index) = self.editor.active {
            self.load_in_background(index);
        }
    }

    /// 第 `index` 个文档尚未读取时在后台读取；正在读取时不重复。
    pub(in crate::app) fn load_in_background(&mut self, index: usize) {
        let Some(job) = self.editor.begin_load(index) else {
            return;
        };
        let id = job.id();
        if self.disk.loads.tickets.is_waiting(&id) {
            return;
        }
        let ticket = self.disk.loads.tickets.issue(id);
        if self.editor.active == Some(index) {
            self.disk.loads.since = Some((id, Instant::now()));
        }
        self.disk.loads.progress.insert(id, job.progress());
        let sender = self.disk.loads.results.0.clone();
        self.spawn_then(UserEvent::Loaded, move || {
            let _ = sender.send((id, ticket, job.run()));
        });
    }

    /// 取消文档 `id` 还在进行的后台读取：标签关闭后不再需要结果，远端的大文件不再继续复制。
    pub(in crate::app) fn cancel_load(&mut self, id: DocumentId) {
        if let Some(progress) = self.disk.loads.progress.remove(&id) {
            progress.cancel();
        }
    }

    /// 收取后台读取完成的文件（见 [`Loads`]）并换入标签；结果属于当前标签时执行记录的动作。
    pub(in crate::app) fn poll_loads(&mut self) {
        while let Ok((id, ticket, loaded)) = self.disk.loads.results.1.try_recv() {
            if !self.disk.loads.tickets.redeem(&id, ticket) {
                continue;
            }
            self.disk.loads.progress.remove(&id);
            if self.disk.loads.bar.is_some_and(|b| b.id == id) {
                self.disk.loads.bar = None;
            }
            if self.disk.loads.since.is_some_and(|(s, _)| s == id) {
                self.disk.loads.since = None;
            }
            self.accept_loaded_file(id, loaded);
        }
        // 已关闭的标签不再等待读取结果。
        let editor = &self.editor;
        self.disk
            .loads
            .then
            .retain(|(id, _)| editor.index_of(*id).is_some());
    }

    pub(super) fn accept_loaded_file(&mut self, id: DocumentId, loaded: LoadedFile) {
        // 已不存在的文件不再留在最近打开的文件中：快速打开里点开的可能是别处删掉的文件。
        if let Some(path) = loaded.missing() {
            let path = path.to_path_buf();
            self.forget_recent(&[path]);
        }
        let created = loaded.new_file();
        let Some(index) = self.editor.finish_load(loaded) else {
            return;
        };
        self.wake_hex(index);
        // 先回到上次的位置，为它记录的跳转（`run_when_loaded`）在后，以跳转为准。
        self.restore_text_place(index);
        self.lsp_opened(id);
        self.run_problems_opened(index);
        self.decide_manifest(id);
        self.apply_plugin_problems_to_document(id);
        // 未读取的标签不参与磁盘同步，读取期间文件可能再次被修改：读完后按路径同步一次元数据。
        if let Some(path) = self.editor.documents[index].path.clone() {
            self.sync_documents(|p| p == path);
        }
        self.diff_source_loaded(index);
        // 不是当前标签时记录的动作保留，再次切到该标签时由 `run_when_loaded` 执行。
        if self.editor.active == Some(index) {
            self.loaded_active();
            self.run_when_loaded();
            if created {
                self.announce_new_file();
            }
        }
    }

    /// 当前标签刚读取完成：重新布局、提示只读的原因并请求重绘，保留刚恢复的视口。
    fn loaded_active(&mut self) {
        self.caches.sticky_cache.clear();
        self.relayout();
        self.announce_readonly();
        self.clamp_scroll();
        self.request_redraw();
    }

    /// 在不切换当前标签的情况下打开 `path`，用后台已读好的 `opened` 建立文档，返回文档标识。
    ///
    /// `path` 对应的文件不存在时，文档成为只在保存时才写入磁盘的新文件。
    pub(in crate::app) fn open_in_background(
        &mut self,
        path: &Path,
        opened: winc_editor::Opened,
    ) -> DocumentId {
        let active = self.editor.active().map(|doc| doc.id);
        let index = self.editor.open_tab_or_new(path);
        let id = self.editor.documents[index].id;
        self.editor.active = active.and_then(|id| self.editor.index_of(id));
        if let Some(job) = self.editor.begin_load(index) {
            self.accept_loaded_file(id, job.with_opened(opened));
        }
        self.relayout();
        self.request_redraw();
        id
    }

    /// 当前标签读取完成后执行 `then`；当前标签已经读好时立即执行，此前为它记录的动作先执行。
    ///
    /// 跳转、选中都针对当前标签：读取完成时已切到其他标签的（例如命令行一次打开多个带行号的
    /// 文件），留到再次切到该标签时执行；标签已关闭的不执行。
    pub(in crate::app) fn when_loaded(&mut self, then: impl FnOnce(&mut App) + 'static) {
        match self
            .editor
            .active()
            .filter(|d| d.is_pending())
            .map(|d| d.id)
        {
            Some(id) => self.disk.loads.then.push((id, Box::new(then))),
            None => {
                self.run_when_loaded();
                then(self);
            }
        }
    }

    /// 当前标签已经读好时，执行为它记录的、尚未执行的动作（见 [`App::when_loaded`]）。
    ///
    /// 读好时切走了的标签，动作在这里补上：切换标签的路径很多，因此在每帧绘制之前调用。
    pub(in crate::app) fn run_when_loaded(&mut self) {
        let Some(id) = self
            .editor
            .active()
            .filter(|d| !d.is_pending())
            .map(|d| d.id)
        else {
            return;
        };
        for (_, then) in extract(&mut self.disk.loads.then, |(i, _)| *i == id) {
            then(self);
        }
    }

    /// 在文本编辑器中打开文件 `path`，读好以后执行 `then`（见 [`App::when_loaded`]）。
    ///
    /// 换了标签时，`then` 中的跳转直接到位，不做平滑滚动：平滑滚动用于在同一文档内保持位置感，
    /// 刚换来的文档没有可保持的位置，动画只会推迟目标行出现。
    pub(in crate::app) fn open_path_then(
        &mut self,
        path: &Path,
        then: impl FnOnce(&mut App) + 'static,
    ) {
        self.open_then(path, false, None, then);
    }

    /// 同 [`Self::open_path_then`]，启用预览标签时在预览标签中打开（见 [`App::preview_path`]）。
    pub(in crate::app) fn preview_path_then(
        &mut self,
        path: &Path,
        then: impl FnOnce(&mut App) + 'static,
    ) {
        self.open_then(path, self.preview_on_click(), None, then);
    }

    /// 打开诊断或导航结果，读取前记录提供位置的服务器。
    pub(in crate::app) fn open_lsp_path_then(
        &mut self,
        path: &Path,
        source: Option<LspSource>,
        then: impl FnOnce(&mut App) + 'static,
    ) {
        self.open_then(path, false, source.map(super::files::OpenOrigin::Lsp), then);
    }

    /// 打开调试器栈帧指向的文件，不记入最近打开的文件列表。
    pub(in crate::app) fn open_debug_path_then(
        &mut self,
        path: &Path,
        then: impl FnOnce(&mut App) + 'static,
    ) {
        self.open_then(path, false, Some(super::files::OpenOrigin::Debug), then);
    }

    fn open_then(
        &mut self,
        path: &Path,
        preview: bool,
        origin: Option<super::files::OpenOrigin>,
        then: impl FnOnce(&mut App) + 'static,
    ) {
        let from = self.editor.active().map(|d| d.id);
        // 要跳到文件中的位置，总在文本编辑器中打开。
        self.open_file_text(path, preview, false, None, origin);
        let switched = self.editor.active().map(|d| d.id) != from;
        self.when_loaded(move |app| {
            then(app);
            if switched {
                app.scroll.glide = None;
            }
        });
    }

    /// 标签 `id` 正在读取时读了多少（0 到 1）；不在读或还不知道文件大小时为 `None`。
    pub(crate) fn reading_progress(&self, id: DocumentId) -> Option<f32> {
        self.disk.loads.progress.get(&id)?.fraction()
    }

    /// 标签 `id` 的「正在读取」上进度条的位置；还没有开始显示进度时在起点。
    pub(crate) fn reading_bar(&self, id: DocumentId) -> Option<f32> {
        self.reading_progress(id)?;
        let bar = self.disk.loads.bar.filter(|b| b.id == id);
        Some(bar.map_or(0.0, |b| b.value()))
    }

    /// 当前标签显示着「正在读取」时，读到了新的位置就让进度条移过去；返回下次查看的时刻。
    pub(in crate::app) fn reading_tick(&mut self, now: Instant) -> Option<Instant> {
        let id = self.editor.active().filter(|d| d.is_pending())?.id;
        if self.holding_frame(now).is_some() {
            return None;
        }
        let to = self.reading_progress(id)?;
        let bar = self.disk.loads.bar.filter(|b| b.id == id);
        if bar.is_none_or(|b| (to - b.to).abs() >= 0.001) {
            let from = bar.map_or(0.0, |b| b.value());
            let clock = self.clock(PROGRESS_STEP);
            self.disk.loads.bar = Some(ReadingBar {
                id,
                from,
                to,
                clock,
            });
            self.request_redraw();
        }
        Some(now + PROGRESS_STEP)
    }

    /// 当前标签正在读取、且尚未到 [`HOLD`] 时，返回可以跳过绘制的截止时刻。
    pub(in crate::app) fn holding_frame(&self, now: Instant) -> Option<Instant> {
        let (id, since) = self.disk.loads.since?;
        let active = self.editor.active()?;
        let until = since + HOLD;
        (active.id == id && active.is_pending() && now < until).then_some(until)
    }
}

/// 从 `items` 中取出 `take` 返回 `true` 的元素，按原来的顺序返回。
fn extract<T>(items: &mut Vec<T>, mut take: impl FnMut(&T) -> bool) -> Vec<T> {
    let (taken, kept) = std::mem::take(items).into_iter().partition(|t| take(t));
    *items = kept;
    taken
}
