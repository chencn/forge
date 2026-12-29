//! 鼠标移动：悬停、各类拖动，以及拖选文字时的边缘自动滚动。

use super::*;

use crate::app::PICKER_ROW;
use crate::app::scroll::{ScrollTarget, set_scroll_line};

impl App {
    /// 记录鼠标所在的 Markdown 预览代码块和图片。
    pub(in crate::app) fn track_code_hover(&mut self, x: f32, y: f32) {
        if matches!(self.pointer.drag, Drag::MarkdownTocDivider { .. }) {
            if self.preview.markdown.code_hover.take().is_some()
                | self.preview.markdown.image_hover.take().is_some()
            {
                self.request_redraw();
            }
            return;
        }
        let code = (self.hits.markdown_codes.iter()).position(|r| r.contains(x, y));
        if code != self.preview.markdown.code_hover {
            self.preview.markdown.code_hover = code;
            self.request_redraw();
        }
        let image = self.image_hovered(x, y).map(|i| i.rect);
        if image != self.preview.markdown.image_hover {
            self.preview.markdown.image_hover = image;
            self.request_redraw();
        }
    }

    /// 处理鼠标移动到窗口坐标 (`x`, `y`)（逻辑像素）：更新悬停、指针样式和进行中的拖动。
    pub(in crate::app) fn on_mouse_move(&mut self, x: f32, y: f32) {
        let moved = self.pointer.mouse != (x, y);
        if self.drag_color_picker(x, y) {
            self.pointer.mouse = (x, y);
            return;
        }
        let prev_hover = self.pointer.hover;
        self.follow_pointer(x, y);
        if moved {
            self.select_hovered_place();
            self.restart_blame_hover(prev_hover != self.pointer.hover);
        }
    }

    /// [`Self::on_mouse_move`] 中更新悬停、指针样式和拖动的部分。
    fn follow_pointer(&mut self, x: f32, y: f32) {
        if self.pointer.mouse != (x, y) {
            self.overlays.tooltip.lsp_dismissed = false;
        }
        let (old_x, old_y) = self.pointer.mouse;
        // 追溯卡片中的「查看提交」同样如此。
        if let Some(card) = self.hits.blame_card
            && card.open.contains(old_x, old_y) != card.open.contains(x, y)
        {
            self.request_redraw();
        }
        // 诊断卡片的复制按钮随指针进出卡片显示、隐藏；它和「快速修复」在指针进出时改变底色。
        if let Some(card) = self.hits.lsp_diagnostic_card {
            let on = |rect: Option<cpui_render::Rect>, x, y| {
                rect.is_some_and(|rect| rect.contains(x, y))
            };
            let part = |x, y| {
                let inside = card.zone.contains(x, y);
                (inside, on(card.copy, x, y), on(card.fix, x, y))
            };
            if part(old_x, old_y) != part(x, y) {
                self.request_redraw();
            }
        }
        // 完整引用弹窗的悬停行与复制按钮随指针变化重绘；指针位于弹窗内时不穿透到下方列表行。
        if let Some(popover) = &self.git.log.refs_popover
            && !self.covered_by_overlay(x, y)
        {
            let hit_at = |px, py| {
                popover
                    .hits
                    .iter()
                    .find(|(r, _)| r.contains(px, py))
                    .map(|(_, t)| *t)
            };
            let changed = hit_at(old_x, old_y) != hit_at(x, y);
            let inside = popover.rect.contains(x, y);
            if changed {
                self.request_redraw();
            }
            if inside {
                self.pointer.mouse = (x, y);
                self.set_hover(Hover::None);
                self.update_cursor_icon();
                return;
            }
        }
        self.pointer.mouse = (x, y);
        self.update_scrollbar_hover(x, y);
        self.track_pdf_tools(x, y);
        // 在语言提示卡片中拖动选择文字：悬停的目标不变，卡片保持显示。
        if self.lsp_tip_drag(x, y) {
            self.update_cursor_icon();
            return;
        }

        // 鼠标离开顶栏时解除关闭标签期间锁定的宽度，标签重新排布。
        if y >= TOP_BAR_END && self.tabs.width_lock.take().is_some() {
            self.request_redraw();
        }

        // 窗口内的提示框和菜单位于最上层，打开期间只有它们响应悬停。
        if self.alert_mouse_move(x, y) || self.popup_mouse_move(x, y) {
            return;
        }
        // 「未提交的更改」中在某一段的差异上：交给那一段（按着鼠标时交给按下的那一段）。
        if self.combined_takes_pointer(x, y) && self.combined_mouse_move(x, y) {
            return;
        }
        // 对话框和设置浮层覆盖整个窗口：下方的按钮和文件树不响应悬停，只判断浮层内的各部分。
        if self.overlays.project_icon_dialog.is_some() {
            self.set_hover(Hover::None);
            self.update_cursor_icon();
            self.request_redraw();
            return;
        }
        if self.overlays.plugin_input.is_some() {
            self.hover_plugin_input(x, y);
            if self.pointer.drag == Drag::Field
                && let Some(field) = self.focused_field()
            {
                let pos = field.view.position_at_point(x, y);
                field.set_caret(pos, true);
                self.request_redraw();
            }
            return;
        }
        if self.overlays.form_dialog.is_some() {
            if self.picker_chooses_form_base() {
                if let Drag::Scrollbar { bar, grab } = self.pointer.drag {
                    self.drag_list_scrollbar(bar, y, grab);
                }
                self.set_hover(self.hover_at(x, y));
                self.update_cursor_icon();
                if self.pointer.drag == Drag::Field
                    && let Some(field) = self.focused_field()
                {
                    let pos = field.view.position_at_point(x, y);
                    field.set_caret(pos, true);
                    self.request_redraw();
                }
            } else {
                self.hover_form_dialog(x, y);
            }
            return;
        }
        if self.settings.open {
            // 拖动滚动条时下方的设置项不高亮；滑块在拖动和悬停时加深颜色。
            let hover = match self.pointer.drag {
                Drag::Scrollbar {
                    bar: bar @ (Scrollbar::Settings | Scrollbar::SettingsNav),
                    grab,
                } => {
                    self.drag_settings_scrollbar(bar, y, grab);
                    Some(Hover::Scrollbar(bar))
                }
                Drag::SettingsCard { grab } => {
                    self.drag_settings_card(x, y, grab);
                    Some(Hover::None)
                }
                _ => None,
            };
            if let Some(hover) = hover {
                self.set_settings_pointer(None, hover);
                self.update_cursor_icon();
            } else {
                self.update_settings_pointer(x, y);
            }

            if self.pointer.drag == Drag::Field
                && let Some(field) = self.focused_field()
            {
                let pos = field.view.position_at_point(x, y);
                field.set_caret(pos, true);
                self.request_redraw();
            }
            return;
        }

        // 鼠标位于全屏查看的图上或正在拖动图时，被遮住的部件不响应悬停。
        if self.diagram_view_mouse_move(x, y) {
            return;
        }

        self.track_tree_segment();
        if self.panels.tree.drag.is_some() {
            self.drag_tree_item(x, y);
        }
        if self.git.commit.drag.is_some() {
            self.drag_commit_item(x, y);
        }
        if self.tabs.drag.is_some() {
            self.drag_tab((x, y));
        }
        self.drag_terminal_tab(self.terminal.strip.along((x, y)));

        // 终端链接先于悬停更新：悬停目标按鼠标下的链接决定。
        if self.terminal.pointed.is_some() || self.terminal_group_focused_at(x, y) {
            self.update_terminal_link();
        }
        let hover = self.hover_here(x, y);
        self.set_hover(hover);
        self.update_text_link();
        self.update_cursor_icon();

        self.end_stale_text_drag();
        if (x, y) != (old_x, old_y) {
            self.hover_canvas();
        }
        match self.pointer.drag {
            Drag::PageCanvas => self.canvas_drag(),
            Drag::SearchDialog { grab } => self.move_search_dialog(x, y, grab),
            Drag::SearchDialogEdge { edge, from, rect } => {
                self.resize_search_dialog((x, y), edge, (from, rect));
            }
            Drag::Picture { at } => self.drag_picture(x, y, at),
            Drag::TerminalSelect | Drag::TerminalMouse(_) => self.terminal_mouse_drag(x, y),
            Drag::None if self.terminal_group_focused_at(x, y) => self.terminal_mouse_hover(x, y),
            Drag::Select { by_word, origin } => self.drag_select(x, y, by_word, origin),
            Drag::SelectSwitch {
                origin,
                units,
                columns,
            } => self.drag_select_switch(x, y, (origin, units), columns),
            Drag::SelectLine { line } => self.drag_select_line(x, y, line),
            Drag::Columns { anchor } => self.drag_columns(x, y, anchor),
            Drag::ColumnClick { origin, anchor } => {
                let slop = self.repeat_slop();
                if (x - origin.0).abs() >= slop || (y - origin.1).abs() >= slop {
                    self.pointer.drag = Drag::Columns { anchor };
                    self.drag_columns(x, y, anchor);
                }
            }
            Drag::AddSelect { unit, origin } => {
                self.drag_add_selection(x, y, unit, origin);
            }
            Drag::MoveText { press, at, .. } => self.drag_text(x, y, press, at),
            Drag::DiffSelect { unit, origin, add } => {
                self.drag_diff_select(x, y, unit, origin, add);
            }
            Drag::DiffColumns { anchor } => self.drag_diff_columns(x, y, anchor),
            Drag::DiffColumnClick { origin, anchor } => {
                let slop = self.repeat_slop();
                if (x - origin.0).abs() >= slop || (y - origin.1).abs() >= slop {
                    self.pointer.drag = Drag::DiffColumns { anchor };
                    self.drag_diff_columns(x, y, anchor);
                }
            }
            Drag::DiffSelectRead { side, unit, origin } => {
                self.drag_diff_select_read(x, y, side, unit, origin);
            }
            Drag::MergeSelectSide { side, unit, origin } => {
                self.drag_merge_side(side, unit, origin, x, y);
            }
            Drag::Splitter {
                start_x,
                start_width,
            } => {
                // 宽度拖到最小宽度的一半以下时收起侧栏，拖回该阈值以上时重新打开。
                // 收起时宽度恢复为拖动前的值，之后用 `⌘B` 打开时仍为拖动前的宽度。
                let width = start_width + x - start_x;
                let min = self.min_panel_width();
                if width < min / 2.0 {
                    if self.panels.sidebar.visible {
                        self.panels.sidebar.width = start_width;
                        self.set_sidebar(false);
                        if self.focus_in_sidebar() {
                            self.set_focus(Focus::Editor);
                        }
                    }
                    return;
                }
                let max = (self.layout.window.w - 320.0).max(min);
                self.panels.sidebar.width = width.clamp(min, max);
                if self.panels.sidebar.visible {
                    self.relayout();
                    self.request_redraw();
                } else {
                    self.set_sidebar(true);
                }
            }
            Drag::MavenDivider {
                start_x,
                start_width,
            } => {
                // 分隔条在工具窗口左侧：向左拖变宽，向右拖变窄（Forge 右侧栏的
                // startWidth + startX - clientX）。
                let (least, most) = self.maven_width_bounds();
                let width = (start_width + start_x - x).clamp(least, most);
                if (self.maven.width - width).abs() > 0.01 {
                    self.maven.width = width;
                    self.relayout();
                    self.request_redraw();
                }
            }
            Drag::OutlineDivider { start, size } => self.drag_outline_divider(start, size, y),
            Drag::SectionDivider { index, start, size } => {
                self.drag_section_divider(index, (start, size), y);
            }
            Drag::CommitDrawerDivider {
                drawer,
                start,
                size,
            } => self.drag_commit_drawer(drawer, start, size, y),
            Drag::AuxTab { tab, from, moving } => {
                // 拖出一小段距离后才算拖动，点击标签不受影响。
                let far = (x - from.0).abs().max((y - from.1).abs()) > 4.0;
                if !moving && far {
                    self.pointer.drag = Drag::AuxTab {
                        tab,
                        from,
                        moving: true,
                    };
                }
                self.request_redraw();
            }
            Drag::GitPanelDivider { start, size } => self.drag_git_panel(size - (y - start)),
            Drag::DebugSplitter(index) => self.drag_debug_splitter(index, x, y),
            Drag::TerminalDivider { dock, start, size } => {
                // 向上（面板在右侧时向左）拖动使面板变大；按排版允许的范围限制后再记录，
                // 使记录的尺寸等于绘制的尺寸。拖过编辑区最小尺寸的一半时吸附为最大化，往回拖
                // 又松开吸附，从最大的平常尺寸继续拖。
                let right = self.dock_right(dock);
                let wanted = if right {
                    size - (x - start)
                } else {
                    size - (y - start)
                };
                let keep = if right {
                    crate::app::terminal::EDITOR_MIN_WIDTH
                } else {
                    crate::app::terminal::EDITOR_MIN
                };
                // 按平常的大小量一次，量的时候不算正在进行的吸附过渡。
                let state = self.terminal.dock_mut(dock);
                let was = state.maximized;
                let grow = state.grow.take();
                state.maximized = false;
                if right {
                    self.terminal.width = wanted;
                } else {
                    self.terminal.height = wanted.max(crate::app::terminal::MIN_HEIGHT);
                }
                self.relayout();
                let drawn = if right {
                    self.terminal_dock_card(dock).w
                } else {
                    self.terminal_dock_card(dock).h
                };
                if right {
                    self.terminal.width = drawn;
                } else {
                    self.terminal.height = drawn;
                }
                // 吸附、松开吸附时和 ⌘⇧↩ 一样过渡；状态不变时继续原来的过渡。
                let snap = drawn > 0.0 && wanted - drawn > keep / 2.0;
                let state = self.terminal.dock_mut(dock);
                state.maximized = was;
                state.grow = grow;
                if snap && !was {
                    self.focus_maximized_dock(dock);
                }
                self.set_terminal_maximized(dock, snap);
                self.relayout();
                self.request_redraw();
            }
            Drag::PluginPanelDivider { start, size } => self.drag_plugin_panel(size - (x - start)),
            Drag::MarkdownTocDivider { start, size } => {
                self.drag_markdown_toc(size + (x - start));
            }
            Drag::PaneDivider { index } => self.drag_pane_divider(index, (x, y)),
            Drag::TerminalSplit { index } => self.drag_terminal_split(index, (x, y)),
            Drag::TerminalGroupSplit { index } => self.drag_terminal_group_split(index, (x, y)),
            Drag::TerminalListEdge { group, start, size } => {
                self.drag_terminal_list_edge(group, (start, size), x);
            }
            Drag::SplitDivider { start, first } => {
                // 比例按分栏前编辑区的总宽度（上下分栏为总高度）计算，排版时再限制在两边的最小
                // 尺寸之间。
                let (l, vertical) = (&self.layout, self.split_position().vertical());
                let (total, at) = if vertical {
                    (l.editor.h + l.split.h + 1.0, y)
                } else {
                    (l.editor.w + l.split.w + 1.0, x)
                };
                if total > 0.0 {
                    let first = first + (at - start);
                    self.preview.split_share = Some((first / total).clamp(0.0, 1.0));
                    self.relayout();
                    self.request_redraw();
                }
            }
            Drag::LogColumn {
                start_x,
                start_width,
            } => self.drag_log_author_edge(x, (start_x, start_width)),
            Drag::LogRefsColumn {
                start_x,
                start_width,
            } => self.drag_log_refs_edge(x, (start_x, start_width)),
            Drag::LogDivider {
                start_x,
                start_width,
            } => {
                // 向左拖动使详情变宽；按排版允许的范围限制后再保存，使保存的宽度等于绘制的宽度。
                self.git.log.details_w = Some(start_width - (x - start_x));
                self.git.log.details_w = Some(self.log_parts().details.w);
                self.request_redraw();
            }
            Drag::DiffFiles {
                start_x,
                start_width,
            } => self.drag_log_files_edge(x, (start_x, start_width)),
            Drag::DiffSplit {
                start_x,
                start_left,
            } => self.drag_diff_split(x, start_x, start_left),
            Drag::LogBranches {
                start_x,
                start_width,
            } => {
                // 按排版允许的范围限制后再保存，使保存的宽度等于绘制的宽度。
                self.git.log.branches_w = Some(start_width + (x - start_x));
                let drawn = self.log_parts().branches_w;
                self.git.log.branches_w = (drawn > 0.0).then_some(drawn);
                self.request_redraw();
            }
            Drag::Scrollbar {
                bar: bar @ (Scrollbar::Tree | Scrollbar::TreeHorizontal),
                grab,
            } => {
                let tree = self.layout.tree;

                if bar == Scrollbar::TreeHorizontal {
                    let max = self.tree_max_scroll_x();

                    if let Some(thumb) = hscrollbar_thumb(
                        tree,
                        self.panels.tree.scroll_x,
                        self.panels.tree.content_w,
                    ) {
                        self.panels.tree.scroll_x =
                            scroll_for_thumb(tree.x, tree.w, thumb.w, x, grab, max);
                    }
                } else {
                    let rows = self.editor.workspace.as_ref().map_or(0, |w| w.rows().len());
                    let content = (rows as f32 + 1.0) * TREE_ROW;

                    if let Some(thumb) = scrollbar_thumb(tree, self.panels.tree.scroll, content) {
                        self.panels.tree.scroll = scroll_for_thumb(
                            tree.y,
                            tree.h,
                            thumb.h,
                            y,
                            grab,
                            tree_max_scroll(tree, rows),
                        );
                    }
                }

                self.request_redraw();
            }
            Drag::Scrollbar {
                bar: bar @ (Scrollbar::Picker | Scrollbar::SearchResults),
                grab,
            } => self.drag_list_scrollbar(bar, y, grab),
            Drag::Scrollbar {
                bar: Scrollbar::SearchPreview,
                grab,
            } => self.drag_search_preview_scrollbar(x, grab),
            Drag::Scrollbar {
                bar: Scrollbar::Panel,
                grab,
            } => {
                let results = self.panel_parts().results;
                let content = (self.panels.global.rows().len() as f32 + 1.0) * TREE_ROW;
                if let Some(thumb) = scrollbar_thumb(results, 0.0, content) {
                    self.panels.global.scroll = scroll_for_thumb(
                        results.y,
                        results.h,
                        thumb.h,
                        y,
                        grab,
                        self.results_max_scroll(),
                    );
                }
                self.request_redraw();
            }
            Drag::Scrollbar {
                bar: Scrollbar::Commit,
                grab,
            } => {
                let list = self.commit_parts().list;
                let max = self.commit_max_scroll();
                if self.commit_shown()
                    && let Some(thumb) = scrollbar_thumb(list, 0.0, max + list.h)
                {
                    self.git.commit.scroll =
                        scroll_for_thumb(list.y, list.h, thumb.h, y, grab, max);
                }
                self.request_redraw();
            }
            Drag::Scrollbar {
                bar: Scrollbar::LogBranches,
                grab,
            } => {
                let list = self.log_parts().branches;
                let max = self.git.log.branches_max;
                if let Some(thumb) = scrollbar_thumb(list, 0.0, max + list.h) {
                    self.git.log.branches_scroll =
                        scroll_for_thumb(list.y, list.h, thumb.h, y, grab, max);
                }
                self.request_redraw();
            }
            Drag::Scrollbar {
                bar: Scrollbar::GitPanel,
                grab,
            } => {
                let list = self.log_parts().list;
                let (_, content) = self.panel_log_extent();
                if let Some(thumb) = scrollbar_thumb(list, 0.0, content) {
                    let max = content - list.h;
                    let px = scroll_for_thumb(list.y, list.h, thumb.h, y, grab, max);
                    self.scroll_panel_log_to(px);
                }
                self.request_redraw();
            }
            Drag::Scrollbar {
                bar: Scrollbar::CommitHistory,
                grab,
            } => {
                let max = self.history_max_scroll();
                if let Some(rows) = self.history_rows_area()
                    && let Some(thumb) = scrollbar_thumb(rows, 0.0, max + rows.h)
                {
                    let scroll = scroll_for_thumb(rows.y, rows.h, thumb.h, y, grab, max);
                    self.set_pane_scroll(ScrollTarget::CommitHistory, scroll);
                }
                self.request_redraw();
            }
            Drag::Scrollbar {
                bar: Scrollbar::Outline,
                grab,
            } => {
                let list = self.outline_list();
                let max = self.outline_max_scroll();
                if let Some(thumb) = scrollbar_thumb(list, 0.0, max + list.h) {
                    self.panels.outline.scroll =
                        scroll_for_thumb(list.y, list.h, thumb.h, y, grab, max);
                }
                self.request_redraw();
            }
            Drag::Scrollbar {
                bar: Scrollbar::Terminal,
                grab,
            } => self.drag_terminal_scrollbar(y, grab),
            Drag::Scrollbar {
                bar: bar @ Scrollbar::Page(_),
                grab,
            } => self.drag_page_bar(bar, y, grab),
            Drag::Scrollbar {
                bar: Scrollbar::Markdown,
                grab,
            } => {
                let area = self.preview.markdown.area;
                let content = self.preview.markdown.height;
                if let Some(thumb) = scrollbar_thumb(area, 0.0, content) {
                    let max = content - area.h;
                    let to = scroll_for_thumb(area.y, area.h, thumb.h, y, grab, max);
                    self.scroll_markdown_to(to);
                }
            }
            Drag::Scrollbar {
                bar: Scrollbar::MarkdownTable,
                grab,
            } => self.drag_markdown_table_scrollbar(x, grab),
            Drag::Scrollbar {
                bar: Scrollbar::MarkdownToc,
                grab,
            } => self.drag_toc_scrollbar(y, grab),
            Drag::Scrollbar {
                bar: bar @ (Scrollbar::Table | Scrollbar::TableHorizontal),
                grab,
            } => self.drag_table_scrollbar(bar == Scrollbar::TableHorizontal, (x, y), grab),
            Drag::Scrollbar {
                bar: Scrollbar::PdfStrip,
                grab,
            } => {
                let (strip, content) = (self.preview.pdf.strip, self.preview.pdf.strip_height);
                if let Some(thumb) = scrollbar_thumb(strip, 0.0, content) {
                    let max = (content - strip.h).max(0.0);
                    self.preview.pdf.strip_scroll =
                        scroll_for_thumb(strip.y, strip.h, thumb.h, y, grab, max);
                    self.request_redraw();
                }
            }
            Drag::Scrollbar {
                bar: Scrollbar::Pdf,
                grab,
            } => {
                let area = self.preview.pdf.area;
                if let Some(thumb) = scrollbar_thumb(area, 0.0, self.preview.pdf.height) {
                    let max = self.preview.pdf.max_scroll();
                    self.preview.pdf.scroll =
                        scroll_for_thumb(area.y, area.h, thumb.h, y, grab, max);
                    self.request_redraw();
                }
            }
            Drag::Scrollbar {
                bar: Scrollbar::Editor,
                grab,
            } => {
                let track = self.scroll_track();
                let max = self.max_scroll_line();

                if let Some(thumb) = scrollbar_thumb(track, 0.0, self.content_height())
                    && let Some(doc) = self.editor.active_mut()
                {
                    let at = scroll_for_thumb(track.y, track.h, thumb.h, y, grab, 1.0);
                    set_scroll_line(doc, f64::from(at) * max);
                }

                self.request_redraw();
            }
            Drag::Scrollbar {
                bar: Scrollbar::EditorHorizontal,
                grab,
            } => {
                let track = self.text_hscroll_track();
                let content = self.text_content_w;
                if let Some(doc) = self.editor.active_mut()
                    && let Some(thumb) = hscrollbar_thumb(track, doc.scroll_x, content)
                {
                    let max = content - track.w;
                    doc.scroll_x = scroll_for_thumb(track.x, track.w, thumb.w, x, grab, max);
                }
                self.request_redraw();
            }
            Drag::Scrollbar {
                bar: bar @ (Scrollbar::DiffLeftHorizontal | Scrollbar::DiffRightHorizontal),
                grab,
            } => {
                let side = usize::from(bar == Scrollbar::DiffRightHorizontal);
                if let Some(bars) = self.diff_hscroll()
                    && let Some((track, thumb)) = bars.thumb(side, 0.0)
                    && let Some(doc) = self.editor.active_mut()
                {
                    doc.scroll_x = scroll_for_thumb(track.x, track.w, thumb.w, x, grab, bars.max);
                } else if let Some((track, scroll_x, max_x)) = self.merge_side_hscroll(side)
                    && let Some(thumb) = hscrollbar_thumb(track, scroll_x, track.w + max_x)
                    && let Some(panes) = self.git.merge.panes.as_mut()
                {
                    panes.scroll_x[side] =
                        scroll_for_thumb(track.x, track.w, thumb.w, x, grab, max_x);
                }
                self.request_redraw();
            }
            // 设置浮层打开时已在前面的分支处理，不会执行到此处。
            Drag::Scrollbar {
                bar: Scrollbar::Settings | Scrollbar::SettingsNav,
                ..
            } => {}
            Drag::Scrollbar {
                bar: Scrollbar::Debug(pane),
                grab,
            } => {
                let list = self.debug_parts().list(pane);
                let (max, content) = (self.debug_max_scroll(pane), self.debug_content(pane));
                if let Some(thumb) = scrollbar_thumb(list, 0.0, content) {
                    let scroll = scroll_for_thumb(list.y, list.h, thumb.h, y, grab, max);
                    self.set_debug_scroll(pane, scroll);
                }
                self.request_redraw();
            }
            // 问题面板尚未移植，这个滚动条不会出现。
            Drag::Scrollbar {
                bar: Scrollbar::Problems,
                ..
            } => {}
            Drag::Minimap { from, scroll } => self.drag_minimap(y, from, scroll),
            Drag::LogText => self.drag_log_text(x, y),
            Drag::Hex => self.drag_hex(x, y),
            Drag::MarkdownText => self.drag_markdown(x, y),
            Drag::MarkdownBlock => self.drag_markdown_block(x, y),
            Drag::ImageResize => self.drag_image_resize(x),
            Drag::PageSlider { doc, rect, high } => self.drag_page_slider(doc, rect, high, false),
            Drag::PageScrub { doc, rect } => self.scrub_page(doc, rect, x),
            Drag::PageText { doc, code } => {
                if (x, y) != (old_x, old_y) || self.pointer.drag_scrolled_at.is_some() {
                    self.drag_page_text(doc, code);
                }
            }
            Drag::TableCells => self.drag_table(x, y),
            Drag::Field => {
                if let Some(field) = self.focused_field() {
                    let pos = field.view.position_at_point(x, y);
                    field.set_caret(pos, true);
                }

                self.request_redraw();
            }
            // 设置卡片在上面设置浮层打开时的分支中拖动；浮层已关闭时不再处理。
            Drag::None | Drag::SettingsCard { .. } => {}
        }
    }

    /// 拖动结果列表 `bar`（选择面板或「在文件中查找」）的滑块，选中项不变。
    /// 更新指针下方的设置控件，以及其悬停提示和光标形状。
    pub(in crate::app) fn update_settings_pointer(&mut self, x: f32, y: f32) {
        if self.overlays.has_dialog() || self.modal_open() {
            return;
        }
        // 独立设置窗口中，指针在自绘的窗口按钮上时悬停于按钮，不指向下方的设置控件。
        if self.is_settings_window()
            && let Some(control) = self.window_control_at(x, y)
        {
            self.set_settings_pointer(None, Hover::WindowControl(control));
            self.set_settings_cursor(None);
            return;
        }
        let part = self.settings_part_at(x, y);
        let hover = match part {
            None => self
                .settings_scrollbar_at(x, y)
                .map_or(Hover::None, |(bar, _)| Hover::Scrollbar(bar)),
            _ => Hover::None,
        };
        self.set_settings_pointer(part, hover);
        self.set_settings_cursor(part);
    }

    fn set_settings_pointer(&mut self, part: Option<SettingsPart>, hover: Hover) {
        if part != self.settings.hover {
            self.settings.hover = part;
            self.request_redraw();
        }
        self.set_hover(hover);
    }

    fn drag_list_scrollbar(&mut self, bar: Scrollbar, y: f32, grab: f32) {
        let Some((list, _, content)) = self.list_extent(bar) else {
            return;
        };
        let Some(thumb) = scrollbar_thumb(list, 0.0, content) else {
            return;
        };
        let scroll = scroll_for_thumb(list.y, list.h, thumb.h, y, grab, content - list.h);
        match bar {
            // 位置浮窗只显示完整的行（见 `step_places`）。
            Scrollbar::Picker if self.overlays.picker.places().is_some() => {
                self.overlays.picker.scroll = (scroll / PICKER_ROW).round() * PICKER_ROW;
            }
            Scrollbar::Picker => self.overlays.picker.scroll = scroll,
            _ => self.search_dialog.scroll = scroll,
        }
        self.request_redraw();
    }

    /// 处理无修饰键的单击拖选：`⇧⌥` 按下时从按下处框选一列，松开时回到从按下处开始的普通选区。
    /// IDEA 方案中只按 `⌥` 也框选一列。
    ///
    /// `press` 是按下处的字符偏移和（行，显示列），`columns` 为当前是否处于列选择。
    fn drag_select_switch(
        &mut self,
        x: f32,
        y: f32,
        press: (usize, (usize, usize)),
        columns: bool,
    ) {
        let (origin, units) = press;
        let held = self.pointer.modifiers.alt_key()
            && (self.pointer.modifiers.shift_key() || Self::alt_drag_selects_columns());
        if held != columns {
            self.pointer.drag = Drag::SelectSwitch {
                origin,
                units,
                columns: held,
            };
            if let Some(doc) = self.editor.active_mut() {
                if held {
                    doc.record_cursors();
                } else {
                    // 去掉列选择产生的其余光标，只留下主选区。
                    doc.set_selections(vec![doc.selection], 0);
                }
            }
        }
        if held {
            self.drag_columns(x, y, units);
        } else {
            self.drag_select(x, y, false, (origin, origin));
        }
    }

    /// 修饰键变化时，无修饰键的单击拖选按新的修饰键状态在普通选区与列选择之间切换。
    pub(in crate::app) fn text_drag_modifiers_changed(&mut self) {
        if matches!(self.pointer.drag, Drag::SelectSwitch { .. }) {
            let (x, y) = self.pointer.mouse;
            self.on_mouse_move(x, y);
        }
    }

    /// 处理拖选：鼠标拖到编辑区上下边缘之外时自动滚动。
    ///
    /// `by_word` 为 `true` 时按词扩展选区；`origin` 为拖选起始范围的起点和终点（字符偏移）。
    fn drag_select(&mut self, x: f32, y: f32, by_word: bool, origin: (usize, usize)) {
        let t = self.layout.text;
        let scrolled = self.scroll_while_dragging(Some(x), y);

        if let Some(pos) = self.pos_at(
            x.clamp(t.x, t.right()),
            y.clamp(t.y, (t.bottom() - 1.0).max(t.y)),
        ) && let Some(doc) = self.editor.active_mut()
        {
            doc.selection = if !by_word {
                Selection::new(origin.0, pos)
            } else if pos < origin.0 {
                Selection::new(origin.1, movement::word_at(doc.text(), pos).0)
            } else {
                Selection::new(origin.0, movement::word_at(doc.text(), pos).1)
            };
        }

        // 只有拖出边缘并随之滚动时，才需要重新计算横向可滚动的范围
        // （需要测量所有可见行的宽度）。
        if scrolled {
            self.clamp_scroll();
        }
        self.reset_blink();
        self.request_redraw();
    }

    /// 拖选时鼠标位于编辑区边缘之外，按超出的距离滚动；返回鼠标是否在边缘之外。
    ///
    /// `x` 为 `None` 时只按上下边缘滚动（拖选整行）。
    ///
    /// 滚动量按经过的时间计算（速度见 [`drag_scroll_speed`]），而不按鼠标事件的次数，因此鼠标
    /// 停在边缘外不动时仍逐帧滚动（[`App::drag_autoscrolling`]），滚动速度也不受鼠标晃动快慢影响。
    pub(in crate::app) fn scroll_while_dragging(&mut self, x: Option<f32>, y: f32) -> bool {
        let t = self.layout.text;
        let right = self.text_hscroll_track().right();
        let rect = cpui_render::Rect::new(t.x, t.y, (right - t.x).max(0.0), t.h);
        self.scroll_outside_rect(rect, x, y)
    }

    /// 拖选时鼠标位于区域 `rect` 边缘之外，按超出的距离滚动；返回鼠标是否在边缘之外。
    ///
    /// `x` 为 `None` 时只按上下边缘滚动（例如拖选整行）。
    pub(in crate::app) fn scroll_outside_rect(
        &mut self,
        rect: cpui_render::Rect,
        x: Option<f32>,
        y: f32,
    ) -> bool {
        let outside = if y < rect.y {
            y - rect.y
        } else if y > rect.bottom() {
            y - rect.bottom()
        } else {
            0.0
        };
        let outside_x = x.map_or(0.0, |x| {
            if x < rect.x {
                x - rect.x
            } else if x > rect.right() {
                x - rect.right()
            } else {
                0.0
            }
        });
        if outside == 0.0 && outside_x == 0.0 {
            self.pointer.drag_scrolled_at = None;
            return false;
        }
        let now = Instant::now();
        // 刚拖出边缘时立即滚动一帧的量；距上次滚动的间隔（如主线程阻塞后）最多按 100 ms 计算。
        let elapsed = self
            .pointer
            .drag_scrolled_at
            .map_or(self.frame.frame_interval, |at| now - at)
            .min(std::time::Duration::from_millis(100));
        self.pointer.drag_scrolled_at = Some(now);
        let lh = self.fonts.line_height;
        let cell = self.metrics.cell;
        let seconds = elapsed.as_secs_f32();
        let max = self.max_scroll_line();
        if let Some(doc) = self.editor.active_mut() {
            if outside != 0.0 {
                let step = drag_scroll_speed(outside.abs() / lh) * seconds;
                let row = doc.scroll_line + f64::from(step.copysign(outside));
                set_scroll_line(doc, row.clamp(0.0, max));
            }
            if outside_x != 0.0 {
                let step = drag_scroll_speed(outside_x.abs() / cell) * cell * seconds;
                doc.scroll_x = (doc.scroll_x + step.copysign(outside_x)).max(0.0);
            }
        }
        true
    }

    /// 开始编辑区中的文本拖动 `drag`，记下当前文档及其版本号。
    pub(in crate::app) fn start_text_drag(&mut self, drag: Drag) {
        self.pointer.drag = drag;
        self.pointer.text_drag_doc = self.editor.active().map(|d| (d.id, d.revision));
    }

    /// 文本拖动开始后当前文档被编辑（任何途径：输入、Vim、重新载入、格式化）或换成了其他文档
    /// 时结束拖动：拖动记下的偏移已不对应现在的文本，继续使用会选中无关的一段。
    pub(in crate::app) fn end_stale_text_drag(&mut self) {
        let now = self.editor.active().map(|d| (d.id, d.revision));
        if !self.pointer.drag.on_text() || now.is_some() && now == self.pointer.text_drag_doc {
            return;
        }
        self.pointer.drag = Drag::None;
        self.pointer.drag_scrolled_at = None;
        self.update_cursor_icon();
    }

    /// 每帧绘制前调用：拖选停在编辑区边缘之外时，即使鼠标不动也按经过的时间滚动并扩展选区。
    pub(in crate::app) fn continue_drag_scroll(&mut self) {
        if self.drag_autoscrolling() {
            let (x, y) = self.pointer.mouse;
            self.on_mouse_move(x, y);
        }
    }

    /// 是否需要逐帧自动滚动：正在拖选、列选择或拖动文字，鼠标位于编辑区边缘之外，且该方向仍可
    /// 滚动；拖动预览中的块时见 [`App::markdown_drag_autoscrolling`]。
    pub(in crate::app) fn drag_autoscrolling(&self) -> bool {
        if matches!(self.pointer.drag, Drag::PageText { .. }) {
            return self.pointer.drag_scrolled_at.is_some();
        }
        if self.pointer.drag == Drag::MarkdownBlock {
            return self.markdown_drag_autoscrolling();
        }
        if self.diff_drag_autoscrolling() {
            return true;
        }
        if self.pointer.drag == Drag::TerminalSelect {
            let view = self.terminal_view();
            let y = self.pointer.mouse.1;
            let Some((position, limit)) = self.terminal.tab().map(|t| t.scroll_position()) else {
                return false;
            };
            return (y < view.y && position < limit) || (y >= view.bottom() && position > 0.0);
        }
        // 在选区上按下、还没有开始拖动文字时不滚动。
        let selecting = self.pointer.drag.on_text()
            && !matches!(self.pointer.drag, Drag::MoveText { moving: false, .. });
        let (t, (x, y)) = (self.layout.text, self.pointer.mouse);
        let Some(doc) = self.editor.active() else {
            return false;
        };
        // 拖选整行与横向位置无关。
        let sideways = !matches!(self.pointer.drag, Drag::SelectLine { .. });
        let track = self.text_hscroll_track();
        selecting
            && ((y < t.y && doc.scroll_line > 0.0)
                || (y > t.bottom() && doc.scroll_line < self.max_scroll_line())
                || (sideways && x < t.x && doc.scroll_x > 0.0)
                || (sideways && x > track.right() && doc.scroll_x < self.text_content_w - track.w))
    }

    /// 拖选整行：三击或点击行号栏之后，按光标所在行与按下的那一行重选整段行。
    fn drag_select_line(&mut self, x: f32, y: f32, anchor: usize) {
        let t = self.layout.text;
        let scrolled = self.scroll_while_dragging(None, y);

        if let Some(pos) = self.pos_at(x, y.clamp(t.y, (t.bottom() - 1.0).max(t.y)))
            && let Some(doc) = self.editor.active_mut()
        {
            let line = doc.text().pos_to_line_col(pos).0;
            let (first, last) = if line < anchor {
                (line, anchor)
            } else {
                (anchor, line)
            };
            let start = doc.text().line_start(first);
            let end = doc.text().line_span(last).end;
            doc.selection = Selection::new(start, end);
        }

        if scrolled {
            self.clamp_scroll();
        }
        self.reset_blink();
        self.request_redraw();
    }
}

/// 返回鼠标超出编辑区边缘 `lines` 行时的滚动速度（行/秒）。
///
/// 紧贴边缘时为 6 行/秒，每远一行增加 6 行/秒，上限 120 行/秒。取自调参：刚超出边缘时可以
/// 逐行查看内容，拖远后可以快速到达文档两端。
fn drag_scroll_speed(lines: f32) -> f32 {
    (6.0 + 6.0 * lines).min(120.0)
}

impl App {
    /// 返回拖选超出边缘 `lines` 行时这一帧滚动的行数；距上次滚动的间隔最多按 100 ms 计算。
    pub(in crate::app) fn drag_scroll_lines(&mut self, lines: f32) -> f32 {
        let now = Instant::now();
        let elapsed = self
            .pointer
            .drag_scrolled_at
            .map_or(self.frame.frame_interval, |at| now - at)
            .min(std::time::Duration::from_millis(100));
        self.pointer.drag_scrolled_at = Some(now);
        drag_scroll_speed(lines) * elapsed.as_secs_f32()
    }
}
