//! 鼠标指针的样式：按指针下的目标和进行中的拖动决定。

use super::target::Target;
use super::*;
use crate::app::workspace::search_dialog::DialogPart;
use crate::layout::PanelButton;

impl App {
    /// 根据鼠标位置和拖动状态更新鼠标指针的样式；鼠标在其他窗格上时按那个窗格判断。
    pub(in crate::app) fn update_cursor_icon(&mut self) {
        self.in_hovered_pane(Self::place_cursor_icon);
    }

    fn place_cursor_icon(&mut self) {
        let (x, y) = self.pointer.mouse;
        // 提示框和菜单可叠加于设置与对话框之上，故先行判断，打开期间一律显示箭头。
        if self.modal_open() {
            self.set_cursor_icon(CursorIcon::Default);
            return;
        }
        if self.pointer.drag == Drag::PageCanvas {
            self.set_cursor_icon(CursorIcon::Default);
            return;
        }
        if matches!(self.pointer.drag, Drag::PageText { .. })
            || matches!(self.pointer.drag, Drag::Field) && self.focus == Focus::PageField
        {
            self.set_cursor_icon(CursorIcon::Text);
            return;
        }
        if matches!(self.pointer.drag, Drag::DiffSplit { .. }) {
            self.set_cursor_icon(CursorIcon::ColResize);
            return;
        }
        // 拖动选中的文字时显示箭头，按住复制键时显示复制样式。
        if matches!(self.pointer.drag, Drag::MoveText { moving: true, .. }) {
            let copy = self.drop_copies();
            self.set_cursor_icon(if copy {
                CursorIcon::Copy
            } else {
                CursorIcon::Default
            });
            return;
        }
        if self.overlays.project_icon_dialog.is_some() {
            let icon = if self.project_icon_dialog_hover(x, y) {
                CursorIcon::Pointer
            } else {
                CursorIcon::Default
            };
            self.set_cursor_icon(icon);
            return;
        }
        if let Some(picker) = &self.overlays.color_picker
            && picker
                .parts(self.layout.window.w, self.layout.window.h)
                .panel
                .contains(x, y)
        {
            self.set_cursor_icon(CursorIcon::Pointer);
            return;
        }
        if self.swatch_at(x, y).is_some() {
            self.set_cursor_icon(CursorIcon::Pointer);
            return;
        }
        if self.table_filter_open()
            && let Some(popover) = &self.preview.table_layout.filter_popover
            && popover.rect.contains(x, y)
        {
            let icon = if popover.search_rect.contains(x, y) {
                CursorIcon::Text
            } else if popover.sort_asc.contains(x, y)
                || popover.sort_desc.contains(x, y)
                || popover.toggle_all_rect.contains(x, y)
                || popover.reset_rect.contains(x, y)
                || popover.item_rects.iter().any(|(r, _)| r.contains(x, y))
            {
                CursorIcon::Pointer
            } else {
                CursorIcon::Default
            };
            self.set_cursor_icon(icon);
            return;
        }
        if self.preview.table_layout.clear_filters_btn.contains(x, y)
            || self.preview.table_layout.sheets_btn.contains(x, y)
            || self
                .preview
                .table_layout
                .header_filters
                .iter()
                .any(|(_, r)| r.contains(x, y))
        {
            self.set_cursor_icon(CursorIcon::Pointer);
            return;
        }
        if let Some(popover) = &self.git.log.refs_popover
            && popover.rect.contains(x, y)
            && !self.covered_by_overlay(x, y)
        {
            let on_hit = popover.hits.iter().any(|(r, _)| r.contains(x, y));
            self.set_cursor_icon(if on_hit {
                CursorIcon::Pointer
            } else {
                CursorIcon::Default
            });
            return;
        }
        if let Some(icon) = self.dialog_cursor_icon(x, y) {
            self.set_cursor_icon(icon);
            return;
        }
        // 位于全屏查看的图片上时，工具栏按钮处显示手形指针，其余位置显示表示可拖动的抓手指针。
        if let Some(view) = &self.preview.markdown.diagram
            && (self.diagram_takes_pointer(x, y) || view.grab.is_some())
        {
            let icon = if view.grab.is_some() {
                CursorIcon::Grabbing
            } else if view.hover.is_some() {
                CursorIcon::Pointer
            } else {
                CursorIcon::Grab
            };
            self.set_cursor_icon(icon);
            return;
        }
        if self.settings.open {
            if self.is_settings_window()
                && let Some(direction) = self.resize_edge_at(x, y)
            {
                self.set_cursor_icon(resize_cursor(direction));
                return;
            }
            self.update_settings_pointer(x, y);
            return;
        }

        // 语言提示卡片上：链接显示手形，文字显示文本光标，其余位置显示箭头。
        if let Some(icon) = self.lsp_tip_cursor(x, y) {
            self.set_cursor_icon(icon);
            return;
        }
        // 在文件中查找的对话框上：边缘显示改变大小的指针，输入框上显示文本光标，其余位置显示箭头。
        let edge = match self.pointer.drag {
            Drag::SearchDialogEdge { edge, .. } => Some(Some(DialogPart::Edge(edge.0, edge.1))),
            Drag::SearchDialog { .. } => Some(Some(DialogPart::Title)),
            _ => None,
        };
        let part = edge.unwrap_or_else(|| self.search_dialog_part_at(x, y));
        if part.is_none()
            && let Some(docked) = self.docked_part_at(x, y)
        {
            let icon = if docked == DialogPart::Query {
                CursorIcon::Text
            } else {
                CursorIcon::Default
            };
            self.set_cursor_icon(icon);
            return;
        }
        if let Some(part) = part {
            let icon = match part {
                DialogPart::Edge(0, _) => CursorIcon::NsResize,
                DialogPart::Edge(_, 0) => CursorIcon::EwResize,
                DialogPart::Edge(h, v) if h == v => CursorIcon::NwseResize,
                DialogPart::Edge(..) => CursorIcon::NeswResize,
                DialogPart::Query | DialogPart::Mask | DialogPart::Exclude => CursorIcon::Text,
                _ => CursorIcon::Default,
            };
            self.set_cursor_icon(icon);
            return;
        }

        // 源代码、差异、Markdown 预览和日志详情仅在最上层的目标为文字时显示文本光标；拖选差异、
        // 预览和日志详情期间保持显示。
        let target = self.target_at(x, y);
        let in_text = ((self.active_shows_text() && self.layout.text.contains(x, y)
            || self.over_diff_text(x, y))
            && x < self.layout.editor.right() - SCROLLBAR_HIT
            || self.over_merge_side_text(x, y))
            && matches!(
                target,
                Target::Editor | Target::InlineBlame(_) | Target::PluginNote(_)
            );
        // 日志详情中可选择的文字上（不含可点击的提交号和文件）显示文本光标。
        let in_field = self.field_at(x, y).is_some()
            || matches!(target, Target::PluginPage(at) if self.page_hit_is_field(at))
            || (self.plugins.is_some()
                && matches!(target, Target::None | Target::Editor | Target::Tree(_))
                && self.page_text_hovered())
            || matches!(
                self.pointer.drag,
                Drag::LogText
                    | Drag::MarkdownText
                    | Drag::DiffSelect { .. }
                    | Drag::DiffSelectRead { .. }
                    | Drag::MergeSelectSide { .. }
                    | Drag::DiffColumns { .. }
            )
            || matches!(target, Target::MarkdownText(None))
            || (matches!(target, Target::LogText) && self.log_text_at(x, y, false).is_some());

        let icon = if let Hover::ResizeEdge(direction) = self.pointer.hover {
            resize_cursor(direction)
        } else if matches!(self.pointer.drag, Drag::Scrollbar { .. }) {
            // 拖动滚动条期间鼠标经过文字和链接时保持箭头。
            CursorIcon::Default
        } else if matches!(
            self.pointer.drag,
            Drag::ImageResize | Drag::MarkdownTocDivider { .. }
        ) || matches!(
            self.pointer.hover,
            Hover::ImageHandle
                | Hover::MarkdownToc(crate::app::preview::markdown::TocTarget::Divider)
        ) {
            CursorIcon::ColResize
        } else if let Some(drag) = self.tree_dragging() {
            // 鼠标在文件树内但放置没有效果（目标在被拖项自身之内，或被拖项已在该目录中）时显示
            // 禁止图标；在文件树之外松开则不移动，显示普通箭头。
            if drag.target.is_none() && self.layout.tree.contains(x, y) {
                CursorIcon::NotAllowed
            } else {
                CursorIcon::Default
            }
        } else if let Some(drag) = self.commit_dragging() {
            if self.terminal_drop_group(x, y).is_some() {
                CursorIcon::Copy
            } else if drag.target.is_none() && self.commit_parts().list.contains(x, y) {
                CursorIcon::NotAllowed
            } else {
                CursorIcon::Default
            }
        } else if matches!(
            self.pointer.drag,
            Drag::OutlineDivider { .. }
                | Drag::SectionDivider { .. }
                | Drag::CommitDrawerDivider { .. }
        ) || matches!(
            self.pointer.hover,
            Hover::OutlineDivider | Hover::SectionDivider(_) | Hover::CommitDrawerDivider(_)
        ) {
            CursorIcon::RowResize
        } else if let Some(axis) = self.pane_divider_axis() {
            match axis {
                winc_editor::panes::Axis::Row => CursorIcon::ColResize,
                winc_editor::panes::Axis::Column => CursorIcon::RowResize,
            }
        } else if let Some(index) = self.active_terminal_group_split() {
            if self.terminal_group_split_column(index) {
                CursorIcon::RowResize
            } else {
                CursorIcon::ColResize
            }
        } else if self.active_terminal_list_edge().is_some() {
            CursorIcon::ColResize
        } else if let Some(index) = self.active_terminal_split() {
            if self
                .terminal_pane_dividers()
                .get(index)
                .is_some_and(|d| d.column)
            {
                CursorIcon::RowResize
            } else {
                CursorIcon::ColResize
            }
        } else if matches!(self.pointer.drag, Drag::DebugSplitter(_))
            || matches!(
                self.pointer.hover,
                Hover::Debug(crate::app::debug::DebugHit::Splitter(_))
            )
        {
            if self.debug_parts().wide {
                CursorIcon::ColResize
            } else {
                CursorIcon::RowResize
            }
        } else if matches!(self.pointer.drag, Drag::GitPanelDivider { .. })
            || self.pointer.hover == Hover::GitPanel(crate::app::git::panel::PanelHit::Divider)
        {
            CursorIcon::RowResize
        } else if let (Drag::TerminalDivider { dock, .. }, _) | (_, Hover::TerminalDivider(dock)) =
            (&self.pointer.drag, &self.pointer.hover)
        {
            if self.dock_right(*dock) {
                CursorIcon::ColResize
            } else {
                CursorIcon::RowResize
            }
        } else if matches!(self.pointer.drag, Drag::PluginPanelDivider { .. })
            || self.pointer.hover == Hover::PluginPanelDivider
        {
            CursorIcon::ColResize
        } else if self.split_divider_active() {
            if self.split_position().vertical() {
                CursorIcon::RowResize
            } else {
                CursorIcon::ColResize
            }
        } else if matches!(
            self.pointer.drag,
            Drag::Splitter { .. }
                | Drag::MavenDivider { .. }
                | Drag::LogDivider { .. }
                | Drag::LogBranches { .. }
                | Drag::DiffFiles { .. }
                | Drag::LogColumn { .. }
                | Drag::LogRefsColumn { .. }
        ) || matches!(
            self.pointer.hover,
            Hover::Splitter
                | Hover::MavenDivider
                | Hover::Log(crate::app::git::log::LogTarget::Divider)
                | Hover::Log(crate::app::git::log::LogTarget::BranchesEdge)
                | Hover::Log(crate::app::git::log::LogTarget::AuthorEdge)
                | Hover::Log(crate::app::git::log::LogTarget::RefsEdge)
                | Hover::Diff(crate::app::DiffTarget::FilesEdge | crate::app::DiffTarget::Split)
        ) {
            CursorIcon::ColResize
        } else if matches!(
            self.pointer.hover,
            Hover::Log(
                crate::app::git::log::LogTarget::Line(..)
                    | crate::app::git::log::LogTarget::RefBadge(..)
                    | crate::app::git::log::LogTarget::RefsMore(_)
                    | crate::app::git::log::LogTarget::CopyRef(_)
                    | crate::app::git::log::LogTarget::ToggleBranches
            ) | Hover::TerminalBlock(_)
                | Hover::Diff(
                    crate::app::DiffTarget::Sticky(..) | crate::app::DiffTarget::ImageZoom
                )
                | Hover::MarkdownLink(_)
                | Hover::MarkdownInsert(..)
                | Hover::MarkdownToc(
                    crate::app::preview::markdown::TocTarget::Heading(_)
                        | crate::app::preview::markdown::TocTarget::Pin
                )
        ) || matches!(target, Target::BlameOpen(_))
            || matches!(target, Target::InlineBlame(_)) && self.command_held()
            || matches!(target, Target::PluginNote(key) if self.plugin_note_clickable(key))
            || self.terminal.link.is_some()
            || self.pointer.link.is_some()
            || self.page_link_hovered()
            || matches!(target, Target::Panel(Hover::Panel(PanelButton::OpenFolder)))
        {
            // 提交图中的线可点击（沿线跳转）；终端中命令块的色带和吸顶的命令行同样可点击。
            CursorIcon::Pointer
        } else if matches!(self.pointer.drag, Drag::MarkdownBlock) {
            CursorIcon::Grabbing
        } else if self.markdown_handle_at(x, y).is_some() {
            CursorIcon::Grab
        } else if matches!(self.pointer.drag, Drag::Picture { .. }) {
            CursorIcon::Grabbing
        } else if self.picture_pannable() && matches!(target, Target::Picture) {
            // 图片超出预览区域时可以按住拖动。
            CursorIcon::Grab
        } else if in_text || in_field {
            CursorIcon::Text
        } else {
            CursorIcon::Default
        };

        self.set_cursor_icon(icon);
    }

    pub(super) fn set_cursor_icon(&mut self, icon: CursorIcon) {
        if icon != self.pointer.cursor_icon {
            self.pointer.cursor_icon = icon;

            if let Some(window) = &self.window.handle {
                window.set_cursor(icon);
            }
        }
    }
}
