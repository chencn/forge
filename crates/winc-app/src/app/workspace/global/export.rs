//! 复制搜索结果、生成搜索结果文档，定位文档中各行对应的源文件。

use winc_core::text::line_slice;

use super::*;

impl App {
    /// 把当前全局搜索结果的全部匹配行（同一行多处匹配仅输出一次）复制到剪贴板。
    pub(in crate::app) fn copy_all_global_search_results(&mut self) {
        let text = self.collect_engine_lines(&self.panels.global.engine);
        self.copy_search_text(text);
    }

    /// 把非空的搜索结果文本写入剪贴板并给出轻提示。
    pub(in crate::app::workspace) fn copy_search_text(&mut self, text: String) {
        if text.is_empty() {
            return;
        }
        self.set_clipboard(text, false);
        self.flash(t!("workspace-search-line-copied"));
    }

    /// 把第 `index` 个结果行（匹配行）所在那一行的文字复制到剪贴板，不带行尾。
    ///
    /// 预览去掉了行首空白、可能截去两端，所以取原文：文件打开着时取文档里的（可能还没保存），
    /// 否则读磁盘上的文件；都取不到（超大文件、刚被删掉）时才用预览。
    pub(super) fn copy_result_line(&mut self, index: usize) {
        let Some(&ResultRow::Match(f, m)) = self.panels.global.rows().get(index) else {
            return;
        };
        let file = &self.panels.global.engine.results[f];
        let found = &file.matches[m];
        let text = self
            .line_text(&file.path, found.line)
            .unwrap_or_else(|| found.preview.clone());
        self.set_clipboard(text, false);
        self.flash(t!("workspace-search-line-copied"));
    }

    /// 将当前全局搜索结果按文件与行号整理后打开到新的可编辑未命名标签页，便于二次搜索、编辑或保存。
    ///
    /// 已打开文档和较小的本地文件会读出完整行文（避免日志长行被侧栏预览截断），远端或超大文件
    /// 回退到预览文本，不阻塞界面线程。
    pub(in crate::app) fn open_search_results_in_editor(&mut self) {
        if !self
            .panels
            .global
            .engine
            .results
            .iter()
            .any(|f| !f.matches.is_empty())
        {
            return;
        }
        let query = self.panels.global.query.text().to_owned();
        let (text, targets) = self.format_engine_results(&self.panels.global.engine, &query);
        self.open_formatted_search_results(&query, &text, targets);
    }

    /// 将已整理好的搜索结果文本打开到新的可编辑未命名标签页，并记录各行对应的原始位置。
    pub(in crate::app::workspace) fn open_formatted_search_results(
        &mut self,
        query: &str,
        text: &str,
        targets: Vec<Option<SearchEditorTarget>>,
    ) {
        let title = search_editor_title(query);
        let index = self.editor.open_untitled_with(&title, text);
        let doc = &self.editor.documents[index];
        let (id, revision) = (doc.id, doc.revision);
        let open: HashSet<DocumentId> = self.editor.documents.iter().map(|d| d.id).collect();
        self.panels
            .global
            .result_editors
            .retain(|doc_id, _| open.contains(doc_id));
        if !targets.is_empty() {
            self.panels.global.result_editors.insert(
                id,
                SearchEditorLinks {
                    revision,
                    lines: targets,
                },
            );
        }
        self.set_focus(Focus::Editor);
        self.relayout();
        self.ensure_caret_visible();
        self.request_redraw();
    }

    /// 返回当前结果标签页中字符位置 `pos` 所在行对应的原始文件、行号和列号；文档已被编辑、
    /// 不是结果标签页或该行不可跳转时返回 `None`。
    pub(in crate::app) fn search_result_target_at(
        &self,
        pos: usize,
    ) -> Option<(PathBuf, Option<usize>, usize)> {
        let doc = self.editor.active()?;
        let links = self
            .panels
            .global
            .result_editors
            .get(&doc.id)
            .filter(|links| links.revision == doc.revision)?;
        let (line, col) = doc.text().pos_to_line_col(pos);
        let target = links.lines.get(line)?.as_ref()?;
        let col = match (target.line, target.text_col) {
            (Some(_), Some(start)) => col.saturating_sub(start),
            _ => 0,
        };
        Some((target.path.clone(), target.line, col))
    }

    /// 打开结果标签页中一行对应的原始文件；有行号时把光标放到第 `line` 行第 `col` 列（从 0 起）。
    pub(in crate::app) fn open_search_result_target(
        &mut self,
        path: &Path,
        line: Option<usize>,
        col: usize,
    ) {
        let then = move |app: &mut App| {
            if let Some(line) = line {
                app.jump_to(line, col, 0);
            }
        };
        if untitled_id(path).is_some() {
            self.open_untitled_result(path, then);
        } else {
            self.open_path_then(path, then);
        }
    }

    /// 将搜索结果整理为按文件分组、行号右对齐的纯文本（同一行多处匹配仅输出一次），同时返回
    /// 每一行对应的原始位置。
    pub(in crate::app::workspace) fn format_engine_results(
        &self,
        engine: &ProjectSearch,
        query: &str,
    ) -> (String, Vec<Option<SearchEditorTarget>>) {
        use std::fmt::Write;

        let files = engine
            .results
            .iter()
            .filter(|f| !f.matches.is_empty())
            .count();
        let total: usize = engine.results.iter().map(|f| f.matches.len()).sum();
        let more = if engine.is_truncated() || engine.gave_up() || engine.remote_failed() {
            "+"
        } else {
            ""
        };
        let summary = t!(
            "workspace-search-summary",
            files = files,
            total = total,
            more = more
        );
        let mut out = String::new();
        let mut targets = Vec::new();
        let single = query.replace('\r', "").replace('\n', "↵");
        if single.is_empty() {
            let _ = writeln!(out, "# {summary}");
        } else {
            let _ = writeln!(out, "# {summary} — {single}");
        }
        targets.push(None);
        let mut budget = EXPORT_MAX_TOTAL_BYTES;
        for file in &engine.results {
            if file.matches.is_empty() {
                continue;
            }
            out.push('\n');
            targets.push(None);
            let _ = writeln!(out, "{}:", file.relative);
            targets.push(Some(SearchEditorTarget {
                path: file.path.clone(),
                line: None,
                text_col: None,
            }));
            let max_line = file.matches.last().map_or(1, |m| m.line + 1);
            let width = max_line.to_string().len().max(2);
            self.visit_file_match_lines(file, &mut budget, |line_idx, text, full| {
                let prefix = format!("  {:>width$}: ", line_idx + 1);
                let _ = writeln!(out, "{prefix}{text}");
                targets.push(Some(SearchEditorTarget {
                    path: file.path.clone(),
                    line: Some(line_idx),
                    text_col: full.then_some(prefix.len()),
                }));
            });
        }
        (out, targets)
    }

    /// 收集搜索结果中全部匹配行的原文（同一行多处匹配仅输出一次），按换行拼接。
    pub(in crate::app) fn collect_engine_lines(&self, engine: &ProjectSearch) -> String {
        let mut out = String::new();
        let mut budget = EXPORT_MAX_TOTAL_BYTES;
        for file in &engine.results {
            if file.matches.is_empty() {
                continue;
            }
            self.visit_file_match_lines(file, &mut budget, |_, text, _| {
                if !out.is_empty() {
                    out.push('\n');
                }
                out.push_str(text);
            });
        }
        out
    }

    /// 按行去重遍历 `file` 中的所有匹配行，优先取已打开文档或小文件的完整原文，否则回退到预览；
    /// 回调第三个参数表示是否为完整行文（未因侧栏预览被截断）。
    fn visit_file_match_lines(
        &self,
        file: &winc_editor::FileResult,
        budget: &mut u64,
        mut emit: impl FnMut(usize, &str, bool),
    ) {
        let open_doc = self.result_document(&file.path);
        let disk_text = if open_doc.is_none()
            && untitled_id(&file.path).is_none()
            && !winc_backend::is_remote(&file.path)
        {
            winc_backend::fs::metadata(&file.path)
                .ok()
                .filter(|meta| meta.len <= EXPORT_MAX_FILE_BYTES && meta.len <= *budget)
                .and_then(|meta| {
                    let bytes = winc_backend::fs::read(&file.path).ok()?;
                    *budget = budget.saturating_sub(meta.len);
                    Some(winc_editor::encoding::decode_unknown(&bytes).0)
                })
        } else {
            None
        };
        let disk_lines: Option<Vec<&str>> = disk_text.as_deref().map(|t| t.lines().collect());
        let mut last_line = None;
        for m in &file.matches {
            if last_line == Some(m.line) {
                continue;
            }
            last_line = Some(m.line);
            let line = if let Some(doc) = open_doc {
                let text = doc.text();
                (m.line < text.line_count()).then(|| {
                    text.line_prefix(m.line, winc_core::text::MAX_LINE_BYTES)
                        .slice()
                        .to_string()
                })
            } else if let Some(lines) = &disk_lines {
                lines.get(m.line).map(|s| (*s).to_owned())
            } else {
                None
            };
            let full = line.is_some();
            let text = line.as_deref().unwrap_or(&m.preview);
            emit(m.line, text, full);
        }
    }

    /// 返回文件 `path` 第 `line` 行（从 0 起）的文字，不带行尾；见 [`Self::copy_result_line`]。
    pub(in crate::app::workspace) fn line_text(&self, path: &Path, line: usize) -> Option<String> {
        if let Some(doc) = self.result_document(path) {
            let rope = doc.text().rope()?;
            return (line < rope.len_lines()).then(|| line_slice(rope, line).to_string());
        }
        // 未命名文档的键不是路径；远端文件或超过上限的大文件不在界面线程整篇读盘。
        if untitled_id(path).is_some() || winc_backend::is_remote(path) {
            return None;
        }
        let meta = winc_backend::fs::metadata(path).ok()?;
        if meta.len > EXPORT_MAX_FILE_BYTES {
            return None;
        }
        let bytes = winc_backend::fs::read(path).ok()?;
        let (text, _) = winc_editor::encoding::decode_unknown(&bytes);
        text.lines().nth(line).map(str::to_owned)
    }
}

/// 导出或复制搜索结果时，单个离线文件与一次操作读取原文的字节上限。
pub(in crate::app::workspace) const EXPORT_MAX_FILE_BYTES: u64 = 8 * 1024 * 1024;
pub(in crate::app::workspace) const EXPORT_MAX_TOTAL_BYTES: u64 = 32 * 1024 * 1024;

/// 生成搜索结果标签页的标题：把多行查询压为单行，并在过长时截断。
fn search_editor_title(query: &str) -> String {
    const MAX_CHARS: usize = 24;
    let single = query.replace(['\r', '\n'], " ");
    let trimmed = single.trim();
    if trimmed.is_empty() {
        return t!("workspace-sidebar-search").to_owned();
    }
    let mut chars = trimmed.chars();
    let short: String = chars.by_ref().take(MAX_CHARS).collect();
    let shown = if chars.next().is_some() {
        format!("{short}…")
    } else {
        short
    };
    t!("workspace-search-editor-title", query = shown)
}
