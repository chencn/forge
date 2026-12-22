//! 窗口：标题栏、前后台、显示和隐藏，各区域的排布，以及每帧的绘制。

use super::*;

use winc_config::plugin::ButtonLocation;

use crate::app::bar_buttons::PLACED;
use crate::app::scroll::set_scroll_line;

/// 预览滚动测量中每帧滚动的距离（逻辑像素）。
///
/// 取默认字号下约三行的高度：文本的滚动测量每帧滚动三行。
const BENCH_PREVIEW_STEP: f32 = 60.0;

/// 窗口持续不可见（最小化或完全被遮挡）满该时长后，释放可重建的预览位图缓存。
///
/// 60 秒长于常规窗口切换（`Cmd+Tab`），避免切回时闪烁；长时间放后台时释放 PDF、Markdown 图片
/// 与大图缩放等位图缓存。
const UNSEEN_RECLAIM_DELAY: Duration = Duration::from_secs(60);

impl App {
    /// 当前窗口是否是独立的设置窗口。
    pub(crate) fn is_settings_window(&self) -> bool {
        self.window.settings_only
    }

    /// 是否为光标所在位置最上层的窗口。
    ///
    /// 只在 macOS 上查询，见 [`under_cursor`](crate::macos::under_cursor)；其他系统只把鼠标移动
    /// 发给光标下最上层的窗口，恒为是。
    pub(crate) fn under_cursor(&self) -> bool {
        #[cfg(target_os = "macos")]
        if let Some(window) = &self.window.handle {
            let log = &self.frame.frame_log;
            return log.time_query(|| crate::macos::under_cursor(window));
        }
        true
    }

    /// 是否认为光标位于窗口内：收到过鼠标移动，且此后没有按光标离开处理。
    pub(crate) fn cursor_inside(&self) -> bool {
        self.pointer.cursor_inside
    }

    /// 处理光标离开窗口：清除悬停状态，并解除标签宽度的锁定。
    pub(crate) fn cursor_left(&mut self) {
        self.pointer.cursor_inside = false;
        if self.settings.hover.take().is_some() {
            self.request_redraw();
        }
        self.dismiss_lsp_hover();
        self.overlays.tooltip.lsp_dismissed = false;
        if self.tabs.width_lock.take().is_some() || self.preview.markdown.drag.clear_hover() {
            self.request_redraw();
        }
        self.set_hover(Hover::None);
    }

    /// 处理双击顶栏空白处。
    ///
    /// macOS 上执行系统偏好中的标题栏双击动作（缩放或最小化），其他平台切换最大化。
    pub(in crate::app) fn title_bar_double_click(&self) {
        let Some(window) = &self.window.handle else {
            return;
        };

        #[cfg(target_os = "macos")]
        crate::macos::title_bar_double_click(window);
        #[cfg(not(target_os = "macos"))]
        {
            let _ = window;
            self.toggle_maximized();
        }
    }

    /// 告诉渲染器窗口是否在前台（有焦点且没有被完全遮住）：转入后台时马上把空闲的呈现缓冲
    /// 标成可清除。
    ///
    /// 测量模式下窗口不激活、完全透明，系统把它当作在后台；仍按前台处理，测得的内存与平时
    /// 使用时可比。
    pub(super) fn update_foreground(&mut self, foreground: bool) {
        if let Some(renderer) = &mut self.frame.renderer {
            renderer.set_foreground(foreground || self.frame.bench.silent());
        }
    }

    /// 设置窗口标题（程序坞和「窗口」菜单中显示的名字）。
    ///
    /// `AppKit` 修改标题时会重排标题栏并把那三个控制按钮恢复到默认位置，因此随后重新摆放
    /// 一次。
    pub(in crate::app) fn set_window_title(&self, title: &str) {
        if let Some(window) = &self.window.handle {
            window.set_title(title);
        }
        self.place_traffic_lights();
    }

    /// 隐藏窗口（macOS 上关闭窗口时）：应用留在程序坞中，点击图标时由 [`App::show_window`]
    /// 重新显示。
    ///
    /// 全屏的窗口不直接隐藏，否则留下黑色的全屏空间：还有别的窗口时它随后被关掉，由系统退出
    /// 全屏；否则先退出全屏，完成后再隐藏（[`App::finish_hiding`]）。
    pub(in crate::app) fn hide_window(&mut self) {
        self.window.hidden = true;
        #[cfg(target_os = "macos")]
        if let Some(window) = (self.window.handle.as_ref()).filter(|w| w.fullscreen().is_some())
            && (self.link.shared.others() || self.link.traffic_lights.is_some())
        {
            if !self.link.shared.others() {
                window.set_fullscreen(None);
                self.window.hide_after_fullscreen = true;
            }
            return;
        }
        if let Some(window) = &self.window.handle {
            window.set_visible(false);
        }
    }

    /// 关闭时开始的退出全屏已经完成：隐藏窗口（见 [`App::hide_window`]）。
    #[cfg(target_os = "macos")]
    pub(in crate::app) fn finish_hiding(&mut self) {
        let windowed =
            (self.link.traffic_lights.as_ref()).is_none_or(crate::macos::TrafficLights::windowed);
        if !self.window.hide_after_fullscreen || !windowed {
            return;
        }
        self.window.hide_after_fullscreen = false;
        if self.window.hidden
            && let Some(window) = &self.window.handle
        {
            window.set_visible(false);
        }
    }

    /// 打开 `targets` 里的文件（目录跳过：已经是本窗口的目录），`文件:行:列` 跳到该位置，再把
    /// 窗口切到前台。
    pub(crate) fn open_files(&mut self, targets: &[crate::cli::Target]) {
        if self.window.hidden && !self.store.problems.is_empty() {
            self.refresh_config_notice(true);
        }
        for target in targets {
            if self.is_folder(&target.path) {
                continue;
            }
            // 项目文件：窗口已按其第一个目录选定，此处载入项目。
            if crate::app::workspace::project::is_project(&target.path) {
                self.open_folder(&target.path);
                continue;
            }
            self.open_path_or_new(&target.path);
            self.note_opened_file(&target.path);
            if let Some(pos) = target.pos {
                self.jump_to_target(pos);
            }
        }
        self.raise();
    }

    /// 窗口是否完全不可见（见 `occluded`、`minimized`）；测量时为假：窗口透明，系统将其视为
    /// 不可见，但仍需绘制。
    pub(in crate::app) fn unseen(&self) -> bool {
        (self.window.occluded || self.window.minimized) && !self.frame.bench.silent()
    }

    /// 窗口尺寸变化后记录窗口是否最小化（见 `WindowState::minimized`），返回是否最小化。
    ///
    /// 最小化时暂停显示链接：Windows 上显示链接仍随合成器的刷新回调，最小化期间不绘制，没有
    /// 一帧会将其暂停。
    pub(super) fn note_minimized(&mut self) -> bool {
        let size = (self.window.handle.as_ref()).map(|window| window.inner_size());
        self.window.minimized = size.is_some_and(|size| size.width == 0 || size.height == 0);
        #[cfg(any(target_os = "macos", windows))]
        if self.window.minimized
            && let Some(link) = &mut self.frame.display_link
        {
            link.set_running(false);
        }
        self.sync_unseen_reclaim();
        self.window.minimized
    }

    /// 窗口变得完全看不见或又看得见（`WindowEvent::Occluded`）。
    pub(super) fn set_occluded(&mut self, occluded: bool) {
        self.window.occluded = occluded;
        if occluded {
            self.frame.after_paint = None;
        }
        let unseen = self.unseen();
        if let Some(renderer) = &mut self.frame.renderer {
            renderer.set_occluded(unseen);
        }
        self.sync_unseen_reclaim();
        if !occluded {
            self.request_redraw();
        }
    }

    /// 各窗格是否存在可释放的预览位图缓存。
    fn has_reclaimable_preview_bitmaps(&self) -> bool {
        self.preview.has_reclaimable_bitmaps()
            || self
                .parked_previews()
                .any(crate::app::preview::PanePreview::has_reclaimable_bitmaps)
    }

    /// 根据当前可见性更新后台位图回收的计时状态：进入不可见且存在可回收位图时开始计时，恢复可见时取消。
    fn sync_unseen_reclaim(&mut self) {
        if self.unseen() {
            if matches!(self.window.unseen_reclaim, UnseenReclaim::Visible)
                && self.has_reclaimable_preview_bitmaps()
            {
                self.window.unseen_reclaim =
                    UnseenReclaim::Pending(Instant::now() + UNSEEN_RECLAIM_DELAY);
            }
        } else {
            self.window.unseen_reclaim = UnseenReclaim::Visible;
        }
    }

    /// 窗口持续不可见满 [`UNSEEN_RECLAIM_DELAY`] 时释放各窗格的预览位图缓存，返回下一次唤醒时刻。
    pub(super) fn unseen_reclaim_tick(&mut self, now: Instant) -> Option<Instant> {
        let UnseenReclaim::Pending(at) = self.window.unseen_reclaim else {
            return None;
        };
        if !self.unseen() {
            self.window.unseen_reclaim = UnseenReclaim::Visible;
            return None;
        }
        if now < at {
            return Some(at);
        }
        self.window.unseen_reclaim = UnseenReclaim::Reclaimed;
        self.preview.release_bitmaps();
        for preview in self.parked_previews_mut() {
            preview.release_bitmaps();
        }
        None
    }

    /// 本窗口的字体和字形缓存，给之后新开的窗口共用。
    pub(crate) fn fonts(&self) -> FontSystem {
        self.frame.fonts.clone()
    }

    /// 把窗口切到前台：关着的重新显示，最小化的还原。
    ///
    /// Wayland 上应用不能自行切到前台，有激活令牌（见 [`App::set_activation`]）时凭令牌请合成器
    /// 切换；其他情况请系统切换。
    pub(crate) fn raise(&mut self) {
        self.show_window();
        if let Some(window) = &self.window.handle {
            window.set_minimized(false);
            #[cfg(all(unix, not(target_os = "macos")))]
            let activated = (self.opening.activation.take())
                .is_some_and(|token| crate::wayland::activate(window, token));
            #[cfg(not(all(unix, not(target_os = "macos"))))]
            let activated = false;
            if !activated {
                focus_window(window);
            }
        }
        self.request_redraw();
    }

    /// 记下新启动的 winc 交来的激活令牌 `token`（见 [`crate::instance::LaunchTokens`]），在下一次
    /// 建系统窗口或切到前台时使用一次。不使用 X11、Wayland 的平台上忽略。
    pub(crate) fn set_activation(&mut self, token: Option<String>) {
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            self.opening.activation = token.map(winit::window::ActivationToken::from_raw);
        }
        #[cfg(not(all(unix, not(target_os = "macos"))))]
        let _ = token;
    }

    /// 是否显示状态栏（`statusBar`）。
    pub(crate) fn status_bar_shown(&self) -> bool {
        self.config.status_bar != Some(false)
    }

    /// 返回从本窗口打开的新窗口的位置（外框左上角，物理像素）和本窗口的缩放比例：比本窗口往
    /// 右下错开，形成层叠。
    ///
    /// 本窗口最小化时按最小化之前正常显示的位置（`WindowState::frame`）错开：
    /// 最小化期间系统报告的位置不在屏幕上，Windows 上为 (-32000, -32000)。本窗口隐藏，
    /// 或最小化且没有记下正常显示的位置时返回 `None`，新窗口改用上次关闭窗口时记下的位置。
    pub(crate) fn cascade_from(&self) -> Option<((f64, f64), f64)> {
        let bounds = self.window_bounds()?;
        Some((
            super::placement::cascaded(bounds.position, bounds.scale),
            bounds.scale,
        ))
    }

    /// 返回本窗口的外框范围；用于将独立设置窗口居中显示在来源窗口所在的显示器上。隐藏或无法取得
    /// 有效位置时返回 `None`。
    pub(crate) fn window_bounds(&self) -> Option<super::WindowBounds> {
        let window = self.window.handle.as_ref()?;
        if self.window.hidden {
            return None;
        }
        if window.is_minimized() == Some(true) {
            let frame = self.window.frame?;
            return Some(super::WindowBounds {
                position: frame.position?,
                size: (frame.width * frame.scale, frame.height * frame.scale),
                scale: frame.scale,
            });
        }
        let at = window.outer_position().ok()?;
        let size = window.outer_size();
        Some(super::WindowBounds {
            position: (f64::from(at.x), f64::from(at.y)),
            size: (f64::from(size.width), f64::from(size.height)),
            scale: window.scale_factor(),
        })
    }

    /// 窗口建不起来（系统窗口或渲染器）：还有别的窗口时只放弃这一个（标成关掉，应用层去掉它），
    /// 否则结束。
    pub(super) fn give_up_window(&mut self, event_loop: &ActiveEventLoop) {
        if self.link.shared.others() {
            self.window.handle = None;
            self.window.hidden = true;
        } else {
            event_loop.exit();
        }
    }

    /// 窗口是否处于全屏；隐藏的窗口不算。
    pub(crate) fn is_fullscreen(&self) -> bool {
        self.window.fullscreen && !self.window.hidden
    }

    /// 按系统窗口更新 [`WindowState::fullscreen`]；进入、退出全屏都会改变窗口大小，在窗口大小
    /// 改变时调用。
    ///
    /// Windows 上窗口从全屏变为非全屏时，进入全屏前取消过的最大化在这里恢复，与退出全屏的途径
    /// 无关。进入全屏前取消最大化引起的大小改变不是这种变化，不恢复。
    pub(in crate::app) fn sync_fullscreen(&mut self) {
        let window = self.window.handle.as_ref();
        let fullscreen = window.is_some_and(|window| window.fullscreen().is_some());
        #[cfg(windows)]
        if self.window.fullscreen
            && !fullscreen
            && std::mem::take(&mut self.window.fullscreen_was_maximized)
            && let Some(window) = window
        {
            window.set_maximized(true);
        }
        self.window.fullscreen = fullscreen;
    }

    /// 让窗口进入全屏；macOS 上窗口独占一个桌面空间。
    pub(crate) fn enter_fullscreen(&mut self) {
        if let Some(window) = &self.window.handle {
            // winit#4756：最大化的无装饰窗口直接全屏时，客户区仍被限制在工作区。
            #[cfg(windows)]
            if window.is_maximized() {
                self.window.fullscreen_was_maximized = true;
                window.set_maximized(false);
            }
            window.set_fullscreen(Some(winit::window::Fullscreen::Borderless(None)));
        }
    }

    /// 当前窗口是否支持置顶。winit 在 Wayland 上不实现窗口层级的调整。
    pub(in crate::app) fn can_toggle_always_on_top(&self) -> bool {
        use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

        self.window
            .handle
            .as_ref()
            .and_then(|window| window.window_handle().ok())
            .is_some_and(|handle| !matches!(handle.as_raw(), RawWindowHandle::Wayland(_)))
    }

    /// 切换当前窗口置顶（命令「切换窗口置顶」），其他窗口的层级不变；只在本次运行中有效。
    ///
    /// 置顶不改变界面上的任何内容，因此切换后给出提示。
    pub(in crate::app) fn toggle_always_on_top(&mut self) {
        use winit::window::WindowLevel;

        let Some(window) = &self.window.handle else {
            return;
        };
        let on = !self.window.always_on_top;
        self.window.always_on_top = on;
        window.set_window_level(if on {
            WindowLevel::AlwaysOnTop
        } else {
            WindowLevel::Normal
        });
        let message = if on {
            winc_i18n::t!("window-always-on-top-on")
        } else {
            winc_i18n::t!("window-always-on-top-off")
        };
        self.notify(NoticeKind::Info, message);
    }

    /// 进入或退出全屏（命令「切换全屏」）。
    ///
    /// macOS 上「窗口」菜单的「进入全屏幕」（`⌃⌘F`）先于键位表收到按键，由 `AppKit` 切换，
    /// 不经过这里；命令面板和自定义的快捷键经过这里。
    pub(in crate::app) fn toggle_fullscreen(&mut self) {
        if self.is_fullscreen() {
            if let Some(window) = &self.window.handle {
                window.set_fullscreen(None);
            }
        } else {
            self.enter_fullscreen();
        }
    }

    /// 重新显示隐藏的窗口，并让它成为前台窗口；窗口没有隐藏时不做任何事。
    ///
    /// 先在隐藏的窗口上画好一帧（开始页）再显示，不会先显示关闭前的画面。
    pub(in crate::app) fn show_window(&mut self) {
        if !self.window.hidden {
            return;
        }
        self.window.hidden = false;
        #[cfg(target_os = "macos")]
        {
            self.window.hide_after_fullscreen = false;
        }
        // 关着时系统当它看不见；显示之前先画好一帧，不等 `Occluded(false)`。
        self.set_occluded(false);
        self.ensure_open_terminal_tab();
        self.relayout();
        self.request_redraw();
        self.redraw();
        if let Some(window) = &self.window.handle {
            window.set_visible(true);
            focus_window(window);
        }
    }

    /// 把窗口左上角的三个控制按钮放进顶栏并垂直居中（见 `crate::macos::TrafficLights`），
    /// 并按它们的实际位置调整右侧按钮的布局。
    ///
    /// 切换窗口外观、修改标题或改变窗口大小后 `AppKit` 会把它们恢复到默认位置，因此需要再次
    /// 摆放。
    pub(super) fn place_traffic_lights(&self) {
        #[cfg(target_os = "macos")]
        if let (Some(window), Some(lights)) = (&self.window.handle, &self.link.traffic_lights)
            && lights.place()
        {
            // 每次重绘都会重新计算布局。
            window.request_redraw();
        }
    }

    /// 重新计算各区域的矩形。
    ///
    /// 窗口尺寸、面板宽度、标签或预览状态变化后调用；面板跟着焦点关闭也在这一步完成。
    pub(crate) fn relayout(&mut self) {
        if self.snippet.is_some() {
            self.sync_snippet();
        }
        self.sync_editor_terminal_focus();
        self.track_recent_tabs();
        self.note_terminal_tab_position();
        self.sync_project_offer();
        // 面板打开以后换了标签（⌘W、切换标签、后退前进、新建文件）：面板里的符号、书签、用法
        // 都属于原来的文档，回车会在新标签里跳到错误的位置，所以关掉。`close_picker` 会再次
        // 调用本函数，那时面板已经关了。
        if self.overlays.picker.open
            && self.editor.active().map(|d| d.id) != self.overlays.picker.doc
        {
            self.close_picker();
            return;
        }
        // 浮层和焦点不分家：快捷键、点击把焦点挪到了其他位置（⌘F、⇧⌘F、⌃G、⌃Tab、点编辑区……）
        // 时面板、输入条跟着关掉。否则 Esc 和回车都到不了面板，面板会一直留在屏幕上。
        if self.overlays.picker.open && self.focus != Focus::Picker {
            self.close_picker();
            return;
        }
        if self.bars.goto_input.is_some() && self.focus != Focus::Prompt {
            self.bars.goto_input = None;
            // 焦点移到了别处（例如点了编辑区）：停在预览的位置，不再滚回去。
            self.end_goto_preview(true);
        }
        self.drop_moved_chord();
        // 切换到不能替换的标签时收起替换。
        if self.bars.find.replace_open && !self.can_replace() {
            self.bars.find.replace_open = false;
            if self.focus == Focus::Replace {
                self.set_focus(Focus::Search);
            }
        }
        let Some(renderer) = &self.frame.renderer else {
            return;
        };
        let (w, h) = renderer.logical_size();
        let scale = renderer.scale();

        // 隐藏状态栏时留下和窗口其他三边一样的边距，卡片不贴着窗口底边。
        // Vim 模式的命令行占状态栏所在的一行：状态栏隐藏时临时显示。
        let status_height = if self.status_bar_shown() || self.vim_prompt_open() {
            STATUS_HEIGHT
        } else {
            ISLAND_MARGIN
        };
        let rows = match self.bars.find.open && self.editor.active.is_some() {
            true => self.bars.find.row_heights(),
            false => (0.0, 0.0),
        };
        let (panel, shown) = (self.panels.sidebar.width, self.sidebar_shown());
        self.layout = Layout::compute(
            w,
            h,
            panel,
            shown,
            rows,
            self.gutter_width(),
            status_height,
            self.left_end(),
        );
        // 缩略图的行高取整到物理像素，行与行之间不出现半个像素的接缝；至少两个物理像素，微缩
        // 字形才有笔画可见。
        self.layout.minimap_row_height = (MINIMAP_ROW * scale).floor().max(2.0) / scale;

        self.place_git_panel();
        self.place_maven();
        self.place_terminal();
        self.place_docked_outline();
        self.place_window_controls();
        self.place_panes();
        // 编辑区宽度已定：合并提交的审阅按它决定显示三栏还是两栏差异，之后的排布按结果进行。
        self.fit_merge_review();
        // 查找条放在差异标题栏下面，「未提交的更改」（含换进某一段期间）放在工具栏和段头下面，
        // 不遮住按钮。拆分时窗格会重新放置查找条，因此在窗格之后下移。
        let doc = self.editor.active().map(|d| d.id);
        let top = if self.combined_tab().is_some_and(|t| Some(t.doc) == doc) {
            Some(crate::app::diff::DIFF_HEADER + crate::app::git::combined::SECTION_ROW)
        } else {
            let diff = self.editor.active().and_then(|d| d.diff.as_deref());
            diff.map(crate::app::diff::diff_top)
        };
        if let Some(top) = top.filter(|_| self.layout.search.h > 0.0) {
            self.layout.search.y += top;
        }
        self.sync_plugin_selection();
        self.sync_plugin_buttons();
        if !self.showing_background_pane()
            && (self.toolbar_has_builtin()
                || !self
                    .visible_plugin_buttons(ButtonLocation::Toolbar)
                    .is_empty())
        {
            self.layout.reserve_plugin_toolbar();
        }
        // 快速打开面板至少显示一行，最多显示 `PICKER_MAX_ROWS` 行，且不能延伸到状态栏。
        if self.overlays.picker.open {
            let bar = self.layout.plugin_toolbar;
            let chrome_end = TOP_BAR_END + crate::theme::TOOLBAR_H;
            let top = if bar.y == chrome_end {
                bar.bottom()
            } else {
                chrome_end
            };
            let room = (h - status_height - top - BAR_HEIGHT - 2.0 * PICKER_PAD - 16.0).max(0.0);
            let most = ((room / PICKER_ROW).floor() as usize).clamp(1, PICKER_MAX_ROWS);
            self.layout
                .place_picker(self.overlays.picker.hits.len().clamp(1, most), top);
        }
        self.place_editor_parts();
        // 依附于触发位置的浮层在终端、窗格都排好以后再放。
        self.place_places();
        self.place_git_picker();
        self.animate_picker((w, h));
        if let Some(bottom) = self.overlays.picker.places_bottom {
            self.layout.picker.y = bottom - self.layout.picker.h;
        }

        self.place_outline();
        self.place_tree_filter();
        // 搜索有自己的列表，不能命中工作区文件树原来的区域。
        if self.panels.sidebar.view == SidebarView::Search {
            let tree = self.layout.tree;
            self.layout.tree = Rect::new(tree.x, tree.y, 0.0, 0.0);
        }
        self.sync_wrap();
        self.sync_terminal();
        // 新建、重开的终端标签此时才有名字。
        self.sync_terminal_editor_titles();
        self.prepare_combined();
        // 插件按钮已按当前标签排好，插件设置页「按钮与命令」一组随之更新。
        self.refresh_plugin_shown();
    }

    /// 在编辑区里放置随当前标签变化的部分：标签栏右端的按钮、分栏预览、合并的两侧、缩略图。
    pub(in crate::app) fn place_editor_parts(&mut self) {
        self.place_terminal_return();
        self.place_preview_button();
        self.place_bar_buttons();
        self.place_plugin_buttons();
        self.place_split();
        self.place_merge_panes();
        self.place_minimap();
    }

    /// 当前标签是终端或日志时，编辑器自己的工具窗口标题栏已经有「移至面板」按钮，
    /// 标签栏右端不再重复放一个按钮。
    fn place_terminal_return(&mut self) {
        self.layout.terminal_return = Rect::default();
    }

    /// 当前文件能预览（SVG）时，在标签栏右端留出「源代码 / 分栏 / 预览」三个按钮，标签栏
    /// 让出这一块。
    ///
    /// 在可预览与不可预览的文件之间切换时，按钮组按比例从右侧展开或收起，标签栏随之让出或
    /// 收回空间。
    fn place_preview_button(&mut self) {
        let present = self.editor.active().is_some_and(|d| d.can_preview());
        let share = self.motion.module_fx.preview.share(present);
        let l = &mut self.layout;
        l.preview = Rect::default();
        let full = crate::layout::PREVIEW_GROUP_W;
        if share <= 0.0 || l.tabs.w < full * 2.0 {
            return;
        }
        let (tabs, w) = (l.tabs, full * share);
        l.preview = Rect::new(
            tabs.right() - w,
            tabs.y + (tabs.h - BUTTON) / 2.0,
            w,
            BUTTON,
        );
        l.tabs.w -= (full + TAB_GAP) * share;
    }

    /// 在标签栏和工具栏的右端放置内置按钮（[`PLACED`]），标签栏让出按钮所占的宽度。出现、消失的
    /// 动画同预览切换。
    fn place_bar_buttons(&mut self) {
        let bar = self.layout.plugin_toolbar.inset(TAB_GAP, 0.0);
        let mut right = bar.right();
        self.layout.bar_buttons = std::array::from_fn(|i| {
            let (share, _) = PLACED[i].reveal(self);
            if PLACED[i].bar != ButtonLocation::Toolbar {
                return self.take_tab_button(share);
            }
            if share <= 0.0 || right - bar.x < BUTTON {
                return Rect::default();
            }
            let h = BUTTON_SMALL.min(bar.h);
            let rect = Rect::new(right - BUTTON, bar.y + (bar.h - h) / 2.0, BUTTON, h);
            right = rect.x - TAB_GAP;
            rect
        });
        // 旧的单独几何与内置按钮保持一致，供仍读取它们的代码使用。
        self.layout.browser = self.layout.bar_buttons[1];
        self.layout.run_file = self.layout.bar_buttons[2];
    }

    /// 在标签栏右端按出现的比例 `share`（0 到 1）留出一个按钮，标签栏让出该处，返回按钮的位置；
    /// 按钮不显示或标签栏过窄时返回空矩形。
    fn take_tab_button(&mut self, share: f32) -> Rect {
        let l = &mut self.layout;
        if share <= 0.0 || l.tabs.w < BUTTON * 4.0 {
            return Rect::default();
        }
        let (tabs, w) = (l.tabs, BUTTON * share);
        l.tabs.w -= (BUTTON + TAB_GAP) * share;
        Rect::new(
            tabs.right() - w,
            tabs.y + (tabs.h - BUTTON) / 2.0,
            w,
            BUTTON,
        )
    }

    /// 分栏预览中间的分隔线是否正被悬停或拖动。
    pub(crate) fn split_divider_active(&self) -> bool {
        self.pointer.hover == Hover::SplitDivider
            || matches!(self.pointer.drag, Drag::SplitDivider { .. })
    }

    fn place_minimap(&mut self) {
        // 编辑区窄于该宽度时不显示（逻辑像素）：优先留给代码。
        const MINIMAP_MIN: f32 = 480.0;
        // 缩略图占的宽度（逻辑像素，取自调参），右边一段让给滚动条。
        const MINIMAP_W: f32 = 84.0;
        self.layout.minimap = Rect::default();
        let shows_code = self.editor.active().is_some_and(|doc| {
            doc.shows_text()
                && doc.diff.is_none()
                && doc.log.is_none()
                && doc.preview_mode() != winc_editor::PreviewMode::Preview
        }) && !self.combined_active();
        let l = &mut self.layout;
        if self.config.minimap != Some(true) || !shows_code || l.editor.w < MINIMAP_MIN {
            return;
        }
        l.text.w = (l.text.w - MINIMAP_W).max(0.0);
        l.minimap = Rect::new(
            l.text.right(),
            l.editor.y,
            MINIMAP_W - SCROLLBAR_HIT,
            l.editor.h,
        );
    }

    /// 分栏预览：编辑区按 [`App::split_position`] 左右或上下分开，一边是行号栏和文字，另一边
    /// 画预览，中间一道分隔线。
    ///
    /// 在前的一边（左边或上边）占的比例按 `split_share`（默认各占一半），两边都至少留
    /// `SPLIT_MIN`。编辑区太窄（上下分栏时太矮）、两边都放不下 `SPLIT_MIN` 时不分，只显示源代码。
    fn place_split(&mut self) {
        // 分栏时每一边的最小宽度或高度（逻辑像素，取自调参）。
        const SPLIT_MIN: f32 = 240.0;
        // 分隔线两侧各放宽的可拖动范围（逻辑像素，取自调参）。
        const GRIP: f32 = 4.0;
        let share = self.preview.split_share.unwrap_or(0.5);
        let position = self.split_position();
        let l = &mut self.layout;
        l.split = Rect::default();
        l.split_divider = Rect::default();
        let split = self.editor.active().map(|d| d.preview_mode());
        let total = if position.vertical() {
            l.editor.h
        } else {
            l.editor.w
        };
        if split != Some(winc_editor::PreviewMode::Split) || total < SPLIT_MIN * 2.0 {
            return;
        }
        let first = (total * share).round().clamp(SPLIT_MIN, total - SPLIT_MIN);
        let e = l.editor;
        if position.vertical() {
            l.split_divider = Rect::new(e.x, e.y + first - GRIP, e.w, 2.0 * GRIP + 1.0);
            place_split_rows(l, position.preview_first(), first);
        } else {
            l.split_divider = Rect::new(e.x + first - GRIP, e.y, 2.0 * GRIP + 1.0, e.h);
            place_split_columns(l, position.preview_first(), first);
        }
    }

    /// 终端面板开着时从编辑区划出空间：先从右边切出整个一栏，再从剩下的编辑区卡片下面切出
    /// 一张卡片。两张卡片之间留间距，右侧间距可左右拖动改宽度，下方间距可上下拖动改高度。
    ///
    /// 窗口放不下最小尺寸时，面板不显示。动画里面板只露出一部分，这时间距不能拖。最大化时两种
    /// 位置相同：面板铺满编辑区一栏（连同顶栏那一行），编辑区和另一侧面板不占地方，见
    /// [`Self::place_full_terminal`]。
    fn place_terminal(&mut self) {
        use terminal::Dock;
        let l = &self.layout;
        let column = Rect::new(
            l.top_bar.x,
            l.top_bar.y,
            l.top_bar.w,
            l.editor.bottom() - l.top_bar.y,
        );
        self.layout.column = Rect::default();
        let right = if self.terminal_right() {
            Dock::Primary
        } else {
            Dock::Other
        };
        for dock in [right, right.opposite()] {
            let (shown, on_right) = self.dock_shown(dock);
            let full = self.terminal.fullscreen_dock();
            let (card, divider) = if shown > 0.0 && full.is_none_or(|full| full == dock) {
                self.layout.column = column;
                self.place_terminal_dock(column, shown, on_right, self.terminal.dock(dock).fill())
            } else {
                (Rect::default(), Rect::default())
            };
            match dock {
                Dock::Primary => {
                    self.layout.terminal = card;
                    self.layout.terminal_divider = divider;
                }
                Dock::Other => {
                    self.layout.other_terminal = card;
                    self.layout.other_terminal_divider = divider;
                }
            }
        }
    }

    /// 按露出比例和最大化进度划出面板的卡片与可拖动的间距。
    fn place_terminal_dock(
        &mut self,
        column: Rect,
        shown: f32,
        right: bool,
        full: f32,
    ) -> (Rect, Rect) {
        if full >= 1.0 {
            return (
                self.place_full_terminal(column, shown, right),
                Rect::default(),
            );
        }
        let l = &mut self.layout;
        let gap = if shown < 1.0 { 0.0 } else { ISLAND_GAP };
        let (card, divider) = if right {
            let room = l.editor.w - terminal::EDITOR_MIN_WIDTH - ISLAND_GAP;
            if room < terminal::MIN_WIDTH {
                return (Rect::default(), Rect::default());
            }
            let w = match self.terminal.width {
                w if w > 0.0 => w,
                _ => terminal::DEFAULT_WIDTH,
            };
            let w = w.clamp(terminal::MIN_WIDTH, room);
            let shrink = ((w + ISLAND_GAP) * shown).round();
            for rect in [&mut l.top_bar, &mut l.tabs, &mut l.editor, &mut l.text] {
                rect.w = (rect.w - shrink).max(0.0);
            }
            // 查找条贴着编辑区右边。
            l.search.x -= shrink;
            let top = l.top_bar.y;
            let h = l.editor.bottom() - top;
            (
                Rect::new(l.editor.right() + ISLAND_GAP, top, w, h),
                Rect::new(l.editor.right(), top, gap, h),
            )
        } else {
            let room = l.editor.h - terminal::EDITOR_MIN - ISLAND_GAP;
            if room < terminal::MIN_HEIGHT {
                return (Rect::default(), Rect::default());
            }
            let h = match self.terminal.height {
                h if h > 0.0 => h,
                _ => terminal::DEFAULT_HEIGHT,
            };
            let h = h.clamp(terminal::MIN_HEIGHT, room);
            let shrink = ((h + ISLAND_GAP) * shown).round();
            for rect in [&mut l.editor, &mut l.gutter, &mut l.text] {
                rect.h = (rect.h - shrink).max(0.0);
            }
            // 底部面板在活动栏右侧整行铺开，横跨侧栏和编辑区：
            // 侧栏/文件树、右侧 Maven 面板也随之上移，和编辑区底边一起在终端上方收口。
            for rect in [&mut l.sidebar, &mut l.tree, &mut l.splitter, &mut l.maven] {
                rect.h = (rect.h - shrink).max(0.0);
            }
            let left = RAIL_W + ISLAND_MARGIN;
            let right = l.window.right() - ISLAND_MARGIN;
            let w = (right - left).max(0.0);
            (
                Rect::new(left, l.editor.bottom() + ISLAND_GAP, w, h),
                Rect::new(left, l.editor.bottom(), w, gap),
            )
        };
        // 最大化、还原途中：编辑区按平常的大小排好不动，面板在平常的位置和整栏之间伸缩，
        // 盖在编辑区上面；途中分隔条不能拖。
        if full > 0.0 {
            let mix = |a: f32, b: f32| (a + (b - a) * full).round();
            let card = Rect::new(
                mix(card.x, column.x),
                mix(card.y, column.y),
                mix(card.w, column.w),
                mix(card.h, column.h),
            );
            (card, Rect::default())
        } else {
            (card, divider)
        }
    }

    /// 最大化的面板：铺满编辑区一栏 `column`，编辑区、标签栏都不占地方；⌘P 面板仍在这一栏
    /// 中间，浮在面板上。
    ///
    /// 打开、收起的动画里面板整个从窗口边上滑进滑出（下面的滑到状态栏后面，右边的滑出窗口），
    /// 这时编辑区仍然显示在它后面。
    fn place_full_terminal(&mut self, column: Rect, shown: f32, right: bool) -> Rect {
        let l = &mut self.layout;
        let slide = 1.0 - shown;
        let card = if right {
            let dx = ((column.w + ISLAND_GAP) * slide).round();
            Rect::new(column.x + dx, column.y, column.w, column.h)
        } else {
            let dy = ((column.h + ISLAND_GAP) * slide).round();
            Rect::new(column.x, column.y + dy, column.w, column.h)
        };
        if shown < 1.0 {
            return card;
        }
        for rect in [
            &mut l.top_bar,
            &mut l.tabs,
            &mut l.editor,
            &mut l.gutter,
            &mut l.text,
        ] {
            rect.w = 0.0;
        }
        l.search = Rect::default();
        card
    }

    /// 右上角的提示、冲突卡片和输入条所在的区域：平常是编辑区；面板铺满编辑区一栏时是面板
    /// 标签栏以下的内容区域。最大化、还原途中按同一进度在两者之间过渡，不随面板的边移动。
    pub(crate) fn overlay_area(&self) -> Rect {
        let editor = self.layout.editor;
        let Some(dock) = self.terminal.fullscreen_dock() else {
            return editor;
        };
        let fill = self.terminal.dock(dock).fill();
        let dock_card = self.terminal_dock_card(dock);
        if fill <= 0.0 || dock_card.w <= 0.0 {
            return editor;
        }
        let card = if self.terminal.group_dock(self.terminal.group_at) == dock
            && !self.terminal_in_editor()
        {
            self.terminal_content_card_in(self.layout.column)
        } else {
            self.layout.column
        };
        let top = card.y + terminal::header_height(card);
        let full = Rect::new(card.x, top, card.w, card.bottom() - top);
        if fill >= 1.0 {
            return full;
        }
        let mix = |a: f32, b: f32| (a + (b - a) * fill).round();
        let (x, y) = (mix(editor.x, full.x), mix(editor.y, full.y));
        let (right, bottom) = (
            mix(editor.right(), full.right()),
            mix(editor.bottom(), full.bottom()),
        );
        Rect::new(x, y, right - x, bottom - y)
    }

    /// 右上角浮层的上边界（不含留白）：编辑区或面板的查找条打开时是查找条的下边；最大化、
    /// 还原途中是区域的上边。
    pub(crate) fn overlay_top(&self) -> f32 {
        let area = self.overlay_area();
        if area != self.layout.editor {
            if self
                .terminal
                .fullscreen_dock()
                .is_some_and(|dock| self.terminal.dock(dock).grow.is_some())
            {
                return area.y;
            }
            return self.terminal_find_bar().map_or(area.y, |bar| bar.bottom());
        }
        if self.layout.search.h > 0.0 {
            self.layout.search.bottom()
        } else {
            area.y
        }
    }

    /// 向渲染器声明下一帧的底色矩形（`view::base`），使其随窗口背景色一趟绘制。
    ///
    /// 同时让渲染器的背景图与配置一致（见 `App::sync_wallpaper`）。
    pub(in crate::app) fn declare_base(&mut self, renderer: &mut cpui_render::Renderer) {
        self.caches
            .minimap
            .get_mut()
            .sync_fonts(renderer.font_system().revision());
        self.sync_wallpaper(renderer);
        let (window, scale) = (self.layout.window, renderer.scale());
        if self.settings_reuses_base(window, scale) {
            // 滚动设置页时由保存的快照覆盖整个窗口，无需先填充背景。
            renderer.cover_next_frame(window);
        } else {
            renderer.base_next_frame(&view::base(self));
        }
    }

    /// 绘制一帧之前推进动画、滚动和预览，并重新排版。
    pub(in crate::app) fn prepare_frame(&mut self) {
        self.release_unused_diff_documents();
        self.check_lsp_rename();
        self.track_lsp();
        self.vim_sync();
        self.settle_animations();
        self.advance_wheel_glide();
        self.advance_fling(Instant::now());
        self.continue_drag_scroll();
        self.track_modules();
        self.track_about_logo();
        self.track_lsp_settings();
        self.track_commit_bars();
        self.track_search_rows();
        self.track_words();
        self.track_suggest();
        self.git_follow_active();
        self.relayout();
        self.run_when_loaded();
        self.advance_search();
        self.advance_images();
    }

    /// 按各区域在屏幕上的滚动位置（见 `App::begin_scroll_frame`）用 `renderer` 绘制并提交一帧，
    /// 返回是否画成。
    pub(in crate::app) fn draw_scrolled(&mut self, renderer: &mut FrameRenderer) -> bool {
        let scrolled = self.begin_scroll_frame();
        let drawn = renderer.draw(|frame| view::draw(self, frame));
        self.end_scroll_frame(scrolled);
        drawn
    }

    /// 立即同步绘制一帧，不等待下一轮事件循环，画法与平常的一帧相同（见 `App::prepare_frame`）。
    pub(in crate::app) fn paint_now(&mut self) {
        self.prepare_frame();
        if let Some(mut renderer) = self.frame.renderer.take() {
            self.declare_base(&mut renderer);
            self.draw_scrolled(&mut renderer);
            self.frame.renderer = Some(renderer);
        }
    }

    /// 同步绘制是否要改为等合成器的帧回调：Wayland 上合成器还占着窗口的缓冲时，呈现会一直等到
    /// 它释放，而所有窗口共用一个界面线程。收到帧回调后的重绘（`RedrawRequested`）不会遇到这种
    /// 等待。
    pub(in crate::app) fn waits_for_callback(&self) -> bool {
        #[cfg(all(unix, not(target_os = "macos")))]
        if let Some(window) = &self.window.handle {
            return crate::wayland::is_wayland(window);
        }
        false
    }

    /// 先画一帧再执行 `then`：做 `then` 需要这一帧留下的布局和命中区域。
    ///
    /// 需要等帧回调时（见 [`App::waits_for_callback`]）改为请求重绘，`then` 在下一帧画好后
    /// 执行。
    pub(in crate::app) fn paint_then(&mut self, then: impl FnOnce(&mut App) + 'static) {
        if self.waits_for_callback() {
            self.frame.after_paint = Some(Box::new(then));
            self.request_redraw();
        } else {
            self.paint_now();
            then(self);
        }
    }

    /// 绘制一帧并提交。
    ///
    /// 窗口看不见时跳过绘制；当前标签还在后台读取时保留上一帧；绘制后重新判断悬停目标，
    /// 并安排下一帧。
    pub(super) fn redraw(&mut self) {
        // 看不见时不画（`dirty` 留着），又看得见时再画；不再保留过期的帧后回调。
        if self.unseen() {
            self.frame.after_paint = None;
            return;
        }
        // 切换标签的路径很多，个别没经过 `activate_tab` 的也在绘制之前开始读（见
        // `Document::pending`）。
        self.load_active_in_background();
        // 当前标签在读：先不画，屏幕上留着上一帧，读好了或到时再画（见 `App::holding_frame`）。
        if self.holding_frame(Instant::now()).is_some() {
            self.disk.loads.held = true;
            self.frame.dirty = false;
            return;
        }
        self.prepare_frame();

        self.caches.highlight_pending = false;
        self.ime.cursor = None;
        // 此前的重画请求由这一帧满足；绘制之后（例如 `refresh_hover`）再提出的请求留到下一帧。
        self.frame.dirty = false;

        let Some(mut renderer) = self.frame.renderer.take() else {
            return;
        };
        let started = Instant::now();
        self.declare_base(&mut renderer);
        // Wayland 上随本帧向合成器请求帧回调：之后的重画在合成器发出帧回调后进行，动画跟随
        // 合成器的刷新，而不是计时器。本帧在 `renderer.draw` 中绘制并提交，因此在调用它之前请求。
        #[cfg(all(unix, not(target_os = "macos")))]
        if let Some(window) = &self.window.handle {
            window.pre_present_notify();
        }
        let drawn = self.draw_scrolled(&mut renderer);
        let elapsed = started.elapsed();
        self.frame.renderer = Some(renderer);
        if !drawn {
            self.frame.frame_log.frame_skipped();
            self.retry_frame(started);
            return;
        }
        #[cfg(windows)]
        if std::mem::take(&mut self.window.cloaked)
            && let Some(window) = &self.window.handle
        {
            crate::windows::set_cloaked(window, false);
        }
        if self.frame.frame_log.enabled()
            && let Some(window) = &self.window.handle
        {
            let size = window.inner_size();
            let refresh = frame_interval(window);
            let reclaimed =
                (self.frame.renderer.as_mut()).map_or(0, |renderer| renderer.take_reclaimed());
            let size = (size.width, size.height);
            (self.frame.frame_log).record(elapsed, refresh, size, reclaimed);
        }
        self.refresh_hover();
        if let Some(then) = self.frame.after_paint.take() {
            then(self);
        }
        // 命中测试区域随本帧的布局更新；两帧之间的落指与抬手由 `on_touch` 另行同步。
        #[cfg(windows)]
        self.sync_window_input();

        // 高亮状态尚未推算完、大文件尚未搜完时，马上绘制下一帧，不按刷新率等：每帧本身有预算
        // （括号对 `BRACKET_BUDGET` 行、查找一个 8 ms 的时间片），已经不比刷新间隔短，按刷新率
        // 等反而常常错过一次刷新。
        let searching =
            self.bars.find.open || self.bars.find.pending_jump.is_some() || self.vim_highlights();
        // 表格中的查找不推进文本结果：此时不按文本搜索的完成状态要求下一帧。
        let table = self.table_find_subject()
            && (self.bars.find.open || self.preview.table_search.has_pending());
        self.frame.dirty |= self.caches.highlight_pending
            || (searching && !table && !self.bars.search.is_complete())
            || self.table_find_scanning();
        // 终端查找同样按时间片进行：这一帧之后再找一个时间片，没找完就马上绘制下一帧。
        self.frame.dirty |= self.terminal_find_tick();
        // 动画帧按显示器的刷新率安排。winit 在 macOS 上请求重画后立即绘制，不等待屏幕刷新，
        // 因此不能直接置 `dirty`，否则绘制频率会远高于刷新率。
        self.schedule_frame(started);
        self.update_ime_area();
        #[cfg(target_os = "macos")]
        self.publish_selection();
        #[cfg(target_os = "linux")]
        self.share_primary_selection();
        self.after_terminal_frame();
        self.frame.presented += 1;

        let loading = self.editor.active().is_some_and(|d| d.is_pending());
        let next = (self.frame.bench).on_present(self.frame.presented, elapsed, loading);
        match next {
            Next::Continue => {}
            // 应用层看到以后结束事件循环（测量时只有一个窗口）。
            Next::Exit => self.closing.quit_requested = true,
            // 当前显示 Markdown 预览时滚动预览，到达末尾后回到开头。
            Next::Scroll if self.preview.markdown.area.h > 0.0 => {
                let before = self.preview.markdown.scroll();
                self.scroll_markdown(-BENCH_PREVIEW_STEP);
                if self.preview.markdown.scroll() == before {
                    self.scroll_markdown_to(0.0);
                }
                self.request_redraw();
            }
            Next::Scroll => {
                let max = self.max_scroll_line();

                if let Some(doc) = self.editor.active_mut() {
                    let row = if doc.scroll_line + 3.0 > max {
                        0.0
                    } else {
                        doc.scroll_line + 3.0
                    };
                    set_scroll_line(doc, row);
                }

                self.request_redraw();
            }
            Next::Key { vim, step } => {
                let started = Instant::now();
                if self.markdown_live() {
                    self.start_live_editing();
                }
                if vim {
                    self.vim_bench_key(step);
                } else if step % 40 == 39 {
                    self.run(Command::Newline);
                } else {
                    self.run(Command::Insert("x".into()));
                }
                self.frame.bench.key_handled(started.elapsed());
                self.request_redraw();
            }
            Next::Move { step } => {
                // 每 10 帧按一次方向键：先向下 8 次，再向上 8 次。
                let started = Instant::now();
                if step % 10 == 0 {
                    self.start_live_editing();
                    let down = (step / 10 / 8) % 2 == 0;
                    let key = match down {
                        true => winit::keyboard::NamedKey::ArrowDown,
                        false => winit::keyboard::NamedKey::ArrowUp,
                    };
                    self.markdown_key(&winit::keyboard::Key::Named(key), false);
                }
                self.frame.bench.key_handled(started.elapsed());
                self.request_redraw();
            }
            Next::Preview => {
                self.set_preview_mode(winc_editor::PreviewMode::Preview);
                self.request_redraw();
            }
            Next::Terminal => self.toggle_terminal(),
            Next::Search(query) => {
                self.show_global_search(false, Some(query));
            }
            Next::QuickOpen => self.open_picker(),
            Next::Find(query) => {
                self.open_search(false);
                self.bars.find.input.set_text(&query);
                self.bars.search.query = query;
                self.search_changed();
            }
            Next::Highlight => {
                let max = self.max_scroll_line();
                if let Some(doc) = self.editor.active_mut() {
                    set_scroll_line(doc, max);
                }
                self.request_redraw();
            }
        }
        let ready = self.terminal_ready();
        if let Some(command) = self.frame.bench.terminal_command(ready) {
            self.terminal_input(format!("{command}\n").into_bytes());
        }
        let searching = self.bars.find.open || self.bars.find.pending_jump.is_some();
        let done = !self.caches.highlight_pending && (!searching || self.bars.search.is_complete());
        if self.frame.bench.on_progress(done) {
            self.closing.quit_requested = true;
        }
        let scroll = self.editor.active().map_or(0.0, |doc| doc.scroll_line);
        if self.frame.bench.on_wheel_frame(scroll) {
            self.closing.quit_requested = true;
        }
    }

    /// 滚轮测量：到达送出时刻时，在编辑区上送出一格向下的鼠标滚轮滚动；返回之后需要唤醒的时刻。
    ///
    /// 文件尚未读完时不送出：总行数未定，滚动会停在已读到的末尾。
    pub(in crate::app) fn bench_wheel_tick(&mut self, now: Instant) -> Option<Instant> {
        let (send, next) = self.frame.bench.wheel_due(now);
        let loading = self.editor.active().is_some_and(|doc| doc.is_pending());
        if send && !loading {
            let text = self.layout.text;
            self.pointer.mouse = (text.x + text.w / 2.0, text.y + text.h / 2.0);
            let lines = self.wheel_step().1 / self.fonts.line_height;
            self.frame.bench.wheel_sent(lines);
            self.on_wheel(winit::event::MouseScrollDelta::LineDelta(0.0, -1.0));
        }
        next
    }
}

/// 返回窗口所在显示器相邻两帧的间隔。
///
/// 查询不到刷新率，或刷新率低于 30 Hz 时按 60 Hz 计算。
pub(in crate::app) fn frame_interval(window: &Window) -> Duration {
    let millihertz = window
        .current_monitor()
        .and_then(|m| m.refresh_rate_millihertz())
        .filter(|&mhz| mhz >= 30_000)
        .unwrap_or(60_000);
    Duration::from_micros(1_000_000_000 / u64::from(millihertz))
}

/// 请系统把窗口 `window` 切到前台。
///
/// Windows 上不使用 `Window::focus_window`：该方法先模拟按下 Alt 键，会使其他进程转让来的前台
/// 权限失效（见 `crate::windows::focus_window`）。
fn focus_window(window: &Window) {
    #[cfg(windows)]
    crate::windows::focus_window(window);
    #[cfg(not(windows))]
    window.focus_window();
}

/// 窗口持续不可见时的预览位图回收状态。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum UnseenReclaim {
    /// 窗口可见，不计时。
    #[default]
    Visible,
    /// 已进入不可见状态，到达该时刻后释放预览位图缓存。
    Pending(Instant),
    /// 本次不可见期间已释放过，恢复可见前不再重复计时。
    Reclaimed,
}

/// 系统窗口及其状态：窗口句柄、是否有焦点、是否隐藏、是否由应用绘制窗口按钮、保存的位置。
pub struct WindowState {
    pub(in crate::app) handle: Option<Arc<Window>>,
    /// 是否由应用绘制标题栏和窗口按钮（见 `lifecycle::title_bar`）。
    pub(crate) controls: bool,
    /// 顶栏两端窗口按钮的排布：各按钮在哪一端、按什么顺序（见 `WindowControls`）。
    ///
    /// 建窗口时按桌面的设置确定（Linux 上见 `crate::gnome`），设置变化时更新。
    pub(in crate::app) buttons: WindowControls,
    pub(crate) focused: bool,
    /// 窗口是否已关闭（隐藏）而应用仍在运行。
    ///
    /// macOS 上关闭窗口不退出应用，点击程序坞中的图标时重新显示窗口。
    pub(crate) hidden: bool,
    /// 当前窗口是否仅用于承载独立「设置」界面。
    pub(crate) settings_only: bool,
    /// 窗口正常显示（未最大化、全屏或最小化）时的大小和位置，关闭时记录。
    ///
    /// 最小化期间不更新；从最小化的窗口打开新窗口时按该位置错开（见 `App::cascade_from`）。
    pub(crate) frame: Option<winc_config::WindowFrame>,
    /// 下一次记录 `frame` 的时刻（见 `App::window_frame_tick`）；没有待记录的变化时为 `None`。
    pub(in crate::app) frame_due: Option<Instant>,
    /// 最近一次已写入状态文件的（目录键，窗口位置与最大化状态），避免未变化时重复写盘。
    pub(in crate::app) persisted_frame: Option<(Option<PathBuf>, winc_config::WindowFrame)>,
    /// 窗口是否完全不可见（被遮挡、最小化或位于其他桌面）；不可见时不绘制，窗口画面标记为可清除。
    pub(in crate::app) occluded: bool,
    /// 窗口是否因最小化而尺寸为 0：Windows 上最小化时如此，且不发出 `WindowEvent::Occluded`。
    /// 为真时同样不绘制，也不按 0 尺寸重新排版：按 0 尺寸排版的一帧会改变各区域的滚动位置。
    pub(in crate::app) minimized: bool,
    /// 窗口持续不可见时的预览位图回收状态（见 [`App::unseen_reclaim_tick`]）。
    pub(in crate::app) unseen_reclaim: UnseenReclaim,
    /// 关闭时窗口处于全屏：退出全屏完成后再隐藏（见 `App::hide_window`）。
    #[cfg(target_os = "macos")]
    pub(in crate::app) hide_after_fullscreen: bool,
    /// 已公开给辅助功能接口的选区（见 `App::publish_selection`）；尚未公开或已撤下时为 `None`。
    #[cfg(target_os = "macos")]
    pub(in crate::app) published: Option<crate::app::selected::Picked>,
    /// 最近一次写入 PRIMARY 选区的选区（见 `App::share_primary_selection`）；尚未写入时为 `None`。
    #[cfg(target_os = "linux")]
    pub(in crate::app) primary: Option<crate::app::selected::Picked>,
    /// 窗口是否仍处于启动时的遮蔽状态（见 `crate::windows::show_cloaked`）；第一帧提交后解除。
    #[cfg(windows)]
    pub(in crate::app) cloaked: bool,
    /// 窗口是否全屏，窗口大小改变时更新（见 `App::sync_fullscreen`）。全屏时应用绘制的标题栏
    /// 不显示窗口按钮，也不能拖动窗口或改变窗口大小。
    pub(in crate::app) fullscreen: bool,
    /// 为进入全屏临时还原了最大化窗口；退出全屏时取出并清零，以恢复最大化。
    #[cfg(windows)]
    pub(in crate::app) fullscreen_was_maximized: bool,
    /// 窗口是否置顶（见 `App::toggle_always_on_top`）。
    always_on_top: bool,
    /// 系统窗口四角的圆角半径（系统逻辑像素，不含界面缩放；顺序为左上、右上、右下、左下）。
    ///
    /// 由 `App::sync_window_corners` 更新；没有圆角或无法读取时为 0。
    pub(in crate::app) corner_radii: [f32; 4],
    /// 系统是否支持窗口圆角（见 `crate::windows::request_round_corners`），窗口创建时确定。
    #[cfg(windows)]
    pub(in crate::app) corners_supported: bool,
}

impl Default for WindowState {
    fn default() -> Self {
        Self {
            handle: None,
            controls: false,
            buttons: WindowControls::default(),
            focused: true,
            hidden: false,
            settings_only: false,
            frame: None,
            frame_due: None,
            persisted_frame: None,
            occluded: false,
            minimized: false,
            unseen_reclaim: UnseenReclaim::Visible,
            #[cfg(target_os = "macos")]
            hide_after_fullscreen: false,
            #[cfg(target_os = "macos")]
            published: None,
            #[cfg(target_os = "linux")]
            primary: None,
            #[cfg(windows)]
            cloaked: false,
            fullscreen: false,
            #[cfg(windows)]
            fullscreen_was_maximized: false,
            always_on_top: false,
            corner_radii: [0.0; 4],
            #[cfg(windows)]
            corners_supported: false,
        }
    }
}

/// 左右分栏：左边宽 `first`，`preview_left` 为真时预览在左边。
fn place_split_columns(l: &mut Layout, preview_left: bool, first: f32) {
    let (editor_width, shrink) = if preview_left {
        l.split = Rect::new(l.editor.x, l.editor.y, first, l.editor.h);
        let shift = first + 1.0;
        let width = l.editor.w - shift;
        l.editor.x += shift;
        l.gutter.x += shift;
        l.text.x += shift;
        if l.search.h > 0.0 {
            // 编辑区右边缘不变，横向空间不足时收窄查找条。
            let search_width = l.search.w.min(width - SCROLLBAR_HIT - 16.0);
            l.search.x += l.search.w - search_width;
            l.search.w = search_width;
        }
        (width, shift)
    } else {
        let shrink = l.editor.w - first;
        l.split = Rect::new(
            l.editor.x + first + 1.0,
            l.editor.y,
            shrink - 1.0,
            l.editor.h,
        );
        l.search.x -= shrink;
        (first, shrink)
    };
    l.editor.w = editor_width;
    l.text.w = (l.text.w - shrink).max(0.0);
}

/// 上下分栏：上边高 `first`，`preview_top` 为真时预览在上边。查找条随源代码一边的上边缘。
fn place_split_rows(l: &mut Layout, preview_top: bool, first: f32) {
    let height = if preview_top {
        l.split = Rect::new(l.editor.x, l.editor.y, l.editor.w, first);
        let shift = first + 1.0;
        for rect in [&mut l.editor, &mut l.gutter, &mut l.text] {
            rect.y += shift;
        }
        if l.search.h > 0.0 {
            l.search.y += shift;
        }
        l.editor.h - shift
    } else {
        let rest = l.editor.h - first;
        l.split = Rect::new(l.editor.x, l.editor.y + first + 1.0, l.editor.w, rest - 1.0);
        first
    };
    for rect in [&mut l.editor, &mut l.gutter, &mut l.text] {
        rect.h = height;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn after_paint_is_cleared_on_blur_and_occlusion() {
        let mut app = App::for_test(
            winc_editor::Editor::default(),
            winc_config::Config::default(),
        );
        app.frame.after_paint = Some(Box::new(|_| {}));
        app.focus_changed(false);
        assert!(app.frame.after_paint.is_none());

        app.frame.after_paint = Some(Box::new(|_| {}));
        app.set_occluded(true);
        assert!(app.frame.after_paint.is_none());
    }

    #[test]
    fn unseen_reclaim_releases_preview_bitmaps_after_delay() {
        use winc_preview::image::{Picture, Pixels, Source};

        let mut app = App::for_test(
            winc_editor::Editor::default(),
            winc_config::Config::default(),
        );
        // Without preview bitmaps, occlusion should not arm a background timer.
        app.set_occluded(true);
        assert_eq!(app.window.unseen_reclaim, UnseenReclaim::Visible);
        app.set_occluded(false);

        let pixels = Arc::new(Pixels {
            width: 2,
            height: 2,
            rgba: vec![255; 16],
        });
        let picture = Arc::new(Picture {
            width: 2,
            height: 2,
            format: "PNG",
            file_size: 16,
            source: Source::Raster(Pixels {
                width: 2,
                height: 2,
                rgba: vec![255; 16],
            }),
            transparent: false,
            density: 1,
        });
        let image_path = PathBuf::from("demo.png");

        app.preview.pdf.rendered.insert(0, Arc::clone(&pixels));
        app.preview.pdf.thumbs.insert(0, Arc::clone(&pixels));
        app.preview.markdown.images.insert(
            image_path.clone(),
            crate::app::preview::markdown::ImageSlot::Ready {
                width: 2,
                height: 2,
                density: 1,
                picture: Some(Arc::clone(&picture)),
                pixels: vec![Arc::clone(&pixels)],
                drawing: Vec::new(),
            },
        );
        app.preview.picture_cache = Some(crate::app::preview::images::PictureCache {
            doc: DocumentId(1),
            picture,
            sharp: None,
            base: Some(Pixels {
                width: 2,
                height: 2,
                rgba: vec![255; 16],
            }),
        });

        app.set_occluded(true);
        let deadline = match app.window.unseen_reclaim {
            UnseenReclaim::Pending(at) => at,
            other => panic!("expected Pending, got {other:?}"),
        };
        assert_eq!(
            app.unseen_reclaim_tick(deadline - Duration::from_secs(1)),
            Some(deadline)
        );
        assert!(!app.preview.pdf.rendered.is_empty());
        assert!(app.preview.picture_cache.is_some());

        // Becoming visible before the deadline cancels reclamation without dropping caches.
        app.set_occluded(false);
        assert_eq!(app.window.unseen_reclaim, UnseenReclaim::Visible);
        assert_eq!(
            app.unseen_reclaim_tick(deadline + Duration::from_secs(1)),
            None
        );
        assert!(!app.preview.pdf.rendered.is_empty());

        // Staying unseen past the deadline releases bitmaps while preserving Markdown slot dimensions.
        app.set_occluded(true);
        let deadline = match app.window.unseen_reclaim {
            UnseenReclaim::Pending(at) => at,
            other => panic!("expected Pending, got {other:?}"),
        };
        assert_eq!(app.unseen_reclaim_tick(deadline), None);
        assert_eq!(app.window.unseen_reclaim, UnseenReclaim::Reclaimed);
        assert!(app.preview.pdf.rendered.is_empty());
        assert!(app.preview.pdf.thumbs.is_empty());
        assert!(app.preview.picture_cache.is_none());
        assert!(matches!(
            app.preview.markdown.images.get(&image_path),
            Some(crate::app::preview::markdown::ImageSlot::Ready {
                width: 2,
                height: 2,
                picture: None,
                pixels,
                ..
            }) if pixels.is_empty()
        ));

        // Repeated occlusion events while already reclaimed do not re-arm the timer.
        app.set_occluded(true);
        assert_eq!(app.window.unseen_reclaim, UnseenReclaim::Reclaimed);
    }
}
