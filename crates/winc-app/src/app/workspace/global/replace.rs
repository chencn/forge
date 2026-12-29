//! 全局搜索中的跨文件替换、单项替换与结果统计。

use winc_editor::{
    ReplaceTarget, outdated_paths, replace_in_document, replace_in_files, replace_targets,
};

use super::*;

/// 一个结果的路径和其中待替换的匹配。
type Matches = (PathBuf, Vec<LineMatch>);

/// 跨文件替换的统计。
#[derive(Debug, Default)]
pub(super) struct ReplaceTally {
    /// 待替换的总处数，指向同一个真实文件的多个结果只计一次。
    expected: usize,
    /// 有替换的文件数。
    files: usize,
    /// 替换的总处数。
    count: usize,
    /// 有替换且已打开的文件数：替换在文档中进行，尚未保存。
    opened: usize,
    /// 替换失败的文件，每项是文件名和原因（显示给用户的文字）。
    failed: Vec<String>,
}

impl ReplaceTally {
    /// 记录文件 `name` 的替换结果：成功时为替换的处数，失败时为原因；`open` 表示文件已打开。
    fn add(&mut self, name: &str, result: Result<usize, String>, open: bool) {
        match result {
            Ok(n) => {
                self.files += usize::from(n > 0);
                self.count += n;
                self.opened += usize::from(open && n > 0);
            }
            Err(e) => {
                let message = t!("workspace-replace-failed-file", name = name, error = e);
                self.failed.push(message);
            }
        }
    }
}

impl App {
    /// 弹出确认框，用户确认后执行全部替换。
    ///
    /// 未打开的文件会直接写回磁盘且无法撤销，因此须先确认；确认后经事件循环进入
    /// [`App::replace_all_confirmed`]。搜索未完成、结果被截断或不全、没有结果时不弹出确认框，
    /// 改为在状态栏提示原因。
    pub(in crate::app) fn ask_replace_all(&mut self) {
        let g = &self.panels.global;

        if g.replacing.is_some() || !g.row_replacing.is_empty() {
            self.flash(t!("workspace-replace-all-busy"));
        } else if g.due.is_some() || g.engine.is_running() {
            self.flash(t!("workspace-replace-all-searching"));
        } else if g.engine.is_truncated() {
            self.flash(t!(
                "workspace-replace-all-too-many",
                max = winc_editor::MAX_RESULTS
            ));
        } else if g.engine.gave_up() {
            self.flash(t!("editor-replace-all-gave-up"));
        } else if g.engine.remote_failed() {
            self.flash(t!("workspace-replace-all-remote-failed"));
        } else if g.engine.total() == 0 {
            self.flash(t!("workspace-replace-all-nothing"));
        } else {
            self.confirm_replace_all();
        }

        self.request_redraw();
    }

    /// 弹出全部替换的确认框。
    ///
    /// 主文本写明文件数、匹配数和替换文字，说明文本提示操作无法撤销。
    /// 「替换」为默认按钮（`↩`），「取消」对应 `Esc`。
    fn confirm_replace_all(&mut self) {
        let total = self.panels.global.engine.total();
        if self.window.handle.is_some() {
            use crate::app::AlertButton;
            let files = self.panels.global.engine.results.len();
            let replacement = self.panels.global.replace.text();
            let message = if replacement.is_empty() {
                t!(
                    "workspace-replace-all-confirm-delete",
                    files = files,
                    total = total
                )
            } else {
                // 替换文字完整显示、不截短，便于用户核对；过长时提示框自动折行。
                t!(
                    "workspace-replace-all-confirm",
                    files = files,
                    total = total,
                    replacement = replacement
                )
            };
            let buttons = vec![
                AlertButton::new(t!("workspace-replace-all-button")),
                AlertButton::cancel(t!("common-cancel")),
            ];
            let warning = t!("workspace-replace-all-warning");
            self.show_alert(&message, warning, buttons, None, move |index, _| {
                (index == 0).then_some(UserEvent::ReplaceAllConfirmed(total))
            });
            return;
        }

        // 没有窗口（测试中）时直接替换。
        self.replace_all_confirmed(total);
    }

    /// 处理确认框上的全部替换确认。
    ///
    /// 仅当结果与弹出确认框时相同（期间没有重新搜索、总处数不变）时替换；
    /// 否则在状态栏说明原因，不替换用户未确认的结果。
    pub(in crate::app) fn replace_all_confirmed(&mut self, total: usize) {
        let g = &self.panels.global;
        if g.replacing.is_some() || !g.row_replacing.is_empty() {
            self.flash(t!("workspace-replace-all-busy"));
            return;
        }
        if g.due.is_some() || g.engine.is_running() || g.engine.total() != total {
            self.flash(t!("workspace-replace-all-changed"));
            return;
        }
        self.replace_all_global();
    }

    /// 替换结果列表中剩余的全部匹配，在状态栏提示结果，之后重新搜索。
    ///
    /// 已打开的文件在文档中替换，在界面线程完成；没有打开的文件需要逐个读取、写回磁盘，文件数可达
    /// 数千个，在后台完成，结束后由 [`App::poll_replace_all`] 提示结果。
    pub(in crate::app) fn replace_all_global(&mut self) {
        let Some(query) = self.panels.global.engine.query().cloned() else {
            return;
        };
        // 只替换结果列表中剩余的匹配；用户已从结果中移除的不替换。结果替换完就作废（最后重新
        // 搜索），直接取走，不复制；引擎随即清空，结果行跟着重排，即使之后没能重新搜索也不会
        // 指向已取走的结果。
        let files_left = std::mem::take(&mut self.panels.global.engine.results);
        self.panels.global.engine.clear();
        self.panels.global.rebuild_rows();
        let replacement = self.panels.global.replace.text().to_owned();
        self.panels.global.replace.remember();

        let mut tally = ReplaceTally::default();
        let files = files_left.into_iter().map(|file| (file.path, file.matches));
        let (open, mut closed) = self.split_open(files);
        let mut written = Vec::new();
        for (index, target) in open {
            let doc = &mut self.editor.documents[index];
            let result = replace_in_document(doc, &query, &replacement, &target.matches)
                .map_err(str::to_owned);
            tally.expected += target.matches.len();
            tally.add(&doc.name(), result, true);
            written.extend(target.paths);
        }
        // 已经关闭的未命名文档没有可以替换的内容。
        closed.retain(|(path, matches)| {
            let untitled = untitled_id(path).is_some();
            tally.expected += if untitled { matches.len() } else { 0 };
            !untitled
        });
        if closed.is_empty() {
            self.sync_lsp_documents();
            self.finish_replace_all(tally);
            return;
        }

        let (sender, receiver) = mpsc::channel();
        self.panels.global.replacing = Some(receiver);
        let earlier = self.panels.global.row_replaced.clone();
        self.spawn_then(UserEvent::Replaced, move || {
            let (targets, stale) = replace_targets(closed, &written, &earlier);
            tally.expected += stale;
            let results = replace_in_files(&targets, &query, &replacement);
            for (target, result) in targets.iter().zip(results) {
                tally.expected += target.matches.len();
                let name = winc_editor::display_name(&target.paths[0]);
                tally.add(&name, result, false);
            }
            let _ = sender.send(tally);
        });
    }

    /// 把待替换的结果分为已打开的文档（文档序号和合并后的结果）和没有打开的文件。
    fn split_open(
        &self,
        files: impl Iterator<Item = Matches>,
    ) -> (Vec<(usize, ReplaceTarget)>, Vec<Matches>) {
        let mut open: Vec<(usize, ReplaceTarget)> = Vec::new();
        let mut closed = Vec::new();
        for (path, matches) in files {
            let Some(index) = self.result_document_index(&path) else {
                closed.push((path, matches));
                continue;
            };
            match open.iter_mut().find(|(at, _)| *at == index) {
                Some((_, target)) => target.merge(path, matches),
                None => open.push((index, ReplaceTarget::new(path, matches))),
            }
        }
        (open, closed)
    }

    /// 收取后台完成的替换，提示结果：单个文件的替换（[`App::replace_row`]）和跨文件替换。
    pub(in crate::app) fn poll_replace_all(&mut self) {
        let mut rows = Vec::new();
        self.panels
            .global
            .row_replacing
            .retain(|(files, receiver)| match receiver.try_recv() {
                Ok(results) => {
                    rows.push((Arc::clone(files), results));
                    false
                }
                Err(mpsc::TryRecvError::Empty) => true,
                Err(mpsc::TryRecvError::Disconnected) => false,
            });
        for (files, (search_start, results)) in rows {
            self.row_replaced(files, search_start, results);
        }
        self.poll_outdated_results();

        let Some(receiver) = &self.panels.global.replacing else {
            return;
        };
        let Ok(tally) = receiver.try_recv() else {
            return;
        };
        self.panels.global.replacing = None;
        self.finish_replace_all(tally);
    }

    /// 提示跨文件替换的结果 `tally`，之后重新搜索。
    fn finish_replace_all(&mut self, tally: ReplaceTally) {
        let ReplaceTally {
            expected,
            files,
            count,
            opened,
            failed,
        } = tally;
        let mut message = t!("workspace-replace-all-done", files = files, count = count);

        if opened > 0 {
            message.push_str(&t!("workspace-replace-all-unsaved", opened = opened));
        }

        let stale = expected.saturating_sub(count);
        if failed.is_empty() && stale > 0 {
            message.push_str(&t!("workspace-replace-all-stale", stale = stale));
        }

        // 部分文件未能写入时在右上角提示，状态栏的消息容易错过。
        match failed.first() {
            Some(first) => {
                message.push_str(&t!(
                    "workspace-replace-all-failed",
                    count = failed.len(),
                    error = first.as_str()
                ));
                self.notify(NoticeKind::Warning, message);
            }
            None => self.flash(message),
        }
        self.run_global_search();
    }

    /// 替换第 `index` 个结果行：目录行替换其中各个文件剩余的全部匹配，文件行替换该文件中剩余的
    /// 全部匹配，匹配行只替换这一处。
    pub(super) fn replace_row(&mut self, index: usize) {
        if self.panels.global.replacing.is_some() {
            self.flash(t!("workspace-replace-all-busy"));
            return;
        }
        let Some(&row) = self.panels.global.rows().get(index) else {
            return;
        };
        let Some(query) = self.panels.global.engine.query().cloned() else {
            return;
        };
        let g = &self.panels.global;
        let (files, single): (Vec<Matches>, _) = match row {
            ResultRow::Match(f, m) => {
                let file = &g.engine.results[f];
                let matches = vec![file.matches[m].clone()];
                (vec![(file.path.clone(), matches)], Some(m))
            }
            ResultRow::Dir(_) | ResultRow::File(_) => {
                let files = (g.row_files(row).into_iter())
                    .map(|f| &g.engine.results[f])
                    .map(|file| (file.path.clone(), file.matches.clone()));
                (files.collect(), None)
            }
        };
        let replacement = self.panels.global.replace.text().to_owned();
        let (open, closed) = self.split_open(files.into_iter());
        let mut written = Vec::new();
        for (index, target) in open {
            self.replace_open_result(index, &query, &replacement, &target);
            written.extend(target.paths);
        }
        self.replace_closed_results(query, replacement, closed, written, single);
        self.after_results_changed(index);
    }

    /// 在第 `index` 个文档中替换 `target` 的匹配，并重新搜索指向它的各个结果。
    fn replace_open_result(
        &mut self,
        index: usize,
        query: &Query,
        replacement: &str,
        target: &ReplaceTarget,
    ) {
        let doc = &mut self.editor.documents[index];
        match replace_in_document(doc, query, replacement, &target.matches) {
            Ok(0) => self.flash(t!("workspace-replace-stale")),
            Ok(_) => {}
            Err(e) => self.notify(
                NoticeKind::Error,
                t!("workspace-replace-failed", error = e.to_string()),
            ),
        }

        // 只重新搜索这些文件，避免结果列表被整个清空再重建。
        for path in &target.paths {
            let rope = self.result_rope(path);
            self.panels.global.engine.refresh_file(path, rope.as_ref());
        }
    }

    /// 替换没有打开的文件 `files`：`single` 是只替换其中一处时它的序号，`open` 是同一行中已在
    /// 文档里替换的文件。
    ///
    /// 文件需要读取、替换并写回磁盘（最大可达 4 GB），在后台进行：这些匹配先从结果中移除，
    /// 完成后由 [`App::row_replaced`] 提示结果，并在后台重新搜索这些文件。
    fn replace_closed_results(
        &mut self,
        query: Query,
        replacement: String,
        mut files: Vec<Matches>,
        open: Vec<PathBuf>,
        single: Option<usize>,
    ) {
        let g = &mut self.panels.global;
        let writing: HashSet<_> = g
            .row_replacing
            .iter()
            .flat_map(|(job, _)| &job.paths)
            .collect();
        let mut busy = false;
        files.retain(|(path, _)| {
            // 已经关闭的未命名文档：没有可以替换的内容，移出结果。
            if untitled_id(path).is_some() {
                g.engine.remove_file(path);
                return false;
            }
            if writing.contains(path) {
                busy = true;
                return false;
            }
            if let Some(m) = single {
                g.engine.remove_match(path, m);
            }
            true
        });
        if !files.is_empty() {
            let paths: Vec<_> = files.iter().map(|(path, _)| path.clone()).collect();
            if single.is_none() {
                g.engine.remove_files(&paths);
            }
            let replaced = Arc::new(ReplacedFiles::new(paths));
            let running = g.row_replacing.iter().map(|(files, _)| files);
            let earlier: Vec<_> = running.chain(&g.row_replaced).cloned().collect();
            // 要等待前面的替换写完时不占用线程池。
            let waits = !g.row_replacing.is_empty();
            let (sender, receiver) = mpsc::channel();
            let search_start = g.search_start;
            g.row_replacing.push((Arc::clone(&replaced), receiver));
            let job = move || {
                let (targets, stale) = replace_targets(files, &open, &earlier);
                let mut results = replace_in_files(&targets, &query, &replacement);
                let written: Vec<&Path> = (targets.iter().zip(&results))
                    .filter(|(_, result)| **result != Ok(0))
                    .map(|(target, _)| target.paths[0].as_path())
                    .collect();
                replaced.finish(&written);
                if stale > 0 {
                    results.push(Ok(0));
                }
                let _ = sender.send((search_start, results));
            };
            match waits {
                true => self.spawn_blocking_then(UserEvent::Replaced, job),
                false => self.spawn_then(UserEvent::Replaced, job),
            }
        }
        if busy {
            self.flash(t!("workspace-replace-all-busy"));
        }
    }

    /// 后台替换完一个结果行中没有打开的文件：替换失败或匹配已经过时时提示，之后在后台重新搜索
    /// 这些文件。
    fn row_replaced(
        &mut self,
        replaced: Arc<ReplacedFiles>,
        search_start: u64,
        results: Vec<Result<usize, String>>,
    ) {
        let g = &mut self.panels.global;
        if results.iter().any(|result| *result != Ok(0)) {
            g.row_replaced.push(Arc::clone(&replaced));
        }
        if g.search_start == search_start {
            self.refresh_results(&replaced.paths);
        } else {
            // 搜索范围已经改变时，只刷新新结果中仍有的文件。
            self.results_touched(&replaced.paths);
        }
        for result in results {
            match result {
                Ok(0) => self.flash(t!("workspace-replace-stale")),
                Ok(_) => {}
                Err(e) => {
                    self.notify(NoticeKind::Error, t!("workspace-replace-failed", error = e));
                }
            }
        }
        self.request_redraw();
    }

    /// 重新搜索因单行替换而过时的其他结果，它们与写入的文件是同一个真实文件。查找在后台进行，同一
    /// 时刻只有一次，期间完成的替换留到下一次。
    fn poll_outdated_results(&mut self) {
        let g = &mut self.panels.global;
        if let Some((count, receiver)) = &g.outdated {
            let Ok(paths) = receiver.try_recv() else {
                return;
            };
            let count = *count;
            g.outdated = None;
            if !self.refresh_outdated_results(paths) {
                return;
            }
            self.panels.global.row_replaced.drain(..count);
        }
        let g = &mut self.panels.global;
        if g.row_replaced.is_empty() {
            return;
        }
        let others = (g.engine.results.iter())
            .map(|file| file.path.clone())
            .filter(|path| untitled_id(path).is_none())
            .collect();
        let replaced = g.row_replaced.clone();
        let (sender, receiver) = mpsc::channel();
        g.outdated = Some((replaced.len(), receiver));
        self.spawn_then(UserEvent::Replaced, move || {
            let _ = sender.send(outdated_paths(&replaced, others));
        });
    }

    /// 移除仍在列表中的过时结果 `paths` 并在后台重新搜索这些文件。整体搜索进行中时保持原样并返回
    /// `false`。
    fn refresh_outdated_results(&mut self, mut paths: Vec<PathBuf>) -> bool {
        let g = &self.panels.global;
        let selected = g.selected_row();
        let listed: HashSet<_> = g.engine.results.iter().map(|file| &file.path).collect();
        paths.retain(|path| listed.contains(path));
        if paths.is_empty() {
            return true;
        }
        if !self.refresh_results(&paths) {
            return false;
        }
        self.panels.global.engine.remove_files(&paths);
        self.engine_results_changed(selected);
        true
    }

    /// 在后台重新搜索结果中的文件 `paths`，返回是否开始了搜索。
    fn refresh_results(&mut self, paths: &[PathBuf]) -> bool {
        let files: Vec<_> = (paths.iter())
            .map(|path| (path.clone(), self.result_rope(path)))
            .collect();
        self.panels.global.engine.refresh_files(files)
    }

    /// 处理替换输入框中的 `↩`：选中的是一处匹配时替换它并跳到下一处；没有选中匹配时只选中下一处，
    /// 再次执行才替换，使用户先看到再替换。
    ///
    /// 焦点留在替换输入框。
    pub(in crate::app) fn replace_from_field(&mut self) {
        if self.global_stale() {
            self.run_global_search();
            return;
        }

        let focus = self.focus;
        let selected = self.panels.global.selected_row();

        match selected.map(|i| (i, self.panels.global.rows()[i])) {
            Some((index, ResultRow::Match(..))) => {
                self.replace_row(index);

                // 替换后原位置上是下一处匹配；该文件的匹配都已替换时，
                // 原位置可能是下一个文件的文件行。
                if let Some(i) = self.panels.global.selected_row() {
                    if let ResultRow::Match(f, _) = self.panels.global.rows()[i] {
                        let g = &self.panels.global;
                        let writing = g.engine.results.get(f).is_some_and(|file| {
                            g.row_replacing
                                .iter()
                                .any(|(busy, _)| busy.paths.contains(&file.path))
                        });
                        if !writing {
                            self.open_result(i, false, false);
                        }
                    } else {
                        self.next_result(false);
                    }
                }
            }
            _ => self.next_result(false),
        }

        self.set_focus(focus);
    }
}
