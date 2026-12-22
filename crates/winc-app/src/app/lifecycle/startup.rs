//! 启动：建立应用状态，连接系统菜单与退出拦截。

use super::*;

impl App {
    /// 创建应用状态：字体为按 `config` 加载的 `fonts`（见 [`font_set`]），窗口和渲染器在窗口
    /// 创建后才会填入。
    ///
    /// `proxy` 为事件循环的代理，测试中传 `None`。
    pub fn new(
        mut editor: Editor,
        proxy: Option<crate::winc::WindowProxy>,
        bench: Bench,
        config: Config,
        fonts: FontSystem,
        themes: Arc<Themes>,
    ) -> Self {
        // 启动时打开的目录在界面创建之前读入，此处补充设置文件树的显示方式。
        let compact = config.compact_folders != Some(false);
        let sort_order = config.tree_sort_order.unwrap_or_default();
        let details = config.tree_show_details == Some(true);
        let staging = config.git_staging_area_on();
        let docked =
            config.git_log_placement.unwrap_or_default() == winc_config::LogPlacement::Panel;
        let mut needs_rescan = false;
        if let Some(ws) = &mut editor.workspace {
            ws.set_compact(compact);
            needs_rescan = ws.set_sort_order(sort_order);
            needs_rescan |= ws.set_details(details);
        }
        // 启动时恢复的标签同样计入最近打开的文件，当前标签排在最前。
        let recent_files = {
            let active = editor.active().and_then(|d| d.path.clone());
            let mut files: Vec<PathBuf> = editor
                .documents
                .iter()
                .rev()
                .filter_map(|d| d.path.clone())
                .collect();
            if let Some(active) = active {
                files.retain(|p| *p != active);
                files.insert(0, active);
            }
            files
        };
        let font_system = fonts;
        let fonts = ViewFonts::of(&config);
        let metrics = crate::app::lifecycle::TextMetrics::of(&font_system, &fonts, 1.0);
        editor.set_advance(metrics.advance);
        let panel_visible = editor.workspace.is_some();
        // 主题以配置为准；配置中没有时参考环境变量 `WINC_THEME`（见 `forced_theme`）。
        let theme_choice = config.theme.unwrap_or(ThemeChoice::Auto);
        let dark = forced_theme(&theme_choice) != Some(Theme::Light);
        let slot = super::appearance::configured_theme_slot(&config, &themes, dark);
        let palette = Arc::clone(&themes.list(dark)[slot].palette);

        let mut app = Self {
            editor,
            terminal: terminal::TerminalPanel::default(),
            run: terminal::run::RunConfigs::default(),
            debug: Default::default(),
            maven: maven::MavenState::default(),
            remote_projects: Default::default(),
            store: crate::app::settings::Store {
                problems: Vec::new(),
                saved_config: config.clone(),
                config_path: None,
                state_path: None,
                state_requests: 0,
                config_rev: 0,
            },
            config,
            plugins: None,
            plugin_runtime: Default::default(),
            state: State::default(),
            lsp: Default::default(),
            backup: backup::BackupState::default(),
            opened_terminal: None,
            one_off: Default::default(),
            palette,
            appearance: lifecycle::appearance::AppearanceState {
                theme_choice,
                themes,
                themes_edited_at: None,
                wallpaper: Default::default(),
            },
            fonts,
            metrics,
            focus: Focus::Editor,
            pointer: crate::app::input::Pointer {
                hover: Hover::None,
                modifiers: ModifiersState::empty(),
                option_side: (false, false),
                link: None,
                mouse: (0.0, 0.0),
                drag: Drag::None,
                last_click: None,
                pressed_tab: None,
                title_click: None,
                expand_tab: None,
                close_pressed: None,
                control_pressed: None,
                deferred_press: None,
                settings_plugin_pressed: None,
                cursor_icon: CursorIcon::Default,
                drag_scrolled_at: None,
                text_drag_doc: None,
                cursor_inside: false,
            },
            input: Default::default(),
            window: Default::default(),
            blink: Default::default(),
            ime: Default::default(),
            layout: Layout::default(),
            tabs: TabBar::default(),
            tab_switch: Default::default(),
            panes: Default::default(),
            diff: Default::default(),
            status: Default::default(),
            caches: crate::app::editor::EditorCaches {
                sticky_cache: std::collections::HashMap::new(),
                wraps: Arc::default(),
                compares: Default::default(),
                minimap: Default::default(),
                max_scroll_x: None,
                line_widths: ((winc_editor::DocumentId(0), 0, 0, 0), Default::default()),
                ruler_cache: None,
                highlight_pending: false,
                brace_cache: std::collections::HashMap::new(),
            },
            preview: crate::app::preview::PreviewState {
                picture_cache: None,
                picture_view: Default::default(),
                images: preview::images::ImageJobs::default(),
                tables: preview::tables::TableJobs::default(),
                table_layout: Default::default(),
                table_search: Default::default(),
                split: preview::images::SplitPreview::default(),
                markdown: preview::markdown::MarkdownPreview::default(),
                pdf: preview::pdf::PdfPreview::default(),
                latex: preview::latex::LatexBuilds::default(),
                split_share: None,
            },
            motion: crate::app::animation::Motions {
                setup_intro: None,
                setup_outro: None,
                setup_page: None,
                about_logo: None,
                tool_fold: ToolFold::default(),
                bar_card: Default::default(),
                dialog_card: Default::default(),
                alert_card: Default::default(),
                search_card: Default::default(),
                menu_card: Default::default(),
                plugin_card: Default::default(),
                module_fx: Default::default(),
                fold_motion: None,
                diff_fold: None,
                caret_motion: None,
            },
            release_notes: Default::default(),
            key_path: Default::default(),
            panels: crate::app::workspace::Panels {
                tree: Default::default(),
                sidebar: workspace::Sidebar {
                    visible: panel_visible,
                    ..Default::default()
                },
                file_hover: None,
                dragged_in: None,
                name_input: None,
                global: GlobalSearch::default(),
                outline: OutlineState::default(),
            },
            scroll: crate::app::scroll::ScrollState {
                bars: Scrollbars::default(),
                glide: None,
                pane_glides: Vec::new(),
                fling: None,
                wheel: Default::default(),
                keyed: false,
            },
            jumps: crate::app::editor::Jumps {
                name_hint: None,
                navigation: Default::default(),
                definitions: None,
            },
            overlays: crate::app::input::Overlays {
                form_dialog: None,
                parked_dialog: None,
                plugin_input: None,
                parked_plugin_input: None,
                alert: None,
                picker: Default::default(),
                context_menu: None,
                menu_button: None,
                #[cfg(target_os = "macos")]
                native_menu: None,
                #[cfg(target_os = "macos")]
                next_native_menu: 0,
                tooltip: Default::default(),
                color_picker: None,
                swatch_hits: Default::default(),
            },
            text_content_w: 0.0,
            startup_file: None,
            clipboard: Default::default(),
            snippet: None,
            vim: None,
            bars: crate::app::editor::InputBars {
                search: Search::default(),
                find: Default::default(),
                goto_input: None,
                prompt_kind: PromptKind::GoTo,
                goto_origin: None,
            },
            word_highlights: Vec::new(),
            search_dialog: Default::default(),
            hits: Default::default(),
            disk: crate::app::workspace::DiskState {
                watcher: None,
                extra_watchers: Vec::new(),
                restoring: None,
                prepared: Arc::default(),
                starting: Vec::new(),
                started: Arc::default(),
                solo: false,
                open_alone: None,
                project_offer: None,
                project_icon: Default::default(),
                changes_due: None,
                rereads: Default::default(),
                saves: Default::default(),
                loads: Default::default(),
                file_work: Default::default(),
                compares: Default::default(),
                related: None,
                ordered: None,
            },
            history: crate::app::workspace::History {
                pending_recent: Vec::new(),
                files: recent_files,
                commands: Vec::new(),
                closed: Vec::new(),
            },
            setup: Default::default(),
            settings: SettingsState::default(),
            format: FormatState::new(formatter()),
            http: Default::default(),
            hex_copy: Default::default(),
            git: {
                let mut git = git::GitState::default();
                git.commit.set_compact(compact);
                git.commit.set_staging(staging);
                git.panel.docked = docked;
                git
            },
            remote: Default::default(),
            trash: crate::system::move_to_trash,
            closing: Default::default(),
            ask_on_quit: Arc::new(AtomicBool::new(false)),
            deleted_told: HashSet::new(),
            auto_save_watch: Default::default(),
            notices: Default::default(),
            frame: crate::app::lifecycle::FrameState {
                renderer: None,
                fonts: font_system,
                next_frame: None,
                #[cfg(any(target_os = "macos", windows))]
                display_link: None,
                frame_interval: Duration::from_micros(16_667),
                bench,
                frame_log: crate::frame_log::FrameLog::from_env(),
                presented: 0,
                dirty: true,
                incremental: Default::default(),
                after_paint: None,
            },
            link: crate::app::lifecycle::AppLink {
                proxy,
                #[cfg(target_os = "macos")]
                traffic_lights: None,
                key: None,
                shared: Default::default(),
            },
            opening: crate::app::lifecycle::Opening {
                cascade: None,
                parent_bounds: None,
                fullscreen: false,
                terminal: false,
                #[cfg(all(unix, not(target_os = "macos")))]
                activation: None,
                #[cfg(all(unix, not(target_os = "macos")))]
                handoff: None,
            },
        };
        if app.config.vim_enabled == Some(true) {
            app.vim_apply_config();
        }
        if needs_rescan {
            app.rescan_tree(|_| {});
        }
        app.load_changelists_from_state();
        app.prepare_remote_servers(true);
        app.refresh_project_icon();
        app
    }

    /// 注册 macOS 的系统回调：菜单栏的「设置…」「更新日志」、右键菜单和目录菜单的选中项、`⌘Q`
    /// 和应用内更新（菜单中的「检查更新」、定时检查）。
    ///
    /// 回调只向事件循环发送一个事件，由事件循环处理。没有需要询问的内容（未保存的修改、终端中
    /// 运行的程序）时，`⌘Q` 的拦截回调返回 `true`，允许退出；否则返回 `false` 取消本次退出，并
    /// 发送 `QuitRequested`，由事件循环询问。
    pub(super) fn install_system_hooks(&mut self) {
        // 其他平台：以 AppImage 运行或由安装包安装时由应用自行更新（`updates.rs`），
        // 结果同样交给应用层。
        #[cfg(not(target_os = "macos"))]
        if let Some(proxy) = self
            .link
            .proxy
            .as_ref()
            .map(crate::winc::WindowProxy::active)
        {
            let (found, state, tick) = (proxy.clone(), proxy.clone(), proxy);
            crate::updates::start(
                move |version| {
                    let _ = found.send_event(UserEvent::UpdateFound(version));
                },
                move |update| {
                    let _ = state.send_event(UserEvent::UpdateState(update));
                },
                move || {
                    let _ = tick.send_event(UserEvent::UpdateTick);
                },
            );
        }
        // 系统中的最近目录（程序坞菜单、任务栏跳转列表）独立保存：启动时按当前的最近列表核对
        // 一次，之后随列表变化重写。
        self.sync_system_recents();
        #[cfg(target_os = "macos")]
        // 以下回调属于整个应用（菜单栏、程序坞、`⌘Q`），交由当前窗口处理。
        if let Some(proxy) = self
            .link
            .proxy
            .as_ref()
            .map(crate::winc::WindowProxy::active)
        {
            let settings = proxy.clone();
            crate::macos::add_settings_menu(move || {
                let _ = settings.send_event(UserEvent::OpenSettings);
            });
            // 只有以应用包运行时才有要安装的命令（见 `shell_command::placement`）。
            if crate::shell_command::placement().is_some() {
                let install = proxy.clone();
                crate::macos::add_install_command_menu(move || {
                    let _ = install.send_event(UserEvent::InstallShellCommand);
                });
            }

            let notes = proxy.clone();
            crate::macos::add_release_notes_menu(move || {
                let _ = notes.send_event(UserEvent::OpenReleaseNotes);
            });

            // 菜单在事件回调中弹出，选中结果不能在该回调内直接处理，因此转成用户事件。
            let menu = proxy.clone();
            crate::macos::on_menu_command(move |tag| {
                let _ = menu.send_event(UserEvent::MenuCommand(tag));
            });
            // 菜单栏的命令菜单在应用层处理完事件后建立（见 `App::sync_command_menus`）。
            let commands = proxy.clone();
            crate::macos::on_command_menus(move |tag| {
                let _ = commands.send_event(UserEvent::CommandMenu(tag));
            });
            let folder = proxy.clone();
            crate::macos::on_folder_menu(status::breadcrumb::macos_folder_items, move |path| {
                let _ = folder.send_event(UserEvent::FolderItem(path));
            });

            let windows = proxy.clone();
            crate::macos::add_window_menus(move || {
                let _ = windows.send_event(UserEvent::NewWindow);
            });

            let reopen = proxy.clone();
            crate::macos::on_reopen(move || {
                let _ = reopen.send_event(UserEvent::Reopen);
            });

            // 应用内更新：后台检查的结果和定时检查都交给应用层（`Winc`），各窗口一起提示。
            let found = proxy.clone();
            let state = proxy.clone();
            let tick = proxy.clone();
            crate::macos::start_updates(
                move |version| {
                    let _ = found.send_event(UserEvent::UpdateFound(version));
                },
                move |update| {
                    let _ = state.send_event(UserEvent::UpdateState(update));
                },
                move || {
                    let _ = tick.send_event(UserEvent::UpdateTick);
                },
            );

            let ask = Arc::clone(&self.ask_on_quit);
            crate::macos::intercept_quit(move || {
                if !ask.load(Ordering::Relaxed) {
                    return true;
                }

                let _ = proxy.send_event(UserEvent::QuitRequested);
                false
            });
        }
    }
}

/// 创建运行格式化工具的 `Formatter`。
///
/// 测试中使用测试进程自身的环境变量，不运行用户的登录 shell；`PATH` 只含系统目录，使项目中
/// 无法确定格式化工具时的选择结果与本机已安装的工具无关。
fn formatter() -> winc_editor::format::Formatter {
    if cfg!(test) {
        let mut vars: Vec<_> = std::env::vars_os().filter(|(k, _)| k != "PATH").collect();
        vars.push(("PATH".into(), "/usr/bin:/bin:/usr/sbin:/sbin".into()));
        winc_editor::format::Formatter::with_vars(vars)
    } else {
        winc_editor::format::Formatter::default()
    }
}

#[cfg(test)]
thread_local! {
    // 字体系统只能在创建它的线程中使用。
    static DEFAULT_SET: FontSet = font_set(&Config::default());
    static DEFAULT_FONTS: std::cell::OnceCell<FontSystem> = const { std::cell::OnceCell::new() };
}

/// 当前字体系统是否由测试共用。
#[cfg(test)]
pub(super) fn is_cached_test_font(fonts: &FontSystem) -> bool {
    DEFAULT_FONTS.with(|slot| slot.get().is_some_and(|f| f.revision() == fonts.revision()))
}

#[cfg(test)]
impl App {
    /// 创建测试用的应用状态，没有事件循环，字体按 `config` 加载。
    ///
    /// # Panics
    ///
    /// 找不到可用字体时 panic。
    pub(crate) fn for_test(editor: Editor, config: Config) -> Self {
        Self::for_test_with(editor, config, |set| FontSystem::new(set).unwrap())
    }

    /// 创建测试应用，若尚无可复用的默认字体，由 `load` 加载。
    ///
    /// # Panics
    ///
    /// `load` 无法加载字体时可以 panic。
    pub(in crate::app) fn for_test_with(
        editor: Editor,
        config: Config,
        load: impl FnOnce(&FontSet) -> FontSystem,
    ) -> Self {
        use std::sync::LazyLock;

        static BUILT_IN_THEMES: LazyLock<Arc<Themes>> =
            LazyLock::new(|| Arc::new(Themes::built_in()));

        let set = font_set(&config);
        let fonts = if DEFAULT_SET.with(|default| set == *default) {
            DEFAULT_FONTS.with(|slot| slot.get_or_init(|| load(&set)).clone())
        } else {
            load(&set)
        };
        Self::new(
            editor,
            None,
            Bench::from_env(),
            config,
            fonts,
            Arc::clone(&BUILT_IN_THEMES),
        )
    }
}
