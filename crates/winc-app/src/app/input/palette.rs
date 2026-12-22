//! 命令面板（`⇧⌘P`）。
//!
//! 命令面板与快速打开共用同一张卡片：输入框以 `>` 开头时列出命令，否则列出文件。
//! 命令列表和快捷键都来自键位表。本模块同时提供命令、符号两种列表共用的模糊匹配函数
//! [`needle`] 和 [`rate`]。

use winc_i18n::t;

use super::*;
use winc_keymap::Action;

/// 命令面板列出的命令列表。
///
/// 内容是键位表中 `in_palette` 为真的动作，顺序与键位表一致；快捷键取自键位表。
pub fn palette() -> &'static [Action] {
    static LIST: std::sync::OnceLock<Vec<Action>> = std::sync::OnceLock::new();
    LIST.get_or_init(|| {
        winc_keymap::ACTIONS
            .iter()
            .copied()
            .filter(|a| a.in_palette())
            .collect()
    })
}

/// 按 `query` 搜索命令，返回 [`palette()`] 中的下标，匹配度高的在前。
///
/// 在标题或英文名中连续出现的匹配优于分散出现的匹配，位置越靠前越好。匹配不区分大小写，
/// 忽略空白字符。`query` 为空时按原顺序返回全部命令。
pub fn search_palette(query: &str) -> Vec<usize> {
    let needle = needle(query);
    if needle.is_empty() {
        return (0..palette().len()).collect();
    }

    let mut scored: Vec<(u32, usize)> = palette()
        .iter()
        .enumerate()
        .filter_map(|(i, action)| {
            let best = [action.title(), action.english()]
                .into_iter()
                .filter_map(|text| rate(&needle, text))
                .min()?;
            Some((best, i))
        })
        .collect();
    scored.sort();
    scored.into_iter().map(|(_, i)| i).collect()
}

/// 将查询串规范化为字符序列：转为小写，并去掉空白字符。
pub(in crate::app) fn needle(query: &str) -> Vec<char> {
    query
        .chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect()
}

/// 返回 `needle` 与 `text` 的匹配得分，得分越小匹配度越高；不匹配时返回 `None`。
///
/// 得分规则：连续出现时为首个匹配在 `text`（去空白、转小写后）中的字符偏移；
/// 仅按顺序分散出现时为 1000 加上首个字符的偏移，因此总是排在连续匹配之后。
///
/// # Panics
///
/// `needle` 为空时 panic（`windows(0)` 不合法），调用方需要先排除空查询。
pub(in crate::app) fn rate(needle: &[char], text: &str) -> Option<u32> {
    let hay: Vec<char> = text
        .chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect();
    if let Some(at) = hay.windows(needle.len()).position(|w| w == needle) {
        return Some(at as u32);
    }
    // 分散出现：needle 的字符按顺序都能找到，得分加 1000，排在连续匹配之后。
    let mut rest = hay.iter();
    let mut first = None;
    for c in needle {
        let at = rest.position(|h| h == c)?;
        first.get_or_insert(at);
    }
    Some(1000 + first.unwrap_or(0) as u32)
}

fn palette_score(query: &[char], names: &[&str]) -> Option<u32> {
    if query.is_empty() {
        Some(0)
    } else {
        names.iter().filter_map(|text| rate(query, text)).min()
    }
}

/// 返回 `needle` 在 `text` 里命中的字符下标，面板据此把这些字符标出来。
///
/// 下标按 `text` 原文计算，升序排列。规则与 [`rate`] 相同：连续出现时是第一处那一段，否则
/// 是按顺序最先找到的几处；不命中时为空。
pub(in crate::app) fn matched(needle: &[char], text: &str) -> Vec<usize> {
    // 去空白、转小写后的每个字符，连同它在原文里是第几个字符。
    let hay: Vec<(char, usize)> = text
        .chars()
        .enumerate()
        .filter(|(_, c)| !c.is_whitespace())
        .flat_map(|(i, c)| c.to_lowercase().map(move |l| (l, i)))
        .collect();
    if needle.is_empty() || needle.len() > hay.len() {
        return Vec::new();
    }
    let same = |w: &[(char, usize)]| w.iter().map(|h| h.0).eq(needle.iter().copied());
    let mut out: Vec<usize> = match hay.windows(needle.len()).position(same) {
        Some(at) => hay[at..at + needle.len()].iter().map(|h| h.1).collect(),
        None => {
            let mut rest = hay.iter();
            let found: Option<Vec<usize>> = needle
                .iter()
                .map(|c| rest.find(|h| h.0 == *c).map(|h| h.1))
                .collect();
            found.unwrap_or_default()
        }
    };
    out.dedup();
    out
}

impl App {
    /// 命令面板里查询（去掉开头的 `>`）在命令名 `text` 里命中的字符下标：画的时候标出来。
    pub(crate) fn palette_matched(&self, text: &str) -> Vec<usize> {
        let input = self.overlays.picker.input.text();
        let input = if self.overlays.picker.snippets {
            input
        } else {
            input.trim_start_matches('>')
        };
        matched(&needle(input), text)
    }

    /// 打开命令面板（`⇧⌘P`）。
    ///
    /// 命令面板即预填 `>` 的快速打开；删除 `>` 后回到文件列表。
    pub(in crate::app) fn open_palette(&mut self) {
        self.finish_name_input();
        self.overlays.picker.places = None;
        self.overlays.picker.log_choices = None;
        self.overlays.picker.branch_rows = None;
        self.overlays.picker.location_rows = None;
        self.overlays.picker.folders = false;
        self.overlays.picker.recent_files = false;
        self.overlays.picker.languages = false;
        self.overlays.picker.wsl_distros = false;
        self.overlays.picker.tab_windows = None;
        self.overlays.picker.snippets = false;
        self.overlays.picker.python = None;
        self.overlays.picker.notices = false;
        self.overlays.picker.vim_list = None;
        self.overlays.picker.remote = None;
        self.overlays.picker.open = true;
        self.overlays.picker.doc = self.editor.active().map(|d| d.id);
        self.overlays.picker.input.set_text(">");
        // 光标放在 `>` 之后，输入的字符作为命令查询，而不是替换 `>`。
        self.overlays.picker.input.set_caret(1, false);
        self.overlays.picker.selected = 0;
        self.overlays.picker.scroll = 0.0;
        self.set_focus(Focus::Picker);
        self.picker_refresh();
        self.relayout();
        self.reset_blink();
        self.request_redraw();
    }

    /// 切换命令面板（`⇧⌘P`、F1）：已显示命令列表时关闭，否则打开。
    pub(super) fn toggle_palette(&mut self) {
        if self.overlays.picker.open && self.picker_lists_commands() {
            self.close_picker();
        } else {
            self.open_palette();
        }
    }

    /// 是否正在列出命令：快速打开的输入框以 `>` 开头（见 [`App::picker_in_text_mode`]）。
    pub(crate) fn picker_lists_commands(&self) -> bool {
        self.picker_in_text_mode() && self.overlays.picker.input.text().starts_with('>')
    }

    /// 按当前查询刷新命令列表；查询为空时，最近执行过的命令排在最前。
    pub(in crate::app) fn palette_refresh(&mut self) {
        let query = self
            .overlays
            .picker
            .input
            .text()
            .trim_start_matches('>')
            .to_owned();
        let mut hits = search_palette(&query);
        // 关着的模块的命令不列出来。
        hits.retain(|&i| self.action_available(palette()[i]));
        self.overlays.picker.recent = 0;
        if query.trim().is_empty() {
            let recent: Vec<usize> = self
                .history
                .commands
                .iter()
                .filter(|&&a| self.action_available(a))
                .filter_map(|&a| palette().iter().position(|&e| e == a))
                .collect();
            hits.retain(|i| !recent.contains(i));
            self.overlays.picker.recent = recent.len();
            hits.splice(0..0, recent);
        }
        let commands = self.plugin_commands();
        let dialogs = self.plugin_dialogs();
        let groups = self.plugin_input_groups();
        let installed = self.settings.listed.plugins;
        if !commands.is_empty() || !dialogs.is_empty() || !groups.is_empty() || installed != 0 {
            let query = needle(&query);
            let context = self.plugin_command_context();
            let mut added: Vec<_> = commands
                .iter()
                .enumerate()
                .filter(|(_, command)| context.available(command))
                .filter_map(|(index, command)| {
                    palette_score(
                        &query,
                        &[
                            command.command.run.name.as_str(),
                            &command.source,
                            &command.id,
                        ],
                    )
                    .map(|score| (score, palette().len() + index))
                })
                .collect();
            let dialogs_base = palette().len() + commands.len();
            for (index, dialog) in dialogs.iter().enumerate() {
                if !crate::app::plugins::matches_platform(dialog.platforms, context.platform()) {
                    continue;
                }
                let title = t!(
                    "settings-plugin-dialog-palette",
                    name = dialog.source.as_ref(),
                    title = dialog.dialog.title.as_str()
                );
                let english = format!("{}: {}", dialog.source, dialog.dialog.title);
                if let Some(score) = palette_score(
                    &query,
                    &[
                        title.as_str(),
                        english.as_str(),
                        dialog.dialog.title.as_str(),
                        dialog.source.as_ref(),
                        dialog.id.as_str(),
                    ],
                ) {
                    added.push((score, dialogs_base + index));
                }
            }
            let base = dialogs_base + dialogs.len();
            for (index, group) in groups.iter().enumerate() {
                let title = t!(
                    "settings-plugin-remembered-palette",
                    name = group.name.as_ref()
                );
                let english = format!("{}: Edit Remembered Values", group.name);
                if let Some(score) = palette_score(
                    &query,
                    &[
                        title.as_str(),
                        english.as_str(),
                        group.name.as_ref(),
                        group.plugin_id.as_str(),
                    ],
                ) {
                    added.push((score, base + index));
                }
            }
            for index in 0..installed {
                if let Some((name, _)) = self.plugin_row(index) {
                    let title = t!("settings-plugin-settings-palette", name = name);
                    if let Some(score) = palette_score(&query, &[&title, name]) {
                        added.push((score, base + groups.len() + index));
                    }
                }
            }
            added.sort_unstable();
            hits.extend(added.into_iter().map(|(_, index)| index));
        }
        self.overlays.picker.hits = hits;
    }

    /// 返回命令面板中插件条目的标题与副标题。
    pub(crate) fn palette_plugin_row(
        &self,
        index: usize,
    ) -> Option<(std::borrow::Cow<'_, str>, &str)> {
        let offset = index.checked_sub(palette().len())?;
        if let Some(command) = self.plugin_command(offset) {
            return Some((
                std::borrow::Cow::Borrowed(command.command.run.name.as_str()),
                command.source.as_ref(),
            ));
        }
        let offset = offset.checked_sub(self.plugin_commands().len())?;
        let dialogs = self.plugin_dialogs();
        if let Some(dialog) = dialogs.get(offset) {
            let title = t!(
                "settings-plugin-dialog-palette",
                name = dialog.source.as_ref(),
                title = dialog.dialog.title.as_str()
            );
            return Some((std::borrow::Cow::Owned(title), ""));
        }
        let offset = offset.checked_sub(dialogs.len())?;
        let groups = self.plugin_input_groups();
        let title = if let Some(group) = groups.get(offset) {
            t!(
                "settings-plugin-remembered-palette",
                name = group.name.as_ref()
            )
        } else {
            let (name, _) = self.plugin_row(offset - groups.len())?;
            t!("settings-plugin-settings-palette", name = name)
        };
        Some((std::borrow::Cow::Owned(title), ""))
    }

    /// 执行选中的命令：关闭面板，并将该命令记为最近执行（最多保留 5 条）。
    pub(in crate::app) fn palette_accept(&mut self) {
        let Some(&index) = self.overlays.picker.hits.get(self.overlays.picker.selected) else {
            return;
        };
        let Some(&action) = palette().get(index) else {
            let Some(offset) = index.checked_sub(palette().len()) else {
                return;
            };
            if let Some(command) = self.plugin_command(offset) {
                if self.plugin_command_context().available(command) {
                    let force = self.alt_held();
                    self.close_picker();
                    self.run_plugin_command_with(
                        offset,
                        crate::app::plugins::PluginTarget::Active,
                        force,
                    );
                    self.request_redraw();
                }
                return;
            }
            let offset = offset - self.plugin_commands().len();
            let dialogs_len = self.plugin_dialogs().len();
            if offset < dialogs_len {
                self.close_picker();
                self.open_plugin_dialog(offset, crate::app::plugins::PluginTarget::Active);
                self.request_redraw();
                return;
            }
            let offset = offset - dialogs_len;
            let groups = self.plugin_input_groups();
            if let Some(plugin_id) = groups.get(offset).map(|group| group.plugin_id.clone()) {
                self.close_picker();
                self.open_plugin_input_save(&plugin_id);
                self.request_redraw();
            } else {
                let plugin = offset - groups.len();
                if self.plugin_row(plugin).is_some() {
                    self.close_picker();
                    self.open_plugin_settings(plugin);
                }
            }
            return;
        };
        self.close_picker();
        self.run_palette_action(action);
    }

    /// 返回命令面板第 `hit` 项对应的快捷键设置行（内置命令、插件命令、插件对话框）。
    pub(crate) fn palette_shortcut_row(&self, hit: usize) -> Option<winc_keymap::RowId> {
        if let Some(&action) = palette().get(hit) {
            return Some(winc_keymap::RowId::Action(action));
        }
        let target_id = hit.checked_sub(palette().len()).and_then(|offset| {
            let commands = self.plugin_commands();
            if let Some(command) = commands.get(offset) {
                return Some(command.id.as_str());
            }
            let dialogs = self.plugin_dialogs();
            dialogs
                .get(offset - commands.len())
                .map(|dialog| dialog.id.as_str())
        })?;
        let rows = self.plugin_key_rows();
        let index = rows
            .rows
            .iter()
            .position(|row| row.target.as_deref() == Some(target_id))?;
        Some(winc_keymap::RowId::Plugin(index))
    }

    /// 关闭命令面板，打开「快捷键」设置页并直接开始编辑 `hit` 对应命令的快捷键。
    pub(in crate::app) fn open_palette_shortcut(&mut self, hit: usize) {
        let Some(row) = self.palette_shortcut_row(hit) else {
            return;
        };
        self.close_picker();
        self.open_settings_target(crate::winc::SettingsTarget::Shortcut(row));
    }

    pub(in crate::app) fn run_palette_action(&mut self, action: Action) {
        self.history.commands.retain(|&a| a != action);
        self.history.commands.insert(0, action);
        self.history.commands.truncate(5);
        self.run_action(action);
        self.request_redraw();
    }
}
