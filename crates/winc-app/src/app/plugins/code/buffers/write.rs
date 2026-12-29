//! `winc/writeFile` 与 `winc/rejectChanges` 经缓冲区写入：解析并核对路径、读出文件、应用差异
//! 并保存。
//!
//! 请求按到达的顺序逐个执行。工作线程解析路径、读文件并计算摘要，界面线程再把文字差异
//! 作为一个撤销单元应用到文档，保存之后才应答。

use std::borrow::Cow;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};

use sha2::{Digest, Sha256};
use winc_backend::fs::{self, Metadata};
use winc_core::{Change, EditKind, LineEnding, Selection, Transaction};
use winc_editor::{Content, Document, Opened};

use super::changes::Saved;
use super::*;
use crate::app::plugins::code::editor::{DOCUMENT_CHANGED, READ_ONLY};

/// 同时排队的写入请求数的上限。
const MAX_QUEUE: usize = host::MAX_JOBS;

/// 请求失败时的错误码和说明。
type Failure = (i32, String);

/// 工作线程读到的文件。
enum Disk {
    /// 文件存在，内容是可以编辑的文本。
    Text(Opened),
    /// 已关闭文件的基线已写到同目录，只有界面线程复核通过后才发布。
    Staged(fs::StagedSave, bool),
    /// 磁盘内容已核对，写入依据编辑器的共享快照或已记录的基线。
    Current,
    /// 文件尚不存在，所在的目录已建好。
    Missing(Opened),
    /// 已核对待删除文件，释放读取时的临时缓冲区。
    Remove,
}

/// 工作线程对路径的处理。
#[derive(Clone, Copy)]
enum Mode {
    /// 读出文件，文件不存在时建好所在的目录，路径不得经过 `.git`。
    Write,
    /// 与 `Write` 相同，但允许路径经过 `.git`，用于恢复已记录的文件。
    Restore,
    /// 核对文件后删除。
    Remove,
}

/// 差异以这份共享文本为准。后台核对内容，应用前只需核对文档身份和版本。
struct Snapshot {
    version: (DocumentId, u64),
    text: ropey::Rope,
    encoding: winc_editor::Encoding,
    selection: Selection,
    ending: LineEnding,
}

impl Snapshot {
    fn capture(doc: &Document) -> Option<Self> {
        Some(Self {
            version: (doc.id, doc.revision),
            text: doc.text().rope()?.clone(),
            encoding: doc.encoding,
            selection: doc.selection,
            ending: doc.line_ending,
        })
    }
}

/// 工作线程核对过的路径和读到的文件。
pub(super) struct Resolved {
    /// 请求使用的工作区路径，保留符号链接工作区的逻辑写法。
    requested: PathBuf,
    /// 解析了符号链接、位于工作区内的路径。
    pub(super) path: PathBuf,
    disk: Disk,
    opened: Option<(DocumentId, u64)>,
    pub(super) version: Option<Metadata>,
    digest: Option<[u8; 32]>,
    diff: Option<Diff>,
}

/// 流式计算磁盘摘要，不额外分配一份与文件同大的字节缓冲区。
fn disk_digest(path: &Path) -> io::Result<[u8; 32]> {
    let mut opened = fs::open(path, 0)?;
    let mut reader = opened.reader()?;
    let mut hash = Sha256::new();
    let mut buffer = [0; 16 << 10];
    loop {
        let len = reader.read(&mut buffer)?;
        if len == 0 {
            break;
        }
        hash.update(&buffer[..len]);
    }
    Ok(hash.finalize().into())
}

fn write_error(path: &Path, error: &io::Error) -> Failure {
    match error.kind() {
        io::ErrorKind::AlreadyExists => changed(),
        io::ErrorKind::PermissionDenied => host::denied(),
        _ => host::io_failure(path, error),
    }
}

pub(super) fn changed() -> Failure {
    (
        DOCUMENT_CHANGED,
        t!("plugin-log-code-document-changed").to_owned(),
    )
}

impl Resolved {
    /// 后台核对文字，应用前再检查磁盘版本和当前缓冲区。
    pub(super) fn check(
        &self,
        path: &Path,
        saved: Option<Saved>,
        open: Option<&Document>,
    ) -> Result<(), Failure> {
        if self.opened != open.map(|d| (d.id, d.revision)) {
            return Err(changed());
        }
        if (self.version.is_some() || !matches!(self.disk, Disk::Remove))
            && self.digest != saved.map(|s| s.digest)
        {
            return Err(changed());
        }
        self.check_version(path)
    }

    pub(super) fn check_version(&self, key: &Path) -> Result<(), Failure> {
        // 工作区可以通过符号链接打开。请求路径和标签路径必须仍指向后台核对过的同一文件。
        let same = |path: &Path| fs::resolve_nested(path).is_ok_and(|real| real == self.path);
        if !same(&self.requested) || (key != self.requested && !same(key)) {
            return Err(changed());
        }
        match fs::symlink_metadata(&self.path) {
            Ok(meta) if Some(meta) == self.version => Ok(()),
            Err(e) if fs::is_absent(&e) && self.version.is_none() => Ok(()),
            Err(e) if !fs::is_absent(&e) => Err(host::io_failure(&self.path, &e)),
            _ => Err(changed()),
        }
    }
}

/// 后台从共享文本快照算出的编辑。选区在等待期间可能单独改变。
struct Diff {
    changes: Vec<Change>,
    before: Selection,
    after: Selection,
}

impl Diff {
    fn new(old: &str, new: &str, before: Selection) -> Self {
        let changes = if old == new {
            Vec::new()
        } else {
            winc_core::diff::line_changes(old, new)
        };
        let after = map_selection(&changes, before);
        Self {
            changes,
            before,
            after,
        }
    }
}

/// 每次只保留一个待恢复文件的内容，应用后再读取下一个。
struct Started {
    root: PathBuf,
    remaining: std::vec::IntoIter<(PathBuf, Mode)>,
    first: Option<Failure>,
    result: Receiver<Prepared>,
}

enum Prepared {
    Write(Result<Box<(Resolved, Written)>, Failure>),
    Reject(PathBuf, Result<Box<Resolved>, Failure>),
}

/// 与实际使用的换行符一起核对，通常无需在界面线程再次转换或计算摘要。
pub(super) struct Written {
    text: Arc<String>,
    text_digest: [u8; 32],
    old: Option<String>,
    ending: LineEnding,
}

/// 按实际字节数预分配拷贝 `Rope`，避免 `Display` 逐块扩容导致的 2 倍容量膨胀。
fn rope_string(rope: &ropey::Rope) -> String {
    let mut text = String::with_capacity(rope.len_bytes());
    text.extend(rope.chunks());
    text
}

impl Resolved {
    fn writing(
        mut self,
        text: String,
        snapshot: Option<Snapshot>,
        first: bool,
    ) -> Box<(Self, Written)> {
        let (old, ending, selection) = if let Some(doc) = snapshot {
            (rope_string(&doc.text), doc.ending, doc.selection)
        } else if let Disk::Text(opened) = &self.disk
            && let Some(rope) = opened.editable_rope()
        {
            (
                rope_string(rope),
                LineEnding::detect(rope),
                Selection::default(),
            )
        } else {
            Default::default()
        };
        let text = match winc_editor::normalize_newlines(&text, ending.as_str()) {
            Cow::Borrowed(_) => text,
            Cow::Owned(text) => text,
        };
        self.diff = Some(Diff::new(&old, &text, selection));
        let written = Written {
            text_digest: Sha256::digest(text.as_bytes()).into(),
            text: Arc::new(text),
            old: first.then_some(old),
            ending,
        };
        Box::new((self, written))
    }
}

/// 排队等待执行的请求内容。
pub(super) enum Kind {
    /// `winc/writeFile`。
    Write { file: FileRef, text: String },
    /// `winc/rejectChanges`，`None` 表示全部。
    Reject(Option<Vec<FileRef>>),
    /// 保留此前所有已排队写入的结果。
    Keep(Option<Vec<FileRef>>),
}

/// 排队等待执行的一次请求。
pub(in crate::app::plugins::code) struct Writing {
    id: Json,
    method: &'static str,
    receipt: workspace::Receipt,
    kind: Kind,
    started: Option<Started>,
}

/// 路径在工作区之外时的说明。
fn outside(path: &Path) -> Failure {
    let target = shown(path);
    (
        host::DENIED,
        t!("plugin-log-code-outside-workspace", target = target),
    )
}

/// 路径经过 `.git` 目录时的说明。
fn in_git_folder(path: &Path) -> Failure {
    let target = shown(path);
    (
        host::DENIED,
        t!("plugin-log-code-in-git-folder", target = target),
    )
}

/// 文件不是可以编辑的文本文件时的说明。
fn not_text(path: &Path) -> Failure {
    let target = shown(path);
    (NOT_TEXT, t!("plugin-log-code-not-text", target = target))
}

/// 工作线程核对工作区内的文件，按需解码正文或只计算摘要。
/// 首次写入可创建缺少的目录，路径不得经过 `.git`。
fn prepare(
    path: &Path,
    root: &Path,
    mode: Mode,
    saved: Option<Saved>,
    snapshot: Option<&Snapshot>,
) -> Result<Resolved, Failure> {
    let opened = snapshot.map(|s| s.version);
    if path
        .components()
        .any(|part| part == std::path::Component::ParentDir)
    {
        return Err(outside(path));
    }
    let real_root = winc_config::files::canonicalize(root).map_err(|_| outside(path))?;
    let real = fs::resolve_nested(path).map_err(|error| match error.kind() {
        io::ErrorKind::PermissionDenied => outside(path),
        _ => host::io_failure(path, &error),
    })?;
    if real == real_root || !fs::path_inside(&real, &real_root) {
        return Err(outside(path));
    }
    if matches!(mode, Mode::Write) && fs::relative_touches_git(&real, &real_root) {
        return Err(in_git_folder(path));
    }
    let known = saved
        .zip(snapshot)
        .is_some_and(|(s, doc)| s.matches(doc.version, &doc.text));
    let mut version = None;
    let mut digest = None;
    let disk = match fs::metadata(&real) {
        Ok(meta) if meta.is_file() && meta.len <= PLUGIN_TEXT_LIMIT as u64 => {
            version = Some(meta);
            // 关闭后撤销只需确认磁盘仍是上次写出的字节，恢复所需的格式已记录在基线中。
            if known || (!matches!(mode, Mode::Write) && snapshot.is_none()) {
                digest = Some(disk_digest(&real).map_err(|e| host::io_failure(&real, &e))?);
                if matches!(mode, Mode::Remove) {
                    Disk::Remove
                } else {
                    Disk::Current
                }
            } else {
                // 首次写入也沿用用户选择的编码。已有基线时另核对原始字节摘要。
                let encoding = snapshot
                    .map(|s| s.encoding)
                    .or_else(|| saved.map(|s| s.encoding));
                let opened = match encoding {
                    Some(encoding) => Document::read_with_encoding(&real, encoding, |bytes| {
                        digest = saved.map(|_| Sha256::digest(bytes).into());
                    }),
                    None => Document::read_any(&real),
                };
                let rope = opened.editable_rope().ok_or_else(|| not_text(&real))?;
                if snapshot.is_some_and(|doc| &doc.text != rope) {
                    return Err(changed());
                }
                if matches!(mode, Mode::Remove) {
                    Disk::Remove
                } else if snapshot.is_some() {
                    Disk::Current
                } else {
                    Disk::Text(opened)
                }
            }
        }
        Ok(meta) if meta.is_file() => {
            return Err((
                host::TOO_LARGE,
                t!("plugin-log-code-file-too-large").to_owned(),
            ));
        }
        Ok(_) => return Err(not_text(&real)),
        Err(error) if winc_backend::fs::is_absent(&error) => match mode {
            Mode::Remove if snapshot.is_none() || known => Disk::Remove,
            Mode::Write if saved.is_none() => Disk::Missing(Document::read_any(&real)),
            _ => return Err(changed()),
        },
        Err(error) => return Err(host::io_failure(&real, &error)),
    };
    Ok(Resolved {
        requested: path.to_owned(),
        path: real,
        disk,
        opened,
        digest,
        version,
        diff: None,
    })
}

/// 检查文档 `doc` 可以按文本写入。
fn check_open(doc: &Document) -> Result<(), Failure> {
    let target = doc.path.as_deref().map(shown).unwrap_or_default();
    if !text_document(doc) {
        return Err((NOT_TEXT, t!("plugin-log-code-not-text", target = target)));
    }
    if let Some(reason) = doc.readonly_reason() {
        return Err((READ_ONLY, reason.to_owned()));
    }
    if doc.in_provisional() || doc.is_dirty() || doc.in_conflict() {
        return Err(changed());
    }
    let large = match doc.text() {
        Content::Rope(rope) => rope.len_bytes() > PLUGIN_TEXT_LIMIT,
        Content::Large(_) => true,
    };
    if large {
        let text = t!("plugin-log-code-document-too-large").to_owned();
        return Err((host::TOO_LARGE, text));
    }
    Ok(())
}

fn map_selection(changes: &[Change], before: Selection) -> Selection {
    let mapped = winc_core::diff::map_positions(changes, &[before.anchor, before.head]);
    Selection::new(mapped[0], mapped[1])
}

fn replacement(doc: &Document, diff: Diff) -> Transaction {
    let before = doc.selection;
    let after = if diff.before == before {
        diff.after
    } else {
        map_selection(&diff.changes, before)
    };
    let mut transaction = Transaction::new(diff.changes, before, after, EditKind::Other);
    transaction.extra_before = doc.extra_selections().to_vec();
    transaction
}

impl App {
    /// 把插件 `plugin` 的请求 `kind` 排入队列，`call` 为请求的标识和方法名。
    pub(super) fn code_queue(
        &mut self,
        plugin: &str,
        (id, method): (Json, &'static str),
        kind: Kind,
        receipt: &workspace::Receipt,
    ) {
        let Some(process) = (self.plugins.as_mut()).and_then(|p| p.code.running.get_mut(plugin))
        else {
            return;
        };
        if process.writing.len() >= MAX_QUEUE {
            return self.code_answer(plugin, id, method, Err(host::busy(MAX_QUEUE)));
        }
        process.writing.push_back(Writing {
            id,
            method,
            receipt: receipt.clone(),
            kind,
            started: None,
        });
        self.code_take_writes(plugin);
    }

    /// 启动排在最前面的写入，取走已读好文件的写入并应用。
    pub(in crate::app::plugins::code) fn code_take_writes(&mut self, plugin: &str) {
        for _ in 0..=2 * MAX_QUEUE {
            let process = (self.plugins.as_mut()).and_then(|p| p.code.running.get_mut(plugin));
            let Some(process) = process.filter(|process| process.running()) else {
                return;
            };
            let Some(mut job) = process.writing.pop_front() else {
                return;
            };
            let outcome = match job.started.take() {
                None => match self.start_write(plugin, &mut job) {
                    Ok(None) => Ok(()),
                    Ok(Some(started)) => {
                        job.started = Some(started);
                        self.queue_front(plugin, job);
                        continue;
                    }
                    Err(failure) => Err(failure),
                },
                Some(mut started) => match started.result.try_recv() {
                    Ok(_)
                        if !job.receipt.valid()
                            || self.editor.root().unwrap_or(Path::new("")) != started.root =>
                    {
                        Err(host::lost())
                    }
                    Ok(Prepared::Write(result)) => result.and_then(|pair| {
                        let (resolved, written) = *pair;
                        self.write_buffer(
                            plugin,
                            resolved,
                            written.text.clone(),
                            Some(written),
                            None,
                        )
                    }),
                    Ok(Prepared::Reject(path, result)) => {
                        let outcome = match result {
                            Ok(resolved) => {
                                if let Some(selection) =
                                    self.changed_restore_selection(&path, &resolved)
                                {
                                    started.result =
                                        self.prepare_rebase(plugin, path, resolved, selection);
                                    job.started = Some(started);
                                    return self.queue_front(plugin, job);
                                }
                                self.reject_buffer(plugin, &path, *resolved)
                            }
                            Err(error) => Err(error),
                        };
                        if let Err(error) = outcome {
                            started.first.get_or_insert(error);
                        }
                        if let Some(next) =
                            self.prepare_reject(plugin, &started.root, &mut started.remaining)
                        {
                            started.result = next;
                            job.started = Some(started);
                            return self.queue_front(plugin, job);
                        }
                        started.first.map_or(Ok(()), Err)
                    }
                    Err(TryRecvError::Empty) => {
                        job.started = Some(started);
                        return self.queue_front(plugin, job);
                    }
                    Err(TryRecvError::Disconnected) => Err(host::lost()),
                },
            };
            let result = outcome.map(|()| empty());
            let Writing {
                id,
                method,
                receipt,
                ..
            } = job;
            self.code_session_answer(plugin, id, method, result, Some(receipt));
        }
    }

    fn queue_front(&mut self, plugin: &str, job: Writing) {
        let process = (self.plugins.as_mut()).and_then(|p| p.code.running.get_mut(plugin));
        if let Some(process) = process {
            process.writing.push_front(job);
        }
    }

    /// 核对请求并交给工作线程解析路径、读出文件。
    fn start_write(&mut self, plugin: &str, job: &mut Writing) -> Result<Option<Started>, Failure> {
        if !job.receipt.valid() {
            return Err(host::lost());
        }
        if self.editor.all_locked() && !matches!(job.kind, Kind::Keep(_)) {
            return Err((READ_ONLY, t!("editor-readonly-all").to_owned()));
        }
        let root = self.editor.root().map(Path::to_owned);
        let mut remaining = Vec::new().into_iter();
        let result = match &mut job.kind {
            Kind::Write { file, text } => {
                let path = (self.code_reach(file).ok()).filter(|p| !winc_backend::is_remote(p));
                let Some(path) = path else {
                    let shown = match file {
                        FileRef::Local(path) => path.clone(),
                        FileRef::Remote { host, path } => format!("{host}:{path}"),
                    };
                    let error = place::Unreachable::NotLocal(shown);
                    return Err((host::UNREACHABLE, error.text()));
                };
                let Some(workspace) = root.clone() else {
                    return Err(outside(&path));
                };
                // 文件开头的 BOM 会在重读时被解释为编码标志，NUL 会改变文本识别结果。
                if text.starts_with('\u{feff}') || text.contains('\0') {
                    return Err(not_text(&path));
                }
                let key = self.editor.document_path(&path);
                if self.has_open_file_page(&key) {
                    return Err(changed());
                }
                let open = self
                    .editor
                    .documents
                    .iter()
                    .find(|d| d.path.as_ref() == Some(&key));
                self.check_target(open)?;
                let snapshot = open.and_then(Snapshot::capture);
                let saved = self
                    .plugins
                    .as_ref()
                    .and_then(|p| p.code.changes.get(plugin))
                    .and_then(|changes| changes.get(&key))
                    .map(|b| b.saved);
                let text = std::mem::take(text);
                self.prepare_write(plugin, move || {
                    let result = prepare(&path, &workspace, Mode::Write, saved, snapshot.as_ref());
                    Prepared::Write(
                        result.map(|resolved| resolved.writing(text, snapshot, saved.is_none())),
                    )
                })
            }
            Kind::Keep(paths) => {
                let paths = self.change_paths(paths.as_deref());
                self.code_changes(plugin).forget(paths.as_deref());
                return Ok(None);
            }
            Kind::Reject(paths) => {
                let Some(workspace) = root.as_deref() else {
                    return Ok(None);
                };
                remaining = self.reject_items(plugin, paths.as_deref()).into_iter();
                let Some(next) = self.prepare_reject(plugin, workspace, &mut remaining) else {
                    return Ok(None);
                };
                next
            }
        };
        Ok(Some(Started {
            root: root.unwrap_or_default(),
            remaining,
            first: None,
            result,
        }))
    }

    fn prepare_reject(
        &self,
        plugin: &str,
        root: &Path,
        remaining: &mut std::vec::IntoIter<(PathBuf, Mode)>,
    ) -> Option<Receiver<Prepared>> {
        let changes = self.plugins.as_ref()?.code.changes.get(plugin)?;
        let (path, mode, baseline) = remaining.find_map(|(path, mode)| {
            let baseline = changes.get(&path)?;
            Some((path, mode, baseline))
        })?;
        if self.has_open_file_page(&path) {
            return Some(
                self.prepare_write(plugin, move || Prepared::Reject(path, Err(changed()))),
            );
        }
        let saved = baseline.saved;
        let doc = self
            .editor
            .documents
            .iter()
            .find(|d| d.path.as_ref() == Some(&path));
        let snapshot = doc.and_then(Snapshot::capture);
        let text = baseline.text.clone();
        let format = baseline.format.clone();
        let private = doc.is_none() && self.is_user_config(&path);
        let root = root.to_owned();
        Some(self.prepare_write(plugin, move || {
            let result = prepare(&path, &root, mode, Some(saved), snapshot.as_ref()).and_then(
                |mut resolved| {
                    if resolved.digest == Some(saved.digest)
                        && let Some(text) = text
                    {
                        if let Some(doc) = snapshot {
                            resolved.diff =
                                Some(Diff::new(&rope_string(&doc.text), &text, doc.selection));
                        } else {
                            let format = format.ok_or_else(host::lost)?;
                            let version = resolved.version.ok_or_else(changed)?;
                            let staged = format
                                .stage_text_copy(
                                    &resolved.path,
                                    &root,
                                    matches!(mode, Mode::Restore),
                                    &text,
                                    private,
                                    version,
                                )
                                .map_err(|e| write_error(&path, &e))?;
                            resolved.disk = Disk::Staged(staged, private);
                        }
                    }
                    Ok(Box::new(resolved))
                },
            );
            Prepared::Reject(path, result)
        }))
    }

    /// 把恢复用的光标映射交给工作线程，当用户在文件读取期间移动了选区时避免在界面线程差分全文。
    fn prepare_rebase(
        &self,
        plugin: &str,
        path: PathBuf,
        mut resolved: Box<Resolved>,
        selection: Selection,
    ) -> Receiver<Prepared> {
        self.prepare_write(plugin, move || {
            if let Some(diff) = &mut resolved.diff {
                diff.after = map_selection(&diff.changes, selection);
                diff.before = selection;
            }
            Prepared::Reject(path, Ok(resolved))
        })
    }

    /// 返回打开文件当前的选区；准备恢复差异期间选区改变时需要在后台重新映射。
    fn changed_restore_selection(&self, path: &Path, resolved: &Resolved) -> Option<Selection> {
        let diff = resolved.diff.as_ref()?;
        let selection = self
            .editor
            .documents
            .iter()
            .find(|doc| doc.path.as_deref() == Some(path))?
            .selection;
        (selection != diff.before).then_some(selection)
    }

    fn prepare_write(
        &self,
        plugin: &str,
        work: impl FnOnce() -> Prepared + Send + 'static,
    ) -> Receiver<Prepared> {
        let (sender, receive) = mpsc::sync_channel(1);
        let proxy = self.link.proxy.clone();
        let name = plugin.to_owned();
        winc_editor::background::spawn_blocking(move || {
            if sender.send(work()).is_ok()
                && let Some(proxy) = proxy
            {
                let _ = proxy.send_event(UserEvent::CodePlugin(name));
            }
        });
        receive
    }

    fn change_paths(&self, paths: Option<&[FileRef]>) -> Option<Vec<PathBuf>> {
        paths.map(|paths| {
            paths
                .iter()
                .filter_map(|file| self.change_key(file))
                .collect()
        })
    }

    /// 插件 `plugin` 要撤销的文件。
    fn reject_items(&mut self, plugin: &str, paths: Option<&[FileRef]>) -> Vec<(PathBuf, Mode)> {
        let wanted = self.change_paths(paths);
        let changes = self.code_changes(plugin);
        let listed = changes.all().iter();
        let listed = listed.filter(|b| {
            wanted
                .as_ref()
                .is_none_or(|wanted| wanted.contains(&b.path))
        });
        let mode = |text: &Option<Arc<String>>| {
            if text.is_some() {
                Mode::Restore
            } else {
                Mode::Remove
            }
        };
        listed.map(|b| (b.path.clone(), mode(&b.text))).collect()
    }

    pub(super) fn check_target(&self, open: Option<&Document>) -> Result<(), Failure> {
        if self.editor.all_locked() {
            return Err((READ_ONLY, t!("editor-readonly-all").to_owned()));
        }
        if let Some(doc) = open {
            check_open(doc)?;
            if self.saving(doc.id) {
                return Err(changed());
            }
        }
        Ok(())
    }

    /// 普通写入按文档换行保存并记录基线，恢复时原样写回首次保存前的文字。
    pub(super) fn write_buffer(
        &mut self,
        plugin: &str,
        prepared: Resolved,
        text: Arc<String>,
        written: Option<Written>,
        format: Option<&winc_editor::SaveFormat>,
    ) -> Result<(), Failure> {
        let record = written.is_some();
        let key = self.editor.document_path(&prepared.path);
        if self.link.shared.opened_elsewhere(&key, self.link.key) {
            let target = shown(&key);
            return Err((
                DOCUMENT_CHANGED,
                t!("plugin-log-code-open-elsewhere", target = target),
            ));
        }
        if self.has_open_file_page(&key)
            || (prepared.path != key && self.has_open_file_page(&prepared.path))
        {
            return Err(changed());
        }
        let open = (self.editor.documents.iter())
            .find(|doc| doc.path.as_deref() == Some(key.as_path()))
            .map(|doc| doc.id);
        let saved = self
            .plugins
            .as_ref()
            .and_then(|p| p.code.changes.get(plugin))
            .and_then(|c| c.get(&key))
            .map(|b| b.saved);
        let current = open.and_then(|id| self.editor.document(id));
        self.check_target(current)?;
        prepared.check(&key, saved, current)?;
        let created = matches!(prepared.disk, Disk::Missing(_));
        let opened = match prepared.disk {
            Disk::Text(opened) | Disk::Missing(opened) => Some(opened),
            Disk::Current => None,
            Disk::Staged(staged, private) if !record && open.is_none() => {
                if self.is_user_config(&key) != private {
                    return Err(changed());
                }
                if private
                    && !self.check_user_config_encoding(format.ok_or_else(host::lost)?.encoding())
                {
                    return Err(not_text(&key));
                }
                staged.publish().map_err(|e| write_error(&key, &e))?;
                if let Some(p) = self.plugins.as_ref() {
                    p.code.writes.changed(&key);
                }
                return Ok(());
            }
            Disk::Remove | Disk::Staged(..) => return Err(host::lost()),
        };
        if open.is_none() && !record {
            return Err(changed());
        }
        if current.is_some_and(|doc| doc.is_new_file() != created) {
            return Err(changed());
        }
        let fresh = open.is_none();
        let id = match open {
            Some(id) => id,
            None => self.open_in_background(&key, opened.ok_or_else(host::lost)?),
        };
        let result = self.commit_buffer(
            plugin,
            id,
            &text,
            written,
            (prepared.version, prepared.diff),
            format,
        );
        if fresh && result.is_err() {
            self.discard_tab(id);
        }
        result
    }

    /// 校验通过后再生成编辑，保存失败时没有需要回滚的界面状态。
    fn commit_buffer(
        &mut self,
        plugin: &str,
        id: DocumentId,
        text: &str,
        mut written: Option<Written>,
        (version, diff): (Option<Metadata>, Option<Diff>),
        format: Option<&winc_editor::SaveFormat>,
    ) -> Result<(), Failure> {
        let doc = self.editor.document(id).ok_or_else(host::lost)?;
        check_open(doc)?;
        let created = doc.is_new_file();
        if self.saving(id) {
            return Err(changed());
        }
        let key = doc.path.clone().ok_or_else(host::lost)?;
        let original = doc.save_format();
        let rope = doc.text().rope().ok_or_else(|| not_text(&key))?;
        let ending = doc.line_ending;
        let new = if written.as_ref().is_some_and(|w| w.ending != ending) {
            winc_editor::normalize_newlines(text, ending.as_str())
        } else {
            Cow::Borrowed(text)
        };
        if written.is_some() && !created && rope == new.as_ref() {
            return Ok(());
        }
        let private = self.is_user_config(&key);
        let format = format.unwrap_or(&original);
        let old = written.as_mut().and_then(|write| write.old.take());
        let changes = self
            .plugins
            .as_ref()
            .and_then(|p| p.code.changes.get(plugin));
        if written.is_some()
            && changes.and_then(|c| c.get(&key)).is_none()
            && !changes.unwrap_or(&Changes::default()).fits(
                old.as_ref().filter(|_| !created),
                (!created).then_some(&original),
            )
        {
            return Err((
                host::BUSY,
                t!("plugin-log-code-too-many-changes").to_owned(),
            ));
        }
        let diff = diff
            .filter(|_| written.as_ref().is_none_or(|w| w.ending == ending))
            .unwrap_or_else(|| Diff::new(&rope.to_string(), &new, doc.selection));
        let edit = replacement(doc, diff);
        if version.is_some_and(|meta| (meta.modified, meta.len) != doc.disk_stamp())
            || created != version.is_none()
        {
            return Err(changed());
        }
        if private && !self.check_user_config_encoding(format.encoding()) {
            return Err(not_text(&key));
        }
        let root = self.editor.root().ok_or_else(host::lost)?.to_owned();
        let allow_git = written.is_none();
        let doc = self.editor.document_mut(id).ok_or_else(host::lost)?;
        // UTF-8 直接复用后台的文字摘要。其他编码在写出时计算摘要，避免再次编码整份文档。
        let mut encoded = (written.is_some() && format.encoding() != winc_editor::Encoding::Utf8)
            .then(Sha256::new);
        doc.save_transaction_with_format(
            edit,
            &new,
            private,
            format,
            version,
            (&root, allow_git),
            |bytes| {
                if let Some(hash) = &mut encoded {
                    hash.update(bytes);
                }
            },
        )
        .map_err(|error| match error.kind() {
            io::ErrorKind::AlreadyExists => changed(),
            io::ErrorKind::PermissionDenied => host::denied(),
            _ => {
                let target = shown(&key);
                (
                    host::FAILED,
                    t!("plugin-log-code-save-failed", target = target),
                )
            }
        })?;
        if let Some(written) = written {
            let text_digest = if written.ending == ending {
                written.text_digest
            } else {
                Sha256::digest(new.as_bytes()).into()
            };
            let digest = encoded.map_or(text_digest, |hash| hash.finalize().into());
            let saved = Saved::new(doc, text_digest, digest);
            self.code_changes(plugin).record(
                &key,
                old.filter(|_| !created),
                (!created).then_some(original),
                saved,
            );
        }
        if let Some(p) = self.plugins.as_ref() {
            p.code.writes.changed(&key);
        }
        self.document_written(id, false, None);
        if self.editor.active().is_some_and(|doc| doc.id == id) {
            self.relayout();
        }
        self.request_redraw();
        Ok(())
    }

    /// 插件 `plugin` 在当前工作区中的基线记录。
    pub(super) fn code_changes(&mut self, plugin: &str) -> &mut Changes {
        let code = &mut self.plugins.get_or_insert_with(Box::default).code;
        code.changes.entry(plugin.to_owned()).or_default()
    }
}
