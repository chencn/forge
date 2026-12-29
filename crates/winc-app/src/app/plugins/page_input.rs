//! 插件页面的交互：按钮、链接、输入框和标签组的点击、滚轮滚动和重新启动，标签中和侧栏中的
//! 页面相同。

mod controls;
mod field;
pub(super) mod images;
mod item_tree;
pub(crate) use item_tree::PageItem;
mod scroll;
mod selection;
pub(crate) use selection::PageSelection;
mod tabs;
pub(super) mod timers;
pub(crate) use timers::AnimButton;

use std::sync::Arc;

use winc_editor::{DocumentId, Reading};
use winit::keyboard::{Key, NamedKey};

use super::pages::controls::Widget;
use super::pages::{PageAction, PageEvent, PageState, Reveal, text_mark};
use super::*;
use crate::app::input::keyboard::is_modifier;
use crate::plugin_page::page_pad;

/// 页面上命中范围的种类。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum HitKind {
    /// 按钮，点击时把标识发回插件。
    Button,
    /// 本地处理的批注工具及其视图。
    Ink(u64, super::code::views::Button),
    /// 不可点击的按钮，只显示悬停提示。
    Inert,
    /// 链接，显示手形光标。
    Link,
    /// 输入框，显示文本光标，按下即放置光标。
    Field(Option<winc_editor::panes::PaneId>),
    /// 可点击的容器，点击时把标识发回插件，范围内的控件优先。
    Region,
    /// 勾选框或切换按钮。
    Toggle,
    /// 下拉菜单。
    Dropdown,
    /// 选项序号和文字的散列。
    Option(u16, u64),
    /// 滑块未裁剪的轨道。
    Slider(Rect),
    /// 播放或暂停。
    Play,
    /// 切换重复播放。
    Repeat,
    /// 标签组中第几个子节点的标题，以及标题的标识，见 [`super::pages::title_mark`]。
    Tab(u16, u64),
    /// 可关闭标签右侧的内联关闭按钮：子节点序号和标题散列。
    TabClose(u16, u64),
    /// 树形列表的一行，值为所示的项在本帧各行中的序号。
    TreeRow(usize),
    /// Markdown 折叠块的标题，`id` 保存含开合标识的内部地址。
    Details(u64),
    /// 图片在本帧热点组中的序号。
    Image(usize),
    /// 有标识的图片热点。
    Hotspot,
    /// 本地播放按钮或进度条。
    Anim(AnimButton),
}

/// 页面上一个按钮、链接、输入框或标题在本帧的命中信息。
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PageHit {
    /// 所在页面的文档标识。
    pub doc: DocumentId,
    /// 绘制时的内容、显示状态和滚动位置。
    pub stamp: (u64, u64, u64, u32),
    /// 点击时发回插件的标识、输入框的标识或标签组的焦点键，点击网址链接时为空串。
    pub id: Arc<str>,
    /// 点击时的地址：网页和邮件地址打开，Markdown 中其余的地址发回插件。只有网址链接和
    /// Markdown 链接有。
    pub url: Option<Arc<str>>,
    /// 命中范围的种类。
    pub kind: HitKind,
    /// 悬停时的提示。
    pub tip: Option<Arc<str>>,
}

impl PageHit {
    /// 两次绘制的命中是否为同一个控件，不比较位置、内容版本和提示。按序号区分的种类带有内容的
    /// 散列，序号相同而内容不同时不算同一个。
    pub(in crate::app) fn same_control(&self, other: &Self) -> bool {
        self.doc == other.doc
            && self.id == other.id
            && self.kind == other.kind
            && self.url == other.url
    }
}

/// 按原始逻辑坐标保存的图片热点组。
#[derive(Debug, Clone)]
pub(crate) struct ImageHit {
    /// 图片未裁剪的显示区域。
    pub rect: Rect,
    /// 从逻辑尺寸到显示尺寸的缩放比例。
    pub scale: f32,
    /// 热点按声明顺序命中。
    pub spots: Arc<[super::pages::Hotspot]>,
}

impl App {
    /// 当前页面的命中版本，内容、显示状态或滚动位置变化后与旧命中范围的版本不同。
    pub(crate) fn page_hit_stamp(&self, doc: DocumentId) -> (u64, u64, u64, u32) {
        let Some(page) = self.plugin_page(doc) else {
            return (0, 0, 0, 0);
        };
        let revision = match &page.state {
            PageState::Ready(tree) => tree.revision,
            PageState::Starting => 0,
            PageState::Failed(_) => u64::MAX,
        };
        (
            revision,
            page.view.revision,
            page.view.geometry,
            page.scroll.to_bits(),
        )
    }

    /// 返回本帧第 `index` 个命中范围在指针处所指的控件。页面更新后尚未重绘时，按标识核对屏幕上
    /// 的控件，已去掉或禁用的控件不可点击，但仍挡住下面的容器。
    pub(in crate::app) fn page_hit_at(
        &self,
        index: usize,
        at: (f32, f32),
    ) -> Option<(Rect, PageHit)> {
        let (rect, mut hit) = self.drawn_page_hit(index, at)?;
        let current = self.page_hit_stamp(hit.doc);
        if hit.stamp != current {
            let page = self.plugin_page(hit.doc)?;
            if !matches!(page.state, PageState::Ready(_)) {
                return None;
            }
            if !page.still_clickable(&hit, hit.stamp.3 != current.3) {
                hit.kind = HitKind::Inert;
            }
        }
        Some((rect, hit))
    }

    /// 只在图片可见区域内按显示比例换算热点。
    fn drawn_page_hit(&self, index: usize, (x, y): (f32, f32)) -> Option<(Rect, PageHit)> {
        let (clip, hit) = self.hits.plugin_page.get(index)?;
        let HitKind::Image(i) = hit.kind else {
            return Some((*clip, hit.clone()));
        };
        if !clip.contains(x, y) {
            return None;
        }
        let image = self.hits.page_images.get(i)?;
        let scale = image.scale;
        image.spots.iter().find_map(|spot| {
            let rect = Rect::new(
                image.rect.x + spot.x as f32 * scale,
                image.rect.y + spot.y as f32 * scale,
                spot.w as f32 * scale,
                spot.h as f32 * scale,
            )
            .intersect(*clip);
            (rect.w > 0.0 && rect.h > 0.0 && rect.contains(x, y))
                .then(|| PageHit {
                    doc: hit.doc,
                    stamp: hit.stamp,
                    id: spot.id.clone().unwrap_or_else(|| hit.id.clone()),
                    url: None,
                    kind: if spot.id.is_some() {
                        HitKind::Hotspot
                    } else {
                        HitKind::Inert
                    },
                    tip: spot.tip.clone(),
                })
                .map(|hit| (rect, hit))
        })
    }
}

impl super::pages::PluginPage {
    /// 旧命中 `hit` 所指的控件是否仍显示在当前内容中并可以点击。树形列表的行和批注工具在执行时
    /// 核对，输入框与依赖屏幕几何坐标的控件在滚动后失效。
    fn still_clickable(&self, hit: &PageHit, scrolled: bool) -> bool {
        let id = &*hit.id;
        match hit.kind {
            HitKind::Link if let Some(url) = &hit.url => !scrolled && self.has_visible_url(url),
            HitKind::Button | HitKind::Region | HitKind::Link | HitKind::Hotspot => {
                self.accepts_action(&PageEvent::Click(id.to_owned()))
            }
            HitKind::Option(at, mark) => {
                self.action_of(id) == Some(PageAction::Control)
                    && matches!(
                        self.widget(id),
                        Some(Widget::Select { options, .. })
                            if options.get(usize::from(at)).map(|text| text_mark(text)) == Some(mark)
                    )
            }
            HitKind::Dropdown | HitKind::Slider(_) => {
                !scrolled && self.action_of(id) == Some(PageAction::Control)
            }
            HitKind::Toggle | HitKind::Play | HitKind::Repeat => {
                self.action_of(id) == Some(PageAction::Control)
            }
            HitKind::Tab(at, mark) | HitKind::TabClose(at, mark) => {
                self.tab_mark(id, at) == Some(mark)
            }
            HitKind::Anim(_) => self.action_of(id) == Some(PageAction::Anim),
            HitKind::Details(scope) => !scrolled && self.has_visible_scope(scope),
            HitKind::Ink(..) | HitKind::TreeRow(_) => true,
            HitKind::Field(_) | HitKind::Inert | HitKind::Image(_) => false,
        }
    }
}

/// 页面上接收放下的文件的输入框或容器在本帧的位置。
#[derive(Debug, Clone)]
pub(crate) struct PageDrop {
    /// 所在页面的文档标识。
    pub doc: DocumentId,
    /// 绘制时的内容、显示状态和滚动位置，与 [`PageHit::stamp`] 相同。
    pub stamp: (u64, u64, u64, u32),
    /// 放下文件时发回插件的标识。
    pub id: Arc<str>,
    /// 可见范围（窗口坐标，裁剪到页面区域）。
    pub rect: Rect,
}

/// 页面上一张比正文列宽、可以横向滚动的表格在本帧的位置。
#[derive(Debug, Clone, Copy)]
pub(crate) struct PageTable {
    /// 所在页面的文档标识。
    pub doc: DocumentId,
    /// 表格的显示范围（窗口坐标，裁剪到页面区域）。
    pub rect: Rect,
    /// 滚动位置在 [`super::pages::PageView::hscroll`] 中的键。
    pub key: (u64, u16),
    /// 最大的横向滚动距离（逻辑像素）。
    pub max: f32,
}

/// 文档 `doc` 是否为插件页面标签。
pub(crate) fn is_page(doc: &winc_editor::Document) -> bool {
    doc.reading == Some(Reading::Page)
}

impl App {
    /// 窗口坐标 (`x`, `y`) 落在当前插件页面的编辑区内时返回页面的文档标识。
    pub(in crate::app) fn page_at(&self, x: f32, y: f32) -> Option<DocumentId> {
        if let Some(tab) = self.preview_page()
            && self.preview_page_area().contains(x, y)
        {
            return Some(tab);
        }
        let doc = (self.editor.active()).filter(|doc| is_page(doc))?;
        self.layout.editor.contains(x, y).then_some(doc.id)
    }

    /// 返回页面 `doc` 当前所处的窗格及后台窗格标记；侧栏和面板中的页面两者均为 `None`。
    pub(crate) fn page_layout_target(
        &self,
        doc: DocumentId,
    ) -> (
        Option<winc_editor::panes::PaneId>,
        Option<winc_editor::panes::PaneId>,
    ) {
        let docked = self.plugin_page(doc).is_some_and(|p| p.sidebar || p.panel);
        let pane = (!docked).then_some(self.editor.panes.focused);
        let background = (!docked
            && (self.panes.drawing_background || self.showing_background_pane()))
        .then_some(self.editor.panes.focused);
        (pane, background)
    }

    /// 按滚动量 `dy`（逻辑像素，向下滚动为负）滚动页面 `doc` 的内容，限制在上次绘制得出的范围内。
    pub(in crate::app) fn scroll_page_by(&mut self, doc: DocumentId, dy: f32) {
        let (pane, background) = self.page_layout_target(doc);
        let max = self
            .preview
            .pages
            .max_scroll_for_pane(doc, pane, background);
        if let Some(page) = self.plugin_page_mut(doc) {
            page.view.scrolled = Some(std::time::Instant::now());
            page.scroll = (page.scroll - dy).clamp(0.0, max);
        }
    }

    /// 链接和可点击的控件显示手形指针，树形列表的行与文件树相同，不改变指针。
    pub(in crate::app) fn page_link_hovered(&self) -> bool {
        if self.document_hover() == Some(true) {
            return true;
        }
        let Hover::PluginPage(at) = self.pointer.hover else {
            return false;
        };
        self.page_hit_at(at, self.pointer.mouse)
            .is_some_and(|(_, hit)| {
                !matches!(
                    hit.kind,
                    HitKind::Field(_) | HitKind::Inert | HitKind::TreeRow(_)
                )
            })
    }

    /// 按横向滚动量 `dx`（逻辑像素，向右滚动为负）滚动页面 `doc` 中位于 (`x`, `y`) 的比正文列
    /// 宽的表格，返回该处是否有这样的表格。
    pub(in crate::app) fn scroll_page_table(
        &mut self,
        doc: DocumentId,
        (x, y): (f32, f32),
        dx: f32,
    ) -> bool {
        let found = (self.hits.page_tables.iter())
            .find(|bar| bar.doc == doc && bar.rect.contains(x, y))
            .copied();
        let Some(bar) = found else {
            return false;
        };
        if let Some(page) = self.plugin_page_mut(doc) {
            let at = page.view.hscroll.entry(bar.key).or_insert(0.0);
            let next = (*at - dx).clamp(0.0, bar.max);
            if next != *at {
                *at = next;
                page.view.geometry += 1;
            }
        }
        true
    }

    /// 返回指针所指控件或图片热点的范围和提示。
    pub(crate) fn page_tip(&self) -> Option<(Rect, Arc<str>)> {
        let Hover::PluginPage(at) = self.pointer.hover else {
            return None;
        };
        let (rect, hit) = self.page_hit_at(at, self.pointer.mouse)?;
        let tip = match hit.kind {
            HitKind::TreeRow(at) if hit.tip.is_none() => self.tree_row_tip(&hit, at),
            _ => hit.tip,
        };
        Some((rect, tip?))
    }

    /// 输入框、下拉菜单和拖动条在按下时立即处理。
    pub(in crate::app) fn page_press_immediate(&self, index: usize) -> bool {
        self.hits.plugin_page.get(index).is_some_and(|(_, hit)| {
            matches!(
                hit.kind,
                HitKind::Field(_)
                    | HitKind::Dropdown
                    | HitKind::Slider(_)
                    | HitKind::Anim(AnimButton::Scrub)
            )
        })
    }

    /// 本帧第 `index` 个页面命中范围是否为输入框。
    pub(in crate::app) fn page_hit_is_field(&self, index: usize) -> bool {
        (self.hits.plugin_page.get(index))
            .is_some_and(|(_, hit)| matches!(hit.kind, HitKind::Field(_)))
    }

    /// 点击了本帧第 `index` 个页面按钮、链接、输入框或标题：按钮标识和标识链接交给页面所属的
    /// 插件，网址链接用系统的默认应用打开，输入框获得焦点并按点击处放置光标，标题切换标签组。
    /// 点击按钮、链接和标题时键盘焦点离开输入框，不可点击的按钮不做什么。
    ///
    /// 所在的页面已不显示（上一帧之后切换了标签或侧栏视图）时忽略。进程已退出的侧栏页面上
    /// 只有重新启动按钮，点击时重新启动进程。
    pub(in crate::app) fn click_page_button(&mut self, index: usize) {
        let Some((rect, hit)) = self.page_hit_at(index, self.pointer.mouse) else {
            return;
        };
        let (doc, kind, id) = (hit.doc, hit.kind, hit.id.to_string());
        let action = match &hit.url {
            Some(url) if crate::system::openable_url(url) => PageAction::Open(url.to_string()),
            Some(url) => PageAction::ClickUrl(url.to_string()),
            None => PageAction::Click(id.clone()),
        };
        if !self.page_visible(doc) {
            return;
        }
        if matches!(
            self.plugin_page(doc).map(|page| &page.state),
            Some(PageState::Failed(_))
        ) {
            return self.restart_sidebar_page(doc);
        }
        self.page_interaction(Some(doc));
        match kind {
            HitKind::Ink(view, b) => {
                self.ink_button(doc, view, b, Some(rect));
                return;
            }
            HitKind::Field(background) => {
                let pane = background.or_else(|| self.page_layout_target(doc).0);
                let (revision, view, ..) = hit.stamp;
                let Some(paint) = self
                    .preview
                    .pages
                    .text_layout(doc, pane, background, revision, view)
                    .and_then(|layout| layout.wraps.get(&id))
                else {
                    self.request_redraw();
                    return;
                };
                let geometry = paint.geometry.as_ref().map(crate::field::FieldView::linked);
                self.focus_page_field(doc, id);
                // 尚未量取坐标时先显示内容，保留原光标位置。
                let Some(geometry) = geometry else {
                    self.request_redraw();
                    return;
                };
                let Some(input) = self.focused_page_field() else {
                    return;
                };
                input.field.view = geometry;
                let (x, y) = self.pointer.mouse;
                if !self.press_page_code(doc) {
                    self.click_field(x, y);
                }
                return;
            }
            HitKind::Inert => return,
            _ => {}
        }
        if let Some(page) = self.plugin_page_mut(doc) {
            page.view.selection = None;
        }
        self.leave_page_field(doc);
        self.set_focus(self.page_home_focus(doc));
        match kind {
            HitKind::Anim(button) => {
                if let Some(page) = self.plugin_page_mut(doc) {
                    page.focus = Some(id);
                }
                if button == AnimButton::Scrub {
                    self.pointer.drag = Drag::PageScrub { doc, rect };
                    self.scrub_page(doc, rect, self.pointer.mouse.0);
                } else {
                    self.animation_button(doc, button, 0.0);
                }
            }
            HitKind::Toggle
            | HitKind::Dropdown
            | HitKind::Option(..)
            | HitKind::Slider(_)
            | HitKind::Play
            | HitKind::Repeat => self.click_control(doc, &id, kind, rect),
            HitKind::Tab(at, _) => self.click_page_tab(doc, &id, at),
            HitKind::TabClose(at, _) => self.close_page_tab(doc, &id, at),
            HitKind::TreeRow(at) => {
                if let Some((item, _)) = self.hits.page_items.get(at).cloned() {
                    self.click_tree_item(doc, &id, &item);
                }
            }
            HitKind::Details(scope) => self.toggle_page_details(doc, scope, &id),
            _ => {
                if let Some(page) = self.plugin_page_mut(doc) {
                    page.focus = match kind {
                        HitKind::Button => Some(id),
                        HitKind::Link if hit.url.is_none() && page.action_of(&id).is_some() => {
                            Some(id)
                        }
                        _ => None,
                    };
                }
                self.run_page_action(doc, action);
            }
        }
        self.request_redraw();
    }

    /// 从内部地址读取十六进制标识，翻转对应折叠块的开合状态。
    fn toggle_page_details(&mut self, doc: DocumentId, scope: u64, id: &str) {
        let Some(id) = id
            .strip_prefix(winc_typeset::DETAILS)
            .and_then(|s| u64::from_str_radix(s, 16).ok())
        else {
            return;
        };
        if let Some(page) = self.plugin_page_mut(doc) {
            page.view.toggle(scope, id);
        }
        self.request_redraw();
    }

    /// 执行页面 `doc` 上节点的动作 `action`，输入框和标签组的动作另行处理。
    fn run_page_action(&mut self, doc: DocumentId, action: PageAction) {
        match action {
            PageAction::Click(id) => self.send_page_click(doc, id),
            PageAction::ClickUrl(url) => self.send_page_event(doc, PageEvent::ClickUrl(url)),
            PageAction::Open(url) => {
                if let Err(e) = crate::system::open_url(&url) {
                    self.notify(
                        NoticeKind::Error,
                        t!("preview-markdown-link-open-failed", error = e.to_string()),
                    );
                }
            }
            PageAction::Activate
            | PageAction::Control
            | PageAction::Field
            | PageAction::Tabs
            | PageAction::Tree
            | PageAction::Anim
            | PageAction::Canvas => {}
        }
    }

    /// 把页面 `doc` 上按钮 `id` 的点击交给页面所属的插件，输入框尚未发出的改动先发出。
    fn send_page_click(&mut self, doc: DocumentId, id: String) {
        self.send_page_event(doc, PageEvent::Click(id));
    }

    /// 把页面 `doc` 上的点击事件 `event` 交给页面所属的插件，输入框尚未发出的改动先发出。
    pub(super) fn send_page_event(&mut self, doc: DocumentId, event: PageEvent) {
        self.flush_page_inputs();
        let Some(page) = self.plugin_page(doc) else {
            return;
        };
        let (plugin, page) = (page.plugin.clone(), page.page.clone());
        self.page_tab_event(&plugin, &page, Some(doc), event);
    }

    /// 处理当前标签是插件页面时的按键 `key`，返回是否已处理。
    ///
    /// 当前标签不是页面时立即返回 `false`。焦点不在输入框中时页面不接收文字，带 `Ctrl`、`Alt`
    /// 或 `⌘` 的按键、单独的修饰键和其余按键都不做任何事，也不再交给编辑区。
    ///
    /// 上下键滚动两行，翻页键和空格滚动编辑区高度的九成，`Home` 和 `End` 到两端。`Tab` 和
    /// `⇧Tab` 按文档顺序循环移动焦点。回车激活焦点节点，空格在可激活的容器和 Markdown
    /// 节点上仍滚动页面。左右键在焦点所在的标签组中切换子节点，`Esc` 去掉焦点。焦点在树形
    /// 列表上时，方向键、翻页键、`Home`、`End`、回车和空格由列表处理，见 [`Self::tree_key`]。
    pub(in crate::app) fn page_key(&mut self, key: &Key) -> bool {
        let Some(doc) = self.keyboard_page() else {
            return false;
        };
        self.page_key_in(doc, key);
        true
    }

    /// 处理页面 `doc` 上的按键 `key`，规则见 [`Self::page_key`]，翻页的高度按页面所在的区域。
    pub(in crate::app) fn page_key_in(&mut self, doc: DocumentId, key: &Key) {
        self.page_interaction(Some(doc));
        let modifiers = self.pointer.modifiers;
        if modifiers.control_key()
            || modifiers.alt_key()
            || modifiers.super_key()
            || is_modifier(key)
        {
            return;
        }
        self.set_page_keyboard(true);
        if self.canvas_key(doc, key) || self.document_key(doc, key) {
            return;
        }
        let back = modifiers.shift_key();
        let step = self.fonts.line_height * 2.0;
        let page = (self.page_area(doc).h * 0.9).max(step);
        let space =
            matches!(key, Key::Named(NamedKey::Space)) || *key == Key::Character(" ".into());
        if self.control_key(doc, key, space) || self.tree_key(doc, key, space) {
            return;
        }
        let button = match key {
            Key::Named(NamedKey::ArrowLeft) => Some(AnimButton::Previous),
            Key::Named(NamedKey::ArrowRight) => Some(AnimButton::Next),
            _ if space => Some(AnimButton::Toggle),
            _ => None,
        };
        if button.is_some_and(|button| self.animation_button(doc, button, 0.0)) {
            return;
        }
        match key {
            Key::Named(NamedKey::ArrowUp) => self.scroll_page_by(doc, step),
            Key::Named(NamedKey::ArrowDown) => self.scroll_page_by(doc, -step),
            Key::Named(NamedKey::PageUp) => self.scroll_page_by(doc, page),
            Key::Named(NamedKey::PageDown) => self.scroll_page_by(doc, -page),
            Key::Named(NamedKey::Home) => self.scroll_page_by(doc, f32::MAX),
            Key::Named(NamedKey::End) => self.scroll_page_by(doc, f32::MIN),
            Key::Named(NamedKey::Tab) => self.move_page_focus(doc, back),
            Key::Named(NamedKey::ArrowLeft) => self.step_focused_page_tab(doc, true),
            Key::Named(NamedKey::ArrowRight) => self.step_focused_page_tab(doc, false),
            Key::Named(NamedKey::Enter) => {
                self.press_focused_page_node(doc, true);
            }
            _ if space => {
                if self.press_focused_page_node(doc, false).is_none() {
                    self.scroll_page_by(doc, if back { page } else { -page });
                }
            }
            Key::Named(NamedKey::Escape) => {
                if let Some(page) = self.plugin_page_mut(doc) {
                    page.focus = None;
                    page.view.selection = None;
                }
                self.send_page_event(
                    doc,
                    PageEvent::Key {
                        id: String::new(),
                        key: "escape",
                    },
                );
            }
            _ => {}
        }
        self.report_page_focus();
    }

    /// 把页面 `doc` 的键盘焦点移到下一个（`back` 为真时上一个）按钮、链接或输入框并滚动到
    /// 可见，到达两端时绕回另一端。移到输入框时键盘输入进入输入框，否则回到页面。页面没有
    /// 可聚焦的节点时不做什么。
    fn move_page_focus(&mut self, doc: DocumentId, back: bool) {
        let Some((key, leaves, lands)) = self
            .plugins
            .as_mut()
            .and_then(|p| p.pages.next_focus(doc, back))
        else {
            return;
        };
        if lands {
            self.request_page_field_focus(doc, key, None);
            return;
        }
        if leaves {
            self.leave_page_field(doc);
        }
        if let Some(page) = self.plugin_page_mut(doc) {
            page.view.selection = None;
            page.focus = Some(key.clone());
        }
        self.reveal_page_focus(doc, &key);
        self.report_page_focus();
    }

    /// 长列表和分段按钮只需让当前选项完整显示。
    fn reveal_page_focus(&mut self, doc: DocumentId, key: &str) {
        let area = self.page_area(doc);
        let (pane, background) = self.page_layout_target(doc);
        let Some(page) = self.plugins.as_mut().and_then(|p| p.pages.get_mut(doc)) else {
            return;
        };
        if let Some(layout) = self.preview.pages.layout_for_pane(doc, pane, background)
            && layout
                .wraps
                .get(key)
                .is_none_or(|paint| paint.lines.is_none())
            && !layout.pending
            && layout.key.view == page.view.revision
            && matches!(&page.state, PageState::Ready(tree) if tree.revision == layout.key.revision)
        {
            let (pad_top, pad_bottom) = page_pad(page);
            layout.reveal(page, key, None, (area.h, pad_top, pad_bottom));
        } else {
            page.view.reveal = Some(Reveal::Node(key.to_owned()));
        }
    }

    fn press_focused_page_node(&mut self, doc: DocumentId, enter: bool) -> Option<String> {
        let page = self.plugin_page(doc)?;
        let key = page.focus.clone()?;
        match page.action_of(&key)? {
            PageAction::Activate if !enter => return None,
            PageAction::Activate => self.send_page_event(doc, PageEvent::Activate(key.clone())),
            PageAction::Tabs => self.toggle_page_tab(doc, &key),
            action => self.run_page_action(doc, action),
        }
        Some(key)
    }

    /// 请求重新启动第 `tab` 个标签中的页面所属的插件进程，该标签不是插件页面时忽略。
    pub(in crate::app) fn restart_plugin_page(&mut self, tab: usize) {
        let Some(doc) = self.editor.documents.get(tab).map(|doc| doc.id) else {
            return;
        };
        let Some(page) = self.plugin_page(doc) else {
            return;
        };
        let (plugin, page) = (page.plugin.clone(), page.page.clone());
        self.page_tab_event(&plugin, &page, Some(doc), PageEvent::Restart);
    }
}
