//! 文件树与 Git 改动列表的诊断摘要：按文件汇总 Error / Warning 数量，并把最高严重级别向上冒泡
//! 到各级父目录。
//!
//! 参照 `git/tree_marks.rs` 的做法，按 `(Hub 诊断版本, 本窗口诊断版本)` 惰性缓存，绘制列表时
//! 逐行 O(1) 查询，诊断未变化时不重新汇总。

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use winc_lsp::{Diagnostic, Severity};

use crate::app::App;

/// 单个文件的诊断计数摘要（仅计 Error 与 Warning）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct DiagSummary {
    pub errors: usize,
    pub warnings: usize,
}

impl DiagSummary {
    /// 诊断总数（Error + Warning）。
    pub(crate) fn total(self) -> usize {
        self.errors + self.warnings
    }

    /// 是否没有任何 Error / Warning。
    pub(crate) fn is_empty(self) -> bool {
        self.errors == 0 && self.warnings == 0
    }

    /// 最高严重级别（Error 优先于 Warning）。
    pub(crate) fn severity(self) -> Option<Severity> {
        if self.errors > 0 {
            Some(Severity::Error)
        } else if self.warnings > 0 {
            Some(Severity::Warning)
        } else {
            None
        }
    }

    fn record(&mut self, item: &Diagnostic) {
        match item.severity {
            Some(Severity::Error) => self.errors += 1,
            Some(Severity::Warning) => self.warnings += 1,
            _ => {}
        }
    }
}

/// 缓存的诊断摘要：各文件的精确计数，以及文件与父目录的最高严重级别。
#[derive(Default)]
pub(super) struct TreeMarks {
    /// 换算时的（共享 Hub 诊断版本，本窗口诊断版本）。
    built_for: RefCell<Option<(u64, u64)>>,
    files: RefCell<HashMap<PathBuf, DiagSummary>>,
    dirs: RefCell<HashMap<PathBuf, Severity>>,
}

impl App {
    /// 返回文件 `path` 当前的诊断摘要（合并 LSP、插件与命令诊断，按已打开文档去重）。
    pub(crate) fn file_diagnostics(&self, path: &Path) -> DiagSummary {
        self.ensure_tree_marks();
        self.lsp
            .tree_marks
            .files
            .borrow()
            .get(path)
            .copied()
            .unwrap_or_default()
    }

    /// 返回文件树中 `path`（文件或其后代目录）的最高诊断严重级别（Error 优先于 Warning）。
    pub(crate) fn tree_diagnostic_severity(&self, path: &Path) -> Option<Severity> {
        self.ensure_tree_marks();
        let cache = &self.lsp.tree_marks;
        cache
            .files
            .borrow()
            .get(path)
            .and_then(|s| s.severity())
            .or_else(|| cache.dirs.borrow().get(path).copied())
    }

    /// 确保 `tree_marks` 缓存与 `(Hub 诊断版本, 本窗口诊断版本)` 同步。
    fn ensure_tree_marks(&self) {
        let hub_rev = self.lsp_hub().borrow().diagnostics_revision();
        let local_rev = self.lsp.diagnostics_revision;
        let cache = &self.lsp.tree_marks;
        if hub_rev == 0 && local_rev == 0 {
            if !cache.files.borrow().is_empty() || !cache.dirs.borrow().is_empty() {
                cache.files.borrow_mut().clear();
                cache.dirs.borrow_mut().clear();
                *cache.built_for.borrow_mut() = Some((0, 0));
            }
            return;
        }
        let fresh = cache
            .built_for
            .borrow()
            .is_some_and(|key| key == (hub_rev, local_rev));
        if !fresh {
            let (files, dirs) = self.build_tree_marks();
            *cache.files.borrow_mut() = files;
            *cache.dirs.borrow_mut() = dirs;
            *cache.built_for.borrow_mut() = Some((hub_rev, local_rev));
        }
    }

    /// 汇总当前窗口所有来源的诊断（LSP、插件、终端运行命令），按文件计数并向上冒泡最高严重级别。
    fn build_tree_marks(&self) -> (HashMap<PathBuf, DiagSummary>, HashMap<PathBuf, Severity>) {
        let mut files: HashMap<PathBuf, DiagSummary> = HashMap::new();
        let mut open_paths: HashSet<PathBuf> = HashSet::new();
        let mut open_docs: HashSet<crate::app::DocumentId> = HashSet::new();

        // 1. 已打开文档：`doc.diagnostics(...)` 已合并该文档的全部 LSP、插件与命令诊断。
        for doc in self.editor.documents.iter().filter(|d| !d.is_pending()) {
            let Some(path) = &doc.path else { continue };
            open_paths.insert(path.clone());
            open_docs.insert(doc.id);
            record_all(
                &mut files,
                path,
                doc.diagnostics(0..usize::MAX).map(|(_, d)| d),
            );
        }

        // 2. 后台 LSP 诊断（仅补充未打开文档，已打开文档已在步骤 1 汇总）。
        let hub = self.lsp_hub();
        let hub = hub.borrow();
        let owner = self.lsp_owner();
        for (key, server) in hub.servers() {
            if server.caps.is_none() || server.stopping || !hub.uses(key, owner) {
                continue;
            }
            let documents = self.lsp.sessions.get(key).map(|s| &s.documents);
            for diagnostics in server.diagnostics.values() {
                if hub
                    .owner(key, &diagnostics.uri)
                    .is_some_and(|(o, _)| o != owner)
                {
                    continue;
                }
                let is_open = (documents.into_iter().flatten())
                    .find(|(_, sent)| sent.uri == diagnostics.uri)
                    .is_some_and(|(&id, _)| open_docs.contains(&id));
                if is_open {
                    continue;
                }
                let Some(path) = winc_editor::shell::lsp_path(&key.root, &diagnostics.uri) else {
                    continue;
                };
                if !open_paths.contains(&path) {
                    record_all(&mut files, &path, diagnostics.items.iter());
                }
            }
        }
        drop(hub);

        // 3. 未打开文件的插件与终端运行命令诊断。
        for (path, item) in self.plugin_problem_items().chain(self.run_problem_items()) {
            if !open_paths.contains(path) {
                record_all(&mut files, path, std::iter::once(item));
            }
        }

        let roots: Vec<&Path> = self
            .editor
            .workspace
            .as_ref()
            .map(|ws| ws.folders().collect())
            .unwrap_or_default();
        let dirs = bubble_severities(&files, &roots);
        (files, dirs)
    }
}

/// 将 `items` 中的 Error / Warning 计数累计进 `files[path]`。
fn record_all<'a>(
    files: &mut HashMap<PathBuf, DiagSummary>,
    path: &Path,
    items: impl Iterator<Item = &'a Diagnostic>,
) {
    let mut summary = DiagSummary::default();
    for item in items {
        summary.record(item);
    }
    if !summary.is_empty() {
        let entry = files.entry(path.to_path_buf()).or_default();
        entry.errors += summary.errors;
        entry.warnings += summary.warnings;
    }
}

/// 将含诊断的文件最高严重级别向上冒泡到各级父目录，最多到对应的工作区根目录（含）。
fn bubble_severities(
    files: &HashMap<PathBuf, DiagSummary>,
    roots: &[&Path],
) -> HashMap<PathBuf, Severity> {
    let mut dirs: HashMap<PathBuf, Severity> = HashMap::with_capacity(files.len() * 2);
    for (path, summary) in files {
        let Some(severity) = summary.severity() else {
            continue;
        };
        let stop = roots.iter().copied().find(|root| path.starts_with(root));
        for ancestor in path.ancestors().skip(1) {
            if let Some(root) = stop
                && !ancestor.starts_with(root)
            {
                break;
            }
            dirs.entry(ancestor.to_path_buf())
                .and_modify(|cur| {
                    if severity == Severity::Error {
                        *cur = Severity::Error;
                    }
                })
                .or_insert(severity);
            if stop == Some(ancestor) {
                break;
            }
        }
    }
    dirs
}
