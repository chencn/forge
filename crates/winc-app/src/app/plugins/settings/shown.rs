//! 插件设置页「按钮与命令」一组的内容：按当前标签判断插件声明的每个按钮和命令是否显示，不显示
//! 时说明原因。

use winc_config::plugin::ButtonLocation;

use winc_config::plugin::Platforms;

use super::super::hidden::{self, Clause, Hidden, Need, Shown};
use super::*;
use winc_layout::PluginShownLine;

/// 返回栏 `bar` 上按钮的种类名称。
fn button_kind(bar: ButtonLocation) -> &'static str {
    match bar {
        ButtonLocation::TabBar => t!("settings-plugin-shown-tab-bar"),
        ButtonLocation::Toolbar => t!("settings-plugin-shown-toolbar"),
        ButtonLocation::StatusBar => t!("settings-plugin-shown-status-bar"),
        ButtonLocation::Sidebar => t!("settings-plugin-shown-sidebar"),
    }
}

/// 同一按钮或命令按系统或条件分开写的各条：清单中的序号与整组适用的系统。
struct Variants {
    rows: Vec<usize>,
    platforms: Platforms,
}

/// 把 `items` 中键相同的各条合成一组，各组按其第一条在清单中的顺序排列。`items` 依次给出每条
/// 的键和适用的系统。
fn variants<K: PartialEq>(items: impl Iterator<Item = (K, Platforms)>) -> Vec<Variants> {
    let mut groups: Vec<(K, Variants)> = Vec::new();
    for (row, (key, platforms)) in items.enumerate() {
        match groups.iter_mut().find(|(seen, _)| *seen == key) {
            Some((_, group)) => {
                group.rows.push(row);
                group.platforms = group.platforms.union(platforms);
            }
            None => groups.push((
                key,
                Variants {
                    rows: vec![row],
                    platforms,
                },
            )),
        }
    }
    groups.into_iter().map(|(_, group)| group).collect()
}

/// 不显示的原因是否只是运行主机的系统不在适用的系统之中。
fn other_system(hidden: Hidden) -> bool {
    matches!(
        hidden,
        Hidden::Platform(_)
            | Hidden::When(Clause::Platforms)
            | Hidden::Command(_, Need::Platform | Need::When(Clause::Platforms))
    )
}

impl App {
    /// 按当前标签重新判断打开着的插件设置页中各按钮和命令是否显示，并重新列出「打开文件」一组，
    /// 内容改变时重绘。
    pub(crate) fn refresh_plugin_shown(&mut self) {
        self.refresh_plugin_file_pages();
        let page = self
            .settings
            .listed
            .plugin_page
            .filter(|_| self.settings.open);
        let (lines, note) = page
            .and_then(|index| self.plugin_shown_lines(index))
            .unwrap_or_default();
        let listed = &mut self.settings.listed;
        if listed.plugin_shown != lines || listed.plugin_shown_note != note {
            listed.plugin_shown = lines;
            listed.plugin_shown_note = note;
            self.request_redraw();
        }
    }

    /// 返回插件目录中第 `index` 个插件的「按钮与命令」各行和插件未开启时的说明：先按清单顺序
    /// 列出按钮，再列出命令。标题相同的各条合为一行，见 [`variants`]。插件未开启时各行只写种类。
    fn plugin_shown_lines(&self, index: usize) -> Option<(Vec<PluginShownLine>, Option<String>)> {
        let plugins = self.plugins.as_ref()?;
        let installed = plugins.catalog.as_ref()?.plugins.get(index)?;
        let plugin = installed.manifest.as_ref().ok()?;
        let global = &self.config.plugins_active;
        let blocked = hidden::blocked(installed, &self.state, global, plugins.project.as_ref());
        let all = plugin.platforms;
        let mut lines = Vec::new();
        let buttons = (plugin.buttons.iter()).map(|button| {
            (
                (button.title.as_str(), button.location),
                button.when.platforms.unwrap_or(all),
            )
        });
        for group in variants(buttons) {
            let button = &plugin.buttons[group.rows[0]];
            let shown = (group.rows.iter()).filter_map(|&row| {
                self.plugin_button_shown(index, row, plugin.buttons[row].location)
            });
            let shown = blocked.is_none().then(|| shown.collect());
            let kind = button_kind(button.location);
            let line = self.variant_line(&button.title, kind, (shown, &group, all), &button.when);
            lines.extend(line);
        }
        let commands =
            (plugin.commands.iter()).map(|command| (command.run.name.as_str(), command.platforms));
        for group in variants(commands) {
            let command = &plugin.commands[group.rows[0]];
            let shown = (group.rows.iter())
                .filter_map(|&row| self.plugin_command_shown(index, &plugin.id, row));
            let shown = blocked.is_none().then(|| shown.collect());
            let kind = t!("settings-plugin-shown-command");
            let line =
                self.variant_line(&command.run.name, kind, (shown, &group, all), &command.when);
            lines.extend(line);
        }
        let note = blocked.map(|blocked| {
            t!(
                "settings-plugin-shown-blocked",
                reason = hidden::blocked_text(blocked)
            )
        });
        Some((lines, note))
    }

    /// 返回标题相同的一组按钮或命令合成的一行。`shown` 为组中各条的显示情况，插件未开启时为
    /// `None`：有一条显示时按这一条说明，否则按第一条不是因系统不符而不显示的说明，各条都因
    /// 系统不符而不显示时，原因列出整组适用的系统。整组适用的系统少于插件支持的系统 `all` 时
    /// 写在种类之后。没有可说明的条目时为 `None`。
    fn variant_line(
        &self,
        title: &str,
        kind: &str,
        (shown, group, all): (Option<Vec<Result<Shown, Hidden>>>, &Variants, Platforms),
        when: &winc_config::plugin::When,
    ) -> Option<PluginShownLine> {
        let names = hidden::platform_names(group.platforms);
        let kind = match group.platforms == all {
            true => kind.to_owned(),
            false => t!(
                "settings-plugin-shown-systems",
                kind = kind,
                platforms = names.as_str()
            ),
        };
        let Some(shown) = shown else {
            return Some(PluginShownLine {
                title: title.to_owned(),
                kind,
                shown: None,
                detail: String::new(),
            });
        };
        let first = *shown.first()?;
        let chosen = (shown.iter().find(|shown| shown.is_ok()))
            .or_else(|| (shown.iter()).find(|shown| !shown.is_err_and(other_system)))
            .copied();
        let mut line = self.shown_line(title, &kind, chosen.unwrap_or(first), when);
        if group.rows.len() > 1 && chosen.is_none() {
            line.detail = t!("settings-plugin-hidden-platform", platforms = names);
        }
        Some(line)
    }

    /// 返回插件目录中第 `plugin` 个插件（标识为 `id`）清单里第 `row` 个命令在命令面板中的显示
    /// 情况，沿用命令面板筛选命令的判断。命令不在已收集的贡献中时为 `None`。
    fn plugin_command_shown(
        &self,
        plugin: usize,
        id: &str,
        row: usize,
    ) -> Option<Result<Shown, Hidden>> {
        let all = self.contributions()?;
        if let Some(&(_, hidden)) = all.skipped_commands.get(&(plugin, row)) {
            return Some(Err(hidden));
        }
        let index = (all.commands.iter())
            .position(|command| command.plugin_id == id && command.row == row)?;
        let need = self
            .plugin_command_context()
            .unavailable(&all.commands[index]);
        Some(need.map_or(Ok(Shown::Palette), |need| Err(Hidden::Command(index, need))))
    }

    /// 返回一行的内容。`when` 为按钮或命令自身的显示条件，用于说明其中不成立的一项。
    fn shown_line(
        &self,
        title: &str,
        kind: &str,
        shown: Result<Shown, Hidden>,
        when: &winc_config::plugin::When,
    ) -> PluginShownLine {
        let detail = match shown {
            Ok(Shown::Bar) => String::new(),
            Ok(Shown::More) => t!("settings-plugin-shown-more").to_owned(),
            Ok(Shown::Palette) => t!("settings-plugin-shown-palette").to_owned(),
            Err(hidden) => self.hidden_text(hidden, when),
        };
        PluginShownLine {
            title: title.to_owned(),
            kind: kind.to_owned(),
            shown: Some(shown.is_ok()),
            detail,
        }
    }
}
