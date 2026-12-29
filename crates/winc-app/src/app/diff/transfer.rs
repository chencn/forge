//! 两个文件的比较：两侧跟随已打开的文档，以及把一段改动复制到另一侧的文件。

use std::borrow::Cow;
use std::ops::Range;
use std::path::PathBuf;

use ropey::Rope;
use winc_editor::Command;

use super::*;

/// 一侧需要换上的内容：文档的（标识，版本号）和它的文本。
type SideUpdate = Option<((DocumentId, u64), Rope)>;

/// 磁盘重新读取的结果，以及需要换掉这份内存快照的比较标签。
pub(in crate::app) struct ClosedCompareSide {
    path: PathBuf,
    version: (DocumentId, u64),
    tabs: Vec<(DocumentId, usize)>,
    text: Result<Rope, String>,
}

/// 比较标签中复制改动的状态。
#[derive(Default)]
pub(in crate::app) struct Transfers {
    /// 等待目标文档读入的一次复制。
    pending: Option<Transfer>,
    /// 可以在比较标签中撤销的复制，最近的在最后。
    undo: Vec<CopyStep>,
    /// 在比较标签中撤销过、可以重做的复制，最近的在最后。
    redo: Vec<CopyStep>,
}

/// 比较标签中复制、撤销或重做的一步，据此找到被修改的文档。
struct CopyStep {
    /// 比较标签。
    tab: DocumentId,
    /// 记录比较的两侧，刷新同一个标签不能把历史带到另一对文件。
    paths: [PathBuf; 2],
    /// 被修改的文档。
    document: DocumentId,
    /// 复制前后的文档版本；只有连续步骤才可随撤销、重做重新衔接。
    before: u64,
    after: u64,
}

impl CopyStep {
    fn belongs_to(&self, tab: DocumentId, paths: &[PathBuf; 2]) -> bool {
        self.tab == tab && &self.paths == paths
    }
}

/// 等待目标文档读入时保留的复制操作。
struct Transfer {
    /// 发起复制的比较标签。
    tab: DocumentId,
    /// 要修改的文档。
    destination: DocumentId,
    /// 目标文档是否为这次复制而打开：复制被拒绝时关掉它。
    opened: bool,
    /// 比较的两个文件，同 [`FilePair::paths`]。
    paths: [PathBuf; 2],
    /// 发起复制时两侧显示的文本；任一侧的文档与之不同时拒绝复制。
    shown: [Rope; 2],
    /// 目标侧（`LEFT` 或 `RIGHT`）。
    to: usize,
    /// 目标侧被替换的行（从 0 起，左闭右开）。
    lines: Range<usize>,
    /// 来源侧这一段的文本，含各行的换行符。
    inserted: String,
}

/// 后台比较好的两个文件。
pub(crate) struct PairRediffed {
    /// 开始比较时差异标签的版本。
    tab_revision: u64,
    /// 比较标签。
    id: DocumentId,
    /// 开始比较时视图记录的两侧版本；视图在此期间换过内容时丢弃结果。
    base: [Option<(DocumentId, u64)>; 2],
    /// 换上的各侧：（版本，文本），`None` 的一侧不变。
    sides: [SideUpdate; 2],
    /// 换上之后两侧的比较结果。
    compared: Compared,
}

impl App {
    /// 关闭文件后，比较改用磁盘内容，包括放弃了尚未保存的修改时。
    pub(in crate::app) fn refresh_closed_compare_side(&mut self, doc: &Document) {
        let Some(path) = doc.path.as_ref() else {
            return;
        };
        let version = (doc.id, doc.revision);
        let mut tabs = Vec::new();
        for tab in &mut self.editor.documents {
            let Some(pair) = tab
                .diff
                .as_deref_mut()
                .and_then(|view| view.file_pair.as_mut())
            else {
                continue;
            };
            if let Some(side) = pair.paths.iter().position(|file| file == path) {
                // 使在途的内存比较结果作废，并据此识别本次关闭。
                pair.versions[side] = Some(version);
                tabs.push((tab.id, side));
            }
        }
        self.read_closed_side(doc, path.clone(), tabs);
    }

    /// 文件关闭后，右侧跟随它的各个差异不再对应编辑器中的版本。
    ///
    /// 差异显示的不是磁盘上的内容（放弃了未保存的修改、保存后没有再同步）时重新读取右侧。
    pub(in crate::app) fn refresh_closed_diffs(&mut self, closed: &[Document]) {
        let mut combined = closed.iter().any(Document::is_dirty);
        for doc in closed {
            let Some(path) = doc.path.as_ref() else {
                continue;
            };
            combined |= self.leave_closed_sections(doc, path);
            let mut stale = Vec::new();
            for tab in &mut self.editor.documents {
                let Some(view) = tab.diff.as_deref_mut().filter(|view| {
                    view.file_pair.is_none() && view.new.path.as_ref() == Some(path)
                }) else {
                    continue;
                };
                if leave_closed(view, doc) {
                    stale.push(tab.id);
                }
            }
            stale.retain(|&id| !self.refetch_diff_tab(id));
            let tabs = stale.into_iter().map(|id| (id, RIGHT)).collect();
            self.read_closed_side(doc, path.clone(), tabs);
        }
        // 正换进标签的段由它自己的流程放回，此时不增减各段。
        if combined && self.combined_tab().is_some_and(|tab| tab.inside.is_none()) {
            self.refresh_combined();
        }
    }

    /// 在后台读取已关闭的文档 `doc` 在磁盘上的内容，交给 `tabs` 中各比较标签的一侧。
    fn read_closed_side(&mut self, doc: &Document, path: PathBuf, tabs: Vec<(DocumentId, usize)>) {
        if tabs.is_empty() {
            return;
        }
        let version = (doc.id, doc.revision);
        let encoding = doc.encoding;
        let sender = self.disk.compares.closed.0.clone();
        self.spawn_then(UserEvent::FilesCompared, move || {
            let text = winc_editor::saved_text(&path, encoding)
                .map(|text| Rope::from_str(&text))
                .map_err(|error| error.to_string());
            let _ = sender.send(ClosedCompareSide {
                path,
                version,
                tabs,
                text,
            });
        });
    }

    /// 只更新仍在等待同一次关闭结果的比较。重新打开的文档由通常的同步路径处理。
    pub(in crate::app) fn poll_closed_compare_sides(&mut self) {
        while let Ok(done) = self.disk.compares.closed.1.try_recv() {
            if self.file_compare_document(&done.path).is_some() {
                continue;
            }
            let mut updated = false;
            for (id, side) in done.tabs {
                let Some(view) = self
                    .editor
                    .document_mut(id)
                    .and_then(|doc| doc.diff.as_deref_mut())
                else {
                    continue;
                };
                match &mut view.file_pair {
                    Some(pair)
                        if pair.paths[side] == done.path
                            && pair.versions[side] == Some(done.version) =>
                    {
                        pair.versions[side] = None;
                    }
                    None if view.new.path.as_ref() == Some(&done.path) && view.source.is_none() => {
                        view.new.title = worktree_title(false).to_owned();
                    }
                    _ => continue,
                }
                if view.editing == Some(side) {
                    view.editing = None;
                }
                let text = done.text.as_ref().cloned().unwrap_or_default();
                if view.side(side).text != text {
                    view.read_selection = None;
                    if side == LEFT {
                        view.set_old_text(text);
                    } else {
                        view.set_new_text(text);
                    }
                }
                view.side_mut(side).missing = done.text.is_err();
                updated = true;
            }
            if updated {
                self.hits.diff.clear();
                self.clamp_scroll();
                self.request_redraw();
                if let Err(error) = done.text {
                    self.notify(NoticeKind::Warning, error);
                }
            }
        }
    }

    /// 返回路径为 `path`、已读入文本的文档；文件比较的一侧跟随它显示。
    ///
    /// 逐个比较已打开文档的路径，不访问磁盘。
    pub(crate) fn file_compare_document(&self, path: &Path) -> Option<&Document> {
        self.editor
            .documents
            .iter()
            .find(|doc| doc.path.as_deref() == Some(path) && doc.holds_file_text())
    }

    /// 返回文件比较 `view` 中，跟随的文档版本已变的各侧及其新内容。
    fn file_pair_updates(&self, view: &DiffView) -> [SideUpdate; 2] {
        [LEFT, RIGHT].map(|side| {
            let pair = view.file_pair.as_ref()?;
            let doc = self.file_compare_document(&pair.paths[side])?;
            let version = (doc.id, doc.revision);
            let text = doc.text().rope()?;
            (pair.versions[side] != Some(version)).then(|| (version, text.clone()))
        })
    }

    /// 使文件比较标签 `index` 的两侧与已打开的文档一致；不是文件比较时不做事。
    ///
    /// 两侧合计不超过 `REDIFF_IN_PLACE` 行，或 `now` 为 `true` 时立即重新比较；更大的文件在
    /// 后台比较，同一标签同一时刻只比较一次，结果由 [`App::poll_rediffs`] 采用。
    pub(super) fn sync_file_pair(&mut self, index: usize, now: bool) {
        let Some(view) = (self.editor.documents.get(index)).and_then(|doc| doc.diff.as_deref())
        else {
            return;
        };
        let Some(pair) = &view.file_pair else {
            return;
        };
        let updates = self.file_pair_updates(view);
        if updates.iter().all(Option::is_none) {
            return;
        }
        let texts = [LEFT, RIGHT].map(|side| match &updates[side] {
            Some((_, text)) => text.clone(),
            None => view.side(side).text.clone(),
        });
        let base = pair.versions;
        let id = self.editor.documents[index].id;
        let tab_revision = self.editor.documents[index].revision;
        let lines = texts[LEFT].len_lines() + texts[RIGHT].len_lines();
        let Some(proxy) = (self.link.proxy.clone()).filter(|_| !now && lines > REDIFF_IN_PLACE)
        else {
            let view = self.editor.documents[index].diff.as_deref_mut().unwrap();
            update_in_place(view, updates);
            return;
        };
        if !self.diff.rediff.running.insert(id) {
            return;
        }
        let sender = self.diff.rediff.pairs.0.clone();
        let indent_heuristic = view.indent_heuristic();
        background::spawn(move || {
            let compared = Compared::new_with(&texts[LEFT], &texts[RIGHT], indent_heuristic);
            let _ = sender.send(PairRediffed {
                tab_revision,
                id,
                base,
                sides: updates,
                compared,
            });
            let _ = proxy.send_event(UserEvent::Rediffed);
        });
    }

    /// 采用后台比较好的文件比较；文档在此期间再次变化时，下一帧重新比较。
    pub(super) fn poll_pair_rediffs(&mut self) {
        while let Ok(done) = self.diff.rediff.pairs.1.try_recv() {
            self.diff.rediff.running.remove(&done.id);
            let Some(view) = (self.editor.document_mut(done.id))
                .filter(|doc| doc.revision == done.tab_revision)
                .and_then(|d| d.diff.as_deref_mut())
            else {
                continue;
            };
            // 比较期间视图已立即换过内容（复制之后）或缩进启发式开关已变时丢弃。
            if view
                .file_pair
                .as_ref()
                .is_none_or(|pair| pair.versions != done.base)
                || done.compared.indent_heuristic() != view.indent_heuristic()
            {
                continue;
            }
            let pair = view.file_pair.as_mut().unwrap();
            for (side, update) in done.sides.iter().enumerate() {
                if let Some((version, _)) = update {
                    pair.versions[side] = Some(*version);
                }
            }
            if view
                .read_selection
                .is_some_and(|read| done.sides[read.side].is_some())
            {
                view.read_selection = None;
            }
            let [old, new] = done.sides.map(|update| update.map(|(_, text)| text));
            view.apply_sides(old, new, done.compared);
            self.clamp_scroll();
            self.request_redraw();
        }
    }

    /// 当前标签是否为两个文件的比较。
    pub(in crate::app) fn file_pair_active(&self) -> bool {
        self.editor
            .active()
            .and_then(|doc| doc.diff.as_deref())
            .is_some_and(|view| view.file_pair.is_some())
    }

    /// 返回只读光标所在的改动，未放置光标时取导航选中的改动。
    pub(in crate::app) fn file_pair_hunk(&self) -> Option<usize> {
        let doc = self.editor.active()?;
        let view = doc.diff.as_deref()?;
        view.file_pair.as_ref()?;
        if let Some((side, line)) = view
            .editing
            .and_then(|side| {
                let doc = self.diff_editing_doc(view)?;
                Some((side, doc.text().line_of(doc.selection.head)))
            })
            .or_else(|| {
                view.read_caret()
                    .map(|(side, pos)| (side, view.side(side).text.char_to_line(pos)))
            })
        {
            return view.hunks.iter().position(|hunk| {
                let range = if side == LEFT { &hunk.old } else { &hunk.new };
                range.contains(&line) || (range.is_empty() && range.start == line)
            });
        }
        view.current_hunk(doc.scroll_line)
            .or_else(|| view.hunk_at_pos(doc.scroll_line.max(0.0) + 3.0))
    }

    /// 把光标处的改动复制到 `to` 侧（`LEFT` 或 `RIGHT`）的文件；没有改动时提示。
    pub(in crate::app) fn copy_file_hunk_here(&mut self, to: usize) {
        if let Some(hunk) = self.file_pair_hunk() {
            self.copy_file_hunk(hunk, to);
        } else {
            self.flash(t!("git-diff-none-at-caret"));
        }
    }

    /// 把当前比较中的第 `hunk` 段改动复制到 `to` 侧的文件。
    ///
    /// 按当前显示的内容准备复制；目标文件未打开时先在后台读入，读好后由
    /// [`App::finish_file_transfer`] 执行。
    pub(super) fn copy_file_hunk(&mut self, hunk: usize, to: usize) {
        let Some(doc) = self.editor.active() else {
            return;
        };
        let Some(view) = doc.diff.as_deref() else {
            return;
        };
        if view.old.missing || view.new.missing {
            return;
        }
        let (Some(pair), Some(hunk)) = (&view.file_pair, view.hunks.get(hunk)) else {
            return;
        };
        if [LEFT, RIGHT].into_iter().any(|side| {
            pair.versions[side].is_some() && self.file_compare_document(&pair.paths[side]).is_none()
        }) {
            self.flash(t!("editor-compare-changed"));
            return;
        }
        let ranges = [&hunk.old, &hunk.new];
        let from = 1 - to;
        let shown = [view.old.text.clone(), view.new.text.clone()];
        let inserted = ranges[from]
            .clone()
            .flat_map(|line| shown[from].line(line).chunks())
            .collect::<String>();
        let (tab, paths, lines) = (doc.id, pair.paths.clone(), ranges[to].clone());
        let count = self.editor.documents.len();
        let destination = self.editor.open_document_pending(&paths[to]);
        let opened = self.editor.documents.len() > count;
        let doc = &self.editor.documents[destination];
        self.disk.compares.transfers.pending = Some(Transfer {
            tab,
            destination: doc.id,
            opened,
            paths,
            shown,
            to,
            lines,
            inserted,
        });
        if doc.is_pending() {
            self.load_in_background(destination);
        } else {
            self.finish_file_transfer(destination);
        }
    }

    /// 文档 `destination` 已读入：校验两侧仍是发起复制时显示的内容，再作为一步可撤销的编辑
    /// 替换目标侧的行。
    ///
    /// 任一侧已变化时不复制，刷新比较并提示，避免在变化后的内容上使用旧行号。
    pub(in crate::app) fn finish_file_transfer(&mut self, destination: usize) {
        let doc = &self.editor.documents[destination];
        let pending = &mut self.disk.compares.transfers.pending;
        let Some(transfer) = pending.take_if(|t| t.destination == doc.id) else {
            return;
        };
        let Some(index) = self.editor.active.filter(|&i| {
            let doc = &self.editor.documents[i];
            doc.id == transfer.tab
                && (doc.diff.as_deref())
                    .and_then(|v| v.file_pair.as_ref())
                    .is_some_and(|pair| pair.paths == transfer.paths)
        }) else {
            return;
        };
        let from = 1 - transfer.to;
        let source =
            (self.file_compare_document(&transfer.paths[from])).and_then(|d| d.text().rope());
        let refused = if !doc.holds_file_text() || doc.text().rope().is_none() {
            Some(t!("editor-compare-no-text"))
        } else if doc.text().rope() != Some(&transfer.shown[transfer.to])
            || source.is_some_and(|text| text != &transfer.shown[from])
        {
            Some(t!("editor-compare-changed"))
        } else {
            None
        };
        if let Some(reason) = refused {
            let close = transfer.opened && !doc.is_dirty() && !self.editor.has_tab(doc.id);
            // 先按读入的内容刷新，再释放为这次复制加载的文档。
            self.sync_file_pair_now(transfer.tab);
            if close {
                self.close_documents(&[transfer.destination]);
            }
            self.flash(reason);
            return;
        }
        let doc = &mut self.editor.documents[destination];
        let before = doc.revision;
        let inserted = with_line_ending(&transfer.inserted, doc.line_ending.as_str());
        if let Err(reason) = replace_lines(doc, transfer.lines, inserted.into_owned()) {
            if transfer.opened && !self.editor.has_tab(transfer.destination) {
                self.close_documents(&[transfer.destination]);
            }
            self.flash(reason);
            return;
        }
        let step = CopyStep {
            tab: transfer.tab,
            document: transfer.destination,
            before,
            after: doc.revision,
            paths: transfer.paths,
        };
        let pos = doc.selection.head.min(doc.text().end_pos());
        let transfers = &mut self.disk.compares.transfers;
        transfers
            .redo
            .retain(|s| !s.belongs_to(step.tab, &step.paths));
        transfers.undo.push(step);
        self.sync_file_pair(index, true);
        if let Some(view) = self.editor.documents[index].diff.as_deref_mut() {
            view.editing = None;
            view.read_selection = Some(ReadSelection {
                side: transfer.to,
                range: (pos, pos),
            });
        }
        self.hits.diff.clear();
        self.clamp_scroll();
        self.request_redraw();
    }

    /// 在当前的比较标签中撤销（`redo` 为 `false`）或重做最近一次复制。
    ///
    /// 只作用于从这个标签复制过的文档，且该文档在那一步之后没有其他修改；有修改时提示到文件的
    /// 标签中撤销，不撤销别处的编辑。
    pub(in crate::app) fn step_file_copy(&mut self, redo: bool) {
        let Some(active) = self.editor.active() else {
            return;
        };
        let tab = active.id;
        let Some(pair) = active
            .diff
            .as_deref()
            .and_then(|view| view.file_pair.as_ref())
        else {
            return;
        };
        let transfers = &mut self.disk.compares.transfers;
        let steps = if redo {
            &mut transfers.redo
        } else {
            &mut transfers.undo
        };
        let Some(at) = steps.iter().rposition(|s| s.belongs_to(tab, &pair.paths)) else {
            return;
        };
        let step = &steps[at];
        let Some(index) = self.editor.index_of(step.document) else {
            steps.remove(at);
            return;
        };
        let expected = if redo { step.before } else { step.after };
        if self.editor.documents[index].revision != expected {
            // 之后的各步都建立在这一步之上，一并作废。
            steps.retain(|s| !s.belongs_to(tab, &pair.paths));
            self.flash(t!("editor-compare-copy-edited"));
            return;
        }
        let (page, tab_width) = (self.page_lines(), self.editor.active_tab_width());
        let doc = &mut self.editor.documents[index];
        let command = if redo { Command::Redo } else { Command::Undo };
        doc.execute(command, page, tab_width);
        let revision = doc.revision;
        if revision == expected {
            return;
        }
        let transfers = &mut self.disk.compares.transfers;
        let mut step = if redo {
            transfers.redo.remove(at)
        } else {
            transfers.undo.remove(at)
        };
        if redo {
            if let Some(next) = transfers
                .redo
                .iter_mut()
                .rfind(|s| s.document == step.document)
                && next.before == step.after
            {
                next.before = revision;
            }
            step.after = revision;
            transfers.undo.push(step);
        } else {
            if let Some(previous) = transfers
                .undo
                .iter_mut()
                .rfind(|s| s.document == step.document)
                && previous.after == step.before
            {
                previous.after = revision;
            }
            step.before = revision;
            transfers.redo.push(step);
        }
        self.sync_file_pair_now(tab);
        self.clamp_scroll();
        self.request_redraw();
    }

    /// `from`（文件或目录）移到 `to` 之后，更新等待中的复制和复制记录中的路径，与
    /// [`FilePair::paths`] 保持相同。
    pub(in crate::app) fn file_copies_moved(&mut self, from: &Path, to: &Path) {
        let transfers = &self.disk.compares.transfers;
        if transfers.pending.is_none() && transfers.undo.is_empty() && transfers.redo.is_empty() {
            return;
        }
        let (from, to) = (
            self.editor.document_path(from),
            self.editor.document_path(to),
        );
        let transfers = &mut self.disk.compares.transfers;
        let steps = transfers.undo.iter_mut().chain(&mut transfers.redo);
        let pending = transfers.pending.iter_mut().map(|t| &mut t.paths);
        for path in steps.map(|step| &mut step.paths).chain(pending).flatten() {
            if let Some(moved) = winc_editor::rebase(path, &from, &to) {
                *path = moved;
            }
        }
    }

    /// 立即同步比较标签 `tab`，并清掉按旧内容记下的点击区域。
    fn sync_file_pair_now(&mut self, tab: DocumentId) {
        if let Some(index) = self.editor.index_of(tab) {
            self.sync_file_pair(index, true);
            self.hits.diff.clear();
        }
    }
}

/// 使差异 `view` 的右侧不再跟随已关闭的文档 `doc`，返回它显示的是否不是磁盘上的内容。
pub(in crate::app) fn leave_closed(view: &mut DiffView, doc: &Document) -> bool {
    let Some(shown) = view.source.take() else {
        return false;
    };
    view.editing = None;
    doc.is_dirty() || view.new.title == worktree_title(true) || shown != doc.revision
}

/// 在界面线程上换上各侧的新内容并重新比较；内容与显示的相同时只记下版本。
fn update_in_place(view: &mut DiffView, updates: [SideUpdate; 2]) {
    for (side, update) in updates.into_iter().enumerate() {
        let Some((version, text)) = update else {
            continue;
        };
        view.file_pair.as_mut().unwrap().versions[side] = Some(version);
        if view.side(side).text != text || view.side(side).missing {
            if view.read_selection.is_some_and(|read| read.side == side) {
                view.read_selection = None;
            }
            if side == LEFT {
                view.set_old_text(text);
            } else {
                view.set_new_text(text);
            }
        }
    }
}

/// 把 `text` 中的换行（`\r\n`、单独的 `\r` 或 `\n`）统一为 `ending`；已经一致时借用原文。
///
/// 两个文件的换行风格可以不同，复制过去的行沿用目标文件的风格。
pub(in crate::app) fn with_line_ending<'a>(text: &'a str, ending: &str) -> Cow<'a, str> {
    let unified = if text.contains('\r') {
        Cow::Owned(text.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        Cow::Borrowed(text)
    };
    if ending == "\n" {
        unified
    } else {
        Cow::Owned(unified.replace('\n', ending))
    }
}
