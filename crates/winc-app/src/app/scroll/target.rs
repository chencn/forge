//! 滚动的目标：按位置确定滚轮、触控板和触摸惯性滚动的区域，并按区域滚动、限制范围。
//!
//! 判断（[`App::scroll_target_at`]）与滚动（[`App::scroll_target_by`]）分开：滚轮过渡和惯性在
//! 开始时记下目标，此后各帧按记下的目标滚动，不随鼠标的移动改变。

use super::*;

use crate::app::workspace::picker::picker_span;
use winc_layout::DebugPane;

/// 滚轮、触控板和触摸惯性滚动的区域。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ScrollTarget {
    /// 窗口内的提示框打开时不滚动任何内容。
    Blocked,
    /// 窗口内的菜单：滚动鼠标所在的一级。
    Popup,
    /// 对话框打开时只滚动交互式变基的列表，下方的内容不滚动。
    Dialog,
    /// 设置浮层的正文。
    Settings,
    /// 设置浮层的分类列表。
    SettingsNav,
    /// 终端查找条；`true` 表示位于输入框上，文字过长时横向滚动输入框。
    TerminalFind(bool),
    /// `⌘P` 面板的列表。
    Picker,
    /// 在文件中查找的结果列表和预览，在对话框或辅助栏的「搜索」标签中。
    Search,
    /// 编辑区的标签栏。
    Tabs,
    /// 提交视图的提交信息框。
    CommitMessage,
    /// 查找条中有多行文字的输入框：`true` 表示替换输入框，否则是查找输入框。
    FindField(bool),
    /// 提交视图的更改列表。
    Commit,
    /// 提交视图中提交历史一组的各行。
    CommitHistory,
    /// 提交视图中工作树一组的各行。
    CommitWorktrees,
    /// 提交视图中储藏一组的各行。
    CommitStashes,
    /// 文件视图顶部的「已打开的编辑器」列表。
    OpenEditors,
    /// 文件视图底部的大纲列表。
    Outline,
    /// 调试面板的一个列表。
    Debug(DebugPane),
    /// 问题面板的列表。
    Problems,
    /// 全局搜索的结果列表。
    Results,
    /// 文件树。
    Tree,
    /// 日志的详情一栏。
    LogDetails,
    /// 日志左侧的分支面板。
    LogBranches,
    /// 日志最左侧竖向工具栏。
    LogRail,
    /// Git 面板中日志的提交列表（面板模式）；编辑区模式下提交列表按编辑区的文档滚动。
    GitPanel,
    /// 右侧 Maven 工具窗口的树。
    Maven,
    /// 从日志打开的差异左侧的文件栏。
    LogFiles,
    /// 终端面板的标签条。
    TerminalStrip,
    /// 终端的回滚缓冲，或终端中接收滚轮的程序。
    Terminal,
    /// Markdown 预览。
    Markdown,
    /// PDF 预览的缩略图栏。
    PdfStrip,
    /// PDF 预览的正文。
    Pdf,
    /// 图片预览。
    Picture,
    /// 表格预览。
    Table,
    /// 插件页面标签。
    Page(DocumentId),
    /// 编辑区中显示的文档。
    Editor(DocumentId),
    /// 不在任何可滚动的区域上。
    Nothing,
}

impl ScrollTarget {
    /// 是否为滚动后鼠标下方的行随之变化、需要重新判断悬停目标的列表。
    fn moves_rows(self) -> bool {
        matches!(
            self,
            Self::Picker
                | Self::Tabs
                | Self::Commit
                | Self::CommitHistory
                | Self::CommitWorktrees
                | Self::CommitStashes
                | Self::Outline
                | Self::Debug(_)
                | Self::Results
                | Self::Tree
                | Self::TerminalStrip
                | Self::LogFiles
                | Self::GitPanel
                | Self::Problems
                | Self::Maven
        )
    }
}

impl App {
    /// 返回窗口坐标 (`x`, `y`)（逻辑像素）处的滚动目标。
    ///
    /// 只做判断，不改变任何状态。浮层与对话框优先于下方的区域；三栏合并的两侧按中间的文档
    /// 处理。
    pub(crate) fn scroll_target_at(&self, x: f32, y: f32) -> ScrollTarget {
        let l = self.layout;
        if self.overlays.alert.is_some() {
            return ScrollTarget::Dialog;
        }
        if self.overlays.project_icon_dialog.is_some() {
            return ScrollTarget::Blocked;
        }
        if self.popup().is_some() {
            return ScrollTarget::Popup;
        }
        if self.overlays.plugin_input.is_some() {
            return ScrollTarget::Dialog;
        }
        if self.overlays.form_dialog.is_some() {
            return if self.picker_chooses_form_base() {
                if l.picker.contains(x, y) {
                    ScrollTarget::Picker
                } else {
                    ScrollTarget::Blocked
                }
            } else {
                ScrollTarget::Dialog
            };
        }
        let on_picker = self.overlays.picker.open && l.picker.contains(x, y);
        let on_search = self.search_dialog_part_at(x, y).is_some();
        let x = if self.in_merge_pane(x, y) {
            l.text.x
        } else {
            x
        };
        if self.settings.open {
            let layout = self.settings_layout();
            return if layout.nav_body.contains(x, y) {
                ScrollTarget::SettingsNav
            } else if layout.body.contains(x, y) {
                ScrollTarget::Settings
            } else {
                ScrollTarget::Blocked
            };
        }
        // 快速打开面板浮在 Git 面板、编辑区和侧栏之上：先于它们判断。
        if on_picker {
            return ScrollTarget::Picker;
        }
        if on_search {
            return ScrollTarget::Search;
        }
        if !self.overlays.picker.open
            && self
                .terminal_find_bar()
                .is_some_and(|bar| bar.contains(x, y))
        {
            return ScrollTarget::TerminalFind(self.field_at(x, y) == Some(Focus::TerminalFind));
        }
        // Git 面板最大化时盖在侧栏、编辑区和终端上面：先于它们判断。
        if self.in_git_panel(x, y) {
            let parts = self.log_parts();
            return if parts.rail.contains(x, y) {
                ScrollTarget::LogRail
            } else if parts.details.contains(x, y) {
                ScrollTarget::LogDetails
            } else if parts.branches.contains(x, y) {
                ScrollTarget::LogBranches
            } else if parts.list.contains(x, y) {
                ScrollTarget::GitPanel
            } else {
                ScrollTarget::Nothing
            };
        }
        if self.docked_part_at(x, y).is_some() {
            return ScrollTarget::Search;
        }
        let in_list =
            |app: &App| app.commit_parts().list.contains(x, y) || app.in_commit_overflow(x, y);
        // 分栏时按鼠标所在的那一栏的标签栏算。
        let group = (self.terminal_group_at(x, y))
            .and_then(|at| self.terminal_group_cards().get(at).copied())
            .unwrap_or(l.terminal);
        let terminal_header = group.y + crate::app::terminal::header_height(group);
        // 查找条浮在编辑区之上，滚轮落在有多行文字的输入框上时滚动输入框。
        if l.search.contains(x, y) {
            let replace = match self.field_at(x, y) {
                Some(Focus::Search) => Some(false),
                Some(Focus::Replace) => Some(true),
                _ => None,
            };
            let find = &self.bars.find;
            if let Some(replace) = replace
                && [&find.input, &find.replace_input][usize::from(replace)]
                    .text()
                    .contains('\n')
            {
                return ScrollTarget::FindField(replace);
            }
        }
        if l.maven.contains(x, y) {
            ScrollTarget::Maven
        } else if l.tabs.contains(x, y) {
            ScrollTarget::Tabs
        } else if self.commit_shown() && self.commit_parts().message.contains(x, y) {
            ScrollTarget::CommitMessage
        } else if self.commit_shown() && in_list(self) {
            ScrollTarget::Commit
        } else if self.commit_shown()
            && (self.history_rows_area()).is_some_and(|rows| rows.contains(x, y))
        {
            ScrollTarget::CommitHistory
        } else if self.commit_shown()
            && (self.worktree_rows_area()).is_some_and(|rows| rows.contains(x, y))
        {
            ScrollTarget::CommitWorktrees
        } else if self.commit_shown()
            && (self.stash_rows_area()).is_some_and(|rows| rows.contains(x, y))
        {
            ScrollTarget::CommitStashes
        } else if self.open_editors_list().contains(x, y) {
            ScrollTarget::OpenEditors
        } else if self.outline_shown() && self.outline_list().contains(x, y) {
            ScrollTarget::Outline
        } else if let Some(id) = self.docked_page_at(x, y) {
            ScrollTarget::Page(id)
        } else if let Some(pane) = self.debug_pane_at(x, y) {
            ScrollTarget::Debug(pane)
        } else if self.problems_tab_shown() && self.problems_list().contains(x, y) {
            ScrollTarget::Problems
        } else if self.panel_shown() && l.sidebar.contains(x, y) {
            ScrollTarget::Results
        } else if l.sidebar.contains(x, y) || self.in_tree_overflow(x, y) {
            ScrollTarget::Tree
        } else if self.log_active() && self.log_parts().rail.contains(x, y) {
            ScrollTarget::LogRail
        } else if self.log_active() && self.log_parts().details.contains(x, y) {
            ScrollTarget::LogDetails
        } else if self.log_active() && self.log_parts().branches.contains(x, y) {
            ScrollTarget::LogBranches
        } else if self
            .terminal_tab_list()
            .is_some_and(|list| list.contains(x, y))
            || (self.terminal_dock_at(x, y).is_some() && y < terminal_header)
        {
            ScrollTarget::TerminalStrip
        } else if self.terminal_contains(x, y) {
            ScrollTarget::Terminal
        } else if let Some(id) = self.page_at(x, y) {
            ScrollTarget::Page(id)
        } else if self.preview.markdown.area.contains(x, y) {
            ScrollTarget::Markdown
        } else if self.preview.pdf.strip.contains(x, y) {
            ScrollTarget::PdfStrip
        } else if self.preview.pdf.area.contains(x, y) {
            ScrollTarget::Pdf
        } else if self.picture_at(x, y) {
            ScrollTarget::Picture
        } else if self.table_at(x, y) {
            ScrollTarget::Table
        } else if self.in_log_files(x, y) {
            ScrollTarget::LogFiles
        } else if l.editor.contains(x, y)
            && let Some(doc) = self.editor.active()
        {
            ScrollTarget::Editor(doc.id)
        } else {
            ScrollTarget::Nothing
        }
    }

    /// 按目标 `target` 滚动 `dx`、`dy`（逻辑像素，向右、向下滚动为负）。
    ///
    /// `origin` 是确定目标时的位置，用于需要位置的区域（菜单的层级、表格、Markdown 中的宽表格）；
    /// `shift` 表示竖直滚动按横向处理（按住 `Shift` 转动鼠标滚轮）。滚动后按鼠标的当前位置重新
    /// 判断悬停目标。
    pub(crate) fn scroll_target_by(
        &mut self,
        target: ScrollTarget,
        origin: (f32, f32),
        shift: bool,
        (dx, dy): (f32, f32),
    ) {
        let (x, y) = origin;
        // 滚在不在用的一栏上：把那一栏换进来滚，不改用它。
        if matches!(target, ScrollTarget::Terminal | ScrollTarget::TerminalStrip)
            && let Some(at) =
                (self.terminal_group_at(x, y)).filter(|&at| at != self.terminal.group_at)
        {
            return self.with_terminal_group(at, |app| {
                let target = app.scroll_target_at(x, y);
                app.scroll_target_by(target, origin, shift, (dx, dy));
            });
        }
        // 补全列表浮在编辑区之上，滚轮落在列表上时滚动列表。
        if self.scroll_suggest(origin, dy) {
            return;
        }
        // 可以横向滚动的区域按住 `Shift` 时改为横向滚动；列表仍按竖直方向滚动。
        let (sx, sy) = if shift { (dy, 0.0) } else { (dx, dy) };
        // 竖直滚动同样用于横向排列的标签栏、标签条和输入框。
        let along = if dx.abs() > dy.abs() { dx } else { dy };
        match target {
            ScrollTarget::Blocked | ScrollTarget::Nothing => return,
            ScrollTarget::Popup => {
                // 菜单按鼠标位置选择滚动的层级。
                let mouse = std::mem::replace(&mut self.pointer.mouse, origin);
                self.popup_wheel(dy);
                self.pointer.mouse = mouse;
            }
            ScrollTarget::Dialog => {
                if self.overlays.alert.is_some() {
                    self.alert_wheel(dy);
                } else if self.overlays.plugin_input.is_some() {
                    self.wheel_plugin_input(dy);
                } else if !self.scroll_branch_suggestions(origin, dy) {
                    self.rebase_wheel(dy);
                    self.scroll_push_list(-dy);
                }
            }
            ScrollTarget::Settings => self.settings_scroll_by(dy),
            ScrollTarget::SettingsNav => self.settings_nav_scroll_by(dy),
            ScrollTarget::TerminalFind(on_field) => {
                if let Some(find) = self.terminal.find.as_mut().filter(|_| on_field) {
                    find.field.wheel_scroll(-along);
                }
            }
            ScrollTarget::Picker if self.overlays.picker.places().is_some() => {
                if !(sx.abs() > sy.abs() && self.scroll_places_preview(origin, sx)) {
                    self.step_places(dy);
                }
            }
            ScrollTarget::Search => {
                // 预览的代码上横向滚动时滚动代码，其余滚动结果列表。
                let on_code = (self.hits.search_preview).is_some_and(|p| p.area.contains(x, y));
                if !(on_code && sx.abs() > sy.abs() && self.scroll_search_preview(sx)) {
                    self.scroll_search_dialog(-sy);
                }
            }
            ScrollTarget::Tabs => self.scroll_pane_by(target, along),
            ScrollTarget::CommitMessage => {
                // 上限在绘制时按文字的行数收紧。
                let view = &mut self.git.commit.message.view;
                view.scroll = (view.scroll - dy).max(0.0);
            }
            ScrollTarget::FindField(replace) => {
                let find = &mut self.bars.find;
                let field = if replace {
                    &mut find.replace_input
                } else {
                    &mut find.input
                };
                field.view.scroll = (field.view.scroll - dy).max(0.0);
            }
            ScrollTarget::Tree => {
                self.scroll_pane_by(target, sy);
                // 斜向滚动只取主方向，竖直滚动时不同时产生左右位移。
                if sx != 0.0 && (sy == 0.0 || sx.abs() > sy.abs()) {
                    let max_x = self.tree_max_scroll_x();
                    self.panels.tree.scroll_x = (self.panels.tree.scroll_x - sx).clamp(0.0, max_x);
                }
            }
            ScrollTarget::TerminalStrip => {
                let delta = if self.terminal_tab_list().is_some() {
                    dy
                } else {
                    along
                };
                self.terminal.strip.wheel(delta);
            }
            ScrollTarget::Terminal => self.terminal_wheel(dy),
            ScrollTarget::Markdown => {
                // 横向滚动落在比正文宽的表格上时滚动该表格，其余按竖直方向滚动预览。
                let table =
                    sx != 0.0 && crate::app::preview::markdown::laid::scroll_table(self, x, y, sx);
                if !table && !self.scroll_toc((x, y), dy) {
                    self.scroll_pane_by(target, dy);
                }
            }
            ScrollTarget::PdfStrip => self.scroll_pdf_strip(dy),
            ScrollTarget::Pdf => self.scroll_pdf_by(sx, sy),
            ScrollTarget::Picture => self.scroll_picture_by(sx, sy),
            ScrollTarget::Table => self.scroll_table(sx, sy, origin),
            ScrollTarget::Page(id) => {
                self.pan_document(id, (x, y), sx);
                // 表格优先接收横向滚动，代码框优先接收纵向滚动。
                if !self.preview_error_input(id, (x, y), Some(dy))
                    && (sx == 0.0 || !self.scroll_page_table(id, (x, y), sx))
                    && !self.scroll_code_cell(id, (x, y), dy)
                {
                    self.scroll_page_boxes(id, (x, y), dy);
                }
            }
            ScrollTarget::Editor(id) => self.scroll_editor_by_pixels(id, sx, sy),
            ScrollTarget::GitPanel => self.scroll_panel_log(dy),
            ScrollTarget::Maven => self.maven_wheel(-dy),
            ScrollTarget::Picker
            | ScrollTarget::Commit
            | ScrollTarget::CommitHistory
            | ScrollTarget::CommitWorktrees
            | ScrollTarget::CommitStashes
            | ScrollTarget::OpenEditors
            | ScrollTarget::Outline
            | ScrollTarget::Debug(_)
            | ScrollTarget::Problems
            | ScrollTarget::Results
            | ScrollTarget::LogDetails
            | ScrollTarget::LogBranches
            | ScrollTarget::LogRail
            | ScrollTarget::LogFiles => self.scroll_pane_by(target, dy),
        }
        if target.moves_rows() {
            self.set_hover(self.hover_at(self.pointer.mouse.0, self.pointer.mouse.1));
        }
        self.request_redraw();
    }

    /// 位置浮窗按整行滚动 `dy`（逻辑像素），始终只显示完整的行。
    ///
    /// 滚动量累计满一行才滚动一行，触控板的小幅滑动不会使行只显示一部分。
    fn step_places(&mut self, dy: f32) {
        self.overlays.picker.places_wheel += dy;
        let steps = (self.overlays.picker.places_wheel / PICKER_ROW).trunc();
        self.overlays.picker.places_wheel -= steps * PICKER_ROW;
        let max = (self.pane_max(ScrollTarget::Picker) / PICKER_ROW).ceil() * PICKER_ROW;
        self.overlays.picker.scroll =
            (self.overlays.picker.scroll - steps * PICKER_ROW).clamp(0.0, max);
    }

    /// 把区域 `target` 的滚动位置减少 `delta`（逻辑像素），限制在有效范围内。
    fn scroll_pane_by(&mut self, target: ScrollTarget, delta: f32) {
        if let Some(scroll) = self.pane_scroll(target) {
            self.set_pane_scroll(target, scroll - delta);
        }
    }

    /// 返回区域 `target` 的竖直滚动位置（逻辑像素）；`target` 不是只保存一个竖直滚动位置的区域
    /// （列表、文件树、标签栏、预览），或该区域当前没有内容时返回 `None`。
    pub(crate) fn pane_scroll(&self, target: ScrollTarget) -> Option<f32> {
        match target {
            ScrollTarget::Picker => Some(self.overlays.picker.scroll),
            ScrollTarget::Tabs => Some(self.tabs.scroll),
            ScrollTarget::Commit => Some(self.git.commit.scroll),
            ScrollTarget::CommitHistory => Some(self.git.commit.history.drawer.scroll),
            ScrollTarget::CommitWorktrees => Some(self.git.commit.worktrees.scroll),
            ScrollTarget::CommitStashes => Some(self.git.commit.stashes.scroll),
            ScrollTarget::OpenEditors => Some(self.panels.open_editors.scroll),
            ScrollTarget::Outline => Some(self.panels.outline.scroll),
            ScrollTarget::Debug(pane) => Some(self.debug_scroll(pane)),
            ScrollTarget::Problems => Some(self.problems_scroll()),
            ScrollTarget::Results => Some(self.panels.global.scroll),
            ScrollTarget::Tree => Some(self.panels.tree.scroll),
            ScrollTarget::Maven => Some(self.maven.scroll),
            ScrollTarget::LogDetails => {
                let view = self.log_view();
                view.map(|view| view.details_scroll)
            }
            ScrollTarget::LogBranches => Some(self.git.log.branches_scroll),
            ScrollTarget::LogRail => Some(self.git.log.rail_scroll),
            ScrollTarget::LogFiles => Some(self.git.log.files.scroll),
            ScrollTarget::Markdown => self
                .preview
                .markdown
                .doc
                .map(|_| self.preview.markdown.scroll()),
            ScrollTarget::Pdf => Some(self.preview.pdf.scroll),
            _ => None,
        }
    }

    /// 返回区域 `target` 的最大竖直滚动位置（逻辑像素），不小于 0。
    pub(crate) fn pane_max(&self, target: ScrollTarget) -> f32 {
        let max = match target {
            ScrollTarget::Picker => {
                let rows = self.overlays.picker.hits.len() as f32;
                rows * PICKER_ROW - picker_span(self)
            }
            ScrollTarget::Tabs => self.tabs.max_scroll(),
            ScrollTarget::Commit => self.commit_max_scroll(),
            ScrollTarget::CommitHistory => self.history_max_scroll(),
            ScrollTarget::CommitWorktrees => self.worktree_max_scroll(),
            ScrollTarget::CommitStashes => self.stash_max_scroll(),
            ScrollTarget::OpenEditors => self.open_editors_max_scroll(),
            ScrollTarget::Outline => self.outline_max_scroll(),
            ScrollTarget::Problems => self.problems_max_scroll(),
            ScrollTarget::Debug(pane) => self.debug_max_scroll(pane),
            ScrollTarget::Results => self.results_max_scroll(),
            ScrollTarget::Tree => {
                let rows = self.editor.workspace.as_ref().map_or(0, |w| w.rows().len());
                tree_max_scroll(self.layout.tree, rows)
            }
            ScrollTarget::Maven => self.maven.max_scroll,
            ScrollTarget::LogDetails => self.git.log.details_max,
            ScrollTarget::LogBranches => self.git.log.branches_max,
            ScrollTarget::LogRail => self.git.log.rail_max,
            ScrollTarget::LogFiles => self.git.log.files.max,
            ScrollTarget::Markdown => self.preview.markdown.max_scroll(),
            ScrollTarget::Pdf => self.preview.pdf.max_scroll(),
            _ => 0.0,
        };
        max.max(0.0)
    }

    /// 把区域 `target` 的竖直滚动位置设为 `scroll`（逻辑像素），限制在 0 到 [`Self::pane_max`]
    /// 之间。
    ///
    /// Markdown 预览分栏显示时，左侧文字随之滚动到对应的位置（见 `App::scroll_markdown_to`）。
    pub(crate) fn set_pane_scroll(&mut self, target: ScrollTarget, scroll: f32) {
        let scroll = scroll.clamp(0.0, self.pane_max(target));
        match target {
            ScrollTarget::Markdown => self.scroll_markdown_to(scroll),
            _ => self.set_pane_raw(target, scroll),
        }
    }

    /// 把区域 `target` 的竖直滚动位置设为 `scroll`，不限制范围，也不同步其他区域。
    ///
    /// 供绘制前换入过渡中的位置、绘制后恢复目标位置使用（见 [`glide`](super::glide)）。
    pub(crate) fn set_pane_raw(&mut self, target: ScrollTarget, scroll: f32) {
        match target {
            ScrollTarget::Picker => self.overlays.picker.scroll = scroll,
            ScrollTarget::Tabs => self.tabs.scroll = scroll,
            ScrollTarget::Commit => self.git.commit.scroll = scroll,
            ScrollTarget::CommitHistory => self.git.commit.history.drawer.scroll = scroll,
            ScrollTarget::CommitWorktrees => self.git.commit.worktrees.scroll = scroll,
            ScrollTarget::CommitStashes => self.git.commit.stashes.scroll = scroll,
            ScrollTarget::OpenEditors => self.panels.open_editors.scroll = scroll,
            ScrollTarget::Outline => self.panels.outline.scroll = scroll,
            ScrollTarget::Debug(pane) => self.set_debug_scroll(pane, scroll),
            ScrollTarget::Problems => self.lsp.panel.scroll = scroll,
            ScrollTarget::Results => self.panels.global.scroll = scroll,
            ScrollTarget::Tree => self.panels.tree.scroll = scroll,
            ScrollTarget::Maven => self.maven.scroll = scroll,
            ScrollTarget::LogDetails => {
                let view = self.log_view_mut();
                if let Some(view) = view {
                    view.details_scroll = scroll;
                }
            }
            ScrollTarget::LogBranches => self.git.log.branches_scroll = scroll,
            ScrollTarget::LogRail => self.git.log.rail_scroll = scroll,
            ScrollTarget::LogFiles => self.git.log.files.scroll = scroll,
            ScrollTarget::Markdown => self.preview.markdown.set_scroll(scroll),
            ScrollTarget::Pdf => self.preview.pdf.scroll = scroll,
            _ => {}
        }
    }
}
