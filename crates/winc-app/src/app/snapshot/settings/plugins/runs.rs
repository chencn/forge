//! 后台插件命令的运行状态、停止的范围、关闭窗口时的停止和输出记录。

#[cfg(unix)]
use std::time::{Duration, Instant};

use winc_config::plugin::{ButtonLocation, Permission};
use winc_editor::shell::{BackgroundExit, BackgroundOutput};

use super::*;
#[cfg(unix)]
use crate::app::terminal::run::run_background;

/// 按钮的命令找到需要的程序后在后台运行，运行时显示为可停止，再次按下会终止命令及其启动的
/// 子进程。输出记录从开始运行起就可以打开，运行途中的输出随即写入，结束时写明已停止。
#[cfg(unix)]
#[test]
fn pressing_a_running_button_stops_the_command_and_logs_it() {
    let dir = sample_folder("plugin-run-stop");
    let plugins = dir.join("plugins");
    let pid = dir.join("child.pid");
    let script = format!("echo started; sleep 30 & echo $! > {}; wait", pid.display());
    manifest(
        &plugins,
        "runs",
        &format!(
            r#"{{
                "id":"runs","name":"Runs","version":"1.0.0","winc":">=0.2.0",
                "permissions":["process"],
                "requires":[{{"program":"sh"}}],
                "contributes":{{
                    "commands":[{{"id":"wait","title":"Wait","command":"sh",
                                  "args":["-c","{script}"],"in":"background"}}],
                    "buttons":[{{"command":"runs.wait","where":"toolbar","title":"Wait",
                                 "icon":"winc:run"}}]
                }}
            }}"#
        ),
    );
    let mut app = app_with(&dir.join("short.rs"), false);
    app.config.plugins_enabled = Some(true);
    app.config.plugins_active.insert("runs".into(), true);
    app.state
        .approve_plugin("runs", "1.0.0", &[Permission::Process]);
    app.receive_plugins(Some(Arc::new(PluginCatalog::load(plugins, &[], || true))));
    paint(&mut app);

    // 按下按钮，找到 `sh` 后开始运行：按钮提示改为停止，插件设置页列出这次运行。
    let bar = ButtonLocation::Toolbar;
    app.run_plugin_button(bar, 0);
    assert!(app.plugin_button_running(bar, 0));
    let rect = app.plugin_button_rects(bar)[0].0;
    let tip = t!("plugin-button-stop", title = "Wait");
    let id = crate::app::BarButtonId::Plugin(bar, 0);
    assert_eq!(app.bar_button_tooltip(id), Some((rect, tip)));
    assert_eq!(app.settings.listed.plugin_runs[0].running.len(), 1);

    // 开始运行时记录已有开始一行，「输出记录」一行计入这次运行。
    assert_eq!(app.settings.listed.plugin_runs[0].logged, 1);
    let log = app.plugin_runtime.command_runs.logs.text("runs").unwrap();
    assert!(log.ends_with("] Wait"), "{log}");

    let run = app
        .plugin_runtime
        .command_runs
        .background
        .pop_front()
        .unwrap();
    let tools = app.format.formatter.shell().clone();
    let worker =
        std::thread::spawn(move || run_background(&tools, run.entry, run.command, run.problems));
    let deadline = Instant::now() + Duration::from_secs(10);
    let child = loop {
        let text = winc_backend::fs::read_to_string(&pid).unwrap_or_default();
        if text.ends_with('\n') {
            break text.trim().to_owned();
        }
        assert!(Instant::now() < deadline, "the command did not start");
        std::thread::sleep(Duration::from_millis(20));
    };

    // 运行途中读到的输出写入记录，此时打开的记录标签显示到这一行。
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        app.drain_plugin_output();
        let log = app.plugin_runtime.command_runs.logs.text("runs").unwrap();
        if log.ends_with("] Wait\nstarted") {
            break;
        }
        assert!(Instant::now() < deadline, "{log}");
        std::thread::sleep(Duration::from_millis(20));
    }
    app.show_plugin_page_log(0);
    let tab = |app: &App| {
        app.editor
            .active()
            .unwrap()
            .text()
            .rope()
            .unwrap()
            .to_string()
    };
    assert!(tab(&app).ends_with("] Wait\nstarted"), "{}", tab(&app));

    // 再次按下按钮停止运行，记录保留已有的输出并写明已停止，打开的标签随之更新。
    app.run_plugin_button(bar, 0);
    let done = worker.join().unwrap();
    app.finish_background_plugin_command(done);
    assert!(!app.plugin_button_running(bar, 0));
    let runs = &app.settings.listed.plugin_runs[0];
    assert!(runs.running.is_empty());
    assert_eq!(runs.logged, 1);
    let log = app.plugin_runtime.command_runs.logs.text("runs").unwrap();
    assert!(log.contains("] Wait\nstarted\n"), "{log}");
    assert!(log.ends_with(t!("plugin-log-stopped")), "{log}");
    assert_eq!(tab(&app), log);

    // 命令启动的子进程也已终止。
    let alive = || {
        std::process::Command::new("kill")
            .args(["-0", &child])
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    };
    let deadline = Instant::now() + Duration::from_secs(5);
    while alive() {
        assert!(
            Instant::now() < deadline,
            "the child process is still running"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    delete_for_test(&dir).unwrap();
}

/// 插件设置页的运行行指向各自的运行：选中的运行结束后，选中项与仍指向它的操作不会落到换到
/// 同一位置的另一次运行上。
#[test]
fn a_finished_run_does_not_hand_its_row_to_the_next_run() {
    let dir = sample_folder("plugin-run-rows");
    let plugins = dir.join("plugins");
    manifest(
        &plugins,
        "runs",
        r#"{"id":"runs","name":"Runs","version":"1.0.0","winc":">=0.2.0",
            "permissions":["process"],
            "contributes":{"commands":[{"id":"watch","title":"Watch","command":"tool",
                                        "in":"background"}]}}"#,
    );
    let mut app = app_with(&dir.join("short.rs"), false);
    app.config.plugins_enabled = Some(true);
    app.config.plugins_active.insert("runs".into(), true);
    app.state
        .approve_plugin("runs", "1.0.0", &[Permission::Process]);
    app.receive_plugins(Some(Arc::new(PluginCatalog::load(plugins, &[], || true))));
    assert!(app.run_plugin_command(0));
    assert!(app.run_plugin_command(0));
    app.open_plugin_settings(0);
    let rows: Vec<Setting> = (app.settings_layout().rows.iter())
        .map(|row| row.setting)
        .filter(|setting| matches!(setting, Setting::PluginRun(..)))
        .collect();
    assert_eq!(rows.len(), 2);

    // 用键盘选中第一次运行，它随即结束：选中项改为输出记录，第二次运行不受影响。
    app.settings.selected = rows[0];
    app.settings.keyboard = true;
    let first = app
        .plugin_runtime
        .command_runs
        .background
        .pop_front()
        .unwrap();
    let output = BackgroundOutput {
        stdout: String::new(),
        cut: false,
        failure: None,
        exit: BackgroundExit::Code(0),
    };
    let done = first
        .command
        .finish("Watch".into(), first.problems.as_ref(), output);
    app.finish_background_plugin_command(done);
    assert_eq!(app.settings.selected, Setting::PluginLog(0));
    app.settings_activate();
    let second = &app.plugin_runtime.command_runs.background[0]
        .command
        .started
        .cancel;
    assert!(!second.is_cancelled());

    // 仍指向第一次运行的「停止」什么也不做，第二次运行的「停止」停止它。
    app.settings.selected = rows[0];
    app.settings_activate();
    let second = &app.plugin_runtime.command_runs.background[0]
        .command
        .started
        .cancel;
    assert!(!second.is_cancelled());
    app.settings.selected = rows[1];
    app.settings_activate();
    let second = &app.plugin_runtime.command_runs.background[0]
        .command
        .started
        .cancel;
    assert!(second.is_cancelled());
    delete_for_test(&dir).unwrap();
}

/// 结束测试队列中第 `index` 个后台运行，`exit` 是结束方式。
fn finish_queued(app: &mut App, index: usize, exit: BackgroundExit) {
    let run = app
        .plugin_runtime
        .command_runs
        .background
        .remove(index)
        .unwrap();
    let output = BackgroundOutput {
        stdout: String::new(),
        cut: false,
        failure: None,
        exit,
    };
    let done = run
        .command
        .finish(run.entry.config.name, run.problems.as_ref(), output);
    app.finish_background_plugin_command(done);
}

/// 按钮的「停止」只停止按钮开始的运行和保存当前文档触发的运行，保存其他文档触发的运行继续。
/// 停止的运行期间再次保存而排队的运行随之取消，不在停止后立刻开始。
#[test]
fn button_stop_keeps_other_documents_save_runs_and_drops_the_queued_rerun() {
    let dir = sample_folder("plugin-run-stop-scope");
    let plugins = dir.join("plugins");
    manifest(
        &plugins,
        "runs",
        r#"{"id":"runs","name":"Runs","version":"1.0.0","winc":">=0.2.0",
            "permissions":["process"],
            "contributes":{
                "commands":[{"id":"check","title":"Check","command":"tool","args":["${file:name}"],
                             "in":"background","runOnSave":{"extensions":["rs"]}}],
                "buttons":[{"command":"runs.check","where":"toolbar","title":"Check"}]
            }}"#,
    );
    let (first, second) = (dir.join("short.rs"), dir.join("other.rs"));
    winc_backend::fs::write(&second, "another file").unwrap();
    let mut app = app_with(&first, false);
    let first_id = app.editor.active().unwrap().id;
    app.open_path(&second);
    let second_id = app.editor.active().unwrap().id;
    app.config.plugins_enabled = Some(true);
    app.config.plugins_active.insert("runs".into(), true);
    app.state
        .approve_plugin("runs", "1.0.0", &[Permission::Process]);
    app.receive_plugins(Some(Arc::new(PluginCatalog::load(plugins, &[], || true))));

    // 两个文档保存后各运行一次，当前文档再次保存时排队等它的运行结束。
    assert!(app.save_document(first_id, None));
    assert!(app.save_document(second_id, None));
    assert!(app.save_document(second_id, None));
    let queued = &app.plugin_runtime.command_runs.background;
    let args: Vec<_> = (queued.iter())
        .map(|run| run.entry.config.args.clone())
        .collect();
    assert_eq!(args, [["short.rs"], ["other.rs"]]);
    let bar = ButtonLocation::Toolbar;
    assert!(app.plugin_button_running(bar, 0));

    // 当前标签是第二个文档：「停止」只停止它的运行。
    app.run_plugin_button(bar, 0);
    let cancelled = |app: &App, index: usize| {
        app.plugin_runtime.command_runs.background[index]
            .command
            .started
            .cancel
            .is_cancelled()
    };
    assert!(!cancelled(&app, 0));
    assert!(cancelled(&app, 1));

    // 停止的运行结束后，排队的运行不再开始。另一个文档的运行仍在进行，按钮不再显示为可停止。
    finish_queued(&mut app, 1, BackgroundExit::Cancelled);
    assert_eq!(app.plugin_runtime.command_runs.background.len(), 1);
    assert!(!cancelled(&app, 0));
    assert!(!app.plugin_button_running(bar, 0));
    delete_for_test(&dir).unwrap();
}

/// 关闭窗口时与「停止」一样停止窗口中的后台运行，不留下无法查看也无法停止的进程。
#[test]
fn closing_a_window_stops_its_background_runs() {
    let dir = sample_folder("plugin-run-window-close");
    let plugins = dir.join("plugins");
    manifest(
        &plugins,
        "runs",
        r#"{"id":"runs","name":"Runs","version":"1.0.0","winc":">=0.2.0",
            "permissions":["process"],
            "contributes":{"commands":[{"id":"serve","title":"Serve","command":"tool",
                                        "in":"background"}]}}"#,
    );
    let mut app = app_with(&dir.join("short.rs"), false);
    app.config.plugins_enabled = Some(true);
    app.config.plugins_active.insert("runs".into(), true);
    app.state
        .approve_plugin("runs", "1.0.0", &[Permission::Process]);
    app.receive_plugins(Some(Arc::new(PluginCatalog::load(plugins, &[], || true))));
    assert!(app.run_plugin_command(0));
    let cancel = (app.plugin_runtime.command_runs.background[0]
        .command
        .started
        .cancel)
        .clone();
    let mut winc = crate::winc::Winc::new(None, None);
    let key = winc.add_detached(app);
    winc.add_detached(blank_app(false));
    winc.app(key).request_close_window();
    assert!(winc.app(key).window.hidden);
    assert!(cancel.is_cancelled());
    delete_for_test(&dir).unwrap();
}
