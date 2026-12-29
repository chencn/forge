//! 读取和校验声明式插件清单。

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::{Json, compare_versions};

use issue::{
    Declared, Expected, Found, Issue, Reason, Report, optional_bool, optional_string, strings,
    text_field, unknown_keys,
};
use scope::{Scope, ToolKind};
use variables::plugin_files;

mod arguments;
pub mod authoring;
mod categories;
mod command;
mod constraints;
mod debugger;
mod dialogs;
mod discover;
mod file_icons;
mod git;
mod icons;
mod inputs;
mod interface;
pub(crate) mod issue;
pub mod keys;
mod languages;
mod locales;
mod main;
mod permissions;
mod pickers;
mod platforms;
mod problem_pattern;
mod requires;
mod scope;
mod server;
mod settings;
mod snippets;
mod variables;
mod when;

pub use arguments::{Flag, MAX_FLAG_ITEMS};
pub use categories::Category;
pub use command::{Command, CommandOutput, CommandSave, CommandStdin, MAX_CONFIRM_CHARS};
pub use constraints::{Constraints, TextPattern, Violation, check_global_path};
pub use debugger::{Debugger, Interpreter};
pub use dialogs::{
    Dialog, DialogButtonRow, DialogField, DialogFooter, DialogFooterButton, MAX_DIALOG_FIELDS,
    MAX_DIALOG_FOOTER_RIGHT, MAX_DIALOGS,
};
pub use discover::{
    Browse, Discover, MAX_CHOICE_CHARS, MAX_DISCOVER_PATTERNS, MAX_DISCOVERED, SystemList,
    SystemText, glob_matches, parse_discovered_line,
};
pub use file_icons::{FileIcon, MAX_FILE_ICON_NAMES};
pub use git::{PluginGitUrlError, valid_git_url, validate_git_url};
pub use icons::BUILTIN_ICONS;
pub use inputs::{
    Input, InputType, MAX_DEFAULT_CANDIDATES, MAX_INPUTS, has_extension, matches_extension,
};
pub use interface::{Button, ButtonIcon, ButtonLocation, Menu, MenuLocation, MenuPosition};
pub use languages::{EditorDefaults, PluginLanguage};
pub use locales::{
    LocaleTable, LocaleTables, MAX_LOCALE_BYTES, MAX_LOCALE_FILES, fallback_tags, locale_reference,
    locale_tag_from_file_name, parse_locale_table, parse_locale_tag,
};
pub use main::{
    Arch, Binary, BinaryEntry, CompletionSpec, FormattingSpec, MAX_COMPLETION_TRIGGERS,
    MAX_DOCUMENT_LANGUAGES, MAX_PAGE_OPENS, MAX_PAGES, MainEntry, MainProcess, Page, Preview,
};
pub use permissions::{
    Permission, changes_program_lookup, changes_tool_setup, permits, permits_direct, permits_tool,
    plain_program, windows_program,
};
pub use pickers::{MAX_PICKER_PROVIDERS, MAX_TRIGGER_CHARS, PickerProvider};
pub use platforms::{Platform, Platforms};
pub use problem_pattern::{ProblemMatch, ProblemPattern};
pub use requires::{
    MAX_REQUIREMENT_MESSAGE_CHARS, MAX_REQUIREMENTS, Requirement, Wanted, merged, setting_program,
};
pub use server::{
    Companion, Loads, NpmPackage, PROJECT_PYTHON, Peer, RootMarkers, RootPick, SERVER_PACKAGE,
    Server, ServerInstall, Servers, fill, server_name,
};
pub(crate) use settings::valid_key;
pub use settings::{Setting, SettingType, expand_home, setting_text};
pub use snippets::{
    Keybinding, KeybindingTarget, SnippetEdit, SnippetFile, SnippetOverride, SnippetSpec,
    add_snippet, parse_snippet_overrides, parse_snippets,
};
pub use variables::{
    ContextVariable, Reference, ShellSpot, references, shell_forbidden, shell_spots, shell_words,
    substitute, tool_command, whole_reference, written,
};
pub use when::{MAX_PROJECT_FILE_SEGMENTS, When, git_host_setting, segment_matches};

/// 插件清单及其中可以使用的贡献。
#[derive(Debug, Clone)]
pub struct Plugin {
    /// 插件标识。
    pub id: String,
    /// 显示名称。
    pub name: String,
    /// 插件版本。
    pub version: String,
    /// 支持的 Winc 版本范围。
    pub winc: String,
    /// 插件说明。
    pub description: String,
    /// 作者声明的分类，按界面显示的顺序排列且不重复，未声明时为空。
    pub categories: Vec<Category>,
    /// 声明的权限。
    pub permissions: Vec<Permission>,
    /// 当前 Winc 版本是否满足要求。
    pub compatible: bool,
    /// 需要匹配的默认运行平台。
    pub platforms: Platforms,
    /// 插件的命令、格式化、修复和语言服务器运行前须能找到的程序。
    pub requires: Vec<Requirement>,
    /// 相对于插件目录的主题文件。
    pub themes: Vec<PathBuf>,
    /// 插件提供的界面语言包声明。
    pub localizations: Vec<PluginLocalization>,
    /// 语言新增的文件类型。
    pub languages: Vec<FileTypes>,
    /// 新增语言的声明。
    pub definitions: Vec<PluginLanguage>,
    /// 文件图标。
    pub file_icons: Vec<FileIcon>,
    /// 相对于插件目录的共用语法片段文件。
    pub grammar_fragments: Vec<PathBuf>,
    /// 插件声明的设置。
    pub settings: Vec<Setting>,
    /// 插件声明的运行时输入。
    pub inputs: Vec<Input>,
    /// 语言服务器命令。
    pub language_servers: Vec<Tool>,
    /// 调试适配器的命令。
    pub debuggers: Vec<Tool>,
    /// 格式化命令。
    pub formatters: Vec<Tool>,
    /// 修复命令。
    pub fixers: Vec<Tool>,
    /// 代码片段文件。
    pub snippets: Vec<SnippetFile>,
    /// 快捷键声明。
    pub keybindings: Vec<Keybinding>,
    /// 右键菜单项。
    pub menus: Vec<Menu>,
    /// 栏上的按钮。
    pub buttons: Vec<Button>,
    /// 可运行的命令。
    pub commands: Vec<Command>,
    /// 插件声明的模态对话框。
    pub dialogs: Vec<Dialog>,
    /// 代码插件的主进程，未声明或无效时为 `None`。
    pub main: Option<MainProcess>,
    /// 由主进程绘制的页面，没有有效的 `main` 时为空。
    pub pages: Vec<Page>,
    /// 快速打开面板的来源。
    pub pickers: Vec<PickerProvider>,
    /// 被忽略的清单项及其原因。
    pub problems: Vec<String>,
}

/// 插件提供的界面语言包声明（`contributes.localizations`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginLocalization {
    /// 规范化后的 BCP 47 语言标签（如 `pt-BR`、`ja`）。
    pub id: String,
    /// 以该语言自身书写的显示名称（如 `Português (Brasil)`）。
    pub name: String,
    /// 相对于插件目录的 `.ftl` 文件或包含 `.ftl` 文件的目录路径。
    pub path: PathBuf,
}

impl PluginLocalization {
    fn parse(item: &Json, notes: &mut Vec<Issue>) -> Result<Self, Issue> {
        if item.as_object().is_none() {
            return Err(Reason::Type(Expected::Object).into());
        }
        notes.extend(unknown_keys(item, keys::LOCALIZATION_FIELDS));
        let raw_id = text_field(item, "id")?;
        let Some(id) = winc_i18n::Locale::normalize_tag(&raw_id) else {
            return Err(Issue::from(Reason::BadLanguage(raw_id)).at("id"));
        };
        let name = text_field(item, "name")?;
        let path = plugin_path(issue::required(item, "path")?).map_err(|issue| issue.at("path"))?;
        Ok(Self { id, name, path })
    }
}

/// 一种语言可识别的扩展名和文件名。
#[derive(Debug, Clone)]
pub struct FileTypes {
    /// 语言标识。
    pub language: String,
    /// 无点号的扩展名。
    pub extensions: Vec<String>,
    /// 完整文件名。
    pub file_names: Vec<String>,
    /// 条目为该语言给出的编辑器默认值。
    pub editor: EditorDefaults,
}

/// 一种语言使用的工具命令。
#[derive(Debug, Clone)]
pub struct Tool {
    /// 语言标识。
    pub language: String,
    /// 工具命令行。
    pub command: String,
    /// 此服务器进程的环境变量。
    pub env: Vec<(String, String)>,
    /// 工具可运行的系统。
    pub platforms: Platforms,
    /// 格式化命令条目要求该语言保存时是否先格式化（`formatOnSave`），其他条目为 `None`。
    pub format_on_save: Option<bool>,
    /// 先于 `PATH` 查找程序的项目目录，相对于文件所在目录及其各级上级目录。未声明时格式化与
    /// 修复命令使用默认的目录，语言服务器不在项目中查找。
    pub local_bin: Option<Vec<String>>,
    /// 使用该工具的条件，只含 `settings`。
    pub when: When,
    /// 语言服务器的其余声明，其他条目为 `None`。
    pub server: Option<Arc<Server>>,
    /// 调试适配器的其余声明，其他条目为 `None`。
    pub debugger: Option<Arc<Debugger>>,
}

impl Plugin {
    /// 解析 JSONC 清单，按 `winc_version` 判断兼容性。逐项报告无效贡献。
    ///
    /// # Errors
    ///
    /// 清单不是有效的 JSONC 对象，或标识、名称、版本范围、权限等公共字段不合法时返回原因。
    pub fn parse(text: &str, winc_version: &str) -> Result<Self, String> {
        Self::parse_located(text, winc_version)
            .map(|(plugin, _)| plugin)
            .map_err(|found| found.message)
    }

    /// 解析清单，同时返回带有每个问题在清单中位置的记录。
    ///
    /// # Errors
    ///
    /// 清单整体无效时返回该问题。
    pub(crate) fn parse_located(text: &str, winc_version: &str) -> Result<(Self, Report), Found> {
        let root = match Json::parse_jsonc_detailed(text) {
            Ok((root, _)) => root,
            Err(error) => {
                let reason = Reason::Syntax(error.kind.text().to_owned(), error.line, error.column);
                return Err(Found::at_offset(reason, error.offset));
            }
        };
        let mut report = Report::default();
        let mut plugin = Self::from_json(&root, winc_version, &mut report)?;
        for (steps, offset) in authoring::duplicate_keys(text) {
            report.path(&root, steps, true, Reason::DuplicateKey, false);
            if let Some(found) = report.found.last_mut() {
                found.spot.offset = Some(offset);
            }
        }
        // 插件页面没有清单中的位置：条目的问题以条目开头，其余问题前加上清单的文件名。
        plugin.problems = report
            .found
            .iter()
            .map(|found| match found.spot.steps.as_slice() {
                [
                    issue::Step::Key(top),
                    issue::Step::Key(_),
                    issue::Step::Index(_),
                    ..,
                ] if top == "contributes" => found.message.clone(),
                [issue::Step::Key(top), issue::Step::Index(_), ..] if top == "requires" => {
                    found.message.clone()
                }
                _ => winc_i18n::t!(
                    "config-plugin-in-file",
                    file = authoring::MANIFEST_FILE,
                    reason = found.message.as_str()
                ),
            })
            .collect();
        Ok((plugin, report))
    }

    /// 按 `winc_version` 解析已读成 JSON 的清单，把问题记入 `report`。错误与
    /// [`Plugin::parse`] 相同。
    fn from_json(root: &Json, winc_version: &str, report: &mut Report) -> Result<Self, Found> {
        let fatal = Found::top;
        if root.as_object().is_none() {
            return Err(fatal(Reason::RootNotObject.into()));
        }
        // 先校验最小标识与 `winc` 兼容范围：面向新版 Winc 的清单即使包含新版字段或权限，
        // 也应判定为不兼容而非损坏。
        let id = text_field(root, "id").map_err(fatal)?;
        if !valid_id(&id) {
            return Err(fatal(Issue::from(Reason::BadPluginId(id)).at("id")));
        }
        let name = text_field(root, "name").map_err(fatal)?;
        let version = text_field(root, "version").map_err(fatal)?;
        if !valid_version(&version) {
            return Err(fatal(
                Issue::from(Reason::BadVersion(version)).at("version"),
            ));
        }
        let winc = text_field(root, "winc").map_err(fatal)?;
        let Some(compatible) = in_range(winc_version, &winc) else {
            return Err(fatal(Issue::from(Reason::BadRange(winc)).at("winc")));
        };
        if !compatible {
            let description = root
                .get("description")
                .and_then(Json::as_str)
                .map(str::to_owned)
                .unwrap_or_default();
            return Ok(Self {
                id,
                name,
                version,
                winc,
                description,
                categories: Vec::new(),
                permissions: Vec::new(),
                compatible: false,
                platforms: Platforms::ALL,
                requires: Vec::new(),
                themes: Vec::new(),
                localizations: Vec::new(),
                languages: Vec::new(),
                definitions: Vec::new(),
                file_icons: Vec::new(),
                grammar_fragments: Vec::new(),
                settings: Vec::new(),
                inputs: Vec::new(),
                language_servers: Vec::new(),
                debuggers: Vec::new(),
                formatters: Vec::new(),
                fixers: Vec::new(),
                snippets: Vec::new(),
                keybindings: Vec::new(),
                commands: Vec::new(),
                menus: Vec::new(),
                buttons: Vec::new(),
                dialogs: Vec::new(),
                main: None,
                pages: Vec::new(),
                pickers: Vec::new(),
                problems: Vec::new(),
            });
        }
        for issue in unknown_keys(root, keys::ROOT_FIELDS) {
            report.top(issue, false);
        }
        if let Some(version) = root.get("manifestVersion")
            && version.as_number() != Some(1.0)
        {
            return Err(fatal(
                Issue::from(Reason::NotOneOf(version.compact(), &["1"])).at("manifestVersion"),
            ));
        }
        let kind = issue::optional_choice(root, "type", &["declarative", "code"]).map_err(fatal)?;
        let main_field = root.get("main");
        match kind {
            Some("declarative") if main_field.is_some() => {
                return Err(fatal(
                    Issue::from(Reason::NotForType("declarative".to_owned())).at("main"),
                ));
            }
            Some("code") if !main_field.is_some_and(|v| !matches!(v, Json::Null)) => {
                return Err(fatal(Issue::from(Reason::Requires("main")).at("type")));
            }
            _ => {}
        }
        issue::optional_text(root, "license").map_err(fatal)?;
        let platforms = Platforms::read(root, Platforms::ALL).map_err(fatal)?;
        let description = optional_string(root, "description").map_err(fatal)?;
        let mut permissions = Vec::new();
        if let Some(value) = root.get("permissions") {
            let items = value.as_array().ok_or_else(|| {
                fatal(Issue::from(Reason::Type(Expected::Array)).at("permissions"))
            })?;
            for (index, item) in items.iter().enumerate() {
                let permission = Permission::parse(item)
                    .map_err(|issue| fatal(issue.index(index).at("permissions")))?;
                permissions.push(permission);
            }
        }
        permissions.sort_unstable();
        permissions.dedup();
        let mut plugin = Self {
            id,
            name,
            version,
            winc,
            description,
            categories: categories::read(root, report),
            permissions,
            compatible,
            platforms,
            requires: Vec::new(),
            themes: Vec::new(),
            localizations: Vec::new(),
            languages: Vec::new(),
            definitions: Vec::new(),
            file_icons: Vec::new(),
            grammar_fragments: Vec::new(),
            settings: Vec::new(),
            inputs: Vec::new(),
            language_servers: Vec::new(),
            debuggers: Vec::new(),
            formatters: Vec::new(),
            fixers: Vec::new(),
            snippets: Vec::new(),
            keybindings: Vec::new(),
            commands: Vec::new(),
            menus: Vec::new(),
            buttons: Vec::new(),
            dialogs: Vec::new(),
            main: None,
            pages: Vec::new(),
            pickers: Vec::new(),
            problems: Vec::new(),
        };
        plugin.main = match main::read(root, &plugin, report) {
            Ok(Some(main)) => Some(main),
            Ok(None) if kind == Some("code") => {
                return Err(fatal(Issue::from(Reason::Requires("main")).at("type")));
            }
            Ok(None) => None,
            Err(issue) if kind == Some("code") => return Err(fatal(issue)),
            Err(issue) => {
                report.top(issue, true);
                None
            }
        };
        let named = problem_pattern::parse_named(root.get("problemPatterns"), report);
        if let Some(contributes) = root.get("contributes") {
            if contributes.as_object().is_some() {
                plugin.contributions(contributes, &named, report);
            } else {
                let issue = Issue::from(Reason::Type(Expected::Object)).at("contributes");
                report.top(issue, true);
            }
        }
        // 引用的设置在 `contributes` 中声明，因此最后读取。
        if let Some(value) = root.get("requires") {
            let settings = &plugin.settings;
            plugin.requires = requires::parse_each(value, settings, |mut issue| {
                let item = match issue.at.first() {
                    Some(&issue::Step::Index(index)) => value
                        .as_array()
                        .and_then(|items| Some((index, items.get(index)?))),
                    _ => None,
                };
                match item {
                    Some((index, item)) => {
                        issue.at.remove(0);
                        report.top_entry("requires", index, item, issue, true);
                    }
                    None => report.top(issue.at("requires"), true),
                }
            });
        }
        if let Some(main) = &plugin.main {
            plugin
                .permissions
                .push(main.activation_permission(&plugin.pages));
        }
        Ok(plugin)
    }

    /// 解析 `contributes` 中的各项。`named` 是清单顶层命名的问题模式。
    fn contributions(
        &mut self,
        contributes: &Json,
        named: &problem_pattern::Named,
        report: &mut Report,
    ) {
        for issue in unknown_keys(contributes, keys::CONTRIBUTION_FIELDS) {
            report.top(issue.at("contributes"), false);
        }
        let path = |item: &Json, _: &mut Vec<Issue>| plugin_path(item);
        self.themes = items(contributes, "themes", report, path);
        self.localizations = items(
            contributes,
            "localizations",
            report,
            PluginLocalization::parse,
        );
        self.grammar_fragments = items(contributes, "grammarFragments", report, path);
        for entry in items(contributes, "languages", report, languages::parse) {
            match entry {
                languages::Entry::Files(files) => self.languages.push(files),
                languages::Entry::Definition(definition) => self.definitions.push(*definition),
            }
        }
        let mut taken = file_icons::Taken::default();
        self.file_icons = items(contributes, "fileIcons", report, |item, notes| {
            FileIcon::parse(item, &mut taken, notes)
        });
        let mut setting_keys = std::collections::BTreeSet::new();
        self.settings = items(contributes, "settings", report, |item, notes| {
            let setting = Setting::parse(item, notes)?;
            if !setting_keys.insert(setting.key.clone()) {
                return Err(Issue::from(Reason::KeyTaken(setting.key)).at("key"));
            }
            Ok(setting)
        });
        let mut settings = std::mem::take(&mut self.settings);
        let base = Scope {
            platforms: self.platforms,
            permissions: &self.permissions,
            settings: &[],
            inputs: &[],
            problem_patterns: named,
            picker: false,
        };
        discover_commands(
            (contributes, "settings", report),
            &mut settings,
            |setting| (setting.key.clone(), &mut setting.discover),
            |discover, settings, notes| {
                discover::parse_commands(discover, &Scope { settings, ..base }, notes)
            },
        );
        setting_conditions(contributes, report, &mut settings);
        let mut input_keys = std::collections::BTreeSet::new();
        let mut count = 0;
        self.inputs = items(contributes, "inputs", report, |item, notes| {
            count += 1;
            if count > MAX_INPUTS {
                return Err(Reason::Limit(MAX_INPUTS).into());
            }
            let input = Input::parse(item, &settings, notes)?;
            if setting_keys.contains(&input.key) || !input_keys.insert(input.key.clone()) {
                return Err(Issue::from(Reason::KeyTaken(input.key)).at("key"));
            }
            Ok(input)
        });
        let mut inputs = std::mem::take(&mut self.inputs);
        discover_commands(
            (contributes, "inputs", report),
            &mut inputs,
            |input| (input.key.clone(), &mut input.discover),
            |discover, inputs, notes| {
                let scope = Scope {
                    settings: &settings,
                    inputs,
                    ..base
                };
                discover::parse_commands(discover, &scope, notes)
            },
        );
        self.inputs = inputs;
        self.settings = settings;
        let scope = Scope {
            platforms: self.platforms,
            permissions: &self.permissions,
            settings: &self.settings,
            inputs: &self.inputs,
            problem_patterns: named,
            picker: false,
        };
        let tool = |kind, fields| {
            move |item: &Json, notes: &mut Vec<Issue>| tool(item, &scope, kind, fields, notes)
        };
        let language_servers = items(contributes, "languageServers", report, |item, notes| {
            server::parse(item, &scope, notes)
        })
        .into_iter()
        .flatten()
        .collect();
        let debuggers = items(contributes, "debuggers", report, |item, notes| {
            debugger::parse(item, &scope, notes)
        })
        .into_iter()
        .flatten()
        .collect();
        let formatters = items(
            contributes,
            "formatters",
            report,
            tool(ToolKind::Formatter, keys::FORMATTER_FIELDS),
        );
        let fixers = items(
            contributes,
            "fixers",
            report,
            tool(ToolKind::Formatter, keys::TOOL_FIELDS),
        );
        let snippets = items(contributes, "snippets", report, SnippetFile::parse);
        let commands = items(contributes, "commands", report, |item, notes| {
            Command::parse(item, &scope, notes)
        })
        .into_iter()
        .flatten()
        .collect();
        // 运行命令或打开对话框的条目在命令与对话框之后读取，以便识别指向无效条目的目标。
        let dialogs = dialogs::parse_all(contributes, (&scope, &self.id), report);
        let pages = main::parse_pages(contributes, self.main.is_some(), report);
        let pickers = pickers::parse_all(contributes, &scope, report);
        let invalid = report.invalid_names();
        let plugin = self.id.as_str();
        let own = main::Own {
            plugin,
            main: self.main.is_some(),
            pages: &pages,
            pickers: &pickers,
        };
        let keybindings = items(contributes, "keybindings", report, |item, notes| {
            let binding = Keybinding::parse(item, &scope, notes)?;
            item_target(item, plugin, &invalid)?;
            own.check(&binding.target)?;
            Ok(binding)
        });
        let mut entry = 0..;
        let menus = items(contributes, "menus", report, |item, notes| {
            let at = entry.next().unwrap_or_default();
            let menu = Menu::parse(item, &scope, notes)?;
            item_target(item, plugin, &invalid)?;
            own.check(&menu.target)?;
            Ok(Menu { entry: at, ..menu })
        });
        let mut entry = 0..;
        let buttons = items(contributes, "buttons", report, |item, notes| {
            let at = entry.next().unwrap_or_default();
            let button = Button::parse(item, &scope, notes)?;
            item_target(item, plugin, &invalid)?;
            own.check(&button.target)?;
            Ok(Button {
                entry: at,
                ..button
            })
        });
        self.language_servers = language_servers;
        self.debuggers = debuggers;
        self.formatters = formatters;
        self.fixers = fixers;
        self.snippets = snippets;
        self.keybindings = keybindings;
        self.commands = commands;
        self.menus = menus;
        self.buttons = buttons;
        self.dialogs = dialogs;
        self.pages = pages;
        self.pickers = pickers;
        self.qualify_local_commands();
    }

    /// 把快捷键、菜单、按钮和对话框按钮中与本插件命令同名的目标改为完整的命令标识。
    ///
    /// 命令标识不含点号，因此同名的目标也不含点号。本插件的命令优先于同名的内置命令。
    fn qualify_local_commands(&mut self) {
        let (plugin, commands) = (&self.id, &self.commands);
        let qualify = |target: &mut String| {
            if commands.iter().any(|command| command.id == *target) {
                *target = format!("{plugin}.{target}");
            }
        };
        let keys = self
            .keybindings
            .iter_mut()
            .map(|binding| &mut binding.target);
        let menus = self.menus.iter_mut().map(|menu| &mut menu.target);
        let buttons = self.buttons.iter_mut().map(|button| &mut button.target);
        for target in keys.chain(menus).chain(buttons) {
            if let KeybindingTarget::Command(id) = target {
                qualify(id);
            }
        }
        for dialog in &mut self.dialogs {
            let rows = dialog.fields.iter_mut().filter_map(|field| match field {
                DialogField::Button(row) => Some(&mut row.command),
                _ => None,
            });
            let footer = (dialog.footer.left.iter_mut())
                .chain(&mut dialog.footer.right)
                .filter_map(|button| match button {
                    DialogFooterButton::Command { command, .. } => Some(command),
                    DialogFooterButton::Apply { .. } => None,
                });
            rows.chain(footer).for_each(qualify);
        }
    }

    /// 返回快捷键、菜单、按钮、命令、保存时运行与对话框行的全部显示条件。
    pub fn conditions(&self) -> impl Iterator<Item = &When> {
        let keys = self.keybindings.iter().map(|binding| &binding.when);
        let menus = self.menus.iter().map(|menu| &menu.when);
        let buttons = self.buttons.iter().map(|button| &button.when);
        let commands = self
            .commands
            .iter()
            .flat_map(|command| std::iter::once(&command.when).chain(command.run_on_save.as_ref()));
        let rows =
            (self.dialogs.iter()).flat_map(|dialog| dialog.fields.iter().map(DialogField::when));
        keys.chain(menus).chain(buttons).chain(commands).chain(rows)
    }

    /// 返回主进程的相对入口和各命令、进程权限以 `${plugin:dir}/` 引用的插件内路径。
    /// 路径相对于插件目录，按路径排序且不重复。
    ///
    /// 路径含有其他变量、不是有效的相对路径或某一段以 `.` 开头时不返回。路径可能是文件，也可能是
    /// 目录。
    pub fn command_files(&self) -> Vec<PathBuf> {
        self.command_files_with(|_, _| {})
    }

    /// 返回快速打开面板各来源列出候选项的命令和选中后运行的命令。
    pub fn picker_commands(&self) -> impl Iterator<Item = &Command> {
        (self.pickers.iter()).flat_map(|picker| picker.commands.iter().chain(&picker.accept))
    }

    /// 同 `Self::command_files`，并传出入口路径和类型，供调用方核对目录入口和未打包的候选文件。
    pub fn command_files_with(&self, mut entry: impl FnMut(&str, MainEntry)) -> Vec<PathBuf> {
        let discovered = (self
            .settings
            .iter()
            .filter_map(|setting| setting.discover.as_ref()))
        .chain(
            self.inputs
                .iter()
                .filter_map(|input| input.discover.as_ref()),
        )
        .flat_map(|discover| &discover.commands);
        let mut files = BTreeSet::new();
        let mut collect = |line: &str, shell| {
            files.extend(plugin_files(line, shell).into_iter().map(PathBuf::from));
        };
        let picked = self.picker_commands();
        for command in self.commands.iter().chain(discovered).chain(picked) {
            collect(&command.run.command, command.shell);
            for arg in &command.run.args {
                collect(arg, false);
            }
        }
        for permission in &self.permissions {
            if let Permission::Invocation { command, args } = permission {
                for word in std::iter::once(command).chain(args) {
                    collect(word, false);
                }
            }
        }
        if let Some(main) = &self.main {
            let lines = main.commands.iter().map(|(_, line)| line);
            for line in lines.chain(main.commands.is_empty().then_some(&main.command)) {
                files.extend(
                    main::command_files(line, &mut entry)
                        .into_iter()
                        .map(PathBuf::from),
                );
            }
        }
        files.into_iter().collect()
    }

    /// 按界面语言 `locale` 和翻译表集合解析清单中的全部可本地化字段。
    ///
    /// 找不到的引用键保留原文字，并按每个缺失键向问题列表报告一次。
    pub fn apply_locales(&mut self, locales: &LocaleTables, locale: winc_i18n::Locale) {
        locales::apply(self, locales, locale);
    }
}

/// 返回清单文字顶层 `version` 字段中的有效版本，清单无效或没有有效版本时为 `None`。
///
/// 只读取这一个字段，不校验清单的其余部分。
pub fn manifest_version(text: &str) -> Option<String> {
    let (root, _) = Json::parse_jsonc_detailed(text).ok()?;
    let version = root.get("version")?.as_str()?;
    valid_version(version).then(|| version.to_owned())
}

/// 校验插件标识：小写字母、数字、`.`、`-` 与 `_`，不以点号结尾，也不是 Windows 保留名。
///
/// 插件标识也是安装目录的名称，因此须符合相对路径的规则。
pub fn valid_id(id: &str) -> bool {
    valid_language_id(id) && relative_path(id).is_some()
}

/// 校验命令与对话框的标识：非空，只含小写字母、数字、`-` 与 `_`。
///
/// 完整标识由插件标识、点号和该标识组成，不含点号保证完整标识只有一种拆分方式。
pub fn valid_local_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_".contains(&b))
}

/// 校验语言标识：非空，只含小写字母、数字、`.`、`-` 与 `_`，不以点号结尾。
pub(crate) fn valid_language_id(id: &str) -> bool {
    !id.is_empty()
        && !id.ends_with('.')
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b".-_".contains(&b))
}

/// 读取命令或对话框的标识，含有点号时给出专门的原因。
fn local_id(item: &Json) -> Result<String, Issue> {
    let id = text_field(item, "id")?;
    check_local_id(id, "id")
}

/// 检查 `id` 是有效的命令标识，问题位于 `key`。
fn check_local_id(id: String, key: &'static str) -> Result<String, Issue> {
    if valid_local_id(&id) {
        Ok(id)
    } else if valid_language_id(&id) {
        Err(Issue::from(Reason::DottedId(id)).at(key))
    } else {
        Err(Issue::from(Reason::BadId(id)).at(key))
    }
}

/// 读取语言标识字段。
fn language_field(item: &Json, key: &'static str) -> Result<String, Issue> {
    let id = text_field(item, key)?;
    if valid_language_id(&id) {
        Ok(id)
    } else {
        Err(Issue::from(Reason::BadLanguage(id)).at(key))
    }
}

/// 读取插件目录中的相对路径。
fn plugin_path(value: &Json) -> Result<PathBuf, Issue> {
    let text = issue::string(value)?;
    relative_path(&text)
        .map(Path::to_path_buf)
        .ok_or_else(|| Reason::BadPath(text).into())
}

/// 校验可在各平台使用的相对路径。
pub fn relative_path(text: &str) -> Option<&Path> {
    let valid = text.split('/').all(|part| {
        let stem = part
            .split('.')
            .next()
            .unwrap_or_default()
            .to_ascii_uppercase();
        !part.is_empty()
            && !part.ends_with(['.', ' '])
            && !part
                .chars()
                .any(|c| c.is_control() || r#"\:<>"|?*"#.contains(c))
            && !matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            && !["COM", "LPT"].iter().any(|prefix| {
                stem.strip_prefix(prefix).is_some_and(|suffix| {
                    matches!(
                        suffix,
                        "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                    )
                })
            })
    });
    valid.then(|| Path::new(text))
}

/// 校验插件版本：语义化版本 `主.次.修订`，可带预发布与构建标识。
pub fn valid_version(version: &str) -> bool {
    let identifier = |part: &str| {
        !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    };
    let number = |part: &str| {
        !part.is_empty()
            && (part.len() == 1 || !part.starts_with('0'))
            && part.bytes().all(|b| b.is_ascii_digit())
            && part.parse::<u64>().is_ok()
    };
    let (value, build) = version
        .split_once('+')
        .map_or((version, None), |(a, b)| (a, Some(b)));
    let (core, pre) = value
        .split_once('-')
        .map_or((value, None), |(a, b)| (a, Some(b)));
    core.split('.').count() == 3
        && core.split('.').all(number)
        && build.is_none_or(|build| build.split('.').all(identifier))
        && pre.is_none_or(|pre| {
            pre.split('.').all(|part| {
                identifier(part)
                    && (!part.bytes().all(|b| b.is_ascii_digit())
                        || part.len() == 1
                        || !part.starts_with('0'))
            })
        })
}

fn in_range(version: &str, range: &str) -> Option<bool> {
    use std::cmp::Ordering::{Equal, Greater, Less};
    let mut compatible = true;
    for part in range.split(',') {
        let part = part.trim();
        let (op, bound) = [">=", "<=", ">", "<", "="]
            .into_iter()
            .find_map(|op| part.strip_prefix(op).map(|bound| (op, bound.trim())))
            .unwrap_or(("=", part));
        if !valid_version(bound) {
            return None;
        }
        let order = compare_versions(version, bound);
        compatible &= match op {
            ">=" => order != Less,
            "<=" => order != Greater,
            ">" => order == Greater,
            "<" => order == Less,
            _ => order == Equal,
        };
    }
    Some(compatible)
}

/// 逐项解析 `contributes.<field>`，把无效条目与警告记入 `report`。
fn items<T>(
    contributes: &Json,
    field: &'static str,
    report: &mut Report,
    mut parse: impl FnMut(&Json, &mut Vec<Issue>) -> Result<T, Issue>,
) -> Vec<T> {
    let Some(value) = contributes.get(field) else {
        return Vec::new();
    };
    let Some(entries) = value.as_array() else {
        let issue = Issue::from(Reason::Type(Expected::Array)).at(field);
        report.top(issue.at("contributes"), true);
        return Vec::new();
    };
    let mut out = Vec::with_capacity(entries.len());
    for (index, item) in entries.iter().enumerate() {
        let mut notes = Vec::new();
        let parsed = parse(item, &mut notes);
        for note in notes {
            report.entry(field, index, item, note, false);
        }
        report.declare(field, index, item, parsed.is_ok());
        match parsed {
            Ok(value) => out.push(value),
            Err(issue) => report.entry(field, index, item, issue, true),
        }
    }
    out
}

/// 目标 `target` 是插件 `plugin` 中因无效而去掉的命令或对话框时，返回指向该条目的原因。
///
/// `invalid` 来自 [`Report::invalid_names`]。不带点号的命令目标按本插件的命令查找，与本插件
/// 命令优先于同名内置命令一致。
pub(crate) fn invalid_target(
    target: &str,
    plugin: &str,
    invalid: &[(Declared, String, String)],
) -> Option<Reason> {
    let local = |id: &str| Some(id.strip_prefix(plugin)?.strip_prefix('.')?.to_owned());
    let (kind, id) = if let Some(id) = target.strip_prefix("dialog:") {
        (Declared::Dialog, local(id)?)
    } else if let Some(id) = target.strip_prefix("page:") {
        (Declared::Page, local(id)?)
    } else if let Some(id) = target.strip_prefix("picker:") {
        (Declared::Picker, local(id)?)
    } else if target.starts_with("snippet:") || target.starts_with("main:") {
        return None;
    } else {
        (
            Declared::Command,
            local(target).unwrap_or_else(|| target.to_owned()),
        )
    };
    let (_, _, entry) = (invalid.iter()).find(|(own, name, _)| *own == kind && *name == id)?;
    Some(match kind {
        Declared::Dialog => Reason::InvalidDialog(target.to_owned(), entry.clone()),
        Declared::Page => Reason::InvalidPage(target.to_owned(), entry.clone()),
        Declared::Picker => Reason::InvalidPicker(target.to_owned(), entry.clone()),
        _ => Reason::InvalidCommand(target.to_owned(), entry.clone()),
    })
}

/// 条目的 `command` 是本插件中因无效而去掉的命令或对话框时返回问题，见 [`invalid_target`]。
fn item_target(
    item: &Json,
    plugin: &str,
    invalid: &[(Declared, String, String)],
) -> Result<(), Issue> {
    let target = item
        .get("command")
        .and_then(Json::as_str)
        .unwrap_or_default();
    match invalid_target(target, plugin, invalid) {
        Some(reason) => Err(Issue::from(reason).at("command")),
        None => Ok(()),
    }
}

/// 检查各设置 `when` 中引用的设置与取值；无效的设置去掉。
fn setting_conditions(contributes: &Json, report: &mut Report, settings: &mut Vec<Setting>) {
    let listed = contributes.get("settings").and_then(Json::as_array);
    loop {
        let failed = (0..settings.len()).find_map(|index| {
            settings[index]
                .when
                .check_settings_for(settings, Some(&settings[index].key))
                .map_err(|issue| issue.at("when"))
                .err()
                .map(|issue| (index, issue))
        });
        let Some((index, issue)) = failed else {
            break;
        };
        let key = settings[index].key.clone();
        let found = (listed.into_iter().flatten().enumerate())
            .find(|(_, item)| item.get("key").and_then(Json::as_str) == Some(key.as_str()));
        match found {
            Some((at, item)) => {
                report.entry("settings", at, item, issue, true);
                report.withdraw("settings", at, item);
            }
            None => report.top(issue.at("settings").at("contributes"), true),
        }
        settings.remove(index);
    }
}

/// 读取 `field` 中各项 `discover` 的列出命令，命令无效的项去掉。`part` 返回一项的键和它的
/// `discover`，`parse` 读取命令时可以看到其余各项。
fn discover_commands<T>(
    (contributes, field, report): (&Json, &'static str, &mut Report),
    entries: &mut Vec<T>,
    part: impl Fn(&mut T) -> (String, &mut Option<Discover>),
    parse: impl Fn(&mut Discover, &[T], &mut Vec<Issue>) -> Result<(), Issue>,
) {
    let listed = contributes.get(field).and_then(Json::as_array);
    let mut failed = Vec::new();
    for index in 0..entries.len() {
        let (key, slot) = part(&mut entries[index]);
        let Some(mut discover) = slot.take() else {
            continue;
        };
        let mut notes = Vec::new();
        let parsed = parse(&mut discover, entries, &mut notes);
        let found = (listed.into_iter().flatten().enumerate())
            .find(|(_, item)| item.get("key").and_then(Json::as_str) == Some(key.as_str()));
        let mut note = |issue: Issue, error: bool| match found {
            Some((at, item)) => report.entry(field, at, item, issue, error),
            None => report.top(issue.at(field).at("contributes"), error),
        };
        for issue in notes {
            note(issue, false);
        }
        match parsed {
            Ok(()) => *part(&mut entries[index]).1 = Some(discover),
            Err(issue) => {
                note(issue, true);
                if let Some((at, item)) = found {
                    report.withdraw(field, at, item);
                }
                failed.push(index);
            }
        }
    }
    for index in failed.into_iter().rev() {
        entries.remove(index);
    }
}

/// 读取扩展名与文件名列表和编辑器默认值。
fn file_types(item: &Json, language: String, notes: &mut Vec<Issue>) -> Result<FileTypes, Issue> {
    let extensions = strings(item, "extensions")?;
    check_extensions(&extensions).map_err(|issue| issue.at("extensions"))?;
    let file_names = strings(item, "fileNames")?;
    check_file_names(&file_names).map_err(|issue| issue.at("fileNames"))?;
    let mut editor = match item.get("editor") {
        Some(value) => {
            let mut found = Vec::new();
            let editor = EditorDefaults::parse(value, &mut found);
            notes.extend(found.into_iter().map(|issue| issue.at("editor")));
            editor.map_err(|issue| issue.at("editor"))?
        }
        None => EditorDefaults::default(),
    };
    if let Some(value) = item.get("folding") {
        let mut found = Vec::new();
        editor.parse_folding(value, &mut found);
        notes.extend(found.into_iter().map(|issue| issue.at("folding")));
    }
    Ok(FileTypes {
        language,
        extensions,
        file_names,
        editor,
    })
}

/// 扩展名由一段或多段以点号分隔的部分组成（如 `php`、`blade.php`），每段非空且不含路径分隔符
/// 和 Windows 文件名中不允许的字符，整体不以空格结尾。
pub(crate) fn valid_extension(ext: &str) -> bool {
    !ext.ends_with(' ')
        && ext.split('.').all(|part| {
            !part.is_empty()
                && !part
                    .chars()
                    .any(|c| c.is_control() || r#"/\:<>"|?*"#.contains(c))
        })
}

/// 检查扩展名列表，问题的位置相对于列表。
fn check_extensions(extensions: &[String]) -> Result<(), Issue> {
    for (index, ext) in extensions.iter().enumerate() {
        if !valid_extension(ext) {
            return Err(Issue::from(Reason::BadExtension(ext.clone())).index(index));
        }
    }
    Ok(())
}

/// 文件名是不含 `/` 的有效相对路径。
pub(crate) fn valid_file_name(name: &str) -> bool {
    !name.contains('/') && relative_path(name).is_some()
}

/// 检查文件名列表，问题的位置相对于列表。
fn check_file_names(names: &[String]) -> Result<(), Issue> {
    for (index, name) in names.iter().enumerate() {
        if !valid_file_name(name) {
            return Err(Issue::from(Reason::BadFileName(name.clone())).index(index));
        }
    }
    Ok(())
}

/// 解析语言服务器、格式化或修复命令条目，`fields` 是条目可用的键。
fn tool(
    item: &Json,
    scope: &Scope<'_>,
    kind: ToolKind,
    fields: &'static [&'static str],
    notes: &mut Vec<Issue>,
) -> Result<Tool, Issue> {
    notes.extend(unknown_keys(item, fields));
    // 语言服务器的 `languages` 由调用方读取。
    let language = if fields.contains(&"languages") && item.get("languages").is_some() {
        String::new()
    } else {
        language_field(item, "language")?
    };
    let mut command = text_field(item, "command")?;
    let mut env = Vec::new();
    if kind == ToolKind::Server {
        if item.get("args").is_some() {
            let args = strings(item, "args")?;
            for (i, arg) in args.iter().enumerate() {
                scope
                    .tool_references(arg, kind)
                    .map_err(|issue| issue.index(i).at("args"))?;
            }
            command = crate::lsp_command::literal_line(&command, &args);
        }
        env = tool_env(item, scope)?;
    }
    if kind == ToolKind::Formatter {
        command = command.replace("${file:path}", "{file}");
    }
    let platforms = Platforms::read(item, scope.platforms)?;
    scope
        .tool_references(&command, kind)
        .map_err(|issue| issue.at("command"))?;
    scope
        .permitted(&command, false, platforms)
        .map_err(|issue| issue.at("command"))?;
    let format_on_save = if fields.contains(&"formatOnSave") {
        optional_bool(item, "formatOnSave")?
    } else {
        None
    };
    let local_bin = local_bins(item)?;
    let when = When::parse_settings(item, notes)?;
    when.check_settings(scope.settings)
        .map_err(|issue| issue.at("when"))?;
    Ok(Tool {
        env,
        language,
        command,
        platforms,
        format_on_save,
        local_bin,
        when,
        server: None,
        debugger: None,
    })
}

/// 读取语言服务器或调试适配器的环境变量。改变程序查找方式的变量须有 `process` 权限。
fn tool_env(item: &Json, scope: &Scope<'_>) -> Result<Vec<(String, String)>, Issue> {
    let env = command::environment(item)?;
    let broad = scope.permissions.contains(&Permission::Process);
    match (env.iter()).find(|(key, _)| !broad && changes_program_lookup(key)) {
        Some((key, _)) => Err(Issue::from(Reason::LookupEnv(key.clone()))
            .at(key)
            .at("env")
            .on_key()),
        None => Ok(env),
    }
}

/// 读取工具的 `localBin`，没有写时返回 `None`。
fn local_bins(item: &Json) -> Result<Option<Vec<String>>, Issue> {
    if item.get("localBin").is_none() {
        return Ok(None);
    }
    let bins = strings(item, "localBin")?;
    if bins.len() > MAX_LOCAL_BINS {
        return Err(Issue::from(Reason::TooMany(MAX_LOCAL_BINS)).at("localBin"));
    }
    for (index, bin) in bins.iter().enumerate() {
        if bin.contains("${") || relative_path(bin).is_none() {
            let issue = Issue::from(Reason::BadLocalBin(bin.clone()));
            return Err(issue.index(index).at("localBin"));
        }
    }
    Ok(Some(bins))
}

/// 工具 `localBin` 最多列出的目录数。
const MAX_LOCAL_BINS: usize = 8;

#[cfg(test)]
mod tests;
