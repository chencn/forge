//! 插件的侧栏页面：排在侧栏视图切换中 Winc 自带的视图之后，内容与交互同标签中的页面。
//!
//! 每个窗口每个侧栏页面一份，第一次显示时登记并启动插件进程，切换到别的视图时保留，窗口关闭时
//! 告诉插件页面已关闭。插件不再提供页面时去掉它，正在显示时侧栏回到文件树。

use winc_editor::DocumentId;
use winit::event::KeyEvent;
use winit::keyboard::{Key, NamedKey};

use super::code::PageIcon;
use super::interface::IconPixels;
use super::pages::{PageEvent, PageState, PluginPage};
use super::*;
use winc_layout::SidebarView;

/// 插件页面图标的边长（逻辑像素）。
const VIEW_ICON_EDGE: f32 = 14.0;

/// 页面标签使用文件名或插件页面图标。
pub(crate) enum PageTabIcon<'a> {
    /// 文件页面所示文件的名称。
    File(&'a str),
    /// 清单图标或缺省的包图标。
    Symbol(PageTabSymbol),
}

/// 非文件页面的标签图标，关闭标签时保留至淡出结束。
#[derive(Debug, Clone)]
pub(crate) struct PageTabSymbol(Option<PageIcon>);

/// 以 `center` 为中心绘制图标位图 `pixels`，长边为 [`VIEW_ICON_EDGE`]。
fn draw_icon_pixels(
    frame: &mut cpui_render::Frame<'_>,
    pixels: &winc_preview::image::Pixels,
    center: (f32, f32),
    clip: Rect,
) {
    let scale = VIEW_ICON_EDGE / pixels.width.max(pixels.height).max(1) as f32;
    let (w, h) = (pixels.width as f32 * scale, pixels.height as f32 * scale);
    let rect = Rect::new(center.0 - w / 2.0, center.1 - h / 2.0, w, h);
    frame.pixels_scaled(rect, pixels.width, pixels.height, &pixels.rgba, clip);
}

impl PageTabSymbol {
    /// 以图标 `icon` 绘制的标记。
    pub(super) fn of(icon: PageIcon) -> Self {
        Self(Some(icon))
    }
}

impl App {
    /// 插件声明的侧栏视图按贡献变化更新。
    fn contributed_views(&self) -> &[SidebarView] {
        self.plugins
            .as_ref()
            .map_or(&[], |p| p.pages.sidebar_views.as_slice())
    }

    /// 内置视图数量只取决于仓库状态。
    pub(in crate::app) fn sidebar_view_count(&self) -> usize {
        winc_layout::BASE_VIEWS.len()
            + usize::from(self.git.root.is_some())
            + self.contributed_views().len()
    }

    /// 按显示比例排布侧栏视图，提交视图淡出时仍参与排版。
    pub(crate) fn sidebar_tabs(&self) -> impl Iterator<Item = (Rect, SidebarView)> + Clone + '_ {
        let commit = self.view_tab_share(SidebarView::Commit);
        let views = winc_layout::BASE_VIEWS
            .into_iter()
            .map(|v| (v, 1.0))
            .chain(
                (self.git.root.is_some() || commit > 0.0).then_some((SidebarView::Commit, commit)),
            )
            .chain(self.contributed_views().iter().map(|&v| (v, 1.0)));
        winc_layout::view_tabs(self.layout.sidebar_button, self.layout.sidebar, views)
    }

    /// 指针所在的侧栏视图。
    pub(in crate::app) fn sidebar_tab_at(&self, x: f32, y: f32) -> Option<SidebarView> {
        self.sidebar_tabs()
            .find_map(|(rect, view)| rect.contains(x, y).then_some(view))
    }

    fn plugin_view_page(&self, id: u32) -> Option<(&str, &code::CodePage)> {
        let (plugin, page) = self.plugins.as_ref()?.pages.views.get(&id)?;
        Some((plugin, page))
    }

    /// 视图切换中序号为 `id` 的插件页面的悬停提示：页面标题和提示点的说明。
    pub(crate) fn plugin_view_title(&self, id: u32) -> String {
        self.plugin_view_page(id)
            .map(|(plugin, page)| self.badge_title(plugin, &page.id, &page.title))
            .unwrap_or_default()
    }

    /// 视图切换中序号为 `id` 的插件页面的图标上是否有提示点。
    pub(crate) fn plugin_view_badge(&self, id: u32) -> bool {
        self.plugin_view_page(id)
            .is_some_and(|(plugin, page)| self.code_badge(plugin, &page.id))
    }

    /// 在视图切换中以 `center` 为中心、颜色 `color` 绘制序号为 `id` 的插件页面的图标，裁剪到
    /// `clip`。没有图标或图标无法读取时绘制内置的层叠图标。
    pub(crate) fn draw_plugin_view_icon(
        &self,
        frame: &mut cpui_render::Frame<'_>,
        id: u32,
        center: (f32, f32),
        color: cpui_render::Color,
        clip: Rect,
    ) {
        let icon = self
            .plugin_view_page(id)
            .and_then(|(_, page)| page.icon.as_ref());
        if let Some(icon) = icon {
            self.draw_page_icon(frame, icon, center, color, clip);
        } else if let Some(line) = interface::builtin_icon("layers") {
            crate::icons::stroke(frame, line, center, color, clip);
        }
    }

    /// 在状态栏上以 `center` 为中心、颜色 `color` 绘制第 `at` 个面板页面的图标，裁剪到 `clip`。
    /// 没有图标或图标无法读取时绘制内置的面板图标。
    pub(crate) fn draw_panel_page_icon(
        &self,
        frame: &mut cpui_render::Frame<'_>,
        at: u16,
        center: (f32, f32),
        color: cpui_render::Color,
        clip: Rect,
    ) {
        let icon = (self.plugin_panel_pages().nth(usize::from(at)))
            .and_then(|(_, page)| page.icon.as_ref());
        match icon {
            Some(icon) => self.draw_page_icon(frame, icon, center, color, clip),
            None => crate::icons::panel(frame, center, true, color, clip),
        }
    }

    /// 文件页面按文件名绘制。其余页面使用清单图标，缺省时使用包图标。
    pub(crate) fn page_tab_icon<'a>(&'a self, doc: &'a winc_editor::Document) -> PageTabIcon<'a> {
        let page = self.plugin_page(doc.id);
        if let Some(file) = page.and_then(|page| page.file.as_deref()) {
            let name = file.file_name().and_then(|name| name.to_str());
            return PageTabIcon::File(name.or(doc.title.as_deref()).unwrap_or_default());
        }
        let icon = page.and_then(|page| {
            let code = self.contributions()?.code.get(&page.plugin)?;
            code.pages
                .iter()
                .find(|entry| entry.id == page.page)?
                .icon
                .clone()
        });
        PageTabIcon::Symbol(PageTabSymbol(icon))
    }

    /// 在标签图标位绘制清单图标或包图标。
    pub(crate) fn draw_page_tab_symbol(
        &self,
        frame: &mut cpui_render::Frame<'_>,
        symbol: &PageTabSymbol,
        center: (f32, f32),
        color: cpui_render::Color,
        clip: Rect,
    ) {
        if let Some(icon) = &symbol.0 {
            self.draw_page_icon(frame, icon, center, color, clip);
        } else {
            crate::icons::package(frame, center, color, clip);
        }
    }

    /// 同 [`App::draw_page_tab_symbol`]，但 SVG 图标立即栅格化。用于 macOS 只绘制一次的系统菜单图片，
    /// 图标不超过 16 KB。
    #[cfg(target_os = "macos")]
    pub(crate) fn draw_menu_symbol(
        &self,
        frame: &mut cpui_render::Frame<'_>,
        symbol: &PageTabSymbol,
        center: (f32, f32),
        color: cpui_render::Color,
        clip: Rect,
    ) {
        if let Some(PageIcon::Svg(svg)) = &symbol.0 {
            let edge = (VIEW_ICON_EDGE * frame.scale()).round().max(1.0) as u32;
            let pixels = svg.tinted_now(edge, color);
            draw_icon_pixels(frame, &pixels, center, clip);
        } else {
            self.draw_page_tab_symbol(frame, symbol, center, color, clip);
        }
    }

    /// 以 `center` 为中心、颜色 `color` 绘制图标 `icon`，裁剪到 `clip`。SVG 图标在后台栅格化
    /// 完成之前不绘制。
    pub(super) fn draw_page_icon(
        &self,
        frame: &mut cpui_render::Frame<'_>,
        icon: &PageIcon,
        center: (f32, f32),
        color: cpui_render::Color,
        clip: Rect,
    ) {
        match icon {
            PageIcon::Svg(svg) => {
                let edge = (VIEW_ICON_EDGE * frame.scale()).round().max(1.0) as u32;
                let IconPixels::Ready(pixels) = svg.coloured(self, edge, color) else {
                    return;
                };
                draw_icon_pixels(frame, &pixels, center, clip);
            }
            PageIcon::Line(line) => crate::icons::stroke(frame, *line, center, color, clip),
        }
    }

    /// 插件 `plugin` 的页面 `page` 是否为侧栏页面。
    pub(in crate::app) fn code_page_in_sidebar(&self, plugin: &str, page: &str) -> bool {
        (self.contributions())
            .and_then(|all| all.code.get(plugin))
            .is_some_and(|code| {
                code.pages
                    .iter()
                    .any(|each| each.sidebar && each.id == page)
            })
    }

    /// 显示插件 `plugin` 的侧栏页面 `page`，见 [`App::show_plugin_view`]。
    pub(in crate::app) fn show_plugin_page_view(&mut self, plugin: &str, page: &str) {
        let id = self
            .plugins
            .as_ref()
            .and_then(|plugins| plugins.pages.view_of(plugin, page));
        if let Some(id) = id {
            self.show_plugin_view(id);
        }
    }

    /// 查找或新建停靠在侧栏（`panel = false`）或面板（`panel = true`）中的页面，返回 `(doc, opened)`。
    pub(super) fn ensure_docked_page(
        &mut self,
        plugin: &str,
        page: &str,
        panel: bool,
    ) -> Option<(DocumentId, bool)> {
        let existing = (self.plugins.as_ref()).and_then(|p| p.pages.docked(plugin, page));
        if let Some(doc) = existing {
            return Some((doc, false));
        }
        let doc = self.editor.allocate_id();
        let plugins = self.plugins.as_mut()?;
        if plugins.pages.full() {
            self.notify(
                NoticeKind::Error,
                t!("plugin-page-limit", count = code::MAX_PAGES),
            );
            return None;
        }
        plugins
            .pages
            .push_docked(PluginPage::docked_new(doc, plugin, page, panel));
        Some((doc, true))
    }

    /// 结束匹配 `matches` 的页面输入框组字，或把 `home` 焦点交给 `next`。
    pub(super) fn blur_page_focus(
        &mut self,
        home: Focus,
        matches: impl FnOnce(&PluginPage) -> bool,
        next: Focus,
    ) {
        if self.focus == Focus::PageField
            && let Some(doc) = self.plugins.as_ref().and_then(|p| p.pages.typing)
            && self.plugin_page(doc).is_some_and(matches)
        {
            self.leave_page_field(doc);
            self.set_focus(next);
        } else if self.focus == home {
            self.set_focus(next);
        }
    }

    /// 结束停靠在侧栏或面板中的页面输入法组字与焦点。
    pub(super) fn blur_docked_page(&mut self, panel: bool) {
        let home = if panel {
            Focus::PanelPage
        } else {
            Focus::SidebarPage
        };
        let matches = |page: &PluginPage| if panel { page.panel } else { page.sidebar };
        self.blur_page_focus(home, matches, Focus::Editor);
    }

    /// 把侧栏切换到序号为 `id` 的插件页面并显示侧栏，键盘焦点交给页面。页面第一次显示时登记
    /// 页面，进程已在运行时告诉进程页面已打开，没有运行时启动它。
    pub(in crate::app) fn show_plugin_view(&mut self, id: u32) {
        let Some((plugin, page)) = self
            .plugin_view_page(id)
            .map(|(plugin, page)| (plugin.to_owned(), page.id.clone()))
        else {
            return;
        };
        let Some((doc, opened)) = self.ensure_docked_page(&plugin, &page, false) else {
            return;
        };
        self.set_sidebar_view(SidebarView::Plugin(id));
        if !self.panels.sidebar.visible {
            self.set_sidebar(true);
        }
        self.set_focus(Focus::SidebarPage);
        self.activate_page(&plugin, doc, opened);
        self.code_interacted(&plugin);
        self.request_redraw();
    }

    /// 侧栏中的页面是否显示：侧栏开着、正在展开或还没有完全收起。
    pub(super) fn sidebar_shows_pages(&self) -> bool {
        self.sidebar_open() || self.layout.sidebar.right() > 0.0
    }

    /// 侧栏正在显示的插件页面的标识，侧栏收起或显示的不是插件页面时为 `None`。
    pub(crate) fn shown_sidebar_page(&self) -> Option<DocumentId> {
        let SidebarView::Plugin(id) = self.panels.sidebar.view else {
            return None;
        };
        if !self.sidebar_shows_pages() {
            return None;
        }
        let pages = &self.plugins.as_ref()?.pages;
        let (plugin, page) = pages.views.get(&id)?;
        pages.docked(plugin, &page.id)
    }

    /// 侧栏页面占据的区域：侧栏中标题行以下的部分。
    pub(crate) fn sidebar_page_area(&self) -> Rect {
        let (sidebar, header) = (self.layout.sidebar, self.layout.sidebar_header);
        let h = (sidebar.bottom() - header.bottom()).max(0.0);
        Rect::new(sidebar.x, header.bottom(), sidebar.w, h)
    }

    /// 窗口坐标 (`x`, `y`) 落在侧栏正在显示的插件页面内时返回页面的标识。
    pub(in crate::app) fn sidebar_page_at(&self, x: f32, y: f32) -> Option<DocumentId> {
        let doc = self.shown_sidebar_page()?;
        self.sidebar_page_area().contains(x, y).then_some(doc)
    }

    /// 页面 `doc` 绘制的区域：侧栏页面为 [`App::sidebar_page_area`]，面板页面为
    /// [`App::panel_page_area`]，停靠页面为 [`App::dock_page_area`]，收缩栏页面为
    /// [`App::section_page_area`]，其余为编辑区。
    pub(in crate::app) fn page_area(&self, doc: DocumentId) -> Rect {
        let page = self.plugin_page(doc);
        if page.is_some_and(|page| page.sidebar) {
            self.sidebar_page_area()
        } else if page.is_some_and(|page| page.panel) {
            self.panel_page_area()
        } else if page.is_some_and(|page| page.dock) {
            self.dock_page_area()
        } else if page.is_some_and(|page| page.section) {
            self.section_page_area(doc)
        } else if self.preview_page() == Some(doc) {
            self.preview_page_area()
        } else {
            self.layout.editor
        }
    }

    /// 页面 `doc` 不在输入框中时的键盘焦点：侧栏页面为 [`Focus::SidebarPage`]，面板页面为
    /// [`Focus::PanelPage`]，停靠页面为 [`Focus::DockPage`]，收缩栏页面为
    /// [`Focus::SectionPage`]，其余为编辑区。
    pub(crate) fn page_home_focus(&self, doc: DocumentId) -> Focus {
        match self.plugin_page(doc) {
            Some(page) if page.sidebar => Focus::SidebarPage,
            Some(page) if page.panel => Focus::PanelPage,
            Some(page) if page.dock => Focus::DockPage,
            Some(page) if page.section => Focus::SectionPage(doc),
            _ => Focus::Editor,
        }
    }

    /// 键盘作用的插件页面：焦点在侧栏、面板或停靠页面或它的输入框上时为该页面，否则为当前标签
    /// 中的页面。都不是时为 `None`。
    pub(crate) fn keyboard_page(&self) -> Option<DocumentId> {
        if self.focus == Focus::PageField {
            let doc = self.plugins.as_ref()?.pages.typing?;
            let page = self.plugin_page(doc)?;
            return (matches!(page.state, PageState::Ready(_))
                && if page.sidebar {
                    self.sidebar_open() && self.shown_sidebar_page() == Some(doc)
                } else {
                    self.page_visible(doc)
                })
            .then_some(doc);
        }
        if self.focus == Focus::SidebarPage {
            return self.shown_sidebar_page();
        }
        if self.focus == Focus::PanelPage {
            return self.shown_panel_page();
        }
        if self.focus == Focus::DockPage {
            return self.shown_dock_page();
        }
        if let Focus::SectionPage(doc) = self.focus {
            return self.section_page_shown(doc).then_some(doc);
        }
        if self.preview_has_focus() {
            return self.preview_page();
        }
        (self.editor.active())
            .filter(|doc| page_input::is_page(doc))
            .map(|doc| doc.id)
    }

    /// 隐藏侧栏页面和收缩栏页面时结束所属输入框的组字和键盘焦点。
    pub(in crate::app) fn blur_sidebar_page(&mut self) {
        self.blur_docked_page(false);
        for doc in self.shown_docked_pages() {
            if self.plugin_page(doc).is_some_and(|page| page.section) {
                self.blur_section_page(doc, Focus::Editor);
            }
        }
    }

    /// 页面 `doc` 是否正在显示：它是当前标签，或是侧栏、收缩栏、面板、终端停靠栏正在显示的页面。
    pub(in crate::app) fn page_visible(&self, doc: DocumentId) -> bool {
        self.editor.active().is_some_and(|active| active.id == doc)
            || self.preview_page() == Some(doc)
            || self.shown_sidebar_page() == Some(doc)
            || self.shown_panel_page() == Some(doc)
            || self.shown_dock_page() == Some(doc)
            || self.section_page_shown(doc)
    }

    /// 处理键盘焦点在侧栏页面上时的按键 `event`，见 [`App::on_key_docked_page`]。
    pub(in crate::app) fn on_key_sidebar_page(&mut self, event: &KeyEvent) {
        self.on_key_docked_page(self.shown_sidebar_page(), event);
    }

    /// 处理键盘焦点在停靠页面 `doc` 上时的按键 `event`。页面不再显示时焦点回到编辑区。没有
    /// 焦点节点时 `Esc` 把焦点交回编辑区，其余按键同标签中的页面。
    pub(in crate::app) fn on_key_docked_page(&mut self, doc: Option<DocumentId>, event: &KeyEvent) {
        let Some(doc) = doc else {
            self.set_focus(Focus::Editor);
            return;
        };
        if self.command_held()
            && !self.pointer.modifiers.alt_key()
            && !self.pointer.modifiers.shift_key()
        {
            match self.key_base(event).as_str() {
                "c" => return self.page_text_action(doc, false),
                "a" => return self.page_text_action(doc, true),
                _ => {}
            }
        }
        let key = &event.logical_key;
        let unfocused = self
            .plugin_page(doc)
            .is_none_or(|page| page.focus.is_none() && page.view.selection.is_none());
        if unfocused && *key == Key::Named(NamedKey::Escape) {
            self.set_focus(Focus::Editor);
        } else {
            self.page_key_in(doc, key);
        }
        self.request_redraw();
    }

    /// 插件提供的页面变了：登记新的侧栏页面，去掉插件不再提供的侧栏页面。正在显示的页面被
    /// 去掉时侧栏回到文件树，键盘焦点在页面上时交给文件树。
    pub(in crate::app) fn sidebar_pages_changed(&mut self) {
        if self
            .plugins
            .as_ref()
            .and_then(|p| p.project.as_ref())
            .is_some_and(|p| !p.loaded)
        {
            return;
        }
        self.panel_pages_changed();
        self.dock_pages_changed();
        self.sections_changed();
        let mut gone = Vec::new();
        if let Some(plugins) = self.plugins.as_mut() {
            let pages = &mut plugins.pages;
            let old = std::mem::take(&mut pages.views);
            let mut previous: std::collections::HashMap<_, _> = old
                .into_iter()
                .map(|(id, (plugin, spec))| ((plugin, spec.id), id))
                .collect();
            pages.sidebar_views.clear();
            for (plugin, code) in &plugins.active.code {
                for spec in code.pages.iter().filter(|p| p.sidebar) {
                    let id = previous
                        .remove(&(plugin.clone(), spec.id.clone()))
                        .unwrap_or_else(|| {
                            let id = pages.next_view;
                            pages.next_view = id.wrapping_add(1);
                            id
                        });
                    pages.views.insert(id, (plugin.clone(), spec.clone()));
                    pages.sidebar_views.push(SidebarView::Plugin(id));
                }
            }
            let kept = |open: &PluginPage| pages.view_of(&open.plugin, &open.page).is_some();
            gone = (pages.iter())
                .filter(|open| open.sidebar && !kept(open))
                .map(|open| open.doc)
                .collect();
        }
        let typing = (self.plugins.as_ref()).and_then(|plugins| plugins.pages.typing);
        let lost_focus = self.focus == Focus::SidebarPage
            || (self.focus == Focus::PageField && typing.is_some_and(|doc| gone.contains(&doc)));
        for doc in gone {
            self.close_sidebar_page(doc);
        }
        let view = self.panels.sidebar.view;
        if matches!(view, SidebarView::Plugin(_)) && !self.contributed_views().contains(&view) {
            self.set_sidebar_view(SidebarView::Files);
            if lost_focus {
                self.set_focus(Focus::Tree);
            }
        }
    }

    /// 去掉侧栏页面 `doc`，并告诉插件页面已关闭。
    fn close_sidebar_page(&mut self, doc: DocumentId) {
        self.forget_plugin_page(doc);
    }

    /// 窗口关闭：去掉各侧栏、收缩栏、面板和停靠页面，并告诉插件页面已关闭。
    pub(in crate::app) fn close_sidebar_pages(&mut self) {
        let docs: Vec<DocumentId> = (self.plugins.as_ref())
            .map(|plugins| {
                let docked = plugins.pages.iter().filter(|page| page.docked());
                docked.map(|page| page.doc).collect()
            })
            .unwrap_or_default();
        for doc in docs {
            self.close_sidebar_page(doc);
        }
    }

    /// 重新启动侧栏页面 `doc` 所属的插件进程。
    pub(in crate::app) fn restart_sidebar_page(&mut self, doc: DocumentId) {
        let Some(page) = self.plugin_page(doc) else {
            return;
        };
        let (plugin, page) = (page.plugin.clone(), page.page.clone());
        self.page_tab_event(&plugin, &page, Some(doc), PageEvent::Restart);
    }
}
