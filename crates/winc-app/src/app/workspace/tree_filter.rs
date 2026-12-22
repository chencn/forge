//! 文件树的过滤框：文件树有焦点时按「查找」（Vim 模式下按 `f`）打开，按名称过滤文件树，
//! 并临时展开匹配项所在的目录。
//!
//! 过滤框中的文字为空时，焦点一离开就关掉；有文字时一直按它过滤，`Esc` 先清空、再关掉。

use winit::event::KeyEvent;
use winit::keyboard::{Key, NamedKey};

use super::*;
use winc_i18n::t;
use winc_layout::PANEL_FIELD;

/// 过滤时最多为多少个匹配项展开目录。取自调参：超过数百个时树已无法浏览，应继续输入缩小
/// 范围。
const MATCHES: usize = 500;

impl App {
    /// 打开文件树的过滤框并把焦点放进去，选中其中已有的文字；没有打开目录时不做任何事。
    pub(in crate::app) fn open_tree_filter(&mut self) {
        if self.editor.workspace.is_none() {
            return;
        }
        let field = self
            .panels
            .tree
            .filter
            .get_or_insert_with(TextField::default);
        field.select_all();
        self.set_focus(Focus::TreeFilter);
        self.relayout();
        self.request_redraw();
    }

    /// 关掉过滤框，文件树恢复原样；焦点在过滤框中时回到文件树，选中的行滚动到可见处。
    pub(in crate::app) fn close_tree_filter(&mut self) {
        if self.panels.tree.filter.take().is_none() {
            return;
        }
        self.panels.tree.motion = None;
        if let Some(ws) = &mut self.editor.workspace {
            ws.set_filter("");
        }
        if self.focus == Focus::TreeFilter {
            self.set_focus(Focus::Tree);
        }
        self.relayout();
        if let Some(index) = self.editor.workspace.as_ref().and_then(|ws| ws.selected) {
            self.scroll_tree_to(index, false);
        }
        self.request_redraw();
    }

    /// 过滤框中的文字变了：按它过滤文件树，选中第一个名字匹配的行。
    pub(in crate::app) fn tree_filter_changed(&mut self) {
        self.panels.tree.motion = None;
        let text = self.panels.tree.filter.as_ref().map_or("", |f| f.text());
        let Some(ws) = &mut self.editor.workspace else {
            return;
        };
        ws.set_filter(text);
        self.reveal_filtered();
        let Some(ws) = &mut self.editor.workspace else {
            return;
        };
        let filter = ws.filter();
        let first = (!filter.is_empty())
            .then(|| (ws.rows().iter()).position(|e| e.label().to_lowercase().contains(filter)))
            .flatten();
        if let Some(index) = first {
            ws.select(Some(index));
        }
        self.panels.tree.scroll = 0.0;
        if let Some(index) = first {
            self.scroll_tree_to(index, false);
        }
    }

    /// 过滤时在整个项目中查找匹配的文件和目录并展开它们的上级目录。查找的是快速打开的索引（不含
    /// 忽略的文件），索引尚未建好时在建好后再次调用。
    pub(in crate::app) fn reveal_filtered(&mut self) {
        let Some(filter) = self
            .editor
            .workspace
            .as_ref()
            .map(|ws| ws.filter().to_owned())
        else {
            return;
        };
        if filter.is_empty() {
            return;
        }
        // 后台索引就绪后显示的匹配项也会改变行号。
        self.panels.tree.motion = None;
        self.prepare_index();
        let files = self.overlays.picker.index.named(&filter, MATCHES);
        if files.len() == MATCHES {
            self.flash(t!("workspace-tree-filter-capped", count = MATCHES));
        }
        if let Some(ws) = &mut self.editor.workspace {
            ws.reveal_matches(&files);
        }
    }

    /// 过滤框中的按键：`↓`、`Enter` 回到文件树，`Esc` 先清空文字、再关掉过滤框；其余按输入框
    /// 处理。
    pub(in crate::app) fn on_key_tree_filter(&mut self, event: &KeyEvent, base: &str, cmd: bool) {
        let typed = self
            .panels
            .tree
            .filter
            .as_ref()
            .is_some_and(|f| !f.text().is_empty());
        match &event.logical_key {
            Key::Named(NamedKey::Escape) if typed => {
                self.edit_field(|f| {
                    f.set_text("");
                    true
                });
            }
            Key::Named(NamedKey::Escape) => self.close_tree_filter(),
            Key::Named(NamedKey::Enter | NamedKey::ArrowDown) => {
                self.set_focus(Focus::Tree);
                if let Some(ws) = &mut self.editor.workspace
                    && ws.selected.is_none()
                    && !ws.rows().is_empty()
                {
                    ws.select(Some(0));
                }
                self.settle_tree();
                self.request_redraw();
            }
            _ => self.on_key_field(event, base, cmd),
        }
    }

    /// 每次按键、按下鼠标之后收拾文件树的状态：焦点已离开文字为空的过滤框时关掉它；换了打开的
    /// 目录时按过滤框中的文字重新过滤；焦点已离开文件树时结束可视选择。
    pub(in crate::app) fn settle_tree(&mut self) {
        let text = self
            .panels
            .tree
            .filter
            .as_ref()
            .map(|f| f.text().to_owned());
        if text.as_deref() == Some("") && self.focus != Focus::TreeFilter {
            self.close_tree_filter();
        } else if let (Some(text), Some(ws)) = (text, &mut self.editor.workspace)
            && ws.filter() != text.to_lowercase()
        {
            ws.set_filter(&text);
            self.reveal_filtered();
        }
        if self.focus != Focus::Tree {
            self.end_tree_visual();
        }
    }

    /// 在文件树上方排出过滤框，文件树让出这一行；过滤框关着或不在文件视图时为空。
    ///
    /// 输入框与侧栏搜索面板的同高，左右与标题行的项目名、右端的按钮对齐。
    pub(in crate::app) fn place_tree_filter(&mut self) {
        let shown = self.panels.tree.filter.is_some()
            && self.panels.sidebar.view == winc_layout::SidebarView::Files;
        let l = &mut self.layout;
        l.tree_filter = Rect::default();
        if !shown || l.tree.h <= 0.0 {
            return;
        }
        let row = (PANEL_FIELD + SIDEBAR_GAP).min(l.tree.h);
        l.tree_filter = Rect::new(
            l.tree.x + 8.0,
            l.tree.y,
            (l.tree.w - 16.0).max(0.0),
            PANEL_FIELD,
        );
        l.tree.y += row;
        l.tree.h -= row;
    }
}
