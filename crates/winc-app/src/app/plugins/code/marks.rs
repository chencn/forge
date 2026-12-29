//! 代码插件给出的改动标记：`winc/setFileMarks` 标记文件，`winc/setLineMarks` 标记文档中的行。
//!
//! 文件标记保存在进程的记录中，进程停止时随之清空，同一文件上优先于 Git 的状态。行标记按文档
//! 保存，文档关闭或进程停止时去掉，有行标记的文档不再绘制 Git 和未保存修改的改动标记。没有代码
//! 插件进程时文件树和边栏只多一次空表的查询。

use std::cell::{Ref, RefCell};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use winc_backend::Target;
use winc_core::diff::LineHunk;
use winc_editor::git::Change;

use super::messages::{Inbound, MAX_INTEGER, Reason, integer};
use super::place::{FileRef, read_file_ref};
use super::*;
use crate::app::lsp::Shift;

/// 一条消息中最多的标记数。
pub(super) const MAX_PER_MESSAGE: usize = 10_000;
/// 一个插件最多保存的文件标记数，更多的被拒绝并写入输出记录。
pub(super) const MAX_FILE_MARKS: usize = 100_000;

/// 一个文件的标记。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum FileMark {
    /// 与 Git 状态相同的改动。
    Change(Change),
    /// 不受版本管理，文件树中用淡色绘制，其下的各项同样处理。
    Ignored,
}

/// 读取文件标记的种类。
pub(super) fn file_kind(kind: &str) -> Option<FileMark> {
    let change = match kind {
        "added" => Change::Added,
        "modified" => Change::Modified,
        "deleted" => Change::Deleted,
        "renamed" => Change::Renamed,
        "untracked" => Change::Untracked,
        "conflict" => Change::Conflicted,
        "ignored" => return Some(FileMark::Ignored),
        _ => return None,
    };
    Some(FileMark::Change(change))
}

/// `winc/setFileMarks` 的内容。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct FileMarksUpdate {
    /// 各文件及其标记，尚未换算为编辑器中的路径。
    marks: Vec<(FileRef, Option<FileMark>)>,
    /// 是否先清空此前的标记。
    replace: bool,
}

/// `winc/setLineMarks` 的内容。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct LineMarksUpdate {
    /// 文档标识。
    document: u64,
    /// 标记对应的文档版本。
    revision: u64,
    /// 读取线程已按位置合并的各段改动。
    marks: Vec<LineHunk>,
}

/// 读取 `params` 中名为 `field` 的标记列表，至多 [`MAX_PER_MESSAGE`] 项。
fn mark_list<'a>(
    params: &'a Json,
    method: &'static str,
    field: &'static str,
) -> Result<&'a [Json], Reason> {
    (params.get(field).and_then(Json::as_array))
        .filter(|marks| marks.len() <= MAX_PER_MESSAGE)
        .ok_or(Reason::BadParams { method, field })
}

/// 读取 `winc/setFileMarks` 的参数。
pub(super) fn set_file_marks(params: &Json) -> Result<Inbound, Reason> {
    const METHOD: &str = "winc/setFileMarks";
    let bad = |field| Reason::BadParams {
        method: METHOD,
        field,
    };
    let marks = (mark_list(params, METHOD, "marks")?.iter())
        .map(|mark| {
            let kind = match mark.get("kind") {
                Some(Json::Null) => None,
                Some(Json::String(kind)) => Some(file_kind(kind).ok_or_else(|| bad("marks"))?),
                _ => return Err(bad("marks")),
            };
            Ok((read_file_ref(mark, METHOD, Some("marks"))?, kind))
        })
        .collect::<Result<Vec<_>, Reason>>()?;
    let replace = messages::optional_bool(params, METHOD, "replace")?.unwrap_or(false);
    Ok(Inbound::SetFileMarks(FileMarksUpdate { marks, replace }))
}

/// 读取 `winc/setLineMarks` 的参数。删去行的标记不看结束行。
pub(super) fn set_line_marks(params: &Json) -> Result<Inbound, Reason> {
    const METHOD: &str = "winc/setLineMarks";
    let bad = |field| Reason::BadParams {
        method: METHOD,
        field,
    };
    let document =
        integer(params.get("document"), 0.0, MAX_INTEGER).ok_or_else(|| bad("document"))?;
    let revision =
        integer(params.get("revision"), 0.0, MAX_INTEGER).ok_or_else(|| bad("revision"))?;
    let marks = (mark_list(params, METHOD, "marks")?.iter())
        .map(|mark| {
            let line = |key| {
                integer(mark.get(key), 1.0, MAX_INTEGER).and_then(|n| usize::try_from(n).ok())
            };
            let start = line("start").ok_or_else(|| bad("marks"))? - 1;
            let (old, new) = match mark.get("kind").and_then(Json::as_str) {
                Some("deleted") => (0..1, start..start),
                Some(kind @ ("added" | "modified")) => {
                    let end = line("end")
                        .filter(|&end| end > start)
                        .ok_or_else(|| bad("marks"))?;
                    (0..usize::from(kind == "modified"), start..end)
                }
                _ => return Err(bad("marks")),
            };
            Ok(LineHunk { old, new })
        })
        .collect::<Result<Vec<_>, Reason>>()?;
    Ok(Inbound::SetLineMarks(LineMarksUpdate {
        document,
        revision,
        marks: merged(marks.into_iter()),
    }))
}

/// 换算后单条路径的字节数上限。
pub(super) const MAX_PATH: usize = 4096;
/// 单条路径的分量数上限。
pub(super) const MAX_COMPONENTS: usize = 128;
/// 单个插件路径树的节点数上限。
pub(super) const MAX_PREFIXES: usize = 200_000;
/// 路径树中各节点名称的总字节数上限。
pub(super) const MAX_PATH_BYTES: usize = 16 << 20;

/// 目录中各类改动的计数按显示优先级排列，删除与忽略不向上汇总。
const CHANGES: [Change; 5] = [
    Change::Untracked,
    Change::Added,
    Change::Renamed,
    Change::Modified,
    Change::Conflicted,
];

#[derive(Debug, Default, Clone)]
struct Prefix {
    children: BTreeMap<OsString, Arc<Prefix>>,
    mark: Option<FileMark>,
    counts: [u32; CHANGES.len()],
}

impl Prefix {
    fn find(&self, path: &Path) -> Option<&Self> {
        path.iter()
            .try_fold(self, |node, name| node.children.get(name).map(Arc::as_ref))
    }

    /// 沿一条路径调整祖先计数，回溯时回收最后一个标记已移除的分支。
    fn change(
        &mut self,
        parts: &[&OsStr],
        old: Option<FileMark>,
        new: Option<FileMark>,
        usage: &mut Usage,
    ) {
        let Some((&name, rest)) = parts.split_first() else {
            self.mark = new;
            return;
        };
        for (count, change) in self.counts.iter_mut().zip(CHANGES) {
            let mark = Some(FileMark::Change(change));
            *count = *count + u32::from(new == mark) - u32::from(old == mark);
        }
        let child = match self.children.get_mut(name) {
            Some(child) => child,
            None => {
                usage.nodes += 1;
                usage.bytes += name.len();
                self.children.entry(name.to_owned()).or_default()
            }
        };
        Arc::make_mut(child).change(rest, old, new, usage);
        if child.mark.is_none() && child.children.is_empty() {
            self.children.remove(name);
            usage.nodes -= 1;
            usage.bytes -= name.len();
        }
    }
}

#[derive(Debug, Default, Clone)]
struct Usage {
    nodes: usize,
    bytes: usize,
}

/// 一个插件的路径树，共用前缀只存一份。
#[derive(Debug, Default, Clone)]
pub(super) struct FileMarks {
    tree: Arc<Prefix>,
    usage: Usage,
    files: usize,
}

impl FileMarks {
    fn get(&self, path: &Path, root: Option<&Path>) -> Option<FileMark> {
        let node = self.tree.find(path)?;
        node.mark.or_else(|| {
            if !path.starts_with(root?) {
                return None;
            }
            node.counts
                .iter()
                .rposition(|&n| n != 0)
                .map(|i| FileMark::Change(CHANGES[i]))
        })
    }

    fn ignored_above(&self, path: &Path) -> bool {
        let mut node = self.tree.as_ref();
        for name in path {
            if node.mark == Some(FileMark::Ignored) {
                return true;
            }
            let Some(child) = node.children.get(name) else {
                break;
            };
            node = child;
        }
        false
    }

    /// 先计算新增前缀的开销，超过任一上限时不改动路径树。
    fn apply(
        &mut self,
        marks: impl Iterator<Item = (PathBuf, Option<FileMark>)>,
        replace: bool,
    ) -> (bool, usize) {
        let mut changed = replace && self.files > 0;
        if replace {
            *self = Self::default();
        }
        let mut refused = 0;
        for (path, new) in marks {
            if path.as_os_str().len() > MAX_PATH || path.iter().nth(MAX_COMPONENTS).is_some() {
                refused += 1;
                continue;
            }
            let parts: Vec<_> = path.iter().collect();
            let mut node = Some(self.tree.as_ref());
            let mut bytes = self.usage.bytes;
            let mut nodes = self.usage.nodes;
            for &name in &parts {
                node = node.and_then(|p| p.children.get(name).map(Arc::as_ref));
                if node.is_none() {
                    nodes += 1;
                    bytes += name.len();
                }
            }
            let old = node.and_then(|p| p.mark);
            if old == new {
                continue;
            }
            if old.is_none()
                && (self.files >= MAX_FILE_MARKS || nodes > MAX_PREFIXES || bytes > MAX_PATH_BYTES)
            {
                refused += 1;
                continue;
            }
            Arc::make_mut(&mut self.tree).change(&parts, old, new, &mut self.usage);
            self.files = self.files + usize::from(new.is_some()) - usize::from(old.is_some());
            changed = true;
        }
        (changed, refused)
    }
}

type MarkStamp = (u64, u64);
type Point = (usize, i32, i32, bool);

#[derive(Debug, Default)]
struct Visible {
    stamp: Option<MarkStamp>,
    segments: Vec<std::ops::Range<usize>>,
    points: Vec<Point>,
    hunks: Vec<LineHunk>,
}

/// 文档各插件的行标记及当前版本的合并结果。
#[derive(Debug, Default)]
pub(super) struct LineMarks {
    providers: BTreeMap<String, Provider>,
    visible: RefCell<Visible>,
}

impl LineMarks {
    pub(super) fn contains(&self, name: &str) -> bool {
        self.providers
            .get(name)
            .is_some_and(|p| p.owner.strong_count() != 0)
    }

    pub(super) fn bytes(&self) -> usize {
        // 为视口两端的截断、端点排序和合并结果预留空间。
        self.providers
            .iter()
            .map(|(name, p)| {
                name.capacity()
                    + 256
                    + p.hunks.capacity() * size_of::<LineHunk>()
                    + p.hunks.len() * 8 * (size_of::<Point>() + size_of::<LineHunk>())
            })
            .sum()
    }
}

#[derive(Debug)]
struct Provider {
    owner: std::sync::Weak<()>,
    /// 标记对应的文档版本。
    revision: u64,
    /// 该版本文本的行数。
    lines: usize,
    /// 按位置排列的各段改动，旧文本一侧只用来区分新增、修改和删除。
    hunks: Vec<LineHunk>,
}

/// 去掉插件 `plugin` 为文档 `id` 给出的行标记。
pub(super) fn forget_line_marks(
    marks: &mut HashMap<DocumentId, LineMarks>,
    id: DocumentId,
    plugin: &str,
) {
    if let Some(entry) = marks.get_mut(&id) {
        entry.providers.remove(plugin);
        *entry.visible.get_mut() = Visible::default();
        if entry.providers.is_empty() {
            marks.remove(&id);
        }
    }
}

/// 按端点扫描，修改优先于新增，删除三角在同一位置只保留一个。
fn merged(hunks: impl Iterator<Item = LineHunk>) -> Vec<LineHunk> {
    let mut points = Vec::new();
    for h in hunks {
        endpoints(&mut points, &h);
    }
    let mut result = Vec::new();
    merge_points(&mut points, &mut result);
    result
}

fn endpoints(points: &mut Vec<Point>, h: &LineHunk) {
    if h.new.is_empty() {
        points.push((h.new.start, 0, 0, true));
    } else {
        let modified = i32::from(!h.old.is_empty());
        points.push((h.new.start, 1, modified, false));
        points.push((h.new.end, -1, -modified, false));
    }
}

fn merge_points(points: &mut [Point], result: &mut Vec<LineHunk>) {
    points.sort_unstable_by_key(|p| p.0);
    result.clear();
    let (mut at, mut active, mut modified) = (0, 0, 0);
    for group in points.chunk_by(|a, b| a.0 == b.0) {
        let line = group[0].0;
        if active > 0 {
            let old = 0..usize::from(modified > 0);
            if let Some(last) = result.last_mut()
                && !last.new.is_empty()
                && last.new.end == at
                && last.old == old
            {
                last.new.end = line;
            } else {
                result.push(LineHunk { old, new: at..line });
            }
        }
        if group.iter().any(|p| p.3) {
            result.push(LineHunk {
                old: 0..1,
                new: line..line,
            });
        }
        for &(_, delta, changed, _) in group {
            active += delta;
            modified += changed;
        }
        at = line;
    }
}

impl Provider {
    /// 只查找与当前可见区相交的标记。修改两侧的完整行分别映射。
    fn collect(&self, visible: std::ops::Range<usize>, shift: Option<Shift>, out: &mut Vec<Point>) {
        let mut part = |range: std::ops::Range<usize>, start: usize| {
            if range.is_empty() {
                return;
            }
            let end = start + range.len();
            let first = self
                .hunks
                .partition_point(|h| h.new.start + h.new.len().max(1) <= start);
            for h in self.hunks[first..].iter().take_while(|h| h.new.start < end) {
                let moved = |line: usize| range.start + line.clamp(start, end) - start;
                endpoints(
                    out,
                    &LineHunk {
                        old: h.old.clone(),
                        new: moved(h.new.start)..moved(h.new.end),
                    },
                );
            }
        };
        if let Some(shift) = shift {
            let edited = shift.edited();
            part(visible.start..visible.end.min(edited.start), visible.start);
            let tail = visible.start.max(edited.end);
            if tail < visible.end
                && let Some((at, _)) = shift.map(tail)
            {
                part(tail..visible.end, at);
            }
        } else {
            part(visible.clone(), visible.start);
        }
    }
}

/// 后台构建的路径树由发起构建的进程接收。
pub(super) type Building = std::sync::mpsc::Receiver<(FileMarks, bool, usize, usize)>;

impl FileMarks {
    fn update(&mut self, root: Option<PathBuf>, update: FileMarksUpdate) -> (bool, usize, usize) {
        let host = root
            .as_deref()
            .and_then(winc_backend::locate)
            .map(|at| at.target);
        let local = root
            .as_deref()
            .filter(|root| !winc_backend::is_remote(root));
        let mut unreachable = 0;
        let marks = (update.marks.into_iter()).filter_map(|(file, mark)| {
            let path = match file {
                FileRef::Local(path) => {
                    let path = local
                        .filter(|root| root.as_os_str().len() <= MAX_PATH)
                        .map_or_else(|| PathBuf::from(&path), |root| root.join(&path));
                    Some(path).filter(|path| path.is_absolute())
                }
                FileRef::Remote { host: at, path } => (Target::new(&at))
                    .filter(|target| host.as_ref() == Some(target))
                    .and_then(|target| place::remote_path(&target, &path)),
            };
            unreachable += usize::from(path.is_none());
            Some((path?, mark))
        });
        let (changed, refused) = self.apply(marks, update.replace);
        (changed, refused, unreachable)
    }
}

impl App {
    /// 插件为 `path` 给出的标记，多个插件同时标记时按插件标识升序取第一个。
    fn plugin_file_mark(&self, path: &Path) -> Option<FileMark> {
        let plugins = self.plugins.as_ref()?;
        plugins
            .code
            .file_marks
            .values()
            .find_map(|marks| marks.get(path, self.editor.root()))
    }

    /// 文件树、标签标题中 `path` 显示的改动：插件给出的标记优先，其次是 Git 的状态。
    pub(crate) fn file_change(&self, path: &Path) -> Option<Change> {
        match self.plugin_file_mark(path) {
            Some(FileMark::Change(change)) => Some(change),
            Some(FileMark::Ignored) => None,
            None => self.git.change_of(path),
        }
    }

    /// `path` 是否不受版本管理：插件给出的标记优先，其次是 Git 的忽略规则。
    pub(crate) fn file_ignored(&self, path: &Path) -> bool {
        match self.plugin_file_mark(path) {
            Some(mark) => mark == FileMark::Ignored,
            None => {
                self.plugins.as_ref().is_some_and(|p| {
                    p.code
                        .file_marks
                        .values()
                        .any(|marks| marks.ignored_above(path))
                }) || self.git.is_ignored(path)
            }
        }
    }

    /// 按 `update` 设置插件 `plugin` 的文件标记。本机的相对路径相对于本机的工作区根目录，远端
    /// 的位置须在本窗口工作区所在的主机上。无法换算的位置和超出数量上限的标记写入输出记录。
    pub(super) fn code_set_file_marks(&mut self, plugin: &str, update: FileMarksUpdate) {
        let root = self.editor.root().map(Path::to_path_buf);
        let Some(plugins) = self.plugins.as_mut() else {
            return;
        };
        let Some(process) = plugins.code.running.get_mut(plugin) else {
            return;
        };
        let (tx, rx) = std::sync::mpsc::channel();
        process.building = Some(rx);
        let proxy = self.link.proxy.clone();
        let name = plugin.to_owned();
        // 旧树继续供绘制读取，工作线程只复制发生变化的分支。
        let mut next = plugins
            .code
            .file_marks
            .get(plugin)
            .cloned()
            .unwrap_or_default();
        winc_editor::background::spawn_blocking(move || {
            let (changed, refused, unreachable) = next.update(root, update);
            if tx.send((next, changed, refused, unreachable)).is_ok()
                && let Some(proxy) = proxy
            {
                let _ = proxy.send_event(UserEvent::CodePlugin(name));
            }
        });
    }

    /// 替换期间保留原树，发布新树后在后台释放原树。
    pub(super) fn publish_marks(&mut self, plugin: &str) {
        let Some(plugins) = self.plugins.as_mut() else {
            return;
        };
        let Some(process) = plugins.code.running.get_mut(plugin) else {
            return;
        };
        let Some(rx) = &process.building else {
            return;
        };
        let (next, changed, refused, unreachable) = match rx.try_recv() {
            Ok(result) => result,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                process.building = None;
                process.phase = Phase::Failed;
                return;
            }
        };
        process.building = None;
        let old = if next.files == 0 {
            plugins.code.file_marks.remove(plugin)
        } else {
            plugins.code.file_marks.insert(plugin.to_owned(), next)
        };
        winc_editor::background::spawn_blocking(move || drop(old));
        self.report_marks(plugin, changed, refused, unreachable);
    }

    fn report_marks(&mut self, plugin: &str, changed: bool, refused: usize, unreachable: usize) {
        if unreachable > 0 {
            let text = t!("plugin-log-code-marks-unreachable", count = unreachable);
            self.code_log(plugin, &text);
        }
        if refused > 0 {
            let text = t!(
                "plugin-log-code-marks-full",
                count = refused,
                limit = MAX_FILE_MARKS
            );
            self.code_log(plugin, &text);
        }
        if changed {
            self.request_redraw();
        }
    }

    /// 以插件 `plugin` 按 `update` 给出的行标记替换文档此前的行标记。版本须是最近发给插件的
    /// 版本之一，否则忽略。超出该版本行数的标记被略去。插件没有跟踪该文档时写入输出记录。
    pub(super) fn code_set_line_marks(&mut self, plugin: &str, update: LineMarksUpdate) {
        let id = DocumentId(update.document);
        let Some(plugins) = self.plugins.as_mut() else {
            return;
        };
        let Some(process) = plugins.code.running.get_mut(plugin) else {
            return;
        };
        let followed = process
            .followed
            .get_mut(&id)
            .filter(|_| self.editor.document(id).is_some());
        let Some(followed) = followed else {
            let text = t!(
                "plugin-log-code-marks-unfollowed",
                document = update.document
            );
            return self.code_log(plugin, &text);
        };
        if followed.refresh != decorations::Refresh::Current {
            return;
        }
        let sent = followed.sent.iter().find(|&&(at, _)| at == update.revision);
        let Some(&(_, count)) = sent else {
            return;
        };
        if followed.marked.is_some_and(|last| update.revision < last) {
            return;
        }
        followed.marked = Some(update.revision);
        let mut hunks = update.marks;
        hunks.retain_mut(|h| {
            let keep = h.new.start < count || (h.new.start == count && h.new.is_empty());
            h.new.end = h.new.end.min(count);
            keep
        });
        let all = &mut plugins.code.line_marks;
        if hunks.is_empty() {
            forget_line_marks(all, id, plugin);
        } else {
            let marks = all.entry(id).or_default();
            marks.providers.insert(
                plugin.to_owned(),
                Provider {
                    owner: Arc::downgrade(&process.owner),
                    revision: update.revision,
                    lines: count,
                    hunks,
                },
            );
            *marks.visible.get_mut() = Visible::default();
        }
        plugins.code.trim(id, &self.editor);
        self.request_redraw();
    }

    /// 文档 `id` 是否有插件给出的行标记。
    pub(crate) fn has_plugin_line_marks(&self, id: DocumentId) -> bool {
        self.plugins
            .as_ref()
            .and_then(|p| p.code.line_marks.get(&id))
            .is_some_and(|marks| {
                marks
                    .providers
                    .values()
                    .any(|p| p.owner.strong_count() != 0)
            })
    }

    /// 汇总可见行及相邻行的改动，保留跨越视口边缘的连续色条。
    pub(crate) fn visible_line_hunks(
        &self,
        doc: &winc_editor::Document,
        segments: &[std::ops::Range<usize>],
    ) -> Option<Ref<'_, [LineHunk]>> {
        let code = &self.plugins.as_ref()?.code;
        let marks = code.line_marks.get(&doc.id)?;
        let stamp = (doc.revision, code.mark_epoch);
        {
            let mut cache = marks.visible.borrow_mut();
            if cache.stamp != Some(stamp) || cache.segments != segments {
                let mut providers = marks
                    .providers
                    .values()
                    .filter(|p| p.owner.strong_count() != 0)
                    .peekable();
                providers.peek()?;
                let Visible { points, hunks, .. } = &mut *cache;
                points.clear();
                for provider in providers {
                    let shift = if provider.revision == doc.revision {
                        None
                    } else {
                        let Some(shift) = doc
                            .byte_span_since(provider.revision)
                            .and_then(|edit| Shift::new(doc.text().rope()?, &edit, provider.lines))
                        else {
                            continue;
                        };
                        Some(shift)
                    };
                    for r in segments {
                        provider.collect(
                            r.start.saturating_sub(1)..r.end.saturating_add(1),
                            shift,
                            points,
                        );
                    }
                }
                merge_points(points, hunks);
                cache.segments.clear();
                cache.segments.extend_from_slice(segments);
                cache.stamp = Some(stamp);
            }
        }
        Some(Ref::map(marks.visible.borrow(), |cache| {
            cache.hunks.as_slice()
        }))
    }
}
