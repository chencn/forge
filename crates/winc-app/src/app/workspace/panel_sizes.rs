//! 侧栏、大纲、收缩栏、终端面板和插件面板的大小：拖动后记进状态文件，所有窗口和目录共用。

use winc_config::State;

use crate::app::{App, Drag};

impl App {
    /// 用状态文件里记下的大小，没有记录的保持原样。
    pub(crate) fn restore_panel_sizes(&mut self) {
        if let Some(width) = self.state.panel_width {
            self.panels.sidebar.width = width.max(winc_theme::MIN_PANEL_WIDTH);
        }
        let sizes = self.state.panel_sizes;
        let restore = |size: &mut f32, saved: f32| {
            if saved > 0.0 {
                *size = saved;
            }
        };
        restore(&mut self.panels.outline.height, sizes.outline);
        restore(&mut self.terminal.height, sizes.terminal_height);
        restore(&mut self.terminal.width, sizes.terminal_width);
        // 双击边缘会恢复默认宽度，0 同样沿用。
        self.terminal.list_width = sizes.terminal_list;
    }

    /// 状态换成 `state`，其中的大小改变时采用新的大小。正在拖动时不改，松开后先记下拖动的结果，
    /// 再采用其余的大小。
    pub(super) fn adopt_state(&mut self, state: State) {
        let resized = self.state.panel_width != state.panel_width
            || self.state.panel_sizes != state.panel_sizes
            || self.state.section_heights != state.section_heights
            || self.state.plugin_panel_width != state.plugin_panel_width
            || self.state.markdown_toc_width != state.markdown_toc_width;
        self.state = state;
        self.panels.sizes_due |= resized;
        if matches!(self.pointer.drag, Drag::None) {
            self.apply_due_panel_sizes();
        }
    }

    /// 采用状态文件中改变了而尚未采用的大小。
    pub(in crate::app) fn apply_due_panel_sizes(&mut self) {
        if std::mem::take(&mut self.panels.sizes_due) {
            self.restore_panel_sizes();
            self.forget_dragged_plugin_panel();
            self.preview.markdown.toc_drag_width = None;
            self.relayout();
        }
    }

    /// 把侧栏宽度记进状态文件。
    pub(in crate::app) fn remember_panel_width(&mut self) {
        let width = self.panels.sidebar.width.round();
        self.update_state(move |state| state.panel_width = Some(width));
    }

    /// 拖动结束：把拖动调整的大小记进状态文件。
    pub(in crate::app) fn remember_dragged_size(&mut self) {
        match self.pointer.drag {
            Drag::Splitter { .. } => self.remember_panel_width(),
            Drag::PluginPanelDivider { .. } => self.remember_plugin_panel_width(),
            Drag::MarkdownTocDivider { .. } => self.remember_markdown_toc_width(),
            Drag::SectionDivider { .. } => self.remember_section_heights(),
            Drag::OutlineDivider { .. } => {
                let height = self.panels.outline.height.round();
                self.update_state(move |state| state.panel_sizes.outline = height);
            }
            Drag::TerminalDivider { dock, .. } if self.dock_right(dock) => {
                let width = self.terminal.width.round();
                self.update_state(move |state| state.panel_sizes.terminal_width = width);
            }
            Drag::TerminalDivider { .. } => {
                let height = self.terminal.height.round();
                self.update_state(move |state| state.panel_sizes.terminal_height = height);
            }
            Drag::TerminalListEdge { .. } => self.remember_terminal_list_width(),
            _ => {}
        }
    }

    /// 把终端竖向列表的宽度记进状态文件，0 表示默认值。
    pub(in crate::app) fn remember_terminal_list_width(&mut self) {
        let width = self.terminal.list_width.round();
        self.update_state(move |state| state.panel_sizes.terminal_list = width);
    }
}
