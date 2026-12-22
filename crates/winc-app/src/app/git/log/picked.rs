//! 按住 `⌘`（Windows、Linux 上是 `Ctrl`）单击逐个选中提交，合并查看它们的改动。

use super::*;

impl App {
    /// `⌘` 单击第 `row` 行：切换它是否选中。
    ///
    /// 选中的提交相连时与 `Shift` 选中的一段相同，只剩一个时回到单选；不相连时详情是这几个
    /// 提交合起来改的文件（[`Compare::merging`]）。
    pub(in crate::app) fn toggle_log_row(&mut self, row: usize) {
        let Some(rows) = self.log_view().map(|view| view.toggled_rows(row)) else {
            return;
        };
        let (Some(&top), Some(&bottom)) = (rows.first(), rows.last()) else {
            return;
        };
        self.clear_log_compare();
        if rows.len() == 1 {
            self.browse_log_row(top);
            return;
        }
        let contiguous = bottom - top + 1 == rows.len();
        // 一段的两端是选中的提交和起点：补上中间的、取消的一个时选中最上面的；不相连的几个提交
        // 里，选中的是被点的一个，取消时是剩下的最上面一个。
        let focus = match (contiguous, rows.contains(&row)) {
            (true, _) => {
                if row == bottom {
                    bottom
                } else {
                    top
                }
            }
            (false, true) => row,
            (false, false) => top,
        };
        self.select_log_row(focus);
        let Some(view) = self.log_doc_mut().and_then(|d| d.log.as_deref_mut()) else {
            return;
        };
        if contiguous {
            view.anchor = Some(if focus == top { bottom } else { top });
            self.compare_selected_range();
        } else {
            view.marked = rows.clone();
            self.merge_log_rows(rows);
        }
        self.request_redraw();
    }

    /// 合并查看 `rows` 中各个提交的改动；已经读过的详情直接使用。
    pub(super) fn merge_log_rows(&mut self, rows: Vec<usize>) {
        let Some(doc) = self.log_doc_mut() else {
            return;
        };
        let id = doc.id;
        let Some(view) = doc.log.as_deref_mut() else {
            return;
        };
        if !view.same_repository(&rows) {
            return;
        }
        let commits: Vec<(CommitKey, Option<String>)> = rows
            .iter()
            .filter_map(|&row| view.commits.get(row))
            .map(|c| (c.key(), c.parents.first().cloned()))
            .collect();
        view.compare_request += 1;
        view.compare = Some(Compare::merging(
            commits.iter().map(|(key, _)| key.oid.clone()).collect(),
        ));
        view.details_scroll = 0.0;
        let mut missing = Vec::new();
        let mut read = Vec::new();
        for (key, parent) in commits {
            match view.cached(&key).filter(|d| d.files.is_some()) {
                Some(details) => read.push(details.clone()),
                None => missing.push((key, parent)),
            }
        }
        for details in &read {
            self.add_merged_part(id, details);
        }
        let listed = (self.log_view())
            .and_then(|view| view.compare.as_ref())
            .is_some_and(|compare| compare.files.is_some());
        if !listed {
            self.git.log.waiting = Some(Instant::now() + LOADING_DELAY);
        }
        for (key, parent) in missing {
            self.fetch_log_details(id, key, parent);
        }
    }

    /// 合并查看的几个提交里有 `details` 对应的一个：记下它改动的文件，取齐了就合并。被几个所选
    /// 提交改动的文件按真实差异重算行数（[`Self::recount_merged_lines`]），算好才列出。返回合并的
    /// 结果是否已经列出；不是所选的提交时返回 `false`。
    ///
    /// 读过的详情（`merge_log_marked`）和后来才取回的详情（`poll_log`）都经过这里。
    pub(super) fn add_merged_part(&mut self, doc: DocumentId, details: &Details) -> bool {
        let view = self
            .log_document_mut(doc)
            .and_then(|d| d.log.as_deref_mut());
        let Some(view) = view else {
            return false;
        };
        if view
            .selected_key()
            .is_none_or(|k| k.repository != details.repository)
        {
            return false;
        }
        let (request, root) = (
            view.compare_request,
            view.selected_root().map(Path::to_path_buf),
        );
        let compare = view.compare.as_mut();
        let Some(compare) = compare.filter(|c| c.picked.contains(&details.oid)) else {
            return false;
        };
        match (&details.error, Part::of(details)) {
            (Some(error), _) => compare.fail(error.clone()),
            (None, Some(part)) => compare.add_part(part),
            (None, None) => {}
        }
        let listed = compare.files.is_some();
        let groups = compare.take_recounts();
        self.recount_merged_lines(doc, request, root, groups);
        listed
    }

    /// 合并查看的几个提交里，被几个所选提交改动的文件在后台按真实差异重算行数，结果
    /// 以 [`Loaded::MergedLines`] 交回；各提交的改动取齐、合并好之后调用，`groups` 没有文件时
    /// 不做事。
    ///
    /// 每组对照的两个版本相同的文件只运行一次 `git`，只比较列出的路径，与历史长短无关。
    pub(super) fn recount_merged_lines(
        &mut self,
        doc: DocumentId,
        request: u64,
        root: Option<PathBuf>,
        groups: Vec<Recount>,
    ) {
        let Some(root) = root.filter(|_| !groups.is_empty()) else {
            return;
        };
        let sender = self.git.log.results.0.clone();
        self.spawn_git(UserEvent::GitLog, move |tool| {
            let result = tool.map_err(|e| unusable(&e)).and_then(|git| {
                let cancel = Cancel::default();
                let mut files = Vec::new();
                for group in &groups {
                    let old = group.old.as_deref();
                    files.extend(git.files_between(
                        &root,
                        old,
                        &group.new,
                        &group.paths,
                        &cancel,
                    )?);
                }
                Ok(files)
            });
            let _ = sender.send(Loaded::MergedLines {
                doc,
                request,
                result,
            });
        });
    }

    /// 收下 [`Loaded::MergedLines`]：把重算的行数交给合并的结果，列出文件。选中的提交变了
    /// （合并已退出或重做）时这一次的结果作废。
    pub(super) fn apply_merged_lines(
        &mut self,
        doc: DocumentId,
        request: u64,
        result: Result<Vec<CommitFile>, String>,
    ) {
        let compare = (self.log_document_mut(doc))
            .and_then(|d| d.log.as_deref_mut())
            .filter(|view| view.compare_request == request)
            .and_then(|view| view.compare.as_mut());
        let Some(compare) = compare else {
            return;
        };
        compare.apply_counts(result);
        self.git.log.waiting = None;
    }
}
