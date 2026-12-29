//! 插件页面上的输入框：键盘焦点、按键、改动的合并发送与提交。

use winc_config::Json;
use winit::event::KeyEvent;

use super::super::pages::{MAX_CODE_TEXT, PageField, controls::InputKind};
use super::*;
use crate::app::input::keyboard::EditorKey;

/// 按当前分支中的数值增减一步，保留尚未输入完整或超出范围的数值。
fn step_number(field: &mut TextField, kind: InputKind, up: bool) -> bool {
    let text = field.text();
    let number = if text.is_empty() { "0" } else { text };
    let step = if up { 1 } else { -1 };
    let value = match kind {
        InputKind::Int => number
            .parse::<i64>()
            .ok()
            .and_then(|n| n.checked_add(step))
            .map(|n| n.to_string()),
        InputKind::Float => number
            .parse::<f64>()
            .ok()
            .filter(|n| n.is_finite())
            .map(|n| (n + step as f64).to_string()),
        _ => return false,
    };
    value.is_some_and(|value| value != field.text() && field.rewrite(&value))
}

/// 在选区起点换行，延续该行在插入点之前的缩进。
fn newline(field: &mut TextField) -> bool {
    let (from, to) = field.selection();
    let text = field.text();
    let line = text[..from].rsplit('\n').next().unwrap_or_default();
    let indent = &line[..line.len() - line.trim_start_matches([' ', '\t']).len()];
    if text[..from].chars().count() + text[to..].chars().count() + indent.len() >= MAX_CODE_TEXT {
        return false;
    }
    field.insert(&format!("\n{indent}"))
}

/// 增减选中各行的缩进，保留选区方向。选区恰好止于下一行行首时不改动该行。
fn indent_lines(field: &mut TextField, outdent: bool) -> bool {
    let text = field.text();
    let (from, to) = field.selection();
    let first = text[..from].rfind('\n').map_or(0, |i| i + 1);
    let last = if to > from && text[..to].ends_with('\n') {
        to - 1
    } else {
        to
    };
    let unit = if text.lines().any(|line| line.starts_with('\t')) {
        "\t"
    } else {
        "    "
    };
    let mut result = String::from(&text[..first]);
    let mut start = first;
    let mut left = from;
    let right;
    loop {
        let rest = &text[start..];
        let end = rest.find('\n').map_or(text.len(), |at| start + at + 1);
        let remove = match (outdent, rest.starts_with('\t')) {
            (false, _) => 0,
            (true, true) => 1,
            (true, false) => rest.bytes().take(4).take_while(|&c| c == b' ').count(),
        };
        if !outdent {
            result.push_str(unit);
        }
        let adjust = |pos: usize| result.len() + pos.saturating_sub(start + remove);
        if start == first {
            left = adjust(from);
        }
        let adjusted_end = adjust(to);
        result.push_str(&text[start + remove..end]);
        if end > last || end == text.len() && !rest.ends_with('\n') {
            right = adjusted_end;
            result.push_str(&text[end..]);
            break;
        }
        start = end;
    }
    if result == text || result.chars().count() > MAX_CODE_TEXT {
        return false;
    }
    let backwards = field.caret() == from;
    field.rewrite(&result);
    field.set_caret(if backwards { right } else { left }, false);
    field.set_caret(if backwards { left } else { right }, true);
    true
}

/// 统计代码框粘贴文字在行尾归一化（`CRLF`/`CR` 视为单个 `\n`）后的字符数；
/// 超长或含不支持的控制字符时拒绝整段文字。
fn pasted_code_length(text: &str) -> Option<usize> {
    if text.len() > 4 * MAX_CODE_TEXT {
        return None;
    }
    let mut count = 0;
    let mut cr = false;
    for c in text.chars() {
        let prev = std::mem::replace(&mut cr, c == '\r');
        match c {
            '\n' if prev => continue,
            '\r' | '\n' | '\t' => {}
            _ if c.is_control() => return None,
            _ => {}
        }
        count += 1;
        if count > MAX_CODE_TEXT {
            return None;
        }
    }
    Some(count)
}

impl App {
    /// 指针下的代码框优先滚动，到达边界后由页面接收滚轮。
    pub(in crate::app) fn scroll_code_cell(
        &mut self,
        doc: DocumentId,
        at: (f32, f32),
        dy: f32,
    ) -> bool {
        let Some((_, hit)) = self.hits.plugin_page.iter().find(|(rect, hit)| {
            hit.doc == doc
                && matches!(hit.kind, HitKind::Field(_))
                && rect.contains(at.0, at.1)
                && hit.stamp == self.page_hit_stamp(doc)
        }) else {
            return false;
        };
        let id = Arc::clone(&hit.id);
        let Some(page) = self.plugin_page_mut(doc) else {
            return false;
        };
        let Some(input) = page
            .inputs
            .iter_mut()
            .find(|input| input.language.is_some() && input.id == *id)
        else {
            return false;
        };
        let view = &mut input.field.view;
        let rows = view.last_row() + 1;
        let max = (rows as f32 * view.line_height - view.area.h).max(0.0);
        let next = (view.scroll - dy).clamp(0.0, max);
        let moved = next != view.scroll;
        view.scroll = next;
        if moved {
            page.view.scrolled = Some(Instant::now());
        }
        moved
    }

    /// 键盘作用的插件页面（见 [`App::keyboard_page`]）上焦点所在的输入框，焦点不在输入框上时
    /// 返回 `None`。
    pub(in crate::app) fn focused_page_field(&mut self) -> Option<&mut PageField> {
        if self.focus != Focus::PageField {
            return None;
        }
        let doc = self.keyboard_page()?;
        if self.ink_typing(doc) {
            return self.ink_input(doc);
        }
        self.plugin_page_mut(doc)?.focused_input()
    }
    /// 返回当前键盘目标的页面输入框及其稳定标识，供组字提交核对同一字段。
    pub(in crate::app) fn current_page_field_identity(&self) -> Option<(DocumentId, u64)> {
        if self.focus != Focus::PageField {
            return None;
        }
        let doc = self.keyboard_page()?;
        if self.ink_typing(doc) {
            return self.ink_input_identity(doc).map(|id| (doc, id));
        }
        let page = self.plugin_page(doc)?;
        if !matches!(page.state, PageState::Ready(_)) {
            return None;
        }
        let focus = page.focus.as_deref()?;
        let slot = page
            .inputs
            .iter()
            .find(|slot| slot.id == focus && !slot.disabled)?;
        Some((doc, slot.instance))
    }

    /// 键盘作用的插件页面上是否有焦点所在的输入框。
    fn page_field_shown(&self) -> bool {
        let Some(doc) = self.keyboard_page() else {
            return false;
        };
        self.ink_typing(doc)
            || self.plugin_page(doc).is_some_and(|page| {
                let focus = page.focus.as_deref();
                focus.is_some_and(|focus| {
                    page.inputs
                        .iter()
                        .any(|input| input.id == focus && !input.disabled)
                })
            })
    }

    /// 把页面 `doc` 的焦点交给输入框 `id`，键盘输入进入输入框。
    pub(in crate::app) fn focus_page_field(&mut self, doc: DocumentId, id: String) {
        let Some(page) = self.plugin_page_mut(doc) else {
            return;
        };
        if !matches!(page.state, PageState::Ready(_))
            || !page
                .inputs
                .iter()
                .any(|input| input.id == id && !input.disabled)
        {
            return;
        }
        page.view.selection = None;
        page.focus = Some(id);
        if let Some(plugins) = self.plugins.as_mut() {
            plugins.pages.typing = Some(doc);
        }
        self.set_focus(Focus::PageField);
    }

    /// 页面 `doc` 的焦点离开输入框：收起它的选区，去掉页面焦点，键盘输入回到页面（见
    /// [`App::page_home_focus`]）。焦点不在输入框上时不改变页面焦点。
    pub(in crate::app) fn leave_page_field(&mut self, doc: DocumentId) {
        if let Some(page) = self.plugin_page_mut(doc)
            && let Some(input) = page.focused_input()
        {
            let caret = input.field.caret();
            input.field.set_caret(caret, false);
            page.focus = None;
        }
        if self.focus == Focus::PageField {
            if let Some(plugins) = &mut self.plugins {
                plugins.pages.typing = None;
            }
            self.set_focus(self.page_home_focus(doc));
        }
    }

    /// 处理键盘焦点在页面输入框中时的按键 `event`：先由 [`Self::page_field_key`] 处理，其余
    /// 交给输入框。输入框已不在页面上时键盘输入回到页面，按键交给页面所在的编辑区、侧栏或面板。
    pub(in crate::app) fn on_key_page_field(&mut self, event: &KeyEvent, base: &str, cmd: bool) {
        if !self.page_field_shown() {
            let Some(doc) = self.keyboard_page() else {
                self.set_focus(Focus::Editor);
                return;
            };
            let home = self.page_home_focus(doc);
            self.set_focus(home);
            match home {
                Focus::SidebarPage => self.on_key_sidebar_page(event),
                Focus::PanelPage => self.on_key_panel_page(event),
                Focus::DockPage => self.on_key_dock_page(event),
                Focus::SectionPage(doc) => self.on_key_section_page(doc, event),
                _ => self.on_key_editor(&EditorKey::of(event), cmd),
            }
            return;
        }
        if !self.page_field_key(&event.logical_key, cmd) {
            self.on_key_field(event, base, cmd);
        }
    }

    /// 页面输入框自己处理的按键 `key`，返回是否已处理。
    ///
    /// 代码框中 `Tab` 和 `⇧Tab` 增减缩进，`⇧↩` 提交。其他输入框中制表键移动焦点。
    /// `Esc` 离开输入框。单行输入框中回车提交，多行输入框中回车换行，
    /// `⌘↩`（macOS 以外为 `Ctrl+↩`）提交。回车提交的多行输入框中，回车提交，`⇧↩` 换行，
    /// 输入法正在组字时回车不做任何事。
    pub(in crate::app) fn page_field_key(&mut self, key: &Key, cmd: bool) -> bool {
        self.clear_ime_empty_wait();
        let Some(doc) = self.keyboard_page() else {
            return false;
        };
        if matches!(key, Key::Named(NamedKey::Enter)) && !self.ime.field_preedit.is_empty() {
            return true;
        }
        if !matches!(key, Key::Named(NamedKey::Escape)) {
            self.page_interaction(Some(doc));
        }
        self.set_page_keyboard(true);
        if self.ink_typing(doc) {
            match key {
                Key::Named(NamedKey::Escape) => {
                    self.finish_caption(doc, true);
                }
                Key::Named(NamedKey::Enter) if !cmd => self.edit_field(|f| f.insert("\n")),
                Key::Named(NamedKey::Tab | NamedKey::Enter) => {
                    self.finish_caption(doc, false);
                }
                _ => return false,
            }
            return true;
        }
        if self.send_declared_key(doc, key) {
            self.request_redraw();
            return true;
        }
        let shift = self.pointer.modifiers.shift_key();
        let enter_submits = self
            .plugin_page(doc)
            .is_some_and(|page| page.enter_submits());
        let Some(input) = self.focused_page_field() else {
            return false;
        };
        let code = input.language.is_some();
        let multiline = input.field.is_multiline();
        match key {
            Key::Named(dir @ (NamedKey::ArrowUp | NamedKey::ArrowDown))
                if !cmd && matches!(input.kind, InputKind::Int | InputKind::Float) =>
            {
                let kind = input.kind;
                self.edit_field(|field| step_number(field, kind, *dir == NamedKey::ArrowUp));
            }
            Key::Named(NamedKey::Tab) if code && !cmd => {
                self.edit_field(|field| indent_lines(field, shift));
            }
            Key::Named(NamedKey::Tab) if !cmd => self.move_page_focus(doc, shift),
            Key::Named(NamedKey::Escape) => {
                let anchor = input.id.clone();
                self.leave_page_field(doc);
                if let Some(page) = self.plugin_page_mut(doc) {
                    page.focus = Some(anchor);
                }
                self.report_page_focus();
            }
            Key::Named(NamedKey::Enter) if code && !shift && !cmd => self.edit_field(newline),
            Key::Named(NamedKey::Enter) if code => self.submit_page_field(doc),
            Key::Named(NamedKey::Enter) if multiline && enter_submits && !cmd && !shift => {
                self.submit_page_field(doc);
            }
            Key::Named(NamedKey::Enter) if multiline && !cmd => {
                self.edit_field(|field| field.insert("\n"));
            }
            Key::Named(NamedKey::Enter) => self.submit_page_field(doc),
            _ => return false,
        }
        self.request_redraw();
        true
    }

    /// 输入框声明了按键 `key` 且输入法没有在组字时，把它发给插件而不执行默认动作，返回是否发出。
    ///
    /// 方向键、制表键、回车和 `Esc` 只在没有 `Ctrl`、`Alt`、`⌘` 时匹配，`⇧` 只用于 `shift+tab`。
    fn send_declared_key(&mut self, doc: DocumentId, key: &Key) -> bool {
        let modifiers = self.pointer.modifiers;
        let name = match (key, modifiers.shift_key()) {
            _ if modifiers.control_key() || modifiers.alt_key() || modifiers.super_key() => {
                return false;
            }
            (Key::Named(NamedKey::ArrowUp), false) => "up",
            (Key::Named(NamedKey::ArrowDown), false) => "down",
            (Key::Named(NamedKey::Tab), false) => "tab",
            (Key::Named(NamedKey::Tab), true) => "shift+tab",
            (Key::Named(NamedKey::Enter), false) => "enter",
            (Key::Named(NamedKey::Escape), false) => "escape",
            _ => return false,
        };
        if !self.ime.field_preedit.is_empty()
            || !self
                .plugin_page(doc)
                .is_some_and(|page| page.declares_key(name))
        {
            return false;
        }
        let Some(id) = self.plugin_page(doc).and_then(|page| page.focus.clone()) else {
            return false;
        };
        self.send_page_event(doc, PageEvent::Key { id, key: name });
        true
    }

    /// 代码框在替换选区之前核对整次输入，避免写入不完整的源代码。
    pub(in crate::app) fn insert_field_text(&mut self, text: &str) {
        if self.focus == Focus::PageField
            && let Some(input) = self
                .focused_page_field()
                .filter(|input| input.language.is_some())
        {
            let field = &input.field;
            let (from, to) = field.selection();
            let current = field.text();
            let fits = pasted_code_length(text).is_some_and(|n| {
                current.len() - (to - from) + n <= MAX_CODE_TEXT
                    || current[..from].chars().count() + current[to..].chars().count() + n
                        <= MAX_CODE_TEXT
            });
            if !fits {
                self.notify(NoticeKind::Error, t!("plugin-page-code-rejected"));
                return;
            }
        }
        self.edit_field(|field| field.insert(text));
    }

    /// 例如在空框粘贴后立刻撤销，只有文字分支发生了编辑。图片成功时不能标脏或发空输入。
    pub(in crate::app) fn deferred_field_edited(&mut self) {
        let Some(doc) = self.keyboard_page() else {
            return;
        };
        let Some(input) = self.focused_page_field().filter(|i| !i.changed) else {
            return;
        };
        let id = input.id.clone();
        let mut value = input.field.field_value();
        value.deferred_only = true;
        self.send_page_event(doc, PageEvent::Input { id, value });
    }

    /// 记下输入框的改动，留待合并发送。
    pub(in crate::app) fn page_field_edited(&mut self) {
        let Some(doc) = self.keyboard_page() else {
            return;
        };
        if self.ink_typing(doc)
            && let Some(i) = self.ink_input(doc)
        {
            i.edited();
            if let Some(page) = self.plugin_page_mut(doc) {
                page.local_revision += 1
            }
            self.mark_page_unsaved(doc);
            return;
        }
        self.record_field_edit(doc, None);
    }

    /// 后台粘贴更新原输入框，无需临时移动键盘焦点。
    pub(super) fn record_field_edit(&mut self, doc: DocumentId, target: Option<&str>) {
        let Some(page) = self.plugin_page_mut(doc) else {
            return;
        };
        let Some(id) = target.or(page.focus.as_deref()) else {
            return;
        };
        let persistent = page.editing.persists(id, true);
        let Some(input) = page.inputs.iter_mut().find(|i| i.id == id && !i.disabled) else {
            return;
        };
        let input = &mut **input;
        input.edited();
        let chars = input.field.text().chars().count();
        let old = std::mem::replace(&mut input.chars, chars);
        input.changed = true;
        input.local = true;
        if input.field.is_multiline() {
            let id = Arc::from(input.id.as_str());
            page.view.edit = (page.view.edit.0 + 1, Some(id));
            page.view.geometry += 1;
        }
        if persistent {
            page.local_revision += 1;
            self.page_modified(doc);
        }
        if let Some(plugins) = self.plugins.as_mut() {
            plugins.pages.field_changed(doc, old, chars);
        }
    }

    /// 发出各页面尚未发出的改动：每个输入框一条 `winc/input`，带最新的文字，每个控件的每个
    /// 属性一条 `winc/change`，带最新的值。没有尚未发出的改动时立即返回。
    pub(in crate::app) fn flush_page_inputs(&mut self) {
        let Some(plugins) = (self.plugins.as_mut()).filter(|plugins| plugins.pages.pending) else {
            return;
        };
        let values = plugins.pages.take_value_changes();
        self.flush_page_fields();
        for (doc, plugin, page, event) in values {
            self.page_tab_event(&plugin, &page, Some(doc), event);
        }
    }

    /// 删除子节点前先收齐文字，控件索引要等发布时才能确定。
    pub(in crate::app::plugins) fn flush_page_fields(&mut self) {
        let Some(plugins) = (self.plugins.as_mut()).filter(|plugins| plugins.pages.pending) else {
            return;
        };
        let changes = plugins.pages.take_changes();
        for (doc, plugin, page, id, value) in changes {
            self.page_tab_event(&plugin, &page, Some(doc), PageEvent::Input { id, value });
        }
    }

    /// 提交页面 `doc` 中焦点所在的输入框：尚未发出的改动先发出，再发出 `winc/submit`。
    fn submit_page_field(&mut self, doc: DocumentId) {
        let Some(input) = self
            .plugin_page_mut(doc)
            .and_then(|page| page.focused_input())
        else {
            return;
        };
        let event = PageEvent::Submit {
            id: input.id.clone(),
            value: input.field.field_value(),
        };
        self.send_page_event(doc, event);
    }

    /// 内容改变时核对焦点，原输入框消失或被禁用时将键盘交还页面。
    pub(in crate::app::plugins) fn sync_page_inputs(&mut self, doc: DocumentId) {
        let typing = self.focus == Focus::PageField && self.keyboard_page() == Some(doc);
        let Some(page) = self.plugin_page_mut(doc) else {
            return;
        };
        page.sync_view();
        let moved = page.sync_trees();
        if let Some(Reveal::Field(id, _)) = &page.view.reveal
            && page.action_of(id) != Some(PageAction::Field)
        {
            page.view.reveal = None;
        }
        if page
            .focus
            .as_deref()
            .is_some_and(|id| page.action_of(id).is_none())
        {
            page.focus = None;
        }
        if typing && page.focused_input().is_none() && !self.ink_typing(doc) {
            self.leave_page_field(doc);
        }
        for (id, item) in moved {
            let item = item.map_or(Json::Null, |item| Json::String(item.to_string()));
            self.queue_page_selection(doc, id, item);
        }
    }
}
