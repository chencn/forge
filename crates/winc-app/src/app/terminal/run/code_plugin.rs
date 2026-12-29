//! 代码插件经 `winc/openTerminal` 打开的终端：程序不经 shell，按参数直接启动，标签作为运行
//! 标签放在终端面板中，退出后保留输出。

use std::path::PathBuf;

use cpui_render::Rect;
#[cfg(windows)]
use winc_config::plugin::windows_program;
use winc_editor::shell::Shell;
use winc_pty::protocol::{Size, ToHelper};

use super::super::python::TermPython;
use super::super::{
    DEFAULT_HEIGHT, DEFAULT_WIDTH, Dock, MIN_HEIGHT, MIN_WIDTH, Request, grid_slack,
};
use super::*;

/// 插件要打开的终端。
pub(in crate::app) struct PluginTerminal {
    /// 程序和参数。
    pub(in crate::app) argv: Vec<String>,
    /// 工作目录，本机的绝对路径。
    pub(in crate::app) cwd: PathBuf,
    /// 在用户环境之上额外设置的环境变量。
    pub(in crate::app) env: Vec<(String, String)>,
    /// 标签上显示的名字。
    pub(in crate::app) title: String,
    /// 是否切到新标签并把焦点交给它。
    pub(in crate::app) show: bool,
}

/// 等用户 shell 的环境取到以后才能启动的终端：环境里缺的是用户 shell 的变量。
pub(in crate::app::terminal) struct EnvWait {
    /// 启动请求，环境在启动时才补全。
    start: RunStart,
    /// 在用户环境之上额外设置的环境变量。
    extra: Vec<(String, String)>,
}

/// 设置环境变量 `key`，替换已有的同名变量。Windows 上变量名不区分大小写。
fn set_env(env: &mut Env, key: Vec<u8>, value: Vec<u8>) {
    env.retain(|(old, _)| match cfg!(windows) {
        true => !old.eq_ignore_ascii_case(&key),
        false => *old != key,
    });
    env.push((key, value));
}

/// Windows 的程序 `name` 是否为带目录的相对路径。
#[cfg(windows)]
fn relative_program(name: &str) -> bool {
    use std::path::{Component, Path};
    name.contains(['\\', '/', ':'])
        && !matches!(
            Path::new(name).components().next(),
            Some(Component::Prefix(_) | Component::RootDir)
        )
}

impl App {
    /// 排入启动 `spec` 的请求，返回为新标签保留的编号。
    ///
    /// `spec.show` 为真时显示终端面板：辅助进程在面板排好版以后才建标签，所以面板收起时也要先
    /// 展开。为假时面板的展开状态和焦点都不变，标签建在面板里，用户之后可以在标签栏找到。
    /// `shell` 是用户的 shell 环境，程序在其中的 `PATH` 里查找；环境还没有取到时，终端在取到之后
    /// 才启动。
    ///
    /// # Errors
    ///
    /// 终端模块没有开启，或辅助进程无法启动时返回说明。
    pub(in crate::app) fn open_plugin_terminal(
        &mut self,
        spec: PluginTerminal,
        shell: &Shell,
    ) -> Result<(u16, u64), String> {
        if !self.terminal_enabled() {
            return Err(t!("plugin-log-code-terminal-off").to_owned());
        }
        if self.terminal.crashed {
            self.restart_terminal_tab();
        }
        let mut words = spec.argv.into_iter();
        let program = words.next().unwrap_or_default();
        #[cfg(windows)]
        let program = match windows_program(&program) {
            // 相对路径按终端的工作目录解析。
            name if relative_program(&name) => spec.cwd.join(&*name).to_string_lossy().into_owned(),
            name => name.into_owned(),
        };
        let config = RunConfig {
            name: spec.title,
            command: program,
            args: words.collect(),
            cwd: None,
            env: spec.env.clone(),
            depends_on: Vec::new(),
            depends_order: Default::default(),
        };
        let launch = Launch {
            program: Some(config.command.clone().into_bytes()),
            args: config
                .args
                .iter()
                .cloned()
                .map(String::into_bytes)
                .collect(),
            login: false,
            cwd: os_bytes(spec.cwd.as_os_str()),
            remote: None,
        };
        let banner = banner(&config, launch_kind(&launch, cfg!(windows)));
        let id = self.terminal.reserve_id();
        let instance = self.terminal.reserve_instance();
        let label = config.name.clone();
        let entry = RunEntry {
            folder: spec.cwd,
            config,
            detected: false,
            install: None,
            plugin: None,
            debug: false,
            code: true,
        };
        let start = RunStart {
            entry,
            launch,
            env: Vec::new(),
            banner,
            label,
            replaces: None,
            reserved: Some(id),
            instance: Some(instance),
            quiet: !spec.show,
        };
        // 环境没有取到时不能用不完整的环境启动：在后台取到以后再排入。
        match self.link.proxy.clone().filter(|_| !shell.is_ready()) {
            Some(proxy) => {
                if self.terminal.env_wait.is_empty() {
                    self.format.formatter.prepare(move || {
                        let _ = proxy.send_event(UserEvent::FormatterReady);
                    });
                }
                let extra = spec.env;
                self.terminal.env_wait.push(EnvWait { start, extra });
            }
            None => {
                let env = self.plugin_environment(shell, spec.env);
                self.terminal.run_queue.push(RunStart { env, ..start });
            }
        }
        match spec.show {
            true => self.reveal_run_panel(None, true),
            false => self.start_hidden_terminal(),
        }
        if let Some(error) = self.terminal.error.clone() {
            self.stop_plugin_terminal((id, instance));
            return Err(error.to_string());
        }
        if spec.show {
            self.focus_terminal_dock(Dock::Primary);
        }
        Ok((id, instance))
    }

    /// 启动辅助进程并让排队的终端建出标签，面板的展开状态和焦点不变。
    fn start_hidden_terminal(&mut self) {
        self.ensure_terminal_panel_group();
        self.start_terminal();
        self.sync_terminal();
    }

    /// 新建的标签使用的尺寸和网格放不下一整行的零头。
    ///
    /// 默认面板已经排进布局（`shown`）时取它的尺寸。面板收起时按它展开后在默认位置的大小
    /// 估算，展开后再按实际的大小调整。
    pub(in crate::app::terminal) fn terminal_spawn_size(&self, shown: bool) -> (Size, f32) {
        if shown {
            return (self.terminal_size(), self.terminal_slack());
        }
        let editor = self.layout.editor;
        let card = match self.dock_right(Dock::Primary) {
            true => {
                let width = match self.terminal.width {
                    width if width > 0.0 => width,
                    _ => DEFAULT_WIDTH,
                };
                Rect::new(0.0, 0.0, width.max(MIN_WIDTH), editor.h)
            }
            false => {
                let height = match self.terminal.height {
                    height if height > 0.0 => height,
                    _ => DEFAULT_HEIGHT,
                };
                Rect::new(0.0, 0.0, editor.w.max(MIN_WIDTH), height.max(MIN_HEIGHT))
            }
        };
        let content = self.terminal_content_card_in(card);
        let group = self.terminal_group_card_in(card);
        (
            self.grid_size(content),
            grid_slack(group, self.fonts.terminal_line_height),
        )
    }

    /// 返回插件终端的环境：终端自己需要的变量，`shell` 中用户 shell 的变量，最后是 `extra`。
    ///
    /// `shell` 的环境尚未取到时只含另外两部分。
    fn plugin_environment(&self, shell: &Shell, extra: Vec<(String, String)>) -> Env {
        let prompt = self.config.terminal_prompt != Some(false);
        let mut env = environment(
            std::env::vars_os().collect(),
            prompt,
            &TermPython::Found,
            false,
        );
        for (key, value) in shell.vars_now().iter().flat_map(|vars| vars.iter()) {
            set_env(&mut env, os_bytes(key), os_bytes(value));
        }
        for (key, value) in extra {
            set_env(&mut env, key.into_bytes(), value.into_bytes());
        }
        env
    }

    /// 用户 shell 的环境取到以后，把等着它的插件终端排入启动队列并交给辅助进程。
    pub(in crate::app) fn start_env_waiting_terminals(&mut self) {
        let shell = self.format.formatter.shell().clone();
        if self.terminal.env_wait.is_empty() || !shell.is_ready() {
            return;
        }
        for EnvWait { start, extra } in std::mem::take(&mut self.terminal.env_wait) {
            let env = self.plugin_environment(&shell, extra);
            self.terminal.run_queue.push(RunStart { env, ..start });
        }
        if self.terminal.client.is_none() {
            self.start_terminal();
        }
        self.sync_terminal();
        self.request_redraw();
    }

    /// 结束编号和实例号为 `handle` 的终端中的程序，标签保留。还没有启动的不再启动，此时返回 `true`。
    pub(in crate::app) fn stop_plugin_terminal(&mut self, handle: (u16, u64)) -> bool {
        if self.drop_queued_plugin_terminal(handle) {
            return true;
        }
        let (tab, instance) = handle;
        let Some(at) = self.terminal.group_of(tab) else {
            return false;
        };
        self.with_terminal_group(at, |app| {
            let t = &mut app.terminal;
            let Some(found) = t
                .by_id(tab)
                .filter(|found| found.instance == instance && found.ended.is_none())
            else {
                return;
            };
            found.stopped = true;
            if let Some(client) = &t.client {
                client.send(&ToHelper::Stop { tab });
            }
        });
        false
    }

    /// 清除仍在启动队列或等待环境队列中的插件终端 `handle`，返回是否移除了条目。
    pub(in crate::app) fn drop_queued_plugin_terminal(&mut self, handle: (u16, u64)) -> bool {
        let t = &mut self.terminal;
        let before = t.run_queue.len() + t.env_wait.len();
        t.run_queue.retain(|start| !start.matches_handle(handle));
        t.env_wait.retain(|wait| !wait.start.matches_handle(handle));
        t.run_queue.len() + t.env_wait.len() != before
    }

    /// `handle` 是否仍在启动队列或等待环境队列中。
    pub(in crate::app) fn plugin_terminal_queued(&self, handle: (u16, u64)) -> bool {
        self.terminal
            .run_queue
            .iter()
            .any(|start| start.matches_handle(handle))
            || self
                .terminal
                .env_wait
                .iter()
                .any(|wait| wait.start.matches_handle(handle))
    }

    /// 向辅助进程要编号和实例号为 `handle` 的终端的全部内容，返回请求的编号。标签还没有建出来
    /// 或实例不匹配时返回 `None`。
    pub(in crate::app) fn request_plugin_output(&mut self, handle: (u16, u64)) -> Option<u32> {
        let (tab, instance) = handle;
        let at = self.terminal.group_of(tab)?;
        let matches = self.with_terminal_group(at, |app| {
            app.terminal
                .by_id(tab)
                .is_some_and(|found| found.instance == instance)
        });
        if !matches {
            return None;
        }
        let t = &mut self.terminal;
        let client = t.client.as_ref()?;
        t.next_request = t.next_request.wrapping_add(1);
        let id = t.next_request;
        t.requests.push((id, tab, Request::Plugin));
        client.send(&ToHelper::Output {
            tab,
            id,
            start: 0,
            end: u64::MAX,
        });
        Some(id)
    }

    /// 编号和实例号为 `handle` 的终端是否已经交给辅助进程（含拆分出的窗格）。
    pub(in crate::app) fn plugin_terminal_spawned(&self, handle: (u16, u64)) -> bool {
        let (tab, instance) = handle;
        let Some(at) = self.terminal.group_of(tab) else {
            return false;
        };
        let tabs = if at == self.terminal.group_at {
            &self.terminal.tabs
        } else {
            &self.terminal.groups[at].tabs
        };
        tabs.iter()
            .flat_map(crate::app::terminal::TermTab::panes)
            .any(|found| found.id == tab && found.instance == instance)
    }

    /// 若 `handle` 仍在启动或环境等待队列中，改为前台显示并展开面板；返回是否命中队列。
    pub(in crate::app) fn reveal_queued_plugin_terminal(&mut self, handle: (u16, u64)) -> bool {
        let mut found = false;
        for start in &mut self.terminal.run_queue {
            if start.matches_handle(handle) {
                start.quiet = false;
                found = true;
            }
        }
        for wait in &mut self.terminal.env_wait {
            if wait.start.matches_handle(handle) {
                wait.start.quiet = false;
                found = true;
            }
        }
        if found {
            self.reveal_run_panel(None, true);
            self.focus_terminal_dock(Dock::Primary);
        }
        found
    }

    /// 切到编号和实例号为 `handle` 的终端并把焦点交给它，所在的面板收起时先展开。
    pub(in crate::app) fn show_plugin_terminal(&mut self, handle: (u16, u64)) {
        if !self.plugin_terminal_spawned(handle) {
            return;
        }
        let tab = handle.0;
        let Some(at) = self.terminal.group_of(tab) else {
            return;
        };
        if let Some(document) = self.terminal.editor_at(at) {
            self.focus_editor_terminal_document(document);
            self.select_terminal_id(tab);
            return;
        }
        self.finish_terminal_rename(true);
        self.focus_terminal_group(at);
        let dock = self.terminal.group_dock(at);
        self.hide_aux_tab(dock);
        if !self.terminal.dock_visible(dock) {
            self.reveal_terminal_dock(dock);
            self.set_dock_open(dock, true);
        }
        self.select_terminal_id(tab);
        self.relayout();
        self.reset_blink();
        self.request_redraw();
    }
}
