//! 事件循环：处理窗口事件和后台送回的事件，并安排下一次唤醒。

use winc_config::WindowFrame;

use super::placement::{
    DEFAULT_HEIGHT, DEFAULT_WIDTH, MIN_HEIGHT, MIN_WIDTH, place, place_default, place_settings,
    screens, window_position,
};
use super::*;

impl ApplicationHandler<UserEvent> for App {
    /// 在事件循环结束前保存会话状态；关闭窗口、`⌘Q`、程序坞中的「退出」都经由此处。
    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        self.prepare_exit();
    }

    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.handle.is_some() {
            return;
        }

        // 背景图层在创建窗口的同时生成，第一帧绘制时通常已经就绪。窗口大小按上次的估计，
        // 缩放系数按主屏幕的估计，图层的大小允许与实际所需的有出入。
        let expected =
            (self.state.window).map_or((DEFAULT_WIDTH, DEFAULT_HEIGHT), |w| (w.width, w.height));
        let screen = event_loop.primary_monitor();
        let scale = screen.map_or(1.0, |screen| screen.scale_factor() as f32);
        self.request_wallpaper(((expected.0 as f32, expected.1 as f32), scale));

        let (title, saved, frame, width, height, min_w, min_h) = if self.is_settings_window() {
            let zoom = self.zoom();
            let (min_w, min_h) = super::appearance::settings_window_min(zoom);
            let default = (
                (f64::from(winc_theme::SETTINGS_W) * f64::from(zoom)).round(),
                (f64::from(winc_theme::SETTINGS_H) * f64::from(zoom)).round(),
            );
            let saved = self.saved_window_frame();
            let parent = self.opening.parent_bounds.take();
            let screens = screens(event_loop);
            let (placed_frame, placed) =
                place_settings(saved, parent, default, (min_w, min_h), &screens);
            (
                winc_i18n::t!("settings-title").to_owned(),
                saved,
                placed_frame.map(|f| (f, placed.position)),
                placed.width,
                placed.height,
                min_w,
                min_h,
            )
        } else {
            let title =
                (self.window_title()).unwrap_or_else(|| winc_layout::PRODUCT_NAME.to_owned());
            let saved = self.saved_window_frame();
            // 从已有窗口打开的新窗口使用记录的大小（没有记录时使用默认大小），位置相对来源窗口向
            // 右下方偏移。偏移后的位置与记录的位置都按当前显示器校验，不在任何显示器上时由系统决定。
            let cascade = self.opening.cascade.take().map(|(at, scale)| WindowFrame {
                position: Some(at),
                scale,
                ..saved.unwrap_or(WindowFrame {
                    position: None,
                    width: DEFAULT_WIDTH,
                    height: DEFAULT_HEIGHT,
                    scale,
                    maximized: false,
                })
            });
            let frame = cascade.or(saved);
            let screens = screens(event_loop);
            let placed = frame.map_or_else(|| place_default(&screens), |f| place(&f, &screens));
            (
                title,
                saved,
                frame.map(|f| (f, placed.position)),
                placed.width,
                placed.height,
                MIN_WIDTH,
                MIN_HEIGHT,
            )
        };
        // 建窗口之前能定下的外观；X11、Wayland 上总能定下。
        let theme = forced_theme(&self.appearance.theme_choice).or_else(|| self.system_theme());
        let mut attributes = Window::default_attributes()
            .with_title(&title)
            .with_inner_size(LogicalSize::new(width, height))
            .with_min_inner_size(LogicalSize::new(min_w, min_h))
            .with_theme(theme)
            .with_visible(false);
        if let Some((frame, position)) = frame {
            // Windows 上窗口在遮蔽之后最大化（见下文 `show_cloaked`）。
            attributes = attributes.with_maximized(frame.maximized && cfg!(not(windows)));
            if let Some(at) = position {
                attributes = attributes.with_position(window_position(at, frame.scale));
            }
        }

        // 窗口按钮在顶栏两端的排布：Linux 上跟随桌面的设置（见 `crate::gnome`），其他平台都在右端。
        #[cfg(all(unix, not(target_os = "macos")))]
        if let Some(controls) = crate::gnome::current() {
            self.window.buttons = controls;
        }

        // 由应用绘制标题栏时不使用系统的边框和标题栏（见 `App::sync_title_bar`）。
        self.sync_title_bar();
        attributes = attributes.with_decorations(!self.window.controls);
        #[cfg(windows)]
        {
            use winit::platform::windows::{IconExtWindows, WindowAttributesExtWindows};
            // 图标由构建脚本嵌入可执行文件；窗口类没有默认图标，需要在此处指定。
            // 小图标（ICON_SMALL）与任务栏图标（ICON_BIG）按各自系统尺寸分别加载，避免任务管理器拉伸。
            let small = crate::windows::small_icon_size()
                .and_then(|size| winit::window::Icon::from_resource(1, Some(size)).ok());
            let large = winit::window::Icon::from_resource(1, None).ok();
            if let Some(icon) = small.or_else(|| large.clone()) {
                attributes = attributes.with_window_icon(Some(icon));
            }
            if let Some(icon) = large {
                attributes = attributes.with_taskbar_icon(Some(icon));
            }
            // 文件由窗口自己的放下目标接收（见 `crate::windows::FileDrop`）。
            attributes = attributes.with_drag_and_drop(false);
        }
        // Wayland 的 app_id 和 X11 的 WM_CLASS 取自窗口名称，需与桌面项 `winc.desktop` 一致：
        // 任务栏、停靠栏据此找到图标并归组，窗口规则据此匹配。未设置时 Wayland 不上报 app_id。
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            use winit::platform::startup_notify::WindowAttributesExtStartupNotify;
            use winit::platform::wayland::WindowAttributesExtWayland;
            use winit::platform::x11::ActiveEventLoopExtX11;
            attributes = attributes.with_name("winc", "winc");
            // X11 的停靠栏找不到桌面项（AppImage 不安装桌面项）时显示窗口自身的图标。Wayland 上
            // 图标只由桌面项按 app_id 提供，不设置，也就不必解码。
            if event_loop.is_x11()
                && let Some(icon) = super::window_icon::window_icon()
            {
                attributes = attributes.with_window_icon(Some(icon));
            }
            // 激活令牌：Wayland 上新窗口凭该令牌切换到前台，X11 上凭该令牌结束启动通知。
            if let Some(token) = self.opening.activation.take() {
                attributes = attributes.with_activation_token(token);
            }
        }
        #[cfg(target_os = "macos")]
        {
            use winit::platform::macos::WindowAttributesExtMacOS;
            attributes = attributes
                .with_titlebar_transparent(true)
                .with_title_hidden(true)
                .with_fullsize_content_view(true);
        }

        let window = match event_loop.create_window(attributes) {
            Ok(window) => Arc::new(window),
            Err(e) => {
                eprintln!("winc: 无法创建窗口：{e}");
                self.give_up_window(event_loop);
                return;
            }
        };

        #[cfg(target_os = "macos")]
        {
            crate::macos::keep_title_bar_drags(&window);
            self.ime.context = crate::macos::hook_text_input(&window, self.link.proxy.clone());
            crate::macos::expose_selection(&window);
        }
        // 命中测试回调须在窗口显示之前安装。窗口遮蔽期间显示并最大化，第一帧在用户看到窗口之前
        // 画好，提交后解除遮蔽（见 `App::redraw`）。
        #[cfg(windows)]
        {
            // 系统设置变化时经窗口自己的代理通知应用，没有代理时不通知。
            let proxy = self.link.proxy.clone();
            let theme_changed = Box::new(move |theme| {
                if let Some(proxy) = &proxy {
                    let _ = proxy.send_event(UserEvent::SystemThemeChanged(theme));
                }
            });
            let proxy = self.link.proxy.clone();
            let new_file = Box::new(move || {
                if let Some(proxy) = &proxy {
                    let _ = proxy.send_event(UserEvent::TitleBarNewFile);
                }
            });
            self.input.touch.window_input = crate::windows::WindowInput::new(
                &window,
                self.window.controls,
                theme_changed,
                new_file,
            );
            self.input.touch.file_drop = (self.link.proxy.clone())
                .and_then(|proxy| crate::windows::FileDrop::attach(&window, proxy));
            // 同时把窗口的圆角偏好设为圆角：标题栏由应用绘制时，系统默认不一定绘制圆角。
            self.window.corners_supported = crate::windows::request_round_corners(&window);
            crate::windows::keep_shadow(&window, self.window.controls);
            let maximized = frame.is_some_and(|(frame, _)| frame.maximized);
            self.window.cloaked = crate::windows::show_cloaked(&window, maximized);
        }

        // 窗口初始即为最大化时无法测量还原后的大小，先使用记录的大小。
        self.window.frame = saved;

        // 测量时窗口透明且鼠标点击穿透，必须在显示之前设置，保证没有任何一帧可见。
        #[cfg(target_os = "macos")]
        if self.frame.bench.silent() {
            crate::macos::make_invisible(&window);
        }

        // macOS 上没有固定主题时，窗口建好后才能查询系统外观。Windows、X11、Wayland 上建窗口之前
        // 就已定下。
        let theme = theme.or_else(|| window.theme()).unwrap_or(Theme::Dark);
        self.palette = self.theme_palette(theme == Theme::Dark);

        let [_, _, terminal] = font_specs(&self.config);

        // 配置中的字体找不到或无法绘制时仍使用默认字体启动，并提示用户；否则手动修改配置时写错
        // 字体名，用户只能看到设置未生效而不知道原因。仅在配置了字体时才解析字体。
        // 列表中的字体逐个检查，提示第一个不可用的；终端字体与编辑区字体相同时不重复提示。
        let missing: Vec<String> = [
            ("editor.font", &self.config.editor_font, true),
            ("ui.font", &self.config.ui_font, true),
            (
                "terminal.font",
                &self.config.terminal_font,
                !terminal.is_empty(),
            ),
            ("markdown.font", &self.config.markdown_font, true),
        ]
        .into_iter()
        .filter(|&(_, _, own)| own)
        .filter_map(|(key, value, _)| {
            let (_, name, _) = unusable_font(value)?;
            Some(winc_i18n::t!(
                "workspace-font-missing-item",
                key = key,
                name = name
            ))
        })
        .collect();

        let fonts = self.frame.fonts.clone();
        let renderer =
            match Renderer::with_font_system(window.clone(), self.palette.frame_bg, fonts) {
                Ok(renderer) => renderer,
                Err(e) => {
                    eprintln!("winc: 无法初始化渲染：{e}");
                    self.give_up_window(event_loop);
                    return;
                }
            };

        #[cfg(test)]
        let renderer = FrameRenderer::unpooled(renderer);
        self.frame.renderer = Some(renderer);
        self.window.handle = Some(window.clone());
        // 同步快捷方式的 `System.AppUserModel.ID`，并清理旧版自定义图标残留。
        #[cfg(windows)]
        if let Some(dir) = self.store.state_path.as_deref().and_then(Path::parent) {
            crate::windows::sync_shortcut_icon(dir);
        }
        self.start_setup_intro();
        self.note_window_frame();
        self.update_ime_area();
        #[cfg(target_os = "macos")]
        {
            let proxy = self.link.proxy.clone();
            self.link.traffic_lights = crate::macos::TrafficLights::new(
                &window,
                // 这三个按钮在卡片顶部的顶栏里垂直居中：顶栏上方有 `ISLAND_MARGIN` 的留白，
                // 按钮按高度为留白两倍加顶栏高度的区域居中。
                f64::from(2.0 * winc_theme::ISLAND_MARGIN + winc_theme::TOP_BAR),
                f64::from(winc_theme::TRAFFIC_LIGHT_LEFT),
                move || {
                    if let Some(proxy) = &proxy {
                        let _ = proxy.send_event(UserEvent::TrafficLightsMoved);
                    }
                },
            );
        }
        self.sync_zoom();
        self.sync_window_corners();
        self.place_traffic_lights();
        // 在窗口显示后询问：提示框依附于窗口。
        #[cfg(target_os = "macos")]
        if let Some(proxy) = &self.link.proxy {
            let _ = proxy.send_event(UserEvent::OfferMoveToApplications);
        }
        self.install_system_hooks();
        // 启动时恢复的目录在事件循环创建之前打开，此时才能开始监视、读取运行配置和恢复终端、
        // 辅助栏、侧栏。
        self.refresh_exclude();
        self.watch_folder();
        self.watch_extra_folders();
        self.load_run_configs_for_window();
        self.restore_terminal_for_window();
        self.restore_aux_for_window();
        self.restore_sidebar_for_window();

        // 开启「保存时格式化」时，启动后在后台预先读取用户 shell 的环境，避免第一次 `⌘S` 时等待；
        // 读取耗时取决于用户 shell 初始化脚本的速度。测量时不读取，避免干扰启动测量。
        if self.config.format_on_save == Some(true) && !self.frame.bench.silent() {
            self.format.formatter.prepare(|| {});
        }

        if self.editor.active.is_none()
            && self.editor.workspace.is_some()
            && self.panels.sidebar.visible
        {
            self.set_focus(Focus::Tree);
        }

        self.announce_readonly();

        if !missing.is_empty() {
            let fonts = missing.join(winc_i18n::t!("workspace-list-separator"));
            let message = match winc_keymap::shortcut(winc_keymap::Action::Settings) {
                Some(key) => winc_i18n::t!("workspace-font-missing-key", fonts = fonts, key = key),
                None => winc_i18n::t!("workspace-font-missing", fonts = fonts),
            };
            eprintln!("winc: {message}");
            self.notify(NoticeKind::Warning, message);
        }

        self.relayout();
        // 恢复的视口可以不包含光标；命令行指定的位置由首帧的 run_when_loaded 定位。
        self.clamp_scroll();

        // 先在尚未显示（Windows 上为遮蔽）的窗口上绘制第一帧，再显示窗口，避免出现一帧白屏。
        self.redraw();
        #[cfg(windows)]
        self.sync_window_input();

        #[cfg(target_os = "macos")]
        if self.frame.bench.silent() {
            // 测量时窗口显示但不抢占焦点（窗口已设为透明）。
            crate::macos::show_without_focus(&window);
        } else {
            window.set_visible(true);
        }
        #[cfg(not(target_os = "macos"))]
        window.set_visible(true);
        // X11 上有的窗口管理器忽略窗口显示之前的最大化请求，显示之后再请求一次。
        #[cfg(all(unix, not(target_os = "macos")))]
        if frame.is_some_and(|(frame, _)| frame.maximized) {
            window.set_maximized(true);
        }
        if std::mem::take(&mut self.opening.fullscreen) {
            self.enter_fullscreen();
        }

        // 显示链接绑定窗口所在的屏幕，因此在窗口显示之后才创建。
        #[cfg(target_os = "macos")]
        {
            let redraw = window.clone();
            self.frame.display_link =
                crate::macos::DisplayLink::new(&window, move || redraw.request_redraw());
        }
        #[cfg(windows)]
        {
            let shown = window.clone();
            let redraw = window.clone();
            self.frame.display_link = crate::windows::DisplayLink::new(
                move || super::window::frame_interval(&shown),
                move || {
                    redraw.request_redraw();
                },
            );
        }

        window.request_redraw();
    }

    fn user_event(&mut self, _event_loop: &ActiveEventLoop, event: UserEvent) {
        self.handle_event(event);
        self.finish_input_event();
    }

    fn window_event(&mut self, _event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        self.handle_window_event(event);
        self.finish_input_event();
    }
}

impl App {
    /// 把本会话的窗口（句柄、渲染器、显示链接和系统输入）交给 `other`，本会话留在后台继续运行。
    pub(crate) fn lend_window_to(&mut self, other: &mut App) {
        std::mem::swap(&mut self.window, &mut other.window);
        self.window.focused = false;
        other.frame.renderer = self.frame.renderer.take();
        #[cfg(any(target_os = "macos", windows))]
        {
            other.frame.display_link = self.frame.display_link.take();
        }
        other.frame.frame_interval = self.frame.frame_interval;
        other.frame.fonts = self.frame.fonts.clone();
        self.frame.next_frame = None;
        self.frame.dirty = false;
        self.input.touch.lend_window_to(&mut other.input.touch);
        // 外观跟着窗口走：后台期间主题、字体可能已经变了。
        other.palette = std::sync::Arc::clone(&self.palette);
        other.fonts = self.fonts.clone();
        other.metrics = self.metrics.clone();
        other.appearance.theme_choice = self.appearance.theme_choice;
        other.reattach_window();
    }

    /// 接管窗口后按窗口当前的大小、缩放和外观重新排版并重绘。
    pub(crate) fn reattach_window(&mut self) {
        if let Some(renderer) = self.frame.renderer.as_mut() {
            renderer.resize();
        }
        self.sync_zoom();
        self.measure_fonts();
        self.sync_fullscreen();
        self.sync_window_corners();
        self.place_traffic_lights();
        self.relayout();
        self.clamp_scroll();
        if let Some(title) = self.window_title() {
            self.set_window_title(&title);
        } else {
            self.set_window_title(crate::layout::PRODUCT_NAME);
        }
        self.frame.dirty = true;
        if let Some(window) = self.window.handle.clone() {
            window.request_redraw();
        }
    }

    /// 新会话接管窗口后，补做窗口创建时对当前目录的监视、运行配置、终端和侧栏恢复。
    pub(crate) fn finish_session_attach(&mut self) {
        self.watch_folder();
        self.watch_extra_folders();
        self.load_run_configs_for_window();
        self.restore_terminal_for_window();
        self.restore_aux_for_window();
        self.restore_sidebar_for_window();
        if self.editor.active.is_none()
            && self.editor.workspace.is_some()
            && self.panels.sidebar.visible
        {
            self.set_focus(Focus::Tree);
        }
        self.announce_readonly();
        if let Some(title) = self.window_title() {
            self.set_window_title(&title);
        } else {
            self.set_window_title(crate::layout::PRODUCT_NAME);
        }
        self.relayout();
        self.clamp_scroll();
        self.frame.dirty = true;
        if let Some(window) = self.window.handle.clone() {
            window.request_redraw();
        }
    }

    /// 事件处理完后更新焦点及输入法上下文，供下一次按键查询。
    fn finish_input_event(&mut self) {
        self.settle_focus();
        #[cfg(target_os = "macos")]
        self.update_input_context();
    }

    /// 处理窗口事件 `event`。
    fn handle_window_event(&mut self, event: WindowEvent) {
        if matches!(
            event,
            WindowEvent::KeyboardInput { .. }
                | WindowEvent::Ime(_)
                | WindowEvent::MouseInput {
                    state: ElementState::Pressed,
                    ..
                }
        ) {
            self.notice_focus_from_input();
        }
        // 本事件返回后 winit 按指定的大小调整窗口，大小须在此指定。
        #[cfg(windows)]
        if let WindowEvent::ScaleFactorChanged {
            scale_factor,
            inner_size_writer,
        } = &event
        {
            self.rescale_window(*scale_factor, inner_size_writer.clone());
        }
        match event {
            WindowEvent::CloseRequested => self.request_close_window(),
            WindowEvent::RedrawRequested => self.redraw(),
            WindowEvent::Moved(_) => {
                // 窗口移动后，此前的按下不再参与顶栏双击的判定。触摸拖动窗口时系统接管输入，
                // 抬手事件可能不再送达，因此在此结束触摸。
                self.pointer.title_click = None;
                self.cancel_touch();
                self.window_frame_changed();
            }
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
                self.cancel_touch();
                self.window_frame_changed();
                #[cfg(windows)]
                let restoring = self.window.minimized && matches!(event, WindowEvent::Resized(_));
                // 最小化时尺寸为 0：保留此前的排版，还原时按实际尺寸重新排版。
                if self.note_minimized() {
                    return;
                }
                // 缩放比例改变时窗口的大小仍是原来的，winit 随后设定新的大小并发出 `Resized`，等到
                // 两者一致时再排版。最大化和全屏的窗口大小不变，没有随后的 `Resized`。
                #[cfg(windows)]
                if matches!(event, WindowEvent::ScaleFactorChanged { .. })
                    && self.window.handle.as_ref().is_some_and(|window| {
                        !window.is_maximized() && window.fullscreen().is_none()
                    })
                {
                    return;
                }
                // 按过小的尺寸画出的一帧会在新的大小生效前被系统拉伸到整个窗口，等新的大小再画。
                #[cfg(windows)]
                if restoring && self.ensure_restored_size() {
                    return;
                }
                let prev_w = self.layout.window.w;
                let rescaled = self.frame.renderer.as_mut().is_some_and(|renderer| {
                    let before = renderer.scale();
                    renderer.resize();
                    renderer.scale() != before
                });
                if rescaled {
                    self.measure_fonts();
                }
                let next_w = self
                    .frame
                    .renderer
                    .as_ref()
                    .map_or(prev_w, |renderer| renderer.logical_size().0);
                self.note_window_resize(prev_w, next_w, Instant::now());
                self.sync_fullscreen();
                self.sync_window_corners();

                // 先摆放窗口控制按钮，布局按其本次的位置计算。
                self.place_traffic_lights();
                self.relayout();
                self.clamp_scroll();
                // 缩放时窗口大小每改变一帧，winit 同步发出该事件，新的窗口大小随这一帧的 Core
                // Animation 事务提交。在此同步绘制，新画面在同一事务中提交；只标记待重绘则绘制推迟
                // 到之后的事件循环，其间显示固定在左上角的上一帧画面。
                self.request_redraw();
                // Wayland 上改由随后的 `RedrawRequested` 绘制：它在合成器发出帧回调之后才送达，
                // 窗口被遮挡时不会在这里等合成器释放缓冲。
                if !self.waits_for_callback() {
                    self.redraw();
                }
            }
            WindowEvent::ThemeChanged(theme) => self.system_theme_changed(theme),
            WindowEvent::Focused(focused) => {
                // 窗口在文件对话框打开期间被激活（任务栏、Alt+Tab）：对话框回到前台。
                #[cfg(windows)]
                if focused && let Some(window) = &self.window.handle {
                    crate::windows::raise_file_dialog(window);
                }
                #[cfg(all(unix, not(target_os = "macos")))]
                if let Some(window) = &self.window.handle {
                    crate::x11::xim::focus(window, focused);
                }
                // winit 0.30 在 macOS 上可能先送达 `Focused(true)`，再送达创建窗口时排队的
                // `Focused(false)`，此后直到再次切换应用才有 `Focused(true)`：以窗口当前是否为
                // 键盘窗口为准。
                #[cfg(target_os = "macos")]
                let focused = self
                    .window
                    .handle
                    .as_ref()
                    .map_or(focused, |w| w.has_focus());
                self.focus_changed(focused);
            }
            // 窗口被完全遮挡、最小化或移到其他桌面时同样视为后台，恢复时按焦点状态处理。
            // 完全不可见时不绘制，并将呈现缓冲标记为可清除（打开多个窗口时只有可见窗口占用缓冲）；
            // 重新可见时立即重绘一帧。测量时窗口透明，系统将其视为不可见，此时仍然绘制。
            WindowEvent::Occluded(occluded) => {
                if occluded {
                    self.cancel_touch();
                }
                self.update_foreground(!occluded && self.window.focused);
                self.set_occluded(occluded);
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                self.modifiers_changed(modifiers.state());
                let pressed = winit::keyboard::ModifiersKeyState::Pressed;
                self.pointer.option_side = (
                    modifiers.lalt_state() == pressed,
                    modifiers.ralt_state() == pressed,
                );
                if self.terminal.primary.open
                    || self.terminal.other.open
                    || self.terminal_in_editor()
                {
                    self.update_terminal_link();
                }
                self.update_text_link();
                self.text_drag_modifiers_changed();
                // 按住主修饰键时行尾追溯标注变为链接。
                if matches!(self.pointer.hover, Hover::InlineBlame(_)) {
                    self.update_cursor_icon();
                    self.request_redraw();
                }
                self.tab_switch_modifiers();
                // 拖动文字时按下、松开复制键，指针在移动与复制之间切换。
                if self.text_drop().is_some() {
                    self.update_cursor_icon();
                }
                // 按住 `⌥` 时分支选择器中的「拉取」变为「拉取并变基」，提交按钮变为「提交并推送」。
                if (self.overlays.picker.open && self.picker_has_actions()) || self.commit_shown() {
                    self.request_redraw();
                }
                // 拖动文件树项时按下、松开 `⌥` 在移动与复制之间切换，放置目标和拖动卡片随之更新。
                if self.tree_dragging().is_some() {
                    let (x, y) = self.pointer.mouse;
                    self.drag_tree_item(x, y);
                }
            }
            WindowEvent::KeyboardInput {
                event,
                is_synthetic: false,
                ..
            } => {
                #[cfg(all(unix, not(target_os = "macos")))]
                if let Some(window) = self.window.handle.clone() {
                    let forwarded = crate::x11::xim::key(&window, &event, self.pointer.modifiers);
                    self.poll_xim();
                    if forwarded {
                        return;
                    }
                }
                // 以输入法在按键时直接提交的文字（如拼音输入法下的中文标点）代替按键本身的字符。
                #[cfg(target_os = "macos")]
                let event = crate::macos::with_inserted_text(event);
                self.on_key(&event);
            }
            WindowEvent::Ime(ime) => self.on_ime(ime),
            WindowEvent::Touch(touch) => self.on_touch(touch),
            // 有接触点时指针位置由接触点决定；由触摸提升的鼠标事件不得再次触发点击或改变拖动目标。
            WindowEvent::CursorMoved { .. }
            | WindowEvent::CursorLeft { .. }
            | WindowEvent::MouseInput { .. }
            | WindowEvent::MouseWheel { .. }
                if self.touch_blocks_mouse() => {}
            // 窗口在光标所在位置被其他窗口遮挡时不响应移动，悬停状态按光标离开处理。
            WindowEvent::CursorMoved { .. } if !self.under_cursor() => self.cursor_left(),
            WindowEvent::CursorMoved { position, .. } => {
                self.frame.frame_log.pointer_moved();
                self.pointer.cursor_inside = true;
                let scale = self
                    .frame
                    .renderer
                    .as_ref()
                    .map_or(1.0, |renderer| renderer.scale());
                self.on_mouse_move(position.x as f32 / scale, position.y as f32 / scale);
            }
            WindowEvent::CursorLeft { .. } => self.cursor_left(),
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button,
                ..
            } => self.on_mouse_down(button),
            WindowEvent::MouseInput {
                state: ElementState::Released,
                button,
                ..
            } => self.on_mouse_up(button),
            WindowEvent::MouseWheel { delta, phase, .. } => self.on_wheel_event(delta, phase),
            WindowEvent::PinchGesture { delta, .. } => self.pinch(delta as f32),
            WindowEvent::HoveredFile(_) => self.hover_file(),
            WindowEvent::HoveredFileCancelled => self.end_file_hover(),
            WindowEvent::DroppedFile(path) => self.drop_file(&path),
            #[cfg(all(unix, not(target_os = "macos")))]
            WindowEvent::ActivationTokenDone { serial, token } => {
                self.activation_token_done(serial, token);
            }
            _ => {}
        }
    }
}

impl App {
    /// 把焦点移到 `focus`，并核对焦点与输入框的对应。
    ///
    /// `App` 的实际焦点只在这里改写，绘制后台窗格时临时隐藏。
    pub(in crate::app) fn set_focus(&mut self, focus: Focus) {
        self.focus = focus;
        self.settle_focus();
    }

    /// 绘制后台窗格时隐藏光标。临时的绘制状态不能触发失焦处理，否则会提交前台正在输入的名字。
    pub(in crate::app) fn draw_background_pane(&mut self, draw: impl FnOnce(&mut App)) {
        let focus = std::mem::replace(&mut self.focus, Focus::Tree);
        self.panes.drawing_background = true;
        draw(self);
        self.panes.drawing_background = false;
        self.focus = focus;
    }

    /// 核对焦点与输入框，两者必须对应：开着的输入框持有焦点，持有焦点的输入框仍然开着。
    ///
    /// 焦点移走时，文件树里输入名字的一行和终端标签的改名框随之收尾；输入框已不在时，焦点
    /// 回到文件树和终端。日志已不显示时，日志的输入框把焦点交还编辑区。每个事件处理完之后
    /// 也核对一次，兜住后台任务的完成。焦点离开编辑区时，插件命令输出的卡片随之收起。
    pub(in crate::app) fn settle_focus(&mut self) {
        if self.panels.name_input.is_some() && !self.name_input_holds_focus() {
            self.finish_name_input();
        }
        if self.terminal.rename.is_some() && self.focus != Focus::TerminalRename {
            self.finish_terminal_rename(true);
        }
        if self.tabs.rename.is_some() && self.focus != Focus::TabRename {
            self.finish_tab_rename(true);
        }
        let prompt = self.panels.name_input.is_some() || self.bars.goto_input.is_some();
        if self.focus == Focus::Prompt && !prompt {
            self.focus = Focus::Tree;
        }
        if self.focus == Focus::TerminalRename && self.terminal.rename.is_none() {
            self.focus = Focus::Terminal;
        }
        if matches!(self.focus, Focus::LogFilter | Focus::LogBranchSearch) && !self.log_active() {
            self.focus = Focus::Editor;
        }
        self.settle_command_popup();
        self.sync_ime_focus_change();
    }

    /// 按下的修饰键变为 `state`：按下新的修饰键时收起悬停卡片，指针在语言提示卡片上或其中有
    /// 选区时保留。
    pub(in crate::app) fn modifiers_changed(&mut self, state: winit::keyboard::ModifiersState) {
        if !state.difference(self.pointer.modifiers).is_empty() && !self.lsp_tip_held() {
            self.dismiss_hover_card();
        }
        self.pointer.modifiers = state;
    }

    /// 窗口获得或失去焦点时的处理：光标闪烁、检查磁盘上的改动、自动保存等。
    pub(in crate::app) fn focus_changed(&mut self, focused: bool) {
        self.window.focused = focused;
        // 其他窗口可能改过候选窗的位置，下一帧重新设置。
        self.ime.last_area = None;
        if !focused && self.plugins.is_some() {
            self.page_interaction(None);
            self.report_page_focus();
        }
        self.update_foreground(focused);
        // 离开窗口时停止录制按键，菜单项的快捷键随之恢复，不影响别的窗口和应用。
        if !focused {
            self.cancel_touch();
            self.set_recording(false);
            self.frame.after_paint = None;
        }

        if focused {
            self.check_disk();
            self.reset_blink();
            self.terminal_window_focused();
            // 其他 winc 窗口可能修改了最近列表，重新读取后开始页和项目菜单显示最新内容。
            self.reload_state();
            self.refresh_plugin_secrets();
        } else {
            self.cancel_chord();
            self.dismiss_command_popup();
            // 离开窗口时关掉窗口内画出来的菜单：回来时它已经不对应当前看到的位置。
            self.dismiss_popup();
            self.close_tab_switch();
            self.auto_save_all();
            #[cfg(target_os = "macos")]
            self.withdraw_selection();
            // Vim 的历史与大写标记随之写入状态文件，进程意外中止时不丢失本次运行的内容。
            self.vim_persist();
            self.window.session_due = true;
            self.hand_tree_drag_out();
            self.drop_drags();
        }

        self.request_redraw();
    }

    /// 收到按键、输入法或鼠标按下时调用：记为失去焦点而系统窗口其实持有焦点时，按获得焦点
    /// 处理。
    ///
    /// 这些输入只发给持有焦点的窗口。系统的焦点事件缺失或顺序颠倒时（见 `Focused` 的处理），
    /// 窗口会一直按失去焦点处理，编辑区不显示光标。没有系统窗口时按持有焦点处理。
    pub(in crate::app) fn notice_focus_from_input(&mut self) {
        let key = self.window.handle.as_ref().is_none_or(|w| w.has_focus());
        if !self.window.focused && key {
            self.focus_changed(true);
        }
    }

    /// 处理送回事件循环的事件 `event`。
    ///
    /// 提示框由窗口自行绘制时，选中按钮的事件同样直接交给此处。
    pub(in crate::app) fn handle_event(&mut self, event: UserEvent) {
        match event {
            UserEvent::ThemeImportReady => self.finish_theme_import(),
            UserEvent::FontSamplesRead => self.request_redraw(),
            UserEvent::Picked(kind, path) => self.on_picked(kind, path),
            UserEvent::PluginFiles(ask, result) => self.plugin_files_picked(&ask, result),
            UserEvent::ProjectIconSaved(result) => self.project_icon_saved(result),
            UserEvent::BrowserOpened(result, dirty) => self.browser_opened(result, dirty),
            UserEvent::TerminalLinkResolved(path, is_dir) => {
                self.open_terminal_resolved(path, is_dir);
            }
            UserEvent::ProjectConfigReady(path, result) => {
                self.project_config_ready(path, result);
            }
            #[cfg(all(unix, not(target_os = "macos")))]
            UserEvent::PickFailed(kind, error) => self.pick_failed(kind, error.as_deref()),
            UserEvent::Searched => {
                self.poll_global();
                if self.search_dialog.preview.is_loading()
                    || self.overlays.picker.preview.0.is_loading()
                {
                    self.request_redraw();
                }
            }
            UserEvent::Definitions => {
                self.poll_definitions();
                self.poll_lsp_places();
            }
            UserEvent::Lsp(wake) => self.poll_lsp(Some(wake)),
            UserEvent::LspTask(task) => self.lsp_task(*task),
            UserEvent::LspInstallChecked(result) => self.lsp_installed(&result),
            UserEvent::ConfigChecked(id, checked) => self.config_checked(id, checked, false),
            UserEvent::ConfigReread(reread) => self.config_reread(*reread),
            UserEvent::FilesChanged => self.files_changed(),
            UserEvent::GitQuestion => self.poll_git_questions(),
            UserEvent::RemoteQuestion => self.poll_remote_questions(),
            UserEvent::CopyError(text) => self.set_clipboard(text, false),
            UserEvent::RemoteStage => self.remote_stage_changed(),
            UserEvent::RemoteHealth => self.request_redraw(),
            UserEvent::RemoteClosed(target) => self.remote_closed(&target),
            UserEvent::PortForwarded(done) => self.port_forwarded(*done),
            UserEvent::RemoteShells => {
                self.relayout();
                self.request_redraw();
            }
            UserEvent::ReleaseNotes(notes) => self.show_release_notes(notes),
            done @ (UserEvent::GitStatus
            | UserEvent::GitContent
            | UserEvent::GitCombined
            | UserEvent::GitCommit
            | UserEvent::GitBase
            | UserEvent::GitOperated
            | UserEvent::TerminalEnvironment
            | UserEvent::RemoteConnected
            | UserEvent::RemoteListed
            | UserEvent::VimPathsListed
            | UserEvent::FolderListed
            | UserEvent::LinkFolderListed
            | UserEvent::WatcherStarted
            | UserEvent::FormatPlanned
            | UserEvent::ToolsPlanned
            | UserEvent::FileWorked
            | UserEvent::GitMergeSides
            | UserEvent::GitLog
            | UserEvent::GitBlame
            | UserEvent::Latex
            | UserEvent::Reread
            | UserEvent::TreeScanned
            | UserEvent::RunConfigsLoaded
            | UserEvent::ProjectConfigRead
            | UserEvent::ProjectIconRead
            | UserEvent::TabsResolved(..)
            | UserEvent::TabsPrepared
            | UserEvent::Saved
            | UserEvent::Loaded
            | UserEvent::HexCopied
            | UserEvent::Counted
            | UserEvent::BackedUp
            | UserEvent::Replaced
            | UserEvent::Wrapped
            | UserEvent::Compared
            | UserEvent::FilesCompared
            | UserEvent::RelatedFound) => self.finished(done),
            UserEvent::Rediffed => self.poll_rediffs(),
            UserEvent::HexFetched => self.request_redraw(),
            UserEvent::Outline => self.poll_outline(),
            UserEvent::GitRollback(paths, to) => self.git_rollback(paths, to),
            UserEvent::GitResolveConflicts(root, paths, side) => {
                self.resolve_conflicts(root, paths, side);
            }
            UserEvent::GitDiscardChecked(paths) => self.git_discard_checked(paths),
            UserEvent::GitSkip => {
                self.run_branch_command(crate::app::input::context_menu::MenuCommand::GitSkip);
            }
            UserEvent::GitAbort => {
                self.run_branch_command(crate::app::input::context_menu::MenuCommand::GitAbort);
            }
            UserEvent::GitSwitchBranch(branch, stash) => self.switch_branch(branch, stash),
            UserEvent::GitForcePush => self.run_git_sync(true),
            UserEvent::GitForcePushDialog => self.submit_forced_push(),
            UserEvent::GitCommitTodo(ok) => self.todo_confirmed(ok),
            UserEvent::GitPushConfirmed(intent, never) => self.push_confirmed(intent, never),
            UserEvent::GitShowLog => self.git_show_log(),
            UserEvent::GitOutput => self.refresh_git_output(),
            UserEvent::GitProgress => self.clone_progressed(),
            UserEvent::GitCommitStageAll(ok, never) => self.stage_all_confirmed(ok, never),
            UserEvent::GitCommitUnmarked(agreed) => self.unmarked_confirmed(agreed),
            UserEvent::GitCommitAndPush(stages) => {
                self.agree_stage_all(stages);
                self.git_commit_and_push();
            }
            UserEvent::GitCommitAndSync(stages) => {
                self.agree_stage_all(stages);
                self.git_commit_and_sync();
            }
            UserEvent::GitUndoCommit => self.undo_last_commit(),
            UserEvent::ReplaceAllConfirmed(total) => self.replace_all_confirmed(total),
            UserEvent::RunApproved(plan) => self.approved_run(plan.0, plan.1),
            UserEvent::Debug => self.poll_debug(),
            UserEvent::DebugApproved(entry) => self.approved_debug(*entry),
            UserEvent::DebugDrafted(drafted) => self.debug_drafted(&drafted),
            UserEvent::DebugDraftApproved(draft) => self.add_debug_draft(*draft),
            UserEvent::DebugDraftAdded(added) => self.debug_draft_added(&added),
            UserEvent::TerminalClose(id, whole) => self.confirmed_terminal_close(id, whole),
            UserEvent::TerminalRestart(id) => self.confirmed_terminal_restart(id),
            UserEvent::PythonEnvironment(venv, load) => {
                self.answered_python_environment(venv, load)
            }
            UserEvent::ShellCommandDone(done) => self.shell_command_done(done),
            UserEvent::TerminalShells(shells) => {
                self.terminal.shells = shells;
                self.request_redraw();
            }
            UserEvent::TerminalPaste(id, text) => self.confirmed_terminal_paste(id, text),
            UserEvent::TerminalUploaded(id, result) => self.terminal_uploaded(id, result),
            UserEvent::TerminalImageSaved(id, result) => self.terminal_image_saved(id, result),
            UserEvent::TerminalQuit(ok) => match self.closing.confirming.take() {
                Some(request) if ok => self.request_close(request),
                Some(CloseRequest::Quit) => super::closing::quit_abandoned(),
                _ => {}
            },
            UserEvent::CloseConfirmed(ok) => self.close_confirmed(ok),
            UserEvent::ClearRecent => self.clear_recent(),
            UserEvent::RecentChecked(change) => self.change_recent(change),
            UserEvent::StateStored(request, state, lsp_ticket) => {
                self.state_stored(request, *state, lsp_ticket);
            }
            UserEvent::LatexRc(approved) => {
                let (doc, dir, text) = *approved;
                self.latex_rc_approved(doc, &dir, &text);
            }
            UserEvent::GitLogConfirmed(root, op) => {
                if self.git.root.as_ref() == Some(&root) {
                    self.run_log_confirmed(op);
                }
            }
            UserEvent::GitRestoreFile(root, rev, path) => self.restore_file_from(root, rev, path),
            UserEvent::GitRemoveWorktree(path, branch) => self.remove_worktree_now(&path, branch),
            UserEvent::GitOpenWorktree(path, new, remember) => {
                self.open_worktree_chosen(&path, new, remember);
            }
            UserEvent::FolderDropAsk(path, into) => self.ask_folder_drop(&path, into),
            UserEvent::FolderDropped(path, into, add, remember) => {
                self.folder_drop_chosen(&path, into, add, remember);
            }
            UserEvent::Indexed => self.picker_indexed(),
            UserEvent::QuitRequested => self.ask_quit(),
            UserEvent::SaveChoice(choice) => self.answer_save_prompt(choice),
            UserEvent::Overwrite(id, choice) => self.answer_overwrite(id, choice),
            UserEvent::PluginCommandOverwrite(id, choice) => {
                self.answer_plugin_command_overwrite(id, choice);
            }
            UserEvent::PluginCommandConfirmed(run) => self.answer_plugin_command_confirm(run),
            UserEvent::PluginNearest(done) => {
                self.receive_plugin_nearest(*done);
            }
            UserEvent::PluginRequires(done) => {
                self.receive_plugin_requires(*done);
            }
            #[cfg(windows)]
            UserEvent::FileDrag(drag) => match drag {
                crate::windows::FileDrag::Hovered => self.hover_file(),
                crate::windows::FileDrag::Cancelled => self.end_file_hover(),
                crate::windows::FileDrag::Dropped(paths, at) => self.drop_files(&paths, at),
            },
            #[cfg(windows)]
            UserEvent::TitleBarNewFile => {
                if self.config.new_file_on_double_click == Some(true)
                    && !self.settings.open
                    && !self.touch_intercepted()
                {
                    self.new_file();
                }
            }
            UserEvent::FolderItem(path) => self.open_path(&path),
            // 提示框对应的窗口可能已经关闭：找不到目标窗口时不打开。
            UserEvent::FocusFolder(path) => _ = self.focus_window_with(&path),
            // 应用层在将事件分发给窗口之前已处理。
            UserEvent::Launched(_, answer) => {
                let _ = answer.send(false);
            }
            UserEvent::Opened(_)
            | UserEvent::NewWindow
            | UserEvent::UpdateFound(_)
            | UserEvent::UpdateTick
            | UserEvent::UpdateState(_)
            | UserEvent::SystemThemeChanged(_)
            | UserEvent::WindowControlsChanged(_)
            | UserEvent::ThemesLoaded(..)
            | UserEvent::PluginsLoaded(..)
            | UserEvent::PluginOperation(..)
            | UserEvent::PluginFsOperation(..)
            | UserEvent::OfficialPlugin(..)
            | UserEvent::RefreshPlugins => {}
            UserEvent::PluginRootEntries(entries) => self.receive_plugin_root(*entries),
            UserEvent::PluginLargeSelection(selection) => {
                self.receive_large_plugin_selection(selection)
            }
            UserEvent::PluginIcons(icons) => self.receive_plugin_icons(icons),
            UserEvent::PluginCommandFinished(done) => self.finish_background_plugin_command(*done),
            UserEvent::PluginCommandOutput => self.drain_plugin_output(),
            UserEvent::CodePlugin(plugin) => self.code_wake(&plugin),
            UserEvent::CodePluginStarted(started) => self.code_started(*started),
            UserEvent::PluginSecrets(done) => self.receive_plugin_secrets(*done),
            UserEvent::ProjectPlugins(project) => self.project_plugins_loaded(*project),
            UserEvent::SnippetFiles(files) => self.snippet_files_loaded(*files),
            UserEvent::PluginSyntaxChanged => self.plugin_syntax_changed(),
            UserEvent::PluginApproved(approval) => self.approve_plugin(*approval),
            UserEvent::PluginPrepared(prepared) => self.plugin_found(*prepared),
            UserEvent::PluginReplace(prepared) => self.install_plugin(*prepared),
            UserEvent::PluginRemove(folder) => self.remove_plugin(folder),
            UserEvent::PluginRegistryLoaded(id, outcome) => {
                self.plugin_registry_loaded(id, *outcome)
            }
            UserEvent::PluginGitFinished(id, outcome) => self.plugin_git_finished(id, *outcome),
            UserEvent::PluginUpdatesChecked(report) => self.plugin_updates_checked(*report),
            UserEvent::PluginUpdateNext => self.next_plugin_update(),
            UserEvent::PluginDoc(event) => self.plugin_doc_event(*event),
            UserEvent::RiskFeedLoaded => self.risk_feed_loaded(),
            UserEvent::PluginReportFinished(result) => self.plugin_report_finished(result),
            UserEvent::PluginRiskConfirmed(proceed) => self.confirm_plugin_risk(*proceed),
            UserEvent::InstallDeprecated(id, commit) => self.install_deprecated(&id, &commit),
            UserEvent::CommunityPluginsAllowed => self.allow_community_plugins(),
            UserEvent::CommunityPluginsLoaded(id, outcome) => {
                self.community_plugins_loaded(id, *outcome);
            }
            UserEvent::Move(paths, dir, never_ask) => self.confirm_move(&paths, &dir, never_ask),
            UserEvent::OpenFolderIn(path, new_window, never_ask) => {
                self.open_folder_in(&path, new_window, never_ask);
            }
            UserEvent::AttachFolder(path) => self.add_folder(&path),
            UserEvent::OpenFolderWithUntitled(path) => self.open_first_folder(&path),
            UserEvent::Pasted(done, failure, copying) => {
                self.copy_finished(&copying);
                self.pasted_into_tree(done, failure);
            }
            UserEvent::Downloaded(outcome, copying) => {
                let canceled = self.copy_finished(&copying);
                self.downloaded(outcome, canceled);
            }
            UserEvent::PromptCopied(prompt) => self.prompt_copied(prompt),
            UserEvent::Copied(copies, failures, copying) => {
                self.copy_finished(&copying);
                self.copied_into_tree(copies, failures);
            }
            UserEvent::Reopen => self.reopen_window(),
            #[cfg(target_os = "macos")]
            UserEvent::OfferMoveToApplications => self.offer_move_to_applications(),
            #[cfg(target_os = "macos")]
            UserEvent::MoveToApplications(accept, never) => {
                self.answer_move_to_applications(accept, never);
            }
            // 只有 macOS 发出这两个事件。
            #[cfg(not(target_os = "macos"))]
            UserEvent::OfferMoveToApplications | UserEvent::MoveToApplications(..) => {}
            #[cfg(target_os = "macos")]
            UserEvent::RepositionTrafficLights => {
                if let Some(lights) = &self.link.traffic_lights
                    && lights.windowed()
                {
                    self.place_traffic_lights();
                }
            }
            UserEvent::TrafficLightsMoved => {
                // 退出全屏时，最后一次大小改变发生在系统结束全屏状态之前，过渡结束时须再次读取。
                self.sync_fullscreen();
                self.sync_window_corners();
                #[cfg(target_os = "macos")]
                self.finish_hiding();
                self.relayout();
                self.request_redraw();
            }
            // `⌘,` 由菜单项接管，不进入按键处理；设置已打开时再次触发则在此处关闭设置。窗口已
            // 关闭时先重新显示窗口。
            UserEvent::OpenSettings if self.settings.open && !self.window.hidden => {
                self.close_settings()
            }
            UserEvent::OpenSettings => {
                self.show_window();
                self.open_settings();
            }
            #[cfg(target_os = "macos")]
            UserEvent::NativeText(text) => self.insert_native_text(text),
            #[cfg(target_os = "macos")]
            UserEvent::LookUp => {
                if let (Some((text, (x, y), size)), Some(window)) =
                    (self.look_up_target(), &self.window.handle)
                {
                    let zoom = self.zoom();
                    crate::macos::show_definition(window, &text, (x * zoom, y * zoom), size * zoom);
                }
            }
            UserEvent::InstallShellCommand => self.install_shell_command(),
            UserEvent::OpenReleaseNotes => {
                self.open_release_notes(crate::release_notes::Scope::All);
            }
            // 编号为所弹出菜单中的序号，按记录的菜单查找对应的命令。
            UserEvent::MenuCommand(tag) => {
                let command = self.overlays.context_menu.as_ref().and_then(|menu| {
                    input::context_menu::MenuEntry::command_at(&menu.entries, tag)
                });
                if let Some(command) = command {
                    self.run_menu_command(command);
                }
            }
            #[cfg(target_os = "macos")]
            UserEvent::NativeMenuClosed(id) => {
                if self.overlays.end_native_menu(id) {
                    // 系统跟踪菜单时收走了这次按下的松开：它保持的布局到此结束。
                    self.end_pane_hold_after_press();
                    self.request_redraw();
                }
            }
            #[cfg(target_os = "macos")]
            UserEvent::CommandMenu(tag) => self.run_command_menu(tag),
            #[cfg(not(target_os = "macos"))]
            UserEvent::CommandMenu(_) => {}
            UserEvent::Delete(paths, permanent) => self.delete_entries(&paths, permanent),
            UserEvent::DeleteTheme(path) => self.delete_theme(&path),
            UserEvent::Formatted => self.poll_formatting(),
            UserEvent::HttpDone => self.poll_http(),
            UserEvent::ToolChoice(answer) => self.answer_tool_choice(*answer),
            UserEvent::GitTrust(root, fingerprint, trusted) => {
                self.answer_git_trust(&root, fingerprint, trusted);
            }
            UserEvent::FormatterReady => {
                // Windows 上打开设置时环境连同 `PATH` 一起重新读取，按旧的 `PATH` 所做的检查作废。
                if cfg!(windows) && self.settings.open {
                    self.reset_lsp_settings();
                }
                self.formatter_ready();
            }
            UserEvent::ToolsProbed => self.tools_probed(),
            UserEvent::StdinRead => self.poll_stdin(),
            UserEvent::ReopenEncoding(id, encoding) => self.reopen_with_encoding(id, encoding),
            UserEvent::ShowHex(id) => self.show_hex_now(id),
            UserEvent::ImageReady => self.poll_images(),
            // 帧由定时处理统一接收，暂停期间无需重绘。
            UserEvent::GifReady => {}
            // 输入法的消息由定时处理统一接收。
            #[cfg(all(unix, not(target_os = "macos")))]
            UserEvent::InputMethod => {}
            UserEvent::Terminal => self.poll_terminal(),
        }
    }

    /// 在事件循环空闲之前处理到期的提示、光标闪烁、动画和后台轮询。
    ///
    /// 返回本窗口下一次唤醒的时刻；无需唤醒时返回 `None`。应用层取各窗口中最早的时刻（见
    /// [`crate::winc`]）。窗口何时退出由应用层决定，本窗口只设置 `Closing::quit_requested`。
    pub(crate) fn tick(&mut self) -> Option<Instant> {
        let now = Instant::now();
        // 启动时系统交来的文件和目录在首次空闲之前打开，之后才能确定窗口仍然为空。
        if self.window.handle.is_some() {
            self.open_startup_terminal();
        }
        self.track_navigation();
        self.enforce_tab_limit();
        self.check_lsp_rename();
        self.sync_debug_breakpoints();
        self.discover_tick();

        if self.status.until.is_some_and(|t| now >= t) {
            self.status.message = None;
            self.status.until = None;
            self.request_redraw();
        }

        let notice_due = self.notice_tick(now);

        if self
            .git
            .commit
            .committed
            .as_ref()
            .is_some_and(|(_, t)| now >= *t)
        {
            self.git.commit.committed = None;
            self.request_redraw();
        }

        let committed = self.git.commit.committed.as_ref().map(|(_, t)| *t);
        let mut wake = [
            self.status.until,
            notice_due,
            committed,
            self.hint_tick(now),
            self.touch_tick(now),
        ]
        .into_iter()
        .flatten()
        .min();

        let resize = self.terminal_resize_tick(now);
        earliest(&mut wake, resize);
        let find = self.terminal_find_wake(now);
        earliest(&mut wake, find);
        let held = self.terminal_held_input_tick(now);
        earliest(&mut wake, held);
        let mapping = self.vim_tick(now);
        earliest(&mut wake, mapping);
        earliest(&mut wake, self.gif_tick(now));
        let pdf_tools = self.pdf_tools_tick(now);
        earliest(&mut wake, pdf_tools);
        let copied = self.markdown_copied_tick(now);
        earliest(&mut wake, copied);
        let chord = self.chord_tick(now);
        earliest(&mut wake, chord);
        // 当前标签正在读取且保留上一帧未绘制时，到期仍未读取完成则绘制「正在读取」。
        if self.disk.loads.held {
            match self.holding_frame(now) {
                Some(until) => earliest(&mut wake, Some(until)),
                None => {
                    self.disk.loads.held = false;
                    self.request_redraw();
                }
            }
        }
        earliest(&mut wake, self.reading_tick(now));
        earliest(&mut wake, self.terminal_settle_tick(now));
        earliest(&mut wake, self.auto_save_tick(now));
        let copying = self.copy_tick(now);
        earliest(&mut wake, copying);
        earliest(&mut wake, self.code_tick(now));
        earliest(&mut wake, self.picker_source_tick(now));
        if self.git_trust_due() {
            self.check_git_trust();
        }

        // 鼠标在标题指示条上停留满 `TOC_HOVER_DELAY`：展开标题列表。
        if let Some(since) = self.preview.markdown.toc_rest
            && !self.preview.markdown.toc_shown
        {
            let at = since + winc_theme::TOC_HOVER_DELAY;
            if now >= at {
                self.preview.markdown.toc_shown = true;
                self.preview.markdown.toc_close = None;
                self.preview.markdown.toc_fade = self.clock(animation::TOC_FADE);
                self.request_redraw();
            } else {
                earliest(&mut wake, Some(at));
            }
        }

        let delay = self.tooltip_delay();
        let tooltip_at = self.overlays.tooltip.since.map(|since| since + delay);

        let tipped = self.pointer.hover.has_tooltip() || self.page_tip().is_some();
        if tipped
            && !self.overlays.tooltip.shown
            && self.popup().is_none()
            && !self.overlays.has_native_menu()
            && let Some(at) = tooltip_at
        {
            if now >= at {
                self.overlays.tooltip.shown = true;
                self.request_inline_blame_preview(now);
                self.request_redraw();
            } else {
                earliest(&mut wake, Some(at));
            }
        }

        // 后台线程唤醒界面的事件经过节流，被丢弃的最后一批结果要等到下一个有匹配的文件或搜索
        // 结束才会送达。因此搜索进行中按 `GLOBAL_POLL` 的间隔主动收取结果，
        // 避免列表长时间停留在不完整的状态。
        if self.panels.global.engine.is_running() {
            self.poll_global();
            earliest(&mut wake, Some(now + GLOBAL_POLL));
        }

        // 全局搜索的条件变化后，延迟 `SEARCH_DELAY` 到达 `global.due` 再开始搜索，合并连续的输入。
        if let Some(due) = self.panels.global.due {
            if now >= due {
                self.run_global_search();
            } else {
                earliest(&mut wake, Some(due));
            }
        }

        // 方向键浏览结果的防抖到期时打开最后选中的匹配。
        earliest(&mut wake, self.poll_browse(now));
        earliest(&mut wake, self.poll_search_dialog(now));

        // 开启闪烁时才定时唤醒，并要求窗口有焦点且可见、焦点位于可输入位置、当前文档可以编辑文字
        // （或光标在差异里）、没有进行中的输入法组字；图片预览和无法打开的文件不显示光标。关闭闪烁
        // 或离上次输入超过 `BLINK_STOP` 后光标保持亮起；Vim 的普通与可视模式块状光标同样闪烁。
        let typing = self.takes_text() || self.vim_caret().is_some();

        // 焦点在终端时由程序的指定或 `terminal.cursorBlinking` 决定是否闪烁，其余位置由
        // `editor.cursorBlinking` 决定。
        let blinks = if self.focus == Focus::Terminal {
            (self.terminal.tab()).is_none_or(|tab| self.terminal_cursor(tab.cursor).1)
        } else {
            self.config.cursor_blinking != Some(false)
        };
        let blinking = blinks && now.duration_since(self.blink.epoch) < BLINK_STOP;

        if !self.window.focused {
            // 窗口没有焦点时不显示光标（终端的光标改为绘制空心框），
            // 也不停留在失焦前所处的闪烁相位。
            if self.blink.visible {
                self.blink.visible = false;
                self.request_redraw();
            }
        } else if !self.unseen() && typing && blinking && self.ime.preedit.is_empty() {
            let phase = now.duration_since(self.blink.epoch).as_millis() / BLINK.as_millis();
            let visible = phase.is_multiple_of(2);

            if visible != self.blink.visible {
                self.blink.visible = visible;
                self.request_blink_redraw();
            }

            earliest(
                &mut wake,
                Some(self.blink.epoch + BLINK * (phase as u32 + 1)),
            );
        } else if !self.blink.visible {
            self.blink.visible = true;
            self.request_redraw();
        }

        earliest(&mut wake, self.tree_drag_tick(now));
        #[cfg(all(unix, not(target_os = "macos")))]
        earliest(&mut wake, self.xim_tick(now));

        earliest(&mut wake, self.file_hover_tick(now));
        self.flush_page_drop();

        earliest(&mut wake, self.window_frame_tick(now));
        earliest(&mut wake, self.window_resize_tick(now));

        earliest(&mut wake, self.backup_tick(now));

        earliest(&mut wake, self.tab_drag_tick(now));

        earliest(&mut wake, self.changes_tick(now));

        earliest(&mut wake, self.git_status_tick(now));
        earliest(&mut wake, self.git_coalesce_tick(now));

        earliest(&mut wake, self.sync_outline(now));

        earliest(&mut wake, self.blame_tick(now));

        earliest(&mut wake, self.auto_fetch_tick(now));
        earliest(&mut wake, self.plugin_update_tick(now));

        // 停止绘制后处理空闲的呈现缓冲（每块与窗口大小相同）：
        // 标记为可清除或释放，无需等到下一次绘制。
        if let Some(renderer) = &mut self.frame.renderer
            && let Some(at) = renderer.purgeable_at()
        {
            if at <= Instant::now() {
                renderer.make_idle_purgeable();
                // macOS 分批回收呈现缓冲，备用缓冲和仍在使用的缓冲可能有下一次回收期限。
                earliest(&mut wake, renderer.purgeable_at().filter(|&next| next > at));
            } else {
                earliest(&mut wake, Some(at));
            }
        }

        earliest(&mut wake, self.unseen_reclaim_tick(now));

        earliest(&mut wake, self.scrollbar_tick(now));

        earliest(&mut wake, self.settings_scroll_tick(now));

        earliest(&mut wake, self.bench_wheel_tick(now));

        earliest(&mut wake, self.format_progress_tick(now));

        earliest(&mut wake, self.log_tick(now));
        earliest(&mut wake, self.definition_tick(now));
        earliest(&mut wake, self.lsp_feature_tick(now));

        if let Some(at) = self.frame.next_frame {
            if now >= at {
                self.frame.next_frame = None;
                self.request_redraw();
            } else {
                earliest(&mut wake, Some(at));
            }
        }

        if self.frame.dirty
            && !self.unseen()
            && let Some(window) = &self.window.handle
        {
            window.request_redraw();
        }

        wake
    }

    /// 在事件循环结束前收尾：等待后台保存完成，停止格式化，补写同意退出后的修改，记录会话状态。
    pub(crate) fn prepare_exit(&mut self) {
        self.overlays.picker.source = None;
        self.stop_code_plugins();
        self.wait_for_saves();
        self.cancel_all_formatting();
        // 同意退出后不再定时写备份，但其他窗口仍在询问期间本窗口的文档可能再被修改，因此按当前
        // 内容再写一次备份，使下次启动恢复最新内容。未经询问直接退出时（未保存的内容均已有
        // 备份，或系统注销、关机）同样按当前内容写一次，不丢失最近的修改。
        if self.backup.job.is_some() || self.backup_pending() {
            self.back_up_for_quit();
        }
        self.remember_window();
        self.vim_persist();
        self.save_session();
        self.shutdown_debugging();
    }
}

/// 将 `at` 并入下一次唤醒的时间，取两者中较早的一个；`at` 为 `None` 时不变。
fn earliest(wake: &mut Option<Instant>, at: Option<Instant>) {
    *wake = (*wake).into_iter().chain(at).min();
}
