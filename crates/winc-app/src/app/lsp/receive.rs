//! 处理交给本窗口的服务器事件：采用诊断、进度、日志、编辑请求和各功能的应答。

use super::features::Feature;
use super::*;

impl App {
    /// 处理交给本窗口的服务器事件。文档只采用与当前版本相符的诊断。
    pub(crate) fn receive_lsp(&mut self) {
        let hub = self.lsp_hub();
        let mail = hub.borrow_mut().take(self.lsp_owner());
        if mail.is_empty() {
            return;
        }
        let mut redraw = false;
        let mut responses = Vec::new();
        let mut edits = Vec::new();
        let mut shows = Vec::new();
        let mut detached = Vec::new();
        let mut failed = Vec::new();
        let mut notices = Vec::new();
        let mut exited = false;
        let visible: Vec<_> = self
            .editor
            .panes
            .others
            .iter()
            .filter_map(|pane| pane.active)
            .chain(self.editor.active().map(|doc| doc.id))
            .collect();
        let active = self.editor.active().map(|doc| doc.id);
        for delivery in mail {
            match delivery {
                Delivery::Changed(key) => {
                    let resolved = self.resolve_waiting_lsp_origins(&key);
                    redraw |= resolved || active.is_some_and(|id| self.lsp.uses(id, &key));
                    if resolved {
                        self.sync_lsp_documents();
                    }
                    self.workspace_symbols_server_changed(&key);
                }
                Delivery::Detached { key, restart } => {
                    exited = true;
                    redraw |= active.is_some_and(|id| self.lsp.uses(id, &key));
                    self.workspace_symbols_detached(&key);
                    self.lsp.server_stopped(&key, restart);
                    if let Some(server) = hub.borrow().get(&key)
                        && server.failed_start.is_some()
                    {
                        failed.push((key.clone(), server.wake));
                    }
                    let Some(session) = self.lsp.sessions.remove(&key) else {
                        continue;
                    };
                    // 合并的请求与格式化/修复任务不再等待此服务器的应答。
                    let gathered = session.requests.into_values().filter(|p| {
                        p.group.is_some() || matches!(p.feature, Feature::FormatTask { .. })
                    });
                    for pending in gathered {
                        responses.push((key.clone(), 0, pending, Err(RequestError::Closed)));
                    }
                    for (id, sent) in session.documents {
                        redraw |= visible.contains(&id);
                        detached.push(id);
                        if let Some(doc) = self.editor.document_mut(id) {
                            doc.detach_lsp(sent.server);
                        }
                    }
                }
                Delivery::Diagnostics(key, diagnostics) => {
                    let session = self.lsp.sessions.entry(key.clone()).or_default();
                    let (id, keep) = take_diagnostics(session, &mut self.editor, &diagnostics);
                    if let Some(id) = id {
                        self.refresh_lsp_actions(id);
                        self.lsp.bump_diagnostics();
                        redraw = true;
                    }
                    if keep {
                        let mut hub = hub.borrow_mut();
                        if let Some(server) = hub.get_mut(&key) {
                            server
                                .diagnostics
                                .insert(diagnostics.uri.clone(), diagnostics);
                            hub.bump_diagnostics();
                            redraw = true;
                        }
                    }
                }
                Delivery::InactiveRegions(key, id, regions) => {
                    if let Some(session) = self.lsp.sessions.get_mut(&key)
                        && let Some(sent) = session.documents.get_mut(&id)
                        && sent.uri == regions.uri
                        && !sent.version_stale(regions.version)
                        && !regressed(sent.inactive_version, regions.version)
                        && let Some(doc) = self.editor.document_mut(id)
                        && doc.set_inactive_regions(sent.server, sent.revision, regions.regions)
                    {
                        sent.inactive_version = regions.version.or(sent.inactive_version);
                        redraw |= visible.contains(&id);
                    }
                }
                Delivery::Response {
                    key,
                    wake,
                    id,
                    uri,
                    revision,
                    result,
                } => {
                    if self.lsp.workspace_symbols.owns(wake, id) {
                        self.workspace_symbols_answered(wake, id, result);
                        continue;
                    }
                    let Some(session) = self.lsp.sessions.get_mut(&key) else {
                        continue;
                    };
                    let lane = (session.requests.iter())
                        .find_map(|(&lane, pending)| (pending.id == id).then_some(lane));
                    let Some(pending) = lane.and_then(|lane| session.requests.remove(&lane)) else {
                        continue;
                    };
                    let live = hub.borrow().get(&key).is_some_and(Server::live)
                        && (session.documents.get(&pending.doc)).is_some_and(|s| s.uri == uri);
                    let current = live && revision == pending.revision;
                    // 合并的请求中失效的一份按失败计入，其余份仍可合并；格式化/修复期间文档被编辑时
                    // 仍交回任务收尾，由 `apply_formatted` 识别版本已变并提示或继续保存。
                    let result = if current
                        || (live && matches!(pending.feature, Feature::FormatTask { .. }))
                    {
                        result
                    } else if pending.group.is_some()
                        || matches!(pending.feature, Feature::FormatTask { .. })
                    {
                        Err(RequestError::Closed)
                    } else {
                        continue;
                    };
                    responses.push((key, wake, pending, result));
                }
                Delivery::ApplyEdit { wake, ticket, edit } => edits.push((wake, ticket, edit)),
                Delivery::ShowDocument { wake, id, request } => shows.push((wake, id, request)),
                Delivery::SemanticRefresh(key) => {
                    let docs: Vec<_> = (self.lsp.sessions.get(&key))
                        .map(|session| session.documents.keys().copied().collect())
                        .unwrap_or_default();
                    self.refresh_semantic(&docs);
                }
                Delivery::InlayRefresh(key) => {
                    let docs: Vec<_> = (self.lsp.sessions.get(&key))
                        .map(|session| session.documents.keys().copied().collect())
                        .unwrap_or_default();
                    self.refresh_lsp_inlays(&docs);
                }
                Delivery::DiagnosticRefresh(key) => self.refresh_lsp_pulls(&key),
                Delivery::Failed(wake) => notices.push(wake),
            }
        }
        if !detached.is_empty() || exited {
            self.lsp.bump_diagnostics();
            redraw = true;
        }
        for id in detached {
            self.forget_lsp_features(id);
        }
        for (key, wake) in failed {
            let notice = notices
                .iter()
                .position(|&w| w == wake)
                .map(|i| notices.swap_remove(i));
            self.fall_back_lsp(&key, notice);
        }
        for wake in notices {
            self.lsp_failure(wake, None);
        }
        if exited {
            self.close_lsp_problems();
        }
        // 服务器发起的编辑先于同步处理：尚未发送的修改说明编辑依据的是旧文本，据此拒绝。
        for (wake, ticket, edit) in edits {
            self.apply_lsp_workspace(wake, edit, workspace::AfterEdit::Reply(ticket));
        }
        self.sync_lsp_documents();
        for (key, wake, pending, result) in responses {
            self.lsp_answered(key, wake, pending, result);
        }
        for (wake, id, request) in shows {
            self.lsp_show_document(wake, id, request);
        }
        if redraw {
            self.request_redraw();
        }
    }
}

/// 同一类通知的版本是否早于最近采用的版本。未带版本的通知不参与比较。
fn regressed(last: Option<i32>, version: Option<i32>) -> bool {
    matches!((last, version), (Some(last), Some(v)) if v < last)
}

/// 采用未早于已接受诊断版本的诊断，返回诊断已更新的已打开文档，以及诊断是否应进入问题缓存。
///
/// 乱序到达的旧诊断版本，或文档在已发送版本之后已经修改的诊断整条忽略。部分接收 `didChange` 的
/// 服务器（如开启 `updateOnInsert` 的 `bacon-ls`）在 `publishDiagnostics` 中仍使用自身维护的单调
/// 计数，因此不要求与客户端文档版本号相等。
pub(super) fn take_diagnostics(
    session: &mut Session,
    editor: &mut winc_editor::Editor,
    diagnostics: &Diagnostics,
) -> (Option<DocumentId>, bool) {
    let Some((&id, sent)) = (session.documents.iter_mut()).find(|(_, s)| s.uri == diagnostics.uri)
    else {
        return (None, true);
    };
    if regressed(sent.diagnostic_version, diagnostics.version) {
        return (None, false);
    }
    let Some(doc) = editor.document_mut(id) else {
        return (None, true);
    };
    if !doc.set_lsp_diagnostics(sent.server, sent.revision, diagnostics.items.clone()) {
        return (None, false);
    }
    if let Some(version) = diagnostics.version {
        sent.diagnostic_version = Some(version);
    }
    sent.counts = counts(&diagnostics.items);
    (Some(id), true)
}
