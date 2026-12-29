//! 补全列表旁的说明卡片：选中候选的签名和文档。
//!
//! 候选缺少文档且服务器支持延迟获取时，选中项停留 [`DEBOUNCE`] 后请求获取；选中项改变时取消
//! 尚未应答的请求。新内容到达之前卡片保留原有内容，按方向键浏览时不闪烁。

use std::cell::RefCell;
use std::time::Instant;

use winc_lsp::{CompletionItem, Markup, MarkupKind, Request};

use super::super::hover::{HoverLine, TipLayout, markup_lines, push_code_lines};
use super::*;

/// 选中项停留多久之后请求获取说明（毫秒，120）。
///
/// 与补全查询的防抖时间相同：连续按方向键经过的候选不发出请求，停下后很快显示说明。
const DEBOUNCE: Duration = Duration::from_millis(120);

/// 说明卡片正在跟踪的候选来源。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Watched {
    /// 语言服务器候选：列表序号与候选下标。
    Lsp(u64, usize),
    /// 插件代码片段：片段列表代次与条目下标。
    Snippet(u64, usize),
}

/// 说明卡片的内容及获取状态。
#[derive(Default)]
pub(super) struct DocState {
    /// 选中候选的来源标识，列表关闭时为 `None`。
    watched: Option<Watched>,
    /// 当前显示的说明所属的服务器候选，等待新说明时保留原下标。
    shown: Option<usize>,
    /// 请求获取选中候选说明的时间；无需获取时为 `None`。
    due: Option<Instant>,
    /// 卡片显示的说明行，为空时不显示卡片。
    lines: Vec<HoverLine>,
    /// 说明卡片的排版缓存，不与悬停说明共用：签名帮助与补全列表可以同时显示。
    layout: RefCell<TipLayout>,
}

impl App {
    /// 跟踪补全列表的选中项，按需显示说明或在停留后请求获取。返回下一次需要检查的时间。
    pub(in crate::app::lsp) fn lsp_completion_doc_tick(&mut self, now: Instant) -> Option<Instant> {
        let selected = self.completion_selection();
        if selected != self.lsp.completion.doc.watched {
            self.cancel_lsp(Lane::CompletionDoc);
            let doc = &mut self.lsp.completion.doc;
            (doc.watched, doc.due) = (selected, None);
            match selected {
                None => {
                    doc.lines.clear();
                    return None;
                }
                Some(Watched::Lsp(_, index)) => {
                    if self.completion_needs_resolve(index) {
                        self.lsp.completion.doc.due = Some(now + DEBOUNCE);
                    } else {
                        self.show_completion_doc(index);
                    }
                }
                Some(Watched::Snippet(_, slot)) => {
                    self.show_snippet_completion_doc(slot);
                }
            }
        }
        let due = self.lsp.completion.doc.due?;
        if now < due {
            return Some(due);
        }
        self.lsp.completion.doc.due = None;
        let Some(Watched::Lsp(serial, index)) = self.lsp.completion.doc.watched else {
            return None;
        };
        let list = self.lsp.completion.list.as_ref()?;
        let Source::Server(key, from) = list.sources.get(index)? else {
            return None;
        };
        // 只取说明，范围按服务器自己的编码发回；无法换算时同样请求，说明不依赖范围。
        let item = list.items.get(index)?.clone();
        let item = converted(item.clone(), &list.text, list.encoding, *from).unwrap_or(item);
        let (doc, feature) = (list.cursor.doc, Feature::CompletionDoc { serial, index });
        let make =
            move |_: &Document, _: &Capabilities| Some(Request::Resolve(Box::new(item.clone())));
        if !self.request_lsp_to(doc, key.as_ref().clone(), feature, make) {
            self.lsp_completion_doc_result(serial, index, None);
        }
        None
    }

    /// 合并延迟获取的签名和文档，并在该候选仍被选中时更新卡片。
    ///
    /// 只补充候选原本缺少的字段，附加修改仍在接受候选时获取。`item` 为 `None` 表示获取失败，
    /// 卡片按已有内容显示，之后不再为该候选请求。
    pub(in crate::app::lsp) fn lsp_completion_doc_result(
        &mut self,
        serial: u64,
        index: usize,
        item: Option<CompletionItem>,
    ) {
        let Some(list) = (self.lsp.completion.list.as_mut()).filter(|list| list.serial == serial)
        else {
            return;
        };
        let Some(target) = list.items.get_mut(index) else {
            return;
        };
        if let Some(item) = item {
            target.documentation = target.documentation.take().or(item.documentation);
            target.detail = target.detail.take().or(item.detail);
        }
        let row = CompletionRow::new(index, target);
        if let Some(resolved) = list.resolved.get_mut(index) {
            *resolved = true;
        }
        for hit in &mut self.preview.markdown.suggest.hits {
            if let Hit::LanguageServer(old) = hit
                && old.index == index
            {
                *old = row.clone();
            }
        }
        if self.lsp.completion.doc.watched == Some(Watched::Lsp(serial, index)) {
            self.show_completion_doc(index);
        }
    }

    /// 返回补全列表打开时选中候选的说明行及卡片的排版缓存；没有说明时返回 `None`。
    pub(crate) fn lsp_completion_doc(&self) -> Option<(&[HoverLine], &RefCell<TipLayout>)> {
        let doc = &self.lsp.completion.doc;
        let open = matches!(
            self.preview.markdown.suggest.at,
            Some((_, _, Kind::LanguageServer))
        );
        (open && doc.watched.is_some() && !doc.lines.is_empty())
            .then_some((&doc.lines, &doc.layout))
    }

    /// 返回提供当前补全说明的服务器唤醒标识。
    pub(in crate::app::lsp) fn lsp_completion_doc_wake(&self) -> Option<u64> {
        let completion = &self.lsp.completion;
        let Source::Server(key, _) = completion
            .list
            .as_ref()?
            .sources
            .get(completion.doc.shown?)?
        else {
            return None;
        };
        Some(self.link.shared.lsp.borrow().get(key)?.wake)
    }

    /// 返回说明卡片的排版缓存。
    pub(in crate::app::lsp) fn lsp_completion_doc_layout(&self) -> &RefCell<TipLayout> {
        &self.lsp.completion.doc.layout
    }

    /// 收起说明卡片并取消尚未应答的获取请求。
    pub(super) fn clear_completion_doc(&mut self) {
        self.cancel_lsp(Lane::CompletionDoc);
        let doc = &mut self.lsp.completion.doc;
        (doc.watched, doc.due) = (None, None);
        doc.lines.clear();
    }

    /// 返回补全列表中选中候选的来源标识。
    fn completion_selection(&self) -> Option<Watched> {
        let suggest = &self.preview.markdown.suggest;
        if !matches!(suggest.at, Some((_, _, Kind::LanguageServer))) {
            return None;
        }
        let Some(Hit::LanguageServer(row)) = suggest.hits.get(suggest.selected) else {
            return None;
        };
        let list = self.lsp.completion.list.as_ref()?;
        if let Some(slot) = row.index.checked_sub(list.items.len()) {
            (slot < list.snippets.len()).then_some(Watched::Snippet(list.snippet_generation, slot))
        } else {
            (row.index < list.items.len()).then_some(Watched::Lsp(list.serial, row.index))
        }
    }

    /// 是否需要向服务器获取第 `index` 项的说明：候选没有文档、尚未获取过，且服务器支持获取。
    fn completion_needs_resolve(&self, index: usize) -> bool {
        let Some(list) = &self.lsp.completion.list else {
            return false;
        };
        let pending = list
            .items
            .get(index)
            .is_some_and(|item| item.documentation.is_none() && item.resolvable())
            && !list.resolved.get(index).copied().unwrap_or(true);
        pending
            && matches!(
                list.sources.get(index),
                Some(Source::Server(key, _)) if self.lsp_server_resolves(key)
            )
    }

    /// 以第 `index` 项的签名和文档替换卡片内容。
    fn show_completion_doc(&mut self, index: usize) {
        let Some(item) = (self.lsp.completion.list.as_ref()).and_then(|list| list.items.get(index))
        else {
            return;
        };
        let lines = doc_lines(item.detail.as_deref(), item.documentation.as_ref());
        self.lsp.completion.doc.shown = Some(index);
        self.lsp.completion.doc.lines = lines;
        self.request_redraw();
    }

    /// 以插件代码片段的说明和展开预览替换卡片内容。
    fn show_snippet_completion_doc(&mut self, slot: usize) {
        let Some(entry) = self
            .lsp
            .completion
            .list
            .as_ref()
            .and_then(|list| list.snippets.get(slot))
            .cloned()
        else {
            return;
        };
        let preview = self.preview_snippet(entry.body());
        self.lsp.completion.doc.shown = None;
        self.lsp.completion.doc.lines = snippet_doc_lines(&entry.description, &preview);
        self.request_redraw();
    }
}

/// 返回插件代码片段说明卡片的各行：先显示说明正文，再以分隔线隔出展开后的代码预览。
fn snippet_doc_lines(description: &str, preview: &str) -> Vec<HoverLine> {
    let mut lines = Vec::new();
    let description = description.trim();
    if !description.is_empty() {
        lines.extend(markup_lines(&[Markup {
            kind: MarkupKind::PlainText,
            value: description.to_owned(),
        }]));
    }
    if !preview.is_empty() {
        if !lines.is_empty() {
            lines.push(HoverLine::rule());
        }
        lines.extend(markup_lines(&[Markup {
            kind: MarkupKind::Code(String::new()),
            value: preview.to_owned(),
        }]));
    }
    lines
}

/// 返回候选说明卡片的各行：签名 `detail` 作为代码行按当前文档的语言着色，`documentation` 按其
/// 格式排版，两者之间以分隔线隔开。都没有时返回空列表。
fn doc_lines(detail: Option<&str>, documentation: Option<&Markup>) -> Vec<HoverLine> {
    let mut lines = Vec::new();
    if let Some(detail) = detail.map(str::trim).filter(|d| !d.is_empty()) {
        push_code_lines(detail, None, &mut lines);
    }
    if let Some(documentation) = documentation {
        let body = markup_lines(std::slice::from_ref(documentation));
        if !lines.is_empty() && !body.is_empty() {
            lines.push(HoverLine::rule());
        }
        lines.extend(body);
    }
    lines
}
