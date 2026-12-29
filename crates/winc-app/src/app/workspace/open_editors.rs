//! 侧栏文件视图顶部的「已打开的编辑器」可折叠面板：同步显示当前打开的所有标签页，支持切换、
//! 关闭及右键菜单，默认隐藏以保持界面轻量。

use super::outline::OUTLINE_HEADER;
use super::*;

/// 列表底端与底部分隔线之间的留白（逻辑像素）。
const BOTTOM_PAD: f32 = 6.0;

/// 「已打开的编辑器」面板的界面状态。
#[derive(Default)]
pub(crate) struct OpenEditorsState {
    /// 是否在文件视图侧栏中显示该面板（通过文件树右上角「⋯」菜单切换，默认关闭）。
    pub visible: bool,
    /// 面板是否折叠（仅显示标题行）。
    pub collapsed: bool,
    /// 列表的纵向滚动偏移（逻辑像素）。
    pub scroll: f32,
}

/// 「已打开的编辑器」面板上的可点击目标。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenEditorTarget {
    /// 面板标题行（点击折叠/展开）。
    Header,
    /// 列表中的某一行（点击切换对应标签页）。
    Row(DocumentId),
    /// 行右侧的关闭按钮。
    Close(DocumentId),
}

impl App {
    /// 在文件树区域顶部划分出「已打开的编辑器」区域（标题行 + 列表）。
    pub(in crate::app) fn place_open_editors(&mut self) {
        let l = &mut self.layout;
        l.open_editors = Rect::default();
        if self.panels.sidebar.view != SidebarView::Files
            || l.tree.w <= 0.0
            || l.tree.h <= 0.0
            || !self.panels.open_editors.visible
        {
            return;
        }
        let header = OUTLINE_HEADER.min(l.tree.h);
        let body = if self.panels.open_editors.collapsed {
            0.0
        } else {
            let count = self.editor.tabs().len();
            let room = (l.tree.h - header - winc_theme::TREE_ROW * 3.0).max(0.0);
            let cap = (l.tree.h * 0.4).max(winc_theme::TREE_ROW * 3.0).min(room);
            let list = (count as f32 * winc_theme::TREE_ROW).min(cap);
            if list > 0.0 { list + BOTTOM_PAD } else { 0.0 }
        };
        let total = (header + body).min(l.tree.h);
        l.open_editors = Rect::new(l.tree.x, l.tree.y, l.tree.w, total);
        l.tree.y += total;
        l.tree.h -= total;
        self.panels.open_editors.scroll = self
            .panels
            .open_editors
            .scroll
            .clamp(0.0, self.open_editors_max_scroll());
    }

    /// 「已打开的编辑器」面板的标题行区域。
    pub(crate) fn open_editors_header(&self) -> Rect {
        let r = self.layout.open_editors;
        Rect::new(r.x, r.y, r.w, OUTLINE_HEADER.min(r.h))
    }

    /// 「已打开的编辑器」面板的列表区域。
    pub(crate) fn open_editors_list(&self) -> Rect {
        let r = self.layout.open_editors;
        let h = self.open_editors_header().h;
        Rect::new(r.x, r.y + h, r.w, (r.h - h - BOTTOM_PAD).max(0.0))
    }

    /// 「已打开的编辑器」列表的最大滚动量（逻辑像素）。
    pub(in crate::app) fn open_editors_max_scroll(&self) -> f32 {
        let content = self.editor.tabs().len() as f32 * winc_theme::TREE_ROW;
        (content - self.open_editors_list().h).max(0.0)
    }

    /// 通过「⋯」菜单切换「已打开的编辑器」面板的显示状态，并记入会话。
    pub(in crate::app) fn toggle_open_editors_visible(&mut self) {
        self.panels.open_editors.visible = !self.panels.open_editors.visible;
        if self.panels.open_editors.visible {
            self.panels.open_editors.collapsed = false;
        }
        self.relayout();
        self.remember_session();
        self.request_redraw();
    }

    /// 响应「已打开的编辑器」面板上的点击。
    pub(in crate::app) fn press_open_editors(&mut self, target: OpenEditorTarget) {
        match target {
            OpenEditorTarget::Header => {
                self.panels.open_editors.collapsed = !self.panels.open_editors.collapsed;
                self.relayout();
                self.request_redraw();
            }
            OpenEditorTarget::Row(id) => {
                if let Some(index) = self.tab_index(id) {
                    self.activate_tab(index);
                    self.set_focus(Focus::Editor);
                }
            }
            OpenEditorTarget::Close(id) => {
                if let Some(index) = self.tab_index(id) {
                    self.close_tab(index);
                }
            }
        }
    }
}
