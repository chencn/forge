//! 内联提示的请求：按当前文档的可见范围向各支持的服务器请求，结果放入文档，随编辑移动。
//!
//! 请求的范围在可见行之外上下各多取一屏，小幅滚动无需重新请求。编辑后等待输入停顿再请求，
//! 其间已有的提示随文字移动；服务器要求刷新（`workspace/inlayHint/refresh`）时重新请求。

use std::ops::Range;
use std::time::{Duration, Instant};

use winc_core::Lines;
use winc_editor::Inlay;
use winc_lsp::{InlayHint, InteractiveRequest, InteractiveResponse, Position, Request, Response};

use super::features::{Failures, Feature, Lane, Part};
use super::*;
use crate::app::Hover;
use crate::app::hits::InlaySpot;

/// 编辑后等待请求的时长（毫秒，300）。
///
/// 提示由服务器分析整个文件得出，比补全耗时；连续键入时不逐键请求，停顿后再更新。
pub(super) const EDIT_DELAY: Duration = Duration::from_millis(300);

/// 滚动出已请求的范围后等待请求的时长（毫秒，70）。
///
/// 与可见范围的语义标记相同：滚动期间合并范围变化，停下后很快补上新出现的行。
const SCROLL_DELAY: Duration = Duration::from_millis(70);

/// 内联提示的请求状态。
#[derive(Default)]
pub(super) struct InlayState {
    /// 各文档最近一次请求时的版本号与行范围（从 0 起，末端不含）。
    asked: HashMap<DocumentId, (u64, Range<usize>)>,
    /// 下一次请求的时间；没有待发的请求时为 `None`。
    due: Option<Instant>,
    /// 最近一次失败的请求。
    failures: Failures,
    /// 最近一次获取详情的提示及当时的文档版本和提示变化计数。
    resolving: Option<(InlaySpot, u64, u64)>,
}

impl InlayState {
    /// 作废文档 `id` 的请求记录和失败次数，下一次检查时重新请求。
    pub(super) fn forget(&mut self, id: DocumentId) {
        self.asked.remove(&id);
        self.failures.forget(id);
    }
}

impl App {
    /// 内联提示是否开启（`lsp.inlayHints`，默认开启）。
    pub(crate) fn lsp_inlays_enabled(&self) -> bool {
        self.config.lsp_inlay_hints != Some(false)
    }

    /// 编辑或滚动后安排请求当前文档的内联提示，到时发出；返回下一次需要检查的时间。
    pub(super) fn lsp_inlay_tick(&mut self, now: Instant) -> Option<Instant> {
        let doc = self.editor.active()?;
        let id = doc.id;
        let rows = self.visible_lines();
        let first = doc.line_of_row(doc.scroll_line.max(0.0).floor() as usize);
        let last = doc.line_of_row(doc.scroll_line.max(0.0) as usize + rows);
        let count = doc.text().line_count();
        let visible = first..(last + 1).min(count);
        let wanted = first.saturating_sub(rows)..(last + 1 + rows).min(count);
        let state = &mut self.lsp.inlays;
        let fresh = match state.asked.get(&id) {
            Some((revision, lines)) if *revision == doc.revision => {
                lines.start <= visible.start && visible.end <= lines.end
            }
            _ => false,
        };
        if fresh {
            state.due = None;
            return None;
        }
        let edited = state
            .asked
            .get(&id)
            .is_some_and(|(r, _)| *r != doc.revision);
        let delay = if edited { EDIT_DELAY } else { SCROLL_DELAY };
        let due = *state.due.get_or_insert(now + delay);
        let due = (state.failures.until(id, doc.revision)).map_or(due, |until| until.max(due));
        if now < due {
            return Some(due);
        }
        state.due = None;
        // 新请求取消其他文档尚未应答的请求，该文档再次显示时重新请求。
        for session in self.lsp.sessions.values() {
            if let Some(pending) = session.requests.get(&Lane::InlayHints) {
                state.asked.remove(&pending.doc);
            }
        }
        state.asked.insert(id, (doc.revision, wanted.clone()));
        let lines = wanted.clone();
        self.request_lsp(Feature::InlayHints(wanted), move |doc, caps| {
            caps.interactive.inlay_hints?;
            let rope = doc.text().rope()?;
            let end = rope.line_to_char(lines.end.min(rope.len_lines()));
            let range = winc_lsp::Range {
                start: Position {
                    line: lines.start,
                    character: 0,
                },
                end: caps.encoding.position(rope, end)?,
            };
            Some(Request::Interactive(InteractiveRequest::InlayHints(range)))
        });
        None
    }

    /// 放入各服务器对第 `lines` 行范围的提示：服务器出错时保留它原有的提示。
    pub(super) fn lsp_inlays_result(&mut self, pending: &features::Pending, parts: Vec<Part>) {
        let lines = match &pending.feature {
            Feature::InlayHints(lines) => lines.clone(),
            _ => return,
        };
        let Some(doc) = self.editor.document_mut(pending.doc) else {
            return;
        };
        let state = &mut self.lsp.inlays;
        if parts.iter().any(|part| features::retryable(&part.result))
            && doc.revision == pending.revision
            && state.failures.retry(pending)
        {
            state.asked.remove(&pending.doc);
        }
        for part in parts {
            let Ok(Response::Interactive(InteractiveResponse::InlayHints(hints))) = part.result
            else {
                continue;
            };
            let Some(rope) = doc.text().rope() else {
                return;
            };
            let place = |hint: InlayHint| {
                let at = part.encoding.offset(rope, hint.position)?;
                Some(Inlay::new(at, hint, part.wake))
            };
            let inlays = hints.into_iter().filter_map(place).collect();
            doc.set_inlays(part.wake, pending.revision, lines.clone(), inlays);
        }
        self.request_redraw();
    }

    /// 服务器要求重新请求内联提示：作废其文档的请求记录，下一次检查时重新请求。
    pub(super) fn refresh_lsp_inlays(&mut self, docs: &[DocumentId]) {
        for &id in docs {
            self.lsp.inlays.forget(id);
        }
        self.request_redraw();
    }

    /// 文档不再与服务器关联：丢弃其请求记录。
    pub(super) fn forget_lsp_inlays(&mut self, id: DocumentId) {
        self.lsp.inlays.forget(id);
    }

    /// 开关内联提示后更新各文档：关闭时清除全部提示，开启时重新请求。
    pub(in crate::app) fn lsp_inlays_changed(&mut self) {
        self.cancel_lsp(Lane::InlayHints);
        self.lsp.inlays = InlayState::default();
        if !self.lsp_inlays_enabled() {
            for doc in &mut self.editor.documents {
                doc.clear_inlays(None);
            }
        }
        self.relayout();
        self.request_redraw();
    }

    /// 返回本帧绘制的、窗口坐标 (`x`, `y`)（逻辑像素）处的内联提示的命中范围。
    pub(in crate::app) fn inlay_hit(&self, x: f32, y: f32) -> Option<&crate::app::hits::InlayHit> {
        self.hits.inlays.iter().find(|hit| hit.rect.contains(x, y))
    }

    /// 返回窗口坐标 (`x`, `y`)（逻辑像素）处的内联提示及其中的一部分。
    fn inlay_at(&self, x: f32, y: f32) -> Option<(InlaySpot, &Inlay)> {
        let spot = self.inlay_hit(x, y)?.spot;
        let doc = self.editor.document(spot.doc)?;
        let (inlay, _) = doc.inlays(spot.line..spot.line + 1).nth(spot.nth)?;
        Some((spot, inlay))
    }

    /// 点击内联提示：`⌘`（其他平台为 `Ctrl`）单击 `jump` 转到这一部分所指的位置，双击把提示的
    /// 修改写进代码。返回点击是否落在提示上并已处理；其他点击照常放置光标。
    pub(in crate::app) fn click_lsp_inlay(
        &mut self,
        (x, y): (f32, f32),
        jump: bool,
        count: u8,
    ) -> bool {
        let Some((spot, inlay)) = self.inlay_at(x, y) else {
            return false;
        };
        let part = inlay.hint.label.get(spot.part);
        if jump {
            let Some((location, name)) =
                part.and_then(|p| Some((p.location.clone()?, p.value.clone())))
            else {
                return false;
            };
            let Some(encoding) = self.inlay_encoding(inlay.server) else {
                return true;
            };
            if let Some(place) =
                self.lsp_place(location, self.lsp_source(inlay.server), encoding, &name)
            {
                self.open_place(&place, &name);
            }
            return true;
        }
        if count != 2 || inlay.hint.text_edits.is_empty() {
            return false;
        }
        let (edits, revision, server) =
            (inlay.hint.text_edits.clone(), inlay.revision, inlay.server);
        let Some(encoding) = self.inlay_encoding(server) else {
            return true;
        };
        let Some(doc) = (self.editor.document_mut(spot.doc))
            .filter(|doc| doc.revision == revision && doc.readonly_reason().is_none())
        else {
            return true;
        };
        let Some(rope) = doc.text().rope().cloned() else {
            return true;
        };
        let Some(changes) = super::edits::changes(&rope, encoding, doc.line_ending, edits) else {
            self.hint_at_name(t!("lsp-edit-failed"));
            return true;
        };
        let after = winc_core::edit::shift_selection(doc.selection, &changes);
        let kind = winc_core::EditKind::Other;
        doc.apply(winc_core::Transaction::new(
            changes,
            doc.selection,
            after,
            kind,
        ));
        self.relayout();
        self.request_redraw();
        true
    }

    /// 鼠标在窗口坐标 (`x`, `y`) 处停稳时，停在内联提示上则显示其说明，说明需要向服务器获取时
    /// 先请求。返回是否停在提示上：停在提示上时不查询其后名字的说明。
    pub(super) fn lsp_inlay_tip(&mut self, x: f32, y: f32) -> bool {
        let Some((spot, inlay)) = self.inlay_at(x, y) else {
            return false;
        };
        let part = inlay.hint.label.get(spot.part);
        let tooltip = part
            .and_then(|p| p.tooltip.clone())
            .or(inlay.hint.tooltip.clone());
        let (at, server, hint) = (inlay.at, inlay.server, inlay.hint.clone());
        if let Some(tooltip) = tooltip {
            self.show_inlay_tip(server, at, &tooltip);
            return true;
        }
        let Some(doc) = self.editor.document(spot.doc) else {
            return true;
        };
        let asked = (spot, doc.revision, doc.inlay_epoch());
        if inlay.revision != doc.revision
            || !hint.resolvable()
            || self.lsp.inlays.resolving == Some(asked)
        {
            return true;
        }
        let key = self
            .lsp_hub()
            .borrow()
            .find(server)
            .map(|(key, _)| key.clone());
        let Some(key) = key else {
            return true;
        };
        self.lsp.inlays.resolving = Some(asked);
        self.request_lsp_to(
            spot.doc,
            key,
            Feature::ResolveInlay(spot),
            move |_, caps| {
                let resolve = caps.interactive.inlay_hints == Some(true);
                let hint = Box::new(hint.clone());
                resolve.then_some(Request::Interactive(InteractiveRequest::ResolveInlay(hint)))
            },
        );
        true
    }

    /// 放入服务器补充了详情的提示；鼠标仍停在该提示上时显示其说明。
    pub(super) fn lsp_inlay_resolved(&mut self, spot: InlaySpot, hint: InlayHint) {
        let Some(doc) = self.editor.document_mut(spot.doc) else {
            return;
        };
        if self.lsp.inlays.resolving == Some((spot, doc.revision, doc.inlay_epoch()))
            && doc.resolve_inlay(spot.line, spot.nth, hint)
            && self.pointer.hover == Hover::Inlay(spot)
        {
            let (x, y) = self.mouse();
            self.lsp_inlay_tip(x, y);
        }
    }

    /// 返回服务器（此次运行的唤醒标识为 `server`）协商的位置编码；服务器已退出时为 `None`。
    fn inlay_encoding(&self, server: u64) -> Option<winc_lsp::PositionEncoding> {
        let hub = self.link.shared.lsp.borrow();
        let (_, running) = hub.find(server)?;
        running.caps.as_ref().map(|caps| caps.encoding)
    }
}
