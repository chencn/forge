//! 保留编辑器中比 limn 更细的着色类别。

use std::cell::RefCell;
use std::collections::VecDeque;
use std::ops::Range;
use std::sync::Arc;

use crate::TokenKind;
use crate::definition::KINDS;

#[derive(Default)]
struct Context {
    source: usize,
    spans: VecDeque<(Range<usize>, TokenKind)>,
    quoted: Option<bool>,
    registry: Option<Arc<limn::Registry>>,
    depth: usize,
}

thread_local! {
    static CONTEXT: RefCell<Option<Context>> = const { RefCell::new(None) };
}

pub(super) fn scan(source: &str, registry: &Arc<limn::Registry>, scan: impl FnOnce()) {
    struct Reset(Option<Context>);
    impl Drop for Reset {
        fn drop(&mut self) {
            CONTEXT.replace(self.0.take());
        }
    }

    let _reset = Reset(CONTEXT.replace(Some(Context {
        source: source.as_ptr() as usize,
        registry: Some(registry.clone()),
        ..Context::default()
    })));
    scan();
}

pub(super) fn registry() -> Option<Arc<limn::Registry>> {
    CONTEXT.with_borrow(|context| context.as_ref()?.registry.clone())
}

/// 嵌入范围分别续扫时也限制嵌套深度。
pub(super) fn descend(scan: impl FnOnce() -> bool) -> Option<bool> {
    let entered = CONTEXT.with_borrow_mut(|context| {
        let Some(context) = context else { return false };
        if context.depth == 8 {
            return false;
        }
        context.depth += 1;
        true
    });
    if !entered {
        return None;
    }
    let result = scan();
    CONTEXT.with_borrow_mut(|context| {
        if let Some(context) = context {
            context.depth -= 1;
        }
    });
    Some(result)
}

pub(super) fn emit(
    source: &str,
    span: Range<usize>,
    kind: TokenKind,
    emitter: &mut limn::Emitter<'_>,
) {
    CONTEXT.with_borrow_mut(|context| {
        if let Some(context) = context {
            let base = source.as_ptr() as usize;
            if let Some(offset) = base.checked_sub(context.source) {
                context
                    .spans
                    .push_back((offset + span.start..offset + span.end, kind));
            }
        }
    });
    let color = KINDS
        .iter()
        .position(|entry| entry.1 == Some(kind))
        .unwrap_or(0);
    emitter.emit(span.start, span.end, super::scanner::limn_kind(color as u8));
}

pub(super) fn read(
    span: Range<usize>,
    tint: Option<TokenKind>,
    mut emit: impl FnMut(Range<usize>, Option<TokenKind>) -> bool,
) -> bool {
    let mut start = span.start;
    loop {
        let custom = CONTEXT.with_borrow_mut(|context| {
            let context = context.as_mut()?;
            while let Some((range, _)) = context.spans.front() {
                if range.end > start {
                    break;
                }
                context.spans.pop_front();
            }
            context
                .spans
                .front()
                .filter(|(range, _)| range.start < span.end)
                .cloned()
        });
        let Some((range, kind)) = custom else {
            return start == span.end || emit(start..span.end, tint);
        };
        if start < range.start && !emit(start..range.start, tint) {
            return false;
        }
        let end = range.end.min(span.end);
        if !emit(start.max(range.start)..end, Some(kind)) {
            return false;
        }
        start = end;
        if start == span.end {
            return true;
        }
    }
}

pub(super) fn with_quoted(quoted: bool, emit: impl FnOnce() -> bool) -> bool {
    let old = CONTEXT.with_borrow_mut(|context| context.as_mut()?.quoted.replace(quoted));
    let continued = emit();
    CONTEXT.with_borrow_mut(|context| {
        if let Some(context) = context {
            context.quoted = old;
        }
    });
    continued
}

pub(crate) fn quoted() -> Option<bool> {
    CONTEXT.with_borrow(|context| context.as_ref()?.quoted)
}
