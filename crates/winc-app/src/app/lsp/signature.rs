//! 调用签名的触发、防抖和光标位置校验。

use std::ops::Range;
use std::time::{Duration, Instant};

use ropey::Rope;
use winc_lsp::{InteractiveRequest, Request, Signature, SignatureQuery};

use super::features::{Feature, Lane};
use super::hover::{HoverLine, markup_lines};
use super::*;

/// 连续输入后查询签名的等待时间（毫秒，90）。
///
/// 合并快速连续的输入，同时保持参数切换及时。
const DEBOUNCE: Duration = Duration::from_millis(90);

/// 查找包含光标的调用时最多向前检查的字符数（个，2048）。
///
/// 兼顾跨行参数列表，并限制超长行中的扫描成本。
const CALL_LOOKBACK: usize = 2048;

/// 当前光标所对应的文本快照。
#[derive(Clone, Copy, PartialEq, Eq)]
struct Caret {
    /// 光标所在文档。
    doc: DocumentId,
    /// 文档的编辑版本。
    revision: u64,
    /// 光标的字符偏移。
    head: usize,
}

/// 签名帮助的可见结果和待处理的输入。
#[derive(Default)]
pub(super) struct SignatureState {
    /// 提供当前签名的服务器唤醒标识。
    pub(super) wake: u64,
    /// 上一次观察到的光标。
    last: Option<Caret>,
    /// 当前调用的左括号位置。
    call: Option<usize>,
    /// 要发送请求的时间、触发字符和更新标志。
    due: Option<(Instant, Option<char>, bool)>,
    /// 可绘制的签名及说明。
    lines: Vec<HoverLine>,
    /// 高亮参数在首行的字节范围。
    parameter: Option<Range<usize>>,
}

/// 签名卡片的绘制数据。
pub(crate) struct SignatureCard<'a> {
    /// 卡片所附的字符位置。
    pub(crate) at: usize,
    /// 签名和当前参数的说明。
    pub(crate) lines: &'a [HoverLine],
    /// 活动参数在签名中的字节范围。
    pub(crate) parameter: Option<Range<usize>>,
}

impl App {
    /// 光标仍在调用内时更新签名，离开调用后取消查询并收起。
    pub(super) fn lsp_signature_tick(&mut self, now: Instant) -> Option<Instant> {
        let position = self.editor.active().map(|doc| Caret {
            doc: doc.id,
            revision: doc.revision,
            head: doc.selection.head,
        })?;
        let old = self.lsp.signature.last.replace(position);
        if old != Some(position) {
            let typed =
                old.is_some_and(|old| old.doc == position.doc && old.revision != position.revision);
            let retrigger =
                self.lsp.signature.call.is_some() && old.is_some_and(|old| old.doc == position.doc);
            if !self.lsp_any(|caps| caps.interactive.signature.is_some()) {
                return None;
            }
            let doc = self.editor.active()?;
            let rope = doc.text().rope()?;
            // 任一服务器声明的触发字符都可以触发，请求交给第一个支持签名帮助的服务器。
            let trigger = position
                .head
                .checked_sub(1)
                .and_then(|at| rope.get_char(at))
                .filter(|ch| {
                    let matches = |item: &String| item.as_str() == ch.encode_utf8(&mut [0; 4]);
                    typed
                        && self.lsp_any(|caps| {
                            caps.interactive.signature.as_ref().is_some_and(|options| {
                                options.triggers.iter().any(matches)
                                    || retrigger && options.retriggers.iter().any(matches)
                            })
                        })
                });
            let call = if (retrigger || trigger.is_some()) && doc.selection.is_empty() {
                enclosing_call(rope, position.head)
            } else {
                None
            };
            let keep = call.is_some() && (trigger.is_some() || call == self.lsp.signature.call);
            if keep {
                // 同一调用内的卡片保留到新结果到达，避免每次输入时闪烁；进入另一调用时清空。
                self.cancel_lsp(Lane::Signature);
                let state = &mut self.lsp.signature;
                let cleared = state.call != call && !state.lines.is_empty();
                if state.call != call {
                    state.lines.clear();
                    state.parameter = None;
                }
                state.call = call;
                state.due = Some((now + DEBOUNCE, trigger, retrigger));
                if cleared {
                    self.request_redraw();
                }
            } else {
                self.dismiss_lsp_signature();
            }
        }

        let (due, trigger, retrigger) = self.lsp.signature.due?;
        if now < due {
            return Some(due);
        }
        self.lsp.signature.due = None;
        self.request_lsp(Feature::Signature, move |doc, caps| {
            caps.interactive.signature.as_ref()?;
            let position = caps
                .encoding
                .position(doc.text().rope()?, doc.selection.head)?;
            Some(Request::Interactive(InteractiveRequest::Signature(
                SignatureQuery {
                    position,
                    trigger,
                    retrigger,
                },
            )))
        });
        None
    }

    /// 收起卡片并停止等待该调用的签名。
    pub(in crate::app) fn dismiss_lsp_signature(&mut self) -> bool {
        if self.lsp.signature.call.take().is_none() {
            return false;
        }
        self.lsp.signature.due = None;
        self.lsp.signature.parameter = None;
        let visible = !self.lsp.signature.lines.is_empty();
        self.lsp.signature.lines.clear();
        self.cancel_lsp(Lane::Signature);
        if visible {
            self.request_redraw();
        }
        true
    }

    /// 保存签名及活动参数的说明。
    pub(super) fn lsp_signature_result(&mut self, wake: u64, signature: Option<Signature>) {
        let Some(signature) = signature else {
            self.dismiss_lsp_signature();
            return;
        };
        let state = &mut self.lsp.signature;
        if state.call.is_none() {
            return;
        }
        state.wake = wake;
        state.parameter = signature.parameter;
        state.lines = vec![HoverLine::code(signature.label, None, true)];
        if let Some(description) = signature.documentation {
            state.lines.extend(
                markup_lines(&[description])
                    .into_iter()
                    .filter(|line| !line.is_rule())
                    .take(1),
            );
        }
        self.request_redraw();
    }

    /// 返回当前调用的卡片文字及强调的参数。
    pub(crate) fn lsp_signature_card(&self) -> Option<SignatureCard<'_>> {
        let now = self.editor.active().filter(|doc| doc.lsp_attached())?;
        let state = &self.lsp.signature;
        let last = state.last?;
        (now.id == last.doc
            && now.revision == last.revision
            && now.selection.head == last.head
            && !state.lines.is_empty()
            && self.focus == crate::app::Focus::Editor)
            .then(|| SignatureCard {
                at: last.head,
                lines: &state.lines,
                parameter: state.parameter.clone(),
            })
    }
}

/// 从光标向前跨过已闭合的括号，返回包含光标的最内层调用起点。
fn enclosing_call(rope: &Rope, head: usize) -> Option<usize> {
    let start = head.saturating_sub(CALL_LOOKBACK);
    let mut chars = rope.get_slice(start..head)?.chars_at(head - start);
    let mut depth = 0;
    let mut at = head;
    while let Some(ch) = chars.prev() {
        at -= 1;
        match ch {
            ')' => depth += 1,
            '(' if depth == 0 => return Some(at),
            '(' => depth -= 1,
            _ => {}
        }
    }
    None
}
