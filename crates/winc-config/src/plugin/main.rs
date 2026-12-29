//! 代码插件的主进程与页面声明。

mod binaries;

use std::collections::BTreeSet;
use std::path::PathBuf;

use crate::{Json, split_tool_command};

use super::ButtonIcon;
use super::interface::button_icon;
use super::issue::{
    Expected, Issue, Reason, Report, optional_bool, optional_choice, required, text_field,
    unknown_keys,
};
use super::keys::{COMPLETION_FIELDS, FORMATTING_FIELDS, MAIN_FIELDS, PAGE_FIELDS, PAGE_PLACES};
use super::scope::Scope;
use super::snippets::split_owned;
use super::{
    ContextVariable, KeybindingTarget, Platform, Platforms, Plugin, Reference, references, written,
};

pub use binaries::{Arch, Binary, BinaryEntry};

/// 单个插件最多声明的页面数。
pub const MAX_PAGES: usize = 32;

/// `main.documents` 最多列出的语言数。
pub const MAX_DOCUMENT_LANGUAGES: usize = 64;

/// `main.completion.triggerCharacters` 最多列出的字符数。
pub const MAX_COMPLETION_TRIGGERS: usize = 16;

/// 单个页面的 `opens` 和 `main.documentPatterns` 各自最多列出的文件名模式数。
pub const MAX_PAGE_OPENS: usize = 32;

/// 插件的主进程。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MainProcess {
    /// 启动进程的命令行，可以引用 `${plugin:dir}`。
    pub command: String,
    /// 各系统的独立启动命令，使用通用命令时为空。
    pub commands: Vec<(Platform, String)>,
    /// 随主进程打包的其他文件。仅明确列出的相对路径，不递归收集目录。
    pub files: Vec<PathBuf>,
    /// 进程可运行的系统。
    pub platforms: Platforms,
    /// 进程跟踪的文本文档的语言标识，`*` 表示所有语言。为空时不按语言跟踪文档。
    pub documents: Vec<String>,
    /// 限定所跟踪文档的文件名模式。`documents` 为空时跟踪符合模式的所有文档，为空时不限文件名。
    pub document_patterns: Vec<String>,
    /// 按系统与架构声明的预编译程序，没有声明时为空。
    pub binaries: Vec<BinaryEntry>,
    /// 进程参与补全列表的声明，没有声明时为 `None`。
    pub completion: Option<CompletionSpec>,
    /// 进程格式化文档的声明，没有声明时为 `None`。
    pub formatting: Option<FormattingSpec>,
    /// 编辑器新建工作树后是否启动进程来通知它。
    pub worktrees: bool,
    /// 同一插件在其他窗口发来消息时是否启动进程来接收。
    pub messages: bool,
}

/// 主进程格式化文档的方式。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormattingSpec {
    /// 由进程格式化的文档语言标识，`*` 表示所有语言。进程同时跟踪这些文档，与写在
    /// `documents` 中相同。
    pub languages: Vec<String>,
}

/// 主进程对补全列表的参与方式。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionSpec {
    /// 询问进程的文档语言标识，`*` 表示所有语言。进程还须跟踪这些文档。
    pub languages: Vec<String>,
    /// 输入后立即打开补全的字符，每项恰为一个字符。
    pub trigger_characters: Vec<String>,
    /// 进程是否同时筛选、重排语言服务器的候选。
    pub transform: bool,
}

/// 预览页面的语言或文件名匹配条件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preview {
    /// 精确匹配的语言标识。
    pub languages: Vec<String>,
    /// 只匹配文件名的模式。
    pub patterns: Vec<String>,
}

/// 由主进程绘制内容的页面。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    /// 插件内的页面标识。
    pub id: String,
    /// 页面标题，显示在标签上。
    pub title: String,
    /// 由这个页面打开的文件的文件名模式，`*` 匹配任意多个字符，`?` 匹配一个字符。为空时页面
    /// 不打开文件。
    pub opens: Vec<String>,
    /// 作为源文档的预览时使用的条件。
    pub preview: Option<Preview>,
    /// 是否显示在侧栏。
    pub sidebar: bool,
    /// 是否作为收缩栏显示在文件视图底部。
    pub section: bool,
    /// 是否显示在编辑区右边的面板。
    pub panel: bool,
    /// 是否作为标签显示在终端所在的停靠栏中。
    pub dock: bool,
    /// 侧栏视图切换中的图标。
    pub icon: Option<ButtonIcon>,
}

/// 读取清单顶层的 `main`。非致命备注记入 `report`，语法或字段错误直接返回以便上层保留真实原因。
pub(super) fn read(
    root: &Json,
    plugin: &Plugin,
    report: &mut Report,
) -> Result<Option<MainProcess>, Issue> {
    let Some(item) = root.get("main") else {
        return Ok(None);
    };
    let scope = Scope {
        platforms: plugin.platforms,
        permissions: &plugin.permissions,
        settings: &[],
        inputs: &[],
        problem_patterns: &[],
        picker: false,
    };
    let mut notes = Vec::new();
    let parsed = MainProcess::parse(item, &scope, &mut notes);
    for note in notes {
        report.top(note.at("main"), false);
    }
    parsed.map(Some).map_err(|issue| issue.at("main"))
}

impl MainProcess {
    /// 主进程入口、跟踪语言和自动打开规则共同决定启动同意。
    #[must_use]
    pub fn activation_permission(&self, pages: &[Page]) -> super::Permission {
        let commands = self.platforms.iter().map(|platform| {
            let command = self
                .commands
                .iter()
                .find(|(p, _)| *p == platform)
                .map_or(&self.command, |(_, line)| line);
            (platform.key(), Json::String(command.clone()))
        });
        let patterns = |values: &[String]| {
            let mut sorted = values.to_vec();
            sorted.sort_unstable();
            sorted.dedup();
            Json::Array(sorted.into_iter().map(Json::String).collect())
        };
        let mut auto_pages: Vec<_> = pages
            .iter()
            .filter_map(|page| {
                let mut rules = Vec::new();
                if !page.opens.is_empty() {
                    rules.push(("opens", patterns(&page.opens)));
                }
                if let Some(preview) = &page.preview {
                    rules.push((
                        "preview",
                        Json::object([
                            ("languages", patterns(&preview.languages)),
                            ("patterns", patterns(&preview.patterns)),
                        ]),
                    ));
                }
                (!rules.is_empty()).then(|| (page.id.as_str(), Json::object(rules)))
            })
            .collect();
        auto_pages.sort_unstable_by_key(|(id, _)| *id);
        let mut fields = vec![
            ("commands", Json::object(commands)),
            ("documents", patterns(&self.documents)),
        ];
        if !self.document_patterns.is_empty() {
            fields.push(("documentPatterns", patterns(&self.document_patterns)));
        }
        if let Some(completion) = &self.completion {
            fields.push((
                "completion",
                Json::object([
                    ("languages", patterns(&completion.languages)),
                    (
                        "triggerCharacters",
                        patterns(&completion.trigger_characters),
                    ),
                    ("transform", Json::Bool(completion.transform)),
                ]),
            ));
        }
        if let Some(formatting) = &self.formatting {
            fields.push((
                "formatting",
                Json::object([("languages", patterns(&formatting.languages))]),
            ));
        }
        if self.worktrees {
            fields.push(("worktrees", Json::Bool(true)));
        }
        if self.messages {
            fields.push(("messages", Json::Bool(true)));
        }
        if !auto_pages.is_empty() {
            fields.push(("pages", Json::object(auto_pages)));
        }
        super::Permission::CodeActivation(Json::object(fields).compact())
    }

    fn parse(item: &Json, scope: &Scope<'_>, notes: &mut Vec<Issue>) -> Result<Self, Issue> {
        if item.as_object().is_none() {
            return Err(Reason::Type(Expected::Object).into());
        }
        notes.extend(unknown_keys(item, MAIN_FIELDS));
        let mut platforms = Platforms::read(item, scope.platforms)?;
        let mut commands = Vec::new();
        let command = if let Some(map) = item.get("command").filter(|v| v.as_object().is_some()) {
            if let Some(issue) = unknown_keys(map, super::keys::PLATFORM_VALUE_KEYS)
                .into_iter()
                .next()
            {
                return Err(issue.at("command"));
            }
            if map.get("default").is_some() {
                text_field(map, "default").map_err(|i| i.at("command"))?;
            }
            let mut available = Platforms::default();
            for platform in Platforms::ALL.iter() {
                let name = if map.get(platform.key()).is_some() {
                    platform.key()
                } else if platforms.contains(platform) && map.get("default").is_some() {
                    "default"
                } else {
                    continue;
                };
                if !platforms.contains(platform) {
                    return Err(Issue::from(Reason::UndeclaredPlatform(name.into()))
                        .at(name)
                        .at("command"));
                }
                let line = text_field(map, name).map_err(|i| i.at("command"))?;
                check_command(&line, scope, platform.into())
                    .map_err(|i| i.at(name).at("command"))?;
                commands.push((platform, line));
                available = available.with(platform);
            }
            if available.is_empty() {
                return Err(Issue::from(Reason::Empty).at("command"));
            }
            platforms = available;
            commands
                .iter()
                .find(|(p, _)| *p == Platform::LOCAL)
                .map(|(_, s)| s.clone())
                .unwrap_or_default()
        } else {
            let line = text_field(item, "command")?;
            check_command(&line, scope, platforms).map_err(|i| i.at("command"))?;
            line
        };
        let documents = read_documents(item).map_err(|issue| issue.at("documents"))?;
        let document_patterns =
            read_patterns(item, "documentPatterns").map_err(|i| i.at("documentPatterns"))?;
        let binaries = binaries::read(item, platforms, notes).map_err(|i| i.at("binaries"))?;
        let completion = read_completion(item, notes).map_err(|i| i.at("completion"))?;
        let formatting = read_formatting(item, notes).map_err(|i| i.at("formatting"))?;
        let worktrees = optional_bool(item, "worktrees")?.unwrap_or_default();
        let messages = optional_bool(item, "messages")?.unwrap_or_default();
        if let Some(spec) = &completion
            && (!documents.is_empty() || document_patterns.is_empty())
            && !documents.iter().any(|lang| lang == "*")
            && let Some((index, missing)) = spec
                .languages
                .iter()
                .enumerate()
                .find(|(_, lang)| !documents.iter().any(|tracked| tracked == *lang))
        {
            return Err(Issue::from(Reason::BadLanguage(missing.clone()))
                .index(index)
                .at("languages")
                .at("completion"));
        }
        Ok(Self {
            command,
            commands,
            files: read_files(item).map_err(|issue| issue.at("files"))?,
            platforms,
            documents,
            document_patterns,
            binaries,
            completion,
            formatting,
            worktrees,
            messages,
        })
    }

    /// 返回清单为本机系统与架构声明的预编译程序，没有声明时为 `None`。
    pub fn binary(&self) -> Option<&Binary> {
        let arch = Arch::local()?;
        (self.binaries.iter())
            .find(|(platform, each, _)| *platform == Platform::LOCAL && *each == arch)
            .map(|(_, _, binary)| binary)
    }
}

/// 显式列出脚本依赖，不通过执行命令或扫描整个目录来推测。
fn read_files(item: &Json) -> Result<Vec<PathBuf>, Issue> {
    const MAX_FILES: usize = 256;
    let Some(value) = item.get("files") else {
        return Ok(Vec::new());
    };
    let items = value.as_array().ok_or(Reason::Type(Expected::Strings))?;
    if items.len() > MAX_FILES {
        return Err(Reason::TooMany(MAX_FILES).into());
    }
    let mut files = BTreeSet::new();
    for (index, value) in items.iter().enumerate() {
        let path = super::plugin_path(value).map_err(|i| i.index(index))?;
        if path
            .iter()
            .any(|part| part.to_string_lossy().starts_with('.'))
        {
            return Err(
                Issue::from(Reason::BadPath(path.to_string_lossy().into_owned())).index(index),
            );
        }
        files.insert(path);
    }
    Ok(files.into_iter().collect())
}

/// 读取 `main.documents`：语言标识或 `*` 组成的数组，重复的项只保留一次。没有时为空。
fn read_documents(item: &Json) -> Result<Vec<String>, Issue> {
    item.get("documents")
        .map_or_else(|| Ok(Vec::new()), read_languages)
}

/// 读取语言标识或 `*` 组成的数组，重复的项只保留一次。
fn read_languages(value: &Json) -> Result<Vec<String>, Issue> {
    let items = value.as_array().ok_or(Reason::Type(Expected::Strings))?;
    if items.len() > MAX_DOCUMENT_LANGUAGES {
        return Err(Reason::Limit(MAX_DOCUMENT_LANGUAGES).into());
    }
    let mut languages = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let text = (item.as_str().filter(|text| !text.trim().is_empty()))
            .ok_or_else(|| Issue::from(Reason::Type(Expected::Text)).index(index))?;
        if text != "*" && !super::valid_language_id(text) {
            return Err(Issue::from(Reason::BadLanguage(text.to_owned())).index(index));
        }
        if !languages.iter().any(|each| each == text) {
            languages.push(text.to_owned());
        }
    }
    Ok(languages)
}

/// 读取声明了非空 `languages` 的 `main.<key>` 对象，没有时返回 `None`。
fn read_language_section<'a>(
    item: &'a Json,
    key: &'static str,
    fields: &'static [&'static str],
    notes: &mut Vec<Issue>,
) -> Result<Option<(&'a Json, Vec<String>)>, Issue> {
    let Some(value) = item.get(key) else {
        return Ok(None);
    };
    if value.as_object().is_none() {
        return Err(Reason::Type(Expected::Object).into());
    }
    notes.extend(
        unknown_keys(value, fields)
            .into_iter()
            .map(|issue| issue.at(key)),
    );
    let languages =
        read_languages(required(value, "languages")?).map_err(|issue| issue.at("languages"))?;
    if languages.is_empty() {
        return Err(Issue::from(Reason::Empty).at("languages"));
    }
    Ok(Some((value, languages)))
}

/// 读取 `main.completion`，没有时为 `None`。`languages` 必须写出且不为空。
fn read_completion(item: &Json, notes: &mut Vec<Issue>) -> Result<Option<CompletionSpec>, Issue> {
    let Some((value, languages)) =
        read_language_section(item, "completion", COMPLETION_FIELDS, notes)?
    else {
        return Ok(None);
    };
    let trigger_characters = read_triggers(value).map_err(|issue| issue.at("triggerCharacters"))?;
    let transform = optional_bool(value, "transform")?.unwrap_or_default();
    Ok(Some(CompletionSpec {
        languages,
        trigger_characters,
        transform,
    }))
}

/// 读取 `main.formatting`，没有时为 `None`。`languages` 必须写出且不为空。
fn read_formatting(item: &Json, notes: &mut Vec<Issue>) -> Result<Option<FormattingSpec>, Issue> {
    let Some((_, languages)) = read_language_section(item, "formatting", FORMATTING_FIELDS, notes)?
    else {
        return Ok(None);
    };
    Ok(Some(FormattingSpec { languages }))
}

/// 读取 `main.completion.triggerCharacters`：每项恰为一个字符，重复的项只保留一次。没有时为空。
fn read_triggers(value: &Json) -> Result<Vec<String>, Issue> {
    let Some(list) = value.get("triggerCharacters") else {
        return Ok(Vec::new());
    };
    let items = list.as_array().ok_or(Reason::Type(Expected::Strings))?;
    if items.len() > MAX_COMPLETION_TRIGGERS {
        return Err(Reason::TooMany(MAX_COMPLETION_TRIGGERS).into());
    }
    let mut triggers: Vec<String> = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let text = item
            .as_str()
            .filter(|text| text.chars().count() == 1 && !text.chars().any(char::is_control))
            .ok_or_else(|| Issue::from(Reason::Type(Expected::Char)).index(index))?;
        if !triggers.iter().any(|each| each == text) {
            triggers.push(text.to_owned());
        }
    }
    Ok(triggers)
}

/// 主进程入口的打包方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MainEntry {
    /// 普通文件。
    File,
    /// Python 也可以从目录里的 __main__.py 启动。
    Python,
    /// 未识别的选项后有相对文件名。仅用于提示作者，不能据此打包。
    Uncertain,
}

/// 与启动时一样先拆词，带空格的路径和后面的参数不会混在一起。
pub(super) fn command_files(line: &str, entry: &mut dyn FnMut(&str, MainEntry)) -> Vec<String> {
    let words = split_tool_command(line, None).unwrap_or_default();
    let mut files = Vec::new();
    if let Some((path, kind)) = relative_entry(&words) {
        entry(path, kind);
        if path != "." && kind != MainEntry::Uncertain {
            files.push(path.to_owned());
        }
    }
    for word in words {
        for path in super::variables::plugin_files(&word, false) {
            if files.first().is_none_or(|entry| entry != path) {
                files.push(path.to_owned());
            }
        }
    }
    files
}

/// 主进程以插件目录为工作目录。只推断相对程序路径和解释器的脚本入口，其他参数须用
/// `${plugin:dir}/` 显式引用文件，避免把同名的本地文件意外发布。
fn relative_entry(words: &[String]) -> Option<(&str, MainEntry)> {
    let (program, args) = words.split_first()?;
    let mut kind = MainEntry::File;
    let entry = if program.contains('/') && !program.starts_with(['/', '~', '$']) {
        program.as_str()
    } else {
        let name = program.rsplit(['/', '\\']).next()?.to_ascii_lowercase();
        let name = name.strip_suffix(".exe").unwrap_or(&name);
        let args = args.iter().map(String::as_str);
        let name = name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
        match name {
            "python" | "pythonw" | "py" => {
                kind = MainEntry::Python;
                python_script(args)?
            }
            "node" | "nodejs" | "ruby" | "lua" | "perl" | "php" | "sh" | "bash" => {
                script(name, args, &mut kind)?
            }
            _ => return None,
        }
    };
    if matches!(
        entry,
        "." | "./" | "${plugin:dir}" | "${plugin:dir}/" | "${plugin:dir}/."
    ) {
        return Some((".", kind));
    }
    let path = entry
        .strip_prefix("${plugin:dir}/")
        .unwrap_or(entry)
        .trim_start_matches("./")
        .trim_end_matches('/');
    if path.starts_with(['-', '~'])
        || path.contains("${")
        || path.split('/').any(|part| part.starts_with('.'))
    {
        return None;
    }
    super::relative_path(path).map(|_| (path, kind))
}

/// 只跳过含义明确的解释器开关和选项值。遇到内联代码、标准输入或未知选项就停止，
/// 不把代码字符串、模块名和普通参数猜成要发布的文件。
fn script<'a>(
    name: &str,
    mut args: impl Iterator<Item = &'a str>,
    kind: &mut MainEntry,
) -> Option<&'a str> {
    loop {
        let arg = args.next()?;
        if arg == "--" {
            return args.next();
        }
        if !arg.starts_with('-') {
            return Some(arg);
        }
        match (name, arg) {
            (
                "node" | "nodejs",
                "--no-warnings"
                | "--trace-warnings"
                | "--trace-uncaught"
                | "--no-addons"
                | "--enable-source-maps"
                | "--no-deprecation"
                | "--trace-deprecation"
                | "--experimental-modules"
                | "--experimental-strip-types"
                | "--use-strict",
            ) => {}
            (
                "node" | "nodejs",
                "-r"
                | "--require"
                | "--import"
                | "--loader"
                | "--experimental-loader"
                | "--conditions",
            )
            | ("sh" | "bash", "-o" | "-O" | "--rcfile" | "--init-file")
            | ("ruby" | "perl", "-I")
            | ("ruby", "-r")
            | ("php", "-c" | "-d")
            | ("lua", "-l") => {
                args.next()?;
            }
            ("bash", "--noprofile" | "--norc" | "--posix")
            | ("ruby", "--disable-gems")
            | ("php", "-n" | "-q")
            | ("lua", "-E") => {}
            ("php", "-f") => return args.next(),
            ("sh" | "bash", flags) if flags.len() > 1 => {
                // 合并的短选项以 o 结尾时，下一项是选项名，例如 -Eeuo pipefail。
                let flags = &flags[1..];
                let simple = flags.strip_suffix('o').unwrap_or(flags);
                if !simple.chars().all(|c| "aefhkmnptuvxBEHPT".contains(c)) {
                    return None;
                }
                if simple != flags {
                    args.next()?;
                }
            }
            ("ruby" | "perl", "-w" | "-W" | "-T") => {}
            ("ruby" | "perl", flag) if flag.starts_with("-I") => {}
            (_, option) if option.starts_with("--") => {
                let flag = option.split_once('=').map_or(option, |(flag, _)| flag);
                if matches!(
                    flag,
                    "--eval" | "--print" | "--run" | "--test" | "--execute"
                ) {
                    return None;
                }
                // Node 的 --key=value 已包含选项值。其他未知选项后的文件只供检查时提示。
                if flag == option || !matches!(name, "node" | "nodejs") {
                    *kind = MainEntry::Uncertain;
                    return args.next().filter(|arg| !arg.starts_with('-'));
                }
            }
            _ => return None,
        }
    }
}

/// Python 允许合并短选项。-W 和 -X 的值可以紧随选项或独立成词，-c 和 -m 没有脚本路径。
fn python_script<'a>(mut args: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    loop {
        let word = args.next()?;
        match word {
            "--" => return args.next(),
            "--check-hash-based-pycs" => {
                args.next()?;
            }
            "-" => return None,
            _ if word.starts_with('-') => {
                let mut flags = word[1..].chars();
                while let Some(flag) = flags.next() {
                    match flag {
                        'W' | 'X' => {
                            if flags.as_str().is_empty() {
                                args.next()?;
                            }
                            break;
                        }
                        'b' | 'B' | 'd' | 'E' | 'i' | 'I' | 'O' | 'P' | 'q' | 'R' | 's' | 'S'
                        | 'u' | 'v' | 'x' => {}
                        _ => return None,
                    }
                }
            }
            _ => return Some(word),
        }
    }
}

/// 检查主进程命令只引用 `${plugin:dir}`，且权限覆盖它直接启动的程序和参数。
fn check_command(command: &str, scope: &Scope<'_>, platforms: Platforms) -> Result<(), Issue> {
    for reference in references(command).filter_map(|(_, reference)| reference) {
        let name = written(reference);
        let reason = match reference {
            Reference::Context(ContextVariable::PluginDir) => continue,
            Reference::Unknown(_) => Reason::UnknownVariable(name.clone()),
            _ => Reason::MainVariable(name.clone()),
        };
        return Err(Issue::from(reason).marking(&name));
    }
    let words = split_tool_command(command, None).unwrap_or_default();
    match words.split_first() {
        Some((program, args)) => scope.permitted_direct(program, args, platforms),
        None => Err(Reason::UncoveredLine.into()),
    }
}

impl Page {
    fn parse(item: &Json, notes: &mut Vec<Issue>) -> Result<Self, Issue> {
        if item.as_object().is_none() {
            return Err(Reason::Type(Expected::Object).into());
        }
        notes.extend(unknown_keys(item, PAGE_FIELDS));
        let id = super::local_id(item)?;
        let title = text_field(item, "title")?;
        let opens = read_patterns(item, "opens").map_err(|issue| issue.at("opens"))?;
        let place = optional_choice(item, "where", PAGE_PLACES)?;
        let sidebar = place == Some("sidebar");
        let section = place == Some("section");
        let panel = place == Some("panel");
        let dock = place == Some("dock");
        let preview = match (place, item.get("preview")) {
            (Some("preview"), Some(value)) => {
                Some(read_preview(value, notes).map_err(|i| i.at("preview"))?)
            }
            (Some("preview"), None) => return Err(Reason::Missing("preview").into()),
            (_, Some(_)) => return Err(Issue::from(Reason::Exclusive("where")).at("preview")),
            _ => None,
        };
        if (sidebar || section || panel || dock || preview.is_some()) && !opens.is_empty() {
            return Err(Issue::from(Reason::Exclusive("where")).at("opens"));
        }
        let icon = (item.get("icon").map(button_icon).transpose()).map_err(|i| i.at("icon"))?;
        Ok(Self {
            id,
            title,
            opens,
            preview,
            sidebar,
            section,
            panel,
            dock,
            icon,
        })
    }
}

fn read_preview(item: &Json, notes: &mut Vec<Issue>) -> Result<Preview, Issue> {
    if item.as_object().is_none() {
        return Err(Reason::Type(Expected::Object).into());
    }
    notes.extend(
        unknown_keys(item, &["languages", "patterns"])
            .into_iter()
            .map(|i| i.at("preview")),
    );
    let patterns = read_patterns(item, "patterns").map_err(|i| i.at("patterns"))?;
    let mut languages = Vec::new();
    if let Some(value) = item.get("languages") {
        let items = value
            .as_array()
            .ok_or_else(|| Issue::from(Reason::Type(Expected::Strings)).at("languages"))?;
        if items.is_empty() || items.len() > MAX_PAGE_OPENS {
            return Err(Issue::from(if items.is_empty() {
                Reason::Empty
            } else {
                Reason::TooMany(MAX_PAGE_OPENS)
            })
            .at("languages"));
        }
        for (i, value) in items.iter().enumerate() {
            let s = value
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| {
                    Issue::from(Reason::Type(Expected::Text))
                        .index(i)
                        .at("languages")
                })?;
            if !super::valid_language_id(s) {
                return Err(Issue::from(Reason::BadLanguage(s.to_owned()))
                    .index(i)
                    .at("languages"));
            }
            if languages.iter().any(|lang| lang == s) {
                return Err(Issue::from(Reason::Duplicate(s.to_owned()))
                    .index(i)
                    .at("languages"));
            }
            languages.push(s.to_owned());
        }
    }
    if languages.is_empty() && patterns.is_empty() {
        return Err(Reason::Empty.into());
    }
    Ok(Preview {
        languages,
        patterns,
    })
}

fn read_patterns(item: &Json, field: &str) -> Result<Vec<String>, Issue> {
    let Some(value) = item.get(field) else {
        return Ok(Vec::new());
    };
    let items = value.as_array().ok_or(Reason::Type(Expected::Strings))?;
    if items.is_empty() {
        return Err(Reason::Empty.into());
    }
    if items.len() > MAX_PAGE_OPENS {
        return Err(Reason::TooMany(MAX_PAGE_OPENS).into());
    }
    let mut patterns: Vec<String> = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let text = item
            .as_str()
            .ok_or_else(|| Issue::from(Reason::Type(Expected::Text)).index(index))?;
        if !valid_name_pattern(text) {
            return Err(Issue::from(Reason::BadFileName(text.to_owned())).index(index));
        }
        if patterns.iter().any(|each| each == text) {
            return Err(Issue::from(Reason::Duplicate(text.to_owned())).index(index));
        }
        patterns.push(text.to_owned());
    }
    Ok(patterns)
}

/// 文件名模式是否有效：非空，不含路径分隔符、盘符和控制字符，不是 `.` 或 `..`。
fn valid_name_pattern(text: &str) -> bool {
    !text.is_empty()
        && text != "."
        && text != ".."
        && !text.contains(['/', '\\', ':'])
        && !text.chars().any(char::is_control)
}

/// 解析 `contributes.pages`。没有有效的 `main` 时所有页面都无效。
pub(super) fn parse_pages(contributes: &Json, has_main: bool, report: &mut Report) -> Vec<Page> {
    let mut ids = BTreeSet::new();
    let mut count = 0;
    super::items(contributes, "pages", report, |item, notes| {
        count += 1;
        if count > MAX_PAGES {
            return Err(Reason::Limit(MAX_PAGES).into());
        }
        let page = Page::parse(item, notes)?;
        if !has_main {
            return Err(Reason::NoMain.into());
        }
        if !ids.insert(page.id.clone()) {
            return Err(Issue::from(Reason::PageTaken(page.id)).at("id"));
        }
        Ok(page)
    })
}

/// 清单中可以被页面和主进程动作目标指向的本插件内容。
pub(super) struct Own<'a> {
    /// 本插件的标识。
    pub plugin: &'a str,
    /// 本插件是否有有效的 `main`。
    pub main: bool,
    /// 本插件有效的页面。
    pub pages: &'a [Page],
    /// 本插件有效的快速打开来源。
    pub pickers: &'a [super::PickerProvider],
}

impl Own<'_> {
    /// 检查 `page:`、`main:` 与 `picker:` 目标指向本插件，页面和来源已声明，主进程有效。
    /// 其他目标不检查。
    pub fn check(&self, target: &KeybindingTarget) -> Result<(), Issue> {
        let fail = |reason: Reason| Err(Issue::from(reason).at("command"));
        match target {
            KeybindingTarget::Page(id) => match self.local(id, "page:") {
                Some(page) if self.pages.iter().any(|each| each.id == page) => Ok(()),
                _ => fail(Reason::UnknownPage(id.clone())),
            },
            KeybindingTarget::Picker(id) => match self.local(id, "picker:") {
                Some(picker) if self.pickers.iter().any(|each| each.id == picker) => Ok(()),
                _ => fail(Reason::UnknownPicker(id.clone())),
            },
            KeybindingTarget::Main(id) => match self.local(id, "main:") {
                None => fail(Reason::UnknownMain(id.clone())),
                Some(_) if !self.main => fail(Reason::NoMain),
                Some(_) => Ok(()),
            },
            _ => Ok(()),
        }
    }

    /// 返回带 `prefix` 的目标 `text` 中本插件内的标识，目标属于其他插件时为 `None`。
    fn local<'t>(&self, text: &'t str, prefix: &str) -> Option<&'t str> {
        let (plugin, local) = split_owned(text.strip_prefix(prefix)?)?;
        (plugin == self.plugin).then_some(local)
    }
}
