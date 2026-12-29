//! 插件的收缩栏：排在文件视图底部、大纲下面，标题行点击时展开或收起，展开时显示一个插件页面，
//! 内容与交互同侧栏中的页面。
//!
//! 收缩栏默认收起。第一次展开时登记页面并启动插件进程，收起后页面保留，窗口关闭或插件不再声明
//! 这个页面时告诉插件页面已关闭。各栏的展开状态随目录的现场保存，高度由所有窗口和目录共用。

use winc_config::SessionSection;
use winc_editor::DocumentId;

use super::pages::PluginPage;
use super::*;
use crate::app::animation::{Clock, TREE_ANIMATION};
use crate::app::workspace::outline::{OUTLINE_HEADER, OUTLINE_HEIGHT, OUTLINE_MIN};
use winc_layout::SidebarView;

/// 一个收缩栏的展开状态。插件停用后仍保留，再次启用时沿用。
#[derive(Debug)]
struct State {
    /// 插件标识。
    plugin: String,
    /// 插件内的页面标识。
    page: String,
    /// 是否展开。
    open: bool,
    /// 正在拖动调整的高度（逻辑像素），`None` 时用状态文件里记下的高度。
    dragged: Option<f32>,
    /// 展开、收起的过渡：起点的高度与时钟。
    motion: Option<(f32, Clock)>,
}

/// 已排好位置的一个收缩栏。
#[derive(Debug)]
pub(crate) struct Section {
    /// 插件标识。
    plugin: String,
    /// 插件内的页面标识。
    page: String,
    /// 标题行上的文字。
    pub(crate) title: String,
    /// 标题行和页面占据的区域。
    pub(crate) rect: Rect,
    /// 展开的比例：0 为收起，1 为展开。
    pub(crate) share: f32,
    /// 过渡结束后页面的高度（逻辑像素），收起时为 0。
    settled: f32,
}

impl Section {
    /// 标题行。
    pub(crate) fn header(&self) -> Rect {
        let r = self.rect;
        Rect::new(r.x, r.y, r.w, OUTLINE_HEADER.min(r.h))
    }

    /// 页面占据的区域，收起时高度为 0。
    pub(crate) fn body(&self) -> Rect {
        let (r, header) = (self.rect, self.header());
        Rect::new(r.x, header.bottom(), r.w, r.h - header.h)
    }
}

/// 本窗口的收缩栏。
#[derive(Debug, Default)]
pub(crate) struct Sections {
    states: Vec<State>,
    /// 正在显示的各栏，从上到下排列。不在文件视图时为空。
    pub(crate) placed: Vec<Section>,
}

impl Sections {
    fn state(&self, plugin: &str, page: &str) -> Option<&State> {
        (self.states.iter()).find(|state| state.plugin == plugin && state.page == page)
    }

    fn state_mut(&mut self, plugin: &str, page: &str) -> &mut State {
        let found = (self.states.iter())
            .position(|state| state.plugin == plugin && state.page == page)
            .unwrap_or_else(|| {
                self.states.push(State {
                    plugin: plugin.to_owned(),
                    page: page.to_owned(),
                    open: false,
                    dragged: None,
                    motion: None,
                });
                self.states.len() - 1
            });
        &mut self.states[found]
    }

    /// 换成目录现场中记录的展开状态，不播过渡动画。
    pub(in crate::app) fn restore(&mut self, saved: &[SessionSection]) {
        self.states = (saved.iter())
            .map(|each| State {
                plugin: each.plugin.clone(),
                page: each.page.clone(),
                open: true,
                dragged: None,
                motion: None,
            })
            .collect();
    }

    /// 写入目录现场的各栏，只有展开着的。
    pub(in crate::app) fn session(&self) -> Vec<SessionSection> {
        (self.states.iter())
            .filter(|state| state.open)
            .map(|state| SessionSection {
                plugin: state.plugin.clone(),
                page: state.page.clone(),
            })
            .collect()
    }

    /// 清除已经结束的过渡。
    pub(in crate::app) fn settle(&mut self) {
        for state in &mut self.states {
            if state.motion.is_some_and(|(_, clock)| clock.done()) {
                state.motion = None;
            }
        }
    }

    /// 是否有正在进行的过渡。
    pub(in crate::app) fn moving(&self) -> bool {
        self.states.iter().any(|state| state.motion.is_some())
    }
}

/// 把 `room`（逻辑像素）分给想要高度 `wanted` 的各栏：每栏先得到 [`OUTLINE_MIN`]，放不下时
/// 平分，余下的按顺序补足。
fn share_room(wanted: &[f32], room: f32) -> Vec<f32> {
    let least = OUTLINE_MIN.min(room / wanted.len().max(1) as f32);
    let mut spare = room - least * wanted.len() as f32;
    let share = |&height: &f32| {
        let extra = (height - least).clamp(0.0, spare.max(0.0));
        spare -= extra;
        least + extra
    };
    wanted.iter().map(share).collect()
}

impl App {
    /// 在文件树底部从下往上排出各收缩栏，文件树让出这一段，为文件树和大纲留下最小的高度。在排
    /// 大纲之前调用。
    pub(in crate::app) fn place_sections(&mut self) {
        self.panels.sections.placed.clear();
        let tree = self.layout.tree;
        if self.panels.sidebar.view != SidebarView::Files || tree.h <= 0.0 {
            return;
        }
        let Some(all) = self.contributions() else {
            return;
        };
        let declared: Vec<_> = (all.code.iter())
            .flat_map(|(plugin, code)| code.pages.iter().map(move |page| (plugin, page)))
            .filter(|(_, page)| page.section)
            .map(|(plugin, page)| (plugin.clone(), page.id.clone(), page.title.clone()))
            .collect();
        if declared.is_empty() {
            return;
        }
        let outline = if self.config.outline == Some(false) || self.outline_docked() {
            0.0
        } else if self.panels.outline.open {
            OUTLINE_HEADER + OUTLINE_MIN
        } else {
            OUTLINE_HEADER
        };
        let headers = OUTLINE_HEADER * declared.len() as f32;
        let room = (tree.h - OUTLINE_MIN - outline - headers).max(0.0);
        let sections = &mut self.panels.sections;
        let saved = &self.state.section_heights;
        let wanted: Vec<f32> = (declared.iter())
            .filter_map(|(plugin, page, _)| sections.state(plugin, page).filter(|s| s.open))
            .map(|state| {
                let key = || SessionSection {
                    plugin: state.plugin.clone(),
                    page: state.page.clone(),
                };
                (state.dragged)
                    .or_else(|| saved.get(&key()).copied())
                    .unwrap_or(OUTLINE_HEIGHT)
            })
            .collect();
        let mut given = share_room(&wanted, room).into_iter();
        let mut left = tree.h;
        for (plugin, page, title) in declared {
            let (open, motion) = (sections.state(&plugin, &page))
                .map_or((false, None), |state| (state.open, state.motion));
            let target = if open {
                given.next().unwrap_or(0.0)
            } else {
                0.0
            };
            let body = motion.map_or(target, |(from, clock)| clock.between(from, target));
            let end = if open { 1.0 } else { 0.0 };
            let share = motion.map_or(end, |(_, clock)| clock.between(1.0 - end, end));
            let h = (OUTLINE_HEADER + body).min(left);
            left -= h;
            sections.placed.push(Section {
                plugin,
                page,
                title,
                rect: Rect::new(tree.x, 0.0, tree.w, h),
                share,
                settled: target,
            });
        }
        let mut y = tree.y + left;
        for section in &mut sections.placed {
            section.rect.y = y;
            y += section.rect.h;
        }
        self.layout.tree.h = left;
        let focused_doc = match self.focus {
            Focus::SectionPage(doc) => Some(doc),
            Focus::PageField => self
                .plugins
                .as_ref()
                .and_then(|p| p.pages.typing)
                .filter(|&doc| self.plugin_page(doc).is_some_and(|p| p.section)),
            _ => None,
        };
        if let Some(doc) = focused_doc
            && !self.section_page_shown(doc)
        {
            self.blur_section_page(doc, Focus::Editor);
        }
    }

    /// 窗口坐标 (`x`, `y`) 落在哪个收缩栏内，返回它的序号。
    fn section_at(&self, x: f32, y: f32) -> Option<usize> {
        (self.panels.sections.placed.iter()).position(|section| section.rect.contains(x, y))
    }

    /// 窗口坐标 (`x`, `y`) 落在哪个收缩栏的标题行上，返回它的序号。侧栏分隔条上不算。
    pub(in crate::app) fn section_header_at(&self, x: f32, y: f32) -> Option<usize> {
        let index = self.section_at(x, y)?;
        let splitter = self.panels.sidebar.visible && self.layout.splitter.contains(x, y);
        (!splitter && self.panels.sections.placed[index].header().contains(x, y)).then_some(index)
    }

    /// 第 `index` 个收缩栏拖动调整高度的一条：标题行的上沿（上下各 3 逻辑像素），收起时为空。
    pub(in crate::app) fn section_divider(&self, index: usize) -> Rect {
        match self.panels.sections.placed.get(index) {
            Some(section)
                if section.body().h > 0.0
                    && self
                        .panels
                        .sections
                        .state(&section.plugin, &section.page)
                        .is_some_and(|s| s.open) =>
            {
                Rect::new(section.rect.x, section.rect.y - 3.0, section.rect.w, 6.0)
            }
            _ => Rect::default(),
        }
    }

    /// 窗口坐标 (`x`, `y`) 落在哪个收缩栏的 [`Self::section_divider`] 上。
    pub(in crate::app) fn section_divider_at(&self, x: f32, y: f32) -> Option<usize> {
        (0..self.panels.sections.placed.len())
            .find(|&index| self.section_divider(index).contains(x, y))
    }

    /// 拖动第 `index` 个收缩栏的上沿：按下时鼠标的纵坐标为 `start`、页面高度为 `size`，鼠标移到
    /// 纵坐标 `y`。记录的高度与排出的高度一致。
    pub(in crate::app) fn drag_section_divider(
        &mut self,
        index: usize,
        (start, size): (f32, f32),
        y: f32,
    ) {
        let Some(section) = self.panels.sections.placed.get(index) else {
            return;
        };
        let (plugin, page) = (section.plugin.clone(), section.page.clone());
        let wanted = (size - (y - start)).max(1.0);
        let state = self.panels.sections.state_mut(&plugin, &page);
        state.motion = None;
        state.dragged = Some(wanted);
        self.relayout();
        let drawn = (self.panels.sections.placed.get(index)).map_or(0.0, |s| s.body().h);
        if drawn > 0.0 {
            self.panels.sections.state_mut(&plugin, &page).dragged = Some(drawn);
        }
        self.request_redraw();
    }

    /// 拖动结束：把高度记进状态文件，其他目录和窗口都用这个高度。
    pub(in crate::app) fn remember_section_heights(&mut self) {
        let states = self.panels.sections.states.iter_mut();
        let dragged: Vec<_> = states
            .filter_map(|state| {
                let key = SessionSection {
                    plugin: state.plugin.clone(),
                    page: state.page.clone(),
                };
                Some((key, state.dragged.take()?.round()))
            })
            .collect();
        if !dragged.is_empty() {
            self.update_state(move |state| state.section_heights.extend(dragged));
            self.relayout();
        }
    }

    /// 点击第 `index` 个收缩栏的标题行：展开或收起。
    pub(in crate::app) fn toggle_section(&mut self, index: usize) {
        let Some(section) = self.panels.sections.placed.get(index) else {
            return;
        };
        let (plugin, page) = (section.plugin.clone(), section.page.clone());
        let open = (self.panels.sections.state(&plugin, &page)).is_none_or(|state| !state.open);
        self.set_section_open(&plugin, &page, open);
        if open && self.open_section_page(&plugin, &page).is_some() {
            self.code_interacted(&plugin);
        }
    }

    /// 展开或收起插件 `plugin` 的收缩栏 `page`，从现在的高度过渡过去。收起时页面上的键盘焦点交给
    /// 文件树。
    fn set_section_open(&mut self, plugin: &str, page: &str, open: bool) {
        let from = (self.panels.sections.placed.iter())
            .find(|section| section.plugin == plugin && section.page == page)
            .map_or(0.0, |section| section.body().h);
        let motion = self.clock(TREE_ANIMATION).map(|clock| (from, clock));
        let state = self.panels.sections.state_mut(plugin, page);
        if state.open == open {
            return;
        }
        (state.open, state.motion) = (open, motion);
        let doc = (self.plugins.as_ref()).and_then(|plugins| plugins.pages.docked(plugin, page));
        if !open && let Some(doc) = doc {
            self.blur_section_page(doc, Focus::Tree);
        }
        self.relayout();
        self.remember_session();
        self.request_redraw();
    }

    /// 登记收缩栏 `page` 的页面并启动插件进程，已登记时只确认进程在运行。返回页面的标识，页面
    /// 已达上限时收起这一栏并返回 `None`。
    fn open_section_page(&mut self, plugin: &str, page: &str) -> Option<DocumentId> {
        let plugins = self.plugins.as_ref()?;
        let existing = plugins.pages.docked(plugin, page);
        if existing.is_none() && plugins.pages.full() {
            self.set_section_open(plugin, page, false);
            let text = t!("plugin-page-limit", count = code::MAX_PAGES);
            self.notify(NoticeKind::Error, text);
            return None;
        }
        let doc = existing.unwrap_or_else(|| self.editor.allocate_id());
        if existing.is_none() {
            let mut new = PluginPage::docked_new(doc, plugin, page, false);
            (new.sidebar, new.section) = (false, true);
            self.plugins.as_mut()?.pages.push_docked(new);
        }
        self.activate_page(plugin, doc, existing.is_none());
        self.request_redraw();
        Some(doc)
    }

    /// 展开着并且正在显示的收缩栏还没有页面时登记页面，用于恢复现场和切换目录之后。
    pub(super) fn sections_tick(&mut self) {
        if self.panels.sections.placed.is_empty() || self.layout.sidebar.right() <= 0.0 {
            return;
        }
        let Some(plugins) = self.plugins.as_ref().filter(|plugins| plugins.settled()) else {
            return;
        };
        let sections = &self.panels.sections;
        let missing: Vec<_> = (sections.placed.iter())
            .filter(|each| (sections.state(&each.plugin, &each.page)).is_some_and(|s| s.open))
            .filter(|each| plugins.pages.docked(&each.plugin, &each.page).is_none())
            .map(|each| (each.plugin.clone(), each.page.clone()))
            .collect();
        if missing.is_empty() || self.closing_pending() {
            return;
        }
        for (plugin, page) in missing {
            self.open_section_page(&plugin, &page);
        }
    }

    /// 插件 `plugin` 的页面 `page` 是否声明为收缩栏。
    pub(super) fn code_page_in_section(&self, plugin: &str, page: &str) -> bool {
        (self.contributions())
            .and_then(|all| all.code.get(plugin))
            .is_some_and(|code| (code.pages.iter()).any(|each| each.section && each.id == page))
    }

    /// 显示侧栏的文件视图并展开插件 `plugin` 的收缩栏 `page`，键盘焦点交给页面。
    pub(super) fn show_plugin_section(&mut self, plugin: &str, page: &str) {
        self.set_sidebar_view(SidebarView::Files);
        if !self.panels.sidebar.visible {
            self.set_sidebar(true);
        }
        self.set_section_open(plugin, page, true);
        if let Some(doc) = self.open_section_page(plugin, page) {
            if self.section_page_shown(doc) {
                self.set_focus(Focus::SectionPage(doc));
            }
            self.code_interacted(plugin);
        }
    }

    /// 正在显示的收缩栏页面和各自占据的区域，从上到下排列。
    fn shown_sections(&self) -> impl Iterator<Item = (DocumentId, Rect)> + '_ {
        let shown = self.sidebar_shows_pages();
        let pages = (self.plugins.as_ref()).filter(|_| shown).map(|p| &p.pages);
        (pages.into_iter()).flat_map(|pages| {
            (self.panels.sections.placed.iter())
                .filter(|section| section.body().h > 0.0)
                .filter_map(|section| {
                    let doc = pages.docked(&section.plugin, &section.page)?;
                    Some((doc, section.body()))
                })
        })
    }

    /// 收缩栏页面 `doc` 是否正在显示。
    pub(super) fn section_page_shown(&self, doc: DocumentId) -> bool {
        self.shown_sections().any(|(shown, _)| shown == doc)
    }

    /// 收缩栏页面 `doc` 占据的区域，没有显示时为空。
    pub(super) fn section_page_area(&self, doc: DocumentId) -> Rect {
        (self.shown_sections())
            .find_map(|(shown, area)| (shown == doc).then_some(area))
            .unwrap_or_default()
    }

    /// 收缩栏页面 `doc` 在展开过渡结束后占据的区域，正在收起或没有显示时为 `None`。
    pub(super) fn section_page_settled(&self, doc: DocumentId) -> Option<Rect> {
        let placed = &self.panels.sections.placed;
        let index = (0..placed.len()).find(|&index| self.section_page(index) == Some(doc))?;
        let mut area = placed[index].body();
        area.h = placed[index].settled;
        (self.sidebar_shows_pages() && area.h > 0.0).then_some(area)
    }

    /// 窗口坐标 (`x`, `y`) 落在收缩栏正在显示的页面内时返回页面的标识。
    pub(super) fn section_page_at(&self, x: f32, y: f32) -> Option<DocumentId> {
        (self.shown_sections()).find_map(|(doc, area)| area.contains(x, y).then_some(doc))
    }

    /// 第 `index` 个收缩栏的页面，还没有登记时为 `None`。
    pub(crate) fn section_page(&self, index: usize) -> Option<DocumentId> {
        let section = self.panels.sections.placed.get(index)?;
        (self.plugins.as_ref()?.pages).docked(&section.plugin, &section.page)
    }

    /// 正在显示的侧栏、面板、停靠和收缩栏页面。
    pub(super) fn shown_docked_pages(&self) -> Vec<DocumentId> {
        [
            self.shown_sidebar_page(),
            self.shown_panel_page(),
            self.shown_dock_page(),
        ]
        .into_iter()
        .flatten()
        .chain(self.shown_sections().map(|(doc, _)| doc))
        .collect()
    }

    /// 结束收缩栏页面 `doc` 所属输入框的组字，键盘焦点在页面上时交给 `next`。
    pub(super) fn blur_section_page(&mut self, doc: DocumentId, next: Focus) {
        let is_typing = self.plugins.as_ref().and_then(|p| p.pages.typing) == Some(doc);
        self.blur_page_focus(Focus::SectionPage(doc), |_| is_typing, next);
    }

    /// 处理键盘焦点在收缩栏页面 `doc` 上时的按键 `event`，见 [`App::on_key_docked_page`]。
    pub(in crate::app) fn on_key_section_page(
        &mut self,
        doc: DocumentId,
        event: &winit::event::KeyEvent,
    ) {
        let shown = self.section_page_shown(doc).then_some(doc);
        self.on_key_docked_page(shown, event);
    }

    /// 插件提供的页面变了：去掉不再声明为收缩栏的页面，重新排出各栏。
    pub(super) fn sections_changed(&mut self) {
        let Some(plugins) = self.plugins.as_ref() else {
            return;
        };
        let gone: Vec<DocumentId> = (plugins.pages.iter())
            .filter(|page| page.section && !self.code_page_in_section(&page.plugin, &page.page))
            .map(|page| page.doc)
            .collect();
        for doc in gone {
            self.blur_section_page(doc, Focus::Tree);
            self.forget_plugin_page(doc);
        }
        let declared = (self.contributions())
            .is_some_and(|all| (all.code.values()).any(|c| c.pages.iter().any(|p| p.section)));
        if declared || !self.panels.sections.placed.is_empty() {
            self.relayout();
            self.request_redraw();
        }
    }
}
