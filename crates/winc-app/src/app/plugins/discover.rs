//! 带 `discover` 的选项菜单：打开菜单时在项目所在的主机上查找候选值。菜单先列出「自动」、静态
//! 选项和当前值，查找结束后补上找到的各项，关闭菜单时取消查找并终止列出命令。
//!
//! 文件模式与程序名模式只列出已有的文件，不需要权限。列出命令与插件命令一样，须由已授予的权限
//! 覆盖，在后台运行，标准输出的每一行是一个候选值。运行插件命令时直接使用保存的值，不再查找。

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use std::borrow::Cow;
use winc_config::Json;
use winc_config::plugin::{
    self, Browse, Discover, Input, InputType, MAX_DISCOVERED, Platform, Requirement, Wanted,
};

use winc_editor::format::{Cancel, Listed, Places, ToolPlace};

use super::contributions::{CommandFrom, plugin_bins, setting_values};
use super::requires::{Need, RequiresFound, missing_text};
use super::*;
use crate::app::input::context_menu::{MenuCommand, MenuEntry, MenuLabel, MenuTarget};
use crate::app::terminal::run::background_process;
use crate::app::workspace::files::{Pick, PickField};
use winc_keymap::Context;

/// 列出命令最长的运行时间（10 秒）。
const COMMAND_TIMEOUT: Duration = Duration::from_secs(10);

/// 已开始的查找数，用作下一次查找的轮次。
static ROUNDS: AtomicU64 = AtomicU64::new(0);

/// 一次后台查找。
type Work = Box<dyn FnOnce() -> DiscoverFound + Send>;

/// 打开着的带 `discover` 的选项菜单及其查找。丢弃时取消查找。
pub(in crate::app) struct DiscoverMenu {
    /// 菜单的目标。
    target: MenuTarget,
    /// 选项字段的声明。设置换成同类型的输入。
    spec: Input,
    /// 打开菜单时保存的值。
    stored: String,
    /// 本次查找的轮次，较早的结果送回时丢弃。
    round: u64,
    /// 取消文件查找与列出命令。
    cancel: Cancel,
    /// 还没有送回的部分数。
    pending: usize,
    /// 按文件模式与程序名模式找到的路径。
    files: Vec<String>,
    /// 列出命令输出的值与显示文字。
    listed: Vec<(String, Option<String>)>,
    /// 保存的值是路径时它是否仍是一个文件。
    stored_file: Option<bool>,
    /// 写了 `"required": true` 时，一项也没有找到时提示的程序。
    need: Option<Need>,
    /// 菜单中的各项，下标即 [`MenuCommand::PluginPick`] 的参数。
    rows: Vec<Row>,
    /// 查找所在的位置。
    place: ToolPlace,
    /// 查找所在主机的系统，决定「自动」一项写出的 `auto`。
    platform: Option<Platform>,
    /// 把找到的路径写短时用到的项目目录与主目录。
    places: Places,
}

impl std::fmt::Debug for DiscoverMenu {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        (f.debug_struct("DiscoverMenu"))
            .field("target", &self.target)
            .field("round", &self.round)
            .field("pending", &self.pending)
            .finish_non_exhaustive()
    }
}

impl Drop for DiscoverMenu {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// 菜单中的一项。
#[derive(Debug, Clone, PartialEq)]
enum Row {
    /// 一个值：值、显示的文字，以及标题下方的小字。
    Value(String, String, Option<String>),
    /// 正在查找。
    Searching,
    /// 查找结束，一项也没有找到。
    Nothing,
    /// 一项也没有找到且须选择时，所需程序的说明。
    Missing,
    /// 打开所需程序的安装页面。
    Install,
    /// 打开选择文件或文件夹的面板。
    Browse,
}

/// 后台查找送回的结果。
#[derive(Debug)]
pub(crate) struct DiscoverFound {
    round: u64,
    part: Part,
}

/// 查找的一部分。
#[derive(Debug)]
enum Part {
    /// 文件模式与程序名模式的结果。
    Files(Listed),
    /// 列出命令输出的值与显示文字。
    Command(Vec<(String, Option<String>)>),
}

/// 把 `shortened` 所列的、写短了路径的各项中与其他项文字相同的一项换回完整的路径。
fn distinct(rows: &mut [Row], shortened: &[usize]) {
    let title = |row: &Row| match row {
        Row::Value(_, title, _) => Some(title.clone()),
        _ => None,
    };
    let taken: Vec<usize> = (shortened.iter().copied())
        .filter(|&index| {
            let own = title(&rows[index]);
            (rows.iter().enumerate()).any(|(other, row)| other != index && title(row) == own)
        })
        .collect();
    for index in taken {
        if let Row::Value(value, title, _) = &mut rows[index] {
            title.clone_from(value);
        }
    }
}

/// 读取列出命令的输出：每行一个值，去掉无效的行与重复的值，最多 [`MAX_DISCOVERED`] 项。
fn parse_listing(output: &[u8]) -> Vec<(String, Option<String>)> {
    let text = winc_backend::local::decode_console_output(output);
    let mut found: Vec<(String, Option<String>)> = Vec::new();
    for (value, label) in text.lines().filter_map(plugin::parse_discovered_line) {
        if found.len() == MAX_DISCOVERED {
            break;
        }
        if !found.iter().any(|(seen, _)| *seen == value) {
            found.push((value, label));
        }
    }
    found
}

impl DiscoverMenu {
    /// 按已有的结果重新排出菜单各项：「自动」、静态选项、不在其中的当前值、找到的各项，然后是
    /// 查找的状态与「浏览…」。本机的选择面板选不到 WSL 与远端主机上的路径，项目在这些位置时
    /// 不列出「浏览…」。
    fn arrange(&mut self) {
        let spec = &self.spec;
        let auto = choice_text(spec, "", &self.places, self.platform).into_owned();
        let mut rows = vec![Row::Value(String::new(), auto, None)];
        for (index, option) in spec.options.iter().enumerate() {
            let label = spec.option_label(index).unwrap_or(option).to_owned();
            rows.push(Row::Value(option.clone(), label, None));
        }
        let mut found: Vec<(&str, Option<&str>)> = Vec::new();
        let listed = (self.files.iter().map(|value| (value.as_str(), None)))
            .chain((self.listed.iter()).map(|(value, label)| (value.as_str(), label.as_deref())));
        for (value, label) in listed {
            let known = spec.options.iter().any(|option| option == value)
                || found.iter().any(|(seen, _)| *seen == value);
            if !known && found.len() < MAX_DISCOVERED {
                found.push((value, label));
            }
        }
        let stored = self.stored.as_str();
        let mut shortened = Vec::new();
        let shown = stored.is_empty()
            || spec.options.iter().any(|option| option == stored)
            || found.iter().any(|(value, _)| *value == stored);
        if !shown {
            let note = match (self.stored_file, self.pending) {
                (Some(true), _) => Some(t!("settings-plugin-choice-custom").to_owned()),
                (_, 0) => Some(t!("settings-plugin-choice-not-found").to_owned()),
                _ => None,
            };
            shortened.push(rows.len());
            let title = self.places.label(stored).into_owned();
            rows.push(Row::Value(stored.to_owned(), title, note));
        }
        for (value, label) in &found {
            if label.is_none() {
                shortened.push(rows.len());
            }
            let title = label.map_or_else(|| self.places.label(value), Cow::Borrowed);
            let note = label.map(|_| (*value).to_owned());
            rows.push(Row::Value((*value).to_owned(), title.into_owned(), note));
        }
        distinct(&mut rows, &shortened);
        if self.pending > 0 {
            rows.push(Row::Searching);
        } else if found.is_empty() {
            match &self.need {
                Some(need) if stored.is_empty() => {
                    rows.push(Row::Missing);
                    rows.extend(need.url.as_ref().map(|_| Row::Install));
                }
                _ => rows.push(Row::Nothing),
            }
        }
        let browse = spec.discover.as_ref().is_some_and(|d| d.browse.is_some());
        if browse && self.place == ToolPlace::Local {
            rows.push(Row::Browse);
        }
        self.rows = rows;
    }

    /// 菜单是否列出了静态选项以外的值。
    fn found_any(&self) -> bool {
        let found = self.rows.iter().skip(1 + self.spec.options.len());
        found.into_iter().any(|row| matches!(row, Row::Value(..)))
    }

    /// 返回查找结束后需要提示的程序：一项也没有找到、值为空且须选择时才有。
    fn missing(&self) -> Option<&Need> {
        (self.pending == 0 && !self.found_any() && self.stored.is_empty())
            .then_some(self.need.as_ref())
            .flatten()
    }

    /// 返回菜单项：各值一组，查找的状态一组，「浏览…」一组。
    fn entries(&self) -> Vec<MenuEntry> {
        let mut entries = Vec::new();
        for (index, row) in self.rows.iter().enumerate() {
            let item = MenuCommand::PluginPick(index);
            let entry = match row {
                Row::Value(..) => MenuEntry::Item(item, true),
                Row::Searching | Row::Nothing | Row::Missing => MenuEntry::Item(item, false),
                Row::Install => MenuEntry::Item(item, true),
                Row::Browse => MenuEntry::Item(item, true),
            };
            let value = matches!(row, Row::Value(..));
            let group = index > 0 && value != matches!(self.rows[index - 1], Row::Value(..));
            if group || matches!(row, Row::Browse) {
                entries.push(MenuEntry::Separator);
            }
            entries.push(entry);
        }
        entries
    }
}

impl App {
    fn discover_menu(&self) -> Option<&DiscoverMenu> {
        self.plugins.as_ref()?.discover.as_deref()
    }

    /// 是否有带 `discover` 的选项菜单在查找或已列出结果：这种菜单在窗口内绘制，结果送回时更新。
    pub(in crate::app) fn discovering(&self) -> bool {
        self.discover_menu().is_some()
    }

    /// 返回选项菜单 `target` 的插件标识、字段声明与当前值。
    fn choice_field(&self, target: &MenuTarget) -> Option<(String, Input, String)> {
        match target {
            MenuTarget::PluginChoice(row) => {
                let (id, setting) = self.plugin_setting(*row)?;
                let stored = self.plugin_value(*row)?.as_str().unwrap_or_default();
                let spec = super::dialogs::setting_to_input(setting);
                Some((id.to_owned(), spec, stored.to_owned()))
            }
            MenuTarget::PluginInputChoice(index) => {
                let dialog = self.overlays.plugin_input.as_ref()?;
                let field = dialog.fields.get(*index)?;
                let spec = field.spec.clone();
                Some((dialog.plugin_id.clone(), spec, field.choice.clone()))
            }
            _ => None,
        }
    }

    /// 打开选项菜单 `target` 之前调用：字段带有 `discover` 时开始查找，菜单按查找的进度列出各项。
    /// 先前的查找随之取消。
    pub(in crate::app) fn start_discover(&mut self, target: &MenuTarget) {
        if let Some(plugins) = self.plugins.as_mut() {
            plugins.discover = None;
        }
        let Some((plugin_id, spec, stored)) = self.choice_field(target) else {
            return;
        };
        let Some(discover) = spec.discover.clone() else {
            return;
        };
        let round = ROUNDS.fetch_add(1, Ordering::Relaxed) + 1;
        let cancel = Cancel::default();
        let platform = self.plugin_command_context().platform();
        let mut work: Vec<Work> = Vec::new();
        let dir = (self.editor.root().map(Path::to_path_buf)).or_else(std::env::home_dir);
        if let Some(dir) = dir {
            let files = discover.files.on(platform).to_vec();
            let names = discover.path.on(platform).to_vec();
            let (formatter, cancel, stored) = (
                self.format.formatter.clone(),
                cancel.clone(),
                stored.clone(),
            );
            work.push(Box::new(move || {
                let place = ToolPlace::of(&dir);
                let sources = (&files[..], &names[..]);
                let listed = formatter.discover_files(&place, &dir, sources, &stored, &cancel);
                DiscoverFound {
                    round,
                    part: Part::Files(listed),
                }
            }));
        }
        let command = discover.command_on(platform);
        work.extend(
            command
                .and_then(|command| self.discover_command(&plugin_id, command, (round, &cancel))),
        );
        let need = discover
            .required
            .then(|| self.discover_need(&plugin_id, &spec, platform));
        let mut menu = DiscoverMenu {
            target: target.clone(),
            spec,
            stored,
            round,
            cancel,
            pending: work.len(),
            files: Vec::new(),
            listed: Vec::new(),
            stored_file: None,
            need,
            rows: Vec::new(),
            place: (self.editor.root()).map_or(ToolPlace::Local, ToolPlace::of),
            platform,
            places: self.discover_places(),
        };
        menu.arrange();
        let Some(plugins) = self.plugins.as_mut() else {
            return;
        };
        match self.link.proxy.clone() {
            Some(proxy) => {
                for job in work {
                    let proxy = proxy.clone();
                    winc_editor::background::spawn_blocking(move || {
                        let found = RequiresFound::Discover(job());
                        let _ = proxy.send_event(UserEvent::PluginRequires(Box::new(found)));
                    });
                }
                plugins.discover = Some(Box::new(menu));
            }
            #[cfg(test)]
            None => {
                plugins.discover = Some(Box::new(menu));
            }
            #[cfg(not(test))]
            None => {
                plugins.discover = Some(Box::new(menu));
                for job in work {
                    self.receive_discovered(job());
                }
            }
        }
    }

    /// 准备列出命令 `command`：插件已启用、已授予的权限覆盖它、命令此时可以运行时，返回在后台
    /// 运行它并读取输出的查找。`round` 与 `cancel` 是本次查找的轮次与取消句柄。
    fn discover_command(
        &mut self,
        plugin_id: &str,
        command: &plugin::Command,
        (round, cancel): (u64, &Cancel),
    ) -> Option<Work> {
        let catalog = Arc::clone(self.plugins.as_ref()?.catalog.as_ref()?);
        let (index, installed) = catalog.plugins.iter().enumerate().find(|(_, installed)| {
            installed.owns_values()
                && (installed.manifest.as_ref()).is_ok_and(|manifest| manifest.id == plugin_id)
        })?;
        let plugin = installed.manifest.as_ref().ok()?;
        let key = installed.approval_key(&plugin.id);
        let grants = self
            .state
            .plugin_grants(key, &plugin.version, &plugin.permissions)?;
        if !self.plugin_on(index) {
            return None;
        }
        let config = self.project_plugin_config();
        let (values, arguments) = setting_values(plugin, config.plugins_settings.get(plugin_id));
        let (source, bins) = (Arc::from(plugin.name.as_str()), plugin_bins(plugin));
        let from = CommandFrom {
            installed,
            plugin,
            grants,
            source: &source,
            values: &values,
            arguments: &arguments,
            bins: &bins,
        };
        if !from.covers(command) {
            return None;
        }
        let id = format!("{}.{}", plugin.id, command.id);
        let entry = from.command(
            command,
            id,
            command.platforms,
            Vec::new(),
            None,
            &self.config,
        );
        let no_inputs = BTreeMap::new();
        let prepared = self.prepare_plugin_run(&entry, PluginTarget::Active, &no_inputs, false);
        let (run, background) = prepared.ok()?;
        let program = background.and_then(|background| background.program);
        let (tools, cancel) = (self.format.formatter.shell().clone(), cancel.clone());
        Some(Box::new(move || {
            let (mut process, feed) = background_process(&tools, &run, program, Vec::new());
            let output =
                winc_editor::shell::capture_listing(&mut process, feed, COMMAND_TIMEOUT, &cancel);
            DiscoverFound {
                round,
                part: Part::Command(parse_listing(&output)),
            }
        }))
    }

    /// 返回选项字段 `spec` 一项也没有找到时提示的程序：插件或命令的 `requires` 中引用该字段
    /// 所跟随的设置的一项，或程序名与系统 `platform` 上的 `path` 模式相符的一项。都没有时提示
    /// 字段的标题。输入的默认值恰为 `${setting:<key>}` 时跟随该设置，设置跟随它自己。
    fn discover_need(&self, plugin_id: &str, spec: &Input, platform: Option<Platform>) -> Need {
        let manifest = self.input_plugin_manifest(plugin_id);
        let listed: Vec<&Requirement> = manifest.map_or_else(Vec::new, |manifest| {
            let commands = manifest
                .commands
                .iter()
                .flat_map(|command| &command.requires);
            manifest.requires.iter().chain(commands).collect()
        });
        let followed = spec.default_setting().unwrap_or(&spec.key);
        let patterns = spec
            .discover
            .as_ref()
            .map_or(&[][..], |d| d.path.on(platform));
        let named = |requirement: &&&Requirement| {
            let name = requirement.unset(platform).unwrap_or(&requirement.program);
            patterns
                .iter()
                .any(|pattern| plugin::glob_matches(pattern, name, false))
        };
        let found = (listed.iter())
            .find(|requirement| requirement.setting.as_deref() == Some(followed))
            .or_else(|| listed.iter().find(named));
        let wanted = found.and_then(|requirement| requirement.wanted(|_| Some(""), platform));
        Need {
            wanted: wanted.unwrap_or_else(|| Wanted::Program(spec.title.clone())),
            message: found.and_then(|requirement| requirement.message.clone()),
            url: found.and_then(|requirement| requirement.url.clone()),
            setting: None,
            install: None,
        }
    }

    /// 收下后台查找的一部分，更新打开着的菜单。菜单已关闭或已开始新的查找时丢弃。
    pub(in crate::app) fn receive_discovered(&mut self, found: DiscoverFound) {
        let Some(plugins) = self.plugins.as_mut() else {
            return;
        };
        let Some(menu) = plugins.discover.as_mut() else {
            return;
        };
        if menu.round != found.round {
            return;
        }
        match found.part {
            Part::Files(listed) => {
                menu.files = listed.values;
                menu.stored_file = listed.stored;
                if let Some(home) = listed.home {
                    menu.places.home = Some(home.clone());
                    plugins.discover_home = Some((menu.place.clone(), home));
                }
            }
            Part::Command(listed) => menu.listed = listed,
        }
        menu.pending = menu.pending.saturating_sub(1);
        menu.arrange();
        // 查找结束或已找到值时按这次的结果更新字段下方的提示：先前一次没有找到时留下的提示
        // 与安装链接在找到值后去掉。
        let settled = menu.pending == 0 || menu.found_any();
        let (target, missing) = (menu.target.clone(), menu.missing().cloned());
        if let MenuTarget::PluginInputChoice(index) = &target
            && settled
            && let Some(dialog) = self.overlays.plugin_input.as_mut()
            && let Some(field) = dialog.fields.get_mut(*index)
            && (field.missing.is_some() || missing.is_some())
        {
            field.missing = missing;
            dialog.refresh_rows();
        }
        self.refresh_discover_popup();
    }

    /// 按查找的进度换上窗口内菜单的各行，保留停留的一行。
    fn refresh_discover_popup(&mut self) {
        let Some(menu) = self.discover_menu() else {
            return;
        };
        let target = menu.target.clone();
        let entries = menu.entries();
        if self.overlays.context_menu.as_ref().map(|open| &open.target) != Some(&target) {
            return;
        }
        let rows = self.popup_rows(&entries, Context::Other, &mut 0);
        if let Some(open) = self.overlays.context_menu.as_mut() {
            open.entries = entries;
            if let Some(popup) = open.popup.as_mut() {
                popup.replace_rows(rows, self.pointer.mouse);
            }
        }
        self.request_redraw();
    }

    /// 带 `discover` 的选项菜单的菜单项，没有在查找时返回 `None`。
    pub(in crate::app) fn discover_menu_entries(
        &self,
        target: &MenuTarget,
    ) -> Option<Vec<MenuEntry>> {
        let menu = self.discover_menu().filter(|menu| menu.target == *target)?;
        Some(menu.entries())
    }

    /// 返回菜单项 `index` 的文字。
    pub(in crate::app) fn discover_label(&self, index: usize) -> MenuLabel {
        let Some(menu) = self.discover_menu() else {
            return MenuLabel::plain("");
        };
        let plain = |text: &str| MenuLabel::plain(text);
        match menu.rows.get(index) {
            Some(Row::Value(_, title, note)) => MenuLabel {
                subtitle: note.clone(),
                ..plain(title)
            },
            Some(Row::Searching) => plain(t!("settings-plugin-choice-searching")),
            Some(Row::Nothing) => plain(t!("settings-plugin-choice-nothing")),
            Some(Row::Missing) => match &menu.need {
                Some(need) => MenuLabel {
                    subtitle: need.message.clone(),
                    ..plain(&missing_text(need))
                },
                None => plain(""),
            },
            Some(Row::Install) => plain(t!("format-install-link")),
            Some(Row::Browse) => plain(t!("settings-plugin-choice-browse")),
            None => plain(""),
        }
    }

    /// 返回菜单项 `index` 是否打勾，不是值的一项返回 `None`。
    pub(in crate::app) fn discover_checked(&self, index: usize) -> Option<bool> {
        let menu = self.discover_menu()?;
        match menu.rows.get(index)? {
            Row::Value(value, ..) => Some(*value == menu.stored),
            _ => None,
        }
    }

    /// 选中菜单项 `index`：写入值、打开安装页面或打开选择面板。查找随之结束。
    pub(in crate::app) fn run_discover_pick(&mut self, index: usize) {
        let Some(menu) = self.plugins.as_mut().and_then(|p| p.discover.take()) else {
            return;
        };
        let browse = menu.spec.discover.as_ref().and_then(|d| d.browse);
        match (menu.rows.get(index), &menu.target) {
            (Some(Row::Value(value, ..)), MenuTarget::PluginChoice(row)) => {
                self.set_plugin_value(*row, Json::String(value.clone()));
            }
            (Some(Row::Value(value, ..)), MenuTarget::PluginInputChoice(field)) => {
                self.choose_plugin_input_value(*field, value);
            }
            (Some(Row::Install), _) => {
                let url = menu.need.as_ref().and_then(|need| need.url.clone());
                if let Some(url) = url {
                    self.perform_notice_action(NoticeAction::OpenUrl(url));
                }
            }
            (Some(Row::Browse), target) => {
                if let Some(browse) = browse {
                    self.browse_discover(target.clone(), browse, &menu.stored);
                }
            }
            _ => {}
        }
    }

    /// 本机的选择面板选中的路径能否作为值：项目在本机或没有打开项目时可以，在 WSL 或远端主机上
    /// 时本机的路径在那里不存在。
    pub(in crate::app) fn local_paths_apply(&self) -> bool {
        (self.editor.root()).is_none_or(|root| ToolPlace::of(root) == ToolPlace::Local)
    }

    /// 收下「浏览…」为输入对话框中第 `index` 个选项字段选中的本机路径，本机的路径不适用时不收下。
    pub(in crate::app) fn choose_browsed_input_value(&mut self, index: usize, path: &Path) {
        if self.local_paths_apply() {
            self.choose_plugin_input_value(index, &path.to_string_lossy());
        }
    }

    /// 打开输入对话框中第 `index` 个字段所需程序的安装页面。
    pub(in crate::app) fn open_missing_link(&mut self, index: usize) {
        let dialog = self.overlays.plugin_input.as_ref();
        let field = dialog.and_then(|dialog| dialog.fields.get(index));
        let url = field.and_then(|field| field.missing.as_ref()?.url.clone());
        if let Some(url) = url {
            self.perform_notice_action(NoticeAction::OpenUrl(url));
        }
    }

    /// 为选项字段弹出本机的选择面板，从当前值所在的目录或主目录开始。选中的绝对路径成为值。
    fn browse_discover(&mut self, target: MenuTarget, browse: Browse, stored: &str) {
        let home = std::env::home_dir();
        let typed = match home.as_deref().and_then(Path::to_str) {
            Some(home) => plugin::expand_home(stored.trim(), home),
            None => stored.trim().to_owned(),
        };
        let kind = match browse {
            Browse::File => InputType::File,
            Browse::Folder => InputType::Folder,
        };
        let (dir, _) = super::inputs::paths::browse_start(kind, &typed, None, None);
        let dir = dir.or(home);
        let field = match target {
            MenuTarget::PluginChoice(row) => {
                let Some((id, setting)) = self.plugin_setting(row) else {
                    return;
                };
                PickField::Setting(Box::new((row, id.to_owned(), setting.key.clone())))
            }
            MenuTarget::PluginInputChoice(index) => PickField::Input(index),
            _ => return,
        };
        let pick = match browse {
            Browse::Folder => Pick::PluginInputFolder { field, dir },
            Browse::File => Pick::PluginInputFile {
                field,
                dir,
                extensions: Vec::new().into(),
            },
        };
        self.settings_cancel_field();
        self.pick(pick);
    }

    /// 返回把当前项目中找到的路径写短时用到的项目目录与主目录。WSL 与远端主机的主目录取自最近
    /// 一次查找，还没有查找过时不写短主目录中的路径。
    pub(crate) fn discover_places(&self) -> Places {
        let root = self.editor.root();
        let place = root.map_or(ToolPlace::Local, ToolPlace::of);
        let mut places = Places::of(&place, root);
        let known = self.plugins.as_ref().and_then(|p| p.discover_home.as_ref());
        if places.home.is_none()
            && let Some((_, home)) = known.filter(|(at, _)| *at == place)
        {
            places.home = Some(home.clone());
        }
        places
    }

    /// 返回项目所在主机的系统，没有项目时为当前文件所在的主机，决定「自动」写出的 `auto`。
    pub(crate) fn discover_platform(&self) -> Option<Platform> {
        program_platform(self.plugin_folder())
    }

    /// 选项菜单已关闭时结束它的查找，终止还在运行的列出命令。
    pub(in crate::app) fn discover_tick(&mut self) {
        let Some(menu) = self.discover_menu() else {
            return;
        };
        let open = self.overlays.context_menu.as_ref().map(|open| &open.target);
        if open != Some(&menu.target)
            && let Some(plugins) = self.plugins.as_mut()
        {
            plugins.discover = None;
        }
    }
}

/// 选项字段显示的文字：带 `discover` 的字段值为空时显示「自动」，见 [`auto_text`]，是路径时
/// 按 `places` 写短，其余显示 `label`。
pub(crate) fn choice_text<'a>(
    spec: &Input,
    label: &'a str,
    places: &Places,
    platform: Option<Platform>,
) -> Cow<'a, str> {
    match &spec.discover {
        Some(discover) if label.is_empty() => auto_text(discover, platform, places),
        Some(_) => places.label(label),
        None => Cow::Borrowed(label),
    }
}

/// 「自动」的文字：写了 `auto` 时在括号中写出系统 `platform` 上的值，路径按 `places` 写短。
pub(crate) fn auto_text(
    discover: &Discover,
    platform: Option<Platform>,
    places: &Places,
) -> Cow<'static, str> {
    match discover.auto_on(platform) {
        Some(value) => {
            let value = places.label(value);
            Cow::Owned(t!(
                "settings-plugin-choice-auto-value",
                value = value.as_ref()
            ))
        }
        None => Cow::Borrowed(t!("settings-plugin-choice-auto")),
    }
}
