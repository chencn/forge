//! 使用运行配置启动插件命令。

use std::collections::BTreeMap;
use std::sync::Arc;

use winc_config::plugin::{
    CommandStdin, ContextVariable, Platform, Reference, relative_path, substitute,
};
use winc_core::Lines;
use winc_editor::shell::Feed;

use super::super::helper::{bytes_path, host_env, remote_command_launch};
use super::super::shells::program_path;
use crate::app::plugins::background::{
    BackgroundCommand, Destination, PluginCommandFinished, StartedRun, command_input,
};
use crate::app::plugins::hidden::Need;
use crate::app::plugins::logs::LiveOutput;
use crate::app::plugins::problems::PluginProblemRun;
use crate::app::plugins::save_commands::SaveRunKey;
use crate::app::plugins::secrets;
use crate::app::plugins::{
    CandidateMatches, PluginCommand, PluginTarget, ResolvedInput, matches_platform, program_arch,
    program_platform,
};

mod variables;
mod windows;
use super::*;

impl App {
    pub(in crate::app) fn run_plugin_command(&mut self, index: usize) -> bool {
        self.run_plugin_command_at(index, PluginTarget::Active)
    }

    pub(in crate::app) fn run_plugin_command_at(
        &mut self,
        index: usize,
        target: PluginTarget<'_>,
    ) -> bool {
        self.run_plugin_command_with(index, target, false)
    }

    pub(in crate::app) fn run_plugin_command_with(
        &mut self,
        index: usize,
        target: PluginTarget<'_>,
        force_dialog: bool,
    ) -> bool {
        self.run_plugin_command_with_overrides(index, target, force_dialog, &BTreeMap::new())
    }

    pub(in crate::app) fn run_plugin_command_with_overrides(
        &mut self,
        index: usize,
        target: PluginTarget<'_>,
        force_dialog: bool,
        overrides: &BTreeMap<String, ResolvedInput>,
    ) -> bool {
        let Some(command) = self.plugin_command(index).cloned() else {
            return false;
        };
        // 等待运行时输入或确认期间即使切换了标签，也只读取触发命令的文档。
        let target = match (target, command.command.stdin) {
            (PluginTarget::Active, CommandStdin::CodeBlockJson | CommandStdin::SelectionJson) => {
                let Some(doc) = self.editor.active() else {
                    return false;
                };
                PluginTarget::Tab(doc.id)
            }
            _ => target,
        };
        if !self.plugin_command_context_at(target).available(&command) {
            return false;
        }
        // 已有运行确认在等待回答时，需要确认的命令不再询问输入，也不运行。
        if command.command.confirm.is_some() && self.plugin_confirm_pending() {
            return true;
        }
        if let Err(started) = self.plugin_requires(&command, target, force_dialog, overrides) {
            return started;
        }
        let at = self.plugin_command_context_at(target);
        if !command.inputs.is_empty() {
            let project = at.root.map(Path::to_path_buf);
            let base_dir = at.root.or_else(|| at.file_dir()).map(Path::to_path_buf);
            if !force_dialog
                && let Some(resolved) = self.try_remembered_command_inputs(
                    &command,
                    project.as_deref(),
                    base_dir.as_deref(),
                    overrides,
                    &at,
                )
            {
                if self
                    .state
                    .plugin_inputs(project.as_deref(), &command.plugin_id)
                    .is_some()
                {
                    let touch_project = project.clone();
                    self.update_state(move |state| {
                        state.touch_plugin_inputs(touch_project.as_deref());
                    });
                }
                return self.execute_plugin_command(&command, target, &resolved);
            }
            self.open_plugin_input_run_with_overrides(command, target, overrides);
            return true;
        }
        self.execute_plugin_command(&command, target, &BTreeMap::new())
    }

    pub(in crate::app) fn execute_plugin_command(
        &mut self,
        command: &PluginCommand,
        target: PluginTarget<'_>,
        inputs: &BTreeMap<String, ResolvedInput>,
    ) -> bool {
        self.confirm_plugin_command(command, target, inputs)
    }

    pub(in crate::app) fn execute_plugin_command_now(
        &mut self,
        command: &PluginCommand,
        target: PluginTarget<'_>,
        inputs: &BTreeMap<String, ResolvedInput>,
        pinned_document: bool,
    ) -> bool {
        let (entry, background) =
            match self.prepare_plugin_run(command, target, inputs, pinned_document) {
                Ok(prepared) => prepared,
                Err(Halt::Stopped(started)) => return started,
                Err(Halt::Failed(message)) => {
                    self.notify(NoticeKind::Error, message);
                    return false;
                }
            };
        if command.command.terminal && self.terminal_enabled() && background.is_some() {
            let name = entry.config.name.as_str();
            let message = t!("settings-plugin-command-secret-background", name = name);
            self.notify(NoticeKind::Info, message.to_owned());
        }
        let keys = secrets::env_secret_settings(command);
        if keys.is_empty() {
            self.dispatch_plugin_run(entry, background)
        } else {
            self.run_with_plugin_secrets(entry, background, keys)
        }
    }

    /// 展开 `command` 中的变量，返回运行它的配置，后台命令还返回后台运行的方式。`target`、
    /// `inputs` 与 `pinned_document` 同 [`App::execute_plugin_command_now`]。
    pub(in crate::app) fn prepare_plugin_run(
        &mut self,
        command: &PluginCommand,
        target: PluginTarget<'_>,
        inputs: &BTreeMap<String, ResolvedInput>,
        pinned_document: bool,
    ) -> Result<(RunEntry, Option<BackgroundCommand>), Halt> {
        if !self
            .plugin_run_context(target, pinned_document)
            .available(command)
        {
            return Err(Halt::Stopped(false));
        }
        let nearest = self
            .plugin_nearest(command, target, inputs, pinned_document)
            .map_err(Halt::Stopped)?;
        let at = self.plugin_run_context(target, pinned_document);
        let folder = command_folder(at.folder);
        let terminal = command.command.terminal && self.terminal_enabled();
        let kind = self.plugin_command_shell(command, &folder);
        let secrets = secrets::secret_env(command);
        if (kind == ShellKind::Wsl || winc_backend::locate(&folder).is_some())
            && let Some(name) = secrets.iter().find(|name| !shell_name(name))
        {
            let message = t!("settings-plugin-command-unsafe", name = *name);
            return Err(Halt::Failed(message.to_owned()));
        }
        // 远程终端的标准输入由键盘占用，机密值无法经命令行之外的途径传入，命令改在后台运行。
        let terminal = terminal && (secrets.is_empty() || winc_backend::locate(&folder).is_none());
        if !command.broad
            && command.command.shell
            && matches!(kind, ShellKind::Posix | ShellKind::Fish | ShellKind::Wsl)
            && let Some(program) = winc_config::plugin::plain_program(&command.command.run.command)
            && program.contains('\\')
        {
            let message = t!(
                "settings-plugin-command-backslash",
                program = program.as_str()
            );
            return Err(Halt::Failed(message.to_owned()));
        }
        let home = (winc_backend::locate(&folder).is_none() && kind != ShellKind::Wsl)
            .then(std::env::home_dir)
            .flatten()
            .and_then(|home| home.to_str().map(str::to_owned));
        let text = |reference: Reference<'_>| match reference {
            Reference::Setting(key) if command.secret_settings.contains(key) => {
                Some(secrets::marker(key))
            }
            Reference::Setting(key) if command.whole_settings.contains(key) => None,
            Reference::Setting(key) => {
                let value = command.values.get(key)?;
                Some(match &home {
                    Some(home) if command.path_settings.contains(key) => {
                        winc_config::plugin::expand_home(value, home)
                    }
                    _ => value.clone(),
                })
            }
            Reference::Input(key) if command.whole_input(key) => None,
            Reference::Input(key) => inputs.get(key).map(|item| item.substituted.clone()),
            Reference::Context(ContextVariable::PluginDir) => command
                .plugin_dir
                .as_deref()
                .and_then(Path::to_str)
                .map(str::to_owned),
            Reference::Context(variable) => at.value(variable),
            Reference::Nearest(name) => nearest
                .iter()
                .find(|(marker, _)| marker == name)
                .and_then(|(_, level)| native_path(level)),
            Reference::Unknown(_) => None,
        };
        // 值为空的选项代入 `auto`，开头的 `~/` 与路径设置一样只在本机展开。这样的引用按文字
        // 代入一个参数，不按空值去掉。
        let auto = |reference: Reference<'_>| command.auto(reference, inputs, at.platform);
        let get = |reference: Reference<'_>| match (auto(reference), &home) {
            (Some(value), Some(home)) => Some(winc_config::plugin::expand_home(value, home)),
            (Some(value), None) => Some(value.to_owned()),
            (None, _) => text(reference),
        };
        let items = |reference: Reference<'_>| match auto(reference) {
            Some(_) => None,
            None => command.arguments(reference, inputs),
        };
        // 直接启动的程序：本机且不在 WSL 中的后台命令不经 shell 启动，其余写成 shell 中的一个词。
        let local = !terminal && kind != ShellKind::Wsl && winc_backend::locate(&folder).is_none();
        let spawned = !command.command.shell && local;
        let resolved = variables::resolve(
            (&command.command.run, command.command.shell, spawned),
            &folder,
            kind,
            (get, items),
            (at.file_dir(), at.root, command.plugin_dir.as_deref()),
            at.targets.iter().map(PathBuf::as_path).chain(at.file),
            |reference| match reference {
                Reference::Input(key) => inputs.get(key).and_then(|item| item.folder.as_deref()),
                Reference::Nearest(name) => nearest
                    .iter()
                    .find(|(marker, _)| marker == name)
                    .map(|(_, level)| level.as_path()),
                _ => None,
            },
        );
        let mut config = resolved.map_err(|unresolved| Halt::Failed(unresolved.message()))?;
        let windows = at.platform == Some(Platform::Windows);
        let program = (!command.command.shell).then(|| config.command.clone());
        let spawn = program.as_ref().filter(|_| spawned).map(|program| {
            let program = if windows {
                winc_config::plugin::windows_program(program).into_owned()
            } else {
                program.clone()
            };
            // 写成相对路径的程序相对于工作目录，与经 shell 启动时相同。直接交给系统时，Windows
            // 会按 Winc 自己的工作目录查找。
            if Path::new(&program).is_relative() && program.contains(std::path::is_separator) {
                let dir = run_working_directory(&config, &folder);
                dir.join(&program).to_string_lossy().into_owned()
            } else {
                program
            }
        });
        if let Some(program) = &program {
            let line = if windows {
                windows::direct(program, kind)
            } else {
                Some(direct_word(program, kind))
            };
            let Some(line) = line else {
                let declared = command.command.run.command.as_str();
                let message = t!("settings-plugin-command-program", command = declared);
                return Err(Halt::Failed(message.to_owned()));
            };
            config.command = line;
        } else if windows {
            let approved = (!command.broad)
                .then(|| winc_config::plugin::plain_program(&command.command.run.command))
                .flatten();
            let Some(line) = windows::command(&config.command, kind, approved.as_deref()) else {
                let declared = command.command.run.command.as_str();
                let message = t!("settings-plugin-command-program", command = declared);
                return Err(Halt::Failed(message.to_owned()));
            };
            config.command = line;
        }
        let background = (!terminal).then(|| -> Result<_, &'static str> {
            Ok(BackgroundCommand {
                input: command_input(command.command.stdin, at.io_document, || {
                    at.value(ContextVariable::FilePath)
                })?,
                destination: Destination::from_command(
                    &command.command.output,
                    (at.io_document, at.app.editor.active().map(|doc| doc.id)),
                    (&folder, &run_working_directory(&config, &folder)),
                    |path| Some(output_relative(&folder, substitute(path, get)?)),
                )?,
                mask: secrets::input_secrets(command, inputs),
                save_run: command
                    .command
                    .run_on_save
                    .as_ref()
                    .and(at.file)
                    .map(|path| {
                        SaveRunKey::new(
                            command,
                            at.io_document
                                .and_then(|doc| doc.path.as_deref())
                                .unwrap_or(path),
                        )
                    }),
                program: spawn,
                started: Default::default(),
            })
        });
        let background = background
            .transpose()
            .map_err(|message| Halt::Failed(message.to_owned()))?;
        let entry = RunEntry {
            folder,
            config,
            detected: false,
            install: None,
            plugin: Some(Box::new(command.clone())),
            debug: false,
            code: false,
        };
        Ok((entry, background))
    }

    /// 启动已展开的插件命令：后台命令交给后台线程或保存时运行的队列，其余在终端中运行。
    pub(in crate::app) fn dispatch_plugin_run(
        &mut self,
        entry: RunEntry,
        background: Option<BackgroundCommand>,
    ) -> bool {
        if let Some(background) = background {
            if background.save_run.is_some() {
                self.schedule_plugin_save_run(entry, background)
            } else {
                self.run_plugin_in_background(entry, background)
            }
        } else {
            self.start_run(entry);
            true
        }
    }

    pub(in crate::app) fn discard_inactive_plugin_runs(&mut self) {
        if self
            .terminal
            .run_queue
            .iter()
            .all(|start| start.entry.plugin.is_none())
        {
            return;
        }
        let queue = std::mem::take(&mut self.terminal.run_queue);
        let (kept, dropped): (Vec<_>, Vec<_>) = queue.into_iter().partition(|start| {
            start
                .entry
                .plugin
                .as_deref()
                .is_none_or(|command| self.plugin_run_available(command, &start.entry.folder))
        });
        self.terminal.run_queue = kept;
        for start in dropped {
            let name = start.label;
            self.notify(
                NoticeKind::Warning,
                t!("terminal-run-plugin-dropped", name = name).to_owned(),
            );
        }
    }

    /// 在后台线程中运行插件命令，登记运行状态以便停止，在输出记录中写入开始一行，运行途中的
    /// 输出随时写入记录，结束后把结果送回本窗口。
    pub(in crate::app) fn run_plugin_in_background(
        &mut self,
        entry: RunEntry,
        mut command: BackgroundCommand,
    ) -> bool {
        let wake = self.link.proxy.clone();
        if wake.is_none() && !cfg!(test) {
            return false;
        }
        let (plugin, id) =
            (entry.plugin.as_deref()).map_or(("", ""), |plugin| (&plugin.plugin_id, &plugin.id));
        // 声明在终端中运行的命令只在终端模块关闭时改在后台运行。
        let terminal = (entry.plugin.as_deref()).is_some_and(|plugin| plugin.command.terminal);
        let live = LiveOutput::new(command.mask.clone());
        let running = &mut self.plugin_runtime.command_runs.running;
        let title = &entry.config.name;
        let (run, cancel) = running.start((plugin, id), title, terminal, live.clone());
        command.started = StartedRun {
            run,
            plugin: plugin.to_owned(),
            command: id.to_owned(),
            cancel,
            live,
            wake: wake.clone(),
        };
        self.start_plugin_log(plugin, run, &entry.config.name);
        self.refresh_plugin_runs();
        self.request_redraw();
        let problems = self.begin_plugin_problems(&entry);
        // 测试中没有事件循环，命令留在队列中，由测试取出运行。
        let Some(proxy) = wake else {
            #[cfg(test)]
            self.plugin_runtime.command_runs.background.push_back(
                crate::app::plugins::background::TestBackgroundCommand {
                    entry,
                    command,
                    problems,
                },
            );
            return true;
        };
        let tools = self.format.formatter.shell().clone();
        winc_editor::background::spawn_blocking(move || {
            let done = run_background(&tools, entry, command, problems);
            let _ = proxy.send_event(UserEvent::PluginCommandFinished(Box::new(done)));
        });
        true
    }
}

/// 插件命令没有展开成可以运行的配置的原因。
pub(in crate::app) enum Halt {
    /// 命令现在不可用，或在等待后台的查找，值为是否已开始处理。
    Stopped(bool),
    /// 命令无法运行，值为提示的消息。
    Failed(String),
}

/// 返回在后台运行已展开的插件命令 `entry` 的进程和交给它的标准输入，输入的内容为 `input`。
/// `program` 是直接启动的程序，没有时经后台命令所用的 shell 启动。
///
/// 命令在 WSL 发行版或 POSIX 远程主机上运行时，命令行经 [`watched_line`] 包装，标准输入按它的
/// 约定写出并保持打开。
pub(in crate::app) fn background_process(
    tools: &winc_editor::shell::Shell,
    entry: &RunEntry,
    program: Option<String>,
    input: Vec<u8>,
) -> (std::process::Command, Feed) {
    if let Some(program) = program {
        let mut process = tools.command(Path::new(&program));
        process.args(&entry.config.args);
        process.envs(entry.config.env.iter().map(|(key, value)| (key, value)));
        process.current_dir(run_working_directory(&entry.config, &entry.folder));
        return (process, Feed::Once(input));
    }
    let secrets = (entry.plugin.as_deref()).map_or_else(Vec::new, secrets::secret_env);
    let (launch, env) = run_launch_mode(
        &entry.config,
        &entry.folder,
        BACKGROUND_SHELL,
        cfg!(windows),
        Vec::new(),
        false,
        Some(&secrets),
    );
    // 本机 Windows 上不指定 shell，启动方式中没有程序，由 PowerShell 执行。
    let program =
        (launch.program.as_deref()).map_or_else(|| PathBuf::from("powershell.exe"), bytes_path);
    let mut process = tools.command(&program);
    process.args(launch.args.iter().map(|arg| bytes_path(arg)));
    process.envs(
        env.iter()
            .map(|(key, value)| (bytes_path(key), bytes_path(value))),
    );
    if !launch.cwd.is_empty() {
        process.current_dir(bytes_path(&launch.cwd));
    }
    let remote = winc_backend::locate(&run_working_directory(&entry.config, &entry.folder));
    let watched = match &remote {
        Some(at) => remote_shell(at) != ShellKind::PowerShell,
        None => launch_kind(&launch, cfg!(windows)) == ShellKind::Wsl,
    };
    // 远程主机的启动脚本先从标准输入读取机密值，其后才是命令的输入。
    let mut bytes = remote.map_or_else(Vec::new, |at| {
        secret_input(&entry.config, &secrets, remote_shell(&at))
    });
    let feed = if watched {
        bytes.extend_from_slice(format!("{}\n", input.len()).as_bytes());
        bytes.extend_from_slice(&input);
        Feed::Held(bytes)
    } else {
        bytes.extend_from_slice(&input);
        Feed::Once(bytes)
    };
    (process, feed)
}

/// 在当前线程中运行后台插件命令 `command` 直到结束或被停止，返回结果。`tools` 用于启动程序。
pub(in crate::app) fn run_background(
    tools: &winc_editor::shell::Shell,
    entry: RunEntry,
    mut command: BackgroundCommand,
    problems: Option<PluginProblemRun>,
) -> PluginCommandFinished {
    let input = std::mem::take(&mut command.input);
    let cancel = command.started.cancel.clone();
    let (mut process, feed) = background_process(tools, &entry, command.program.take(), input);
    let problems = problems.map(Arc::new);
    let (log, scan) = (command.started.on_output(), problems.clone());
    let live = move |pipe, data: &[u8]| {
        if let Some(scan) = &scan {
            scan.push(pipe, data);
        }
        log(pipe, data);
    };
    let kept = command.destination.kept();
    let output = winc_editor::shell::capture_background(&mut process, feed, &cancel, kept, live);
    command.finish(entry.config.name, problems.as_deref(), output)
}

pub(in crate::app) struct PluginCommandContext<'a> {
    root: Option<&'a Path>,
    folder: Option<&'a Path>,
    file: Option<&'a Path>,
    directory: bool,
    document: Option<&'a winc_editor::Document>,
    io_document: Option<&'a winc_editor::Document>,
    targets: &'a [PathBuf],
    large_selection: Option<&'a str>,
    platform: Option<Platform>,
    app: &'a App,
    target: PluginTarget<'a>,
}

impl<'a> PluginCommandContext<'a> {
    pub(in crate::app) fn platform(&self) -> Option<Platform> {
        self.platform
    }
    pub(in crate::app) fn available(&self, command: &PluginCommand) -> bool {
        self.unavailable(command).is_none()
    }

    /// 返回命令 `command` 在此处不能运行的第一个原因，可以运行时为 `None`。
    pub(in crate::app) fn unavailable(&self, command: &PluginCommand) -> Option<Need> {
        use winc_config::plugin::CommandOutput;
        let selected = || {
            self.io_document
                .is_some_and(|doc| !doc.selection.is_empty())
        };
        let document = || self.io_document.is_some();
        let checks: [(Need, &dyn Fn() -> bool); 16] = [
            (Need::Git, &|| {
                (command.git_variables.iter()).all(|&variable| self.value(variable).is_some())
            }),
            (Need::File, &|| !command.needs_file || self.file.is_some()),
            (Need::Targets, &|| {
                !command.needs_targets
                    || self.file.is_some()
                    || (!self.targets.is_empty()
                        && self.folder.is_some_and(|folder| {
                            self.targets.iter().all(|path| same_host(path, folder))
                        }))
            }),
            (Need::Selection, &|| {
                !command.command.stdin.needs_selection() || selected()
            }),
            // 这里只检查文档类型，实际运行时才解析 Markdown。
            (Need::Markdown, &|| {
                command.command.stdin != CommandStdin::CodeBlockJson
                    || self
                        .io_document
                        .is_some_and(|doc| doc.highlighter.language().id == "markdown")
            }),
            (Need::Document, &|| {
                command.command.stdin != CommandStdin::Document || document()
            }),
            (Need::Selection, &|| {
                !command.command.output.replaces_selection() || selected()
            }),
            (Need::Document, &|| match command.command.output {
                CommandOutput::Insert | CommandOutput::ReplaceDocument => document(),
                _ => true,
            }),
            (Need::File, &|| {
                !command.needs_name || self.file.and_then(winc_editor::file_name).is_some()
            }),
            (Need::Line, &|| {
                !command.needs_line || (self.file.is_some() && self.document.is_some())
            }),
            (Need::Selection, &|| {
                !command.needs_selection
                    || self.large_selection.is_some()
                    || self.selection().is_some()
            }),
            (Need::Root, &|| !command.needs_root || self.root.is_some()),
            (Need::HostOs, &|| {
                !command.needs_host_os || self.platform.is_some()
            }),
            (Need::HostArch, &|| {
                !command.needs_host_arch || program_arch(self.folder).is_some()
            }),
            // 插件目录是本机的路径：插件目录与命令都在本机，命令也不经 `wsl.exe` 在发行版内运行。
            (Need::Local, &|| {
                command.plugin_dir.as_deref().is_none_or(|dir| {
                    on_this_machine(dir)
                        && self.folder.is_none_or(on_this_machine)
                        && self
                            .app
                            .plugin_command_shell(command, &command_folder(self.folder))
                            != ShellKind::Wsl
                })
            }),
            (Need::Platform, &|| {
                matches_platform(command.platforms, self.platform)
            }),
        ];
        if let Some((need, _)) = checks.into_iter().find(|(_, holds)| !holds()) {
            return Some(need);
        }
        let when = command.when.as_ref()?;
        let clause = when.failing(&self.app.interface_input(self.target, self.platform))?;
        Some(Need::When(clause))
    }

    pub(in crate::app) fn root(&self) -> Option<&Path> {
        self.root
    }

    /// 返回项目目录下候选路径的检查结果，没有项目或结果尚未就绪时为 `None`。
    pub(in crate::app) fn candidate_matches(&self) -> Option<&'a CandidateMatches> {
        self.app.plugin_candidate_matches(self.root?)
    }

    pub(in crate::app) fn file_dir(&self) -> Option<&Path> {
        if self.directory {
            self.file
        } else {
            self.file?.parent()
        }
    }

    fn selection(&self) -> Option<ropey::RopeSlice<'_>> {
        let doc = self.io_document?;
        let range = doc.selection.range();
        if range.is_empty() || range.len() > 64 * 1024 {
            return None;
        }
        let slice = doc.text().rope()?.get_slice(range)?;
        (slice.len_bytes() <= 64 * 1024).then_some(slice)
    }

    /// 返回光标或选区端点的行号或列号，从一开始。列号按行首起的 Unicode 标量值计，与状态栏
    /// 显示的列号一致。没有选中文本时选区的起点和终点都是光标。
    fn position(&self, variable: ContextVariable) -> Option<String> {
        self.file?;
        let doc = self.document?;
        let selection = doc.selection;
        let (at, column) = match variable {
            ContextVariable::FileLine => (selection.head, false),
            ContextVariable::FileColumn => (selection.head, true),
            ContextVariable::SelectionStartLine => (selection.from(), false),
            ContextVariable::SelectionStartColumn => (selection.from(), true),
            ContextVariable::SelectionEndLine => (selection.to(), false),
            ContextVariable::SelectionEndColumn => (selection.to(), true),
            _ => return None,
        };
        let (line, col) = doc.text().pos_to_line_col(at);
        Some((if column { col } else { line } + 1).to_string())
    }

    pub(in crate::app) fn value(&self, variable: ContextVariable) -> Option<String> {
        let path = || native_path(self.file?);
        match variable {
            ContextVariable::FilesPaths | ContextVariable::FilesNames => None,
            ContextVariable::ProjectRoot => native_path(self.root?),
            ContextVariable::FilePath => path(),
            ContextVariable::FileDir => native_path(self.file_dir()?),
            ContextVariable::SelectionText => self
                .large_selection
                .map(str::to_owned)
                .or_else(|| Some(self.selection()?.to_string())),

            ContextVariable::FileName => Some(winc_editor::file_name(self.file?)?.into_owned()),
            ContextVariable::FileStem => {
                let name = winc_editor::file_name(self.file?)?;
                if self.directory {
                    return Some(name.into_owned());
                }
                let stem = name
                    .rsplit_once('.')
                    .filter(|(stem, _)| !stem.is_empty())
                    .map_or(name.as_ref(), |(stem, _)| stem);
                Some(stem.to_owned())
            }
            ContextVariable::FileLine
            | ContextVariable::FileColumn
            | ContextVariable::SelectionStartLine
            | ContextVariable::SelectionStartColumn
            | ContextVariable::SelectionEndLine
            | ContextVariable::SelectionEndColumn => self.position(variable),
            ContextVariable::HostOs => Some(self.platform?.key().to_owned()),
            ContextVariable::HostArch => program_arch(self.folder).map(str::to_owned),
            ContextVariable::PluginDir => None,
            ContextVariable::GitRepository => match self.target {
                PluginTarget::Git(git) => native_path(&git.repository),
                _ => None,
            },
            ContextVariable::GitCommit
            | ContextVariable::GitBranch
            | ContextVariable::GitTag
            | ContextVariable::GitStash => match self.target {
                PluginTarget::Git(git) => git.text(variable).map(str::to_owned),
                _ => None,
            },
            ContextVariable::PickerQuery
            | ContextVariable::PickerValue
            | ContextVariable::PickerLabel
            | ContextVariable::PickerDetail => match self.target {
                PluginTarget::Picked(item) => item.text(variable).map(str::to_owned),
                _ => None,
            },
        }
    }
}

impl App {
    pub(in crate::app) fn plugin_command_context(&self) -> PluginCommandContext<'_> {
        self.plugin_command_context_at(PluginTarget::Active)
    }

    pub(in crate::app) fn plugin_io_document(
        &self,
        target: PluginTarget<'_>,
    ) -> Option<&winc_editor::Document> {
        let doc = match target {
            PluginTarget::Active => self.editor.active(),
            PluginTarget::Tab(id) => self.editor.document(id),
            PluginTarget::File(path) => self.editor.documents.iter().find(|doc| {
                doc.path.as_deref() == Some(path) || doc.opened_path.as_deref() == Some(path)
            }),
            PluginTarget::Folder(_) | PluginTarget::Multiple(_) | PluginTarget::Git(_) => None,
            PluginTarget::Picked(item) => return self.plugin_io_document(item.document()),
        }?;
        (!doc.is_pending()).then_some(doc)
    }

    /// 返回运行命令所用的上下文：`pinned_document` 时以命令读写的文档作为当前文档。
    fn plugin_run_context<'a>(
        &'a self,
        target: PluginTarget<'a>,
        pinned_document: bool,
    ) -> PluginCommandContext<'a> {
        let mut at = self.plugin_command_context_at(target);
        if pinned_document {
            at.document = at.io_document;
            at.large_selection = None;
        }
        at
    }

    pub(in crate::app) fn plugin_command_context_at<'a>(
        &'a self,
        target: PluginTarget<'a>,
    ) -> PluginCommandContext<'a> {
        let root = self.editor.root();
        let active = self.editor.active();
        let active_path = active
            .filter(|doc| !doc.is_new_file() && !doc.is_pending())
            .and_then(|doc| doc.path.as_deref());
        let (path, directory) = match target {
            PluginTarget::Active => (active_path, false),
            PluginTarget::File(path) => (Some(path), false),
            PluginTarget::Folder(path) => (Some(path), true),
            PluginTarget::Multiple(_) => (None, false),
            PluginTarget::Tab(id) => (
                self.editor
                    .document(id)
                    .filter(|doc| !doc.is_new_file())
                    .and_then(|_| self.document_file_target(id)),
                false,
            ),
            PluginTarget::Git(git) => (git.file(), false),
            PluginTarget::Picked(item) => {
                return PluginCommandContext {
                    target,
                    ..self.plugin_command_context_at(item.document())
                };
            }
        };
        // Git 菜单的命令以仓库所在的主机和目录为准。
        let place = match target {
            PluginTarget::Active => active.and_then(|doc| doc.path.as_deref()),
            PluginTarget::Git(git) => Some(git.repository.as_path()),
            _ => path,
        };
        let parent = place.and_then(|path| {
            if directory || matches!(target, PluginTarget::Git(_)) {
                Some(path)
            } else {
                path.parent()
            }
        });
        let folder = if matches!(target, PluginTarget::Active) {
            root.or(parent)
        } else {
            root.filter(|root| place.is_none_or(|path| same_host(path, root)))
                .or(parent)
        };
        let file = path.filter(|path| {
            (path.is_absolute() || winc_backend::is_remote(path))
                && folder.is_some_and(|folder| same_host(path, folder))
        });
        let io_document = self.plugin_io_document(target);
        // 后台读出的大文件选区属于当前标签，命令作用于其他文档时不使用。
        let large_selection = self
            .large_plugin_selection()
            .filter(|_| io_document.map(|doc| doc.id) == active.map(|doc| doc.id));
        PluginCommandContext {
            root: root.filter(|root| folder.is_some_and(|folder| same_host(root, folder))),
            folder,
            file,
            directory,
            document: active.filter(|_| !directory && file.is_some() && file == active_path),
            io_document,
            targets: match target {
                PluginTarget::Multiple(paths) => paths,
                _ => &[],
            },
            large_selection,
            platform: program_platform(folder),
            app: self,
            target,
        }
    }
}

impl App {
    /// 返回 `command` 作用于 `target` 时运行的主机，以及在那里开始查找项目目录的目录：文件所在
    /// 的目录，没有文件时为命令的基准目录。命令经 WSL 的 shell 在本机目录中运行时无法确定发行版，
    /// 返回 `None`。
    pub(in crate::app) fn plugin_command_host(
        &self,
        command: &PluginCommand,
        target: PluginTarget<'_>,
    ) -> Option<(winc_editor::format::ToolPlace, PathBuf)> {
        let at = self.plugin_command_context_at(target);
        let folder = command_folder(at.folder);
        if on_this_machine(&folder) && self.plugin_command_shell(command, &folder) == ShellKind::Wsl
        {
            return None;
        }
        let dir = at.file_dir().map_or(folder, Path::to_path_buf);
        Some((winc_editor::format::ToolPlace::of(&dir), dir))
    }

    /// 返回在目录 `folder` 中运行 `command` 所用的 shell 的类别。
    fn plugin_command_shell(&self, command: &PluginCommand, folder: &Path) -> ShellKind {
        let shell = if command.command.terminal && self.terminal_enabled() {
            self.config.terminal_shell.as_deref()
        } else {
            BACKGROUND_SHELL
        };
        plugin_shell(folder, shell)
    }
}

/// 返回命令的基准目录：没有项目和文件目录时为主目录。
fn command_folder(folder: Option<&Path>) -> PathBuf {
    folder
        .map(Path::to_path_buf)
        .or_else(std::env::home_dir)
        .unwrap_or_default()
}

/// 目录 `folder` 中的命令是否在本机运行，而不是在远端主机中运行。
fn on_this_machine(folder: &Path) -> bool {
    winc_backend::locate(folder).is_none()
}

fn same_host(path: &Path, folder: &Path) -> bool {
    winc_editor::host::same_host(path, folder)
}

/// 把 `output.path` 展开后位于命令目录 `folder` 之内的绝对路径换成相对于该目录、以 `/` 分隔的
/// 路径。其他路径原样返回，由调用方拒绝。
fn output_relative(folder: &Path, path: String) -> String {
    let Some(base) = native_path(folder) else {
        return path;
    };
    let windows = base.contains('\\');
    let base = base.trim_end_matches(['/', '\\']);
    match path.strip_prefix(base) {
        Some(rest) if rest.starts_with('/') || (windows && rest.starts_with('\\')) => {
            let rest = &rest[1..];
            if windows {
                rest.replace('\\', "/")
            } else {
                rest.to_owned()
            }
        }
        _ => path,
    }
}

fn native_path(path: &Path) -> Option<String> {
    if let Some(at) = winc_backend::locate(path) {
        if winc_backend::remote::host(&at.target).is_some_and(|host| host.is_windows()) {
            return winc_backend::host_path::windows_text(&at.path);
        }
        return String::from_utf8(at.path).ok();
    }
    path.to_str().map(str::to_owned)
}

/// 后台运行插件命令的本机 shell：不随用户的登录 shell 和终端设置变化，插件按 POSIX shell
/// 编写的命令行在各台机器上含义相同。环境由 [`winc_editor::shell::Shell`] 给出，与语言服务器
/// 和格式化工具相同。Windows 上为 `None`，使用默认的 PowerShell。
const BACKGROUND_SHELL: Option<&str> = if cfg!(windows) { None } else { Some("/bin/sh") };

pub(super) fn plugin_local_shell(folder: &Path, configured: Option<&str>) -> Option<String> {
    if configured.is_some() || cfg!(windows) || winc_backend::is_remote(folder) {
        return configured.map(str::to_owned);
    }
    std::env::var("SHELL")
        .ok()
        .filter(|name| !name.is_empty())
        .or_else(|| Some("/bin/sh".to_owned()))
}

fn plugin_shell(folder: &Path, shell: Option<&str>) -> ShellKind {
    if let Some(at) = winc_backend::locate(folder) {
        return remote_shell(&at);
    }
    let dir = os_bytes(folder.as_os_str());
    let shell = plugin_local_shell(folder, shell);
    let shell = shell
        .as_deref()
        .filter(|_| default_shell_applies(&dir, cfg!(windows)));
    launch_kind(
        &launch(shell, dir, cfg!(windows), Integration::Off),
        cfg!(windows),
    )
}

fn remote_shell(at: &winc_backend::Location) -> ShellKind {
    if winc_backend::remote::host(&at.target).is_some_and(|host| host.is_windows()) {
        ShellKind::PowerShell
    } else {
        ShellKind::Posix
    }
}

/// 返回直接启动的程序 `program` 在 shell 中作为一个词的写法：Unix shell 不会把它当作关键字
/// 或变量赋值，与内置命令同名的程序经 `env` 启动，PowerShell 与 Nushell 中加调用运算符。
fn direct_word(program: &str, kind: ShellKind) -> String {
    const KEYWORDS: &[&str] = &[
        "if", "then", "else", "elif", "fi", "case", "esac", "for", "while", "until", "do", "done",
        "in", "function", "select", "time", "coproc", "begin", "end", "switch", "not", "and", "or",
    ];
    // 加引号不妨碍 shell 查找内置命令，这些名称由 `env` 按 `PATH` 查找外部程序。
    const BUILTINS: &[&str] = &[
        ".",
        ":",
        "[",
        "abbr",
        "alias",
        "argparse",
        "autoload",
        "bg",
        "bind",
        "block",
        "break",
        "builtin",
        "caller",
        "cd",
        "command",
        "commandline",
        "compgen",
        "complete",
        "contains",
        "continue",
        "count",
        "declare",
        "dirs",
        "disown",
        "echo",
        "emit",
        "emulate",
        "enable",
        "eval",
        "exec",
        "exit",
        "export",
        "false",
        "fc",
        "fg",
        "functions",
        "getopts",
        "hash",
        "history",
        "isatty",
        "jobs",
        "kill",
        "let",
        "local",
        "logout",
        "math",
        "noglob",
        "popd",
        "printf",
        "pushd",
        "pwd",
        "random",
        "read",
        "readonly",
        "realpath",
        "return",
        "set",
        "set_color",
        "shift",
        "shopt",
        "source",
        "status",
        "string",
        "suspend",
        "test",
        "times",
        "trap",
        "true",
        "type",
        "typeset",
        "ulimit",
        "umask",
        "unalias",
        "unset",
        "wait",
        "whence",
        "where",
        "which",
        "zmodload",
    ];
    match kind {
        ShellKind::PowerShell => format!("& {}", quoted(program, kind)),
        ShellKind::Nu => format!("^{}", quoted(program, kind)),
        _ if BUILTINS.contains(&program) => format!("env -- {}", quoted(program, kind)),
        _ if program.contains('=') || program.starts_with('-') || KEYWORDS.contains(&program) => {
            quoted(program, kind)
        }
        _ => quote(program, kind),
    }
}

fn quoted(text: &str, kind: ShellKind) -> String {
    match kind {
        ShellKind::PowerShell => format!("'{}'", powershell_single(text)),
        ShellKind::Fish => format!("'{}'", fish_single(text)),
        ShellKind::Nu => format!("\"{}\"", nu_double(text)),
        _ => format!("'{}'", text.replace('\'', r"'\''")),
    }
}

/// 在 WSL 与 POSIX 远程主机上运行插件命令时，保存命令行的环境变量。
pub(super) const RUN_LINE: &str = "WINC_RUN_LINE";

/// 交给登录 shell 的一行：取出 [`RUN_LINE`] 中的命令行交给 `/bin/sh` 执行。只有单引号字符串和
/// 普通的词，sh、bash、zsh、fish、tcsh 与 Nushell 都按原样读出，登录 shell 不解释命令行本身。
pub(super) const LOGIN_RUN: &str =
    r#"exec /bin/sh -c 'c=$WINC_RUN_LINE; unset WINC_RUN_LINE; eval "$c"'"#;

/// 返回后台运行时交给 `/bin/sh` 的一行：守着标准输入运行命令行 `line`。
///
/// 标准输入的第一行是输入的字节数，读出这么多字节交给命令。之后本机一端不再写入，但保持标准
/// 输入打开直到运行结束，所以读到标准输入结束说明本机的 `ssh` 或 `wsl.exe` 已经不在（被停止，
/// 或 Winc 已退出）。没有终端时远端收不到挂断信号，这时若这一行的 shell 仍在运行，守候的进程
/// 就终止整个进程组，命令连同它启动的子进程一起结束。守候的进程在后台运行，不占用标准输出和
/// 标准错误，命令自行结束时不耽误这一行结束和连接关闭。
pub(super) fn watched_line(line: &str) -> String {
    format!(
        concat!(
            "c={}; IFS= read -r n; {{ [ \"$n\" = 0 ] || head -c \"$n\"; ",
            "{{ cat; kill -0 $$ && kill -9 0; }} <&3 >/dev/null 2>&1 3<&- & }} 3<&0",
            " | {{ unset n; eval \"$c\"; }}"
        ),
        quoted(line, ShellKind::Posix)
    )
}

/// 返回 `script` 在 `printf` 格式中的写法：字母、数字、空格和 `_./:=,+-` 之外的字节写成三位八进制
/// 转义。结果放在 sh 的双引号内、各种登录 shell 的单引号内都按原样读出。
fn printf_literal(script: &str) -> String {
    let mut literal = String::with_capacity(script.len());
    for byte in script.bytes() {
        if byte.is_ascii_alphanumeric() || b" _./:=,+-".contains(&byte) {
            literal.push(char::from(byte));
        } else {
            literal.push_str(&format!("\\{byte:03o}"));
        }
    }
    literal
}

/// 返回 `name` 能否作为 shell 的变量名，传递机密值的变量须如此。
fn shell_name(name: &str) -> bool {
    !name.starts_with(|c: char| c.is_ascii_digit())
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// 返回运行远程插件命令时先写入标准输入的一行，给出 `names` 中各变量的值；没有时为空。
///
/// POSIX 主机上是赋值语句的 `printf` 格式，Windows 主机上是各变量的名称和编码后的值。
fn secret_input(config: &RunConfig, names: &[&str], kind: ShellKind) -> Vec<u8> {
    if names.is_empty() {
        return Vec::new();
    }
    let values = (config.env.iter()).filter(|(key, _)| names.contains(&key.as_str()));
    let mut line = if kind == ShellKind::PowerShell {
        let encode = winc_backend::remote::encode_powershell;
        let pairs: Vec<_> = values
            .map(|(key, value)| format!("{key}:{}", encode(value)))
            .collect();
        pairs.join(" ")
    } else {
        let assignments: Vec<_> = values
            .map(|(key, value)| format!("{key}={}", quoted(value, kind)))
            .collect();
        printf_literal(&format!("export {}", assignments.join(" ")))
    };
    line.push('\n');
    line.into_bytes()
}

/// 读取 [`secret_input`] 写出的一行并设置变量。逐字节读取，其后的输入留给命令。
const READ_SECRETS_POWERSHELL: &str = concat!(
    "$in = [Console]::OpenStandardInput(); $line = ''\n",
    "while (($byte = $in.ReadByte()) -ge 0 -and $byte -ne 10) { $line += [char]$byte }\n",
    "foreach ($pair in $line.Split(' ')) {\n",
    "  $name, $value = $pair.Split(':')\n",
    "  $value = [Text.Encoding]::Unicode.GetString([Convert]::FromBase64String($value))\n",
    "  [Environment]::SetEnvironmentVariable($name, $value)\n",
    "}\n",
);

/// 同 [`READ_SECRETS_POWERSHELL`]，用于 POSIX 主机。暂存这一行的变量取不与插件变量重名的名字。
const READ_SECRETS_SH: &str =
    r#"IFS= read -r winc_line && eval "$(printf "$winc_line")" && unset winc_line && "#;

/// PowerShell 脚本的第一行：关掉进度信息。以 `-EncodedCommand` 运行而输出被接走时，进度信息会以
/// CLIXML 写进标准错误，混进命令的输出。
pub(super) const QUIET_PROGRESS: &str = "$ProgressPreference = 'SilentlyContinue'\n";

pub(super) fn remote_run_launch(
    at: &winc_backend::Location,
    config: &RunConfig,
    terminal: bool,
    plugin: bool,
    secrets: &[&str],
) -> Launch {
    // 终端中运行的命令不带机密值，见 [`App::prepare_plugin_run`]。
    let plain = || (config.env.iter()).filter(|(key, _)| !secrets.contains(&key.as_str()));
    let host = winc_backend::remote::host(&at.target);
    let settings_shell = remote_shell(at) == ShellKind::PowerShell;
    let dir = host
        .filter(|host| host.is_windows())
        .and_then(|_| winc_backend::host_path::windows_text(&at.path))
        .unwrap_or_else(|| String::from_utf8_lossy(&at.path).into_owned());
    let line = if settings_shell {
        let kind = ShellKind::PowerShell;
        let mut script = format!(
            "{QUIET_PROGRESS}try {{ Set-Location -ErrorAction Stop -LiteralPath {} }} \
             catch {{ [Console]::Error.WriteLine(\"$_\"); exit 1 }}\n",
            quoted(&dir, kind)
        );
        if !secrets.is_empty() {
            script.push_str(READ_SECRETS_POWERSHELL);
        }
        // 用户为这台主机设置的变量在前，命令自己的变量在后，同名时后者生效。
        let host_env = host_env::powershell_env(&at.target, &[], terminal);
        if !host_env.is_empty() {
            script.push_str(host_env.trim_end());
            script.push('\n');
        }
        for (key, value) in plain() {
            script.push_str(&format!(
                "[Environment]::SetEnvironmentVariable({}, {})\n",
                quoted(key, kind),
                quoted(value, kind)
            ));
        }
        script.push_str(&command_line(config, kind));
        script.push_str(
            "\nif ($null -ne $LASTEXITCODE) { exit $LASTEXITCODE }\nif (-not $?) { exit 1 }",
        );
        let script = winc_backend::remote::encode_powershell(&script);
        format!("powershell.exe -NoLogo -EncodedCommand {script}")
    } else {
        // 远程主机先用用户的登录 shell 解释这一行，因此其中只有各种 shell 都按原样读出的写法，
        // 脚本本身编码后由 `/bin/sh` 解码执行。插件的命令行再交给 `/bin/sh`，项目的运行配置交给
        // 登录 shell。
        let kind = ShellKind::Posix;
        let read = if secrets.is_empty() {
            ""
        } else {
            READ_SECRETS_SH
        };
        let mut run = format!("{read}cd {} && exec env --", quoted(&dir, kind));
        // 用户为这台主机设置的变量在前，命令自己的变量在后，同名时后者生效。
        run.push_str(&host_env::posix_env_words(&at.target, &[], terminal));
        for (key, value) in plain() {
            run.push(' ');
            run.push_str(&quoted(&format!("{key}={value}"), kind));
        }
        let line = command_line(config, kind);
        let command = if plugin {
            let line = match terminal {
                true => line,
                false => watched_line(&line),
            };
            let line = format!("{RUN_LINE}={line}");
            run.push(' ');
            run.push_str(&quoted(&line, kind));
            quoted(LOGIN_RUN, kind)
        } else {
            quoted(&line, kind)
        };
        let flags = if terminal { "-lic" } else { "-lc" };
        // 为这台主机设置了 shell 时用它，否则用那里的 `$SHELL`。
        let own = crate::app::remote::hosts::shell(&at.target);
        let shell = (own.as_deref().and_then(program_path))
            .map_or(r#""${SHELL:-/bin/sh}""#.to_owned(), |shell| {
                quoted(&shell, kind)
            });
        run.push_str(&format!(" {shell} {flags} {command}"));
        format!(
            r#"exec /bin/sh -c 'eval "$(printf "{}")"'"#,
            printf_literal(&run)
        )
    };
    remote_command_launch(at, line, terminal)
}

#[cfg(test)]
mod tests;
