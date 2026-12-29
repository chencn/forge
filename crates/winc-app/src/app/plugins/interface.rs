//! 合并和执行插件提供的菜单项和按钮。

use std::collections::{BTreeMap, BTreeSet, HashSet};

use winc_config::plugin::{
    ButtonIcon, ButtonLocation, KeybindingTarget, MenuLocation, MenuPosition, Platform, Platforms,
    When, git_host_setting, has_extension, segment_matches,
};
use winc_config::{Config, Json};

use super::contributions::Contributions;
use super::hidden::{Clause, Hidden, Need};
use super::*;
use crate::app::input::context_menu::{MenuCommand, MenuEntry};
use winc_keymap::Action;

mod bars;
mod builtin_icons;
mod git_menus;
mod icons;
mod overflow;
mod root;
mod selection;
mod shown;
mod targets;
#[cfg(test)]
mod tests;
mod tree_menu;

pub(crate) use bars::VisibleButton;
pub(super) use bars::WindowInterface;
pub(in crate::app) use builtin_icons::builtin_icon;
pub(crate) use git_menus::{GitMenuTarget, GitObject};
pub(crate) use icons::ICON_EDGE;
pub(crate) use icons::IconResult;
pub(crate) use icons::{Icon, IconPixels};
pub(super) use icons::{load_file_icons, load_icons, load_page_icons};
pub(crate) use overflow::MORE_BUTTON;
pub(super) use root::Listings;
pub(crate) use root::RootEntries;
pub(crate) use selection::LargeSelection;

pub(crate) use targets::OwnedPluginTarget;
pub(in crate::app) use targets::{PickedItem, PluginTarget};
use tree_menu::TreeTargets;

/// 每个插件在一个栏上最多提供的按钮数，也是一个栏上同时显示的插件按钮数。
pub(super) const BAR_BUTTONS: usize = 4;

#[derive(Debug, Clone, PartialEq)]
enum Target {
    Action(Action),
    ShellAction(Action, bool),
    Command(usize),
    Snippet(String),
    Dialog(usize),
    /// 代码插件的页面或主进程动作。
    Code(code::CodeTarget),
    /// 快速打开面板的来源。
    Picker(usize),
}

impl Target {
    fn resolve(value: &KeybindingTarget, all: &Contributions) -> Option<Self> {
        match value {
            KeybindingTarget::Command(id) => all
                .command_ids
                .get(id)
                .and_then(|indices| indices.first())
                .map(|&index| Self::Command(index))
                .or_else(|| {
                    Action::from_id(id).map(|action| match action {
                        Action::InstallShellCommand | Action::UninstallShellCommand => {
                            Self::ShellAction(action, crate::shell_command::placement().is_some())
                        }
                        _ => Self::Action(action),
                    })
                }),
            KeybindingTarget::NamedSnippet(id) => all
                .snippets
                .names
                .contains_key(id)
                .then(|| Self::Snippet(id.clone())),
            KeybindingTarget::Dialog(id) => all.dialog_ids.get(id).copied().map(Self::Dialog),
            KeybindingTarget::InlineSnippet(_) | KeybindingTarget::Steps(_) => None,
            KeybindingTarget::Page(_) | KeybindingTarget::Main(_) => code::CodeTarget::of(value)
                .filter(|target| all.code_usable(target))
                .map(Self::Code),
            KeybindingTarget::Picker(id) => all.picker_index(id).map(Self::Picker),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(in crate::app) struct Conditions {
    languages: Option<HashSet<String>>,
    /// 小写扩展名，可以含多段。
    extensions: Option<Vec<String>>,
    file_names: Option<HashSet<String>>,
    windows_names: Option<HashSet<String>>,
    project_files: Option<HashSet<String>>,
    /// `gitHosts` 的主机模式，引用的设置已按当前值换成其中的主机。
    git_hosts: Option<Vec<String>>,
    /// 条件中的设置取值不成立。设置改变时贡献随之重建，因此在收集时求值。
    settings_fail: bool,
    remote: Option<bool>,
    platforms: Option<Platforms>,
}

/// 返回按设置键查询插件设置当前值的函数。
pub(super) fn setting_lookup<'a>(
    plugin: &'a Plugin,
    config: &'a Config,
) -> impl Fn(&str) -> Option<&'a Json> + 'a {
    let saved = config.plugins_settings.get(&plugin.id);
    move |key| {
        plugin
            .settings
            .iter()
            .find(|setting| setting.key == key)
            .map(|setting| setting.value(saved))
    }
}

/// 把条件中 `projectFiles` 的路径加入需要检查的集合。
pub(super) fn add_patterns(patterns: &mut BTreeSet<String>, when: &When) {
    patterns.extend(when.project_files.iter().flatten().cloned());
}

impl Conditions {
    /// 按插件设置的当前值构造条件。
    ///
    /// `gitHosts` 引用的设置取其值中的主机，值为空或读不出主机时不加入。主机中不会出现 `*`，
    /// 因此按模式比较即为完全相同。
    pub(super) fn of(when: &When, plugin: &Plugin, config: &Config) -> Self {
        let lookup = setting_lookup(plugin, config);
        let mut conditions = Self::new(when, when.settings_hold(&lookup));
        if let (Some(hosts), Some(values)) = (&mut conditions.git_hosts, &when.git_hosts) {
            hosts.extend(
                values
                    .iter()
                    .filter_map(|value| lookup(git_host_setting(value)?)?.as_str())
                    .filter_map(winc_editor::git::address_host)
                    .filter(|host| !host.contains('*')),
            );
        }
        conditions
    }

    /// 构造条件，`settings_hold` 为 `settings` 字段是否成立。`gitHosts` 只保留主机模式。
    pub(super) fn new(when: &When, settings_hold: bool) -> Self {
        let exact = |values: &Option<Vec<String>>| {
            values.as_ref().map(|names| names.iter().cloned().collect())
        };
        let lower = |values: &Option<Vec<String>>| {
            values
                .as_ref()
                .map(|names| names.iter().map(|name| name.to_lowercase()).collect())
        };
        Self {
            languages: exact(&when.languages),
            extensions: when
                .extensions
                .as_ref()
                .map(|names| names.iter().map(|name| name.to_lowercase()).collect()),
            file_names: exact(&when.file_names),
            windows_names: lower(&when.file_names),
            project_files: exact(&when.project_files),
            git_hosts: when.git_hosts.as_ref().map(|hosts| {
                (hosts.iter())
                    .filter(|host| git_host_setting(host).is_none())
                    .cloned()
                    .collect()
            }),
            settings_fail: !settings_hold,
            remote: when.remote,
            platforms: when.platforms,
        }
    }

    pub(in crate::app) fn matches(&self, input: &MatchInput<'_>) -> bool {
        self.failing(input).is_none()
    }

    /// 返回在 `input` 下不成立的第一项条件，全部成立时为 `None`。
    pub(in crate::app) fn failing(&self, input: &MatchInput<'_>) -> Option<Clause> {
        let field = |set: &Option<HashSet<String>>, value: Option<&str>| {
            set.as_ref()
                .is_none_or(|set| value.is_some_and(|value| set.contains(value)))
        };
        let (names, name) = if input.windows {
            (&self.windows_names, input.windows_name.as_deref())
        } else {
            (&self.file_names, input.name.as_deref())
        };
        let checks: [(Clause, &dyn Fn() -> bool); 8] = [
            (Clause::Settings, &|| !self.settings_fail),
            (Clause::Remote, &|| {
                self.remote.is_none_or(|remote| remote == input.remote)
            }),
            (Clause::Platforms, &|| {
                (self.platforms).is_none_or(|platforms| matches_platform(platforms, input.platform))
            }),
            (Clause::Languages, &|| {
                field(&self.languages, input.language)
            }),
            (Clause::Extensions, &|| {
                self.extensions.as_ref().is_none_or(|extensions| {
                    input
                        .lower_name
                        .as_deref()
                        .is_some_and(|name| extensions.iter().any(|ext| has_extension(name, ext)))
                })
            }),
            (Clause::FileNames, &|| field(names, name)),
            (Clause::ProjectFiles, &|| {
                (self.project_files.as_ref())
                    .is_none_or(|files| input.root.is_some_and(|root| !root.is_disjoint(files)))
            }),
            (Clause::GitHosts, &|| {
                self.git_hosts.as_ref().is_none_or(|patterns| {
                    input.git_hosts.is_some_and(|hosts| {
                        hosts.iter().any(|host| {
                            (patterns.iter()).any(|pattern| segment_matches(pattern, host))
                        })
                    })
                })
            }),
        ];
        checks
            .into_iter()
            .find(|(_, holds)| !holds())
            .map(|(clause, _)| clause)
    }
}

/// 判断显示条件时目标与项目的情况。
pub(in crate::app) struct MatchInput<'a> {
    language: Option<&'a str>,
    /// 小写的文件名，目标是文件夹或没有文件时为 `None`。
    lower_name: Option<String>,
    name: Option<std::borrow::Cow<'a, str>>,
    windows: bool,
    windows_name: Option<String>,
    /// 项目中存在的 `projectFiles` 路径。
    root: Option<&'a HashSet<String>>,
    /// 项目所在仓库远程地址中的主机，尚未读取时为 `None`。
    git_hosts: Option<&'a [String]>,
    remote: bool,
    /// 运行命令的主机的系统，远端主机的系统尚未识别时为 `None`。
    platform: Option<Platform>,
}

impl MatchInput<'_> {
    /// 去掉目标文件，`languages`、`extensions` 与 `fileNames` 随之不成立，项目条件不受影响。
    pub(in crate::app) fn without_file(self) -> Self {
        Self {
            language: None,
            lower_name: None,
            name: None,
            windows_name: None,
            ..self
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Entry {
    /// 提供该项的插件在插件目录中的序号。
    plugin: usize,
    target: Target,
    title: Option<String>,
    builtin: Option<crate::icons::Icon>,
    when: Conditions,
}

/// 按钮的稳定标识：提供按钮的插件 id、目标标识以及按钮在清单中的序号。插件重新载入后
/// 按钮在栏上的全局序号可能改变，但同一目标的不同按钮不会在溢出菜单中冲突。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ButtonKey {
    plugin: String,
    target: String,
    row: usize,
}

#[derive(Debug, PartialEq)]
struct BarButton {
    entry: Entry,
    /// 按钮在插件清单中的序号。
    row: usize,
    key: ButtonKey,
    svg: Option<Icon>,
}

#[derive(Debug, Default, PartialEq)]
pub(super) struct Interface {
    menus: Vec<Entry>,
    /// 各菜单项是否排在内置菜单项之前，与 `menus` 一一对应。
    menu_start: Vec<bool>,
    menu_locations: [Vec<usize>; MenuLocation::COUNT],
    buttons: [Vec<BarButton>; ButtonLocation::COUNT],
    /// 未收集的按钮，键为插件序号与按钮在清单中的序号，值为原因。
    skipped: BTreeMap<(usize, usize), Hidden>,
    /// 各条件 `projectFiles` 中的全部路径。
    pub(super) project_files: BTreeSet<String>,
    /// 是否有条件使用 `gitHosts`，需要读取项目所在仓库的远程地址。
    pub(super) git_hosts: bool,
    /// 各输入 `default` 中的全部候选路径。
    pub(super) candidates: BTreeSet<super::candidates::Candidate>,
    buttons_need_selection: bool,
}

/// 返回清单条目 `<field>[<entry>]`（名称为 `name`）的字段 `key` 指向不存在的命令 `command` 时的
/// 问题说明，写法与清单的其他问题相同。
pub(super) fn unknown_target(
    (field, entry, name): (&str, usize, &str),
    key: &str,
    command: &str,
) -> String {
    let reason = t!(
        "settings-plugin-interface-target",
        key = t!("config-plugin-key", key = key),
        command = winc_config::Json::String(command.to_owned()).compact()
    );
    t!(
        "config-plugin-entry-named",
        field = field,
        index = entry + 1,
        name = name,
        reason = reason
    )
}

impl Interface {
    /// 是否需要检查项目根目录下的路径。
    pub(super) fn tracks_root(&self) -> bool {
        !self.project_files.is_empty() || !self.candidates.is_empty() || self.git_hosts
    }

    pub(super) fn collect<'a>(
        plugins: impl Iterator<Item = (usize, &'a InstalledPlugin, &'a Plugin)> + Clone,
        all: &Contributions,
        config: &Config,
        notes: &mut [Vec<String>],
        platform: Option<Platform>,
    ) -> Self {
        let mut out = Self::default();
        let invalid = |field: &str, entry: usize, target: &KeybindingTarget| {
            unknown_target((field, entry, target.id()), "command", target.id())
        };

        let mut ordered: Vec<_> = plugins.clone().collect();
        ordered.sort_by(|(_, _, a), (_, _, b)| (&a.name, &a.id).cmp(&(&b.name, &b.id)));
        for (index, _, plugin) in ordered {
            for menu in &plugin.menus {
                let Some(target) = Target::resolve(&menu.target, all) else {
                    notes[index].push(invalid("menus", menu.entry, &menu.target));
                    continue;
                };
                for &location in &menu.locations {
                    out.menu_locations[location as usize].push(out.menus.len());
                }
                add_patterns(&mut out.project_files, &menu.when);
                out.menu_start.push(menu.position == MenuPosition::Start);
                out.menus.push(Entry {
                    plugin: index,
                    target,
                    title: menu.title.clone(),
                    builtin: menu.icon.and_then(builtin_icon),
                    when: Conditions::of(&menu.when, plugin, config),
                });
            }
        }
        for (index, installed, plugin) in plugins {
            super::candidates::add_candidates(&mut out.candidates, &plugin.inputs);
            let mut counts = [0; ButtonLocation::COUNT];
            for (row, button) in plugin.buttons.iter().enumerate() {
                let Some(target) = Target::resolve(&button.target, all) else {
                    notes[index].push(invalid("buttons", button.entry, &button.target));
                    // 目标命令因权限未收集时以此为原因。
                    let skipped = (all.skipped_commands.values()).find(|(id, _)| {
                        matches!(&button.target, KeybindingTarget::Command(target) if target == id)
                    });
                    // 页面和主进程动作的目标因主进程不可用而未收集时，以此为原因。
                    let blocked = code::CodeTarget::of(&button.target)
                        .and_then(|target| all.code_blocked.get(target.plugin()).copied());
                    let reason = skipped
                        .map(|&(_, reason)| reason)
                        .or(blocked)
                        .unwrap_or(Hidden::Target);
                    out.skipped.insert((index, row), reason);
                    continue;
                };
                let platforms = target_platforms(&target, all);
                if !platforms.is_empty()
                    && !platforms
                        .iter()
                        .any(|&each| matches_platform(each, platform))
                {
                    let all = platforms.into_iter().fold(Platforms::default(), union);
                    out.skipped.insert((index, row), Hidden::Platform(all));
                    continue;
                }
                // 只限制单个插件的按钮数。各按钮的条件在显示时才判断，栏上的数量上限届时再应用。
                let count = &mut counts[button.location as usize];
                if *count == BAR_BUTTONS {
                    notes[index].push(t!(
                        "settings-plugin-button-limit",
                        title = button.title.as_str(),
                        limit = BAR_BUTTONS
                    ));
                    out.skipped.insert((index, row), Hidden::Limit);
                    continue;
                }
                *count += 1;
                if let Target::Command(index) = target {
                    out.buttons_need_selection |= all.command_ids[&all.commands[index].id]
                        .iter()
                        .any(|&index| uses_selection(&all.commands[index]));
                }
                add_patterns(&mut out.project_files, &button.when);
                out.buttons[button.location as usize].push(BarButton {
                    entry: Entry {
                        plugin: index,
                        target,
                        title: Some(button.title.clone()),
                        builtin: match &button.icon {
                            Some(ButtonIcon::Builtin(name)) => builtin_icon(name),
                            _ => None,
                        },
                        when: Conditions::of(&button.when, plugin, config),
                    },
                    row,
                    key: ButtonKey {
                        plugin: plugin.id.clone(),
                        target: button.target.id().to_owned(),
                        row,
                    },
                    svg: installed.assets.icons.get(row).cloned().flatten(),
                });
            }
        }
        out
    }
}

/// 返回按钮目标各条目适用的系统：命令为同一标识的各条目，对话框为其自身，其他目标没有。
fn target_platforms(target: &Target, all: &Contributions) -> Vec<Platforms> {
    match *target {
        Target::Command(index) => (all.command_ids.get(&all.commands[index].id).into_iter())
            .flatten()
            .map(|&index| all.commands[index].platforms)
            .collect(),
        Target::Dialog(index) => all
            .dialogs
            .get(index)
            .map(|dialog| dialog.platforms)
            .into_iter()
            .collect(),
        Target::Picker(index) => vec![all.pickers[index].platforms()],
        _ => Vec::new(),
    }
}

/// 返回两个系统集合的并集：全集去掉两者补集的交集。
fn union(a: Platforms, b: Platforms) -> Platforms {
    Platforms::ALL.without(Platforms::ALL.without(a).without(b))
}

/// 命令是否随选区改变可用状态：引用了选中的文本，或从选区读取输入、用输出替换选区。
fn uses_selection(command: &PluginCommand) -> bool {
    command.needs_selection
        || command.command.stdin.needs_selection()
        || command.command.output.replaces_selection()
}

impl App {
    pub(in crate::app) fn interface_input<'a>(
        &'a self,
        target: PluginTarget<'a>,
        platform: Option<Platform>,
    ) -> MatchInput<'a> {
        let (name, language, directory) = match target {
            PluginTarget::Active => self.editor.active().map_or((None, None, false), |doc| {
                (
                    (doc.path.as_deref())
                        .or_else(|| self.plugin_page_file(doc.id))
                        .and_then(winc_editor::file_name),
                    Some(doc.highlighter.language().id),
                    false,
                )
            }),
            PluginTarget::Tab(id) => (
                self.document_file_target(id)
                    .and_then(winc_editor::file_name),
                self.editor
                    .document(id)
                    .map(|doc| doc.highlighter.language().id),
                false,
            ),
            PluginTarget::File(path) => {
                let name = winc_editor::file_name(path);
                let open = self
                    .editor
                    .documents
                    .iter()
                    .find(|doc| doc.path.as_deref() == Some(path) && !doc.is_pending());
                let language = open
                    .map(|doc| doc.highlighter.language().id)
                    .or_else(|| Some(self.editor.detect_language(name.as_deref()?).id));
                (name, language, false)
            }
            PluginTarget::Folder(path) => (winc_editor::file_name(path), None, true),
            PluginTarget::Multiple(_) => (None, None, false),
            PluginTarget::Git(git) => match git.file() {
                Some(path) => return self.interface_input(PluginTarget::File(path), platform),
                None => (None, None, false),
            },
            PluginTarget::Picked(item) => return self.interface_input(item.document(), platform),
        };
        let lower_name = (!directory)
            .then(|| name.as_deref().map(str::to_lowercase))
            .flatten();
        let windows = platform == Some(Platform::Windows);
        let windows_name = windows
            .then(|| name.as_deref().map(str::to_lowercase))
            .flatten();
        MatchInput {
            language,
            lower_name,
            name,
            windows,
            windows_name,
            root: self
                .plugins
                .as_ref()
                .and_then(|p| p.interface.root_names(self.editor.root())),
            git_hosts: self
                .plugins
                .as_ref()
                .and_then(|p| p.interface.root_git_hosts(self.editor.root())),
            remote: self.editor.root().is_some_and(winc_backend::is_remote),
            platform,
        }
    }

    pub(super) fn plugin_save_condition(&self, id: DocumentId, when: &Conditions) -> bool {
        let target = PluginTarget::Tab(id);
        let platform = self.plugin_command_context_at(target).platform();
        when.matches(&self.interface_input(target, platform))
    }

    fn interface_command(&self, index: usize, at: PluginTarget<'_>) -> Option<usize> {
        self.interface_command_or_need(index, at)?.ok()
    }

    /// 在第 `index` 个命令及同一标识的其他条目中找出在 `at` 处可以运行的一个。都不能运行时
    /// 返回其中一个条目的序号和原因：优先取支持运行主机系统的条目。命令不存在时为 `None`。
    pub(super) fn interface_command_or_need(
        &self,
        index: usize,
        at: PluginTarget<'_>,
    ) -> Option<Result<usize, (usize, Need)>> {
        let all = self.contributions()?;
        let context = self.plugin_command_context_at(at);
        let mut found: Option<(usize, Need)> = None;
        for &index in all.command_ids.get(&all.commands.get(index)?.id)? {
            match context.unavailable(&all.commands[index]) {
                None => return Some(Ok(index)),
                Some(need) => {
                    if found.is_none_or(|(_, old)| old == Need::Platform && need != Need::Platform)
                    {
                        found = Some((index, need));
                    }
                }
            }
        }
        found.map(Err)
    }

    /// 返回条目 `entry` 在 `at` 处不显示的原因：显示条件中不成立的一项，或目标不可用的原因。
    /// `input` 为 `at` 处判断显示条件的情况。
    fn plugin_entry_hidden(
        &self,
        entry: &Entry,
        input: &MatchInput<'_>,
        at: PluginTarget<'_>,
    ) -> Option<Hidden> {
        if let Some(clause) = entry.when.failing(input) {
            return Some(Hidden::When(clause));
        }
        self.interface_unavailable(&entry.target, at)
    }

    /// 返回目标 `target` 在 `at` 处不可用的原因，可用时为 `None`。
    fn interface_unavailable(&self, target: &Target, at: PluginTarget<'_>) -> Option<Hidden> {
        match *target {
            Target::Action(action) => {
                (!self.action_available(action)).then_some(Hidden::Action(action))
            }
            Target::ShellAction(action, available) => {
                (!available).then_some(Hidden::Action(action))
            }
            Target::Command(index) => match self.interface_command_or_need(index, at) {
                Some(Ok(_)) => None,
                Some(Err((index, need))) => Some(Hidden::Command(index, need)),
                None => Some(Hidden::Target),
            },
            Target::Snippet(_) => (!self.can_insert_plugin_snippet()).then_some(Hidden::Snippet),
            Target::Dialog(index) => {
                let Some(dialog) = self.contributions().and_then(|all| all.dialogs.get(index))
                else {
                    return Some(Hidden::Target);
                };
                let platform = self.plugin_command_context_at(at).platform();
                (!matches_platform(dialog.platforms, platform))
                    .then_some(Hidden::Platform(dialog.platforms))
            }
            Target::Code(ref target) => (!self.code_available(target)).then_some(Hidden::Target),
            Target::Picker(index) => {
                let Some(source) = self.contributions().and_then(|all| all.pickers.get(index))
                else {
                    return Some(Hidden::Target);
                };
                let platform = self.plugin_command_context().platform();
                (!matches_platform(source.platforms(), platform))
                    .then_some(Hidden::Platform(source.platforms()))
            }
        }
    }

    pub(super) fn run_dialog_builtin_action(&mut self, action: Action) {
        let source = code::CodeSource::Button;
        self.run_interface_target(Target::Action(action), PluginTarget::Active, source, false);
    }

    fn run_interface_target(
        &mut self,
        target: Target,
        at: PluginTarget<'_>,
        source: code::CodeSource,
        force_dialog: bool,
    ) {
        match target {
            Target::Action(action) | Target::ShellAction(action, true)
                if self.action_available(action) =>
            {
                self.run_palette_action(action)
            }
            Target::Command(index) => {
                if let Some(index) = self.interface_command(index, at) {
                    self.run_plugin_command_with(index, at, force_dialog);
                }
            }
            Target::Snippet(id) if self.can_insert_plugin_snippet() => {
                if let Some(body) = self.named_snippet_body(&id) {
                    self.dismiss_lsp_completion();
                    self.set_focus(Focus::Editor);
                    self.insert_parsed_snippet(&body.0, None, Vec::new());
                    self.request_redraw();
                }
            }
            Target::Dialog(index) => {
                self.open_plugin_dialog(index, at);
            }
            Target::Code(target) => {
                self.run_code_target(&target, source, at);
            }
            Target::Picker(index) => {
                self.open_picker_source(index);
            }
            _ => {}
        }
    }

    fn plugin_menu_target<'a>(
        &'a self,
        menu: &'a MenuTarget,
    ) -> Option<(PluginTarget<'a>, MenuLocation)> {
        match menu {
            MenuTarget::Tree(path) => {
                let workspace = self.editor.workspace.as_ref()?;
                let path = path.as_deref().unwrap_or(&workspace.root);
                let folder = path == workspace.root
                    || workspace.is_folder_row(path)
                    || workspace
                        .row_of(path)
                        .is_some_and(|i| workspace.rows()[i].kind == winc_editor::EntryKind::Dir);
                Some(if folder {
                    (PluginTarget::Folder(path), MenuLocation::Folder)
                } else {
                    (PluginTarget::File(path), MenuLocation::File)
                })
            }
            MenuTarget::Tab(id) => Some((PluginTarget::Tab(*id), MenuLocation::Tab)),
            MenuTarget::Project => Some((
                PluginTarget::Folder(self.editor.root()?),
                MenuLocation::Project,
            )),
            MenuTarget::Editor(id)
                if self.editor.active().is_some_and(|doc| doc.id == *id)
                    && !self
                        .git
                        .merge
                        .menu_part
                        .is_some_and(|p| p != 1 && self.merge_panes_for(*id).is_some()) =>
            {
                Some((PluginTarget::Active, MenuLocation::Editor))
            }
            _ => None,
        }
    }

    pub(in crate::app) fn add_plugin_menu(&self, menu: &MenuTarget, items: &mut Vec<MenuEntry>) {
        let Some(all) = self
            .contributions()
            .filter(|all| !all.interface.menus.is_empty())
        else {
            return;
        };
        let mut entries = Vec::new();
        if let Some(workspace) = self.multiple_plugin_menu_workspace(menu) {
            if let Some(targets) = TreeTargets::read(workspace) {
                self.add_multiple_plugin_menu(all, &targets, &mut entries);
            }
        } else {
            self.add_single_plugin_menu(all, menu, &mut entries);
        }
        if entries.is_empty() {
            return;
        }
        // 位置为 `start` 的菜单项排在内置菜单项之前，其余排在之后，两组各自保持原有的顺序。
        let (start, end): (Vec<_>, Vec<_>) = entries.into_iter().partition(|entry| {
            matches!(entry, MenuEntry::Item(MenuCommand::PluginContribution(index), _)
                if all.interface.menu_start[*index])
        });
        let group = |entries: Vec<MenuEntry>| {
            if entries.len() > 3 {
                vec![MenuEntry::Submenu(
                    self.plugin_submenu_title(all, &entries),
                    entries,
                )]
            } else {
                entries
            }
        };
        // 项目菜单中插件一组位于「关闭」之前，其他菜单中位于末尾。
        let mut at = items.len();
        if matches!(menu, MenuTarget::Project) {
            at = items.iter().position(is_close).unwrap_or(at);
        }
        insert_group(items, at, group(end));
        insert_group(items, 0, group(start));
    }

    /// 返回收起插件菜单项的子菜单标题：各项来自同一个插件时为该插件的名称，否则为「插件」。
    fn plugin_submenu_title(&self, all: &Contributions, entries: &[MenuEntry]) -> String {
        let mut plugins = entries.iter().map(|entry| match entry {
            MenuEntry::Item(MenuCommand::PluginContribution(index), _) => {
                all.interface.menus.get(*index).map(|entry| entry.plugin)
            }
            _ => None,
        });
        let first = plugins.next().flatten();
        first
            .filter(|&first| plugins.all(|plugin| plugin == Some(first)))
            .and_then(|plugin| self.plugin_at(plugin))
            .map_or_else(
                || t!("settings-plugins-module").to_owned(),
                |plugin| plugin.name().to_owned(),
            )
    }

    fn add_single_plugin_menu(
        &self,
        all: &Contributions,
        menu: &MenuTarget,
        entries: &mut Vec<MenuEntry>,
    ) {
        let lists = (
            self.git.branches.as_slice(),
            self.git.stashes.as_slice(),
            self.git.tags.as_slice(),
        );
        self.with_plugin_menu_target(all, menu, lists, |at, location| {
            self.add_plugin_menu_at(all, at, location, entries);
        });
    }

    /// 把位于 `location`、作用于 `at` 的插件菜单项中可以显示的各项加入 `entries`。
    fn add_plugin_menu_at(
        &self,
        all: &Contributions,
        at: PluginTarget<'_>,
        location: MenuLocation,
        entries: &mut Vec<MenuEntry>,
    ) {
        let selection = location == MenuLocation::Editor
            && self
                .editor
                .active()
                .is_some_and(|doc| !doc.selection.is_empty());
        let locations = &all.interface.menu_locations;
        let mut candidates = locations[location as usize].iter().copied().peekable();
        let mut selected = locations[MenuLocation::Selection as usize]
            .iter()
            .copied()
            .filter(|_| selection)
            .peekable();
        let input = self.interface_input(at, self.plugin_command_context_at(at).platform());
        while candidates.peek().is_some() || selected.peek().is_some() {
            let index = match (candidates.peek(), selected.peek()) {
                (Some(a), Some(b)) if a == b => {
                    selected.next();
                    candidates.next()
                }
                (Some(a), Some(b)) if a > b => selected.next(),
                (None, _) => selected.next(),
                _ => candidates.next(),
            };
            let Some(index) = index else { break };
            let entry = &all.interface.menus[index];
            if self.plugin_entry_hidden(entry, &input, at).is_none() {
                entries.push(MenuEntry::Item(
                    MenuCommand::PluginContribution(index),
                    true,
                ));
            }
        }
    }

    /// 返回第 `index` 个插件菜单项的内置图标。
    pub(in crate::app) fn plugin_menu_icon(&self, index: usize) -> Option<crate::icons::Icon> {
        self.contributions()?.interface.menus.get(index)?.builtin
    }

    pub(in crate::app) fn plugin_menu_title(&self, index: usize) -> &str {
        let Some(all) = self.contributions() else {
            return "";
        };
        let Some(entry) = all.interface.menus.get(index) else {
            return "";
        };
        entry
            .title
            .as_deref()
            .unwrap_or_else(|| match &entry.target {
                Target::Action(action) | Target::ShellAction(action, _) => action.title(),
                Target::Command(index) => (self.overlays.context_menu.as_ref())
                    .and_then(|menu| {
                        let lists = (
                            menu.branches.as_slice(),
                            menu.stashes.as_slice(),
                            menu.tags.as_slice(),
                        );
                        self.with_plugin_menu_target(all, &menu.target, lists, |at, _| {
                            self.interface_command(*index, at)
                        })
                    })
                    .flatten()
                    .map_or("", |index| all.commands[index].command.run.name.as_str()),
                Target::Snippet(id) => all.snippets.names[id].name.as_str(),
                Target::Dialog(index) => all
                    .dialogs
                    .get(*index)
                    .map_or("", |dialog| dialog.dialog.title.as_str()),
                Target::Code(target) => all.code_title(target),
                Target::Picker(index) => &all.pickers[*index].title,
            })
    }

    /// 执行菜单 `menu` 中第 `index` 个插件菜单项。`lists` 为弹出菜单时的分支、储藏和标签列表。
    pub(in crate::app) fn run_plugin_menu(
        &mut self,
        menu: MenuTarget,
        index: usize,
        lists: (
            &[winc_editor::git::Branch],
            &[winc_editor::git::Stash],
            &[String],
        ),
    ) {
        if let Some(workspace) = self.multiple_plugin_menu_workspace(&menu) {
            if let Some(targets) = TreeTargets::read(workspace) {
                self.run_multiple_plugin_menu(index, &targets);
            }
            return;
        }
        let Some(entry) = self
            .contributions()
            .and_then(|all| all.interface.menus.get(index))
        else {
            return;
        };
        let target = entry.target.clone();
        let force = self.alt_held();
        let source = code::CodeSource::Menu;
        let all = self.contributions();
        if let Some(git) =
            all.and_then(|all| self.plugin_git_target(all, &menu, lists.0, lists.1, lists.2))
        {
            return self.run_interface_target(target, PluginTarget::Git(&git), source, force);
        }
        // 树路径保存在菜单中。根目录另取副本，以便启动命令时更新窗口。
        let location = self.plugin_menu_target(&menu).map(|(_, location)| location);
        match menu {
            MenuTarget::Tree(path) => {
                let Some(location) = location else { return };
                if let Some(path) = path.or_else(|| self.editor.root().map(Path::to_path_buf)) {
                    let at = if location == MenuLocation::Folder {
                        PluginTarget::Folder(&path)
                    } else {
                        PluginTarget::File(&path)
                    };
                    self.run_interface_target(target, at, source, force);
                }
            }
            MenuTarget::Tab(id) => {
                self.run_interface_target(target, PluginTarget::Tab(id), source, force)
            }
            MenuTarget::Project if location.is_some() => {
                if let Some(root) = self.editor.root().map(Path::to_path_buf) {
                    self.run_interface_target(target, PluginTarget::Folder(&root), source, force);
                }
            }
            MenuTarget::Editor(_) if location.is_some() => {
                self.run_interface_target(target, PluginTarget::Active, source, force)
            }
            _ => {}
        }
    }
}

/// 把插件菜单项 `entries` 作为一组插入 `items` 的位置 `at`，与前后的菜单项以分隔线隔开。
fn insert_group(items: &mut Vec<MenuEntry>, at: usize, mut entries: Vec<MenuEntry>) {
    if entries.is_empty() {
        return;
    }
    if at < items.len() && items[at] != MenuEntry::Separator {
        entries.push(MenuEntry::Separator);
    }
    if at > 0 && items[at - 1] != MenuEntry::Separator {
        entries.insert(0, MenuEntry::Separator);
    }
    items.splice(at..at, entries);
}

/// 菜单项是否为「关闭目录」或「关闭项目」。
fn is_close(entry: &MenuEntry) -> bool {
    matches!(
        entry,
        MenuEntry::Item(MenuCommand::CloseFolder | MenuCommand::CloseProject, _)
    )
}
