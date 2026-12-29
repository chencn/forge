//! 诊断卡片：指针所指或跳转到的位置上的全部诊断，按级别排列并附来源与编号；该位置有快速修复
//! 时，卡片末尾提供打开代码操作菜单的入口。
//!
//! 指针所指的卡片按位置缓存；卡片位置上的代码操作在卡片显示期间另行查询，不等待应答。

use std::cell::{Cell, Ref, RefCell};
use std::ops::Range;

use winc_core::Lines;
use winc_lsp::{Diagnostic, Severity};

use super::actions::ActionGroup;
use super::features::{Feature, Lane};
use super::tip::{TextMap, TipCard};
use super::*;
use crate::app::Hover;
use cpui_render::Rect;
use winc_i18n::t;

/// 一张卡片最多列出的诊断数（条，4）。
///
/// 每条至少占说明与来源两行；4 条约 160 逻辑像素，卡片在常见的窗口中不超过编辑区高度的一半。
/// 其余的条数在卡片末尾注明。
const CARD_ENTRIES: usize = 4;

/// 每条说明保留的字符数（字符，1200）。
///
/// 卡片最宽 700 逻辑像素（`TOOLTIP_MAX_WIDTH`），一行约容纳 100 个字符；保留 12 行的长度，
/// 使排版的开销与服务器给出的说明长度无关。
const MESSAGE_CHARS: usize = 1_200;

/// 卡片中的一条诊断。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CardEntry {
    /// 诊断级别，服务器未标明时为 `None`。
    pub(crate) severity: Option<Severity>,
    /// 诊断说明全文；卡片中显示 [`CardEntry::shown`]。
    pub(crate) message: String,
    /// 来源与编号，写作 `rustc(E0425)`；两者都没有时为 `None`。
    pub(crate) detail: Option<String>,
}

impl CardEntry {
    /// 由一条诊断生成卡片中的一条。
    fn new(diagnostic: &Diagnostic) -> Self {
        let message = diagnostic.message.trim_end();
        let detail = match (&diagnostic.source, &diagnostic.code) {
            (Some(source), Some(code)) => Some(format!("{source}({code})")),
            (Some(source), None) => Some(source.clone()),
            (None, Some(code)) => Some(code.to_string()),
            (None, None) => None,
        };
        Self {
            severity: diagnostic.severity,
            message: message.to_owned(),
            detail,
        }
    }

    /// 返回卡片中显示的说明：全文的前 [`MESSAGE_CHARS`] 个字符。
    pub(crate) fn shown(&self) -> &str {
        let end = self.message.char_indices().nth(MESSAGE_CHARS);
        end.map_or(&self.message, |(end, _)| &self.message[..end])
    }
}

/// 一个位置上的诊断卡片。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DiagnosticCard {
    /// 诊断所在的文档。
    pub(crate) doc: DocumentId,
    /// 收集诊断时的文本版本。
    pub(crate) revision: u64,
    /// 卡片所挂的字符偏移：最严重一条诊断在该行的起点，也是查询快速修复的位置。
    pub(crate) at: usize,
    /// 按级别从重到轻排列的诊断，最多 [`CARD_ENTRIES`] 条。
    pub(crate) entries: Vec<CardEntry>,
    /// 超出上限而未列出的条数。
    pub(crate) hidden: usize,
    /// 其中是否有语言服务器发布的诊断。只有运行命令得到的诊断时不查询代码操作。
    pub(crate) server: bool,
}

impl DiagnosticCard {
    /// 收集第 `line` 行中与 `span` 相交的诊断；`span` 为 `None` 时收集整行。该处没有诊断时返回
    /// `None`。
    ///
    /// 级别相同的诊断保持起点顺序。未标明级别的诊断按警告排列，与行号栏的圆点一致。
    pub(crate) fn collect(doc: &Document, line: usize, span: Option<Range<usize>>) -> Option<Self> {
        let inside = |(range, _): &(Range<usize>, &Diagnostic)| {
            (span.as_ref()).is_none_or(|s| range.start <= s.end && range.end >= s.start)
        };
        let mut found: Vec<_> = doc.diagnostics(line..line + 1).filter(inside).collect();
        found.sort_by_key(|(_, item)| order(item.severity));
        let first = found.first()?;
        Some(Self {
            doc: doc.id,
            revision: doc.revision,
            at: first.0.start.max(doc.text().line_start(line)),
            entries: (found.iter().take(CARD_ENTRIES))
                .map(|(_, item)| CardEntry::new(item))
                .collect(),
            hidden: found.len().saturating_sub(CARD_ENTRIES),
            server: doc
                .lsp_diagnostics(line..line + 1)
                .any(|item| inside(&item)),
        })
    }

    /// 返回各条诊断的内容（级别、说明、来源与编号）及未列出条数的哈希值，用作
    /// [`EntryLayout::stamp`]。
    pub(crate) fn stamp(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        for entry in &self.entries {
            order(entry.severity).hash(&mut hasher);
            entry.message.hash(&mut hasher);
            entry.detail.hash(&mut hasher);
        }
        self.hidden.hash(&mut hasher);
        hasher.finish()
    }
}

/// 返回诊断级别在卡片中的先后：错误在前，提示在后，未标明级别的按警告排列。
fn order(severity: Option<Severity>) -> u8 {
    match severity {
        Some(Severity::Error) => 0,
        Some(Severity::Warning) | None => 1,
        Some(Severity::Information) => 2,
        Some(Severity::Hint) => 3,
    }
}

/// 指针所指卡片的查询条件。
#[derive(Debug, Clone, PartialEq, Eq)]
struct CardKey {
    /// 诊断所在的文档。
    doc: DocumentId,
    /// 文本版本。
    revision: u64,
    /// 诊断所在的行（从 0 起）。
    line: usize,
    /// 下划线所标诊断的字符范围；行号栏的圆点代表整行，为 `None`。
    span: Option<Range<usize>>,
}

/// 诊断卡片中各条诊断的排版条件。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct EntryKey {
    /// 说明的可用宽度（逻辑像素）。
    pub(crate) room: f32,
    /// 说明与来源一行的字号（逻辑像素）。
    pub(crate) sizes: (f32, f32),
    /// 界面字体的上伸高度和字符宽度（逻辑像素），代表当前使用的字体。
    pub(crate) font: (f32, f32),
}

/// 诊断卡片中排版后的一行。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum EntryLine {
    /// 说明的一行：在 [`EntryLayout::map`] 中的行序号；每条诊断的首行带级别。
    Message(usize, Option<Option<Severity>>),
    /// 来源与编号，或未列出的条数：在 [`EntryLayout::map`] 中的行序号。
    Detail(usize),
}

/// 诊断卡片中各条诊断的排版结果，诊断与排版条件不变时跨帧复用。
#[derive(Default)]
pub(crate) struct EntryLayout {
    /// 排版所依据的诊断卡片及排版条件；尚未排版时为 `None`。
    pub(crate) key: Option<(DiagnosticCard, EntryKey)>,
    /// 诊断内容的标识（卡片的哈希值），内容变化时改变。
    pub(crate) stamp: u64,
    /// 各行，按从上到下的顺序；两条诊断之间的空隙体现在行的上沿中。
    pub(crate) lines: Vec<EntryLine>,
    /// 各行文字的位置。
    pub(crate) map: TextMap,
    /// 最宽一行的宽度（逻辑像素，不含级别圆点）。
    pub(crate) width: f32,
}

impl EntryLayout {
    /// 是否已按 `card` 和 `key` 排版。
    pub(crate) fn matches(&self, card: &DiagnosticCard, key: &EntryKey) -> bool {
        self.key
            .as_ref()
            .is_some_and(|(c, k)| c == card && k == key)
    }
}

/// 指针所指卡片的缓存，以及卡片位置上代码操作的查询。
#[derive(Default)]
pub(super) struct CardState {
    /// 指针所指的卡片及其查询条件，查询条件不变时跨帧复用。
    hovered: RefCell<Option<(CardKey, DiagnosticCard)>>,
    /// 上一帧绘制的指针卡片及其与诊断之间的空隙。命中范围在每帧绘制前清空，指针在其中时
    /// 依据此项判断卡片仍然有效。
    zone: Cell<Option<Rect>>,
    /// 卡片位置上代码操作的查询依据：文档、版本和字符偏移。
    probe: Option<(DocumentId, u64, usize)>,
    /// 查询结果：按菜单顺序排列的操作；尚未应答时为 `None`。
    found: Option<super::actions::Found>,
    /// 各条诊断的排版缓存：0 为指针所指的卡片，1 为跳转后的卡片。
    entries: [RefCell<EntryLayout>; 2],
}

impl App {
    pub(in crate::app) fn plugin_diagnostics_changed(&mut self) {
        self.plugin_diagnostics_reported();
        self.close_lsp_problems();
    }

    /// 代码插件报告了新的诊断：更新显示，打开着的问题菜单按打开时的内容保留。
    pub(in crate::app) fn plugin_diagnostics_reported(&mut self) {
        self.lsp.bump_diagnostics();
        self.lsp.card.hovered.borrow_mut().take();
        self.request_redraw();
    }

    /// 返回指针所指第 `index` 个诊断命中范围的卡片。指针已离开该命中范围和卡片（且卡片中没有
    /// 选区）、或诊断不在当前文档（或当前差异视图对应的工作区源文档）中时返回 `None`。
    pub(crate) fn lsp_pointer_card(&self, index: usize) -> Option<Ref<'_, DiagnosticCard>> {
        let (x, y) = self.mouse();
        // 卡片中有选区时指针可以离开卡片，卡片保持显示。
        let in_card = self.lsp_in_pointer_card() || self.lsp_tip_holds(TipCard::Diagnostic);
        let hit = (self.hits.lsp_diagnostics.get(index))
            .filter(|hit| in_card || hit.rect.contains(x, y))?;
        let doc = self.lsp_diagnostic_doc(hit.doc)?;
        let span = match hit.gutter {
            true => None,
            false => Some(doc.diagnostics(hit.line..hit.line + 1).nth(hit.nth)?.0),
        };
        let key = CardKey {
            doc: doc.id,
            revision: doc.revision,
            line: hit.line,
            span,
        };
        let cache = &self.lsp.card.hovered;
        if cache
            .borrow()
            .as_ref()
            .is_none_or(|(cached, _)| *cached != key)
        {
            let card = DiagnosticCard::collect(doc, key.line, key.span.clone())?;
            *cache.borrow_mut() = Some((key, card));
        }
        Ref::filter_map(cache.borrow(), |cached| {
            cached.as_ref().map(|(_, card)| card)
        })
        .ok()
    }

    /// 返回诊断命中对应的文档：普通编辑区为当前文档，未暂存差异中为工作区一侧对应的源文档。
    fn lsp_diagnostic_doc(&self, id: DocumentId) -> Option<&winc_editor::Document> {
        let active = self.editor.active()?;
        if active.id == id {
            return Some(active);
        }
        let candidate = self.editor.document(id).filter(|doc| doc.diff.is_none())?;
        let path = candidate.path.as_deref()?;
        if active.diff.as_deref().and_then(|v| v.new.path.as_deref()) == Some(path) {
            return Some(candidate);
        }
        self.combined_tab().and_then(|tab| {
            tab.sections
                .iter()
                .any(|s| s.path.as_path() == path)
                .then_some(candidate)
        })
    }

    /// 指针是否在上一帧绘制的指针卡片上，包括卡片与诊断之间的空隙。
    pub(super) fn lsp_in_pointer_card(&self) -> bool {
        let (x, y) = self.mouse();
        (self.lsp.card.zone.get()).is_some_and(|zone| zone.contains(x, y))
    }

    /// 复制第 `slot` 张诊断卡片中各条诊断的说明、来源与编号。
    pub(in crate::app) fn copy_lsp_diagnostics(&mut self, slot: usize) {
        let text = (self.lsp_entry_layout(slot).borrow().key.as_ref()).map(|(card, _)| {
            let lines = card.entries.iter().flat_map(|entry| {
                std::iter::once(entry.message.as_str()).chain(entry.detail.as_deref())
            });
            lines.collect::<Vec<_>>().join("\n")
        });
        if let Some(text) = text {
            self.set_clipboard(text, false);
            self.flash(t!("lsp-diagnostic-copied"));
        }
    }

    /// 返回诊断的排版缓存：`slot` 为 0 时是指针所指的卡片，为 1 时是跳转后的卡片。
    pub(crate) fn lsp_entry_layout(&self, slot: usize) -> &RefCell<EntryLayout> {
        &self.lsp.card.entries[slot.min(1)]
    }

    /// 返回诊断排版缓存中的文字位置，`slot` 的含义见 [`Self::lsp_entry_layout`]。
    pub(super) fn lsp_entry_map(&self, slot: usize) -> Ref<'_, TextMap> {
        Ref::map(self.lsp_entry_layout(slot).borrow(), |layout| &layout.map)
    }

    /// 记录本帧绘制的指针卡片；没有绘制时为 `None`。
    pub(crate) fn lsp_note_pointer_card(&self, zone: Option<Rect>) {
        self.lsp.card.zone.set(zone);
    }

    /// 卡片位置上是否有可用的快速修复。
    ///
    /// 光标正好在卡片位置时使用光标处的查询结果，否则使用卡片自己的查询；尚未应答时为假。
    pub(crate) fn lsp_quick_fix_ready(&self, card: &DiagnosticCard) -> bool {
        self.config_fix_at(card.doc, card.at).is_some()
            || self
                .card_actions(card.doc, card.revision, card.at)
                .is_some_and(|actions| {
                    actions.items.iter().any(|(_, action)| {
                        action.disabled.is_none()
                            && ActionGroup::of(action) == ActionGroup::QuickFix
                    })
                })
    }

    /// 返回位置 `at` 上已经查询到的代码操作。
    fn card_actions(
        &self,
        doc: DocumentId,
        revision: u64,
        at: usize,
    ) -> Option<&super::actions::Found> {
        self.caret_actions_at(doc, revision, at).or_else(|| {
            (self.lsp.card.probe == Some((doc, revision, at)))
                .then_some(self.lsp.card.found.as_ref())
                .flatten()
        })
    }

    /// 返回当前显示的诊断卡片所在的文档、版本和位置：跳转后的提示气泡优先，其次是指针所指的
    /// 诊断。卡片中没有服务器诊断时返回 `None`。
    fn shown_card(&self) -> Option<(DocumentId, u64, usize)> {
        let doc = self.editor.active()?;
        let hint = (self.jumps.name_hint.as_ref())
            .filter(|hint| hint.fade_out.is_none())
            .and_then(|hint| hint.card.as_ref());
        if let Some(card) = hint.filter(|card| card.doc == doc.id) {
            return card.server.then_some((card.doc, card.revision, card.at));
        }
        let Hover::LspDiagnostic(index) = self.pointer.hover else {
            return None;
        };
        let card = self.lsp_pointer_card(index)?;
        card.server.then_some((card.doc, card.revision, card.at))
    }

    /// 卡片显示期间查询其位置上的代码操作。光标正好在卡片位置时由光标处的查询负责，不另行查询。
    pub(super) fn lsp_card_tick(&mut self) {
        let wanted = self.shown_card().filter(|&(_, _, at)| {
            (self.editor.active()).is_none_or(|doc| doc.selection.range() != (at..at))
        });
        if wanted == self.lsp.card.probe {
            return;
        }
        self.cancel_lsp(Lane::CardActions);
        self.lsp.card.probe = wanted;
        self.lsp.card.found = None;
        if let Some((_, _, at)) = wanted
            && !self.request_lsp(
                Feature::CardActions(at, self.action_revisions()),
                move |doc, caps| {
                    caps.interactive.code_actions.then_some(())?;
                    super::actions::actions_request(doc, caps, at..at, None, true)
                },
            )
        {
            self.lsp.card.probe = None;
        }
    }

    /// 保存卡片位置上的代码操作；卡片位置已经改变时丢弃。
    pub(super) fn lsp_card_actions_result(
        &mut self,
        (doc, revision, at): (DocumentId, u64, usize),
        mut actions: super::actions::Found,
    ) {
        if self.lsp.card.probe != Some((doc, revision, at)) {
            return;
        }
        super::actions::sort_actions(&mut actions);
        self.lsp.card.found = Some(actions);
        self.request_redraw();
    }

    /// 打开诊断卡片位置上的代码操作菜单：光标移到该位置，已有查询结果时直接打开，否则查询后打开。
    pub(in crate::app) fn open_lsp_quick_fix(&mut self, doc: DocumentId, at: usize) {
        let Some(revision) = (self.editor.active())
            .filter(|active| active.id == doc)
            .map(|active| active.revision)
        else {
            return;
        };
        let found = self.card_actions(doc, revision, at).cloned();
        self.dismiss_hover_card();
        self.dismiss_lsp_hover();
        self.dismiss_hint();
        self.set_focus(crate::app::Focus::Editor);
        if (self.editor.active()).is_some_and(|active| active.selection.range() != (at..at)) {
            self.select(at, at);
        }
        if self.active_config_fix().is_some() {
            self.show_lsp_actions();
            return;
        }
        match found {
            Some(found) => self.show_found_actions(found),
            None => self.show_lsp_actions(),
        }
    }
}
