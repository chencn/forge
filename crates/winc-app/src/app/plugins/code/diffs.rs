//! `winc/showDiff`：在差异标签中比较插件给出的两侧，以及关闭这些标签时告知插件。
//!
//! 标签与「与其他标签比较」使用同一套差异视图。文件一侧取已打开文档的内容，没有打开时在工作线程
//! 上读取文件，准备好的差异由 [`App::code_wake`] 取走后打开并应答，界面线程不等待。

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use winc_editor::diff_view::{DiffSide, DiffView};
use winc_editor::display_name;
use winc_editor::shell::{Cancel, PLUGIN_TEXT_LIMIT};

use super::host::{FAILED, UNREACHABLE};
use super::messages::{MAX_TITLE, Reason, Request, plain};
use super::place::{FileRef, read_file_ref};
use super::*;
use crate::app::workspace::compare::{
    OpenedText, compare_view_cancellable, read_for_compare, title_of,
};

/// 一个插件同时准备的差异数的上限。
pub(super) const MAX_RUNNING: usize = 8;
/// `id` 最多的字符数。
pub(super) const MAX_ID: usize = 256;

/// 一侧的内容：插件给出的文字，或文件的位置。
#[derive(Debug, Clone, PartialEq, Eq)]
enum Content {
    Text(String),
    Snapshot(FileRef),
    File(FileRef),
}

/// 一侧的请求：栏标题与内容。
#[derive(Debug, Clone, PartialEq, Eq)]
struct SideRequest {
    title: Option<String>,
    content: Content,
}

/// `winc/showDiff` 的参数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct DiffRequest {
    /// 标签标题，没有时由两栏的标题组成。
    title: Option<String>,
    /// 左侧与右侧。
    sides: [SideRequest; 2],
    /// 插件给的标识，同一标识的请求更新同一个标签。
    id: Option<String>,
}

/// 交给工作线程的一侧：文字，或文件及其已打开的文档。
enum Source {
    Text(String),
    Snapshot(PathBuf),
    File(PathBuf, Option<OpenedText>),
}

/// 区分快照和可编辑文件，换侧也视为更换来源。
#[derive(Clone, PartialEq, Eq)]
enum Identity {
    Text,
    Snapshot(PathBuf),
    File(PathBuf),
}

impl Source {
    fn identity(&self) -> Identity {
        match self {
            Self::Text(_) => Identity::Text,
            Self::Snapshot(path) => Identity::Snapshot(path.clone()),
            Self::File(path, _) => Identity::File(path.clone()),
        }
    }
}

struct Tab {
    key: Option<String>,
    revision: u64,
    sources: [Identity; 2],
}

struct Resolved {
    requested: PathBuf,
    file: scope::Identity,
}

/// 远端链接与真实路径共用已修改的文档，文件标识变化时不能沿用旧内容。
#[test]
fn remote_alias_uses_the_dirty_document() {
    let mut app = App::for_test(Editor::default(), Config::default());
    let target = winc_backend::Target::new("diff-alias").unwrap();
    let real = winc_backend::virtual_path(&target, b"/work/data");
    let link = winc_backend::virtual_path(&target, b"/work/link");
    let mut metadata = fs::Metadata {
        kind: fs::Kind::File,
        len: 0,
        modified: None,
        readonly: false,
        unix: Some(fs::Unix {
            mode: 0,
            uid: 0,
            nlink: 1,
            dev: 1,
            ino: 2,
        }),
    };
    let access = fs::FileAccess {
        root: None,
        session: None,
        limit: 64,
        deadline: Instant::now(),
        cancelled: &|| true,
    };
    let opened = winc_editor::Opened::from_snapshot(&real, &[], metadata, &access);
    app.editor.new_untitled();
    let doc = app.editor.active_mut().unwrap();
    *doc = winc_editor::Document::from_opened(doc.id, link.clone(), opened);
    doc.history.mark_unsaved();
    let mut resolved = Resolved {
        requested: link.clone(),
        file: scope::Identity::from_file((real.clone(), metadata)),
    };
    let doc = app.diff_document(&real, &resolved).unwrap().unwrap();
    assert_eq!(doc.path.as_ref(), Some(&link));
    assert!(doc.is_dirty());
    metadata.unix.as_mut().unwrap().ino += 1;
    resolved.file = scope::Identity::from_file((real.clone(), metadata));
    assert!(app.diff_document(&real, &resolved).is_err());
}

enum Stage {
    Resolved([Source; 2], [String; 2], [Option<Box<Resolved>>; 2]),
    Compared([Identity; 2], Box<DiffView>),
}

/// 工作线程准备好的差异。
struct Shown {
    job: Job,
    view: Result<Stage, (i32, String)>,
}

struct Job {
    cancel: Cancel,
    /// 发起请求时进程的启动序号。
    generation: u64,
    /// 请求的标识。
    request: Json,
    /// 方法名。
    method: &'static str,
    /// 插件给的标识。
    id: Option<String>,
    /// 标签标题。
    title: String,
    /// 刷新只作用于受理时的标签。
    original: Option<(DocumentId, u64)>,
    received: Instant,
    root: Option<PathBuf>,
    deadline: Instant,
    sequence: u64,
    receipt: workspace::Receipt,
}

/// 进程打开的差异标签和正在准备的差异。
#[derive(Default)]
pub(super) struct Diffs {
    /// 标识、标签及替换后的版本。同名标签被其他比较替换时版本递增。
    tabs: HashMap<DocumentId, Tab>,
    /// 每个标识只保留尚未完成的最新请求，条目数不超过并发上限。
    latest: HashMap<String, u64>,
    /// 后台比较的序号、请求标识和取消凭据。
    running: Vec<(u64, Json, Cancel)>,
    /// 准备好的差异，由 [`App::code_take_diffs`] 取走。
    done: Arc<Mutex<Vec<Shown>>>,
}

impl Diffs {
    /// 释放后台比较持有的弱引用所对应的结果队列。
    pub(super) fn cancel(&mut self) {
        if self.pending() {
            self.done = Arc::default();
            self.running.clear();
            self.latest.clear();
        }
    }

    /// 是否还有未应答的差异请求。
    pub(super) fn pending(&self) -> bool {
        !self.running.is_empty()
    }

    /// 文件解析和内容比较沿用同一请求标识和取消凭据。
    pub(super) fn cancel_request(&self, id: &Json) {
        for (_, request, cancel) in &self.running {
            if request == id {
                cancel.cancel();
            }
        }
    }
}

/// 读取一侧的文字、只读文件快照或文件位置，以及可选的标题。
fn side(params: &Json, field: &'static str) -> Result<SideRequest, Reason> {
    let method = "winc/showDiff";
    let bad = Reason::BadParams { method, field };
    let object = params.get(field).filter(|side| side.as_object().is_some());
    let object = object.ok_or_else(|| bad.clone())?;
    let title = match object.get("title") {
        None | Some(Json::Null) => None,
        Some(Json::String(title)) => Some(plain(title, MAX_TITLE, false)),
        Some(_) => return Err(bad),
    };
    let content = match object.get("text") {
        None | Some(Json::Null) => Content::File(read_file_ref(object, method, Some(field))?),
        Some(_)
            if ["path", "remote"]
                .iter()
                .any(|key| object.get(key).is_some_and(|value| *value != Json::Null)) =>
        {
            return Err(bad);
        }
        Some(Json::String(text)) if text.len() <= PLUGIN_TEXT_LIMIT => Content::Text(text.clone()),
        Some(file @ Json::Object(_)) => {
            Content::Snapshot(read_file_ref(file, method, Some(field))?)
        }
        Some(_) => return Err(bad),
    };
    Ok(SideRequest { title, content })
}

/// 读取 `winc/showDiff` 的参数。
pub(super) fn show_diff(params: &Json) -> Result<Request, Reason> {
    let bad = |field| Reason::BadParams {
        method: "winc/showDiff",
        field,
    };
    let title = match params.get("title") {
        None | Some(Json::Null) => None,
        Some(Json::String(title)) => Some(plain(title, MAX_TITLE, false)),
        Some(_) => return Err(bad("title")),
    };
    let id = match params.get("id") {
        None | Some(Json::Null) => None,
        Some(Json::String(id)) if !id.is_empty() && id.chars().count() <= MAX_ID => {
            Some(id.clone())
        }
        Some(_) => return Err(bad("id")),
    };
    let sides = [side(params, "left")?, side(params, "right")?];
    Ok(Request::Diff(DiffRequest { title, sides, id }))
}

/// 比较两侧 `sources`，两栏标题为 `titles`。两侧都是文件时同文件比较，右侧是文件时可以编辑。
/// 要读文件，在工作线程上调用。
fn build(
    sources: [Source; 2],
    titles: [String; 2],
    access: &fs::FileAccess<'_>,
    indent_heuristic: bool,
) -> Result<DiffView, String> {
    let cancelled = access.cancelled;
    for source in &sources {
        if let Source::File(path, Some((_, text))) = source
            && text.len_bytes() > access.limit
        {
            return Err(t!("workspace-compare-too-large", name = display_name(path)));
        }
    }
    let [left, right] = sources;
    let (left, right) = match (left, right) {
        (Source::File(old, a), Source::File(new, b)) => {
            return compare_view_cancellable(
                [old, new],
                titles,
                [a, b],
                Some(access),
                indent_heuristic,
            );
        }
        pair => pair,
    };
    let path = |source: &Source| match source {
        Source::File(path, _) => Some(path.clone()),
        Source::Text(_) | Source::Snapshot(_) => None,
    };
    let (old_path, new_path) = (path(&left), path(&right));
    let plain_text = winc_syntax::detect("");
    let language = match new_path.as_ref().or(old_path.as_ref()) {
        Some(path) => winc_syntax::detect(&display_name(path)),
        None => Some(winc_syntax::detect(&titles[1]))
            .filter(|language| !std::ptr::eq(*language, plain_text))
            .unwrap_or_else(|| winc_syntax::detect(&titles[0])),
    };
    let revision = match &right {
        Source::File(_, Some(((_, revision), _))) => Some(*revision),
        _ => None,
    };
    let text = |source: Source| match source {
        Source::Text(text) => Ok(text),
        Source::File(_, Some((_, rope))) => Ok(rope.to_string()),
        Source::File(path, None) | Source::Snapshot(path) => read_for_compare(&path, Some(access)),
    };
    let [left_title, right_title] = titles;
    let old = DiffSide::new(left_title, &text(left)?, None, language);
    if cancelled() {
        return Err(String::new());
    }
    let new = DiffSide::new(right_title, &text(right)?, new_path, language);
    if cancelled() {
        return Err(String::new());
    }
    let mut view = DiffView::new_with(old, new, indent_heuristic);
    view.source = revision;
    if view.new.path.is_none() {
        view.snapshot_path = old_path;
    }
    Ok(view)
}

impl App {
    /// 处理插件 `plugin` 的 `winc/showDiff` 请求 `id`（方法 `method`）：换算文件的位置，在
    /// 工作线程上读取并比较，准备好之后由 [`App::code_take_diffs`] 打开标签并应答。
    pub(super) fn code_show_diff(
        &mut self,
        plugin: &str,
        id: Json,
        method: &'static str,
        request: DiffRequest,
        received: Instant,
        receipt: &workspace::Receipt,
    ) {
        let running = (self.plugins.as_ref()).and_then(|p| p.code.running.get(plugin));
        if running.is_some_and(|process| process.diffs.running.len() >= MAX_RUNNING) {
            return self.code_answer(plugin, id, method, Err(host::busy(MAX_RUNNING)));
        }
        let DiffRequest {
            title,
            sides: [left, right],
            id: key,
        } = request;
        let original = running.and_then(|process| {
            let key = key.as_ref()?;
            process.diffs.tabs.iter().find_map(|(doc, tab)| {
                (tab.key.as_ref() == Some(key)
                    && self
                        .editor
                        .document(*doc)
                        .is_some_and(|doc| doc.diff.is_some() && doc.revision == tab.revision))
                .then_some((*doc, tab.revision))
            })
        });
        let root = if matches!(
            (&left.content, &right.content),
            (Content::Text(_), Content::Text(_))
        ) {
            None
        } else {
            match self.code_file_root(plugin) {
                Ok(root) => root,
                Err(error) => return self.code_answer(plugin, id, method, Err(error)),
            }
        };
        if original.is_none()
            && let Err(error) = self.code_require_interaction(plugin, method, received)
        {
            return self.code_answer(plugin, id, method, Err(error));
        }
        let left_title = t!("plugin-code-diff-left").to_owned();
        let right_title = t!("plugin-code-diff-right").to_owned();
        let left = self.code_diff_source(left, left_title);
        let both = left.and_then(|left| Ok((left, self.code_diff_source(right, right_title)?)));
        let ((old, old_title), (new, new_title)) = match both {
            Ok(both) => both,
            Err(error) => {
                let failure = Err((UNREACHABLE, error.text()));
                return self.code_answer(plugin, id, method, failure);
            }
        };
        let (mut sources, titles) = ([old, new], [old_title, new_title]);
        let remote = sources.iter().find_map(|source| match source {
            Source::File(path, _) | Source::Snapshot(path) if winc_backend::is_remote(path) => {
                Some(path.as_path())
            }
            _ => None,
        });
        let receipt = match receipt.bind(remote) {
            Ok(receipt) => receipt,
            Err(error) => return self.code_answer(plugin, id, method, Err(error)),
        };
        let deadline = Instant::now() + host::FILE_TIMEOUT;
        let title = title.unwrap_or_else(|| title_of(&titles));
        let Some(process) = (self.plugins.as_mut()).and_then(|p| p.code.running.get_mut(plugin))
        else {
            return;
        };
        process.tokens += 1;
        let sequence = process.tokens;
        let job = Job {
            cancel: Cancel::default(),
            original,
            received,
            root,
            deadline,
            sequence,
            generation: process.generation,
            receipt,
            request: id,
            method,
            id: key,
            title,
        };
        self.code_diff_work(plugin, job, move |access| {
            let mut files = [None, None];
            for (source, file) in sources.iter_mut().zip(&mut files) {
                let editable = matches!(source, Source::File(..));
                let (Source::File(path, _) | Source::Snapshot(path)) = source else {
                    continue;
                };
                let resolved = access.resolve_file(path).map_err(|e| {
                    if e.kind() == std::io::ErrorKind::PermissionDenied {
                        host::denied()
                    } else {
                        host::io_failure(path, &e)
                    }
                })?;
                let requested = std::mem::replace(path, resolved);
                if editable && (access.root.is_some() || winc_backend::is_remote(path)) {
                    let identity = access.inspect(path).map_err(|_| host::denied())?;
                    *file = Some(Box::new(Resolved {
                        requested,
                        file: scope::Identity::from_file(identity),
                    }));
                }
            }
            Ok(Stage::Resolved(sources, titles, files))
        });
    }

    fn code_diff_work(
        &mut self,
        plugin: &str,
        job: Job,
        work: impl FnOnce(&fs::FileAccess<'_>) -> Result<Stage, (i32, String)> + Send + 'static,
    ) {
        let Some(process) = self
            .plugins
            .as_mut()
            .and_then(|p| p.code.running.get_mut(plugin))
        else {
            return;
        };
        process
            .diffs
            .running
            .push((job.sequence, job.request.clone(), job.cancel.clone()));
        if let Some(key) = &job.id {
            process.diffs.latest.insert(key.clone(), job.sequence);
        }
        let done = Arc::downgrade(&process.diffs.done);
        let name = plugin.to_owned();
        let proxy = self.link.proxy.clone();
        winc_editor::background::spawn_blocking(move || {
            if done.strong_count() == 0 {
                return;
            }
            let access = fs::FileAccess {
                root: job.root.as_deref(),
                limit: PLUGIN_TEXT_LIMIT,
                session: job.receipt.session.as_ref(),
                deadline: job.deadline,
                cancelled: &|| {
                    job.cancel.is_cancelled() || done.strong_count() == 0 || !job.receipt.valid()
                },
            };
            let view = work(&access);
            let shown = Shown { job, view };
            let Some(done) = done.upgrade() else { return };
            (done.lock().unwrap_or_else(PoisonError::into_inner)).push(shown);
            if let Some(proxy) = proxy {
                let _ = proxy.send_event(UserEvent::CodePlugin(name));
            }
        });
    }

    /// 返回一侧 `side` 交给工作线程的内容和栏标题。文字一侧没有标题时为 `fallback`，文件一侧
    /// 为相对于打开的目录的路径。
    fn code_diff_source(
        &self,
        side: SideRequest,
        fallback: String,
    ) -> Result<(Source, String), place::Unreachable> {
        let SideRequest { title, content } = side;
        let file = match content {
            Content::Text(text) => return Ok((Source::Text(text), title.unwrap_or(fallback))),
            Content::Snapshot(file) => {
                return Ok((
                    Source::Snapshot(self.code_reach(&file)?),
                    title.unwrap_or(fallback),
                ));
            }
            Content::File(file) => file,
        };
        let path = self.code_reach(&file)?;
        let title = title.unwrap_or_else(|| {
            (self.relative_path(&path)).unwrap_or_else(|| path.to_string_lossy().into_owned())
        });
        Ok((Source::File(path, None), title))
    }

    /// 打开插件 `plugin` 准备好的差异并应答。请求发出之后进程停止或重新启动过的被丢弃。
    pub(super) fn code_take_diffs(&mut self, plugin: &str) {
        let Some(process) = (self.plugins.as_mut()).and_then(|p| p.code.running.get_mut(plugin))
        else {
            return;
        };
        if process.diffs.running.is_empty() {
            return;
        }
        let done = {
            let Ok(mut done) = process.diffs.done.try_lock() else {
                return;
            };
            std::mem::take(&mut *done)
        };
        process
            .diffs
            .running
            .retain(|(seq, _, _)| !done.iter().any(|s| s.job.sequence == *seq));
        let live = process.generation;
        if process.phase != Phase::Running {
            return;
        }
        for shown in done
            .into_iter()
            .filter(|shown| shown.job.generation == live)
        {
            if !self.code_process_live(plugin, live) {
                break;
            }
            self.code_open_diff(plugin, shown);
        }
    }

    /// 两侧位置核对完成后才取文档快照，随后在工作线程上比较。
    fn compare_resolved(
        &mut self,
        plugin: &str,
        shown: Job,
        mut sources: [Source; 2],
        titles: [String; 2],
        files: [Option<Box<Resolved>>; 2],
    ) {
        let identities = sources.each_ref().map(Source::identity);
        if let Some((doc, _)) = shown.original {
            let changed = self
                .plugins
                .as_ref()
                .and_then(|p| p.code.running.get(plugin))
                .and_then(|p| p.diffs.tabs.get(&doc))
                .is_none_or(|tab| tab.sources != identities);
            if changed
                && let Err(error) =
                    self.code_require_interaction(plugin, shown.method, shown.received)
            {
                return self.code_answer(plugin, shown.request, shown.method, Err(error));
            }
        }
        for (source, file) in sources.iter_mut().zip(files) {
            if let Source::File(path, opened) = source {
                if file.is_none()
                    && let Some(workspace) = &self.editor.workspace
                    && let Some(logical) = workspace.links().logical(path)
                    && self.file_compare_document(&logical).is_some()
                {
                    *path = logical;
                }
                let doc = if let Some(resolved) = file {
                    let Ok(doc) = self.diff_document(path, &resolved) else {
                        return self.code_answer(
                            plugin,
                            shown.request,
                            shown.method,
                            Err(host::denied()),
                        );
                    };
                    doc
                } else {
                    self.file_compare_document(path)
                };
                if let Some(doc) = doc {
                    let Some(location) = &doc.path else {
                        return self.code_answer(
                            plugin,
                            shown.request,
                            shown.method,
                            Err(host::denied()),
                        );
                    };
                    let Some(rope) = doc.text().rope() else {
                        let name = display_name(location);
                        return self.code_answer(
                            plugin,
                            shown.request,
                            shown.method,
                            Err((FAILED, t!("workspace-compare-too-large", name = name))),
                        );
                    };
                    // 后续同步和编辑按文档路径定位，不能改用链接目标另开标签。
                    path.clone_from(location);
                    *opened = Some(((doc.id, doc.revision), rope.clone()));
                }
            }
        }
        let indent_heuristic = self.editor.diff_indent_heuristic;
        self.code_diff_work(plugin, shown, move |access| {
            build(sources, titles, access, indent_heuristic)
                .map(|view| Stage::Compared(identities, Box::new(view)))
                .map_err(|text| (FAILED, text))
        });
    }

    /// 优先使用同一来源的未保存文本。路径已被替换或无法排除其他别名时拒绝回退到磁盘。
    fn diff_document(
        &self,
        path: &std::path::Path,
        resolved: &Resolved,
    ) -> Result<Option<&winc_editor::Document>, ()> {
        let mut found = None;
        let mut rank = None;
        for doc in self.editor.documents.iter().take(process::MAX_TABS) {
            let Some(location) = doc.path.as_deref().filter(|_| doc.holds_file_text()) else {
                continue;
            };
            let requested = location == resolved.requested;
            if !resolved.file.matches(doc, self.workspace_roots()) {
                if requested || location == path {
                    return Err(());
                }
                continue;
            }
            let priority = (doc.is_dirty(), requested, location == path);
            if rank.is_none_or(|old| priority > old) {
                rank = Some(priority);
                found = Some(doc);
            }
        }
        if found.is_none() && self.editor.documents.len() > process::MAX_TABS {
            return Err(());
        }
        Ok(found)
    }

    /// 在差异标签中打开 `shown` 并应答 `{tab}`。插件给的标识已有仍打开着的差异标签时在原处
    /// 更新它，保留滚动位置。
    fn code_open_diff(&mut self, plugin: &str, shown: Shown) {
        let Shown { job, view } = shown;
        let method = job.method;
        let Job {
            id,
            original,
            sequence,
            receipt,
            root,
            ..
        } = &job;
        let Some(process) = self
            .plugins
            .as_mut()
            .and_then(|p| p.code.running.get_mut(plugin))
        else {
            return;
        };
        let stale = || Err((FAILED, t!("plugin-log-code-stale-diff").to_owned()));
        let latest = &mut process.diffs.latest;
        let current = id.as_ref().is_none_or(|key| {
            if latest.get(key) != Some(sequence) {
                return false;
            }
            latest.remove(key);
            true
        });
        if job.cancel.is_cancelled() {
            return self.code_answer(plugin, job.request, method, Err(host::cancelled()));
        }
        if !receipt.valid() {
            let reason = t!("plugin-log-code-session-lost").to_owned();
            return self.code_answer(plugin, job.request, method, Err((UNREACHABLE, reason)));
        }
        if !current
            || root
                .as_deref()
                .is_some_and(|dir| self.editor.root() != Some(dir))
            || original.is_some_and(|(doc, revision)| {
                process
                    .diffs
                    .tabs
                    .get(&doc)
                    .is_none_or(|tab| tab.key != *id || tab.revision != revision)
                    || self
                        .editor
                        .document(doc)
                        .is_none_or(|d| d.revision != revision || d.diff.is_none())
            })
        {
            return self.code_session_answer(
                plugin,
                job.request,
                method,
                stale(),
                Some(job.receipt),
            );
        }
        let (sources, view) = match view {
            Ok(Stage::Resolved(sources, titles, files)) => {
                return self.compare_resolved(plugin, job, sources, titles, files);
            }
            Ok(Stage::Compared(sources, view)) => (sources, *view),
            Err(error) => {
                return self.code_session_answer(
                    plugin,
                    job.request,
                    method,
                    Err(error),
                    Some(job.receipt),
                );
            }
        };
        let Job {
            request,
            method,
            id,
            title,
            original,
            receipt,
            ..
        } = job;
        let tab = if let Some((tab, _)) = original {
            let Some(index) = self.editor.replace_diff(tab, &title, view) else {
                return self.code_session_answer(plugin, request, method, stale(), Some(receipt));
            };

            if self.editor.active == Some(index) {
                self.relayout();
                self.clamp_scroll();
            }
            self.request_redraw();
            tab
        } else {
            let index = self.show_compare(&title, view);
            self.editor.documents[index].id
        };
        if let Some(index) = self.editor.index_of(tab) {
            // 准备期间文档又改了：右侧换成文档现在的内容。
            self.sync_diff_source(index);
        }
        // 按标题替换的标签可能属于另一个插件或另一个标识。
        if let Some(plugins) = self.plugins.as_mut() {
            if original.is_none() {
                for process in plugins.code.running.values_mut() {
                    process.diffs.tabs.remove(&tab);
                }
            }
            if let Some(process) = plugins.code.running.get_mut(plugin)
                && let Some(doc) = self.editor.document(tab)
            {
                let tabs = &mut process.diffs.tabs;
                if original.is_none() {
                    tabs.retain(|_, tab| tab.key.is_none() || tab.key != id);
                }
                tabs.insert(
                    tab,
                    Tab {
                        key: id,
                        revision: doc.revision,
                        sources,
                    },
                );
            }
        }
        let result = Json::object([("tab", Json::Number(tab.0 as f64))]);
        self.code_session_answer(plugin, request, method, Ok(result), Some(receipt));
    }

    /// 差异标签 `doc` 已关闭：它由插件打开时告诉插件 `winc/diffClosed {tab, id}`。
    pub(in crate::app::plugins) fn code_diff_closed(&mut self, doc: DocumentId) {
        let Some(plugins) = self.plugins.as_mut() else {
            return;
        };
        let owner = (plugins.code.running.iter_mut()).find_map(|(plugin, process)| {
            let id = process.diffs.tabs.remove(&doc)?.key;
            Some((plugin.clone(), id))
        });
        let Some((plugin, id)) = owner else {
            return;
        };
        let params = Json::object([
            ("tab", Json::Number(doc.0 as f64)),
            ("id", id.map_or(Json::Null, Json::String)),
        ]);
        self.code_send(&plugin, "winc/diffClosed", params);
    }
}
