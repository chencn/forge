//! 一处位置周围代码的预览：读取、着色和缓存，对话框、辅助栏和位置浮窗共用。

use std::path::PathBuf;
use std::sync::mpsc;

use winc_editor::{Document, DocumentId};
use winc_syntax::Token;

use super::*;

type Loaded = (Vec<String>, Vec<Vec<Token>>, bool);

/// 选中处周围几行代码的预览。
#[derive(Default)]
pub(crate) struct Preview {
    context: Option<Context>,
    /// 代码的横向滚动量（逻辑像素），`None` 时自动滚到露出匹配，换了选中处时恢复为 `None`。
    pub(crate) x: Option<f32>,
}

/// 预览中可以绘制的内容。
#[derive(Clone, Copy)]
pub(crate) struct PreviewLines<'a> {
    /// 选中处的行号（从 0 起）。
    pub(crate) at: usize,
    /// `lines` 首行的行号（从 0 起）。
    pub(crate) first: usize,
    pub(crate) lines: &'a [String],
    pub(crate) tokens: &'a [Vec<Token>],
}

/// 缓存的预览内容。
struct Context {
    /// 选中处的路径和行号。
    at: (PathBuf, usize),
    /// 要取的行数，文件较短时多于 `lines` 的行数。
    taken: usize,
    /// 首行的行号。
    first: usize,
    lines: Vec<String>,
    tokens: Vec<Vec<Token>>,
    document: Option<(DocumentId, u64, &'static str, u64)>,
    /// 所用的词法规则均已就绪。
    settled: bool,
    pending: Option<mpsc::Receiver<Loaded>>,
}

impl Preview {
    /// 返回已经读到的内容，还在后台读取、读取失败时返回 `None`。
    pub(crate) fn lines(&self) -> Option<PreviewLines<'_>> {
        let c = self.context.as_ref().filter(|c| !c.lines.is_empty())?;
        Some(PreviewLines {
            at: c.at.1,
            first: c.first,
            lines: &c.lines,
            tokens: &c.tokens,
        })
    }

    /// 丢弃已读到的内容，下次加载时重新读取。
    pub(super) fn forget(&mut self) {
        self.context = None;
    }

    /// 是否在等后台读取的结果。
    pub(in crate::app) fn is_loading(&self) -> bool {
        self.context.as_ref().is_some_and(|c| c.pending.is_some())
    }
}

impl App {
    /// 让 `preview` 显示 `at`（路径和从 0 起的行号）周围的 `count` 行，内容没有变化时沿用缓存。
    ///
    /// 路径为空的位置在文档 `untitled` 中。远端的文件和较大的文件在后台读取，读好后重新绘制。
    pub(in crate::app) fn load_preview(
        &mut self,
        preview: &mut Preview,
        at: (PathBuf, usize),
        untitled: Option<DocumentId>,
        count: usize,
    ) {
        let index = if at.0.as_os_str().is_empty() {
            untitled.and_then(|id| self.editor.index_of(id))
        } else {
            self.result_document_index(&at.0)
        };
        let open = index.and_then(|index| self.editor.documents.get_mut(index));
        let document = open.as_ref().map(|doc| {
            (
                doc.id,
                doc.revision,
                doc.highlighter.language().id,
                doc.highlighter.syntax_revision(),
            )
        });
        if let Some(c) = preview.context.as_mut().filter(|c| {
            c.at == at
                && c.taken >= count
                && c.document == document
                && (c.settled || c.pending.is_some())
        }) {
            match c.pending.as_ref().map(|job| job.try_recv()) {
                Some(Ok((lines, tokens, settled))) => {
                    (c.lines, c.tokens, c.settled) = (lines, tokens, settled);
                    c.pending = None;
                    self.caches.highlight_pending |= !settled;
                }
                Some(Err(mpsc::TryRecvError::Disconnected)) => {
                    c.pending = None;
                    c.settled = true;
                }
                Some(Err(mpsc::TryRecvError::Empty)) | None => {}
            }
            return;
        }
        if preview.context.as_ref().is_none_or(|c| c.at != at) {
            preview.x = None;
        }
        let first = at.1.saturating_sub(count / 2);
        let mut pending = None;
        let empty = || (Vec::new(), Vec::new(), true);
        let read = move |path: &std::path::Path| {
            Document::read_search_preview(path)
                .map_or_else(|_| empty(), |mut doc| read_lines(&mut doc, first, count))
        };
        let (lines, tokens, settled) = match open {
            Some(doc) => read_lines(doc, first, count),
            None if at.0.as_os_str().is_empty() => empty(),
            None if winc_backend::is_remote(&at.0)
                || winc_backend::fs::metadata(&at.0).is_ok_and(|m| m.len > 512 << 10) =>
            {
                let (send, receive) = mpsc::channel();
                pending = Some(receive);
                let path = at.0.clone();
                let proxy = self.link.proxy.clone();
                winc_editor::background::spawn(move || {
                    if send.send(read(&path)).is_ok()
                        && let Some(proxy) = proxy
                    {
                        let _ = proxy.send_event(UserEvent::Searched);
                    }
                });
                empty()
            }
            None => read(&at.0),
        };
        self.caches.highlight_pending |= !settled;
        preview.context = Some(Context {
            at,
            taken: count,
            first,
            lines,
            tokens,
            document,
            settled,
            pending,
        });
    }
}

/// 从文档中读取预览所需的文字与着色范围。
fn read_lines(doc: &mut Document, first: usize, count: usize) -> Loaded {
    let total = doc.text().line_count();
    let last_is_empty = doc.text().line_prefix(total - 1, 1).slice().len_chars() == 0;
    let end = (first + count).min(total - usize::from(last_is_empty));
    let settled = first >= end || doc.prepare_highlight(end - 1);
    let (lines, tokens) = (first..end)
        .map(|line| {
            let source = doc
                .text()
                .line_prefix(line, winc_core::text::MAX_LINE_BYTES);
            let source = source.slice().to_string();
            let mut tokens = Vec::new();
            doc.highlight_tokens(line, &mut tokens);
            (source, tokens)
        })
        .unzip();
    (lines, tokens, settled)
}
