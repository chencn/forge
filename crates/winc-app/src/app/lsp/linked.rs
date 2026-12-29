//! 联动编辑范围：光标停稳在词中时向服务器查询成对的标签名等范围，交给文档同步修改。

use std::time::{Duration, Instant};

use winc_core::Selection;
use winc_lsp::{InteractiveRequest, LinkedRanges, PositionEncoding, Request};

use super::features::{Feature, Lane};
use super::*;

/// 光标停留后查询联动范围的时长（毫秒，250）。
///
/// 与代码操作的查询一致：连续输入和移动光标时不逐次请求。
const LINKED_DELAY: Duration = Duration::from_millis(250);

/// 联动范围查询所依据的文档及光标。
#[derive(Clone, Copy, PartialEq, Eq)]
struct Anchor {
    /// 当前文档。
    doc: DocumentId,
    /// 文档的版本。
    revision: u64,
    /// 查询时的光标。
    selection: Selection,
}

/// 联动范围查询的依据和到期时间。
#[derive(Default)]
pub(super) struct Linked {
    /// 当前查询的依据。
    anchor: Option<Anchor>,
    /// 停留足够久之后查询的时间。
    due: Option<Instant>,
}

impl App {
    /// 光标或文本变化后取消旧查询，停稳时请求光标处的联动范围。
    pub(super) fn lsp_linked_tick(&mut self, now: Instant) -> Option<Instant> {
        let anchor = self.linked_anchor();
        if anchor != self.lsp.linked.anchor {
            self.cancel_lsp(Lane::Linked);
            self.lsp.linked.anchor = anchor;
            self.lsp.linked.due = anchor
                .filter(|_| self.caret_in_word())
                .map(|_| now + LINKED_DELAY);
        }
        let due = self.lsp.linked.due?;
        if now < due {
            return Some(due);
        }
        self.lsp.linked.due = None;
        self.request_linked();
        None
    }

    /// 返回编辑器中只有一个光标时的查询依据。
    fn linked_anchor(&self) -> Option<Anchor> {
        let doc = self.editor.active()?;
        (self.focus == crate::app::Focus::Editor
            && doc.readonly_reason().is_none()
            && doc.selection.is_empty()
            && !doc.has_cursors())
        .then_some(Anchor {
            doc: doc.id,
            revision: doc.revision,
            selection: doc.selection,
        })
    }

    /// 光标前或后是否紧邻词字符。
    fn caret_in_word(&self) -> bool {
        let Some(doc) = self.editor.active() else {
            return false;
        };
        let caret = doc.selection.head;
        let word = |from: usize, to: usize| {
            doc.text_range(from, to)
                .and_then(|text| text.chars().next())
                .is_some_and(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | ':' | '$'))
        };
        word(caret, caret + 1) || caret > 0 && word(caret - 1, caret)
    }

    /// 向服务器查询光标处的联动范围，文档已有包含光标的有效范围时不重复查询。
    fn request_linked(&mut self) {
        let Some(doc) = self.editor.active() else {
            return;
        };
        let caret = doc.selection.head;
        if doc
            .linked_ranges()
            .iter()
            .any(|r| r.start <= caret && caret <= r.end)
        {
            return;
        }
        self.request_lsp(Feature::LinkedEditing, |doc, caps| {
            caps.interactive.linked_editing.then_some(())?;
            let position = caps
                .encoding
                .position(doc.text().rope()?, doc.selection.head)?;
            Some(Request::Interactive(InteractiveRequest::LinkedEditing(
                position,
            )))
        });
    }

    /// 把服务器给出的联动范围交给当前文档，范围无法换算或没有范围时清除文档中已有的范围。
    pub(super) fn lsp_linked_result(&mut self, encoding: PositionEncoding, linked: LinkedRanges) {
        let Some(doc) = self.editor.active_mut() else {
            return;
        };
        let ranges: Option<Vec<_>> = doc.text().rope().and_then(|rope| {
            (linked.ranges.iter())
                .map(|range| encoding.char_range(rope, *range))
                .collect()
        });
        doc.set_linked(ranges.unwrap_or_default(), linked.word_pattern.as_deref());
    }
}
