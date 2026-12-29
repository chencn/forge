//! winc 桌面程序的实现：读取配置和状态，按命令行参数或上次的现场打开文件，创建窗口和事件循环。
//!
//! 入口是 [`run`]，由可执行文件 `winc` 调用。`app` 模块放 `App` 的状态与各项功能，`view` 绘制并把
//! 几何交给 `layout`，`keymap`、`theme`、`icons` 给出快捷键、配色和尺寸，`field` 是单行输入框，
//! `macos` 放直接调用 `AppKit` 的能力。Windows 上是图形界面程序：从命令行启动时接上该命令行的
//! 控制台，`--help`、`winc plugin` 子命令和错误信息输出到该控制台（`windows::attach_console`）。

// 测试直接在本机的临时目录中准备和检查文件。
#![cfg_attr(test, allow(clippy::disallowed_methods))]

mod app;
mod askpass;
mod bench;
mod cli;
#[cfg(all(unix, not(target_os = "macos")))]
mod color_scheme;
mod crash;
mod credentials;
mod elevated;
mod field;
mod frame_log;
#[cfg(all(unix, not(target_os = "macos")))]
mod gnome;
mod icons;
mod instance;
pub(crate) use winc_keymap as keymap;
#[cfg(target_os = "macos")]
mod large_alloc;
pub(crate) use winc_layout as layout;
#[cfg(target_os = "macos")]
mod macos;
mod plugin_page;
#[cfg(all(unix, not(target_os = "macos")))]
mod portal;
#[cfg(any(windows, target_os = "macos", test))]
mod recents;
mod relaunch;
mod release_notes;
mod shell_command;
mod shell_integration;
mod system;
pub(crate) use winc_theme as theme;
#[cfg(all(unix, not(target_os = "macos")))]
mod trash;
mod updates;
mod view;
#[cfg(all(unix, not(target_os = "macos")))]
mod wayland;
mod web;
mod winc;
#[cfg(windows)]
mod windows;
#[cfg(all(unix, not(target_os = "macos")))]
mod x11;

/// 大块内存释放后立即归还给系统。
#[cfg(target_os = "macos")]
#[global_allocator]
static ALLOC: large_alloc::LargeAlloc = large_alloc::LargeAlloc;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use winc_config::{Config, Session, State};
use winc_editor::Editor;
use winit::event_loop::EventLoop;

use app::App;
use bench::Bench;
use winc::{Envelope, Winc};

/// 运行 winc：按命令行参数或上次的现场打开文件，创建窗口并运行事件循环，直到全部窗口关闭。
///
/// 无需窗口的情形（输出用法或版本、把目标交给已在运行的 winc、参数有误）直接返回或退出进程。
pub fn run() {
    // 作为 `git`、`ssh` 的 askpass 程序启动时不创建窗口。
    if let Some(code) = askpass::helper() {
        std::process::exit(code);
    }
    // 以管理员身份启动、只写一个文件的写入进程，同样不创建窗口。
    if let Some(code) = elevated::helper() {
        std::process::exit(code);
    }
    // 在启动任何线程之前取出激活令牌，见 `LaunchTokens::take`。
    let tokens = instance::LaunchTokens::take();
    shell_command::enter_real_path();
    crash::install();
    // 本线程是界面线程：不等待远端主机的应答，访问远端文件的操作都在后台线程上进行。
    winc_backend::remote::forbid_blocking();
    // 连接断开时各项操作失败的原因原样出现在提示里：用界面语言说明。
    winc_backend::remote::describe_unavailable(|what| {
        use winc_backend::remote::Unavailable;
        match what {
            Unavailable::Lost => winc_i18n::t!("workspace-remote-error-lost").to_owned(),
            Unavailable::NotConnected => {
                winc_i18n::t!("workspace-remote-error-not-connected").to_owned()
            }
        }
    });
    #[cfg(windows)]
    {
        windows::set_app_user_model_id();
        windows::attach_console();
    }
    // `--help` 和无法识别的选项不需要窗口，先处理参数。用法与错误信息写到终端，按终端的语言
    // 环境变量选择语言。
    winc_i18n::set_locale(winc_i18n::Locale::terminal());
    // `winc plugin` 子命令同样不需要窗口，结果输出后以子命令的退出码结束进程。
    if let Some(command) = cli::plugin::parse(std::env::args_os().skip(1)) {
        let code = match command {
            Ok(command) => {
                let (mut out, mut err) = (std::io::stdout().lock(), std::io::stderr().lock());
                app::plugins::run_command(&command, &mut out, &mut err)
            }
            Err(message) => {
                eprintln!("{message}");
                2
            }
        };
        std::process::exit(code);
    }
    let args = match cli::parse(std::env::args_os().skip(1)) {
        Ok(args) if args.help => {
            println!("{}", cli::usage());
            return;
        }
        Ok(args) if args.version => {
            println!("forge {}", winc_version::VERSION);
            return;
        }
        Ok(args) => args,
        Err(message) => {
            eprintln!("{message}");
            std::process::exit(2);
        }
    };

    // 安装器要求正在运行的窗口退出：只转发控制消息，不打开新窗口；没有已运行实例时也直接退出。
    if args.quit_for_update {
        let _ = instance::forward_to_app(&instance::Launch {
            quit_for_update: true,
            ..Default::default()
        });
        return;
    }

    let bench = Bench::from_env();
    bench.on_start();

    // 当前配置格式与遗留配置文件不兼容：启动时清掉这些配置并重置，须在读配置之前。
    // 便携版首次运行时导入用户目录中的配置和状态，同样须在读取配置之前；测量时不读写状态，不导入。
    if !bench.silent() {
        winc_config::files::reset_legacy_forge();
        winc_config::files::import_into_portable();
    }

    winc_layout::set_shell_types_available(shell_integration::types_available);

    // 首次读取使用系统语言，确定界面语言后按需重新生成提示。
    let system = winc_i18n::Locale::system();
    winc_i18n::set_locale(system);
    let config_path = winc_config::config_path();
    let (config, mut problems, source) = config_path
        .as_deref()
        .map(Config::load_with_source)
        .unwrap_or_default();
    // 在初始化 NSApplication 之前把界面语言同步到 AppleLanguages，使系统面板、菜单一致；
    // 须在确定界面语言之前，跟随系统时系统语言不再含上次写入的值。
    #[cfg(target_os = "macos")]
    macos::sync_apple_languages(&config.language.clone().unwrap_or_default());
    let locale = config.language.clone().unwrap_or_default().resolve();
    set_locale(locale);
    winc_core::movement::set_word_separators(config.word_separators.as_deref());
    layout::set_shell_types_available(shell_integration::types_available);
    let shortcuts = keymap::install_from(&config);
    if let Some(path) = &config_path {
        if locale != system && !problems.is_empty() && !source.is_empty() {
            problems = Config::parse_at(path, &source, false).1;
        }
        keymap::locate_shortcuts(path, &source, &mut problems, shortcuts);
    }
    drop(source);
    app::install_extension_languages(&config);
    app::remote::hosts::install(&config);
    // 语言可能由插件提供的问题等插件加载后再判断。
    for problem in problems.iter().filter(|p| p.language.is_none()) {
        eprintln!("winc: {problem}");
    }

    // 非 UTF-8 文件按内容推测编码；内容很短、特征不足时参考用户的语言（简体中文倾向 GBK）。
    // 必须在打开文件之前设置。
    set_encoding_region();

    // 在创建窗口之前读入文件，使第一帧即可显示内容。
    let mut editor = Editor::default();
    editor.tab_width = config.tab_width.unwrap_or(editor.tab_width);
    editor.set_indent_defaults(config.insert_spaces, config.tab_width);

    // 最近打开的目录和上次的现场。测量时不读也不写：测量对象只能是命令行给出的样本文件，
    // 且样本目录不能进入用户的最近列表。
    let state_path = (!bench.silent()).then(winc_config::state_path).flatten();
    let state = state_path
        .as_deref()
        .map(State::load_from)
        .unwrap_or_default();
    // 记下的显示方式要在打开任何文件之前设好。
    editor.preview_defaults = app::preview::images::preview_defaults(&state);

    // 未保存内容的备份目录位于状态文件所在目录下；测量时不读也不写。
    let backup_root = state_path
        .as_deref()
        .and_then(Path::parent)
        .map(|dir| dir.join("backups"));

    // 已经有 winc 在运行：交给它打开并切到前台，本进程不再启动。临时打开（`--wait`、`-`）要等标签关
    // 闭或读标准输入，自己打开；只有内置终端中的 `--wait` 交出去，在该应用里打开并等它的标签关闭。
    // 测量时、指定了 `--new-instance` 时也不交出去。读不了的目标现在就报告：之后可能交给其他进程，
    // 错误不再回到这个终端。
    let mut args = args;
    if let Err(message) = cli::check_inputs(&args) {
        eprintln!("winc: {message}");
        std::process::exit(1);
    }
    let failed = shell_command::report_unreadable(&mut args);
    if failed && args.targets.is_empty() && !args.stdin && args.diffs.is_empty() {
        std::process::exit(1);
    }
    let owner = std::env::var_os(app::terminal::TERMINAL_ENV).filter(|_| {
        args.wait
            && !args.stdin
            && args.diffs.is_empty()
            && !args.targets.is_empty()
            && !(args.targets.iter()).any(|t| winc_backend::fs::is_dir(&t.path))
    });
    let shares = (!args.one_off() || owner.is_some()) && !args.new_instance && !bench.silent();
    let handoff = shares.then(|| hand_over(&args, &tokens, owner.as_deref().map(Path::new)));
    if handoff == Some(instance::Handoff::Accepted) {
        std::process::exit(i32::from(failed));
    }
    // 从终端启动时窗口进程转到后台，命令立即返回。
    if !bench.silent() && shell_command::detach(&args, &tokens) {
        std::process::exit(i32::from(failed));
    }
    // 没有连上任何 winc：几乎同时启动的几个进程中只有一个成为整个应用，其余的等它开始等待后把
    // 目标交给它（见 `instance::claim`）。
    let app_lock = match handoff {
        Some(instance::Handoff::Unreachable) if owner.is_none() => {
            match instance::claim(|| hand_over(&args, &tokens, None)) {
                instance::Claim::Forwarded => std::process::exit(i32::from(failed)),
                instance::Claim::Own(lock) => lock,
            }
        }
        _ => None,
    };

    // 现场不再记着的终端输出在后台删掉；设置中关闭了保存时全部删掉。
    if let Some(dir) = state_path
        .as_deref()
        .and_then(winc_config::terminal_outputs_dir)
    {
        let keep = (state.terminal_outputs())
            .filter(|_| {
                config.terminal_restore_session != Some(false)
                    && config.terminal_restore_output != Some(false)
            })
            .map(str::to_owned)
            .collect();
        app::terminal::output::prune_in_background(dir, keep);
    }

    // 记下启动时系统的环境变量，之后新建终端时据此判断哪些有变化。
    #[cfg(windows)]
    let _ = std::thread::Builder::new()
        .name("winc-environment".to_owned())
        .spawn(winc_backend::local::environment);

    // 在打开文件、恢复现场和建立事件循环的同时读取主题目录并预加载字体。
    let themes_dir = winc_config::themes_dir();
    let theme_loader = {
        let dir = themes_dir.clone();
        std::thread::Builder::new()
            .name("winc-themes-load".to_owned())
            .spawn(move || theme::Themes::load(dir.as_deref()))
    };

    let opened = open_launch_targets(
        &mut editor,
        &args,
        config.plugins_enabled == Some(true) && !args.one_off(),
    );
    for problem in &opened.problems {
        eprintln!("winc: {problem}");
    }
    // `--wait` 给的全是打不开的目标（例如目录）时没有标签可等，窗口在命令行目标处理完之后
    // 不会自行退出，调用本应用的程序（如 `git`）会一直等待。此时直接以失败状态退出。
    if args.wait && !args.stdin && args.diffs.is_empty() && editor.documents.is_empty() {
        eprintln!(
            "winc: {}",
            winc_i18n::t!("cmd-cli-wait-needs-openable-file")
        );
        std::process::exit(1);
    }
    // 没有命令行目标时只恢复最近/最后激活的那个项目（`State::last`）；`State::others` 仍照常
    // 写入以兼容旧状态，但不再在启动时自动展开为其他项目会话。没有现场则显示开始页。上次打开的
    // 是项目时，窗口建好后按项目文件打开（见 `App::open_folder_now`）。只给出文件、文件在上次
    // 退出时开着的某个目录里时同样恢复，恢复的是那个目录（见 `launch_home`），文件开在其中；
    // 不在其中时恢复上次没有打开目录的窗口中的标签（见 `standalone_at_launch`）。
    let home = launch_home(&state, &args);
    let standalone = (home.is_none())
        .then(|| standalone_at_launch(&state, &config, &args, &editor, &opened))
        .flatten();
    let restore =
        (args.targets.is_empty() || home.is_some()) && !args.one_off() && standalone.is_none();
    let last = home.as_deref().or(state.last.as_deref());
    let last_project = last
        .filter(|last| restore && app::workspace::project::is_project(last))
        .map(Path::to_path_buf);
    let session = (restore && last_project.is_none())
        .then(|| state.session_for(last?))
        .flatten()
        .filter(|session| open_session_folder(&mut editor, session));
    if session.is_none()
        && last_project.is_none()
        && let Some(home) = &home
    {
        let _ = editor.open_folder(home);
    }
    let restored_folder = session.is_some();
    let restored_standalone = standalone.is_some();
    // 从命令行打开的目录没有现场，只恢复其未保存的内容；临时打开时不恢复任何内容。
    let restored = if args.one_off() {
        Default::default()
    } else {
        app::restore_launch(
            &mut editor,
            standalone.or(session),
            backup_root.as_deref(),
            config.plugins_enabled == Some(true),
        )
    };
    let silent = bench.silent();

    let mut builder = EventLoop::<Envelope>::with_user_event();

    // 测量时静默运行：`Accessory` 策略下应用不出现在程序坞和 ⌘Tab 中，也不占用菜单栏；
    // 不调用 `activateIgnoringOtherApps`，键盘焦点保留在当前前台应用上。
    #[cfg(target_os = "macos")]
    if silent {
        use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};
        builder
            .with_activation_policy(ActivationPolicy::Accessory)
            .with_activate_ignoring_other_apps(false)
            .with_default_menu(false);
    }

    let event_loop = match builder.build() {
        Ok(event_loop) => event_loop,
        Err(e) => {
            eprintln!(
                "winc: {}",
                winc_i18n::t!("cmd-cli-event-loop-failed", error = e.to_string())
            );
            std::process::exit(1);
        }
    };

    // X11、Wayland 上经门户读取系统的外观，在建窗口之前开始。
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let proxy = event_loop.create_proxy();
        color_scheme::watch(move |theme| {
            let _ = proxy.send_event(Envelope {
                to: winc::Recipient::Active,
                event: app::UserEvent::SystemThemeChanged(theme),
            });
        });
    }

    // Linux 上经门户读取桌面的窗口按钮排布（GNOME 的 `button-layout`），同样在建窗口之前开始。
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let proxy = event_loop.create_proxy();
        gnome::watch(move |controls| {
            let _ = proxy.send_event(Envelope {
                to: winc::Recipient::Active,
                event: app::UserEvent::WindowControlsChanged(controls),
            });
        });
    }

    #[cfg(target_os = "macos")]
    macos::keep_key_equivalents();

    // 拖到程序坞图标上、由系统转交给 winc 打开的文件和目录。winc 因此被启动时，系统在启动
    // 完成之前就交来这些路径，因此必须在事件循环开始运行之前注册回调；这些事件在窗口建好以后
    // 才处理。测量时不注册，样本文件只能由命令行指定。
    #[cfg(target_os = "macos")]
    if !silent {
        let proxy = event_loop.create_proxy();
        macos::on_open_files(move |targets| {
            let _ = proxy.send_event(Envelope {
                to: winc::Recipient::Active,
                event: app::UserEvent::Opened(targets),
            });
        });
    }

    let (themes, theme_problems) = match theme_loader {
        Ok(worker) => worker
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic)),
        Err(_) => theme::Themes::load(themes_dir.as_deref()),
    };
    let themes = Arc::new(themes);
    for problem in &theme_problems {
        eprintln!("winc: {problem}");
    }

    // 临时打开（`--wait`、`-`）和测量时只有这一个窗口：不记现场、不备份，新窗口没有可记录的状态。
    let template = (!args.one_off() && !silent).then(|| winc::Template {
        config_path: config_path.clone(),
        state_path: state_path.clone(),
        backup_root: backup_root.clone(),
        themes: Arc::clone(&themes),
    });
    let mut winc = Winc::new(Some(event_loop.create_proxy()), template);
    winc.watch_themes(themes_dir);
    let (key, proxy) = winc.reserve();
    // 字体在建窗口之前加载，界面状态一开始就按真实的字体度量排版。
    let fonts = match app::new_font_system(&app::font_set(&config)) {
        Ok(fonts) => fonts,
        Err(e) => {
            eprintln!("winc: 无法初始化渲染：{e}");
            std::process::exit(1);
        }
    };
    let mut app = App::new(editor, proxy, bench, config, fonts, themes);
    // 第一个窗口出示启动本进程时给出的激活令牌，合成器随之结束启动通知。
    app.set_activation(tokens.for_window(is_wayland(&event_loop)));
    app.watch_git_output();
    winc_editor::proxy::configure(&app.config);
    app.store.config_path = config_path;
    app.config_notice(&problems);
    app.git
        .commit
        .set_flat(!app.config.git_commit_tree_on(state.commit_tree));
    let sort = crate::app::CommitSort::from_key(&state.commit_sort);
    app.git.commit.set_sort(sort);
    app.editor.diff_unified = app.config.diff_inline == Some(true);
    app.editor.diff_aligned = app.config.diff_align_unchanged == Some(true);
    (app.editor).set_align_columns(app.config.align_columns != Some(false));
    (app.editor).set_render_controls(app.render_control_characters());
    app.editor.diff_collapse = app.config.diff_collapse_unchanged != Some(false);
    app.editor.diff_indent_heuristic = app.config.diff_indent_heuristic != Some(false);
    app.state = state;
    app.load_changelists_from_state();
    app.vim_restore_history();
    if restored_folder {
        app.restore_launch_group();
    }
    app.restore_text_places();
    app.restore_panel_sizes();
    app.load_at_launch(opened.jumps);
    if !args.targets.is_empty() {
        app.announce_new_file();
    }
    // 临时打开（`--wait`、`-`）时不记录现场、不加入最近列表、不备份，下次启动的状态不受影响。
    // `--diff` 的各对在后台比较，`--wait` 等待其结果（见 `App::diff_resolved`）。
    if args.one_off() {
        app.start_one_off(&args);
        app.open_diffs(&args.diffs);
        app.start_merges(&args.merges);
    } else {
        app.store.state_path = state_path;
        app.backup.root = backup_root;
        app.adopt_restored(restored);
        app.wait_for_pages(opened.page_files.into_iter().map(|id| (id, None)));
        app.reveal_restored();
        if let Some(file) = opened.project.as_deref().or(last_project.as_deref())
            && app.editor.root().is_none()
        {
            app.open_folder_now(file);
        }
        // 测量时没有状态文件：不记录版本，开始页也不显示「首次设置」。
        if app.store.state_path.is_some() {
            app.note_version();
            app.note_language_plugins();
            app.check_recent_paths();
        }
        // 从命令行打开的目录同样记入「最近打开」。
        app.remember_workspace();
        // 远端的目录启动时没有连接，无法像本机目录那样直接打开，在后台连接：命令行上的
        // `ssh://` 参数，或者上次开着的远端目录。
        match cli::remote_open(&args.targets) {
            Some(open) => app.open_remote(open),
            None if args.targets.is_empty() => {
                let reconnecting = !restored_standalone && app.restore_remote_folder();
                if !reconnecting && args.diffs.is_empty() {
                    app.show_startup_view();
                }
            }
            None => {}
        }
        app.open_diffs(&args.diffs);
        app.start_merges(&args.merges);
    }

    winc.add(key, app);
    // 指定了 `--new-instance` 的进程不接收之后启动的 winc 交来的目录和文件，这些仍交给原来
    // 运行着的 winc。
    winc.listen_for_launches(!args.new_instance, app_lock);
    let run_error = event_loop.run_app(&mut winc).err();
    let failed = run_error.is_some() || winc.fails_on_exit();
    if let Some(e) = run_error {
        eprintln!("winc: {e}");
    }
    // 提前释放应用状态，确保会话、备份和单实例锁都在结束进程前完成收尾。PDF 的渲染线程可能
    // 还在运行，它们的临时文件在这里删除。
    drop(winc);
    winc_preview::pdf::remove_temporary_files();
    if failed {
        exit_after_cleanup(1);
    }
    // 更新程序启动新版本时不再重复启动。
    let relaunched = updates::after_exit();
    if !relaunched {
        relaunch::after_exit();
    }
    #[cfg(windows)]
    if winc_preview::pdf::windows_pdf_used() {
        exit_after_cleanup(0);
    }
}

/// 清理完成后以 `code` 结束进程。
///
/// Windows 上只要本次运行调用过 `Windows.Data.Pdf`，就以 `TerminateProcess` 结束，绕过部分
/// 显卡驱动在 `ExitProcess` 卸载 DLL 时的访问冲突；其余情况走标准退出流程。
fn exit_after_cleanup(code: u32) -> ! {
    use std::io::Write;
    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().flush();
    #[cfg(windows)]
    if winc_preview::pdf::windows_pdf_used() {
        windows::terminate_process(code);
    }
    std::process::exit(i32::try_from(code).unwrap_or(1));
}

/// 按命令行参数打开目录和文件的结果。
#[derive(Debug, Default)]
pub(crate) struct Opened {
    /// 需要提示用户的问题。
    pub problems: Vec<String>,
    /// 显示文档时要跳到的位置；等文件读取和窗口布局完成后执行。
    pub jumps: Vec<(winc_editor::DocumentId, winc_editor::goto::TargetPos)>,
    /// 要打开的项目文件，在窗口建好后打开（见 [`App::open_folder_now`]）。
    pub project: Option<PathBuf>,
    /// 不带位置的文件的标签，插件读好以后由插件页面打开的换成页面标签。
    pub page_files: Vec<winc_editor::DocumentId>,
}

/// 在没有文件页面的测试窗口中打开命令行目标。
#[cfg(test)]
pub(crate) fn open_targets(editor: &mut Editor, args: &cli::Args) -> Opened {
    open_launch_targets(editor, args, false)
}

/// 按命令行参数打开目录和文件。
///
/// 只给出文件时不打开其所在的目录；带位置的目标（`文件:行` 等）选中该处。
/// 不存在的文件打开为新文件，保存时才写入磁盘（见 [`Editor::open_tab_or_new`]）。
/// 普通启动时先开标签，恢复现场中的编码和书签后再读取。临时打开（`--wait`、`-`）时不接受
/// 目录，直接读取小文件。远端的目标（`ssh://`）在连接之后打开，见 [`cli::remote_open`]。
fn open_launch_targets(editor: &mut Editor, args: &cli::Args, wait_for_pages: bool) -> Opened {
    let mut problems = Vec::new();
    let mut jumps = Vec::new();
    let mut first_file = None;
    let mut project = None;
    let mut page_files = Vec::new();
    let local = args.targets.iter();
    for target in local.filter(|t| !winc_backend::is_remote(&t.path)) {
        if args.add {
            let result = match &mut editor.workspace {
                Some(workspace) => workspace.add_folder(&target.path).map(|_| ()),
                None => editor.open_folder(&target.path),
            };
            if let Err(e) = result {
                let (path, error) = (target.path.display().to_string(), e.to_string());
                problems.push(winc_i18n::t!(
                    "cmd-cli-open-failed",
                    path = path,
                    error = error
                ));
            }
            continue;
        }
        let target_path = winc_editor::wsl::resolve_symlink_here(&target.path);
        let is_project = app::workspace::project::is_project(&target_path);
        if is_project && !args.one_off() {
            project.get_or_insert_with(|| target_path.clone());
            continue;
        }
        if winc_backend::fs::is_dir(&target_path) || is_project {
            if args.one_off() {
                let path = target_path.display().to_string();
                problems.push(winc_i18n::t!("cmd-cli-wait-folder", path = path));
                continue;
            }
            // Windows 上的 `\\wsl$` 目录留给 `App::open_folder_now` 升级为 `winc-server` 连接。
            if winc_editor::wsl::locate_here(&target_path).is_some() {
                project.get_or_insert_with(|| target_path.clone());
                continue;
            }
            if let Err(e) = editor.open_folder(&target_path) {
                let (path, error) = (target_path.display().to_string(), e.to_string());
                problems.push(winc_i18n::t!(
                    "cmd-cli-open-failed",
                    path = path,
                    error = error
                ));
            }
            continue;
        }
        if cli::names_folder(&target_path) && !winc_backend::fs::exists(&target_path) {
            let path = target_path.display().to_string();
            let error = winc_i18n::t!("cmd-cli-no-such-folder");
            problems.push(winc_i18n::t!(
                "cmd-cli-open-failed",
                path = path,
                error = error
            ));
            continue;
        }
        let index = editor.open_tab_or_new(&target_path);
        if wait_for_pages && target.pos.is_none() {
            page_files.push(editor.documents[index].id);
        }
        if !args.one_off() || winc_editor::opens_as_large(&target_path) {
            if let Some(pos) = target.pos {
                jumps.push((editor.documents[index].id, pos));
            }
            first_file.get_or_insert(index);
            continue;
        }
        editor.load(index);
        if let Some(pos) = target.pos {
            // 光标停在起点，范围比窗口高时显示起点（同 `App::go_to_target`）。
            let doc = &mut editor.documents[index];
            let (start, end) = pos.resolve(doc.text());
            doc.selection = winc_core::Selection::new(end, start);
            // 窗口布局完成后再显示目标；普通打开和恢复现场不强制滚动到光标。
            jumps.push((doc.id, pos));
        }
        first_file.get_or_insert(index);
    }

    if let Some(index) = first_file {
        editor.active = Some(index);
    }
    Opened {
        problems,
        jumps,
        project,
        page_files,
    }
}

/// 把要打开的目录和文件交给正在运行的 winc（`owner` 为内置终端所属进程的地址，没有时交给整个
/// 应用），由该进程切到打开该目录的窗口、新建窗口或切到前台，返回转交的结果。
fn hand_over(
    args: &cli::Args,
    tokens: &instance::LaunchTokens,
    owner: Option<&Path>,
) -> instance::Handoff {
    let targets = args.targets.iter().map(|t| cli::Target {
        path: instance::absolute(&t.path),
        ..t.clone()
    });
    let diffs = args.diffs.iter().map(|d| cli::Diff {
        left: instance::absolute(&d.left),
        right: instance::absolute(&d.right),
    });
    let merges = args.merges.iter().map(|m| cli::Merge {
        ours: instance::absolute(&m.ours),
        theirs: instance::absolute(&m.theirs),
        base: instance::absolute(&m.base),
        result: instance::absolute(&m.result),
    });
    let token = tokens.forwarded().map(str::to_owned);
    if args.add {
        return instance::forward_to_app(&instance::Launch {
            folders: targets.map(|target| target.path).collect(),
            token,
            ..Default::default()
        });
    }
    let launch = instance::Launch {
        targets: targets.collect(),
        folders: Vec::new(),
        diffs: diffs.collect(),
        merges: merges.collect(),
        token,
        wait: args.wait,
        quit_for_update: false,
    };
    match owner {
        Some(address) => instance::forward_to(address, &launch),
        None => instance::forward_to_app(&launch),
    }
}

/// 事件循环是否使用 Wayland。
#[cfg(all(unix, not(target_os = "macos")))]
fn is_wayland<T>(event_loop: &EventLoop<T>) -> bool {
    use winit::platform::wayland::EventLoopExtWayland;
    event_loop.is_wayland()
}

/// 事件循环是否使用 Wayland；本平台始终为否。
#[cfg(not(all(unix, not(target_os = "macos"))))]
fn is_wayland<T>(_event_loop: &EventLoop<T>) -> bool {
    false
}

#[cfg(test)]
thread_local! {
    static TEST_LOCALE: std::cell::Cell<Option<winc_i18n::Locale>> =
        const { std::cell::Cell::new(None) };
}

/// 返回当前的界面语言。
pub(crate) fn current_locale() -> winc_i18n::Locale {
    #[cfg(test)]
    if let Some(locale) = TEST_LOCALE.get() {
        return locale;
    }
    winc_i18n::locale()
}

/// 设置界面语言，返回汉字字形所用的语言（[`cjk_language`]）是否随之变化。
///
/// 返回值为 `true` 时已有的渲染器需要重新加载字体。
pub(crate) fn set_locale(locale: winc_i18n::Locale) -> bool {
    let before = cjk_language();
    #[cfg(not(test))]
    winc_i18n::set_locale(locale);
    #[cfg(test)]
    {
        winc_i18n::clear_external_locale();
        TEST_LOCALE.set(Some(locale));
    }
    cjk_language() != before
}

/// 启用插件提供的外部界面语言，返回汉字字形所用的语言（[`cjk_language`]）是否随之变化。
pub(crate) fn set_external_locale(
    tag: &str,
    name: &str,
    sources: &[(String, String)],
) -> Result<bool, Vec<String>> {
    let before = cjk_language();
    winc_i18n::set_external_locale(tag, name, sources)?;
    #[cfg(test)]
    TEST_LOCALE.set(Some(
        winc_i18n::Locale::matching(tag).unwrap_or(winc_i18n::Locale::FALLBACK),
    ));
    Ok(cjk_language() != before)
}

/// 返回汉字字形所用的语言，按界面语言决定。
///
/// 界面为中文时字形与界面文字的文字系统一致（简体、内置繁体，或插件提供的繁体）；界面为英文时
/// 界面上没有汉字，文件中的汉字按系统语言选择字形（繁体中文、日文、韩文的地区各用本地字形），
/// 返回 `None`。
pub(crate) fn cjk_language() -> Option<&'static str> {
    if winc_i18n::external_tag().is_some_and(|tag| winc_i18n::Locale::is_traditional_chinese(&tag))
    {
        return Some("zh-hant");
    }
    match current_locale() {
        winc_i18n::Locale::ZhCn => Some("zh-cn"),
        winc_i18n::Locale::ZhHant => Some("zh-hant"),
        winc_i18n::Locale::EnUs => None,
    }
}

/// 按系统语言设置推测编码时参考的地区。
///
/// macOS 上向系统查询首选语言（从图形界面启动的应用没有 `LANG`），其他系统读取环境变量。
fn set_encoding_region() {
    #[cfg(target_os = "macos")]
    let language = crate::macos::preferred_language();
    #[cfg(not(target_os = "macos"))]
    let language = ["LC_ALL", "LC_CTYPE", "LANG"]
        .iter()
        .find_map(|key| std::env::var(key).ok().filter(|v| !v.is_empty()));
    if let Some(language) = language {
        winc_editor::encoding::set_region_from_language(&language);
    }
}

/// 返回启动时要恢复的、上次没有打开目录的窗口中的标签（`State::standalone`）：不带参数启动或
/// 打开本机文件时恢复；打开目录、项目、对比与合并、临时打开，或设置中关掉了恢复时返回 `None`。
pub(crate) fn standalone_at_launch<'a>(
    state: &'a State,
    config: &Config,
    args: &cli::Args,
    editor: &Editor,
    opened: &Opened,
) -> Option<&'a Session> {
    let standalone = state.standalone.as_ref()?;
    let opens_files = args.targets.is_empty() || !editor.documents.is_empty();
    if config.restore_folder == Some(false)
        || args.one_off()
        || args.add
        || !args.diffs.is_empty()
        || !args.merges.is_empty()
        || !opens_files
        || editor.root().is_some()
        || opened.project.is_some()
    {
        return None;
    }
    Some(standalone)
}

/// 只给出本机的文件时，上次退出时开着、包含第一个文件的目录或项目文件（`State::last` 和
/// `State::others` 中的一项，连同加入其中的附加目录）；有几个时取最里面的。没有时返回 `None`。
///
/// 启动时打开它而不是单独打开文件，与已在运行时把文件交给开着所在目录的窗口一致。
pub(crate) fn launch_home(state: &State, args: &cli::Args) -> Option<PathBuf> {
    use app::workspace::project::{is_project, project_folders};
    if args.one_off() || args.add {
        return None;
    }
    if let [target] = args.targets.as_slice()
        && !winc_backend::is_remote(&target.path)
        && winc_backend::fs::is_dir(&target.path)
    {
        if !args.diffs.is_empty() || !args.merges.is_empty() {
            return None;
        }
        let folder = winc_editor::given_path(&target.path);
        return state.session_for(&folder).map(|_| folder);
    }
    let file = |path: &Path| {
        !winc_backend::is_remote(path) && !winc_backend::fs::is_dir(path) && !is_project(path)
    };
    let first = args.targets.first()?;
    if !args.targets.iter().all(|t| file(&t.path)) {
        return None;
    }
    let real = winc::real_path(&first.path);
    let folders = |home: &Path| -> Vec<PathBuf> {
        if is_project(home) {
            let project = project_folders(home).ok();
            project.map_or_else(Vec::new, |p| [p.root].into_iter().chain(p.extra).collect())
        } else {
            let extra = state.session_for(home).map(|s| s.folders.clone());
            [home.to_path_buf()]
                .into_iter()
                .chain(extra.into_iter().flatten())
                .collect()
        }
    };
    let depth = |home: &Path| {
        let inside = folders(home).into_iter().filter(|folder| {
            first.path.starts_with(folder)
                || winc_config::files::canonicalize(folder).is_ok_and(|f| real.starts_with(f))
        });
        inside.map(|folder| folder.components().count()).max()
    };
    let homes = state.last.iter().chain(&state.others);
    let deepest = homes
        .filter_map(|home| Some((depth(home)?, home)))
        .max_by_key(|(d, _)| *d);
    deepest.map(|(_, home)| home.clone())
}

/// 打开上次退出时的项目目录，返回是否打开成功。
///
/// 目录已不存在时不做任何事，开始页的最近列表仍保留该条目。标签由 `app::restore_at_launch`
/// 按现场恢复。
pub(crate) fn open_session_folder(editor: &mut Editor, session: &Session) -> bool {
    if winc_editor::wsl::locate_here(&session.folder).is_some() {
        return false;
    }
    winc_backend::fs::is_dir(&session.folder) && editor.open_folder(&session.folder).is_ok()
}
