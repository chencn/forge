//! 插件的停靠页面：作为辅助标签放在终端所在的停靠栏中，内容与交互同面板中的页面。
//!
//! 页面第一次显示时登记并启动插件进程，换到别的标签或收起停靠栏时保留，关掉标签或窗口关闭时
//! 告诉插件页面已关闭。停靠栏的位置、高度、最大化和拖动沿用终端的。

use winc_editor::DocumentId;

use super::pages::PluginPage;
use super::*;
use crate::app::terminal::{Dock, header_height};

/// 终端停靠栏中打开的页面和选中的页面。
#[derive(Debug, Default)]
pub(super) struct DockPages {
    /// 按打开顺序排列的页面，其中已关闭的在下一次打开页面时去掉。
    tabs: Vec<DocumentId>,
    /// 停靠栏选中的页面。
    shown: Option<DocumentId>,
}

impl App {
    /// 插件 `plugin` 的页面 `page` 是否声明放在终端停靠栏中。
    pub(super) fn code_page_in_dock(&self, plugin: &str, page: &str) -> bool {
        (self.contributions())
            .and_then(|all| all.code.get(plugin))
            .is_some_and(|code| code.pages.iter().any(|each| each.dock && each.id == page))
    }

    /// 终端停靠栏中打开着的页面，按打开顺序排列。
    pub(in crate::app) fn dock_page_tabs(&self) -> impl Iterator<Item = DocumentId> + '_ {
        (self.plugins.as_deref().into_iter()).flat_map(|plugins| {
            (plugins.dock.tabs.iter().copied()).filter(|&doc| plugins.pages.get(doc).is_some())
        })
    }

    /// 终端停靠栏选中的页面，停靠栏收起时仍然保留。
    pub(in crate::app) fn selected_dock_page(&self) -> Option<DocumentId> {
        self.plugins.as_ref()?.dock.shown
    }

    /// 终端停靠栏正在显示的页面，停靠栏收起或显示的是别的标签时为 `None`。
    pub(in crate::app) fn shown_dock_page(&self) -> Option<DocumentId> {
        let plugins = self.plugins.as_ref()?;
        let doc = plugins.dock.shown?;
        (plugins.pages.get(doc).is_some() && self.terminal.dock_visible(Dock::Primary))
            .then_some(doc)
    }

    /// 停靠页面占据的区域：停靠栏卡片中标签栏以下的部分。
    pub(crate) fn dock_page_area(&self) -> Rect {
        let card = self.terminal_dock_card(Dock::Primary);
        let top = card.y + header_height(card);
        Rect::new(card.x, top, card.w, (card.bottom() - top).max(0.0))
    }

    /// 窗口坐标 (`x`, `y`) 落在停靠栏正在显示的页面内时返回页面的标识。
    pub(super) fn dock_page_at(&self, x: f32, y: f32) -> Option<DocumentId> {
        let doc = self.shown_dock_page()?;
        self.dock_page_area().contains(x, y).then_some(doc)
    }

    /// 停靠页面 `doc` 的标签上的名字：清单中的页面标题。
    pub(crate) fn dock_page_title(&self, doc: DocumentId) -> &str {
        let Some(page) = self.plugin_page(doc) else {
            return "";
        };
        (self.contributions())
            .and_then(|all| all.code.get(&page.plugin))
            .and_then(|code| code.pages.iter().find(|each| each.id == page.page))
            .map_or("", |each| each.title.as_str())
    }

    /// 打开终端停靠栏并选中插件 `plugin` 的停靠页面 `page` 的标签，键盘焦点交给页面。页面第一次
    /// 显示时登记页面，进程已在运行时告诉进程页面已打开，没有运行时启动它。
    pub(super) fn show_plugin_dock_page(&mut self, plugin: &str, page: &str) {
        if !self.code_page_in_dock(plugin, page) {
            return;
        }
        let existing = (self.plugins.as_ref()).and_then(|p| p.pages.docked(plugin, page));
        let opened = existing.is_none();
        let doc = match existing {
            Some(doc) => doc,
            None => {
                let doc = self.editor.allocate_id();
                let Some(plugins) = self.plugins.as_mut() else {
                    return;
                };
                if plugins.pages.full() {
                    self.notify(
                        NoticeKind::Error,
                        t!("plugin-page-limit", count = code::MAX_PAGES),
                    );
                    return;
                }
                let mut new = PluginPage::docked_new(doc, plugin, page, true);
                (new.panel, new.dock) = (false, true);
                plugins.pages.push_docked(new);
                let pages = &plugins.pages;
                plugins.dock.tabs.retain(|&tab| pages.get(tab).is_some());
                plugins.dock.tabs.push(doc);
                doc
            }
        };
        self.show_aux_tab(crate::app::AuxTab::Page(doc));
        self.activate_page(plugin, doc, opened);
        self.code_interacted(plugin);
        self.request_redraw();
    }

    /// 选中停靠栏中的页面 `doc` 并打开停靠栏，键盘焦点交给页面。同一停靠栏里的大纲和结果标签由
    /// 调用方换下。
    pub(in crate::app) fn show_dock_tab(&mut self, doc: DocumentId) {
        self.reveal_aux_panel(Dock::Primary);
        self.select_dock_page(Some(doc));
        self.set_focus(Focus::DockPage);
        self.relayout();
        self.request_redraw();
    }

    /// 记下停靠栏选中的页面 `doc`，`None` 表示不选中页面。
    pub(in crate::app) fn select_dock_page(&mut self, doc: Option<DocumentId>) {
        if let Some(plugins) = self.plugins.as_mut() {
            plugins.dock.shown = doc;
        }
    }

    /// 停靠栏不再选中页面，页面的输入框和键盘焦点随之结束。
    pub(in crate::app) fn hide_dock_page(&mut self) {
        self.blur_dock_page();
        self.select_dock_page(None);
    }

    /// 结束停靠页面所属输入框的组字，键盘焦点在停靠页面上时交回编辑区。
    pub(in crate::app) fn blur_dock_page(&mut self) {
        self.blur_page_focus(Focus::DockPage, |page| page.dock, Focus::Editor);
    }

    /// 处理键盘焦点在停靠页面上时的按键 `event`，见 [`App::on_key_docked_page`]。
    pub(in crate::app) fn on_key_dock_page(&mut self, event: &winit::event::KeyEvent) {
        self.on_key_docked_page(self.shown_dock_page(), event);
    }

    /// 插件提供的页面变了：不再声明放在停靠栏中的页面关掉它的标签。
    pub(super) fn dock_pages_changed(&mut self) {
        let gone: Vec<DocumentId> = self
            .dock_page_tabs()
            .filter(|&doc| {
                self.plugin_page(doc)
                    .is_none_or(|page| !self.code_page_in_dock(&page.plugin, &page.page))
            })
            .collect();
        let focus = self.focus;
        let typing = self
            .plugins
            .as_ref()
            .and_then(|plugins| plugins.pages.typing);
        let on_page = focus == Focus::DockPage
            || focus == Focus::PageField && typing.is_some_and(|doc| gone.contains(&doc));
        let closed = !gone.is_empty();
        for doc in gone {
            self.close_aux_tab(crate::app::AuxTab::Page(doc));
        }
        // 面板换到相邻的标签时，不在被关闭页面上的焦点留在原处。原来的终端可能已被该标签遮住。
        if closed && !on_page && !focus.in_terminal() {
            self.set_focus(focus);
        }
    }
}
