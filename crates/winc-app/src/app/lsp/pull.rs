//! 拉取诊断（`textDocument/diagnostic`）：向声明了 `diagnosticProvider` 的服务器请求文档的诊断。
//! 完整的结果替换该服务器此前拉取的诊断，与它发布的诊断分开保存：有的服务器两种方式同时使用。
//!
//! 文档向服务器打开后随即请求，编辑后等待输入停顿（与内联提示相同的 [`EDIT_DELAY`]）再请求。
//! 服务器要求刷新时重新请求它的全部文档，可见的文档在前。服务器声明诊断依赖其他文件时，一个文档
//! 保存后重新请求它的其他文档。每次请求带上该文档上一次完整结果的标识，结果未变时保留现有的诊断。

use std::time::Instant;

use winc_lsp::{
    DiagnosticQuery, DiagnosticReport, Diagnostics, InteractiveRequest, InteractiveResponse,
    Request, Response, SERVER_CANCELLED,
};

use super::features::{Feature, Pending};
use super::inlays::EDIT_DELAY;
use super::*;

/// 一个文档在一台服务器上的拉取状态。
struct Pulled {
    /// 服务器此次运行的唤醒标识。
    server: u64,
    /// 最近一次发出请求时的文档版本。需要不论版本重新请求时为 `None`。
    asked: Option<u64>,
    /// 最近观察到的文档版本，变化时重新等待输入停顿。
    seen: u64,
    /// 服务器取消请求并要求重新发出后，是否已为当前版本重新发出过一次。
    retried: bool,
}

/// 各文档的拉取状态和下一次发出请求的时间。结果标识与诊断一起保存在文档中。
#[derive(Default)]
pub(super) struct PullState {
    /// 与支持拉取诊断的服务器关联的文档，每台服务器一项。
    docs: HashMap<DocumentId, Vec<Pulled>>,
    /// 下一次发出请求的时间，没有待发的请求时为 `None`。
    due: Option<Instant>,
}

impl PullState {
    /// 文档 `id`（版本 `revision`）已向服务器 `server` 打开：尽快请求。
    pub(super) fn opened(&mut self, server: u64, id: DocumentId, revision: u64) {
        let list = self.docs.entry(id).or_default();
        list.retain(|pulled| pulled.server != server);
        list.push(Pulled {
            server,
            asked: None,
            seen: revision,
            retried: false,
        });
        self.soon(Instant::now());
    }

    /// 返回文档 `id` 在服务器 `server` 上的拉取状态。
    fn get_mut(&mut self, id: DocumentId, server: u64) -> Option<&mut Pulled> {
        let list = self.docs.get_mut(&id)?;
        list.iter_mut().find(|pulled| pulled.server == server)
    }

    /// 不论文档版本，在不晚于 `at` 时重新请求文档 `id` 在服务器 `server` 上的诊断。
    fn again(&mut self, server: u64, id: DocumentId, at: Instant) {
        if let Some(pulled) = self.get_mut(id, server) {
            pulled.asked = None;
            self.soon(at);
        }
    }

    /// 把下一次发出请求的时间提前到不晚于 `at`。
    fn soon(&mut self, at: Instant) {
        self.due = Some(self.due.map_or(at, |due| due.min(at)));
    }
}

impl App {
    /// 文档编辑后重新等待输入停顿，到时向各服务器请求版本已变或要求重新请求的文档，可见的
    /// 文档在前。返回下一次需要检查的时间。没有与支持拉取诊断的服务器关联的文档时不做任何事。
    pub(super) fn lsp_pull_tick(&mut self, now: Instant) -> Option<Instant> {
        let state = &mut self.lsp.pull;
        if state.docs.is_empty() {
            return None;
        }
        for doc in &self.editor.documents {
            let Some(list) = state.docs.get_mut(&doc.id) else {
                continue;
            };
            for pulled in list.iter_mut().filter(|pulled| pulled.seen != doc.revision) {
                pulled.seen = doc.revision;
                pulled.retried = false;
                state.due = Some(now + EDIT_DELAY);
            }
        }
        let due = state.due?;
        if now < due {
            return Some(due);
        }
        state.due = None;
        let visible: Vec<_> = (self.editor.panes.others.iter())
            .filter_map(|pane| pane.active)
            .chain(self.editor.active().map(|doc| doc.id))
            .collect();
        let mut wanted = Vec::new();
        for doc in &self.editor.documents {
            let Some(list) = state.docs.get(&doc.id) else {
                continue;
            };
            let stale = list.iter().filter(|p| p.asked != Some(doc.revision));
            wanted.extend(stale.map(|p| (doc.id, p.server)));
        }
        wanted.sort_by_key(|(id, ..)| !visible.contains(id));
        for (id, server) in wanted {
            self.pull_lsp_diagnostics(id, server);
        }
        None
    }

    /// 向服务器（此次运行的唤醒标识为 `server`）请求文档 `id` 的诊断，带上现有结果的标识。同一
    /// 文档在该服务器上尚未应答的请求先取消。
    fn pull_lsp_diagnostics(&mut self, id: DocumentId, server: u64) {
        let hub = self.lsp_hub();
        let Some(key) = hub.borrow().find(server).map(|(key, _)| key.clone()) else {
            return;
        };
        if let Some(session) = self.lsp.sessions.get_mut(&key) {
            let old: Vec<_> = (session.requests)
                .extract_if(|_, p| p.doc == id && matches!(p.feature, Feature::PullDiagnostics))
                .collect();
            for (_, pending) in old {
                hub.borrow_mut().cancel(&key, pending.id);
            }
        }
        let Some(doc) = self.editor.document(id) else {
            return;
        };
        let revision = doc.revision;
        let previous = doc.pulled_result_id(server).map(str::to_owned);
        let sent = self.request_lsp_to(id, key, Feature::PullDiagnostics, move |_, caps| {
            let options = caps.interactive.diagnostic.as_ref()?;
            let query = DiagnosticQuery {
                identifier: options.identifier.clone(),
                previous: previous.clone(),
            };
            Some(Request::Interactive(InteractiveRequest::Diagnostics(query)))
        });
        if sent && let Some(pulled) = self.lsp.pull.get_mut(id, server) {
            pulled.asked = Some(revision);
        }
    }

    /// 处理服务器 `key`（此次运行的唤醒标识为 `wake`）对拉取请求 `pending` 的应答。
    ///
    /// 完整结果在文档版本未变时替换该服务器拉取的诊断。结果未变时只记下新的标识。服务器以
    /// `ServerCancelled` 取消并要求重新发出时，等待输入停顿后重新请求一次。其他错误与其他请求的
    /// 失败相同，不作处理。
    pub(super) fn lsp_pulled(
        &mut self,
        key: &ServerKey,
        wake: u64,
        pending: &Pending,
        result: Result<Response, RequestError>,
    ) {
        let report = match result {
            Ok(Response::Interactive(InteractiveResponse::Diagnostics(report))) => report,
            Err(RequestError::Server(error))
                if error.code == SERVER_CANCELLED && error.retrigger =>
            {
                let state = &mut self.lsp.pull;
                if let Some(pulled) = state.get_mut(pending.doc, wake)
                    && !std::mem::replace(&mut pulled.retried, true)
                {
                    pulled.asked = None;
                    state.soon(Instant::now() + EDIT_DELAY);
                }
                return;
            }
            _ => return,
        };
        match report {
            DiagnosticReport::Unchanged { result_id } => {
                if let Some(doc) = self.editor.document_mut(pending.doc) {
                    doc.keep_pulled_diagnostics(wake, Some(result_id));
                }
            }
            DiagnosticReport::Full { result_id, items } => {
                if !self.store_pulled(key, wake, pending, (result_id, items)) {
                    return;
                }
            }
        }
        if let Some(pulled) = self.lsp.pull.get_mut(pending.doc, wake) {
            pulled.retried = false;
        }
    }

    /// 以完整结果替换服务器 `key` 在请求 `pending` 的文档中拉取的诊断。文档已修改、已解除关联或
    /// 已改由服务器的另一次运行跟踪时丢弃结果，返回 `false`。
    fn store_pulled(
        &mut self,
        key: &ServerKey,
        wake: u64,
        pending: &Pending,
        (result_id, items): (Option<String>, Vec<winc_lsp::Diagnostic>),
    ) -> bool {
        let Some(sent) = (self.lsp.sessions.get_mut(key))
            .and_then(|session| session.documents.get_mut(&pending.doc))
            .filter(|sent| sent.server == wake && sent.revision == pending.revision)
        else {
            return false;
        };
        let Some(doc) = self.editor.document_mut(pending.doc) else {
            return false;
        };
        let found = counts(&items);
        if !doc.set_pulled_diagnostics(wake, sent.revision, result_id, items) {
            return false;
        }
        sent.pulled = found;
        // 问题列表按缓存中的地址找到打开的文档：只拉取、不发布的服务器在此登记地址，已发布的缓存
        // 不改动。
        let uri = sent.uri.clone();
        self.lsp.bump_diagnostics();
        let hub = self.lsp_hub();
        let mut hub = hub.borrow_mut();
        if let Some(server) = hub.get_mut(key) {
            (server.diagnostics.entry(uri.clone())).or_insert_with(|| Diagnostics {
                uri,
                version: None,
                items: Vec::new(),
            });
            hub.bump_diagnostics();
        }
        drop(hub);
        self.refresh_lsp_actions(pending.doc);
        self.request_redraw();
        true
    }

    /// 服务器 `key` 要求重新请求诊断（`workspace/diagnostic/refresh`）：尽快重新请求它的全部
    /// 文档。
    pub(super) fn refresh_lsp_pulls(&mut self, key: &ServerKey) {
        let lsp = &mut self.lsp;
        let Some(session) = lsp.sessions.get(key) else {
            return;
        };
        let now = Instant::now();
        for (&id, sent) in &session.documents {
            lsp.pull.again(sent.server, id, now);
        }
    }

    /// 文档 `id` 已保存：声明诊断依赖其他文件的服务器尽快重新请求它的其他文档。
    pub(super) fn lsp_pull_after_save(&mut self, id: DocumentId) {
        if self.lsp.pull.docs.is_empty() {
            return;
        }
        let mut others = Vec::new();
        {
            let hub = self.link.shared.lsp.borrow();
            for key in self.lsp.keys(id) {
                let inter_file = (hub.get(key).and_then(|server| server.caps.as_ref()))
                    .and_then(|caps| caps.interactive.diagnostic.as_ref())
                    .is_some_and(|options| options.inter_file);
                let Some(session) = self.lsp.sessions.get(key).filter(|_| inter_file) else {
                    continue;
                };
                let docs = session.documents.iter().filter(|(other, _)| **other != id);
                others.extend(docs.map(|(&other, sent)| (sent.server, other)));
            }
        }
        let now = Instant::now();
        for (server, other) in others {
            self.lsp.pull.again(server, other, now);
        }
    }

    /// 文档 `id` 已解除与某些服务器的关联或已关闭：丢弃不再关联的服务器上的拉取状态和结果标识。
    pub(super) fn forget_lsp_pulls(&mut self, id: DocumentId) {
        let Some(list) = self.lsp.pull.docs.get_mut(&id) else {
            return;
        };
        let doc = self.editor.document(id);
        list.retain(|pulled| doc.is_some_and(|doc| doc.lsp_attached_to(pulled.server)));
        if list.is_empty() {
            self.lsp.pull.docs.remove(&id);
        }
    }
}
