//! 插件的面板页面：停靠在编辑区右边的一栏，内容与交互同侧栏中的页面。
//!
//! 每个窗口一个面板，同一时刻显示一个页面。页面第一次显示时登记并启动插件进程，收起面板或
//! 换成另一个页面时保留，窗口关闭时告诉插件页面已关闭。面板位于窗口最右边，终端面板也在右边
//! 时夹在编辑区和插件面板之间，编辑区始终保留最小宽度。

use winc_editor::DocumentId;

use super::*;
use crate::app::animation::SIDEBAR_ANIMATION;
use winc_theme::{ISLAND_GAP, TOP_BAR};

/// 面板没有调整过时的宽度（逻辑像素）。
const DEFAULT_WIDTH: f32 = 420.0;
/// 面板的最小宽度（逻辑像素）。
const MIN_WIDTH: f32 = 280.0;

/// 面板的展开状态、宽度和显示的页面。
#[derive(Debug, Default)]
pub(crate) struct PanelState {
    /// 面板是否展开（动画的目标状态）。
    open: bool,
    /// 面板的宽度（逻辑像素），0 表示默认宽度。
    width: f32,
    /// 展开、收起的动画。
    motion: Option<SidebarMotion>,
    /// 面板显示的页面：（插件标识，页面标识）。
    page: Option<(String, String)>,
    /// 最近一次排版（放置终端与大纲之前）窗口是否放得下面板。
    fits: Option<bool>,
}

impl App {
    fn plugin_panel(&self) -> Option<&PanelState> {
        Some(&self.plugins.as_ref()?.pages.panel)
    }

    /// 面板是否展开（动画的目标状态）。
    fn plugin_panel_open(&self) -> bool {
        self.plugin_panel().is_some_and(|panel| panel.open)
    }

    /// 面板露出的比例：0 为收起，1 为完全展开，动画中介于两者之间。
    fn plugin_panel_shown(&self) -> f32 {
        let Some(panel) = self.plugin_panel() else {
            return 0.0;
        };
        let target = if panel.open { 1.0 } else { 0.0 };
        match panel.motion {
            Some(motion) => motion.clock.between(motion.from, target),
            None => target,
        }
    }

    /// 清除已经结束的展开、收起动画。
    pub(in crate::app) fn settle_plugin_panel(&mut self) {
        if let Some(plugins) = self.plugins.as_mut() {
            let panel = &mut plugins.pages.panel;
            if panel.motion.as_ref().is_some_and(|m| m.clock.done()) {
                panel.motion = None;
            }
        }
    }

    /// 面板的展开、收起动画是否正在进行。
    pub(in crate::app) fn plugin_panel_moving(&self) -> bool {
        self.plugin_panel()
            .is_some_and(|panel| panel.motion.is_some())
    }

    /// 面板完全展开时的宽度（逻辑像素）：拖动调整过的宽度，没有调整过时用状态文件里记下的
    /// 宽度，都没有时为默认宽度。
    fn plugin_panel_width(&self) -> f32 {
        let dragged = self.plugin_panel().map_or(0.0, |panel| panel.width);
        let saved = self.state.plugin_panel_width.filter(|width| *width > 0.0);
        match (dragged, saved) {
            (width, _) if width > 0.0 => width,
            (_, Some(width)) => width,
            _ => DEFAULT_WIDTH,
        }
    }

    /// 拖动间距：把面板的宽度改为 `wanted`（逻辑像素），限制在排版允许的范围内，记录的宽度
    /// 与排出的宽度一致。
    pub(in crate::app) fn drag_plugin_panel(&mut self, wanted: f32) {
        if let Some(plugins) = self.plugins.as_mut() {
            plugins.pages.panel.width = wanted.round();
        }
        self.relayout();
        let drawn = self.layout.plugin_panel.w;
        if drawn > 0.0
            && let Some(plugins) = self.plugins.as_mut()
        {
            plugins.pages.panel.width = drawn;
        }
        self.request_redraw();
    }

    /// 把面板宽度记进状态文件：以后打开的窗口、下次启动都用这个宽度。
    pub(in crate::app) fn remember_plugin_panel_width(&mut self) {
        let width = self.plugin_panel_width().round();
        self.update_state(move |state| state.plugin_panel_width = Some(width));
    }

    /// 改用状态文件里记下的宽度。
    pub(in crate::app) fn forget_dragged_plugin_panel(&mut self) {
        if let Some(plugins) = self.plugins.as_mut() {
            plugins.pages.panel.width = 0.0;
        }
    }

    /// 依次放置 Git 面板和插件面板，在排好侧栏和编辑区之后、放置终端面板之前调用。
    pub(in crate::app) fn place_git_and_plugin_panels(&mut self) {
        self.place_git_panel();
        self.place_plugin_panel();
    }

    /// 在窗口最右边划出面板：从编辑区右边切出整个一栏，终端面板和其他区域随后在剩下的
    /// 编辑区里排布。编辑区放不下最小宽度和面板的最小宽度时面板不显示。动画里面板只露出一部分，
    /// 这时间距不能拖。
    fn place_plugin_panel(&mut self) {
        let open = self.plugin_panel_open();
        let shown = self.plugin_panel_shown();
        let width = self.plugin_panel_width();
        let room = self.layout.editor.w - crate::app::terminal::EDITOR_MIN_WIDTH - ISLAND_GAP;
        let fits = room >= MIN_WIDTH;
        if let Some(plugins) = self.plugins.as_mut() {
            plugins.pages.panel.fits = Some(fits);
        }
        let l = &mut self.layout;
        l.plugin_panel = Rect::default();
        l.plugin_panel_divider = Rect::default();
        if !fits {
            self.blur_panel_page();
            return;
        }
        if shown <= 0.0 {
            if !open {
                self.blur_panel_page();
            }
            return;
        }
        let w = width.clamp(MIN_WIDTH, room);
        let shrink = ((w + ISLAND_GAP) * shown).round();
        for rect in [&mut l.top_bar, &mut l.tabs, &mut l.editor, &mut l.text] {
            rect.w = (rect.w - shrink).max(0.0);
        }
        // 查找条贴着编辑区右边。
        l.search.x -= shrink;
        let top = l.top_bar.y;
        let h = l.editor.bottom() - top;
        let gap = if shown < 1.0 { 0.0 } else { ISLAND_GAP };
        l.plugin_panel = Rect::new(l.editor.right() + ISLAND_GAP, top, w, h);
        l.plugin_panel_divider = Rect::new(l.editor.right(), top, gap, h);
    }

    /// 面板里页面占据的区域：整张面板卡片，顶栏右端有窗口按钮时去掉按钮所在的一行。
    pub(crate) fn panel_page_area(&self) -> Rect {
        let card = self.layout.plugin_panel;
        let top = if self.layout.controls.w > 0.0 {
            TOP_BAR
        } else {
            0.0
        };
        Rect::new(card.x, card.y + top, card.w, (card.h - top).max(0.0))
    }

    /// 面板正在显示的页面的标识，面板收起或没有页面时为 `None`。
    pub(crate) fn shown_panel_page(&self) -> Option<DocumentId> {
        if self.layout.plugin_panel.w <= 0.0 {
            return None;
        }
        let pages = &self.plugins.as_ref()?.pages;
        let (plugin, page) = pages.panel.page.as_ref()?;
        pages.docked(plugin, page)
    }

    /// 窗口坐标 (`x`, `y`) 落在面板正在显示的页面内时返回页面的标识。
    fn panel_page_at(&self, x: f32, y: f32) -> Option<DocumentId> {
        let doc = self.shown_panel_page()?;
        self.panel_page_area().contains(x, y).then_some(doc)
    }

    /// 窗口坐标 (`x`, `y`) 落在侧栏、收缩栏、面板或终端停靠栏正在显示的页面内时返回页面的标识。
    pub(in crate::app) fn docked_page_at(&self, x: f32, y: f32) -> Option<DocumentId> {
        self.sidebar_page_at(x, y)
            .or_else(|| self.section_page_at(x, y))
            .or_else(|| self.panel_page_at(x, y))
            .or_else(|| self.dock_page_at(x, y))
    }

    /// 插件 `plugin` 的页面 `page` 是否声明放在面板中。
    pub(in crate::app) fn code_page_in_panel(&self, plugin: &str, page: &str) -> bool {
        (self.contributions())
            .and_then(|all| all.code.get(plugin))
            .is_some_and(|code| code.pages.iter().any(|each| each.panel && each.id == page))
    }

    /// 声明放在面板中的页面及其插件标识，按插件顺序和清单中的页面顺序排列。
    pub(in crate::app) fn plugin_panel_pages(
        &self,
    ) -> impl Iterator<Item = (&str, &code::CodePage)> + '_ {
        (self.contributions().into_iter()).flat_map(|all| {
            all.code.iter().flat_map(|(plugin, code)| {
                (code.pages.iter())
                    .filter(|page| page.panel)
                    .map(move |page| (plugin.as_str(), page))
            })
        })
    }

    /// 面板页面的数量，也是状态栏上面板按钮的数量。
    pub(crate) fn plugin_panel_page_count(&self) -> u16 {
        self.plugin_panel_pages().count().min(usize::from(u16::MAX)) as u16
    }

    /// 状态栏上第 `at` 个面板按钮对应的页面标题。
    pub(crate) fn plugin_panel_page_title(&self, at: u16) -> Option<String> {
        let (_, page) = self.plugin_panel_pages().nth(usize::from(at))?;
        Some(page.title.clone())
    }

    /// 状态栏上第 `at` 个面板按钮对应的页面是否正显示在展开的面板中。
    pub(crate) fn plugin_panel_page_shown(&self, at: u16) -> bool {
        let Some((plugin, page)) = self.plugin_panel_pages().nth(usize::from(at)) else {
            return false;
        };
        self.plugin_panel().is_some_and(|panel| {
            panel.open && (panel.page.as_ref()).is_some_and(|(p, n)| p == plugin && *n == page.id)
        })
    }

    /// 页面 `page` 正显示在展开的面板中时收起面板，否则展开面板并显示这个页面。
    pub(in crate::app) fn toggle_plugin_panel_page(&mut self, plugin: &str, page: &str) {
        let shown = self.plugin_panel().is_some_and(|panel| {
            panel.open
                && panel
                    .page
                    .as_ref()
                    .is_some_and(|(p, n)| p == plugin && n == page)
        });
        if shown {
            self.set_plugin_panel_open(false);
        } else {
            self.show_plugin_panel_page(plugin, page);
        }
    }

    /// 状态栏上第 `at` 个面板按钮：它的页面正显示时收起面板，否则展开面板并显示这个页面。
    pub(in crate::app) fn toggle_plugin_panel_button(&mut self, at: u16) {
        let target = (self.plugin_panel_pages().nth(usize::from(at)))
            .map(|(plugin, page)| (plugin.to_owned(), page.id.clone()));
        if let Some((plugin, page)) = target {
            self.toggle_plugin_panel_page(&plugin, &page);
        }
    }

    /// 展开面板并显示插件 `plugin` 的面板页面 `page`，键盘焦点交给页面。页面第一次显示时登记
    /// 页面，进程已在运行时告诉进程页面已打开，没有运行时启动它。
    fn show_plugin_panel_page(&mut self, plugin: &str, page: &str) {
        if !self.code_page_in_panel(plugin, page) {
            return;
        }
        let Some((doc, opened)) = self.ensure_docked_page(plugin, page, true) else {
            return;
        };
        let switched = self.shown_panel_page().is_some_and(|shown| shown != doc);
        if switched {
            self.blur_panel_page();
        }
        if let Some(plugins) = self.plugins.as_mut() {
            plugins.pages.panel.page = Some((plugin.to_owned(), page.to_owned()));
        }
        self.set_plugin_panel_open(true);
        let fits = self.plugin_panel().and_then(|panel| panel.fits).unwrap_or(
            self.layout.plugin_panel.w > 0.0
                || self.layout.editor.w - crate::app::terminal::EDITOR_MIN_WIDTH - ISLAND_GAP
                    >= MIN_WIDTH,
        );
        if fits {
            self.set_focus(Focus::PanelPage);
        } else {
            self.blur_panel_page();
        }
        self.activate_page(plugin, doc, opened);
        self.code_interacted(plugin);
        self.request_redraw();
    }

    /// 展开或收起面板，带动画。收起时输入框的组字和面板里的键盘焦点结束。
    fn set_plugin_panel_open(&mut self, open: bool) {
        if open == self.plugin_panel_open() || self.plugins.is_none() {
            return;
        }
        let from = self.plugin_panel_shown();
        let motion = (self.clock(SIDEBAR_ANIMATION)).map(|clock| SidebarMotion { from, clock });
        if let Some(plugins) = self.plugins.as_mut() {
            plugins.pages.panel.open = open;
            plugins.pages.panel.motion = motion;
        }
        if !open {
            self.blur_panel_page();
        }
        self.relayout();
        self.request_redraw();
    }

    /// 结束面板页面所属输入框的组字，键盘焦点在面板上时交回编辑区。
    fn blur_panel_page(&mut self) {
        self.blur_docked_page(true);
    }

    /// 处理键盘焦点在面板页面上时的按键 `event`，见 [`App::on_key_docked_page`]。
    pub(in crate::app) fn on_key_panel_page(&mut self, event: &winit::event::KeyEvent) {
        self.on_key_docked_page(self.shown_panel_page(), event);
    }

    /// 插件提供的页面变了：面板里的页面不再声明放在面板中时，去掉它并收起面板。
    pub(in crate::app) fn panel_pages_changed(&mut self) {
        let Some(plugins) = self.plugins.as_ref() else {
            return;
        };
        let gone: Vec<DocumentId> = (plugins.pages.iter())
            .filter(|page| page.panel && !self.code_page_in_panel(&page.plugin, &page.page))
            .map(|page| page.doc)
            .collect();
        if gone.is_empty() {
            return;
        }
        let shown = self.plugin_panel().and_then(|panel| panel.page.clone());
        let shown_gone = shown
            .as_ref()
            .is_some_and(|(plugin, page)| !self.code_page_in_panel(plugin, page));
        if shown_gone {
            self.set_plugin_panel_open(false);
            if let Some(plugins) = self.plugins.as_mut() {
                plugins.pages.panel.page = None;
            }
        }
        for doc in gone {
            self.forget_plugin_page(doc);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use winc_layout::Layout;
    use winc_theme::STATUS_HEIGHT;

    const ID: &str = "acme.panel";

    fn app_with_panel_page() -> App {
        let mut app = App::for_test(winc_editor::Editor::default(), Config::default());
        app.plugins = Some(Box::default());
        app.code_fake_file_page(ID, "chat", &[]);
        let code = app
            .plugins
            .as_mut()
            .unwrap()
            .active
            .code
            .get_mut(ID)
            .unwrap();
        code.pages.push(code.pages[0].clone());
        code.pages[1].id = "log".to_owned();
        code.pages.iter_mut().for_each(|page| page.panel = true);
        app
    }

    #[test]
    fn narrow_window_does_not_focus_invisible_panel() {
        let mut app = app_with_panel_page();
        app.layout = Layout::compute(
            700.0,
            800.0,
            260.0,
            1.0,
            (0.0, 0.0),
            40.0,
            STATUS_HEIGHT,
            (0.0, 3),
        );
        app.set_focus(Focus::Editor);
        app.show_plugin_panel_page(ID, "chat");
        assert_eq!(app.layout.plugin_panel, Rect::default());
        assert_eq!(app.focus, Focus::Editor);
    }
}
