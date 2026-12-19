//! 启动或新建窗口且无可恢复内容时打开的页面：开始页、未命名文件或终端。

use winc_config::StartupView;

use super::*;

impl App {
    /// 返回实际生效的启动页面（`editor.startupView`）：终端模块关闭时「终端」按开始页处理。
    pub(in crate::app) fn startup_view(&self) -> StartupView {
        match self.config.startup_view.unwrap_or_default() {
            StartupView::Terminal if !self.terminal_enabled() => StartupView::StartPage,
            view => view,
        }
    }

    /// 启动或新建窗口时没有目录和标签的，按 [`App::startup_view`] 代替开始页。
    ///
    /// 新建的未命名文件由之后打开的第一个文件或目录替换（见 [`App::startup_file_index`]）。终端
    /// 只记入 `opening`，窗口创建后首次空闲时打开（见 [`App::open_startup_terminal`]）。
    pub(crate) fn show_startup_view(&mut self) {
        let empty = self.editor.root().is_none() && self.editor.tab_count() == 0;
        if !empty {
            return;
        }
        match self.startup_view() {
            StartupView::StartPage => {}
            StartupView::NewFile => {
                self.new_file();
                self.startup_file = self.editor.active().map(|doc| doc.id);
            }
            StartupView::Terminal => self.opening.terminal = true,
        }
    }

    /// 处理点击程序坞图标：隐藏的窗口先按 [`App::show_startup_view`] 换上启动页面再显示，
    /// 已显示的窗口保持原样。独立的设置窗口没有启动页面。
    pub(in crate::app) fn reopen_window(&mut self) {
        if self.window.hidden && !self.is_settings_window() {
            self.show_startup_view();
        }
        self.show_window();
    }

    /// 打开 [`App::show_startup_view`] 记下的启动终端；其间打开了内容或随现场恢复了终端时不再
    /// 打开。
    pub(in crate::app) fn open_startup_terminal(&mut self) {
        if !std::mem::take(&mut self.opening.terminal) {
            return;
        }
        let terminals = self.terminal.all_tabs().next().is_some() || !self.terminal.want.is_empty();
        let empty = self.editor.root().is_none() && self.editor.tab_count() == 0;
        if empty && !terminals && !self.frame.bench.silent() {
            self.new_editor_terminal(None);
        }
    }

    /// 返回启动时新建的文件的序号；它不是唯一的标签、已固定、已关闭或已修改时为 `None`。
    pub(crate) fn startup_file_index(&self) -> Option<usize> {
        let [doc] = self.editor.tabs() else {
            return None;
        };
        (doc.id == self.startup_file? && !doc.is_pinned() && !doc.history.has_changes())
            .then_some(0)
    }

    /// 窗口是否什么都没开：没有目录，标签至多是启动时新建、未固定且未修改的那个文件。
    pub(crate) fn is_blank(&self) -> bool {
        let unused = self.editor.documents.is_empty() || self.startup_file_index().is_some();
        self.editor.root().is_none() && unused
    }
}
