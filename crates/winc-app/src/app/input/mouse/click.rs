//! 按下鼠标：先按焦点和浮层分，再落到各区域；连击的判断。

use super::super::touch;
use super::*;
use crate::app::git::panel::PanelHit;

impl App {
    /// 处理鼠标按键 `button` 在当前鼠标位置按下。
    ///
    /// 左键按在按钮上时先不执行，留到松开（见 [`App::release_button`]）。
    pub(in crate::app) fn on_mouse_down(&mut self, button: MouseButton) {
        // 按住修饰键点击不算单按修饰键。
        self.input.taps = Default::default();
        self.dismiss_tooltip();
        if self.pointer.drag == Drag::PageCanvas && self.canvas_press(button, 1) {
            return;
        }
        // 上一次按下没有收到松开：不再等它。
        self.pointer.deferred_press = None;
        if self.plugins.is_some() {
            self.page_interaction(None);
            self.set_page_keyboard(false);
        }
        if button == MouseButton::Left
            && let Some(press) = self.deferred_target(self.pointer.mouse)
        {
            if let Some(row) = &press.row {
                self.press_tree_row(row);
            }
            self.pointer.deferred_press = Some(press);
            return;
        }
        self.mouse_pressed(button);
        self.settle_tree();
        // 点击可能换了输入位置（如合并差异的当前段）：与事件循环收尾一样同步输入法，
        // 迟到提交的宽限期从这次切换起算。
        self.sync_ime_focus_change();
    }

    /// 鼠标下是否是一个按钮或状态栏项，其操作应在松开时才执行。
    ///
    /// 只包括点一下就完成的按钮或状态栏项；打开菜单的按钮、可以拖动的部件（标签、文件树、
    /// 滚动条、分隔条、文字）按下就开始响应；菜单已打开时按下直接交由菜单收起，不延迟。
    fn deferred_target(&self, at: (f32, f32)) -> Option<DeferredPress> {
        if self.settings.open
            || self.overlays.has_dialog()
            || self.overlays.picker.open
            || self.search_dialog.open
            || self.popup().is_some()
            || self.lsp_renaming()
            || self.pointer.modifiers.control_key() && cfg!(target_os = "macos")
        {
            return None;
        }
        let target = self.target_at(at.0, at.1);
        let mut row = None;
        let page = if let Target::PluginPage(index) = target {
            if self.page_press_immediate(index) {
                return None;
            }
            row = self.page_tree_row(index, at);
            Some(self.page_hit_at(index, at)?.1)
        } else if let Target::BarButton(id) = target {
            if !Self::bar_button_waits(id) {
                return None;
            }
            None
        } else if matches!(
            target,
            Target::NoticeButton(..)
                | Target::NoticeClose(_)
                | Target::TreeTool(_)
                | Target::SidebarButton
                | Target::TabNav(_)
                | Target::NewTab
                | Target::Preview(_)
                | Target::Toolbar(
                    crate::app::ToolbarButton::Run
                        | crate::app::ToolbarButton::Stop
                        | crate::app::ToolbarButton::Search
                        | crate::app::ToolbarButton::Settings
                )
                | Target::Rail(_)
                | Target::LatexStatus
                | Target::Placeholder(_)
                | Target::Start(_)
                | Target::HttpRun(_)
                | Target::Status(_)
        ) {
            None
        } else {
            return None;
        };
        Some(DeferredPress {
            at,
            target,
            page,
            row,
        })
    }

    /// 左键松开：按下时留待松开的按钮，鼠标仍在同一个按钮上才执行。
    pub(in crate::app) fn release_button(&mut self) {
        self.release_color_picker();
        let Some(press) = self.pointer.deferred_press.take() else {
            return;
        };
        let same = |at| {
            self.deferred_target(at).is_some_and(|now| {
                if press.row.is_some() {
                    // 按下时已选中并告知插件，插件可能随即重绘页面，只核对是否仍为同一项。
                    now.row == press.row
                } else if let Some(page) = &press.page {
                    now.page.is_some_and(|now| now.same_control(page))
                } else {
                    now.target == press.target
                }
            })
        };
        // 按住期间页面更新可能移动控件，只核对松开处是否仍为按下的控件。
        let moved = press.page.is_some() && press.row.is_none();
        if (moved || same(press.at)) && same(self.pointer.mouse) {
            self.mouse_pressed(MouseButton::Left);
            self.settle_tree();
            self.sync_ime_focus_change();
        }
    }

    /// 收尾落在快速打开、在文件中查找的浮动对话框或名字输入框以外的按下：快速打开与浮动查找
    /// 对话框关闭，名字照输入的提交。
    ///
    /// 各浮层自己的部件、先于它们处理的提示与按钮不算在外。名字在远端主机上于后台提交，
    /// 完成时按 [`App::name_input_holds_focus`] 决定是否改动焦点。
    pub(super) fn settle_outside_press(&mut self, target: &Target) {
        let overlay = matches!(
            target,
            Target::Blocked
                | Target::Notice(_)
                | Target::NoticeButton(..)
                | Target::NoticeClose(_)
                | Target::LspFix
                | Target::LspCopy
                | Target::LspTip(_)
                | Target::BlameCard
                | Target::BlameOpen(_)
                | Target::Change(_)
                | Target::Merge(_)
                | Target::Conflict(_)
        );
        if overlay {
            return;
        }
        let in_search_dialog = matches!(
            target,
            Target::SearchDialog(_)
                | Target::Scrollbar(Scrollbar::SearchResults | Scrollbar::SearchPreview, _)
        );
        let keeps_picker = in_search_dialog
            || matches!(
                target,
                Target::None
                    | Target::Picker
                    | Target::Scrollbar(Scrollbar::Picker, _)
                    | Target::SearchDock(_)
            );
        if self.overlays.picker.open && !keeps_picker {
            self.close_picker();
        }
        if self.search_dialog.open && !in_search_dialog {
            self.close_search_dialog();
        }
        let keeps_name = keeps_picker
            || matches!(
                target,
                Target::Scrollbar(
                    Scrollbar::Panel
                        | Scrollbar::Commit
                        | Scrollbar::Outline
                        | Scrollbar::CommitHistory
                        | Scrollbar::GitPanel
                        | Scrollbar::LogBranches,
                    _,
                ) | Target::Panel(_)
                    | Target::Prompt
            );
        if self.panels.name_input.is_some() && !keeps_name {
            self.finish_name_input();
        }
    }

    /// [`Self::on_mouse_down`] 中按下本身的处理。
    fn mouse_pressed(&mut self, button: MouseButton) {
        // 同一个键上一次按下没有收到松开：它保持的布局和待切换的展开在命中测试之前结束。
        if button == MouseButton::Left {
            self.pointer.expand_tab = None;
            self.pointer.settings_plugin_pressed = None;
        }
        self.end_pane_hold_of(button);
        let pressed_tab = self.pointer.pressed_tab.take();
        let (x, y) = self.pointer.mouse;
        // 就地重命名期间的按下先确认重命名；等待应答时语言提示卡片上的按下不起作用：快速修复的
        // 编辑会被拒绝。
        if self.lsp_renaming() {
            self.lsp_rename_mouse_down(button, (x, y));
            if self.lsp_renaming()
                && matches!(
                    self.target_at(x, y),
                    Target::LspCopy | Target::LspFix | Target::LspTip(_)
                )
            {
                return;
            }
        }
        // 语言提示卡片上的按下先于收起卡片处理：点「快速修复」打开代码操作菜单，在卡片其余部分
        // 选择文字，不移动光标。
        match self.target_at(x, y) {
            Target::LspFix if button == MouseButton::Left => {
                self.clear_lsp_tip_selection();
                if let Some(card) = self.hits.lsp_diagnostic_card {
                    self.open_lsp_quick_fix(card.doc, card.at);
                }
                return;
            }
            Target::LspCopy if button == MouseButton::Left => {
                if let Some(card) = self.hits.lsp_diagnostic_card {
                    self.copy_lsp_diagnostics(card.slot);
                }
                return;
            }
            Target::LspFix | Target::LspCopy => return,
            Target::LspTip(index) => {
                self.lsp_tip_mouse_down(index, button);
                return;
            }
            Target::BlameOpen(line) if button == MouseButton::Left => {
                self.dismiss_hover_card();
                self.click_blame(line);
                return;
            }
            Target::BlameCard | Target::BlameOpen(_) => return,
            _ => self.clear_lsp_tip_selection(),
        }
        self.dismiss_hover_card();
        self.dismiss_lsp_hover();
        self.scroll.keyed = false;
        // 选择面板的动画期间高度还在变，而点击按最终的布局：先取消动画，使显示直接到位。
        if self.overlays.picker.fold.take().is_some() {
            self.relayout();
        }
        let (x, y) = self.pointer.mouse;
        if button == MouseButton::Left
            && (self.hits.lsp_actions).is_some_and(|rect| rect.contains(x, y))
            && !self.overlay_covers(x, y)
            && !self.panel_covers(x, y)
        {
            self.show_lsp_actions();
            return;
        }
        // 折叠动画期间绘制的是展开状态，而点击按的是折叠后的布局：先取消动画，使显示直接到位。
        self.motion.fold_motion = None;
        // 跳转过渡期间绘制的是插值位置，而命中测试按滚动位置换算：过渡停在屏幕上显示的位置。
        self.settle_glides();
        self.scroll.fling = None;
        self.dismiss_hint();

        // 窗口内的提示框、菜单打开时，这次按下只交给它们：点在菜单外面即关掉菜单。
        if (button == MouseButton::Left && self.alert_mouse_down())
            || self.overlays.alert.is_some()
            || self.popup_mouse_down(button)
            || self.tab_switch_mouse_down(button)
        {
            return;
        }
        // 项目图标选择弹窗为模态对话框：在窗格、终端、差异与鼠标快捷键之前拦截全部点击。
        if self.overlays.project_icon_dialog.is_some() {
            if button == MouseButton::Left {
                let double = self.click_count(x, y) >= 2;
                self.press_project_icon_dialog(x, y, double);
            } else {
                self.close_project_icon_dialog();
            }
            return;
        }

        let control_click = cfg!(target_os = "macos")
            && button == MouseButton::Left
            && self.pointer.modifiers.control_key();
        if self.picker_chooses_form_base() {
            let left = button == MouseButton::Left && !control_click;
            match self.target_at(x, y) {
                Target::Scrollbar(bar, grab) if left => self.grab_scrollbar(bar, grab),
                _ if left => _ = self.click_picker(x, y),
                _ if !self.layout.picker.contains(x, y) => self.close_picker(),
                _ => {}
            }
            return;
        }

        if self.click_branch_suggestions(x, y, button == MouseButton::Left && !control_click) {
            return;
        }

        // 中键和侧面的两个键可以绑定命令（侧键默认是后退、前进）。全局的绑定先于下面切换窗格和
        // 终端执行，不移动光标，也不改变焦点。
        if self.global_mouse_shortcut(button, x, y) {
            return;
        }

        // 「未提交的更改」中点在某一段的差异上：中键、侧键先按编辑区限定的快捷键查找，命令作用于
        // 整个标签（如跨文件跳到上一处、下一处更改），同按键。侧键没有别的用途，其余交给那一段，
        // 按差异标签处理。
        if self.combined_takes_pointer(x, y) {
            if self.search_dialog.open && matches!(button, MouseButton::Left | MouseButton::Right) {
                self.close_search_dialog();
            }
            if self.combined_active()
                && (self.mouse_shortcut(button, x, y)
                    || matches!(button, MouseButton::Back | MouseButton::Forward))
            {
                return;
            }
            if self.combined_mouse_down(button) {
                return;
            }
        }

        // 点在前台以外的窗格里：先把它换到前台，这次按下按它的位置处理。
        // 点在盖住它们的面板上时都不换。
        if !self.panel_covers(x, y) {
            if let Some(pane) = self.pane_to_press(x, y) {
                self.press_pane(pane, button);
            }
            // 点在终端不在用的一栏上：先改用那一栏；按在分栏的分隔线上是调整大小，不换。
            self.focus_terminal_group_at(x, y);
            // 点在终端标签里不在前台的终端上：同样先换到前台。
            self.focus_terminal_pane_at(x, y);
        }
        let l = self.layout;

        // 限定区域的鼠标键绑定在切换窗格和终端之后执行，作用于按下处。侧键没有别的用途。
        if self.mouse_shortcut(button, x, y)
            || matches!(button, MouseButton::Back | MouseButton::Forward)
        {
            return;
        }

        // 点在标签上改名字的输入框以外：名字照输入的算。
        if self.terminal.rename.is_some() && self.field_at(x, y) != Some(Focus::TerminalRename) {
            self.finish_terminal_rename(true);
        }
        if self.tabs.rename.is_some() && self.field_at(x, y) != Some(Focus::TabRename) {
            self.finish_tab_rename(true);
        }
        // 快速打开面板和查找对话框画在取色器、筛选弹窗、引用弹窗和改动卡片上面。
        let on_panel = self.on_floating_panel(x, y);
        let under_panel = self.panel_covers(x, y);
        if self.overlays.color_picker.is_some() {
            if button == MouseButton::Left && !on_panel && self.press_color_picker(x, y) {
                return;
            }
            if button != MouseButton::Left || on_panel {
                self.close_color_picker(false);
            }
        }
        if self.preview.table_layout.filter_popover.is_some() {
            if button == MouseButton::Left && !under_panel && self.press_table_filter(x, y) {
                return;
            }
            if button != MouseButton::Left || under_panel {
                self.close_table_filter();
            }
        }
        if self.git.log.refs_popover.is_some()
            && button == MouseButton::Left
            && !self.covered_by_overlay(x, y)
        {
            if on_panel {
                self.close_log_refs_popover();
            } else {
                let double = self.click_count(x, y) == 2;
                if self.click_log_refs_popover(x, y, double) {
                    return;
                }
            }
        }

        // 画布接收左键、中键和右键，不显示右键菜单。
        if self.press_canvas(button) {
            return;
        }

        // 对话框、设置和浮动面板遮住的内容不响应中键。
        if button == MouseButton::Middle && (on_panel || self.overlay_covers(x, y)) {
            return;
        }

        // 中键点 Git 面板的标签：关闭它，与编辑区、终端面板的标签相同。
        if button == MouseButton::Middle
            && self.git_panel_shown()
            && let Some(&(_, hit)) =
                (self.hits.git_panel.iter()).find(|(rect, _)| rect.contains(x, y))
        {
            match hit {
                PanelHit::Tab(i) | PanelHit::Close(i) => {
                    self.close_panel_log(i);
                    return;
                }
                _ => {}
            }
        }

        // 最大化的 Git 面板遮住的编辑区和终端不响应中键。
        if button == MouseButton::Middle && under_panel {
            return;
        }

        // 终端网格上的中键、右键：程序要了鼠标时上报给它（左键在下面按部件分发时处理）。网格被
        // 辅助栏的「搜索」标签、在文件中查找的对话框等部件遮挡时不上报。
        if matches!(button, MouseButton::Middle | MouseButton::Right)
            && !self.settings.open
            && !self.overlays.has_dialog()
            && !under_panel
            && self.terminal_view().contains(x, y)
            && !self
                .terminal_find_bar()
                .is_some_and(|bar| bar.contains(x, y))
            && !self.blocks_context_menu(x, y)
            && self
                .terminal
                .tab()
                .is_some_and(|t| winc_pty::input::wants_mouse(t.modes))
            && !self.pointer.modifiers.shift_key()
        {
            self.terminal_mouse_down(x, y, button);
            return;
        }

        // 中键在编辑区的文字上拖动时进行列选择，效果等同于 `⇧⌥` 拖动。
        if button == MouseButton::Middle
            && !self.settings.open
            && !self.overlays.has_dialog()
            && !self.overlays.picker.open
            && l.text.contains(x, y)
            && self.active_shows_text()
            && self.editor.active().is_some_and(|d| d.diff.is_none())
        {
            self.start_column_drag(x, y);
            return;
        }
        // 差异里可编辑一侧的文字上同样框出一列。
        if button == MouseButton::Middle
            && !self.settings.open
            && !self.overlays.has_dialog()
            && !self.overlays.picker.open
            && self.over_diff_editable(x, y)
        {
            self.start_diff_columns(x, y);
            return;
        }

        // 中键点终端的标签：关闭它，与编辑区的标签相同。
        if button == MouseButton::Middle
            && let Some(&(_, hit)) =
                (self.hits.terminal.iter()).find(|(rect, _)| rect.contains(x, y))
        {
            use crate::app::terminal::HeaderHit;
            match hit {
                HeaderHit::Tab(index) | HeaderHit::Close(index) => {
                    self.close_terminal_tab_shown(index);
                    return;
                }
                // 列表里拆分出的一个终端：只关掉它。
                HeaderHit::Pane(index, at) | HeaderHit::ClosePane(index, at) => {
                    self.close_terminal_pane_at(index, at);
                    return;
                }
                _ => {}
            }
        }

        if button == MouseButton::Middle {
            // 标签栏的位置取自上一帧的绘制：其间可能用快捷键关闭了标签，序号可能已不存在，
            // 因此用 `get` 取文档。
            self.pointer.close_pressed = self
                .tab_at(x, y)
                .and_then(|(index, _)| self.editor.documents.get(index))
                .map(|d| d.id);
            return;
        }

        // 右键菜单。macOS 上 `⌃` 加单击也弹出这个菜单，这是系统约定。
        if button == MouseButton::Right || control_click {
            // 全屏查看的图上不提供右键菜单，被遮住的预览也不响应。
            if self.on_diagram_view(x, y) {
                return;
            }
            if self.search_dialog.open && !on_panel {
                self.close_search_dialog();
            }
            if !under_panel && !self.overlay_covers(x, y) && self.right_click_table_header(x, y) {
                return;
            }
            self.context_click(x, y);
            return;
        }

        if button != MouseButton::Left {
            return;
        }

        self.reset_blink();
        self.request_redraw();

        // 改动卡片：点按钮执行；点卡片里的其他位置什么都不做；点卡片外面关掉卡片，
        // 该事件仍然向下传递。
        if let Some(card) = self.hits.changes_card {
            let covered = under_panel || self.settings.open || self.overlays.has_dialog();
            if !covered && let Some(target) = hit(&self.hits.changes, x, y) {
                self.press_change(target);
                return;
            }
            if !covered && card.contains(x, y) {
                return;
            }
            self.git.changes.popup = None;
        }

        if self.overlays.plugin_input.is_some() {
            self.click_plugin_input(x, y);
            return;
        }
        // 表单可能覆盖独立设置页，点击取消或重试时不能触发下方的设置项。
        if self.overlays.form_dialog.is_some() {
            self.click_form_dialog(x, y);
            return;
        }
        if self.settings.open {
            if self.is_settings_window() {
                if let Some(direction) = self.resize_edge_at(x, y) {
                    if let Some(window) = &self.window.handle {
                        let _ = window.drag_resize_window(direction);
                    }
                    return;
                }
                if let Some(control) = self.window_control_at(x, y) {
                    self.pointer.control_pressed = Some(control);
                    return;
                }
            }
            self.click_settings(x, y);
            return;
        }
        // 全屏查看的图位于编辑区上层，落在其范围内的点击只由查看器处理。
        if self.diagram_view_mouse_down(x, y) {
            return;
        }

        // 点在预览以外：预览的选区和焦点不要了（`click_markdown` 再拿回来）。拖预览的滚动条不算。
        let target = match self.target_at(x, y) {
            // 无文档时仅将编辑区的空白点击交给编辑区，以便移回键盘焦点。
            Target::None if self.editor.active.is_none() && l.editor.contains(x, y) => {
                Target::Editor
            }
            target => target,
        };
        if self.preview_page().is_some() && (l.editor.contains(x, y) || l.split.contains(x, y)) {
            self.focus_preview(self.preview_page_area().contains(x, y));
        }
        if self.plugins.is_some()
            && matches!(
                target,
                Target::None
                    | Target::Editor
                    | Target::Tree(_)
                    | Target::Scrollbar(Scrollbar::Page(_), _)
            )
            && let Some(doc) = self.page_at(x, y).or_else(|| self.docked_page_at(x, y))
        {
            self.page_interaction(Some(doc));
            if !matches!(target, Target::Scrollbar(..)) {
                // 插件页空白区域的点击落成 `Target::None`，但属于页面内有效点击，应正常收尾浮层。
                self.settle_outside_press(&Target::Editor);
                if self.press_page_text(doc) {
                    self.report_page_focus();
                    return;
                }
                if self.focus == Focus::PageField {
                    return;
                }
                self.set_focus(self.page_home_focus(doc));
                if let Some(page) = self.plugin_page_mut(doc) {
                    page.focus = None;
                    page.view.selection = None;
                }
                self.report_page_focus();
                self.request_redraw();
                return;
            }
        }
        // 点在快速打开、在文件中查找的浮动对话框、名字输入框以外：先收尾，再按点到的部件处理。
        self.settle_outside_press(&target);
        let keeps_preview = matches!(
            target,
            Target::MarkdownText(_)
                | Target::MarkdownHandle(_)
                | Target::MarkdownInsert(..)
                | Target::Scrollbar(Scrollbar::Markdown | Scrollbar::MarkdownTable, _)
        );
        if !keeps_preview && self.preview.markdown.focused {
            self.preview.markdown.focused = false;
            self.preview.markdown.selection = None;
        }
        // 分栏的表格同理：点在表格（含其滚动条）以外时键盘焦点回到源代码。
        let keeps_table = matches!(
            target,
            Target::Table | Target::Scrollbar(Scrollbar::Table | Scrollbar::TableHorizontal, _)
        );
        if !keeps_table {
            self.preview.table_layout.focused = false;
        }

        // 点击的目标由 `target_at` 决定（与悬停同一个顺序）；只有点击才有的规则写成前面的
        // 分支。
        match target {
            Target::Blocked
            | Target::Notice(_)
            | Target::LspFix
            | Target::LspCopy
            | Target::LspTip(_)
            | Target::BlameCard
            | Target::BlameOpen(_)
            | Target::None => {}
            Target::NoticeButton(id, crate::app::NoticeButton::Primary) => {
                self.run_notice_action(id)
            }
            Target::NoticeButton(id, crate::app::NoticeButton::Secondary) => {
                self.secondary_notice_action(id)
            }
            Target::NoticeButton(id, crate::app::NoticeButton::MoveOptions) => {
                self.fix_config_notice(id)
            }
            Target::NoticeClose(id) => self.close_notice(id),
            Target::Change(target) => self.press_change(target),
            Target::Merge(target) => self.press_merge(target),
            Target::Conflict(action) => self.resolve_conflict(action),
            Target::Picker => {
                self.click_picker(x, y);
            }
            Target::Scrollbar(
                bar @ (Scrollbar::Picker | Scrollbar::SearchResults | Scrollbar::SearchPreview),
                grab,
            ) => {
                self.grab_scrollbar(bar, grab);
            }
            Target::SearchDialog(part) => self.press_search_dialog(part, x, y),
            Target::SearchDock(part) => self.press_docked_search(part, x, y),
            Target::Scrollbar(
                bar @ (Scrollbar::Panel
                | Scrollbar::Commit
                | Scrollbar::Outline
                | Scrollbar::CommitHistory
                | Scrollbar::GitPanel
                | Scrollbar::LogBranches
                | Scrollbar::Debug(_)),
                grab,
            ) => {
                self.grab_scrollbar(bar, grab);
            }
            Target::Panel(_) => {
                self.click_panel(x, y);
            }
            Target::Prompt => {
                let focus = if self.field_at(x, y) == Some(Focus::TabRename) {
                    Focus::TabRename
                } else {
                    Focus::Prompt
                };
                self.set_focus(focus);
                self.click_field(x, y);
            }
            Target::Search => self.click_search(x, y),
            Target::Maven(index) => {
                if let Some((_, target)) = self.hits.maven.get(index).cloned() {
                    let double = self.click_count(x, y) == 2;
                    self.maven_click(target, double);
                }
            }
            // 双击分隔条恢复默认宽度。
            Target::Splitter if self.click_count(x, y) == 2 => {
                self.panels.sidebar.width = DEFAULT_PANEL_WIDTH;
                self.remember_panel_width();
                self.relayout();
                self.request_redraw();
            }
            // 从看到的宽度开始拖：记下的宽度可能比这个窗口放得下的大，否则开头一段拖了没有反应。
            Target::Splitter => {
                let least = self.min_panel_width();
                let most = (self.layout.window.w - 320.0).max(least);
                self.pointer.drag = Drag::Splitter {
                    start_x: x,
                    start_width: self.panels.sidebar.width.clamp(least, most),
                };
            }
            // 双击分隔条恢复默认宽度（Forge rightSidebarWidth 初始 320）。
            Target::MavenDivider if self.click_count(x, y) == 2 => {
                self.maven.width = crate::app::maven::MAVEN_DEFAULT_WIDTH;
                self.relayout();
                self.request_redraw();
            }
            Target::MavenDivider => {
                let (least, most) = self.maven_width_bounds();
                self.pointer.drag = Drag::MavenDivider {
                    start_x: x,
                    start_width: self.maven.width.clamp(least, most),
                };
            }
            Target::TreeTool(tool) => self.run_tree_tool(tool),
            Target::TreeMore => self.open_tree_tools_menu(),
            Target::ProjectName => self.open_project_menu(),
            Target::Toolbar(crate::app::ToolbarButton::Project) => {
                self.open_project_picker_from_toolbar()
            }
            Target::Toolbar(crate::app::ToolbarButton::Branch) => {
                self.open_branch_picker(crate::app::GitAnchor::Toolbar)
            }
            Target::Toolbar(crate::app::ToolbarButton::RunConfig) => {
                self.open_toolbar_run_configs_menu()
            }
            Target::Toolbar(crate::app::ToolbarButton::Run) => {
                self.press_run_button(crate::app::terminal::run::RunButton::Start)
            }
            Target::Toolbar(crate::app::ToolbarButton::Stop) => self.stop_toolbar_run(),
            Target::Toolbar(crate::app::ToolbarButton::Search) => {
                self.show_global_search(false, None)
            }
            Target::Toolbar(crate::app::ToolbarButton::Settings) => self.open_settings(),
            Target::Rail(button) => self.press_rail_button(button),
            Target::SidebarButton => self.toggle_sidebar(),
            Target::TabNav(forward) => self.navigate_history(forward),
            Target::NewTab => self.press_new_tab(),
            Target::TabList => self.open_tab_list_menu(),
            Target::PreviewProviders => self.preview_menu(),
            Target::Preview(mode) => self.choose_preview_mode(mode),
            Target::BarButton(id) => self.click_bar_button(id),
            Target::MarkdownLink(link) => self.open_markdown_link(link),
            Target::MarkdownToc(crate::app::preview::markdown::TocTarget::Divider)
                if self.click_count(x, y) == 2 =>
            {
                self.reset_markdown_toc_width();
            }
            Target::MarkdownToc(crate::app::preview::markdown::TocTarget::Divider) => {
                let size = self.preview.markdown.toc_list.card.w;
                self.pointer.drag = Drag::MarkdownTocDivider { start: x, size };
            }
            Target::MarkdownToc(target) => self.press_toc(target),
            Target::MarkdownText(_) => self.click_markdown(x, y),
            Target::MarkdownHandle(element) => self.press_markdown_handle(element, x, y),
            Target::MarkdownInsert(element, side) => {
                self.insert_markdown_block(element, side);
            }
            Target::ImageHandle => {
                if let Some(image) = self.image_handle_at(x, y) {
                    self.start_image_resize(image, x);
                }
            }
            Target::PdfThumb(to) => self.scroll_pdf_to(to),
            Target::GifToggle => self.toggle_gif(),
            Target::PdfTool(tool) => self.press_pdf_tool(tool),
            Target::LatexStatus => self.open_latex_problems(),
            Target::LatexProblem(line) => self.go_to_latex_problem_line(line),
            Target::LatexSource => {
                self.latex_source_at(x, y);
            }
            Target::Tab(index, true) => {
                self.pointer.close_pressed = self.editor.documents.get(index).map(|d| d.id);
            }
            Target::Tab(index, false) => {
                // 两次按下之间标签栏可能滚动、窗格可能展开，同一位置已是另一个标签：只有两次都按在
                // 同一个标签上才算双击。设置为双击关闭时关闭该标签，否则双击终端标签在松开时
                // 重命名，双击预览标签使其成为普通标签，拆分时双击其他标签，松开时切换是否展开前台
                // 窗格（见 `App::finish_press`）。按着修饰键的双击用于多选，不关闭、不重命名标签，
                // 也不切换展开。
                let doc = self.editor.documents.get(index);
                let id = doc.map(|d| d.id);
                let terminal = doc.is_some_and(|d| d.terminal);
                let double = self.click_count(x, y) == 2 && id.is_some() && pressed_tab == id;
                if double && self.close_tab_on_double_click() && self.pointer.modifiers.is_empty() {
                    self.close_tab(index);
                } else {
                    let preview = self.preview_index() == Some(index);
                    let was_active = self.editor.active == Some(index);
                    let rename_terminal = double && terminal && self.pointer.modifiers.is_empty();
                    let can_rename = !double
                        && !preview
                        && was_active
                        && self.window.focused
                        && self.pointer.modifiers.is_empty()
                        && self
                            .editor
                            .documents
                            .get(index)
                            .is_some_and(App::can_rename_tab);
                    self.tabs.rename_pending = if rename_terminal || can_rename {
                        id
                    } else {
                        None
                    };
                    self.pointer.pressed_tab = id;
                    self.press_tab(index, (x, y));
                    if self.plugins.is_some() && self.editor.active == Some(index) {
                        self.page_interaction(id);
                    }
                    if double && preview {
                        self.keep_tab(index);
                    } else if double
                        && !terminal
                        && self.editor.panes.is_split()
                        && self.pointer.modifiers.is_empty()
                    {
                        let pane = self.editor.panes.focused;
                        self.pointer.expand_tab = id.map(|id| (pane, id));
                    }
                }
            }
            Target::RulerChange(hunk) => self.go_to_change(hunk),
            Target::Scrollbar(bar, grab) => self.grab_scrollbar(bar, grab),
            Target::Minimap => self.press_minimap(y),
            Target::Crumb(index) => self.open_crumb_menu(index),
            Target::StatusMessage => {}
            Target::Status(item) => self.open_status_menu(item),
            Target::TitleBar => self.click_title_bar(x, y),
            Target::WindowControl(control) => self.pointer.control_pressed = Some(control),
            Target::ResizeEdge(direction) => self.start_resize(direction),
            Target::Tree(_) => self.click_tree(x, y),
            Target::Placeholder(action) => self.run_placeholder_action(action),
            Target::PluginPage(index) => {
                self.click_page_button(index);
                self.report_page_focus();
            }
            Target::Suggest(row) => self.accept_suggest(row),
            Target::SelectionTool(tool) => self.run_selection_tool(tool),
            // 文件栏的右边缘：双击恢复默认宽度，否则开始拖动。
            Target::Diff(crate::app::DiffTarget::FilesEdge) => {
                if self.click_count(x, y) == 2 {
                    self.reset_log_files_width();
                } else {
                    self.pointer.drag = Drag::DiffFiles {
                        start_x: x,
                        start_width: self.log_files_width(),
                    };
                }
            }
            Target::Diff(crate::app::DiffTarget::Split) => self.press_diff_split(x, y),
            Target::Diff(target) => self.press_diff(target),
            Target::Combined(target) => self.press_combined(target),
            Target::CombinedBody => {}
            Target::Log(crate::app::git::log::LogTarget::AuthorEdge) => {
                let double = self.click_count(x, y) == 2;
                self.press_log_author_edge(x, double);
            }
            Target::Log(crate::app::git::log::LogTarget::RefsEdge) => {
                let double = self.click_count(x, y) == 2;
                self.press_log_refs_edge(x, double);
            }
            Target::Log(crate::app::git::log::LogTarget::Divider) => {
                // 双击回到默认宽度。
                if self.click_count(x, y) == 2 {
                    self.git.log.details_w = None;
                    self.request_redraw();
                } else {
                    self.pointer.drag = Drag::LogDivider {
                        start_x: x,
                        start_width: self.log_parts().details.w,
                    };
                }
            }
            Target::Log(crate::app::git::log::LogTarget::BranchesEdge) => {
                // 双击回到默认宽度。
                if self.click_count(x, y) == 2 {
                    self.git.log.branches_w = None;
                    self.request_redraw();
                } else {
                    self.pointer.drag = Drag::LogBranches {
                        start_x: x,
                        start_width: self.log_parts().branches_w,
                    };
                }
            }
            // 切换收藏后列表会重新排序，同一处可能换成别的分支行：连击只执行第一下，其后的按下
            // 算第三击，不签出也不误触指针下的分支。
            Target::Log(target @ crate::app::git::log::LogTarget::StarBranch(_)) => {
                if self.click_count(x, y) == 1 {
                    self.press_log(target);
                }
                if let Some(click) = &mut self.pointer.last_click {
                    click.count = 2;
                }
            }
            // 分支面板里的分支：单击筛选，双击签出（第一次点击已经按它筛选了），
            // 再连续点击不做别的。
            Target::Log(target @ crate::app::git::log::LogTarget::BranchRow(i)) => {
                match self.click_count(x, y) {
                    1 => self.press_log(target),
                    2 => self.checkout_log_branch_row(i),
                    _ => {}
                }
            }
            Target::Log(target @ crate::app::git::log::LogTarget::RefBadge(row, idx)) => {
                match self.click_count(x, y) {
                    1 => self.press_log(target),
                    2 => self.checkout_log_ref(row, idx),
                    _ => {}
                }
            }
            Target::Log(target @ crate::app::git::log::LogTarget::CopyRef(idx)) => {
                match self.click_count(x, y) {
                    1 => self.press_log(target),
                    2 => self.checkout_selected_log_ref(idx),
                    _ => {}
                }
            }
            Target::Log(target) => {
                let count = self.click_count(x, y);
                self.press_log(target);
                // 双击一个提交时打开其改动的第一个文件，效果等同于按回车。
                if let (
                    2,
                    crate::app::git::log::LogTarget::Row(row)
                    | crate::app::git::log::LogTarget::Dot(row)
                    | crate::app::git::log::LogTarget::Avatar(row),
                ) = (count, target)
                {
                    self.open_log_row_first_file(row);
                }
            }
            // 按住 `⌘`/`Ctrl` 或 `⌥` 点击最近的目录时临时在新窗口中打开，不修改默认打开方式。
            Target::Start(crate::app::StartAction::Recent(i)) if self.new_window_held() => {
                self.open_recent_in_new_window(i);
            }
            Target::Start(action) => self.run_start_action(action),
            Target::Sticky(row) => self.click_sticky(row, x),
            Target::Folded(line) => self.click_folded(line),
            Target::HttpRun(line) => {
                self.send_http_request(Some(line));
            }
            Target::PluginNote(key) => {
                if self.plugin_note_clicked(key) {
                    return;
                }
                // 图标没有自己的操作时，点击与没有图标时相同。
                match self.breakpoint_slot_at(x, y) {
                    Some(line) => self.toggle_breakpoint(Some(line)),
                    None => self.click_editor(x, y),
                }
            }
            Target::LongLine(line) => {
                self.set_focus(Focus::Editor);
                self.show_whole_line(line);
            }
            Target::Blame(line) => self.click_blame(line),
            Target::Breakpoint(line) => self.toggle_breakpoint(Some(line)),
            // 行尾标注只在按住主修饰键时查看提交，普通点击与点行尾空白相同。
            Target::InlineBlame(line) if self.command_held() => self.click_blame(line),
            Target::ChangeMark(_) => {
                self.click_change_mark(x, y);
            }
            // 行号栏：点折叠箭头折叠或展开，点行号选中整行（由编辑区处理）。
            Target::Gutter => match self.fold_at(x, y) {
                Some(line) => self.click_fold(line),
                None => self.click_editor(x, y),
            },
            Target::LogText => {
                // 详情里没按在可点击的条目上：选字（双击选一整行），按在空白处清掉选中。
                let count = self.click_count(x, y);
                if self.press_log_text(x, y, count) {
                    self.pointer.drag = Drag::LogText;
                }
            }
            Target::Editor | Target::InlineBlame(_) => self.click_editor(x, y),
            Target::Picture => self.click_picture(x, y),
            Target::Table => {
                self.set_focus(Focus::Editor);
                self.preview.table_layout.focused = true;
                self.click_table(x, y);
            }
            Target::Terminal => {
                if self.terminal_view().contains(x, y) {
                    self.terminal_mouse_down(x, y, MouseButton::Left);
                } else {
                    self.set_focus(Focus::Terminal);
                    self.reset_blink();
                    self.request_redraw();
                }
            }
            Target::TerminalBlock(_) => self.terminal_mouse_down(x, y, MouseButton::Left),
            Target::TerminalHeader(_) if self.field_at(x, y) == Some(Focus::TerminalRename) => {
                self.set_focus(Focus::TerminalRename);
                self.click_field(x, y);
                self.request_redraw();
            }
            Target::TerminalHeader(_) if self.field_at(x, y) == Some(Focus::TerminalFind) => {
                self.set_focus(Focus::TerminalFind);
                self.click_field(x, y);
                self.request_redraw();
            }
            Target::TerminalHeader(crate::app::terminal::HeaderHit::Find(part)) => {
                self.press_terminal_find(part);
            }
            // 运行配置的按钮不移动焦点，不打断正在进行的编辑。
            Target::TerminalHeader(crate::app::terminal::HeaderHit::Run(button)) => {
                self.press_run_button(button);
            }
            Target::TerminalHeader(hit) => {
                use crate::app::terminal::HeaderHit;
                let terminal_focus = !matches!(
                    hit,
                    HeaderHit::AuxTab(_)
                        | HeaderHit::AuxClose(_)
                        | HeaderHit::OutlineFold
                        | HeaderHit::SearchDialog
                        | HeaderHit::More
                        | HeaderHit::Maximize
                        | HeaderHit::Hide
                );
                if matches!(
                    hit,
                    HeaderHit::Tab(_)
                        | HeaderHit::New
                        | HeaderHit::TerminalTab
                        | HeaderHit::TerminalPicker
                ) && self.aux_tab_group(self.terminal.group_at)
                {
                    let aux_shown = self.aux_tab_shown_in_group(self.terminal.group_at);
                    self.hide_aux_tab(self.terminal.group_dock(self.terminal.group_at));
                    // 窄栏竖向模式下正处于辅助页时，点击下拉胶囊先切回终端，再点一次才展开列表。
                    if hit == HeaderHit::TerminalPicker && aux_shown {
                        self.set_focus(Focus::Terminal);
                        self.relayout();
                        self.request_redraw();
                        return;
                    }
                }
                if terminal_focus {
                    self.set_focus(Focus::Terminal);
                }
                match hit {
                    HeaderHit::AuxTab(tab) => {
                        self.show_aux_tab(tab);
                        self.pointer.drag = Drag::AuxTab {
                            tab,
                            from: (x, y),
                            moving: false,
                        };
                    }
                    HeaderHit::AuxClose(tab) => self.close_aux_tab(tab),
                    HeaderHit::OutlineFold => self.fold_all_outline(),
                    HeaderHit::SearchDialog => self.open_search_dialog_with(None),
                    HeaderHit::TerminalTab => {
                        self.ensure_open_terminal_tab();
                        self.relayout();
                        self.request_redraw();
                    }
                    HeaderHit::TerminalPicker => self.open_terminal_picker_menu(),
                    // 双击标签重命名。
                    HeaderHit::Tab(i) if self.click_count(x, y) == 2 => {
                        self.activate_terminal_tab(i);
                        self.open_terminal_rename(i);
                    }
                    HeaderHit::Tab(i) => {
                        let at = self.terminal.strip.along((x, y));
                        self.press_terminal_tab(i, at);
                    }
                    HeaderHit::Close(i) => self.close_terminal_tab_shown(i),
                    // 双击列表里拆分出的终端：换到前台并重命名它。
                    HeaderHit::Pane(i, at) if self.click_count(x, y) == 2 => {
                        self.select_terminal_pane(i, at);
                        self.open_terminal_rename(i);
                    }
                    HeaderHit::Pane(i, at) => self.select_terminal_pane(i, at),
                    HeaderHit::ClosePane(i, at) => self.close_terminal_pane_at(i, at),
                    HeaderHit::New => self.new_terminal_tab(),
                    HeaderHit::Restart => self.request_terminal_restart(),
                    HeaderHit::More => self.open_terminal_more_menu(),
                    HeaderHit::Maximize => {
                        let dock = self.terminal.group_dock(self.terminal.group_at);
                        self.toggle_terminal_maximized_dock(dock);
                    }
                    HeaderHit::Split => self.split_terminal(None),
                    HeaderHit::FindOpen => self.open_terminal_find(),
                    HeaderHit::RunScrollEnd => self.scroll_terminal(isize::MIN),
                    HeaderHit::RunMore => {
                        let at = self
                            .hits
                            .terminal
                            .iter()
                            .find(|(_, hit)| *hit == HeaderHit::RunMore)
                            .map_or((x, y), |(rect, _)| (rect.x, rect.bottom() + 2.0));
                        self.open_button_menu(
                            crate::app::MenuButton::RunMore,
                            crate::app::input::context_menu::MenuTarget::RunMore,
                            at,
                        );
                    }
                    HeaderHit::Hide => {
                        if self.run_pane_tab_active_here() {
                            // 运行工具窗口页签：只收起页签，会话留在后台（Forge hidePane）。
                            self.hide_run_pane_tab();
                        } else {
                            // 编辑器页签里的终端：先移回面板，再由收起流程隐藏；终端进程保留。
                            if self.terminal_in_editor() {
                                self.move_terminal_to_panel();
                            }
                            self.collapse_terminal_dock();
                        }
                    }
                    HeaderHit::ShellMenu => {
                        let at = self
                            .hits
                            .terminal
                            .iter()
                            .find(|(_, hit)| *hit == HeaderHit::ShellMenu)
                            .map_or((x, y), |(rect, _)| (rect.x, rect.bottom() + 2.0));
                        self.open_button_menu(
                            crate::app::MenuButton::TerminalShells,
                            crate::app::input::context_menu::MenuTarget::TerminalShells,
                            at,
                        );
                    }
                    HeaderHit::Editor => self.move_terminal_to_editor(),
                    HeaderHit::Panel => self.move_terminal_to_panel(),
                    HeaderHit::Run(_) | HeaderHit::Find(_) => {}
                }
            }
            Target::TerminalGroupSplit(index) if self.click_count(x, y) >= 2 => {
                self.reset_terminal_group_split(index);
            }
            Target::TerminalGroupSplit(index) => {
                self.pointer.drag = Drag::TerminalGroupSplit { index };
            }
            // 双击竖向终端列表的左边缘恢复默认宽度，单击按住开始拖动。
            Target::TerminalListEdge(_) if self.click_count(x, y) >= 2 => {
                self.reset_terminal_list_width();
            }
            Target::TerminalListEdge(group) => self.press_terminal_list_edge(group, x),
            Target::TerminalSplit(index) if self.click_count(x, y) >= 2 => {
                self.reset_terminal_split(index);
            }
            Target::TerminalSplit(index) => {
                self.pointer.drag = Drag::TerminalSplit { index };
            }
            Target::PaneDivider(index) if self.click_count(x, y) >= 2 => {
                self.reset_pane_divider(index);
            }
            Target::PaneDivider(index) => {
                self.pointer.drag = Drag::PaneDivider { index };
            }
            // 双击分隔线恢复为两边各占一半，单击按住开始拖动。
            Target::SplitDivider if self.click_count(x, y) >= 2 => {
                self.preview.split_share = None;
                self.relayout();
                self.request_redraw();
            }
            Target::SplitDivider => {
                let position = self.split_position();
                let (l, vertical) = (&self.layout, position.vertical());
                let first = if position.preview_first() {
                    l.split
                } else {
                    l.editor
                };
                self.pointer.drag = Drag::SplitDivider {
                    start: if vertical { y } else { x },
                    first: if vertical { first.h } else { first.w },
                };
            }
            Target::OutlineDivider => {
                let (start, size) = self.outline_drag_start(y);
                self.pointer.drag = Drag::OutlineDivider { start, size };
            }
            Target::SectionDivider(index) => {
                let size = (self.panels.sections.placed.get(index)).map_or(0.0, |s| s.body().h);
                self.pointer.drag = Drag::SectionDivider {
                    index,
                    start: y,
                    size,
                };
            }
            Target::CommitDrawerDivider(drawer) if self.click_count(x, y) == 2 => {
                self.reset_commit_drawer_height(drawer);
            }
            Target::CommitDrawerDivider(drawer) => {
                let parts = self.commit_parts();
                let area = match drawer {
                    crate::app::CommitDrawer::History => parts.history,
                    crate::app::CommitDrawer::Worktrees => parts.worktrees,
                    crate::app::CommitDrawer::Stashes => parts.stashes,
                };
                if let Some(area) = area {
                    self.pointer.drag = Drag::CommitDrawerDivider {
                        drawer,
                        start: y,
                        size: area.h,
                    };
                }
            }
            Target::GitPanel(PanelHit::Divider) if self.click_count(x, y) == 2 => {
                self.reset_git_panel_height();
            }
            Target::GitPanel(PanelHit::Divider) => {
                let size = self.layout.git_panel.h;
                self.pointer.drag = Drag::GitPanelDivider { start: y, size };
            }
            Target::GitPanel(hit) => self.press_git_panel(hit),
            Target::PluginPanelDivider => {
                let size = self.layout.plugin_panel.w;
                self.pointer.drag = Drag::PluginPanelDivider { start: x, size };
            }
            Target::TerminalDivider(dock) => {
                // 最大化、还原途中按下时停在终点，从当前大小开始拖。
                self.terminal.dock_mut(dock).grow = None;
                let l = self.terminal_dock_card(dock);
                let (start, size) = if self.dock_right(dock) {
                    (x, l.w)
                } else {
                    (y, l.h)
                };
                self.pointer.drag = Drag::TerminalDivider { dock, start, size };
                self.terminal_dragging(true);
            }
        }
    }

    /// 按下滚动条 `bar`，抓住滑块 `grab` 处开始拖；点在轨道上时滑块立即跳到鼠标处，
    /// 无需等待鼠标移动。
    pub(super) fn grab_scrollbar(&mut self, bar: Scrollbar, grab: f32) {
        self.settle_glides();
        self.pointer.drag = Drag::Scrollbar { bar, grab };
        let (x, y) = self.pointer.mouse;
        self.on_mouse_move(x, y);
    }

    /// 点在查找条上：点按钮时焦点留在原来的输入框里；点在第二行时编辑替换文字。
    fn click_search(&mut self, x: f32, y: f32) {
        let parts = self.layout.search_parts();
        match parts.button_at(x, y) {
            Some(button) => {
                if !matches!(self.focus, Focus::Search | Focus::Replace) {
                    self.set_focus(Focus::Search);
                }
                self.press_search_button(button);
            }
            None => {
                let focus = if parts.replace_field.h > 0.0 && y >= parts.replace_field.y {
                    Focus::Replace
                } else {
                    Focus::Search
                };
                self.set_focus(focus);
                self.click_field(x, y);
            }
        }
    }

    /// 处理顶栏空白处的点击：拖动窗口；双击时按系统设置缩放或最小化窗口，全屏时都不做。开启
    /// 设置时双击标签区的空白处新建未命名文件（见 [`Self::title_bar_new_file`]）。
    fn click_title_bar(&mut self, x: f32, y: f32) {
        let double = self.title_bar_pressed(x, y);
        if double && self.title_bar_new_file(x, y) {
            return;
        }
        if self.window.fullscreen {
            return;
        }
        // 这次按下交给窗口管理器（拖动窗口可能收不到松开）：它在本程序里的部分到此结束。窗格
        // 因此移动时，普通点击的连击记录随之作废（见 `App::after_expanded_change`）；顶栏的记录
        // 保留，在同一处空白再按一下仍是双击顶栏。
        self.end_pane_hold();
        if double && self.title_bar_zooms_at(x) {
            self.title_bar_double_click();
        } else if let Some(window) = &self.window.handle {
            let _ = window.drag_window();
        }
    }

    /// 返回连击判断允许的位置偏差（逻辑像素）。
    ///
    /// 当前点击由触摸点按产生时取 [`touch::TAP_SLOP`]，容纳两次落指之间的位置偏差；
    /// 鼠标点击取 4 逻辑像素，容纳按下与松开之间指针的轻微移动。
    pub(super) fn repeat_slop(&self) -> f32 {
        if self.input.touch.tapping {
            touch::TAP_SLOP
        } else {
            4.0
        }
    }

    /// 双击顶栏空白处 (`x`, `y`) 时，开启了 `editor.newFileOnDoubleClick` 且落在当前窗格标签区的
    /// 空白处则新建未命名文件，返回是否新建。
    ///
    /// 设置关闭时（默认），以及标签区以外的顶栏（侧栏上方、窗口按钮旁），仍执行标题栏的双击动作。
    pub(in crate::app) fn title_bar_new_file(&mut self, x: f32, y: f32) -> bool {
        let inside =
            self.config.new_file_on_double_click == Some(true) && self.layout.tabs.contains(x, y);
        if inside {
            self.new_file();
        }
        inside
    }

    /// 是否在双击顶栏空白处横坐标 `x`（逻辑像素）的位置时执行标题栏的双击动作。
    ///
    /// macOS 上该动作由系统偏好决定，任何位置都执行；其他系统上见
    /// [`Self::title_bar_double_click_zooms`]。
    pub(in crate::app) fn title_bar_zooms_at(&self, x: f32) -> bool {
        cfg!(target_os = "macos") || self.title_bar_double_click_zooms(x)
    }

    /// 记录顶栏空白处按下的位置和时刻，返回本次按下是否构成双击。
    ///
    /// 构成双击时清除记录，下一次按下重新计数。鼠标点击与触摸点按共用该判断。
    pub(in crate::app) fn title_bar_pressed(&mut self, x: f32, y: f32) -> bool {
        let slop = self.repeat_slop();
        let double = self.pointer.title_click.take().is_some_and(|c| {
            c.at.elapsed() < DOUBLE_CLICK && (c.x - x).abs() < slop && (c.y - y).abs() < slop
        });

        if double {
            return true;
        }

        self.pointer.title_click = Some(Click {
            at: Instant::now(),
            x,
            y,
            count: 1,
        });

        false
    }

    /// 记录这次点击并返回连击次数：1 为单击，2 为双击，3 为三击，再点击则重新从 1 开始。
    ///
    /// 相邻两次点击的间隔小于 `DOUBLE_CLICK`，且横纵坐标之差均小于 [`App::repeat_slop`]
    /// 返回的容差时，计为连击。
    pub(in crate::app) fn click_count(&mut self, x: f32, y: f32) -> u8 {
        let slop = self.repeat_slop();
        let count = match self.pointer.last_click {
            Some(c)
                if c.at.elapsed() < DOUBLE_CLICK
                    && (c.x - x).abs() < slop
                    && (c.y - y).abs() < slop =>
            {
                c.count % 3 + 1
            }
            _ => 1,
        };
        self.pointer.last_click = Some(Click {
            at: Instant::now(),
            x,
            y,
            count,
        });
        count
    }
}
