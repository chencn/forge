//! 光标停留处的快速修复及其菜单。

use std::time::{Duration, Instant};

use winc_core::{Lines, Selection};
use winc_lsp::{
    CodeAction, InteractiveRequest, Range, Request, ServerCommand, code_action_kind_within,
};

use super::features::{Feature, Lane};
use super::workspace::AfterEdit;
use super::*;
use crate::app::input::context_menu::{MenuCommand, MenuEntry, MenuLabel, MenuTarget, menu_below};
use crate::app::status::breadcrumb::MENU_TITLE_INSET;

/// 光标停留后查询修复操作的时长（毫秒，250）。
///
/// 略晚于键入时的补全，连续移动光标时不请求每一处。
const ACTIONS_DELAY: Duration = Duration::from_millis(250);

/// 代码操作查询所依据的文档及选择范围。
#[derive(Clone, Copy, PartialEq, Eq)]
struct Anchor {
    /// 当前文档。
    doc: DocumentId,
    /// 文档的版本。
    revision: u64,
    /// 查询时的光标或选区。
    selection: Selection,
}

/// 查询条件及已经准备好的操作。
#[derive(Default)]
pub(super) struct Actions {
    /// 当前查询的依据。
    anchor: Option<Anchor>,
    /// 停留足够久之后查询的时间。
    due: Option<Instant>,
    /// 完成后是否应打开菜单。
    show: bool,
    /// 最近一次查询到的操作，已经查询但没有操作时列表为空。
    found: Option<Found>,
    /// 最近一次查询时光标处是否有诊断。
    diagnosed: bool,
}

/// 同一次查询的操作共用发出请求时各文档的版本。
pub(super) type Revisions = std::sync::Arc<[(DocumentId, u64)]>;

/// 按菜单顺序排列的代码操作，每项带有给出它的服务器此次运行的唤醒标识。
#[derive(Clone)]
pub(super) struct Found {
    pub(super) items: Vec<(u64, CodeAction)>,
    pub(super) revisions: Revisions,
}

impl App {
    pub(super) fn action_revisions(&self) -> Revisions {
        self.editor
            .documents
            .iter()
            .filter(|doc| doc.path.is_some())
            .map(|doc| (doc.id, doc.revision))
            .collect()
    }

    /// 光标或文本变化后取消旧操作，停稳时请求目前位置的操作。
    pub(super) fn lsp_action_tick(&mut self, now: Instant) -> Option<Instant> {
        let anchor = self.actions_anchor();
        if anchor != self.lsp.actions.anchor {
            let redraw = self.lsp.actions.found.take().is_some();
            self.cancel_lsp(Lane::Actions);
            self.lsp.actions.anchor = anchor;
            self.lsp.actions.due = anchor.map(|_| now + ACTIONS_DELAY);
            self.lsp.actions.show = false;
            if redraw {
                self.request_redraw();
            }
        }
        self.lsp_card_tick();
        let due = self.lsp.actions.due?;
        if now < due {
            return Some(due);
        }
        // 菜单按下标取用现有结果，关闭之后再查询。
        if (self.overlays.context_menu.as_ref())
            .is_some_and(|menu| menu.target == MenuTarget::LspActions)
        {
            return None;
        }
        self.lsp.actions.due = None;
        self.request_actions();
        None
    }

    /// 文档 `id` 的诊断更新后，光标处现在或上次查询时有诊断时重新查询操作，新结果到达之前
    /// 保留现有结果。
    pub(super) fn refresh_lsp_actions(&mut self, id: DocumentId) {
        let current = self.actions_anchor().filter(|anchor| anchor.doc == id);
        if current.is_none() || self.lsp.actions.anchor != current {
            return;
        }
        let touched = self.lsp.actions.diagnosed || self.caret_diagnosed();
        if touched && self.lsp.actions.due.is_none() {
            self.lsp.actions.due = Some(Instant::now() + ACTIONS_DELAY);
        }
    }

    /// 光标或选区是否与诊断重叠。
    fn caret_diagnosed(&self) -> bool {
        self.editor.active().is_some_and(|doc| {
            let span = doc.selection.range();
            let first = doc.text().line_of(span.start);
            let last = doc.text().line_of(span.end);
            doc.lsp_diagnostics(first..last + 1)
                .any(|(range, _)| range.start <= span.end && range.end >= span.start)
        })
    }

    /// 当前文档是否关联了支持代码操作的已就绪服务器。
    pub(in crate::app) fn lsp_code_actions_available(&self) -> bool {
        self.active_config_fix().is_some() || self.lsp_any(|caps| caps.interactive.code_actions)
    }

    /// 由快捷键、菜单或行号栏灯泡打开代码操作菜单。
    pub(in crate::app) fn show_lsp_actions(&mut self) {
        if !self.lsp_code_actions_available() {
            self.hint_at_name(t!("lsp-no-actions"));
            return;
        }
        let Some(anchor) = self.actions_anchor() else {
            return;
        };
        let asked = (self.lsp.sessions.values())
            .any(|session| session.requests.contains_key(&Lane::Actions));
        if self.lsp.actions.anchor == Some(anchor)
            && self.lsp.actions.found.is_some()
            && self.lsp.actions.due.is_none()
            && !asked
        {
            self.open_action_menu();
            return;
        }
        self.lsp.actions.anchor = Some(anchor);
        self.lsp.actions.show = true;
        self.lsp.actions.due = None;
        self.lsp.actions.found = None;
        if !self.request_actions() {
            self.lsp.actions.show = false;
            self.hint_at_name(t!("lsp-no-actions"));
        }
    }

    /// 返回当前适用的查询依据。
    fn actions_anchor(&self) -> Option<Anchor> {
        let doc = self.editor.active()?;
        if self.focus != crate::app::Focus::Editor || doc.readonly_reason().is_some() {
            return None;
        }
        Some(Anchor {
            doc: doc.id,
            revision: doc.revision,
            selection: doc.selection,
        })
    }

    /// 查询光标或选区，附上和该位置重叠的诊断。
    fn request_actions(&mut self) -> bool {
        self.lsp.actions.diagnosed = self.caret_diagnosed();
        if self.active_config_fix().is_some() {
            let mut action = CodeAction::default();
            action.title = t!("config-move-options").into();
            action.kind = Some("quickfix".into());
            action.preferred = true;
            self.lsp_actions_result(Found {
                items: vec![(0, action)],
                revisions: Revisions::default(),
            });
            return true;
        }
        let automatic = !self.lsp.actions.show;
        self.request_lsp(
            Feature::Actions(self.action_revisions()),
            move |doc, caps| {
                caps.interactive.code_actions.then_some(())?;
                actions_request(doc, caps, doc.selection.range(), None, automatic)
            },
        )
    }

    /// 返回光标处查询到的代码操作；光标不是位于 `doc` 第 `revision` 版的 `at` 处时返回 `None`。
    pub(super) fn caret_actions_at(
        &self,
        doc: DocumentId,
        revision: u64,
        at: usize,
    ) -> Option<&Found> {
        let anchor = self.lsp.actions.anchor?;
        let current = anchor.doc == doc
            && anchor.revision == revision
            && anchor.selection.range() == (at..at)
            && self.actions_anchor() == Some(anchor);
        current.then_some(self.lsp.actions.found.as_ref()).flatten()
    }

    /// 以已经查询到的操作作为光标处的结果，并打开代码操作菜单。
    pub(super) fn show_found_actions(&mut self, found: Found) {
        self.cancel_lsp(Lane::Actions);
        self.lsp.actions = Actions {
            anchor: self.actions_anchor(),
            due: None,
            show: false,
            found: Some(found),
            diagnosed: self.caret_diagnosed(),
        };
        self.open_action_menu();
    }

    /// 保留当前查询的操作，按菜单的分组和顺序排列。
    pub(super) fn lsp_actions_result(&mut self, mut actions: Found) {
        if self.lsp.actions.anchor != self.actions_anchor() {
            return;
        }
        sort_actions(&mut actions);
        self.lsp.actions.found = Some(actions);
        if std::mem::take(&mut self.lsp.actions.show) {
            self.open_action_menu();
        }
        self.request_redraw();
    }

    /// 返回可显示灯泡的文档和行，结果必须与当前光标的状态一致。
    pub(crate) fn lsp_action_line(&self) -> Option<(DocumentId, usize)> {
        let anchor = self.lsp.actions.anchor?;
        let doc = self.editor.active()?;
        if self.lsp.actions.anchor != self.actions_anchor()
            || !doc.lsp_attached() && self.active_config_fix().is_none()
            || !self
                .lsp
                .actions
                .found
                .as_ref()?
                .items
                .iter()
                .any(|(_, action)| lights_gutter(action))
        {
            return None;
        }
        Some((
            anchor.doc,
            doc.text().rope()?.char_to_line(anchor.selection.head),
        ))
    }

    /// 用鼠标或光标作为弹出菜单的定位基准。
    fn open_action_menu(&mut self) {
        if self
            .lsp
            .actions
            .found
            .as_ref()
            .is_none_or(|found| found.items.is_empty())
        {
            self.hint_at_name(t!("lsp-no-actions"));
            return;
        }
        // 菜单在光标所在行的下方，菜单项文字与代码的第 0 列对齐，不贴着行号栏。
        let column = self.layout.text.x + self.text_pad();
        let anchor = (self.editor.active()).and_then(|doc| self.anchor_point(doc.selection.head));
        let at = anchor.map_or_else(
            || self.mouse(),
            |(_, y)| {
                let x = column - MENU_TITLE_INSET;
                menu_below(cpui_render::Rect::new(x, y, 0.0, self.fonts.line_height))
            },
        );
        self.open_context_menu(MenuTarget::LspActions, at);
        if let Some((_, y)) = anchor {
            self.align_popup(column, Some((y, y + self.fonts.line_height)));
        }
    }

    /// 返回供通用菜单显示的操作。
    ///
    /// 操作已按 [`ActionGroup`] 排列；包含两组以上时，每组前是一行不可点击的组名，组间以分隔线
    /// 隔开，与问题菜单中的文件标题相同。
    pub(in crate::app) fn lsp_action_menu(&self) -> Vec<MenuEntry> {
        let items = self
            .lsp
            .actions
            .found
            .as_ref()
            .map_or(&[][..], |found| found.items.as_slice());
        action_menu(items)
    }

    /// 返回服务器提供的操作标题；不可用的操作以小字写出原因。
    pub(in crate::app) fn lsp_action_label(&self, index: usize) -> MenuLabel {
        if let Some(action) = self
            .lsp
            .actions
            .found
            .as_ref()
            .and_then(|found| found.items.get(index))
            .map(|(_, action)| action)
        {
            MenuLabel {
                title: action.title.clone(),
                subtitle: action.disabled.clone(),
                tooltip: None,
            }
        } else {
            MenuLabel::plain("")
        }
    }

    /// 返回代码操作菜单中一组的名称，`index` 为该组第一项的下标。
    pub(in crate::app) fn lsp_action_group_label(&self, index: usize) -> MenuLabel {
        let action = (self.lsp.actions.found.as_ref()).and_then(|found| found.items.get(index));
        MenuLabel::plain(action.map_or("", |(_, action)| ActionGroup::of(action).label()))
    }

    /// 应用菜单中的操作，或在需要时先延迟解析它。
    pub(in crate::app) fn accept_lsp_action(&mut self, index: usize) {
        if self.lsp.actions.anchor != self.actions_anchor() {
            return;
        }
        let Some(found) = &self.lsp.actions.found else {
            return;
        };
        let Some((wake, action)) = found
            .items
            .get(index)
            .filter(|(_, action)| action.disabled.is_none())
            .cloned()
        else {
            return;
        };
        if wake == 0 {
            if let Some(server) = self.active_config_fix().map(str::to_owned) {
                self.move_options(&server);
            }
            return;
        }
        let revisions = found.revisions.clone();
        let key = self
            .lsp_hub()
            .borrow()
            .find(wake)
            .map(|(key, _)| key.clone());
        if action.needs_resolve()
            && let Some(key) = key
            && let Some(doc) = self.editor.active().map(|doc| doc.id)
        {
            self.request_lsp_to(
                doc,
                key,
                Feature::ResolveAction(revisions),
                move |_, caps| {
                    caps.interactive.resolve_action.then(|| {
                        Request::Interactive(InteractiveRequest::ResolveAction(Box::new(
                            action.clone(),
                        )))
                    })
                },
            );
        } else {
            self.apply_lsp_action(wake, action, revisions);
        }
    }

    /// 先应用操作内的文本修改，再执行其命令。
    pub(super) fn apply_lsp_action(&mut self, wake: u64, action: CodeAction, revisions: Revisions) {
        if let Some(edit) = action.edit {
            self.apply_lsp_workspace(wake, edit, AfterEdit::Action(action.command, revisions));
        } else if let Some(command) = action.command {
            self.execute_lsp_action(wake, command);
        }
    }

    /// 按原服务器的会话执行操作中的命令。
    pub(super) fn execute_lsp_action(&mut self, wake: u64, command: ServerCommand) {
        let owner = self.lsp_owner();
        let hub = self.lsp_hub();
        let mut hub = hub.borrow_mut();
        let Some(key) = hub.find(wake).map(|(key, _)| key.clone()) else {
            return;
        };
        let session = self.lsp.sessions.get(&key);
        if let Some(sent) = session.and_then(|session| session.documents.values().next()) {
            let request = Request::Interactive(InteractiveRequest::Execute(command));
            hub.request(&key, owner, sent.uri.clone(), sent.revision, request);
        }
    }

    /// 返回编辑器菜单里当前文档支持的符号操作。
    pub(in crate::app) fn lsp_editor_commands(&self, doc: DocumentId) -> Vec<MenuEntry> {
        if self.editor.active().is_none_or(|active| active.id != doc) {
            return Vec::new();
        }
        let actions = self.lsp_code_actions_available();
        let rename = self.lsp_any(|caps| caps.interactive.rename);
        [
            (MenuCommand::LspCodeActions, actions),
            (MenuCommand::LspRename, rename),
        ]
        .into_iter()
        .filter_map(|(command, enabled)| enabled.then_some(MenuEntry::Item(command, true)))
        .collect()
    }
}

/// 构造字符范围 `span` 上的代码操作查询，附上与该范围重叠的诊断。
pub(in crate::app) fn actions_request(
    doc: &Document,
    caps: &winc_lsp::Capabilities,
    span: std::ops::Range<usize>,
    only: Option<&'static str>,
    automatic: bool,
) -> Option<Request> {
    let rope = doc.text().rope()?;
    let encoding = caps.encoding;
    let protocol = |from, to| {
        Some(Range {
            start: encoding.position(rope, from)?,
            end: encoding.position(rope, to)?,
        })
    };
    let first = rope.char_to_line(span.start.min(rope.len_chars()));
    let last = rope.char_to_line(span.end.min(rope.len_chars()));
    let diagnostics = doc
        .lsp_diagnostics(first..last + 1)
        .filter_map(|(range, diagnostic)| {
            if range.start > span.end || range.end < span.start {
                return None;
            }
            let mut item = diagnostic.clone();
            item.range = protocol(range.start, range.end)?;
            Some(item)
        })
        .collect();
    let range = protocol(span.start, span.end)?;
    Some(Request::Interactive(InteractiveRequest::Actions {
        range,
        diagnostics,
        only,
        automatic,
    }))
}

/// 代码操作在菜单中的分组，按菜单中的顺序排列。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum ActionGroup {
    /// 协议类别为 `quickfix` 或其子类别。
    QuickFix,
    /// 协议类别为 `refactor` 或其子类别。
    Refactor,
    /// `source` 等其他类别，以及未给出类别的操作。
    Other,
}

impl ActionGroup {
    /// 按协议类别的层级前缀确定操作所属的分组。
    pub(crate) fn of(action: &CodeAction) -> Self {
        match action.kind.as_deref() {
            Some(kind) if code_action_kind_within(kind, "quickfix") => Self::QuickFix,
            Some(kind) if code_action_kind_within(kind, "refactor") => Self::Refactor,
            _ => Self::Other,
        }
    }

    /// 返回菜单中的组名。
    fn label(self) -> &'static str {
        match self {
            Self::QuickFix => t!("lsp-quick-fix"),
            Self::Refactor => t!("lsp-actions-refactor"),
            Self::Other => t!("lsp-actions-other"),
        }
    }
}

/// 操作是否让行号栏亮起灯泡：可用，且不是整个文件的 `source` 类操作。
///
/// 整理导入、生成代码这类操作几乎在每一行都有，只出现在菜单里，不单独提示。
fn lights_gutter(action: &CodeAction) -> bool {
    action.disabled.is_none()
        && !action
            .kind
            .as_deref()
            .is_some_and(|k| code_action_kind_within(k, "source"))
}

/// 按分组排列操作，组内优先操作在前，其余保持服务器给出的顺序。
pub(super) fn sort_actions(actions: &mut Found) {
    actions
        .items
        .sort_by_key(|(_, action)| (ActionGroup::of(action), !action.preferred));
}

/// 为已按 [`sort_actions`] 排列的操作生成菜单项；只有一组时不加组名。
fn action_menu(items: &[(u64, CodeAction)]) -> Vec<MenuEntry> {
    let groups = items.chunk_by(|(_, a), (_, b)| ActionGroup::of(a) == ActionGroup::of(b));
    let titled = groups.clone().nth(1).is_some();
    let mut menu = Vec::with_capacity(items.len());
    let mut index = 0;
    for group in groups {
        if titled {
            if index != 0 {
                menu.push(MenuEntry::Separator);
            }
            menu.push(MenuEntry::Item(MenuCommand::LspActionGroup(index), false));
        }
        for (_, action) in group {
            let enabled = action.disabled.is_none();
            menu.push(MenuEntry::Item(MenuCommand::LspApplyAction(index), enabled));
            index += 1;
        }
    }
    menu
}
