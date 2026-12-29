//! 插件进程报告的问题：`winc/setDiagnostics`。
//!
//! 问题按文件保存在进程的记录中，与命令匹配到的问题一样显示在编辑器、文件树和问题列表里。进程
//! 停止、插件停用或工作区切换时随之去掉。

use std::path::Path;

use winc_lsp::{Diagnostic, DiagnosticTags, Position as At, Range, Severity};

use super::messages::{
    Inbound, MAX_INTEGER, MAX_TEXT, MAX_TITLE, Reason, integer, plain, position,
};
use super::place::{FileRef, read_file_ref};
use super::*;

const METHOD: &str = "winc/setDiagnostics";
/// 一条消息中最多的文件数。
pub(super) const MAX_FILES: usize = 100;
/// 一个插件最多保存的问题数，超出的文件被拒绝并写入输出记录。
pub(super) const MAX_ITEMS: usize = 10_000;
/// 一个插件最多保存的问题总字节数（8 MiB）。
const MAX_BYTES: usize = 8 << 20;
/// 进程的来源标识带有这一位，与命令和文件视图的来源分开。
const PROCESS: u64 = 1 << 61;

/// 一个文件的问题。
#[derive(Debug, Clone, PartialEq, Eq)]
struct FileProblems {
    file: FileRef,
    /// 问题对应的文档版本，没有给出时按文件当前的文本定位。
    revision: Option<u64>,
    items: Vec<Diagnostic>,
}

/// `winc/setDiagnostics` 的内容。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct DiagnosticsUpdate {
    files: Vec<FileProblems>,
    /// 是否先清空此前的问题。
    replace: bool,
}

/// 一个进程报告的问题，键为文档路径，不含没有问题的文件。
#[derive(Debug, Default)]
pub(super) struct Reported {
    files: BTreeMap<PathBuf, Vec<Diagnostic>>,
    count: usize,
    bytes: usize,
}

fn entry_bytes(path: &Path, items: &[Diagnostic]) -> usize {
    if items.is_empty() {
        return 0;
    }
    let items_bytes: usize = items
        .iter()
        .map(|item| {
            size_of::<Diagnostic>()
                + item.message.len()
                + item.source.as_ref().map_or(0, String::len)
                + match &item.code {
                    Some(winc_lsp::DiagnosticCode::String(s)) => s.len(),
                    _ => 0,
                }
        })
        .sum();
    path.as_os_str().len().saturating_add(items_bytes)
}

impl Reported {
    pub(super) fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// 替换文件 `path` 的问题，返回替换前后是否有问题。总数会超过 [`MAX_ITEMS`] 或总字节数
    /// 超过 [`MAX_BYTES`] 时不改动，返回 `None`。内容相同时也算替换：文档中的问题可能已随编辑
    /// 移动。
    fn set(&mut self, path: &Path, items: Vec<Diagnostic>) -> Option<bool> {
        let (old, old_bytes) = self
            .files
            .get(path)
            .map_or((0, 0), |old| (old.len(), entry_bytes(path, old)));
        let new_bytes = entry_bytes(path, &items);
        let count = self.count - old + items.len();
        let bytes = self.bytes - old_bytes + new_bytes;
        if count > MAX_ITEMS || bytes > MAX_BYTES {
            return None;
        }
        self.count = count;
        self.bytes = bytes;
        let shown = old + items.len() > 0;
        if items.is_empty() {
            self.files.remove(path);
        } else {
            self.files.insert(path.to_path_buf(), items);
        }
        Some(shown)
    }
}

/// 读取一个问题，来源的名称稍后填入。
fn problem(item: &Json) -> Option<Diagnostic> {
    let at = |value: &Json| {
        position(Some(value)).map(|at| At {
            line: at.line - 1,
            character: at.column - 1,
        })
    };
    let start = at(item.get("start")?)?;
    let end = match item.get("end") {
        None | Some(Json::Null) => start,
        Some(end) => at(end).filter(|end| *end >= start)?,
    };
    let severity = match item.get("severity").map(Json::as_str) {
        None | Some(Some("error")) => Severity::Error,
        Some(Some("warning")) => Severity::Warning,
        Some(Some("info")) => Severity::Information,
        Some(Some("hint")) => Severity::Hint,
        Some(_) => return None,
    };
    let message = plain(item.get("message")?.as_str()?.trim(), MAX_TEXT, true);
    if message.is_empty() {
        return None;
    }
    let code = match item.get("code") {
        None | Some(Json::Null) => None,
        Some(Json::String(code)) => Some(plain(code, MAX_TITLE, false)),
        Some(_) => return None,
    };
    let tag = |name| matches!(item.get(name), Some(Json::Bool(true)));
    Some(Diagnostic {
        range: Range { start, end },
        severity: Some(severity),
        message,
        source: None,
        code: code
            .filter(|code| !code.is_empty())
            .map(winc_lsp::DiagnosticCode::String),
        tags: DiagnosticTags {
            unnecessary: tag("unnecessary"),
            deprecated: tag("deprecated"),
        },
        data: None,
    })
}

/// 读取 `winc/setDiagnostics` 的参数。
pub(super) fn set_diagnostics(params: &Json) -> Result<Inbound, Reason> {
    let bad = |field| Reason::BadParams {
        method: METHOD,
        field,
    };
    let files = (params.get("files").and_then(Json::as_array))
        .filter(|files| files.len() <= MAX_FILES)
        .ok_or_else(|| bad("files"))?;
    let files = (files.iter())
        .map(|entry| {
            let revision = match entry.get("revision") {
                None | Some(Json::Null) => None,
                value => Some(integer(value, 0.0, MAX_INTEGER).ok_or_else(|| bad("files"))?),
            };
            let items = (entry.get("items").and_then(Json::as_array))
                .filter(|items| items.len() <= MAX_ITEMS)
                .and_then(|items| items.iter().map(problem).collect::<Option<Vec<_>>>())
                .ok_or_else(|| bad("files"))?;
            Ok(FileProblems {
                file: read_file_ref(entry, METHOD, Some("files"))?,
                revision,
                items,
            })
        })
        .collect::<Result<Vec<_>, Reason>>()?;
    let replace = messages::optional_bool(params, METHOD, "replace")?.unwrap_or(false);
    Ok(Inbound::SetDiagnostics(DiagnosticsUpdate {
        files,
        replace,
    }))
}

impl App {
    /// 按 `update` 替换插件 `plugin` 为各文件报告的问题。版本不是文档当前版本的文件被忽略。
    pub(super) fn code_set_diagnostics(&mut self, plugin: &str, update: DiagnosticsUpdate) {
        let source: String = self.plugin_display_name(plugin);
        let all_files = self.code_file_root(plugin).is_ok_and(|root| root.is_none());
        let (root, real_root) = super::super::file_pages::editor_roots(&self.editor);
        let (mut unreachable, mut refused) = (0, 0);
        let mut stale_paths = Vec::new();
        let mut files = Vec::with_capacity(update.files.len());
        for entry in update.files {
            let Ok(path) = self.code_reach(&entry.file) else {
                unreachable += 1;
                continue;
            };
            let mut path = if winc_backend::is_remote(&path) {
                path
            } else {
                winc_backend::fs::lexical_normalize(&path)
            };
            if !winc_backend::is_remote(&path)
                && let (Some(logical), Some(real)) = (root, real_root)
                && logical != real
                && let Some(rel) = winc_backend::fs::strip_root_relative(&path, real)
            {
                path = logical.join(rel);
            }
            let opened = self.editor.documents.iter().find(|doc| {
                doc.path
                    .as_deref()
                    .is_some_and(|p| p == path || winc_backend::fs::same_path(p, &path))
            });
            if let Some(doc_path) = opened.and_then(|doc| doc.path.as_deref()) {
                path = doc_path.to_path_buf();
            }
            let allowed =
                opened.is_some() || all_files || scope::inside_roots(&path, root, real_root);
            if !allowed {
                unreachable += 1;
                continue;
            }
            let stale = match (entry.revision, opened) {
                (Some(_), None) => true,
                (Some(revision), Some(doc)) => doc.revision != revision,
                (None, _) => false,
            };
            if stale {
                stale_paths.push(path);
                continue;
            }
            let mut items = entry.items;
            for item in &mut items {
                item.source = Some(source.clone());
            }
            files.push((path, items));
        }
        let Some(process) = (self.plugins.as_mut()).and_then(|p| p.code.running.get_mut(plugin))
        else {
            return;
        };
        let key = PROCESS | process.generation;
        let reported = &mut process.problems;
        let mut changed: Vec<PathBuf> = Vec::new();
        if update.replace {
            let old = std::mem::take(&mut reported.files);
            reported.count = 0;
            reported.bytes = 0;
            for (path, items) in old {
                if stale_paths.contains(&path) {
                    reported.set(&path, items);
                } else {
                    changed.push(path);
                }
            }
        }
        for (path, items) in files {
            match reported.set(&path, items) {
                Some(true) => changed.push(path),
                Some(false) => {}
                None => refused += 1,
            }
        }
        if !changed.is_empty() {
            for doc in &mut self.editor.documents {
                let path = doc.path.as_ref().filter(|path| changed.contains(path));
                if let Some(path) = path {
                    let items = reported.files.get(path).map_or(&[][..], Vec::as_slice);
                    doc.set_plugin_diagnostics(key, items);
                }
            }
            self.plugin_diagnostics_reported();
        }
        if unreachable > 0 {
            let text = t!("plugin-log-code-problems-unreachable", count = unreachable);
            self.code_log(plugin, &text);
        }
        if refused > 0 {
            let text = t!(
                "plugin-log-code-problems-full",
                count = refused,
                limit = MAX_ITEMS
            );
            self.code_log(plugin, &text);
        }
    }

    /// 把各进程为文档 `id` 的文件报告的问题交给刚读入的文档。
    pub(in crate::app::plugins) fn code_problems_loaded(&mut self, id: DocumentId) {
        let (Some(plugins), Some(doc)) = (&self.plugins, self.editor.document_mut(id)) else {
            return;
        };
        for process in plugins.code.running.values() {
            let items = (doc.path.as_ref()).and_then(|path| process.problems.files.get(path));
            if let Some(items) = items {
                doc.set_plugin_diagnostics(PROCESS | process.generation, items);
            }
        }
    }

    /// 各进程报告的问题及其文件，行和列从 0 起，列按字符计。
    pub(in crate::app) fn code_problem_items(&self) -> impl Iterator<Item = (&Path, &Diagnostic)> {
        (self.plugins.iter())
            .flat_map(|plugins| plugins.code.running.values())
            .flat_map(|process| &process.problems.files)
            .flat_map(|(path, items)| items.iter().map(|item| (path.as_path(), item)))
    }

    /// 去掉各进程报告的问题。
    pub(super) fn code_forget_problems(&mut self) {
        let Some(plugins) = self.plugins.as_mut() else {
            return;
        };
        let sources: Vec<u64> = (plugins.code.running.values_mut())
            .filter(|process| !process.problems.is_empty())
            .map(Process::take_problems)
            .collect();
        self.clear_plugin_problem_sources(&sources);
    }
}

impl Process {
    /// 清空报告的问题，返回它们在文档中的来源标识。
    pub(super) fn take_problems(&mut self) -> u64 {
        self.problems = Reported::default();
        PROCESS | self.generation
    }
}
