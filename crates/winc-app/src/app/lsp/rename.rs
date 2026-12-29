//! 就地重命名符号：在文档中直接编辑名称，确认后等待语言服务器应答，再撤回临时修改并应用应答中的
//! 编辑。
//!
//! 名称在当前文档中的各处出现（文档高亮中文字与原名相同的范围）以多光标同步编辑；编辑期间文档
//! 处于临时编辑中，结束时文本、撤销与重做记录都回到开始前的状态。按键与命令的处理见 `edit`。

mod edit;

use std::ops::Range;
use std::sync::Arc;

use winc_core::{Lines, Selection};
use winc_editor::MAX_CURSORS;
use winc_lsp::{InteractiveRequest, PositionEncoding, RenameTarget, Request};

use super::features::{Feature, Lane};
use super::*;
use crate::app::Focus;

/// 正在就地重命名的符号。
pub(crate) struct Renaming {
    /// 所在文档。
    doc: DocumentId,
    /// 负责重命名的服务器。
    server: ServerKey,
    /// 原名称。
    name: String,
    /// 原名称的字符数。
    len: usize,
    /// 各处出现在原文本中的起点（字符偏移，升序）。
    starts: Vec<usize>,
    /// 原文本的字符数。各处出现始终相同，名称的当前长度由文本字符数的变化推算。
    total: usize,
    /// 开始前的全部选区和主选区的下标，取消时恢复。
    before: (Vec<Selection>, usize),
    /// 已确认并发出请求，正在等待服务器应答：期间仍显示临时文本，拒绝编辑，可以移动光标。
    committed: bool,
    /// 发出请求时服务器已收到的其他文档的版本。
    synced: Vec<(DocumentId, u64)>,
    /// 重命名自身最近一次修改后的文本版本；与文档不一致说明文本被其他途径修改。
    revision: u64,
    /// 各处出现在当前文本中的位置。
    marks: RenameMarks,
}

/// 重命名的符号在当前文本中的各处出现。
pub(crate) struct RenameMarks {
    /// 各处出现的字符范围，按起点升序，长度相同，两两之间至少隔一个字符。
    pub(crate) ranges: Vec<Range<usize>>,
    /// 正在编辑的一处（主范围）在 `ranges` 中的下标。
    pub(crate) primary: usize,
    /// 各处出现所在的行号（从 0 起，升序，不重复），供滚动条标注；名称中不能输入换行，行号不变。
    pub(crate) lines: Arc<[usize]>,
}

impl Renaming {
    /// 按文档当前的字符数更新各处出现的范围，并记下文本版本。
    fn refresh(&mut self, doc: &Document) {
        let count = self.starts.len() as isize;
        let grown = doc.text().end_pos() as isize - self.total as isize;
        let len = (self.len as isize + grown / count).max(0) as usize;
        let delta = len as isize - self.len as isize;
        let ranges = &mut self.marks.ranges;
        ranges.clear();
        ranges.extend(self.starts.iter().enumerate().map(|(k, &start)| {
            let start = (start as isize + k as isize * delta).max(0) as usize;
            start..start + len
        }));
        self.revision = doc.revision;
    }

    /// 返回当前文本中主范围的位置。
    fn span(&self) -> Range<usize> {
        self.marks.ranges[self.marks.primary].clone()
    }

    /// 把当前文本中的位置 `pos` 换算为原文本中的位置：各处出现之后的位置减去其前名称长度的
    /// 变化，名称内的位置夹取到原名称内。
    fn original(&self, pos: usize) -> usize {
        let len = (self.marks.ranges.first()).map_or(self.len, |r| r.end - r.start);
        let delta = len as isize - self.len as isize;
        for (k, range) in self.marks.ranges.iter().enumerate() {
            if pos < range.start {
                return (pos as isize - k as isize * delta).max(0) as usize;
            }
            if pos <= range.end {
                return self.starts[k] + (pos - range.start).min(self.len);
            }
        }
        (pos as isize - self.starts.len() as isize * delta).max(0) as usize
    }
}

impl App {
    /// 请求服务器验证光标处的名称，或直接使用光标处的名称。只读文档不重命名。
    pub(in crate::app) fn show_lsp_rename(&mut self) {
        if self.lsp_renaming() {
            return;
        }
        if let Some(reason) = self.editor.active().and_then(Document::readonly_reason) {
            self.flash(reason);
            return;
        }
        // 由第一个支持重命名的服务器负责：验证名称、查找各处出现和提交都只问它。
        let found = self.lsp_find(|key, caps| {
            let prepare = caps.interactive.prepare_rename;
            caps.interactive
                .rename
                .then(|| (key.clone(), caps.encoding, prepare))
        });
        let (Some((key, encoding, prepare)), Some(id)) =
            (found, self.editor.active().map(|doc| doc.id))
        else {
            self.hint_at_name(t!("lsp-rename-unavailable"));
            return;
        };
        if prepare {
            self.request_lsp_to(id, key, Feature::PrepareRename, |doc, caps| {
                let position = caps
                    .encoding
                    .position(doc.text().rope()?, doc.selection.head)?;
                Some(Request::Interactive(InteractiveRequest::PrepareRename(
                    position,
                )))
            });
        } else {
            self.lsp_rename_target(key, encoding, Some(RenameTarget::Default));
        }
    }

    /// 根据服务器报告的范围确定名称，再查询该名称在文档中的其他出现。
    ///
    /// 服务器给出的初始名称是范围内文字的一部分时（例如范围含引号），只编辑该部分。
    pub(super) fn lsp_rename_target(
        &mut self,
        server: ServerKey,
        encoding: PositionEncoding,
        target: Option<RenameTarget>,
    ) {
        let Some(target) = target else {
            self.hint_at_name(t!("lsp-rename-unavailable"));
            return;
        };
        let Some(doc) = self.editor.active() else {
            return;
        };
        let (span, placeholder) = match target {
            RenameTarget::Default => (self.name_span().map(|(start, end)| start..end), None),
            RenameTarget::Range { range, placeholder } => (
                doc.text()
                    .rope()
                    .and_then(|rope| encoding.char_range(rope, range)),
                placeholder,
            ),
        };
        let span = span.filter(|span| !span.is_empty()).map(|span| {
            let text = doc.text_range(span.start, span.end).unwrap_or_default();
            match placeholder.filter(|p| !p.is_empty()).and_then(|p| {
                let at = text.find(&p)?;
                Some((text[..at].chars().count(), p.chars().count()))
            }) {
                Some((skip, len)) => span.start + skip..span.start + skip + len,
                None => span,
            }
        });
        let Some(span) = span.filter(|span| !span.is_empty() && !span_breaks_lines(doc, span))
        else {
            self.hint_at_name(t!("lsp-rename-unavailable"));
            return;
        };
        let (start, id) = (span.start, doc.id);
        let feature = Feature::Highlights {
            span: span.clone(),
            server: server.clone(),
        };
        let requested = self.request_lsp_to(id, server.clone(), feature, move |doc, caps| {
            if !caps.interactive.highlights {
                return None;
            }
            let position = caps.encoding.position(doc.text().rope()?, start)?;
            Some(Request::Interactive(InteractiveRequest::Highlights(
                position,
            )))
        });
        if !requested {
            self.begin_lsp_rename(server, span, Vec::new());
        }
    }

    /// 以服务器返回的文档高亮作为同步编辑的其他出现，开始重命名；查询失败时只编辑名称本身。
    pub(super) fn lsp_rename_highlights(
        &mut self,
        server: ServerKey,
        span: Range<usize>,
        encoding: PositionEncoding,
        ranges: Vec<winc_lsp::Range>,
    ) {
        let Some(rope) = self.editor.active().and_then(|doc| doc.text().rope()) else {
            return;
        };
        let ranges = (ranges.into_iter())
            .filter_map(|range| encoding.char_range(rope, range))
            .collect();
        self.begin_lsp_rename(server, span, ranges);
    }

    /// 选中名称 `span`，在 `linked` 中与名称文字相同的各处放置同步编辑的选区，进入临时编辑。
    fn begin_lsp_rename(
        &mut self,
        server: ServerKey,
        span: Range<usize>,
        mut linked: Vec<Range<usize>>,
    ) {
        let Some(doc) = self.editor.active() else {
            return;
        };
        if doc.readonly_reason().is_some() {
            return;
        }
        let Some(name) = doc.text_range(span.start, span.end) else {
            return;
        };
        let len = span.len();
        // 只保留与名称文字相同、与名称及彼此不相交也不相邻的出现：相邻的两处删空后合成一个光标。
        linked.retain(|r| {
            r.len() == len
                && (r.end < span.start || r.start > span.end)
                && doc.text_range(r.start, r.end).as_deref() == Some(name.as_str())
        });
        linked.sort_by_key(|r| r.start);
        let mut ranges: Vec<Range<usize>> = Vec::with_capacity(linked.len() + 1);
        for range in linked {
            if ranges.last().is_none_or(|last| range.start > last.end) {
                ranges.push(range);
            }
        }
        let mut primary = ranges.partition_point(|r| r.start < span.start);
        ranges.insert(primary, span);
        // 名称长度按编辑的处数推算，只保留多光标实际编辑的范围，其中包含主选区。
        let skip = primary.saturating_sub(MAX_CURSORS - 1);
        ranges.drain(..skip);
        ranges.truncate(MAX_CURSORS);
        primary -= skip;
        let text = doc.text();
        let mut lines: Vec<usize> = ranges.iter().map(|r| text.line_of(r.start)).collect();
        lines.dedup();
        let state = Renaming {
            doc: doc.id,
            server,
            len,
            name,
            starts: ranges.iter().map(|r| r.start).collect(),
            total: text.end_pos(),
            before: doc.selections(),
            committed: false,
            synced: Vec::new(),
            revision: doc.revision,
            marks: RenameMarks {
                ranges,
                primary,
                lines: lines.into(),
            },
        };
        self.close_prompt();
        self.dismiss_lsp_hover();
        self.dismiss_lsp_completion();
        self.dismiss_lsp_signature();
        self.set_focus(Focus::Editor);
        // 临时修改不发给服务器，确认时按服务器已有的文本发出请求：开始前先同步之前的修改。
        self.flush_lsp_document(state.doc);
        let Some(doc) = self.editor.active_mut() else {
            return;
        };
        doc.begin_provisional();
        let selections = state
            .marks
            .ranges
            .iter()
            .map(|r| Selection::new(r.start, r.end));
        doc.set_selections(selections.collect(), primary);
        self.lsp.rename = Some(state);
        self.ensure_caret_visible();
        self.reset_blink();
        self.request_redraw();
    }

    /// 返回文档 `doc` 中正在重命名的符号的各处出现；未在重命名该文档中的符号时返回 `None`。
    pub(crate) fn lsp_rename_marks(&self, doc: &Document) -> Option<&RenameMarks> {
        let state = self.lsp.rename.as_ref()?;
        ((state.doc, state.revision) == (doc.id, doc.revision)).then_some(&state.marks)
    }

    /// 是否正在就地重命名符号，包括已确认、等待服务器应答的期间。
    pub(crate) fn lsp_renaming(&self) -> bool {
        self.lsp.rename.is_some()
    }

    /// 返回重命名是否已确认、正在等待服务器应答；未在重命名时返回 `None`。
    pub(crate) fn lsp_rename_state(&self) -> Option<bool> {
        self.lsp.rename.as_ref().map(|state| state.committed)
    }

    /// 返回正在重命名的文档。
    pub(in crate::app) fn lsp_rename_doc(&self) -> Option<DocumentId> {
        self.lsp.rename.as_ref().map(|state| state.doc)
    }

    /// 核对重命名的状态：临时编辑已结束或文本被其他途径改变时结束重命名，等待应答时请求已不存在
    /// 同样结束；编辑期间文档不再是当前文档、焦点离开编辑区或主选区离开名称时确认，否则使其余
    /// 各处的选区与主选区保持一致。
    ///
    /// 每次按键、按下鼠标和绘制之前调用，耗时与出现的处数成正比。
    pub(in crate::app) fn check_lsp_rename(&mut self) {
        let Some(state) = &self.lsp.rename else {
            return;
        };
        let committed = state.committed;
        let Some(doc) = self
            .editor
            .document(state.doc)
            .filter(|d| d.in_provisional())
        else {
            // 文档已关闭、已从磁盘重新读取，或其他途径的修改已结束临时编辑（见
            // `Document::leave_provisional_for`）：其他途径的修改保留，此处只清除状态。
            self.lsp.rename = None;
            if committed {
                self.cancel_lsp(Lane::Rename);
                self.hint_at_name(t!("lsp-edit-failed"));
            }
            self.request_redraw();
            return;
        };
        // 不经撤销记录的变化（末尾追加磁盘上的新内容、更换语言），或等待中的请求已被取消（服务器
        // 停止）：只撤回重命名自身的修改。
        if doc.revision != state.revision || committed && !self.lsp_rename_requested(state.doc) {
            self.revert_lsp_rename(true);
            if committed {
                self.hint_at_name(t!("lsp-edit-failed"));
            }
            return;
        }
        if committed {
            return;
        }
        let active = self.editor.active().is_some_and(|d| d.id == state.doc);
        let span = state.span();
        let selection = doc.selection;
        if !active
            || self.focus != Focus::Editor
            || selection.from() < span.start
            || selection.to() > span.end
        {
            self.commit_lsp_rename();
            return;
        }
        self.mirror_lsp_rename();
    }

    /// 确认重命名：名称为空或未变时撤回临时修改并结束；否则按原位置发出请求，等待应答期间保留
    /// 临时文本（见 [`App::lsp_rename_response`]）。
    pub(in crate::app) fn commit_lsp_rename(&mut self) {
        if !self.lsp.rename.as_ref().is_some_and(|s| !s.committed) {
            return;
        }
        self.cancel_lsp(Lane::Highlights);
        self.request_redraw();
        let Some(state) = &self.lsp.rename else {
            return;
        };
        let Some(doc) = (self.editor.document(state.doc))
            .filter(|d| d.in_provisional() && d.revision == state.revision)
        else {
            self.revert_lsp_rename(true);
            return;
        };
        let span = state.span();
        let Some(name) = (doc.text_range(span.start, span.end))
            .filter(|name| !name.is_empty() && *name != state.name)
        else {
            self.revert_lsp_rename(false);
            return;
        };
        let start = state.starts[state.marks.primary];
        let (id, server) = (state.doc, state.server.clone());
        let sent = self.request_lsp_to(id, server, Feature::Rename, move |doc, caps| {
            if !caps.interactive.rename {
                return None;
            }
            // 服务器的文本是开始重命名之前的内容，位置按该文本换算。
            let rope = doc.rope_before_provisional()?;
            let position = caps.encoding.position(&rope, start)?;
            Some(Request::Interactive(InteractiveRequest::Rename {
                position,
                name: name.clone(),
            }))
        });
        if !sent {
            self.revert_lsp_rename(false);
            self.hint_at_name(t!("lsp-rename-unavailable"));
            return;
        }
        if let Some(state) = &mut self.lsp.rename {
            state.committed = true;
            state.synced = (self.lsp.sessions.get(&state.server).into_iter())
                .flat_map(|session| &session.documents)
                .filter(|(id, _)| **id != state.doc)
                .map(|(&id, sent)| (id, sent.revision))
                .collect();
            if let Some(doc) = self.editor.document_mut(state.doc) {
                doc.set_selections(vec![doc.selection], 0);
            }
        }
    }

    /// 放弃重命名：文本与全部选区恢复为开始前的状态；已发出的请求一并取消。
    pub(in crate::app) fn cancel_lsp_rename(&mut self) {
        self.revert_lsp_rename(true);
    }

    /// 处理确认后服务器的应答 `edit`：撤回临时修改，把应答中的编辑作为一个撤销单元应用；没有
    /// 编辑（失败、拒绝或超过请求时限）时文本回到原样，并提示无法应用修改。
    pub(super) fn lsp_rename_response(
        &mut self,
        wake: u64,
        doc: DocumentId,
        edit: Option<winc_lsp::WorkspaceEdit>,
    ) {
        if !(self.lsp.rename.as_ref()).is_some_and(|s| s.committed && s.doc == doc) {
            return;
        }
        let intact = self.lsp.rename.as_ref().is_some_and(|state| {
            (self.editor.document(state.doc))
                .is_some_and(|d| d.in_provisional() && d.revision == state.revision)
        });
        let state = self.lsp.rename.as_mut();
        let mut synced = state.map_or_else(Vec::new, |s| std::mem::take(&mut s.synced));
        self.revert_lsp_rename(false);
        synced.extend(self.editor.document(doc).map(|d| (doc, d.revision)));
        match edit.filter(|_| intact) {
            Some(edit) => {
                self.apply_lsp_workspace(wake, edit, workspace::AfterEdit::Rename(synced));
            }
            None => self.hint_at_name(t!("lsp-edit-failed")),
        }
    }

    /// 撤回临时修改并结束重命名，已发出的请求一并取消。`restore` 为真，或文本被其他途径改变过时
    /// 恢复开始前的全部选区；否则主选区换算到原文本中的对应位置。
    fn revert_lsp_rename(&mut self, restore: bool) {
        let Some(state) = self.lsp.rename.take() else {
            return;
        };
        self.cancel_lsp(Lane::Highlights);
        if state.committed {
            self.cancel_lsp(Lane::Rename);
        }
        self.request_redraw();
        let Some(doc) = self.editor.document_mut(state.doc) else {
            return;
        };
        let intact = doc.revision == state.revision && doc.in_provisional();
        let mapped = Selection::new(
            state.original(doc.selection.anchor),
            state.original(doc.selection.head),
        );
        doc.end_provisional();
        match restore || !intact {
            true => doc.set_selections(state.before.0, state.before.1),
            false => doc.set_selections(vec![mapped], 0),
        }
        doc.goal_cell = None;
        if intact {
            self.forget_provisional_changes(state.doc);
        }
    }

    /// 是否仍有文档 `doc` 的重命名请求在等待应答。
    fn lsp_rename_requested(&self, doc: DocumentId) -> bool {
        (self.lsp.sessions.values()).any(|session| {
            session
                .requests
                .get(&Lane::Rename)
                .is_some_and(|p| p.doc == doc)
        })
    }

    /// 把文档 `id` 尚未发给服务器的修改发出。
    fn flush_lsp_document(&mut self, id: DocumentId) {
        let hub = self.lsp_hub();
        let hub = hub.borrow();
        let Some(doc) = self.editor.document_mut(id) else {
            return;
        };
        for (key, session) in &mut self.lsp.sessions {
            if let Some(sent) = session.documents.get_mut(&id)
                && sent.revision != doc.revision
                && let Some(client) = hub.get(key).and_then(|s| s.client.as_ref())
            {
                send_changes(client, doc, sent);
            }
        }
    }

    /// 丢弃文档 `id` 中临时修改及其撤回留下的同步记录：两者相抵，服务器的文本与当前文本相同，
    /// 协议版本号保持不变，服务器按该版本给出的编辑仍然有效。
    fn forget_provisional_changes(&mut self, id: DocumentId) {
        let Some(doc) = self.editor.document_mut(id) else {
            return;
        };
        for session in self.lsp.sessions.values_mut() {
            if let Some(sent) = session.documents.get_mut(&id) {
                doc.drain_lsp_changes(sent.server);
                sent.revision = doc.revision;
            }
        }
    }

    /// 使其余各处的选区与主选区在名称中的相对位置相同。
    fn mirror_lsp_rename(&mut self) {
        let Some(state) = &self.lsp.rename else {
            return;
        };
        let Some(doc) = self.editor.document_mut(state.doc) else {
            return;
        };
        let span = state.span();
        let (anchor, head) = (
            doc.selection.anchor - span.start,
            doc.selection.head - span.start,
        );
        let expected: Vec<Selection> = (state.marks.ranges.iter())
            .map(|r| Selection::new(r.start + anchor, r.start + head))
            .collect();
        let primary = state.marks.primary;
        let (all, index) = doc.selections();
        if index != primary || all != expected {
            doc.set_selections(expected, primary);
        }
    }
}

/// 范围 `span` 是否跨行：名称中不含换行，跨行的范围不就地编辑。
fn span_breaks_lines(doc: &Document, span: &Range<usize>) -> bool {
    doc.text().line_of(span.start) != doc.text().line_of(span.end)
}
