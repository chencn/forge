//! 本窗口中正在后台运行的插件命令：登记各次运行的取消句柄和运行途中的输出，供按钮显示运行
//! 状态、停止运行和随时写入输出记录。

use winc_editor::shell::Cancel;

use super::logs::LiveOutput;
use super::save_commands::SaveRunKey;
use super::*;
use winc_layout::PluginRunsListed;

/// 一次正在后台运行的插件命令。
#[derive(Debug)]
pub(crate) struct RunningCommand {
    /// 本窗口内的运行编号。
    pub(crate) run: u64,
    /// 所属插件的标识。
    pub(crate) plugin: String,
    /// 命令的完整标识。
    pub(crate) command: String,
    /// 命令的标题。
    pub(crate) title: String,
    /// 命令是否声明在终端中运行，因终端模块关闭而在后台运行。
    pub(crate) terminal: bool,
    /// 取消这次运行的句柄。
    cancel: Cancel,
    /// 运行途中读到、尚未写入输出记录的输出。
    pub(in crate::app) live: LiveOutput,
    /// 由保存文档触发时该文档的路径，其余运行为 `None`。
    saved: Option<PathBuf>,
    /// 保存时运行的命令合并重复请求所用的键。这次运行期间再次保存时按它排队，结束后再运行。
    key: Option<SaveRunKey>,
}

/// 本窗口中正在后台运行的插件命令，按开始的先后排列。丢弃时（窗口去掉或应用退出）停止全部
/// 运行并终止它们的进程。
#[derive(Debug, Default)]
pub(crate) struct Running {
    /// 下一次运行的编号。
    next: u64,
    commands: Vec<RunningCommand>,
    /// 正在为保存文档开始命令时为该文档的路径，期间开始的运行随之记下。
    saving: Option<PathBuf>,
    /// 下一次开始的运行合并重复请求所用的键。
    pub(in crate::app) next_key: Option<SaveRunKey>,
}

impl Running {
    /// 返回一个新的运行编号，用于不经 [`Self::start`] 登记的运行，如代码插件的进程。
    pub(in crate::app) fn next_run(&mut self) -> u64 {
        self.next += 1;
        self.next
    }

    /// 登记插件 `plugin` 的命令 `command`（标题为 `title`）开始运行，运行途中的输出存入
    /// `live`，返回运行编号和取消句柄。`terminal` 为命令是否声明在终端中运行。
    pub(in crate::app) fn start(
        &mut self,
        (plugin, command): (&str, &str),
        title: &str,
        terminal: bool,
        live: LiveOutput,
    ) -> (u64, Cancel) {
        self.next += 1;
        let cancel = Cancel::default();
        self.commands.push(RunningCommand {
            run: self.next,
            plugin: plugin.to_owned(),
            command: command.to_owned(),
            title: title.to_owned(),
            terminal,
            cancel: cancel.clone(),
            live,
            saved: self.saving.clone(),
            key: self.next_key.take(),
        });
        (self.next, cancel)
    }

    /// 返回全部正在运行的命令，按开始的先后排列。
    pub(in crate::app) fn commands(&self) -> impl Iterator<Item = &RunningCommand> {
        self.commands.iter()
    }

    /// 移除已结束的运行 `run`，返回它的登记。
    pub(in crate::app) fn finish(&mut self, run: u64) -> Option<RunningCommand> {
        let index = self
            .commands
            .iter()
            .position(|command| command.run == run)?;
        Some(self.commands.remove(index))
    }

    /// 返回按钮按下时停止的命令 `command`（完整标识）的运行：不是由保存触发的运行，以及由保存
    /// 当前文档（路径为 `active`）触发的运行。
    fn of_button<'a>(
        &'a self,
        command: &'a str,
        active: Option<&'a Path>,
    ) -> impl Iterator<Item = &'a RunningCommand> {
        self.commands.iter().filter(move |running| {
            running.command == command
                && (running.saved.as_deref()).is_none_or(|saved| Some(saved) == active)
        })
    }

    /// 返回插件 `plugin` 正在运行的命令，按开始的先后排列。
    pub(in crate::app) fn of_plugin<'a>(
        &'a self,
        plugin: &'a str,
    ) -> impl Iterator<Item = &'a RunningCommand> {
        self.commands
            .iter()
            .filter(move |running| running.plugin == plugin)
    }

    /// 停止运行 `run`，返回它的登记，已结束时为 `None`。
    fn stop(&self, run: u64) -> Option<&RunningCommand> {
        let found = self.commands.iter().find(|running| running.run == run)?;
        found.cancel.cancel();
        Some(found)
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        for running in &self.commands {
            running.cancel.cancel();
        }
    }
}

/// 返回已安装插件的标识，清单无法读取时为 `None`。
pub(super) fn installed_id(installed: &InstalledPlugin) -> Option<&str> {
    installed
        .manifest
        .as_ref()
        .ok()
        .map(|plugin| plugin.id.as_str())
}

impl App {
    /// 返回插件列表中第 `index` 个插件的标识。
    pub(in crate::app) fn plugin_id_at(&self, index: usize) -> Option<String> {
        let catalog = self.plugins.as_ref()?.catalog.as_ref()?;
        installed_id(catalog.plugins.get(index)?).map(str::to_owned)
    }

    /// 返回插件列表中第 `index` 个插件的标识，被同标识的其他插件取代的插件为 `None`。
    pub(in crate::app) fn own_plugin_id(&self, index: usize) -> Option<&str> {
        let catalog = self.plugins.as_ref()?.catalog.as_ref()?;
        installed_id(
            catalog
                .plugins
                .get(index)
                .filter(|each| each.owns_values())?,
        )
    }

    /// 按正在运行的命令和输出记录重新列出各插件设置页「后台命令」一组的内容。
    pub(in crate::app) fn refresh_plugin_runs(&mut self) {
        let catalog = self
            .plugins
            .as_ref()
            .and_then(|plugins| plugins.catalog.as_ref());
        let runs = &self.plugin_runtime.command_runs;
        let listed = catalog.map_or_else(Vec::new, |catalog| {
            (catalog.plugins.iter())
                .map(|installed| {
                    let id = installed_id(installed).unwrap_or_default();
                    PluginRunsListed {
                        running: (runs.running.of_plugin(id))
                            .map(|running| (running.run, running.title.clone(), running.terminal))
                            .collect(),
                        logged: runs.logs.runs(id),
                        commands: (installed.manifest.as_ref())
                            .is_ok_and(|plugin| !plugin.commands.is_empty()),
                    }
                })
                .collect()
        });
        self.settings.listed.plugin_runs = listed;
        // 选中的运行已结束时改选输出记录一行，不落到换到同一位置的其他运行上。
        if let Setting::PluginRun(plugin, run) = self.settings.selected
            && self.settings.listed.plugin_run(plugin, run).is_none()
        {
            self.settings.selected = Setting::PluginLog(plugin);
        }
    }

    /// 返回运行命令 `command` 的按钮此时按下会停止的运行（见 [`Running::of_button`]）。
    fn button_runs<'a>(&'a self, command: &'a str) -> impl Iterator<Item = u64> + 'a {
        let active = self
            .plugin_button_document()
            .and_then(|doc| doc.path.as_deref());
        let runs = self
            .plugin_runtime
            .command_runs
            .running
            .of_button(command, active);
        runs.map(|running| running.run)
    }

    /// 运行命令 `command`（完整标识）的按钮是否显示为可停止：有按下时会停止的后台运行，或命令
    /// 在等待需要的程序的查找结果，找到后开始运行。
    pub(in crate::app) fn button_command_running(&self, command: &str) -> bool {
        let active = self.plugin_button_document().map(|doc| doc.id);
        self.button_runs(command).next().is_some()
            || self
                .plugin_runtime
                .command_runs
                .requires
                .waiting(command, active)
    }

    /// 按钮的「停止」：停止按钮运行的命令 `command`（完整标识）由按钮、菜单或快捷键开始的运行，
    /// 以及由保存当前文档触发的运行。由保存其他文档触发的运行不受影响。同样范围内等待查找结果
    /// 的不再开始运行。返回是否有这样的运行。
    pub(in crate::app) fn stop_button_command(&mut self, command: &str) -> bool {
        let active = self.plugin_button_document().map(|doc| doc.id);
        let waiting = self
            .plugin_runtime
            .command_runs
            .requires
            .cancel(command, active);
        let mut found = false;
        for run in self.button_runs(command).collect::<Vec<_>>() {
            found |= self.stop_plugin_run(run);
        }
        self.request_redraw();
        found || waiting
    }

    /// 停止运行 `run`，丢弃这次运行期间因再次保存而排队、结束后再运行的请求，返回它是否还在
    /// 运行。
    fn stop_plugin_run(&mut self, run: u64) -> bool {
        let Some(stopped) = self.plugin_runtime.command_runs.running.stop(run) else {
            return false;
        };
        if let Some(key) = &stopped.key {
            self.link
                .shared
                .plugin_save_runs
                .borrow_mut()
                .drop_queued(key);
        }
        true
    }

    /// 关闭窗口时停止本窗口的全部后台运行，与「停止」一样终止它们的进程并丢弃排队的运行。等待
    /// 查找结果的命令不再开始运行。
    pub(in crate::app) fn stop_all_plugin_runs(&mut self) {
        self.plugin_runtime.command_runs.requires.cancel_all();
        let runs: Vec<u64> = (self.plugin_runtime.command_runs.running.commands())
            .map(|running| running.run)
            .collect();
        for run in runs {
            self.stop_plugin_run(run);
        }
    }

    /// 运行 `start`，期间开始的后台运行记为由保存文档 `path` 触发。
    pub(in crate::app) fn starting_for_save<R>(
        &mut self,
        path: Option<PathBuf>,
        start: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let before = std::mem::replace(&mut self.plugin_runtime.command_runs.running.saving, path);
        let result = start(self);
        self.plugin_runtime.command_runs.running.saving = before;
        result
    }

    /// 返回正在开始的运行由保存哪个文档触发。
    pub(in crate::app) fn plugin_saving(&self) -> Option<PathBuf> {
        self.plugin_runtime.command_runs.running.saving.clone()
    }

    /// 插件设置页正在运行的命令一行的「停止」：停止第 `plugin` 个插件的运行 `run`，运行已结束
    /// 时什么也不做。
    pub(in crate::app) fn stop_plugin_page_run(&mut self, plugin: usize, run: u64) {
        if self.settings.listed.plugin_run(plugin, run).is_some() {
            self.stop_plugin_run(run);
            self.request_redraw();
        }
    }
}
