//! 插件设置页「后台命令」一组：本窗口中正在运行的命令及其「停止」按钮，以及输出记录。

use super::*;

/// 插件设置页「后台命令」一组的内容。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct PluginRunsListed {
    /// 本窗口中正在运行的命令：运行编号、标题，以及是否因终端模块关闭而没有在终端中运行，按
    /// 开始的先后排列。
    pub(crate) running: Vec<(u64, String, bool)>,
    /// 本窗口的输出记录中有几次运行。
    pub(crate) logged: usize,
    /// 插件是否声明了命令。没有命令、也没有运行记录的插件不显示这一组。
    pub(crate) commands: bool,
}

impl Listed {
    /// 返回插件设置页的「后台命令」一组，插件没有命令也没有运行记录时为 `None`。
    pub(super) fn plugin_runs_section(&self, plugin: usize) -> Option<Section> {
        let runs = self.plugin_runs.get(plugin)?;
        if !runs.commands && runs.logged == 0 && runs.running.is_empty() {
            return None;
        }
        let mut items: Vec<Setting> = (runs.running.iter())
            .map(|&(run, ..)| Setting::PluginRun(plugin, run))
            .collect();
        items.push(Setting::PluginLog(plugin));
        Some(Section {
            title: Some(t!("settings-plugin-runs")),
            items,
        })
    }

    /// 返回插件 `plugin` 正在运行的运行 `run` 的运行编号、标题和是否因终端模块关闭而没有在
    /// 终端中运行，已结束时为 `None`。
    pub(crate) fn plugin_run(&self, plugin: usize, run: u64) -> Option<&(u64, String, bool)> {
        let running = &self.plugin_runs.get(plugin)?.running;
        running.iter().find(|(id, ..)| *id == run)
    }

    /// 返回插件 `plugin` 的输出记录中有几次运行。
    pub(crate) fn plugin_logged(&self, plugin: usize) -> usize {
        self.plugin_runs.get(plugin).map_or(0, |runs| runs.logged)
    }
}
