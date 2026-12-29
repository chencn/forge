//! 合并已启用插件提供的主题、文件类型、工具和快捷键。

use winc_config::plugin::{
    self, ContextVariable, Permission, Platform, Platforms, Reference, SystemText,
};
use winc_editor::format::Task;
use winc_syntax::FileAssociations;

use super::dialogs::PluginDialog;
use super::platforms::matches_platform;
use super::requires::{Needs, Requires, needs, required};
use super::shortcuts::Shortcuts;
use super::snippets::{CatalogSnippets, SnippetIndex};
use super::syntax::{CatalogSyntax, SyntaxPlan, WindowLanguages, collect_languages};
use super::*;
use crate::app::debug::Adapter;
use winc_theme::ThemeEntry;

use debuggers::Debuggers;

/// 各语言的插件工具：适用的系统、工具、来源插件的名称、插件指定的存放程序的目录，以及插件
/// 需要的程序。
type ToolTable<T> = BTreeMap<&'static str, Vec<(Platforms, T, Arc<str>, Bins, Requires)>>;

/// 插件指定的存放程序的目录（`localBin`），没有指定时为 `None`。
pub(in crate::app) type Bins = Option<Arc<[String]>>;

/// 插件提供的已加载界面语言包。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LoadedLocalization {
    /// 规范化后的 BCP 47 语言标签（如 `pt-BR`）。
    pub(crate) id: String,
    /// 该语言的自称（如 `Português (Brasil)`）。
    pub(crate) name: String,
    /// 语言包内全部 `.ftl` 文件的文件名与源码，按文件名排序。
    pub(crate) sources: Vec<(String, String)>,
}

/// 单个工具的归属记录（适用平台、值、插件名、本地目录、前置依赖）。
type ToolEntry<T> = (Platforms, T, Arc<str>, Bins, Requires);

/// 当前窗口允许使用的插件贡献。
#[derive(Debug, Default, PartialEq)]
pub(in crate::app) struct Contributions {
    themes: Vec<ThemeEntry>,
    pub(crate) localizations: Vec<LoadedLocalization>,
    pub(in crate::app) files: FileAssociations,
    pub(super) file_icons: super::file_icons::FileIcons,
    /// 格式化命令及条目中的 `formatOnSave`。
    format: ToolTable<(String, Option<bool>)>,
    fix: ToolTable<String>,
    /// 代替官方插件的语言服务器。同一插件为一种语言提供的多个命令依次尝试，使用第一个找到的。
    lsp: ToolTable<Vec<winc_config::LspCommand>>,
    debug: Debuggers,
    /// 各插件声明的全部语言服务器，官方插件的排在最后。
    pub(in crate::app) servers: Arc<plugin::Servers>,
    pub(super) shortcuts: Shortcuts,
    pub(super) interface: interface::Interface,
    pub(super) commands: Vec<PluginCommand>,
    pub(super) command_ids: BTreeMap<String, Vec<usize>>,
    /// 未收集的命令，键为插件序号与命令在清单中的序号，值为命令的完整标识和原因。
    pub(super) skipped_commands: BTreeMap<(usize, usize), (String, hidden::Hidden)>,
    pub(super) dialogs: Vec<PluginDialog>,
    pub(super) dialog_ids: BTreeMap<String, usize>,
    /// 主进程已可使用的代码插件，键为插件标识。
    pub(super) code: BTreeMap<String, code::CodePlugin>,
    /// 用来打开文件的页面：插件标识与页面在 [`code::CodePlugin::pages`] 中的序号，按插件在安装
    /// 列表中的顺序和页面在清单中的顺序排列。没有声明 `opens` 或被用户关掉的页面不在其中。
    pub(super) opens: Vec<(String, usize)>,
    /// 获得批准的预览页面，按声明顺序匹配。
    pub(super) previews: Vec<(String, usize)>,
    /// 声明了格式化文档的代码插件标识，按插件在安装列表中的顺序排列。
    pub(super) code_formatters: Vec<String>,
    /// 主进程不能使用的代码插件及其原因，键为插件标识。
    pub(super) code_blocked: BTreeMap<String, hidden::Hidden>,
    /// 清单中指向可用页面或主进程动作的键绑定：插件序号、绑定在清单中的序号和目标。
    pub(super) code_keys: Vec<(usize, usize, code::CodeTarget)>,
    pub(super) input_plugins: Vec<PluginInputGroup>,
    /// 快速打开面板的来源，各来源选中一项后运行的命令在 `commands` 中，标识相同。
    pub(in crate::app) pickers: Vec<super::pickers::PickerSource>,
    pub(super) snippets: SnippetIndex,
    pub(super) reads_selection: bool,
    pub(super) on_save: Vec<super::save_commands::OnSaveCommand>,
    pub(super) editor: super::editor_defaults::EditorTable,
}

/// 声明了可记住输入的已启用插件。
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PluginInputGroup {
    /// 插件标识。
    pub(crate) plugin_id: String,
    /// 插件显示名称。
    pub(crate) name: Arc<str>,
    /// 插件声明的全部可记住输入，按清单顺序排列。
    pub(crate) inputs: Vec<plugin::Input>,
    /// 插件当前设置值的文字形式。
    pub(in crate::app) settings: BTreeMap<String, String>,
}

/// 带有插件显示名称和完整标识的命令。
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PluginCommand {
    /// 所属插件标识。
    pub(crate) plugin_id: String,
    /// 命令在插件清单 `commands` 中的序号，不在其中的命令（列出候选值的命令）为 0。
    pub(in crate::app) row: usize,
    /// 命令的完整标识。
    pub(crate) id: String,
    /// 插件的显示名称。
    pub(crate) source: Arc<str>,
    /// 命令声明。
    pub(crate) command: plugin::Command,
    /// 命令引用的输入字段，按插件清单中的声明顺序排列。
    pub(crate) inputs: Vec<plugin::Input>,
    pub(in crate::app) values: BTreeMap<String, String>,
    /// 设置作为整个参数引用时代入的参数，只含有这种写法的设置。
    pub(in crate::app) setting_arguments: BTreeMap<String, Vec<String>>,
    /// 只能作为整个参数引用的设置的键，这些设置没有文字形式。
    pub(in crate::app) whole_settings: std::collections::BTreeSet<String>,
    /// 写了 `discover.auto` 的选项设置的键及其 `auto`。
    pub(in crate::app) auto_settings: BTreeMap<String, SystemText>,
    /// 取值为路径的设置键，本机运行时展开其中开头的 `~/`。
    pub(in crate::app) path_settings: std::collections::BTreeSet<String>,
    /// 机密设置的键，其值在运行前从系统凭据存储中读取。
    pub(in crate::app) secret_settings: std::collections::BTreeSet<String>,
    pub(in crate::app) platforms: Platforms,
    pub(in crate::app) broad: bool,
    pub(in crate::app) needs_file: bool,
    pub(in crate::app) needs_targets: bool,
    pub(in crate::app) needs_name: bool,
    pub(in crate::app) needs_root: bool,
    pub(in crate::app) needs_line: bool,
    pub(in crate::app) needs_selection: bool,
    /// 命令引用了 `${host:os}`，须已知运行主机的系统。
    pub(in crate::app) needs_host_os: bool,
    /// 命令引用了 `${host:arch}`，须已知运行主机的处理器架构。
    pub(in crate::app) needs_host_arch: bool,
    /// 命令引用的 Git 变量和快速打开来源的变量，只在提供这些值的菜单或面板中可以运行。
    pub(in crate::app) git_variables: Vec<ContextVariable>,
    /// 命令引用了 `${plugin:dir}` 时为插件所在的目录，命令只能在本机运行。
    pub(in crate::app) plugin_dir: Option<PathBuf>,
    /// `${file:nearest:<name>}` 引用的名称，运行前在后台查找。
    pub(in crate::app) nearest: Vec<String>,
    /// 插件和命令需要的程序及引用的设置的当前值，运行前在后台查找。
    pub(in crate::app) required: Requires,
    /// 查找需要的程序时先于 `PATH` 查看的目录：插件各工具 `localBin` 的合集。
    pub(in crate::app) bins: Bins,
    /// 命令的显示条件，清单中没有写 `when` 时为 `None`。
    pub(in crate::app) when: Option<interface::Conditions>,
    /// `runOnSave` 的条件，没有声明时为 `None`。
    pub(in crate::app) save_when: Option<interface::Conditions>,
}

impl PluginCommand {
    /// 返回引用 `reference` 作为整个参数时代入的参数，按文字代入时返回 `None`。输入的值取自
    /// `inputs`。
    pub(in crate::app) fn arguments(
        &self,
        reference: Reference<'_>,
        inputs: &BTreeMap<String, super::inputs::ResolvedInput>,
    ) -> Option<Vec<String>> {
        match reference {
            Reference::Setting(key) => self.setting_arguments.get(key).cloned(),
            Reference::Input(key) => {
                let spec = self.inputs.iter().find(|input| input.key == key)?;
                spec.arguments(&inputs.get(key)?.json)
            }
            _ => None,
        }
    }

    /// 返回引用 `reference` 在系统 `platform` 的主机上代入的 `auto`：引用的是值为空、写了
    /// `discover.auto` 的选项设置或输入，`auto` 又有该系统的值时才有。输入的值取自 `inputs`。
    pub(in crate::app) fn auto(
        &self,
        reference: Reference<'_>,
        inputs: &BTreeMap<String, super::inputs::ResolvedInput>,
        platform: Option<Platform>,
    ) -> Option<&str> {
        match reference {
            Reference::Setting(key) => {
                let empty = self.values.get(key).is_some_and(String::is_empty);
                self.auto_settings.get(key).filter(|_| empty)?.on(platform)
            }
            Reference::Input(key) => {
                let empty = inputs.get(key)?.json.as_str().is_some_and(str::is_empty);
                let spec = self.inputs.iter().find(|input| input.key == key)?;
                spec.discover.as_ref().filter(|_| empty)?.auto_on(platform)
            }
            _ => None,
        }
    }

    /// 返回键为 `key` 的输入是否只能作为整个参数引用。
    pub(in crate::app) fn whole_input(&self, key: &str) -> bool {
        (self.inputs.iter()).any(|input| input.key == key && input.whole_only())
    }
}

pub(super) fn conflict(field: &str, target: &str) -> String {
    t!("settings-plugin-conflict", field = field, target = target)
}

/// 同一插件多次提供 `target` 时的说明。
fn repeated(field: &str, target: &str) -> String {
    t!("settings-plugin-repeated", field = field, target = target)
}

/// 返回命令 `command` 引用的输入字段，按清单中的声明顺序排列。
pub(super) fn used_inputs(plugin: &Plugin, command: &plugin::Command) -> Vec<plugin::Input> {
    let used: std::collections::BTreeSet<&str> = command_references(command)
        .filter_map(|reference| match reference {
            Reference::Input(key) => Some(key),
            _ => None,
        })
        .collect();
    (plugin.inputs.iter())
        .filter(|input| used.contains(input.key.as_str()))
        .cloned()
        .collect()
}

pub(super) fn uncovered(field: &str, command: &str) -> String {
    t!(
        "config-plugin-uncovered-command",
        field = field,
        command = command
    )
}

/// 返回插件 `plugin` 各设置当前值的文字，以及作为整个参数引用时代入的参数，只含有这种写法的
/// 设置。`saved` 是保存的设置值。
pub(in crate::app) fn setting_values(
    plugin: &Plugin,
    saved: Option<&BTreeMap<String, winc_config::Json>>,
) -> (BTreeMap<String, String>, BTreeMap<String, Vec<String>>) {
    let values = (plugin.settings.iter())
        .map(|setting| {
            (
                setting.key.clone(),
                plugin::setting_text(setting.value(saved)),
            )
        })
        .collect();
    let arguments = (plugin.settings.iter())
        .filter_map(|setting| {
            let items = setting.arguments(setting.value(saved))?;
            Some((setting.key.clone(), items))
        })
        .collect();
    (values, arguments)
}

/// 命令所属的插件：已安装的插件与清单、授予的权限、显示名称、各设置当前值的文字与作为整个参数
/// 代入的参数，以及先于 `PATH` 查找的目录。
pub(in crate::app) struct CommandFrom<'a> {
    pub(in crate::app) installed: &'a InstalledPlugin,
    pub(in crate::app) plugin: &'a Plugin,
    pub(in crate::app) grants: &'a [Permission],
    pub(in crate::app) source: &'a Arc<str>,
    pub(in crate::app) values: &'a BTreeMap<String, String>,
    pub(in crate::app) arguments: &'a BTreeMap<String, Vec<String>>,
    pub(in crate::app) bins: &'a Bins,
}

impl CommandFrom<'_> {
    /// 授予的权限是否覆盖 `command` 在其各系统上启动的程序，以及改变程序查找方式的环境变量。
    pub(in crate::app) fn covers(&self, command: &plugin::Command) -> bool {
        let lookup_env = |(key, _): &(String, String)| plugin::changes_program_lookup(key);
        if !self.grants.contains(&Permission::Process) && command.run.env.iter().any(lookup_env) {
            return false;
        }
        command.platforms.iter().all(|platform| {
            let windows = platform == Platform::Windows;
            if command.shell {
                plugin::permits(self.grants, &command.run.command, windows)
            } else {
                let (program, args) = (&command.run.command, &command.run.args);
                plugin::permits_direct(self.grants, program, args, windows)
            }
        })
    }

    /// 生成运行 `command` 所需的信息：完整标识 `id`、适用的系统 `platforms`、引用的输入
    /// `inputs`，以及 `runOnSave` 的条件 `save_when`。
    pub(in crate::app) fn command(
        &self,
        command: &plugin::Command,
        id: String,
        platforms: Platforms,
        inputs: Vec<plugin::Input>,
        save_when: Option<interface::Conditions>,
        config: &Config,
    ) -> PluginCommand {
        PluginCommand {
            row: 0,
            when: (command.when != plugin::When::default())
                .then(|| interface::Conditions::of(&command.when, self.plugin, config)),
            save_when,
            plugin_id: self.plugin.id.clone(),
            id,
            source: Arc::clone(self.source),
            command: command.clone(),
            inputs,
            platforms,
            broad: self.grants.contains(&Permission::Process),
            values: self.values.clone(),
            setting_arguments: self.arguments.clone(),
            whole_settings: self
                .plugin
                .settings
                .iter()
                .filter(|setting| setting.whole_only())
                .map(|setting| setting.key.clone())
                .collect(),
            auto_settings: (self.plugin.settings.iter())
                .filter_map(|setting| {
                    let auto = setting.discover.as_ref()?.auto.clone()?;
                    Some((setting.key.clone(), auto))
                })
                .collect(),
            path_settings: self
                .plugin
                .settings
                .iter()
                .filter(|setting| setting.is_path())
                .map(|setting| setting.key.clone())
                .collect(),
            secret_settings: self
                .plugin
                .settings
                .iter()
                .filter(|setting| setting.is_secret())
                .map(|setting| setting.key.clone())
                .collect(),
            needs_file: command_references(command).any(|reference| {
                matches!(
                    reference,
                    Reference::Context(ContextVariable::FilePath | ContextVariable::FileDir)
                        | Reference::Nearest(_)
                )
            }),
            needs_name: command_references(command).any(|reference| {
                matches!(
                    reference,
                    Reference::Context(ContextVariable::FileName | ContextVariable::FileStem)
                )
            }),
            needs_targets: command_references(command).any(|reference| {
                matches!(
                    reference,
                    Reference::Context(ContextVariable::FilesPaths | ContextVariable::FilesNames)
                )
            }),
            needs_root: command_references(command)
                .any(|reference| reference == Reference::Context(ContextVariable::ProjectRoot)),
            needs_line: command_references(command)
                .any(|reference| matches!(reference, Reference::Context(v) if v.is_position())),
            needs_selection: command_references(command)
                .any(|reference| reference == Reference::Context(ContextVariable::SelectionText)),
            needs_host_os: command_references(command)
                .any(|reference| reference == Reference::Context(ContextVariable::HostOs)),
            needs_host_arch: command_references(command)
                .any(|reference| reference == Reference::Context(ContextVariable::HostArch)),
            git_variables: command_references(command)
                .filter_map(|reference| match reference {
                    Reference::Context(variable) if variable.is_git() || variable.is_picker() => {
                        Some(variable)
                    }
                    _ => None,
                })
                .fold(Vec::new(), |mut found, variable| {
                    if !found.contains(&variable) {
                        found.push(variable);
                    }
                    found
                }),
            plugin_dir: command_references(command)
                .any(|reference| reference == Reference::Context(ContextVariable::PluginDir))
                .then(|| self.installed.folder.clone()),
            nearest: command_references(command)
                .filter_map(|reference| match reference {
                    Reference::Nearest(name) => Some(name.to_owned()),
                    _ => None,
                })
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .collect(),
            required: {
                let mut requires = plugin::merged(&self.plugin.requires, &command.requires);
                // 安装命令不因要安装的程序找不到而被拦下。
                requires.retain(|item| item.install.as_deref() != Some(command.id.as_str()));
                required(&requires, self.plugin, self.values)
            },
            bins: self.bins.clone(),
        }
    }
}

pub(super) fn command_references(command: &plugin::Command) -> impl Iterator<Item = Reference<'_>> {
    command
        .fields()
        .flat_map(plugin::references)
        .filter_map(|(_, reference)| reference)
}

impl CatalogAssets {
    pub(super) fn load(&mut self, folder: &Path, plugin: &mut Plugin) {
        if !plugin.compatible {
            return;
        }
        for relative in &plugin.themes {
            match ThemeEntry::load_plugin(folder, relative, &plugin.id) {
                Ok((theme, warnings)) => {
                    plugin.problems.extend(warnings);
                    self.themes.push(theme);
                }
                Err(error) => plugin.problems.push(error),
            }
        }
        for loc in &plugin.localizations {
            match load_plugin_localization(folder, loc) {
                Ok(loaded) => self.localizations.push(loaded),
                Err(error) => plugin.problems.push(error),
            }
        }
        self.syntax = CatalogSyntax::load(folder, plugin);
        self.snippets = CatalogSnippets::load(folder, plugin);
        self.icons = interface::load_icons(folder, plugin);
        self.page_icons = interface::load_page_icons(folder, plugin);
        self.file_icons = interface::load_file_icons(folder, plugin);
    }
}

impl Contributions {
    pub(super) fn collect(
        plugins: &Plugins,
        config: &Config,
        state: &State,
        platform: Option<Platform>,
    ) -> (Self, Vec<Vec<String>>, SyntaxPlan) {
        let mut out = Self::default();
        let Some(catalog) = &plugins.catalog else {
            return (out, Vec::new(), SyntaxPlan::default());
        };
        let mut notes = vec![Vec::new(); catalog.plugins.len()];
        // 只提供语言服务器和调试适配器的插件，末项为 `true`。
        let tool_plugins = catalog
            .plugins
            .iter()
            .enumerate()
            .filter_map(|(index, installed)| {
                let status = *plugins.on.get(index)?;
                let full = config.plugins_enabled == Some(true) && status == PluginStatus::On;
                let tools_only = !full && official::tools_only(installed, status, config, state);
                if !full && !tools_only {
                    return None;
                }
                let plugin = installed.manifest.as_ref().ok()?;
                let key = installed.approval_key(&plugin.id);
                let grants = state.plugin_grants(key, &plugin.version, &plugin.permissions)?;
                Some((index, installed, plugin, grants, tools_only))
            });
        let source_plugins = (tool_plugins.clone())
            .filter(|(.., tools_only)| !tools_only)
            .map(|(index, installed, plugin, grants, _)| (index, installed, plugin, grants));
        let WindowLanguages {
            lookup: languages,
            definitions,
            indented,
            syntax,
        } = collect_languages(
            source_plugins
                .clone()
                .map(|(index, installed, plugin, _)| (index, installed, plugin)),
            &mut out.files,
            &mut notes,
        );
        let lookup = |id: &str| winc_syntax::by_id(id).or_else(|| languages.get(id).copied());
        let home = std::env::home_dir().and_then(|home| home.to_str().map(str::to_owned));
        for (index, installed, plugin, grants) in source_plugins.clone() {
            let problems = &mut notes[index];
            let source = Arc::<str>::from(plugin.name.as_str());
            out.snippets.add(
                &installed.assets.snippets,
                &plugin.id,
                &source,
                lookup,
                problems,
            );
            let conditions = plugin
                .conditions()
                .flat_map(|when| when.languages.iter().flatten());
            let outputs = (plugin.commands.iter())
                .chain(plugin.picker_commands())
                .filter_map(|command| match &command.output {
                    plugin::CommandOutput::NewDocument { language } => language.as_ref(),
                    _ => None,
                });
            for id in conditions.chain(outputs) {
                let message = t!("settings-plugin-unknown-language", id = id.as_str());
                if lookup(id).is_none() && !problems.contains(&message) {
                    problems.push(message);
                }
            }
            let saved = config.plugins_settings.get(&plugin.id);
            for setting in &plugin.settings {
                if setting.rejected(saved).is_some() {
                    problems.push(t!(
                        "settings-plugin-setting-rejected",
                        key = setting.key.as_str()
                    ));
                }
            }
            let (values, arguments) = setting_values(plugin, saved);
            let bins = plugin_bins(plugin);
            let rememberable: Vec<_> = plugin
                .inputs
                .iter()
                .filter(|input| input.remember)
                .cloned()
                .collect();
            if !rememberable.is_empty() {
                out.input_plugins.push(PluginInputGroup {
                    plugin_id: plugin.id.clone(),
                    name: Arc::clone(&source),
                    inputs: rememberable,
                    settings: values.clone(),
                });
            }
            let from = CommandFrom {
                installed,
                plugin,
                grants,
                source: &source,
                values: &values,
                arguments: &arguments,
                bins: &bins,
            };
            for (row, command) in plugin.commands.iter().enumerate() {
                let id = format!("{}.{}", plugin.id, command.id);
                let mut skip = |reason| {
                    let skipped = (id.clone(), reason);
                    out.skipped_commands.insert((index, row), skipped);
                };
                if !from.covers(command) {
                    problems.push(uncovered("commands", &command.run.command));
                    skip(hidden::Hidden::Permission);
                    continue;
                }
                let indices = out.command_ids.entry(id.clone()).or_default();
                let mut platforms = command.platforms;
                for &index in indices.iter() {
                    let earlier = &out.commands[index];
                    if !earlier.command.when.excludes(&command.when) {
                        platforms = platforms.without(earlier.platforms);
                    }
                }
                // 完整标识以插件标识开头，同一标识的前一个条目只能来自本插件。
                if platforms != command.platforms {
                    problems.push(repeated("commands", &id));
                }
                if platforms.is_empty() {
                    let skipped = (id.clone(), hidden::Hidden::Repeated);
                    out.skipped_commands.insert((index, row), skipped);
                } else {
                    let inputs = used_inputs(plugin, command);
                    indices.push(out.commands.len());
                    interface::add_patterns(&mut out.interface.project_files, &command.when);
                    let save_when = command.run_on_save.as_ref().map(|when| {
                        interface::add_patterns(&mut out.interface.project_files, when);
                        interface::Conditions::of(when, plugin, config)
                    });
                    let mut entry = from.command(command, id, platforms, inputs, save_when, config);
                    entry.row = row;
                    out.commands.push(entry);
                }
            }
            super::pickers::add(&mut out, &from, config, problems);
            if let Some(main) = &plugin.main {
                match code::resolve(installed, plugin, main, (grants, saved), &source) {
                    Ok(code) => {
                        let on = |page: &code::CodePage| {
                            !page.opens.is_empty() && state.file_page_on(&plugin.id, &page.id)
                        };
                        let opens = (code.pages.iter().enumerate())
                            .filter(|(_, page)| on(page))
                            .map(|(row, _)| (plugin.id.clone(), row));
                        out.opens.extend(opens);
                        let room = code::MAX_PAGES.saturating_sub(out.previews.len());
                        out.previews.extend(
                            code.pages
                                .iter()
                                .enumerate()
                                .filter(|(_, p)| p.preview.is_some())
                                .take(room)
                                .map(|(i, _)| (plugin.id.clone(), i)),
                        );
                        if code.formatting.is_some() {
                            out.code_formatters.push(plugin.id.clone());
                        }
                        out.code.insert(plugin.id.clone(), code);
                    }
                    Err(blocked) => {
                        let reason = match blocked {
                            code::Blocked::Permission => {
                                problems.push(uncovered("main", &main.command));
                                hidden::Hidden::Permission
                            }
                            code::Blocked::Platform => hidden::Hidden::Platform(main.platforms),
                        };
                        out.code_blocked.insert(plugin.id.clone(), reason);
                    }
                }
                for (row, binding) in plugin.keybindings.iter().enumerate() {
                    if let Some(target) = code::CodeTarget::of(&binding.target)
                        && out.code_usable(&target)
                    {
                        out.code_keys.push((index, row, target));
                    }
                }
            }
            for theme in &installed.assets.themes {
                if out.themes.iter().any(|entry| entry.id == theme.id) {
                    problems.push(conflict("themes", &theme.id));
                } else {
                    out.themes.push(theme.clone());
                }
            }
            for loc in &installed.assets.localizations {
                if out
                    .localizations
                    .iter()
                    .any(|entry| entry.id.eq_ignore_ascii_case(&loc.id))
                {
                    problems.push(conflict("localizations", &loc.id));
                } else {
                    out.localizations.push(loc.clone());
                }
            }
            let own_types = definitions[index].iter().flat_map(|language| {
                language
                    .extensions
                    .iter()
                    .map(|name| (*language, *name, false))
                    .chain(
                        language
                            .file_names
                            .iter()
                            .map(|name| (*language, *name, true)),
                    )
            });
            let added_types = plugin
                .languages
                .iter()
                .filter_map(|files| {
                    let language = lookup(&files.language);
                    if language.is_none() {
                        problems.push(t!(
                            "settings-plugin-unknown-language",
                            id = files.language.as_str()
                        ));
                    }
                    Some((language?, files))
                })
                .collect::<Vec<_>>();
            let added_types = added_types.into_iter().flat_map(|(language, types)| {
                types
                    .extensions
                    .iter()
                    .map(move |name| (language, name.as_str(), false))
                    .chain(
                        types
                            .file_names
                            .iter()
                            .map(move |name| (language, name.as_str(), true)),
                    )
            });
            let mut listed = std::collections::HashSet::new();
            for (language, name, exact) in own_types.chain(added_types) {
                let again = !listed.insert((name, exact));
                if !out.files.insert(name, exact, language) {
                    let report = if again { repeated } else { conflict };
                    problems.push(report("languages", name));
                }
            }
            out.file_icons
                .add(plugin, &installed.assets.file_icons, problems);
            super::editor_defaults::add(
                &mut out.editor,
                plugin,
                &definitions[index],
                lookup,
                &indented,
                problems,
            );
        }
        let place = ToolPlugins {
            config,
            platform,
            home: home.as_deref(),
        };
        let mut servers = ServerLists::default();
        for (index, installed, plugin, grants, tools_only) in tool_plugins {
            let servers = servers.of(official::provides(installed, state));
            out.add_tools(
                plugin,
                (grants, tools_only),
                &place,
                (lookup, servers),
                &mut notes[index],
            );
        }
        out.servers = Arc::new(servers.finish());
        out.reads_selection = out.commands.iter().any(|command| command.needs_selection);
        out.snippets.finish();
        let (dialogs, dialog_ids) = super::dialogs::collect(
            source_plugins
                .clone()
                .map(|(index, installed, plugin, _)| (index, installed, plugin)),
            &out,
            &mut notes,
        );
        out.dialogs = dialogs;
        out.dialog_ids = dialog_ids;
        let mut patterns = std::mem::take(&mut out.interface.project_files);
        for dialog in &out.dialogs {
            dialog.add_patterns(&mut patterns);
        }
        out.interface = interface::Interface::collect(
            source_plugins
                .clone()
                .map(|(index, installed, plugin, _)| (index, installed, plugin)),
            &out,
            config,
            &mut notes,
            platform,
        );
        out.interface.project_files.extend(patterns);
        out.interface.git_hosts = source_plugins
            .clone()
            .any(|(_, _, plugin, _)| plugin.conditions().any(|when| when.git_hosts.is_some()));
        out.on_save = out
            .commands
            .iter()
            .enumerate()
            .filter_map(|(index, command)| {
                Some(super::save_commands::OnSaveCommand {
                    index,
                    when: command.save_when.clone()?,
                })
            })
            .collect();
        let mut patterns = std::collections::BTreeSet::new();
        out.shortcuts = Shortcuts::collect(
            source_plugins.map(|(index, installed, plugin, _)| (index, installed, plugin)),
            config,
            &out,
            lookup,
            &mut notes,
            &mut patterns,
        );
        out.interface.project_files.extend(patterns);
        (out, notes, syntax)
    }

    fn tool(
        &self,
        task: Task,
        language: &str,
        platform: Option<Platform>,
    ) -> Option<(&String, &str)> {
        match task {
            Task::Format => tool_on(&self.format, language, platform)
                .map(|((command, _), source)| (command, source)),
            Task::Fix => tool_on(&self.fix, language, platform),
        }
    }

    pub(in crate::app) fn lsp_tool(
        &self,
        id: &str,
        path: Option<&Path>,
    ) -> Option<(&Vec<winc_config::LspCommand>, &str)> {
        tool_on(&self.lsp, id, program_platform(path))
    }

    /// 返回插件在系统 `platform` 的主机上提供的调试适配器。
    pub(in crate::app) fn debug_adapters(
        &self,
        platform: Option<Platform>,
    ) -> impl Iterator<Item = &Adapter> {
        self.debug.on(platform)
    }

    /// 插件是否提供语言服务器，不论用于哪种系统。
    pub(in crate::app) fn has_servers(&self) -> bool {
        !self.servers.is_empty() || !self.lsp.is_empty()
    }

    /// 返回插件提供的调试适配器的类型，不论用于哪种系统。
    pub(in crate::app) fn debugger_types(&self) -> std::collections::BTreeSet<&str> {
        self.debug.types()
    }

    /// 插件是否提供调试适配器，不论用于哪种系统。
    pub(in crate::app) fn has_debuggers(&self) -> bool {
        !self.debug.is_empty()
    }
}

impl App {
    pub(in crate::app) fn contributions(&self) -> Option<&Contributions> {
        self.plugins.as_ref().map(|plugins| &plugins.active)
    }

    pub(in crate::app) fn plugin_tool(
        &self,
        task: Task,
        language: &str,
    ) -> Option<(&String, &str)> {
        self.plugin_tool_at(task, language, self.plugin_folder())
    }

    pub(in crate::app) fn plugin_tool_at(
        &self,
        task: Task,
        language: &str,
        path: Option<&Path>,
    ) -> Option<(&String, &str)> {
        self.contributions()?
            .tool(task, language, program_platform(path))
    }

    /// 返回插件为语言 `language` 的修复或格式化工具指定的存放程序的目录，`path` 决定所在的系统。
    pub(in crate::app) fn plugin_bins_at(
        &self,
        task: Task,
        language: &str,
        path: Option<&Path>,
    ) -> Bins {
        self.plugin_tool_place_at(task, language, path)?.0
    }

    /// 返回提供语言 `language` 的修复或格式化工具的插件需要的程序，`path` 决定所在的系统。
    pub(in crate::app) fn plugin_tool_needs_at(
        &self,
        task: Task,
        language: &str,
        path: Option<&Path>,
    ) -> Option<Needs> {
        let required = self.plugin_tool_place_at(task, language, path)?.1;
        Some(needs(&required, program_platform(path)))
    }

    fn plugin_tool_place_at(
        &self,
        task: Task,
        language: &str,
        path: Option<&Path>,
    ) -> Option<(Bins, Requires)> {
        let active = self.contributions()?;
        let platform = program_platform(path);
        match task {
            Task::Format => place_on(&active.format, language, platform),
            Task::Fix => place_on(&active.fix, language, platform),
        }
    }

    /// 返回插件开启了保存时格式化的语言标识。
    ///
    /// 语言的编辑器默认值写了此项时取它，否则用户没有为该语言设置格式化命令时取生效的插件格式化
    /// 命令条目中的值。用户排除的语言不算。
    pub(in crate::app) fn plugin_format_on_save_languages(&self) -> Vec<&'static str> {
        let Some(active) = self.contributions() else {
            return Vec::new();
        };
        let path = self.plugin_folder();
        let tool = |id: &str| {
            let own = self.config.format_commands.contains_key(id);
            self.plugin_format_on_save_at(id, path).filter(|_| !own)
        };
        let ids: std::collections::BTreeSet<&'static str> =
            (active.editor.keys().chain(active.format.keys()))
                .copied()
                .collect();
        let excluded = |id: &str| self.config.format_on_save_exclude.iter().any(|l| l == id);
        (ids.into_iter())
            .filter(|&id| {
                let editor = active.editor.get(id).and_then(|d| d.format_on_save);
                editor.or_else(|| tool(id)) == Some(true) && !excluded(id)
            })
            .collect()
    }

    /// 返回插件为语言 `language` 生效的格式化命令条目中的 `formatOnSave`，`path` 决定所在的系统。
    /// 由代码插件格式化的语言不用格式化命令条目，返回 `None`。
    pub(in crate::app) fn plugin_format_on_save_at(
        &self,
        language: &str,
        path: Option<&Path>,
    ) -> Option<bool> {
        let active = self.contributions()?;
        if self.code_formatter(language).is_some() {
            return None;
        }
        tool_on(&active.format, language, program_platform(path))?
            .0
            .1
    }

    /// 返回插件为语言 `id` 的语言服务器指定的存放程序的目录，`path` 决定所在的系统。
    pub(in crate::app) fn plugin_lsp_bins_at(&self, id: &str, path: Option<&Path>) -> Bins {
        self.plugin_lsp_place_at(id, path)?.0
    }

    /// 返回提供语言 `id` 的语言服务器的插件需要的程序，`path` 决定所在的系统。
    pub(in crate::app) fn plugin_lsp_needs_at(
        &self,
        id: &str,
        path: Option<&Path>,
    ) -> Option<Needs> {
        let required = self.plugin_lsp_place_at(id, path)?.1;
        Some(needs(&required, program_platform(path)))
    }

    fn plugin_lsp_place_at(&self, id: &str, path: Option<&Path>) -> Option<(Bins, Requires)> {
        if self.lsp_commands_for(id).is_some() {
            return None;
        }
        place_on(&self.contributions()?.lsp, id, program_platform(path))
    }

    pub(in crate::app) fn plugin_folder(&self) -> Option<&Path> {
        // 独立的设置窗口没有打开目录，使用打开它的窗口的目录。
        let context = self.settings.lsp_context.as_ref();
        context
            .map(|(_, dir)| dir.as_path())
            .or(self.editor.root())
            .or_else(|| self.editor.active()?.path.as_deref()?.parent())
    }

    /// 返回 `id` 在打开的目录中生效的服务器命令：用户的设置优先，没有时用插件提供的。
    pub(in crate::app) fn effective_lsp_commands(
        &self,
        id: &str,
    ) -> Option<&Vec<winc_config::LspCommand>> {
        self.lsp_commands_at(id, self.plugin_folder())
    }

    /// 同 [`App::effective_lsp_commands`]，插件按 `path` 所在的位置选用。
    pub(in crate::app) fn lsp_commands_at(
        &self,
        id: &str,
        path: Option<&Path>,
    ) -> Option<&Vec<winc_config::LspCommand>> {
        let host = self.workspace_host();
        let host = host.as_ref().map(winc_backend::Target::as_str);
        effective_lsp_commands(&self.config, host, self.contributions(), id, path)
    }

    pub(in crate::app) fn plugin_lsp_at(&self, id: &str, path: Option<&Path>) -> bool {
        self.lsp_commands_for(id).is_none()
            && self
                .contributions()
                .and_then(|active| active.lsp_tool(id, path))
                .is_some()
    }

    pub(in crate::app) fn plugin_commands(&self) -> &[PluginCommand] {
        self.contributions().map_or(&[], |active| &active.commands)
    }

    pub(in crate::app) fn plugin_run_available(
        &self,
        queued: &PluginCommand,
        folder: &Path,
    ) -> bool {
        let Some(active) = self.contributions() else {
            return false;
        };
        active
            .command_ids
            .get(&queued.id)
            .into_iter()
            .flatten()
            .any(|&index| {
                let command = &active.commands[index];
                // 设置值变化后排队的运行仍使用排队时的值，声明或权限变化时取消。
                command.command.terminal
                    && command.plugin_id == queued.plugin_id
                    && command.command == queued.command
                    && command.broad == queued.broad
                    && matches_platform(command.platforms, program_platform(Some(folder)))
            })
            && self.terminal_enabled()
    }

    /// 返回命令面板使用的插件命令。
    pub(crate) fn plugin_command(&self, index: usize) -> Option<&PluginCommand> {
        self.plugin_commands().get(index)
    }

    /// 返回当前窗口可用的插件声明式对话框。
    pub(crate) fn plugin_dialogs(&self) -> &[PluginDialog] {
        self.contributions()
            .map_or(&[], |active| active.dialogs.as_slice())
    }

    /// 返回所有声明了可记住输入的已启用插件。
    pub(crate) fn plugin_input_groups(&self) -> &[PluginInputGroup] {
        self.contributions()
            .map_or(&[], |active| active.input_plugins.as_slice())
    }

    pub(in crate::app) fn apply_plugin_themes(&mut self, base: Arc<Themes>) {
        let Some(plugins) = &mut self.plugins else {
            return self.replace_themes(base);
        };
        let additions = &plugins.active.themes;
        if additions.is_empty() {
            plugins.base_themes = None;
            return self.replace_themes(base);
        }
        plugins.base_themes = Some(Arc::clone(&base));
        let themes = Arc::new(base.with_plugins(additions));
        self.replace_themes(themes);
    }

    pub(super) fn plugin_contributions_changed(&mut self, old: Contributions) {
        let lsp_changed = self.lsp_enabled_with(Some(&old)) != self.lsp_enabled();
        let debug_changed = self.debug_enabled_with(Some(&old)) != self.debug_enabled();
        self.prune_plugin_problems();
        let track_root = self.plugin_tracks_root();
        if old.interface.tracks_root() != track_root
            && let Some(watcher) = &self.disk.watcher
        {
            watcher.track_root_entries(track_root);
        }
        self.invalidate_plugin_interface();
        self.code_contributions_changed(&old);
        self.reset_preview_pages();
        self.sidebar_pages_changed();
        let active = self.contributions();
        winc_config::add_settings_sections(
            active
                .map(|active| active.servers.sections())
                .unwrap_or_default(),
        );
        let file_types = active
            .map(|active| &active.files)
            .filter(|files| !files.is_empty())
            .cloned();
        let themes_changed = active
            .map(|current| current.themes.as_slice())
            .unwrap_or_default()
            != old.themes;
        let icons_changed = active.map_or(old.file_icons != Default::default(), |current| {
            current.file_icons != old.file_icons
        });
        let localizations_changed = active
            .map(|current| current.localizations.as_slice())
            .unwrap_or_default()
            != old.localizations;
        let files_changed = self.editor.set_file_associations(file_types);
        if files_changed {
            self.relayout();
        } else if icons_changed {
            self.request_redraw();
        }
        if themes_changed && self.plugins.is_some() {
            let base = self
                .plugins
                .as_mut()
                .and_then(|plugins| plugins.base_themes.take())
                .unwrap_or_else(|| Arc::clone(&self.appearance.themes));
            self.apply_plugin_themes(base);
        }
        if localizations_changed {
            self.sync_active_locale();
        }
        let servers = self.lsp_servers();
        let changed = old.servers.changed_languages(&servers);
        if !changed.is_empty() {
            self.forget_lsp_checks(&changed);
            self.close_lsp_server_menu();
        }
        let current = self.contributions().map(|current| &current.lsp);
        let mut affected: Vec<&str> = old
            .lsp
            .keys()
            .chain(current.into_iter().flat_map(|map| map.keys()))
            .copied()
            .filter(|id| {
                self.lsp_commands_for(id).is_none()
                    && old.lsp.get(id) != current.and_then(|map| map.get(id))
            })
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        affected.extend((changed.iter()).filter(|id| self.lsp_commands_for(id).is_none()));
        if files_changed || !affected.is_empty() {
            self.plugin_lsp_changed(&affected);
        }
        if lsp_changed || files_changed && self.lsp_enabled() {
            self.lsp_module_changed();
        }
        if debug_changed {
            self.debug_module_changed();
        }
        let snippets_changed = self
            .contributions()
            .map_or(!old.snippets.is_empty(), |current| {
                current.snippets != old.snippets
            });
        if snippets_changed {
            self.dismiss_lsp_completion();
        }
        self.cancel_chord();
        // 插件行的序号随贡献变化，正在修改或标出的插件行不再对应原来的目标。
        let plugin_row =
            |row: Option<winc_keymap::RowId>| matches!(row, Some(winc_keymap::RowId::Plugin(_)));
        if plugin_row(self.settings.key_edit.as_ref().map(|edit| edit.row)) {
            self.cancel_key_edit();
        }
        if plugin_row(self.settings.key_spot) {
            self.settings.key_spot = None;
        }
        if self.overlays.picker.open && self.overlays.picker.snippets() && !self.plugins_enabled() {
            self.close_picker();
        } else if self.overlays.picker.open
            && (self.picker_lists_commands()
                || self.overlays.picker.languages()
                || self.overlays.picker.snippets())
        {
            self.picker_refresh();
        }
        self.refresh_language_defaults();
        self.discard_inactive_plugin_runs();
        self.reconcile_plugin_input();
        if self.settings.open {
            self.refresh_format_rows(true);
            self.refresh_lsp_rows();
            self.refresh_debug_rows();
            self.settings.cache = None;
            self.settings.scroll_base = None;
        }
    }
}

pub(in crate::app) fn effective_lsp_commands<'a>(
    config: &'a Config,
    host: Option<&str>,
    contributions: Option<&'a Contributions>,
    id: &str,
    path: Option<&Path>,
) -> Option<&'a Vec<winc_config::LspCommand>> {
    config.lsp_command(id, host).or_else(|| {
        contributions?
            .lsp_tool(id, path)
            .map(|(commands, _)| commands)
    })
}

/// 单个插件语言包允许加载的最大 `.ftl` 文件数与合计字节数。
const MAX_LOCALIZATION_FILES: usize = 64;
const MAX_LOCALIZATION_BYTES: u64 = 1024 * 1024;

#[allow(clippy::disallowed_methods, reason = "插件目录只位于本机")]
fn read_localization_file(path: &Path, remaining: &mut u64, label: &str) -> Result<String, String> {
    let meta = std::fs::symlink_metadata(path)
        .map_err(|e| format!("contributes.localizations ({label}): {e}"))?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(format!(
            "contributes.localizations ({label}): symlinks and special files are not allowed"
        ));
    }
    if meta.len() > *remaining {
        return Err(format!(
            "contributes.localizations ({label}): localization exceeds size limit"
        ));
    }
    let file = std::fs::File::open(path)
        .map_err(|e| format!("contributes.localizations ({label}): {e}"))?;
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut std::io::Read::take(file, *remaining + 1), &mut bytes)
        .map_err(|e| format!("contributes.localizations ({label}): {e}"))?;
    if bytes.len() as u64 > *remaining {
        return Err(format!(
            "contributes.localizations ({label}): localization exceeds size limit"
        ));
    }
    *remaining -= bytes.len() as u64;
    String::from_utf8(bytes).map_err(|e| format!("contributes.localizations ({label}): {e}"))
}

/// 从插件目录加载一个声明式界面语言包（单个 `.ftl` 文件或包含 `.ftl` 文件的目录）。
#[allow(clippy::disallowed_methods, reason = "插件目录只位于本机")]
pub(super) fn load_plugin_localization(
    folder: &Path,
    loc: &plugin::PluginLocalization,
) -> Result<LoadedLocalization, String> {
    if winc_i18n::Locale::ALL
        .iter()
        .any(|builtin| builtin.tag().eq_ignore_ascii_case(&loc.id))
    {
        return Err(format!(
            "contributes.localizations: built-in language '{}' cannot be overridden",
            loc.id
        ));
    }
    let mut target = folder.to_path_buf();
    for component in loc.path.components() {
        let std::path::Component::Normal(part) = component else {
            return Err(format!(
                "contributes.localizations ({}): invalid path",
                loc.path.display()
            ));
        };
        target.push(part);
        let meta = std::fs::symlink_metadata(&target)
            .map_err(|e| format!("contributes.localizations ({}): {e}", loc.path.display()))?;
        if meta.file_type().is_symlink() {
            return Err(format!(
                "contributes.localizations ({}): symlinks are not allowed",
                loc.path.display()
            ));
        }
    }
    let target_meta = std::fs::symlink_metadata(&target)
        .map_err(|e| format!("contributes.localizations ({}): {e}", loc.path.display()))?;
    let mut remaining = MAX_LOCALIZATION_BYTES;
    let mut sources = Vec::new();
    if target_meta.is_file() {
        let name = target
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| loc.path.display().to_string());
        let label = loc.path.display().to_string();
        let text = read_localization_file(&target, &mut remaining, &label)?;
        sources.push((name, text));
    } else if target_meta.is_dir() {
        let mut files = Vec::new();
        let entries = std::fs::read_dir(&target)
            .map_err(|e| format!("contributes.localizations ({}): {e}", loc.path.display()))?;
        for entry in entries {
            let entry = entry
                .map_err(|e| format!("contributes.localizations ({}): {e}", loc.path.display()))?;
            let path = entry.path();
            if !path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("ftl"))
            {
                continue;
            }
            let meta = std::fs::symlink_metadata(&path)
                .map_err(|e| format!("contributes.localizations ({}): {e}", path.display()))?;
            if meta.file_type().is_symlink() {
                return Err(format!(
                    "contributes.localizations ({}): symlinks are not allowed",
                    path.display()
                ));
            }
            if !meta.is_file() {
                continue;
            }
            if files.len() >= MAX_LOCALIZATION_FILES {
                return Err(format!(
                    "contributes.localizations ({}): too many .ftl files",
                    loc.path.display()
                ));
            }
            files.push(path);
        }
        files.sort();
        for file in files {
            let name = file
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let text = read_localization_file(&file, &mut remaining, &name)?;
            sources.push((name, text));
        }
        if sources.is_empty() {
            return Err(format!(
                "contributes.localizations ({}): no .ftl files found",
                loc.path.display()
            ));
        }
    } else {
        return Err(format!(
            "contributes.localizations ({}): path not found",
            loc.path.display()
        ));
    }
    if let Err(errors) = winc_i18n::validate_external(&loc.id, &sources) {
        return Err(format!(
            "contributes.localizations ({}): {}",
            loc.id,
            errors.join("; ")
        ));
    }
    Ok(LoadedLocalization {
        id: loc.id.clone(),
        name: loc.name.clone(),
        sources,
    })
}

mod debuggers;
mod tools;
pub(super) use tools::plugin_bins;
use tools::*;

#[cfg(test)]
mod tests;
