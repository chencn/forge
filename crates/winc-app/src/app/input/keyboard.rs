//! 键盘和输入法。
//!
//! 设置浮层打开时只处理浮层自己的按键；否则先匹配键位表中的快捷键，再按焦点分发给编辑区、
//! 各输入框、文件树和搜索结果。

mod ime;
mod settings;

pub use ime::ImeState;

use std::time::Instant;

use winit::event::{ElementState, KeyEvent};
use winit::keyboard::{Key, KeyLocation, NamedKey, PhysicalKey};
use winit::platform::modifier_supplement::KeyEventExtModifierSupplement;

use winc_core::Selection;
use winc_editor::{Command, EntryKind, segment_name};

use crate::app::{App, Drag, Focus, ResultRow};
use crate::field::{TextField, Unit};
use winc_keymap::{Action, Context, Lookup, Os, Stroke};
use winc_theme::KEYS_ROW;

/// 文件树键入跳转的重置间隔（毫秒，取自调参）。
///
/// 两次键入相隔超过该值时，重新从第一个字符开始匹配。该间隔足以连续键入文件名的前几个字符，
/// 停顿后的新一次查找也不会接在旧字符之后。
const TYPE_RESET: std::time::Duration = std::time::Duration::from_millis(800);

/// 两段组合键的第一段按下后等待第二段的最长时间（5 秒）。
///
/// 超过后等待作废，按键恢复原来的含义：否则离开键盘一段时间后的第一次按键会被当作第二段
/// 吞掉。取自调参：长于看一眼状态栏提示再按第二段所需的时间。
const CHORD_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// 等待第二段的两段组合键。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PendingChord {
    /// 已按下的第一段。
    first: Stroke,
    /// 按下第一段时的焦点；焦点移走后等待作废。
    focus: Focus,
    /// 等待作废的时刻。
    until: Instant,
}

impl PendingChord {
    /// 创建从现在起等待第二段的组合键，第一段为 `first`，焦点在 `focus`。
    pub(crate) fn new(first: Stroke, focus: Focus) -> Self {
        let until = Instant::now() + CHORD_TIMEOUT;
        Self {
            first,
            focus,
            until,
        }
    }

    /// 等待是否仍然有效：未超时，焦点仍在按下第一段时的位置。
    fn holds(&self, focus: Focus) -> bool {
        self.focus == focus && Instant::now() < self.until
    }
}

impl App {
    /// 处理键盘按下事件 `event`。
    ///
    /// 要退出时置 `Closing::quit_requested`，由应用层结束事件循环。
    ///
    /// 处理顺序：取消文件树拖动、关闭「⋯」菜单、设置浮层（模态）、键位表中的快捷键，
    /// 最后按焦点分发。
    pub(in crate::app) fn on_key(&mut self, event: &KeyEvent) {
        let composed = ime::composed_with_space(event, self.pointer.modifiers);
        let event = composed.as_ref().unwrap_or(event);
        self.key_pressed(event);
        self.sweep_ghost_text();
        self.settle_tree();
        if self.plugins.is_some()
            && event.state == ElementState::Pressed
            && !matches!(event.logical_key, Key::Named(NamedKey::Escape))
        {
            self.keyboard_page_interaction();
        }
    }

    /// [`Self::on_key`] 中按键本身的处理。
    fn key_pressed(&mut self, event: &KeyEvent) {
        self.track_tap(&event.logical_key, event.state, event.repeat);
        if event.state != ElementState::Pressed {
            return;
        }
        self.clear_ime_empty_wait();
        // 模态提示框先于下层的筛选、取色和拖动处理按键。
        let altgr = self.types_altgr(event);
        let cmd = self.command_held() && !altgr;
        if self.alert_key(&event.logical_key, cmd) || self.lsp_tip_key(event) {
            return;
        }
        if self.overlays.project_icon_dialog.is_some() {
            self.project_icon_dialog_key(&event.logical_key);
            return;
        }
        if self.overlays.color_picker.is_some() {
            match &event.logical_key {
                Key::Named(NamedKey::Escape) => {
                    self.close_color_picker(true);
                    return;
                }
                Key::Named(NamedKey::Enter) => {
                    self.close_color_picker(false);
                    return;
                }
                _ => {}
            }
        }
        // 对话框、设置、命令面板和菜单盖着完整引用弹窗时，Escape 先交给它们。
        if event.logical_key == Key::Named(NamedKey::Escape)
            && !self.overlays.has_dialog()
            && !self.overlays.picker.open
            && !self.settings.open
            && self.popup().is_none()
            && self.close_log_refs_popover()
        {
            return;
        }
        if self.table_filter_takes_input() && self.table_filter_key(&event.logical_key, cmd) {
            return;
        }
        self.dismiss_hover_card();

        let base = self.key_base(event);
        let stroke = self.stroke_of(
            &event.logical_key,
            &base,
            event.physical_key,
            event.location,
        );
        if !self.keeps_selection_toolbar(&event.logical_key, stroke) {
            self.preview.markdown.toolbar = None;
        }

        self.reset_blink();
        self.request_redraw();
        self.scroll.keyed = true;
        self.check_lsp_rename();

        if matches!(event.logical_key, Key::Named(NamedKey::Escape))
            && self.tree_dragging().is_some()
        {
            self.cancel_tree_drag();
            return;
        }
        if matches!(event.logical_key, Key::Named(NamedKey::Escape))
            && self.commit_dragging().is_some()
        {
            self.cancel_commit_drag();
            return;
        }
        if matches!(event.logical_key, Key::Named(NamedKey::Escape))
            && self.pointer.drag == Drag::MarkdownBlock
        {
            self.cancel_markdown_block_drag();
            return;
        }
        if matches!(event.logical_key, Key::Named(NamedKey::Escape)) && self.tab_dragging() {
            self.cancel_tab_drag();
            return;
        }
        if matches!(event.logical_key, Key::Named(NamedKey::Escape))
            && self.dragged_terminal_id().is_some()
        {
            self.cancel_terminal_tab_drag();
            return;
        }

        // 「⋯」菜单打开时，按任意键（单独按修饰键除外）都会先关闭菜单；按的是 `Esc` 时只关闭
        // 菜单，不再继续处理。
        let modifier = is_modifier(&event.logical_key);
        // 名字旁边的提示气泡在按下任意键（单独按修饰键除外）时淡出。
        if !modifier {
            self.dismiss_hint();
            self.dismiss_lsp_hover();
        }
        if self.popup_key(event) {
            return;
        }
        // 就地重命名时回车确认、`Esc` 取消，先于 Vim 层和键位表。
        if self.lsp_rename_key(&event.logical_key) {
            return;
        }
        // 标签页切换列表打开时，选择用的按键先给它。
        if self.tab_switch_key(event) {
            return;
        }
        // 插件运行时输入对话框是模态窗口，打开时覆盖在设置页与主界面之上。
        if self.overlays.plugin_input.is_some() {
            self.on_key_plugin_input(event, &base, cmd);
            return;
        }
        // 独立设置页上的表单优先接收按键，Esc 只取消当前操作。
        if self.overlays.form_dialog.is_some() {
            if self.picker_chooses_form_base() {
                self.on_key_picker(event, &base, cmd);
                return;
            }
            self.on_key_dialog(event, &base, cmd);
            return;
        }
        if self.settings.open {
            self.on_key_settings(event, &base, cmd);
            return;
        }

        // 全屏查看图时，关闭、缩放等按键先交给查看器处理。
        if self.diagram_view_key(&event.logical_key, &base, cmd) {
            return;
        }
        if self.snippet.is_some() && self.snippet_key(&event.logical_key) {
            return;
        }
        // 链接地址的补全列表开着时，选择、写入和关掉列表的键先给它。
        if self.suggest_key(&event.logical_key)
            || matches!(event.logical_key, Key::Named(NamedKey::Escape))
                && self.dismiss_editor_completion_on_escape()
        {
            return;
        }
        // 幽灵文本可见时由编辑器接管 Tab 接受、Esc 取消。
        if self.ghost_key(&event.logical_key) {
            return;
        }
        self.code_editor_key(&event.logical_key, event.physical_key, altgr);

        // Vim 模式开启时，编辑区的按键先交给 Vim 层，列表中的移动按键换成方向键；Vim 层不处理
        // 的按键继续按原有的顺序处理。
        // 两步组合键的第二步仍由键位表处理；Vim 没有带 `Alt` 的命令，应用绑定的 `Alt` 组合归应用。
        // 就地重命名期间按键照常输入，不交给 Vim 层。插件预览中只有焦点所在的树形列表使用列表
        // 按键。
        let preview = self.preview_has_focus();
        if self.vim.is_some()
            && !self.lsp_renaming()
            && self.input.pending_chord.is_none()
            && !self.alt_shortcut(event, &base)
            && (!preview && self.vim_key_event(event)
                || (!preview || self.page_tree_focused())
                    && self.vim_list_key(&event.logical_key, &base))
        {
            return;
        }

        // 快捷键都定义在键位表中，先查表；不是快捷键的按键（打字、方向键、回车）再交给
        // 焦点所在的部件。
        if let Some(stroke) = stroke
            && self.on_shortcut(stroke)
        {
            // 快捷键把焦点挪走了：标签上正在改的名字照输入的算。
            if self.focus != Focus::TerminalRename {
                self.finish_terminal_rename(true);
            }
            if self.focus != Focus::TabRename {
                self.finish_tab_rename(true);
            }
            return;
        }

        match self.focus {
            Focus::Editor if self.preview_has_focus() => {
                self.page_key(&event.logical_key);
            }
            Focus::Editor => self.on_key_editor(&EditorKey::of(event), cmd),
            Focus::Search | Focus::Replace => self.on_key_search(event, &base, cmd),
            Focus::Prompt => self.on_key_prompt(event, &base, cmd),
            Focus::Picker => self.on_key_picker(event, &base, cmd),
            Focus::SearchDialog | Focus::SearchMask | Focus::SearchExclude => {
                self.on_key_search_dialog(event, &base, cmd)
            }
            Focus::SearchDock => self.on_key_search_dock(&event.logical_key),
            Focus::Setting
            | Focus::Settings
            | Focus::KeySearch
            | Focus::SettingsSearch
            | Focus::PluginSearch
            | Focus::Dialog
            | Focus::PluginInput => {}
            Focus::Tree => self.on_key_tree(&event.logical_key, altgr),
            Focus::TreeFilter => self.on_key_tree_filter(event, &base, cmd),
            Focus::GlobalQuery
            | Focus::GlobalReplace
            | Focus::GlobalInclude
            | Focus::GlobalExclude => self.on_key_panel_field(event, &base, cmd),
            Focus::Results => self.on_key_results(event),
            Focus::CommitMessage => self.on_key_commit_message(event, &base, cmd),
            Focus::CommitList => self.on_key_commit_list(event),
            Focus::Outline => self.outline_key(&event.logical_key),
            Focus::LogFilter | Focus::LogBranchSearch => self.on_key_log_field(event, &base, cmd),
            Focus::GitPanel if self.log_active() => self.log_key(&event.logical_key),
            Focus::GitPanel => {}
            Focus::Terminal => self.on_key_terminal(event),
            Focus::TerminalFind => self.on_key_terminal_find(event, &base, cmd),
            Focus::TerminalRename => self.on_key_terminal_rename(event, &base, cmd),
            Focus::TabRename => self.on_key_tab_rename(event, &base, cmd),
            Focus::MavenGoal => self.on_key_maven_field(event, false, &base, cmd),
            Focus::MavenProfile => self.on_key_maven_field(event, true, &base, cmd),
            Focus::PageField => self.on_key_page_field(event, &base, cmd),
            Focus::SidebarPage => self.on_key_sidebar_page(event),
            Focus::PanelPage => self.on_key_panel_page(event),
            Focus::DockPage => self.on_key_dock_page(event),
            Focus::SectionPage(doc) => self.on_key_section_page(doc, event),
            Focus::Debug => {}
        }
    }

    /// 先于其他按键处理交给语言提示卡片的按键 `event`，返回是否已处理，见
    /// [`Self::lsp_card_stroke`]。
    fn lsp_tip_key(&mut self, event: &KeyEvent) -> bool {
        let base = self.key_base(event);
        let stroke = self.stroke_of(
            &event.logical_key,
            &base,
            event.physical_key,
            event.location,
        );
        self.lsp_card_stroke(&event.logical_key, stroke)
    }

    /// 处理交给语言提示卡片的按键 `key`（对应快捷键 `stroke`），返回是否已处理。
    ///
    /// 卡片中有选区时，复制的快捷键复制所选的文字，卡片保持显示；其余按键清除选区。指针在卡片上
    /// 或有选区时单独按下修饰键不做处理，以便按下组合键。`Esc` 收起悬停说明和诊断卡片。未处理的
    /// 按键之后照常处理，没有选区时复制的快捷键仍作用于编辑区。
    pub(in crate::app) fn lsp_card_stroke(&mut self, key: &Key, stroke: Option<Stroke>) -> bool {
        if is_modifier(key) && self.lsp_tip_held() {
            return true;
        }
        if self.lsp_tip_selected() && self.input.pending_chord.is_none() {
            let copy = stroke.is_some_and(|stroke| {
                matches!(self.lookup_shortcut(stroke, None), Lookup::Run(actions)
                    if actions.contains(&Action::Copy))
            });
            if copy && self.copy_lsp_tip() {
                return true;
            }
            self.clear_lsp_tip_selection();
        }
        if matches!(key, Key::Named(NamedKey::Escape)) {
            self.dismiss_hover_card();
            self.dismiss_lsp_hover();
        }
        false
    }

    /// 返回当前焦点对应的键位上下文，键位表按它划分适用范围。
    pub(in crate::app) fn key_context(&self) -> Context {
        match self.focus {
            Focus::Editor if self.markdown_keys() => Context::Markdown,
            // Git 面板中的日志沿用编辑区的键位：日志的命令（如 `F2` 编辑说明）绑定在编辑区上。
            // 编辑文字的命令在面板中不可用，见 `App::action_available`。
            Focus::Editor | Focus::GitPanel => Context::Editor,
            Focus::Search => Context::Find,
            Focus::Replace => Context::Replace,
            Focus::Tree => Context::Tree,
            Focus::CommitList => Context::Changes,
            // 对话框用搜索面板的键位：切换大小写、全字、正则。
            Focus::SearchDialog | Focus::SearchMask | Focus::SearchExclude => Context::Panel,
            // 终端的查找框、标签上改名字的输入框也按终端的键位：`⌘W` 关的是终端标签，`⌘F` 回到
            // 终端的查找，不进入编辑区（编辑用的快捷键见 `run_action`，留给输入框）。
            Focus::Terminal | Focus::TerminalFind | Focus::TerminalRename => Context::Terminal,
            focus if focus.in_panel() => Context::Panel,
            _ => Context::Other,
        }
    }

    /// 按键 `event` 不含修饰键时输入的字符，快捷键和输入框里的组合键（Ctrl+V 等）按它识别；
    /// 非拉丁字母的键盘上按住修饰键时换成美式键盘上的字符，见 [`winc_keymap::base_of`]。
    pub(in crate::app) fn key_base(&self, event: &KeyEvent) -> String {
        let plain = event.key_without_modifiers();
        winc_keymap::base_of(&plain, event.physical_key, self.pointer.modifiers)
    }

    /// 将一次按键转换为 [`Stroke`]，参数含义见 [`Stroke::from_event`]。
    ///
    /// 输入法正在组字时，它接管的按键属于组字，不作为快捷键。
    pub(in crate::app) fn stroke_of(
        &self,
        key: &Key,
        base: &str,
        physical: PhysicalKey,
        location: KeyLocation,
    ) -> Option<Stroke> {
        let composing = !self.ime.preedit.is_empty() || !self.ime.field_preedit.is_empty();
        let recording = self.settings.key_edit.is_some() || self.settings.recording;
        if composing && !recording && *key == Key::Named(NamedKey::Process) {
            return None;
        }
        Stroke::from_event(key, base, physical, location, self.pointer.modifiers)
    }

    /// Windows 上按键 `event` 是否为以左侧的 `Ctrl`+`Alt` 代替 `AltGr` 键入的字符。没有绑定快捷键的
    /// 这种组合按输入处理，两个修饰键不起作用。
    ///
    /// 只计入与不含修饰键时不同的可见字符，不区分二者的布局上的组合不算输入。
    pub(in crate::app) fn types_altgr(&self, event: &KeyEvent) -> bool {
        cfg!(windows)
            && self.pointer.modifiers.control_key()
            && self.pointer.modifiers.alt_key()
            && event.text.as_deref().is_some_and(|text| {
                !text.chars().any(char::is_control)
                    && event.key_without_modifiers().to_text() != Some(text)
            })
    }

    /// 按键 `event` 是否为应用在当前上下文中绑定的 `Alt` 组合；`Ctrl`+`Alt`（AltGr）不算。
    fn alt_shortcut(&self, event: &KeyEvent, base: &str) -> bool {
        let stroke =
            || self.stroke_of(&event.logical_key, base, event.physical_key, event.location);
        self.pointer.modifiers.alt_key()
            && !self.pointer.modifiers.control_key()
            && stroke().is_some_and(|stroke| self.binds(stroke))
    }

    /// 应用是否在当前的上下文中绑定了按键 `stroke`，含两步组合键的第一步。
    pub(in crate::app) fn binds(&self, stroke: Stroke) -> bool {
        if self.plugin_key(stroke, None).is_some() {
            return true;
        }
        let lookup = self.lookup_shortcut(stroke, None);
        !matches!(lookup, Lookup::None)
    }

    /// 放弃等待中的两段组合键，撤下状态栏的提示；没有在等待时不做任何事。
    ///
    /// 窗口失去焦点时调用：第二段不会再来，等待留到回来以后会吞掉第一次按键。
    pub(in crate::app) fn cancel_chord(&mut self) {
        if self.input.pending_chord.take().is_some() {
            self.request_redraw();
        }
    }

    /// 返回等待第二段的组合键中已按下的第一段；没有在等待时返回 `None`。
    pub(in crate::app) fn pending_stroke(&self) -> Option<Stroke> {
        self.input.pending_chord.map(|chord| chord.first)
    }

    /// 等待第二段时状态栏显示的提示；没有在等待时返回 `None`。
    ///
    /// 提示由等待状态决定，不占用临时消息，等待期间的其他消息不会将其覆盖。
    pub(crate) fn chord_hint(&self) -> Option<String> {
        let key = self.pending_stroke()?.label(Os::CURRENT);
        Some(winc_i18n::t!("cmd-chord-pending", key = key))
    }

    /// 等待第二段超时时放弃等待，撤下提示；返回下一次需要检查的时刻，没有在等待时返回 `None`。
    pub(in crate::app) fn chord_tick(&mut self, now: Instant) -> Option<Instant> {
        let until = self.input.pending_chord?.until;
        if now < until {
            return Some(until);
        }
        self.cancel_chord();
        None
    }

    /// 焦点已离开按下第一段时的位置时放弃等待中的两段组合键。
    ///
    /// 点击、命令面板或菜单移走焦点后，后续按键属于新的位置，不再作为第二段。
    pub(in crate::app) fn drop_moved_chord(&mut self) {
        if self
            .input
            .pending_chord
            .is_some_and(|chord| chord.focus != self.focus)
        {
            self.cancel_chord();
        }
    }

    /// 是否已作为快捷键处理按键 `stroke`。
    ///
    /// 是快捷键则执行并返回 `true`；是两步组合键的第一步则等待第二步，同样返回 `true`。
    /// 不是快捷键时返回 `false`，按键交给焦点所在的部件。
    pub(in crate::app) fn on_shortcut(&mut self, stroke: Stroke) -> bool {
        let table = winc_keymap::current();

        // 程序开始运行或输入策略改变后，旧的组合键等待不能继续截获程序输入。
        if self.focus == Focus::Terminal
            && self.input.pending_chord.is_some()
            && (!self.terminal_at_prompt()
                || self.config.terminal_application_priority == Some(true))
        {
            self.cancel_chord();
        }

        if let Some(chord) = self.input.pending_chord.take() {
            self.request_redraw();
            // 等待已经作废：这次按键按原来的含义处理。
            let first = chord.first;
            if !chord.holds(self.focus) {
                return self.on_shortcut(stroke);
            }
            if stroke.key == winc_keymap::KeyCode::Escape {
                return true;
            }
            if let Some(key) = self.plugin_key(stroke, Some(first))
                && let Some(handled) = self.run_plugin_key(key)
            {
                return handled;
            }
            match self.lookup_shortcut(stroke, Some(first)) {
                Lookup::Run(actions)
                    if actions
                        .iter()
                        .any(|&a| self.run_action(self.keyboard_action(a))) => {}
                _ => {
                    let keys =
                        format!("{} {}", first.label(Os::CURRENT), stroke.label(Os::CURRENT));
                    self.flash(winc_i18n::t!("cmd-chord-unassigned", keys = keys));
                }
            }
            return true;
        }

        // 在提交列表里点文件后焦点留在列表上，差异显示在编辑区：在差异里导航的快捷键也要生效，焦点
        // 不移动，上下键仍然在列表里选文件。
        if self.focus == Focus::CommitList
            && (self.diff_active() || self.combined_active())
            && let Lookup::Run(actions) = winc_keymap::lookup(&table, stroke, None, Context::Editor)
            && let Some(&action) = actions.iter().find(|a| a.navigates_diff())
        {
            return self.run_action(action);
        }

        let lookup = match self.plugin_key(stroke, None) {
            Some(key) => match self.run_plugin_key(key) {
                Some(handled) => return handled,
                None => Lookup::Chord,
            },
            None => self.lookup_shortcut(stroke, None),
        };
        match lookup {
            Lookup::Run(actions)
                if self.focus == Focus::Terminal
                    && self.run_terminal_shortcut(stroke, &actions) =>
            {
                true
            }
            Lookup::Run(actions) => actions
                .into_iter()
                .any(|a| self.run_action(self.keyboard_action(a))),
            Lookup::Chord => {
                // 状态栏的提示（见 `chord_hint`）保留到第二段到来或等待作废；此前的消息属于上一次
                // 操作，不在等待结束后再次出现。
                self.status.message = None;
                self.status.until = None;
                self.input.pending_chord = Some(PendingChord::new(stroke, self.focus));
                // 第二段可能在下一帧之前到来，立即停用输入法（见 `update_ime_area`）。
                self.update_ime_area();
                self.request_redraw();
                true
            }
            Lookup::None => false,
        }
    }

    /// 返回按键触发 `action` 时实际执行的命令。
    ///
    /// 没有打开的标签时（开始页），「关闭标签页」的快捷键改为关闭窗口：关掉最后一个标签后再按
    /// 一次 `⌘W`（其他平台为 `Ctrl+W`）关闭窗口，关的是最后一个窗口时按平台的规则退出。只对按键
    /// 生效，在命令面板里选「关闭标签页」不会关闭窗口。焦点在 Git 面板中时关闭的是面板中的日志。
    pub(in crate::app) fn keyboard_action(&self, action: Action) -> Action {
        if action == Action::CloseTab
            && self.editor.documents.is_empty()
            && !self.git_panel_focused()
        {
            Action::CloseWindow
        } else {
            action
        }
    }

    /// 处理焦点在编辑区时的按键：移动光标、翻页、换行、缩进、删除和键入。
    pub(in crate::app) fn on_key_editor(&mut self, event: &EditorKey, cmd: bool) {
        // 单独的修饰键不对内容做任何操作；按住时系统重复送来，不能因此滚动到光标处。
        if is_modifier(event.key) {
            return;
        }
        if self.editor.active.is_none() {
            if !event.repeat {
                self.setup_key(event.key);
            }
            return;
        }
        if self.page_key(event.key) {
            return;
        }
        // 面板模式下日志在 Git 面板中，按键经 `Focus::GitPanel` 交给它。
        if !self.git.panel.docked && self.log_active() {
            self.log_key(event.key);
            return;
        }
        let diff = self.combined_active() || self.editor.active().is_some_and(|d| d.diff.is_some());
        // 差异中查找条开着时 `Esc` 先关查找条（同普通编辑区），之后才收起选区、结束编辑或回到日志。
        if diff && self.bars.find.open && *event.key == Key::Named(NamedKey::Escape) {
            self.close_search();
            return;
        }
        // 「未提交的更改」：当前段里有光标或选区时按键交给它，否则滚动整个标签。
        if self.combined_active() {
            if self.combined_caret()
                && self
                    .in_combined_current(|app| app.on_key_editor(event, cmd))
                    .is_some()
            {
                return;
            }
            self.diff_key(event.key, cmd);
            return;
        }
        if self.hex_active() {
            self.hex_key(event.key, cmd);
            return;
        }
        if self.editor.active().is_some_and(|d| d.diff.is_some()) {
            if !self.diff_edit_key(event, cmd) {
                self.diff_key(event.key, cmd);
            }
            return;
        }
        if self.markdown_key(event.key, cmd)
            || self.table_key(event.key, cmd)
            || self.pdf_key(event.key)
        {
            return;
        }
        // 改动卡片开着时 `Esc` 先关卡片。
        if self.git.changes.popup.is_some() && *event.key == Key::Named(NamedKey::Escape) {
            self.git.changes.popup = None;
            self.request_redraw();
            return;
        }

        let shift = self.pointer.modifiers.shift_key();
        // 带 `⌘` / `Ctrl` 但键位表中没有的组合不处理，不会被当作输入或移动。
        let control = cmd || (cfg!(target_os = "macos") && self.pointer.modifiers.control_key());

        // macOS：`⌘←` / `⌘→` 到行首行尾，`⌘↑` / `⌘↓` 到文件首尾，`⌥←` / `⌥→` 按词移动；
        // 其他平台用 `Ctrl←` / `Ctrl→` 按词移动。
        let extend = shift;
        let word = if cfg!(target_os = "macos") {
            self.pointer.modifiers.alt_key()
        } else {
            cmd
        };
        let jump = cfg!(target_os = "macos") && cmd;

        let command = match event.key {
            Key::Named(NamedKey::ArrowLeft) if jump => Command::LineStart { extend },
            Key::Named(NamedKey::ArrowRight) if jump => Command::LineEnd { extend },
            Key::Named(NamedKey::ArrowUp) if jump => Command::DocStart { extend },
            Key::Named(NamedKey::ArrowDown) if jump => Command::DocEnd { extend },
            Key::Named(NamedKey::ArrowLeft) => Command::MoveLeft { word, extend },
            Key::Named(NamedKey::ArrowRight) => Command::MoveRight { word, extend },
            // 移动行、复制行在键位表中定义；没有匹配的 `⌥↑` / `⌥↓` 组合不处理。
            Key::Named(NamedKey::ArrowUp | NamedKey::ArrowDown)
                if self.pointer.modifiers.alt_key() =>
            {
                return;
            }
            Key::Named(NamedKey::ArrowUp) => Command::MoveUp { extend },
            Key::Named(NamedKey::ArrowDown) => Command::MoveDown { extend },
            Key::Named(NamedKey::PageUp) => Command::PageUp { extend },
            Key::Named(NamedKey::PageDown) => Command::PageDown { extend },
            Key::Named(NamedKey::Home) if cmd => Command::DocStart { extend },
            Key::Named(NamedKey::End) if cmd => Command::DocEnd { extend },
            Key::Named(NamedKey::Home) => Command::LineStart { extend },
            Key::Named(NamedKey::End) => Command::LineEnd { extend },
            Key::Named(NamedKey::Enter | NamedKey::Tab) if control => return,
            // Markdown 源代码中列表项、引用续写记号（`App::source_markdown_enter`）。
            Key::Named(NamedKey::Enter) if !shift && self.source_markdown_enter() => return,
            Key::Named(NamedKey::Enter) => Command::Newline,
            // Markdown 源代码中列表项的层级（`App::source_markdown_list_shift`）。
            Key::Named(NamedKey::Tab) if self.source_markdown_list_shift(shift) => return,
            Key::Named(NamedKey::Tab) if shift => Command::Outdent,
            Key::Named(NamedKey::Tab) if self.expand_snippet_prefix() => return,
            Key::Named(NamedKey::Tab) => Command::Indent,
            Key::Named(NamedKey::Backspace) => Command::Backspace { word },
            Key::Named(NamedKey::Delete) => Command::Delete { word },
            Key::Named(NamedKey::Escape) => {
                if self.bars.find.open {
                    self.close_search();
                } else if let Some(doc) = self.editor.active_mut() {
                    doc.selection = Selection::point(doc.selection.head);
                }
                return;
            }
            _ => {
                // 普通字符输入；输入法提交的文字由 `Ime::Commit` 处理。
                if !control
                    && let Some(text) = event.text
                    && !text.chars().any(char::is_control)
                {
                    self.insert_typed_text(text.to_string());
                }
                return;
            }
        };

        self.run_key_command(command);
    }

    /// 在编辑区执行按键或快捷键对应的命令 `command`。
    pub(in crate::app) fn run_key_command(&mut self, command: Command) {
        let head = self.editor.active().map(|d| (d.selection.head, d.revision));
        self.run(command);
        // 可编辑的 Markdown 预览：只移动了光标时，不停留在预览中不显示的块标记里。
        if let Some((head, revision)) = head
            && self.editor.active().is_some_and(|d| d.revision == revision)
        {
            self.live_settle_caret(head);
        }
    }

    /// 像在编辑区按下 `key` 一样处理：只带 `⇧`（`shift` 为真且按着 `⇧` 时），其余修饰键不算。
    ///
    /// 键位表中等同于方向键、删除键的命令（macOS 的 `⌃N`、`⌃H` 等）由此执行，Markdown 预览、
    /// 表格、差异和十六进制视图都按真的按下这个键处理。
    pub(in crate::app) fn press_editor_key(&mut self, key: NamedKey) {
        if self.focus != Focus::Editor {
            return;
        }
        let held = self.pointer.modifiers;
        self.pointer.modifiers = held & winit::keyboard::ModifiersState::SHIFT;
        let key = Key::Named(key);
        let event = EditorKey {
            key: &key,
            text: None,
            repeat: false,
        };
        self.on_key_editor(&event, false);
        self.pointer.modifiers = held;
    }

    /// 处理查找条（查找、替换输入框）中的按键。
    ///
    /// - 查找输入框中，`↩` 查找下一个，`⇧↩` 查找上一个；替换输入框中，`↩` 替换当前匹配
    ///   （全部替换在键位表中定义）。`⌃↩` 插入换行，`↑` / `↓` 翻阅历史，见
    ///   [`App::find_field_key`]。
    /// - `Tab` 在两个输入框之间切换。其余按键交给输入框。
    fn on_key_search(&mut self, event: &KeyEvent, base: &str, cmd: bool) {
        let shift = self.pointer.modifiers.shift_key();
        let replacing = self.focus == Focus::Replace;
        if self.vim_find_key(&event.logical_key, replacing) {
            return;
        }

        if self.find_field_key(&event.logical_key) {
            return;
        }
        match &event.logical_key {
            Key::Named(NamedKey::Escape) => self.close_search(),
            Key::Named(NamedKey::Enter) if replacing => self.replace_current(),
            Key::Named(NamedKey::Enter) => self.find_next(shift),
            Key::Named(NamedKey::Tab) if self.bars.find.replace_open => {
                let focus = if replacing {
                    Focus::Search
                } else {
                    Focus::Replace
                };
                self.set_focus(focus);
            }
            Key::Named(NamedKey::Tab) => self.set_focus(Focus::Editor),
            _ => self.on_key_field(event, base, cmd),
        }
    }

    /// 处理侧栏搜索面板四个输入框中的按键。
    fn on_key_panel_field(&mut self, event: &KeyEvent, base: &str, cmd: bool) {
        let shift = self.pointer.modifiers.shift_key();
        let multiline = matches!(self.focus, Focus::GlobalQuery | Focus::GlobalReplace);

        match &event.logical_key {
            Key::Named(NamedKey::Escape) => self.leave_panel(),
            Key::Named(NamedKey::ArrowUp) if cmd => self.step_panel_focus(true),
            Key::Named(NamedKey::ArrowDown) if cmd => self.step_panel_focus(false),
            key if multiline && self.find_field_key(key) => {}
            // 替换输入框中 `↩` 执行替换；其余输入框中 `↩` 跳到下一处，`⇧↩` 跳到上一处。
            Key::Named(NamedKey::Enter) => {
                if let Some(field) = self.focused_field() {
                    field.remember();
                }

                match self.focus {
                    Focus::GlobalReplace => self.replace_from_field(),
                    _ => self.step_from_field(shift),
                }
            }
            Key::Named(NamedKey::ArrowUp) if !shift => self.edit_field(|f| f.recall(true)),
            Key::Named(NamedKey::ArrowDown) if !shift => self.edit_field(|f| f.recall(false)),
            Key::Named(NamedKey::Tab) => self.cycle_panel_focus(shift),
            _ => self.on_key_field(event, base, cmd),
        }
    }

    /// 处理在文件中查找的对话框中的按键：`↑` `↓` `PageUp` `PageDown` 移动选中项，回车打开，
    /// `Esc` 关闭，其余交给输入框，内容变化后重新搜索。
    fn on_key_search_dialog(&mut self, event: &KeyEvent, base: &str, cmd: bool) {
        let selected = self.search_dialog.selected;
        match &event.logical_key {
            Key::Named(NamedKey::Escape) => self.search_dialog_escape(),
            Key::Named(NamedKey::Enter) if cmd => self.dock_search_results(),
            Key::Named(NamedKey::Enter) => self.search_dialog_accept(),
            Key::Named(NamedKey::ArrowDown) => self.search_dialog_select(selected + 1),
            Key::Named(NamedKey::ArrowUp) => self.search_dialog_select(selected.saturating_sub(1)),
            Key::Named(NamedKey::PageDown) => {
                self.search_dialog_select(selected + self.search_dialog_page());
            }
            Key::Named(NamedKey::PageUp) => {
                let page = self.search_dialog_page();
                self.search_dialog_select(selected.saturating_sub(page));
            }
            // `Tab` 在查询、文件掩码和「排除」之间依次切换，`⇧Tab` 反向。隐藏时先显示出来。
            Key::Named(NamedKey::Tab) => {
                if !self.search_dialog.open {
                    return;
                }
                if !self.search_dialog.mask_on {
                    return self.toggle_search_mask();
                }
                let shift = self.pointer.modifiers.shift_key();
                let focus = match (self.focus, shift) {
                    (Focus::SearchDialog, false) | (Focus::SearchExclude, true) => {
                        Focus::SearchMask
                    }
                    (Focus::SearchDialog, true) | (Focus::SearchMask, false) => {
                        Focus::SearchExclude
                    }
                    _ => Focus::SearchDialog,
                };
                self.set_focus(focus);
                self.reset_blink();
            }
            // 内容变化后的重新搜索由 `edit_field` 统一安排，输入法提交和粘贴同样经过那里。
            _ => self.on_key_field(event, base, cmd),
        }
    }

    /// 处理辅助栏的「搜索」标签中的按键：`Esc` 回到编辑区，其余见 [`App::search_list_key`]。
    fn on_key_search_dock(&mut self, key: &Key) {
        match key {
            Key::Named(NamedKey::Escape) => self.set_focus(Focus::Editor),
            key => self.search_list_key(key),
        }
    }

    /// 处理查找结果列表（辅助栏，或 Vim 普通模式中的对话框）中的按键：`↑` `↓` `PageUp`
    /// `PageDown` 移动选中项，`Home` `End` 选中第一条、最后一条，回车打开。
    pub(in crate::app) fn search_list_key(&mut self, key: &Key) {
        let selected = self.search_dialog.selected;
        let page = self.search_dialog_page();
        match key {
            Key::Named(NamedKey::Enter) => self.search_dialog_accept(),
            Key::Named(NamedKey::ArrowDown) => self.search_dialog_select(selected + 1),
            Key::Named(NamedKey::ArrowUp) => self.search_dialog_select(selected.saturating_sub(1)),
            Key::Named(NamedKey::PageDown) => self.search_dialog_select(selected + page),
            Key::Named(NamedKey::PageUp) => {
                self.search_dialog_select(selected.saturating_sub(page))
            }
            Key::Named(NamedKey::Home) => self.search_dialog_select(0),
            Key::Named(NamedKey::End) => self.search_dialog_select(usize::MAX),
            _ => {}
        }
    }

    /// 处理搜索结果列表中的按键。
    ///
    /// `↑` `↓` 移动选中项并显示选中的匹配，`⌘↑` 回到输入框，`Home` `End` 选中第一行、
    /// 最后一行，`PageUp` `PageDown` 翻一页，
    /// `←` `→` 折叠或展开目录、文件（已经折叠、展开时回到上一级、进到第一行），回车打开并将焦点
    /// 移到编辑区，
    /// 空格打开但焦点留在列表，`⌫` 从结果中移除。
    fn on_key_results(&mut self, event: &KeyEvent) {
        self.results_key(&event.logical_key);
    }

    /// 执行搜索结果列表中按键 `key` 的操作，见 [`App::on_key_results`]。
    pub(in crate::app) fn results_key(&mut self, key: &Key) {
        let shift = self.pointer.modifiers.shift_key();
        let selected = self.panels.global.selected_row();
        let row = selected.and_then(|i| self.panels.global.rows().get(i).copied());

        match key {
            Key::Named(NamedKey::Escape) => self.set_focus(Focus::GlobalQuery),
            Key::Named(NamedKey::ArrowUp) if self.command_held() => self.step_panel_focus(true),
            Key::Named(NamedKey::ArrowUp) => {
                self.step_result(-1, false);
                self.browse_result();
            }
            Key::Named(NamedKey::ArrowDown) => {
                self.step_result(1, false);
                self.browse_result();
            }
            Key::Named(NamedKey::Home) => self.jump_result(0),
            Key::Named(NamedKey::End) => self.jump_result(usize::MAX),
            Key::Named(NamedKey::PageDown) => {
                let page = self.result_page();
                self.jump_result(selected.map_or(0, |i| i.saturating_add(page)));
            }
            Key::Named(NamedKey::PageUp) => {
                let page = self.result_page();
                self.jump_result(selected.map_or(0, |i| i.saturating_sub(page)));
            }
            // 同文件树：展开着的目录、文件先折叠，已经折叠（或是匹配）时回到上一级。
            Key::Named(NamedKey::ArrowLeft) => match (row, selected) {
                (Some(ResultRow::Dir(_) | ResultRow::File(_)), Some(i))
                    if !self.result_row_collapsed(i) && self.result_row_has_children(i) =>
                {
                    self.fold_result_row(i, true, false);
                }
                (Some(_), Some(i)) => {
                    if let Some(parent) = self.panels.global.parent_row(i) {
                        self.panels.global.select_row(parent);
                        self.scroll_result_into_view(parent);
                    }
                }
                _ => {}
            },
            // 折叠着的先展开，已经展开时进到第一行。
            Key::Named(NamedKey::ArrowRight) => match (row, selected) {
                (Some(ResultRow::Dir(_) | ResultRow::File(_)), Some(i))
                    if self.result_row_collapsed(i) =>
                {
                    self.fold_result_row(i, false, false);
                }
                (Some(ResultRow::Dir(_) | ResultRow::File(_)), Some(i))
                    if self.result_row_has_children(i) =>
                {
                    self.step_result(1, false);
                    self.browse_result();
                }
                _ => {}
            },
            Key::Named(NamedKey::Enter | NamedKey::Space) => match (row, selected) {
                (Some(ResultRow::Dir(_) | ResultRow::File(_)), Some(i)) => {
                    self.click_result(i, false);
                }
                (Some(ResultRow::Match(..)), Some(i)) => {
                    // 回车在普通标签中打开并进入编辑区；空格留在结果列表，按预览标签的设置打开。
                    let enter = matches!(key, Key::Named(NamedKey::Enter));
                    self.open_result(i, enter, enter);
                }
                _ => {}
            },
            Key::Named(NamedKey::Backspace | NamedKey::Delete) => {
                if let Some(i) = selected {
                    self.dismiss_row(i);
                }
            }
            Key::Named(NamedKey::Tab) => self.cycle_panel_focus(shift),
            _ => {}
        }

        self.request_redraw();
    }

    /// 处理 `Esc`：离开搜索面板，焦点回到编辑区；没有打开的文档时回到搜索输入框。
    fn leave_panel(&mut self) {
        self.ime.field_preedit.clear();
        let focus = if self.editor.active.is_some() {
            Focus::Editor
        } else {
            Focus::GlobalQuery
        };
        self.set_focus(focus);
    }

    /// 处理跳转条和文件树「输入名字」行中的按键。
    fn on_key_prompt(&mut self, event: &KeyEvent, base: &str, cmd: bool) {
        let name_input = self.panels.name_input.is_some();
        // Vim 模式的命令行与查找：`Esc` 与在空的输入框中退格放弃输入，历史、补全与寄存器的
        // 插入由 `vim_prompt_key` 处理。
        if !name_input && self.bars.prompt_kind.is_vim() {
            if self.vim_prompt_key(&event.logical_key, base) {
                return;
            }
            let empty = (self.bars.goto_input.as_ref()).is_none_or(|field| field.text().is_empty());
            match &event.logical_key {
                Key::Named(NamedKey::Escape) => {}
                Key::Named(NamedKey::Backspace) if empty => {}
                Key::Named(NamedKey::Enter) => return self.submit_prompt(),
                _ => return self.on_key_field(event, base, cmd),
            }
            self.close_prompt();
            self.set_focus(Focus::Editor);
            self.vim_prompt_cancel();
            return;
        }

        match &event.logical_key {
            Key::Named(NamedKey::Escape) => {
                if name_input {
                    self.close_name_input();
                    self.set_focus(Focus::Tree);
                } else {
                    self.close_prompt();
                    self.set_focus(Focus::Editor);
                }
            }
            Key::Named(NamedKey::Enter) => self.submit_prompt(),
            Key::Named(NamedKey::Tab) if name_input => self.set_focus(Focus::Tree),
            _ => self.on_key_field(event, base, cmd),
        }
    }

    /// 处理表单对话框打开时的全部按键。
    ///
    /// `Tab`、`⇧Tab` 在各部件之间移动键盘焦点，`Esc`、`⌘W` 关闭对话框。焦点在名称上时
    /// `↩` 创建，其余按键交给输入框；焦点在其他部件上时，空格和 `↩` 激活该部件。
    fn on_key_dialog(&mut self, event: &KeyEvent, base: &str, cmd: bool) {
        if !self.dialog_key(&event.logical_key, base, cmd) {
            self.on_key_field(event, base, cmd);
        }
    }

    /// 处理对话框自身响应的按键（见 [`App::on_key_dialog`]）；按键须交给名称输入框时返回 `false`。
    pub(in crate::app) fn dialog_key(&mut self, key: &Key, base: &str, cmd: bool) -> bool {
        if self.branch_suggestion_key(key) {
            return true;
        }
        let on_name = self.dialog_text_focused();
        // 交互式变基的信息框是多行的：回车换行，⌘回车开始变基。
        let multiline = on_name
            && (self.overlays.form_dialog.as_ref())
                .is_some_and(|d| matches!(d.kind, crate::app::git::form::FormKind::Rebase(_)));
        if !cmd
            && !matches!(key, Key::Named(NamedKey::Escape | NamedKey::Tab))
            && self.rebase_list_key(key, base)
        {
            return true;
        }
        match key {
            Key::Named(NamedKey::Escape) => self.close_form_dialog(),
            Key::Named(NamedKey::Tab) => self.form_focus_move(self.pointer.modifiers.shift_key()),
            _ if cmd && base == "w" => self.close_form_dialog(),
            Key::Named(NamedKey::Enter) if multiline && !cmd => {
                self.edit_field(|field| field.insert("\n"));
            }
            Key::Named(NamedKey::Enter) if on_name => self.submit_form_dialog(),
            Key::Named(NamedKey::Enter | NamedKey::Space) if !on_name => self.form_activate(),
            _ if !on_name => {}
            _ => return false,
        }
        true
    }

    /// 处理快捷键页搜索框中的按键：先交给 `keys_page_stroke`，未处理的再交给输入框。
    fn on_key_search_keys(&mut self, event: &KeyEvent, base: &str, cmd: bool) {
        let stroke = self.stroke_of(&event.logical_key, base, event.physical_key, event.location);
        if let Some(stroke) = stroke
            && self.keys_page_stroke(stroke)
        {
            return;
        }
        match &event.logical_key {
            Key::Named(NamedKey::ArrowDown) => self.settings_scroll_by(-KEYS_ROW),
            Key::Named(NamedKey::ArrowUp) => self.settings_scroll_by(KEYS_ROW),
            // `⇧Tab` 回到上一项（格式化页的最后一项）；`Tab` 不处理，搜索框已是最后一项。
            Key::Named(NamedKey::Tab) if self.pointer.modifiers.shift_key() => {
                self.settings_move(false)
            }
            Key::Named(NamedKey::Tab) => {}
            _ if cmd && matches!(base, "," | "w") => self.close_settings(),
            _ if cmd && base == "f" => {
                self.settings.keys_query.select_all();
                self.reset_blink();
                self.request_redraw();
            }
            _ => self.on_key_field(event, base, cmd),
        }
    }

    /// 是否已处理快捷键页上的一次按键 `stroke`。
    ///
    /// 录制按键时，按键写入搜索框，`Esc` 停止录制；不录制时，`Esc` 先清空搜索框，搜索框为空时
    /// 关闭设置。「录制按键」的快捷键在两种状态下都用于开关录制。
    pub(in crate::app) fn keys_page_stroke(&mut self, stroke: Stroke) -> bool {
        let action = match winc_keymap::lookup(&winc_keymap::current(), stroke, None, Context::Keys)
        {
            Lookup::Run(actions) => actions.first().copied(),
            _ => None,
        };
        if action == Some(winc_keymap::Action::RecordKeys) {
            self.toggle_recording();
            return true;
        }
        let escape =
            stroke.key == winc_keymap::KeyCode::Escape && stroke.mods == winc_keymap::Mods::NONE;
        if self.settings.recording {
            if escape {
                self.toggle_recording();
            } else {
                self.record_stroke(stroke);
            }
            return true;
        }
        if !escape {
            return false;
        }
        if self.settings.keys_query.text().is_empty() {
            self.close_settings();
        } else {
            self.edit_field(|f| {
                f.set_text("");
                true
            });
        }
        true
    }

    /// 处理快速打开面板中的按键。
    ///
    /// `↑` `↓`（macOS 上还有 `⌃P` / `⌃N`）在结果之间移动选中项，`↩` 打开，`Esc` 关闭面板。
    /// 其余按键交给输入框，因为面板的输入部分就是一个普通的单行输入框。
    fn on_key_picker(&mut self, event: &KeyEvent, base: &str, cmd: bool) {
        let ctrl = cfg!(target_os = "macos") && self.pointer.modifiers.control_key();
        // 浏览远端目录时 `⇥` 进入选中的目录，输入为空时 `⌫` 回到上级。
        if self.remote_picker_key(&event.logical_key) {
            return;
        }

        match &event.logical_key {
            Key::Named(NamedKey::Escape) => {
                // 选择远端目录时先回到上一步（主机面板），再按一次才关闭。
                if !self.remote_picker_back() {
                    self.close_picker();
                }
                return;
            }
            // 位置浮窗中 `⌘↩` 把列出的条目放进辅助栏，与在文件中查找的对话框相同。
            Key::Named(NamedKey::Enter) if cmd && self.overlays.picker.places().is_some() => {
                self.pin_places();
                return;
            }
            Key::Named(NamedKey::Enter) if self.overlays.picker.log_choices.is_some() => {
                self.apply_log_choices();
                return;
            }
            Key::Named(NamedKey::Tab) if self.overlays.picker.log_choices.is_some() => {
                self.toggle_log_choice();
                return;
            }
            Key::Named(NamedKey::Enter) => {
                self.picker_accept();
                return;
            }
            Key::Named(NamedKey::ArrowDown) => {
                self.picker_move(true);
                return;
            }
            Key::Named(NamedKey::ArrowUp) => {
                self.picker_move(false);
                return;
            }
            // 分支、位置选择器没有输入查询时，左右键展开、收起目录，右键打开操作菜单。片段选择器
            // 的光标在输入框末尾时，右键打开选中片段的菜单。
            Key::Named(NamedKey::ArrowRight) if self.picker_side(true) => return,
            Key::Named(NamedKey::ArrowLeft) if self.picker_side(false) => return,
            // macOS 上 `⌃N` / `⌃P` 也可以上下选择（Cocoa 文本系统的标准按键绑定）。
            Key::Character(c) if ctrl && c.as_str() == "n" => {
                self.picker_move(true);
                return;
            }
            Key::Character(c) if ctrl && c.as_str() == "p" => {
                self.picker_move(false);
                return;
            }
            _ => {}
        }

        self.on_key_field(event, base, cmd);
    }

    /// 处理输入框通用的按键：移动光标、选择、删除、剪贴板、撤销和键入。
    ///
    /// macOS：`⌥` 按词，`⌘←` / `⌘→` 到开头末尾，`⌘⌫` 删到开头；其他平台 `Ctrl` 按词。
    /// `Shift` 扩展选区。
    ///
    /// `⌘V` 粘贴（Windows 和 Linux 上还有 `⇧Insert`）按焦点分派，见 `App::paste`。
    pub(in crate::app) fn on_key_field(&mut self, event: &KeyEvent, base: &str, cmd: bool) {
        let shift = self.pointer.modifiers.shift_key();
        let mac = cfg!(target_os = "macos");
        let unit = if mac && cmd {
            Unit::Line
        } else if (mac && self.pointer.modifiers.alt_key()) || (!mac && cmd) {
            Unit::Word
        } else {
            Unit::Char
        };

        if (cmd && base == "v")
            || (!mac && shift && event.logical_key == Key::Named(NamedKey::Insert))
        {
            return self.paste();
        }

        if cmd {
            match base {
                "a" => {
                    return self.edit_field(|f| {
                        f.select_all();
                        false
                    });
                }
                "c" | "x" => return self.copy_field(base == "x"),
                "z" if shift => return self.edit_field(TextField::redo),
                "z" => return self.edit_field(TextField::undo),
                "y" if !mac => return self.edit_field(TextField::redo),
                _ => {}
            }
        }

        let movement = |forward: bool, unit: Unit| {
            move |f: &mut TextField| {
                f.move_caret(unit, forward, shift);
                false
            }
        };
        // 移到文字的开头或末尾。
        let edge = |forward: bool| {
            move |f: &mut TextField| {
                f.move_to_edge(forward, shift);
                false
            }
        };

        // macOS 的文本输入约定：`⌃A` `⌃E` 到段首、段尾，`⌃F` `⌃B` 前后移动一个字符，`⌃N` `⌃P`
        // 下移、上移一行，`⌃D` `⌃H` 删除后一个、前一个字符，`⌃K` 删除到段尾。
        if mac && !cmd && self.pointer.modifiers.control_key() {
            match base {
                "a" => return self.edit_field(movement(false, Unit::Paragraph)),
                "e" => return self.edit_field(movement(true, Unit::Paragraph)),
                "f" => return self.edit_field(movement(true, Unit::Char)),
                "b" => return self.edit_field(movement(false, Unit::Char)),
                "n" | "p" => {
                    return self.edit_field(|f| {
                        f.move_vertical(base == "n", shift);
                        false
                    });
                }
                "d" => return self.edit_field(|f| f.delete(Unit::Char, true)),
                "h" => return self.edit_field(|f| f.delete(Unit::Char, false)),
                "k" => return self.edit_field(|f| f.delete(Unit::Paragraph, true)),
                _ => {}
            }
        }

        match &event.logical_key {
            Key::Named(NamedKey::ArrowLeft) => self.edit_field(movement(false, unit)),
            Key::Named(NamedKey::ArrowRight) => self.edit_field(movement(true, unit)),
            // `⌘↑` `⌘↓`（macOS）到文字的开头、末尾。
            Key::Named(key @ (NamedKey::ArrowUp | NamedKey::ArrowDown)) if mac && cmd => {
                self.edit_field(edge(*key == NamedKey::ArrowDown));
            }
            // `↑` `↓`：多行输入框中上移、下移一个显示行，已在第一行、最后一行时到文字的开头、
            // 末尾；单行输入框中直接到开头、末尾。
            Key::Named(key @ (NamedKey::ArrowUp | NamedKey::ArrowDown)) => {
                let down = *key == NamedKey::ArrowDown;
                self.edit_field(|f| {
                    if f.is_multiline() {
                        f.move_vertical(down, shift);
                    } else {
                        f.move_to_edge(down, shift);
                    }
                    false
                });
            }
            // `Home` `End` 到行首、行尾；其他平台上加 `Ctrl` 到文字的开头、末尾。
            Key::Named(key @ (NamedKey::Home | NamedKey::End)) => {
                let forward = *key == NamedKey::End;
                if cmd && !mac {
                    self.edit_field(edge(forward));
                } else {
                    self.edit_field(movement(forward, Unit::Line));
                }
            }
            // `PageUp` `PageDown`：多行输入框中移动一页；单行输入框中到开头、末尾。
            Key::Named(key @ (NamedKey::PageUp | NamedKey::PageDown)) => {
                let down = *key == NamedKey::PageDown;
                self.edit_field(|f| {
                    if f.is_multiline() {
                        f.move_page(down, shift);
                    } else {
                        f.move_to_edge(down, shift);
                    }
                    false
                });
            }
            Key::Named(NamedKey::Backspace) => self.edit_field(|f| f.delete(unit, false)),
            Key::Named(NamedKey::Delete) => self.edit_field(|f| f.delete(unit, true)),
            _ => {
                if !cmd
                    && let Some(text) = &event.text
                    && !text.chars().any(char::is_control)
                {
                    self.insert_field_text(text);
                }
            }
        }
    }

    /// 处理文件树中的按键。
    ///
    /// `↑` `↓` 移动选中项，`Home` `End` 选中第一行、最后一行，`PageUp` `PageDown` 翻一屏，
    /// 按住 `⇧` 时均扩展选区；`←` `→` 折叠、展开或跳到上一级目录；键入字母、数字跳到名称以其
    /// 开头的行（见 [`TYPE_RESET`]）；`Esc` 先将多选收回为当前行，再次按下时回到编辑区。
    /// 打开、重命名、删除在键位表中定义。
    pub(in crate::app) fn on_key_tree(&mut self, key: &Key, altgr: bool) {
        let shift = self.pointer.modifiers.shift_key();
        let plain = !self.pointer.modifiers.super_key()
            && (altgr
                || !(self.pointer.modifiers.control_key() || self.pointer.modifiers.alt_key()));
        // 翻一屏移动的行数为可见整行数减一，翻页后原来的最后一行仍然可见。
        let page = ((self.layout.tree.h / winc_theme::TREE_ROW).floor() as usize)
            .saturating_sub(1)
            .max(1);
        let Some(ws) = &mut self.editor.workspace else {
            self.set_focus(Focus::Editor);
            return;
        };

        let count = ws.rows().len();

        if count == 0 {
            // 过滤后一行也没有时，`Esc` 同样关掉过滤框。
            if matches!(key, Key::Named(NamedKey::Escape)) {
                self.close_tree_filter();
            }
            return;
        }

        // 还没有选中任何一行时，`↑` `↓` 先选中第一行。
        if ws.selected.is_none()
            && matches!(key, Key::Named(NamedKey::ArrowDown | NamedKey::ArrowUp))
        {
            ws.select(Some(0));
            self.scroll_tree_to(0, false);
            return;
        }

        let selected = ws.selected.unwrap_or(0).min(count - 1);
        let entry = &ws.rows()[selected];
        let is_dir = entry.kind == EntryKind::Dir;
        let mut expand = None;

        // 键入的字符追加到上一次键入的字符之后匹配，间隔超过 `TYPE_RESET` 时重新开始。只有一个
        // 字符时从下一行开始查找，连按同一字母可在以其开头的各行间轮换；多个字符时从当前行开始
        // 查找，当前行仍然匹配时选中项不变。
        if let Key::Character(typed) = key
            && plain
            && typed.chars().all(|c| !c.is_control())
        {
            let now = Instant::now();
            let mut word = match self.panels.tree.typed.take() {
                Some((word, at)) if now.duration_since(at) < TYPE_RESET => word,
                _ => String::new(),
            };
            word.push_str(&typed.to_lowercase());
            let start = if word.chars().count() == 1 {
                selected + 1
            } else {
                selected
            };
            let rows = ws.rows();
            let hit = (start..count)
                .chain(0..start)
                .map(|i| i % count)
                .find(|&i| {
                    let matches = |name: &str| name.to_lowercase().starts_with(&word);
                    matches(&rows[i].name)
                        || rows[i]
                            .chain()
                            .iter()
                            .any(|path| matches(&segment_name(path)))
                });
            self.panels.tree.typed = Some((word, now));
            let Some(hit) = hit else {
                return;
            };
            ws.select(Some(hit));
            self.scroll_tree_to(hit, false);
            self.request_redraw();
            return;
        }

        let jump = |to: usize, ws: &mut winc_editor::Workspace| {
            if shift {
                ws.select_range(to);
            } else {
                ws.select(Some(to));
            }
        };
        let chain = entry.chain();
        let at = chain
            .iter()
            .position(|path| Some(path.as_path()) == ws.current_path());
        let previous = at.and_then(|i| chain.get(i.checked_sub(1)?)).cloned();
        let next = at.and_then(|i| chain.get(i + 1)).cloned();

        match key {
            Key::Named(NamedKey::Home) => jump(0, ws),
            Key::Named(NamedKey::End) => jump(count - 1, ws),
            Key::Named(NamedKey::PageDown) => jump((selected + page).min(count - 1), ws),
            Key::Named(NamedKey::PageUp) => jump(selected.saturating_sub(page), ws),
            Key::Named(NamedKey::ArrowDown | NamedKey::ArrowUp) => {
                let next = if *key == Key::Named(NamedKey::ArrowDown) {
                    (selected + 1).min(count - 1)
                } else {
                    selected.saturating_sub(1)
                };
                if shift {
                    ws.select_range(next);
                } else {
                    ws.select(Some(next));
                }
            }
            // 合并显示的一行：左右键先在各级目录之间移动，到头才收起、展开或换行。
            Key::Named(NamedKey::ArrowLeft) if previous.is_some() => {
                ws.select_segment(selected, previous.as_deref());
            }
            Key::Named(NamedKey::ArrowRight) if next.is_some() => {
                ws.select_segment(selected, next.as_deref());
            }
            Key::Named(NamedKey::ArrowRight) if is_dir && !entry.expanded => expand = Some(true),
            Key::Named(NamedKey::ArrowRight) if is_dir => {
                ws.select(Some((selected + 1).min(count - 1)));
            }
            Key::Named(NamedKey::ArrowLeft) if is_dir && entry.expanded => expand = Some(false),
            Key::Named(NamedKey::ArrowLeft) => {
                // 跳到上一级目录。
                if let Some(parent) = entry.parent {
                    ws.select(Some(parent));
                }
            }
            Key::Named(NamedKey::Escape) if ws.multi_selected() => {
                ws.select(Some(selected));
                self.end_tree_visual();
            }
            Key::Named(NamedKey::Escape) if self.panels.tree.filter.is_some() => {
                self.close_tree_filter();
                return;
            }
            Key::Named(NamedKey::Escape) => {
                if self.editor.active.is_some() {
                    self.set_focus(Focus::Editor);
                }
                return;
            }
            _ => return,
        }

        if let Some(expand) = expand {
            self.set_dir_expanded(selected, Some(expand));
        }

        if let Some(index) = self.editor.workspace.as_ref().and_then(|ws| ws.selected) {
            self.scroll_tree_to(index, false);
        }
        self.request_redraw();
    }
}

/// `key` 是否为单独的修饰键。
pub(in crate::app) fn is_modifier(key: &Key) -> bool {
    matches!(
        key,
        Key::Named(NamedKey::Shift | NamedKey::Control | NamedKey::Alt | NamedKey::Super)
    )
}

/// 交给编辑区的一次按键：键、键入的文字，以及是否为按住不放时的重复。
///
/// 键位表中等同于方向键、删除键的命令（见 [`App::press_editor_key`]）也以这种形式交给编辑区。
pub(in crate::app) struct EditorKey<'a> {
    pub key: &'a Key,
    pub text: Option<&'a str>,
    pub repeat: bool,
}

impl<'a> EditorKey<'a> {
    /// 返回窗口送来的按键 `event` 对应的编辑区按键。
    pub(in crate::app) fn of(event: &'a KeyEvent) -> Self {
        EditorKey {
            key: &event.logical_key,
            text: event.text.as_deref(),
            repeat: event.repeat,
        }
    }
}
