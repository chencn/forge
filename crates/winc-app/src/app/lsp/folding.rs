//! 服务器折叠范围的请求时机：文档打开后和编辑停稳后各请求一次。

use std::time::{Duration, Instant};

use winc_lsp::{InteractiveRequest, InteractiveResponse, Request, Response};

use super::features::{Feature, Lane, Part};
use super::*;

/// 编辑后重新请求折叠范围的等待时间（毫秒，300）。
///
/// 合并连续输入，避免为中间版本请求。
const FOLDING_DELAY: Duration = Duration::from_millis(300);

/// 当前文档的请求计时。
#[derive(Default)]
pub(super) struct Folding {
    /// 最近观察到的文档和版本。
    seen: Option<(DocumentId, u64)>,
    /// 发出请求的时间。
    due: Option<Instant>,
}

impl App {
    /// 当前文档在新版本上停稳后请求折叠范围。
    pub(super) fn lsp_folding_tick(&mut self, now: Instant) -> Option<Instant> {
        let doc = self.editor.active().filter(|doc| doc.wants_lsp_folds())?;
        let key = (doc.id, doc.revision);
        let state = &mut self.lsp.folding;
        if state.seen != Some(key) {
            state.seen = Some(key);
            state.due = Some(now + FOLDING_DELAY);
        }
        let due = state.due?;
        if now < due {
            return Some(due);
        }
        state.due = None;
        state.seen = None;
        // 新的请求取消其他文档尚未应答的请求，这些文档再次显示时重新请求。
        let cancelled: Vec<DocumentId> = (self.lsp.sessions.values())
            .filter_map(|session| session.requests.get(&Lane::Folding))
            .map(|request| request.doc)
            .filter(|&id| id != key.0)
            .collect();
        for id in cancelled {
            if let Some(doc) = self.editor.document_mut(id) {
                doc.reset_lsp_folds_asked();
            }
        }
        if self.request_lsp(Feature::Folding, |_, caps| {
            (caps.interactive.folding).then_some(Request::Interactive(InteractiveRequest::Folding))
        }) && let Some(doc) = self.editor.active_mut()
        {
            doc.mark_lsp_folds_asked();
        }
        None
    }

    /// 接收服务器 `part` 对文档 `id` 在版本 `revision` 上的折叠范围，版本已变时丢弃。当前版本的请求失败时丢弃
    /// 该服务器此前的应答。
    pub(super) fn lsp_folding_result(&mut self, id: DocumentId, revision: u64, part: Part) {
        let Some(doc) = self.editor.document_mut(id) else {
            return;
        };
        let Ok(Response::Interactive(InteractiveResponse::Folding(ranges))) = part.result else {
            if doc.revision == revision {
                doc.drop_lsp_folds(part.wake);
            }
            return;
        };
        if doc.set_lsp_folds(part.wake, revision, &ranges) {
            self.request_redraw();
        }
    }
}
