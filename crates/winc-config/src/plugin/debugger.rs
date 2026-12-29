//! 调试适配器条目：适用的语言、依次尝试的命令、启动参数，以及项目中的解释器和导入目录。

use std::collections::BTreeMap;
use std::sync::Arc;

use crate::Json;

use super::issue::{
    Expected, Issue, Reason, optional_bool, optional_choice, optional_string, optional_text,
    quoted, required, strings, text_field, unknown_keys,
};
use super::keys::{DEBUGGER_FIELDS, ENV_FORMATS, INTERPRETER_FIELDS};
use super::scope::{Scope, ToolKind};
use super::{
    Permission, Platform, Platforms, SystemList, SystemText, Tool, When, command, language_field,
    local_bins, relative_path, tool_env, valid_file_name, valid_language_id,
};

/// 名称和路径的列表各自最多的项数。
const MAX_PATHS: usize = 32;

/// 调试适配器条目中命令以外的声明。
#[derive(Debug, Clone, PartialEq)]
pub struct Debugger {
    /// 调试配置中 `type` 的值。
    pub name: String,
    /// 依次尝试的命令行，取第一个能找到程序的。
    pub commands: SystemList,
    /// 经适配器监听的端口交换消息，否则经标准输入输出。
    pub port: bool,
    /// 启动请求的默认参数。
    pub arguments: BTreeMap<String, Json>,
    /// 启动和附加请求都有的参数。
    pub common: BTreeMap<String, Json>,
    /// 环境变量写成 `名=值` 的数组，否则写成对象。
    pub env_list: bool,
    /// 没有调试配置时调试当前文件的 `program` 参数，没有时不能直接调试文件。
    pub program: Option<String>,
    /// 代替 `commands` 运行适配器的项目解释器。
    pub interpreter: Option<Interpreter>,
    /// 标记被调试程序所属项目目录的文件和目录名。
    pub root_markers: Vec<String>,
    /// 启动程序时加入项目目录、工作目录和打开的目录的环境变量。
    pub import_variable: Option<String>,
    /// 为 C、C++ 和 Rust 源文件生成的调试配置使用此适配器。
    pub native: bool,
    /// 安装适配器的命令，只作为提示显示。
    pub install: Option<SystemText>,
}

/// 从项目中查找的解释器，找到时由它运行调试适配器。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Interpreter {
    /// 解释器的语言，用户为该语言选择了解释器时使用所选的。
    pub language: String,
    /// 依次在程序所属的项目目录和打开的目录中查找的路径。
    pub paths: Vec<String>,
    /// 交给解释器的参数。
    pub args: Vec<String>,
    /// 由解释器安装适配器时的参数，只作为提示显示。
    pub install_args: Vec<String>,
}

impl Interpreter {
    /// 读取 `interpreter`，问题的位置相对于该字段。
    fn parse(value: &Json, notes: &mut Vec<Issue>) -> Result<Self, Issue> {
        if value.as_object().is_none() {
            return Err(Reason::Type(Expected::Object).into());
        }
        let unknown = unknown_keys(value, INTERPRETER_FIELDS).into_iter();
        notes.extend(unknown.map(|issue| issue.at("interpreter")));
        let language = language_field(value, "language")?;
        required(value, "paths")?;
        let paths = list(value, "paths", Reason::BadInterpreterPath, |path| {
            !path.contains("${") && relative_path(path).is_some()
        })?;
        Ok(Self {
            language,
            paths,
            args: strings(value, "args")?,
            install_args: strings(value, "installArgs")?,
        })
    }
}

/// 读取可选的字符串列表 `key`：写出时不能为空，至多 [`MAX_PATHS`] 项，不能重复，各项由 `valid`
/// 检查。
pub(super) fn list(
    item: &Json,
    key: &'static str,
    reason: fn(String) -> Reason,
    valid: fn(&str) -> bool,
) -> Result<Vec<String>, Issue> {
    let items = strings(item, key)?;
    if items.is_empty() && item.get(key).is_some() {
        return Err(Issue::from(Reason::Empty).at(key));
    }
    if items.len() > MAX_PATHS {
        return Err(Issue::from(Reason::TooMany(MAX_PATHS)).at(key));
    }
    for (index, text) in items.iter().enumerate() {
        let reason = if !valid(text) {
            reason(text.clone())
        } else if items[..index].contains(text) {
            Reason::Duplicate(quoted(text))
        } else {
            continue;
        };
        return Err(Issue::from(reason).index(index).at(key));
    }
    Ok(items)
}

/// 条目须恰好写出 `keys` 中的一个，返回是否写出了第二个。
fn writes_second(item: &Json, keys: &'static [&'static str; 2]) -> Result<bool, Issue> {
    match (item.get(keys[0]), item.get(keys[1])) {
        (Some(_), None) => Ok(false),
        (None, Some(_)) => Ok(true),
        _ => Err(Reason::NeedsOne(keys).into()),
    }
}

/// 读取 `language` 或 `languages`。
pub(super) fn languages(item: &Json) -> Result<Vec<String>, Issue> {
    if writes_second(item, &["language", "languages"])? {
        list(item, "languages", Reason::BadLanguage, valid_language_id)
    } else {
        Ok(vec![language_field(item, "language")?])
    }
}

/// 读取 `command` 与 `args`，或 `commands`，并检查其中的引用和权限。返回命令和适用的系统。
fn commands(item: &Json, scope: &Scope<'_>) -> Result<(SystemList, Platforms), Issue> {
    let platforms = Platforms::read(item, scope.platforms)?;
    let check = |line: &str, platforms: Platforms| {
        scope.tool_references(line, ToolKind::Server)?;
        scope.permitted(line, false, platforms)?;
        match scope.permissions.contains(&Permission::Process) {
            true => Ok(()),
            false => Err(Issue::from(Reason::UncoveredDebugger)),
        }
    };
    if !writes_second(item, &["command", "commands"])? {
        let mut line = text_field(item, "command")?;
        if item.get("args").is_some() {
            let args = strings(item, "args")?;
            for (index, arg) in args.iter().enumerate() {
                scope
                    .tool_references(arg, ToolKind::Server)
                    .map_err(|issue| issue.index(index).at("args"))?;
            }
            line = crate::lsp_command::literal_line(&line, &args);
        }
        check(&line, platforms).map_err(|issue| issue.at("command"))?;
        return Ok((SystemList::from(vec![line]), platforms));
    }
    if item.get("args").is_some() {
        return Err(Issue::from(Reason::Requires("command")).at("args"));
    }
    let value = required(item, "commands")?;
    let valid = |line: &str| !line.trim().is_empty() && !line.contains('\0');
    let found = SystemList::parse(value, valid, |_| Reason::Type(Expected::Text))
        .map_err(|issue| issue.at("commands"))?;
    let mut available = Platforms::default();
    for platform in Platforms::ALL.iter() {
        let own = value.get(platform.key()).is_some();
        if own && !platforms.contains(platform) {
            let issue = Issue::from(Reason::UndeclaredPlatform(platform.key().to_owned()));
            return Err(issue.at(platform.key()).at("commands").on_key());
        }
        if !platforms.contains(platform) {
            continue;
        }
        let lines = found.on(Some(platform));
        for (index, line) in lines.iter().enumerate() {
            check(line, platform.into()).map_err(|issue| {
                let issue = issue.index(index);
                let issue = match value.as_object() {
                    Some(_) if own => issue.at(platform.key()),
                    Some(_) => issue.at("default"),
                    None => issue,
                };
                issue.at("commands")
            })?;
        }
        if !lines.is_empty() {
            available = available.with(platform);
        }
    }
    if available.is_empty() {
        return Err(Issue::from(Reason::Empty).at("commands"));
    }
    Ok((found, available))
}

/// 读取可选的对象字段，缺少时为空。
fn object(item: &Json, key: &'static str) -> Result<BTreeMap<String, Json>, Issue> {
    match item.get(key) {
        Some(Json::Object(object)) => Ok(object.clone()),
        Some(_) => Err(Issue::from(Reason::Type(Expected::Object)).at(key)),
        None => Ok(BTreeMap::new()),
    }
}

/// 解析一个调试适配器条目，每种语言返回一项，各项的其余内容相同。
pub(super) fn parse(
    item: &Json,
    scope: &Scope<'_>,
    notes: &mut Vec<Issue>,
) -> Result<Vec<Tool>, Issue> {
    notes.extend(unknown_keys(item, DEBUGGER_FIELDS));
    let languages = languages(item)?;
    let env = tool_env(item, scope)?;
    let (commands, platforms) = commands(item, scope)?;
    let local_bin = local_bins(item)?;
    let when = When::parse_settings(item, notes)?;
    when.check_settings(scope.settings)
        .map_err(|issue| issue.at("when"))?;
    let interpreter = item
        .get("interpreter")
        .map(|value| Interpreter::parse(value, notes).map_err(|issue| issue.at("interpreter")));
    let import_variable = optional_text(item, "importPathVariable")?;
    if let Some(name) = &import_variable {
        command::check_env_name(name).map_err(|issue| issue.at("importPathVariable"))?;
    }
    let install = item.get("install").map(|value| {
        let valid = |text: &str| !text.trim().is_empty();
        SystemText::parse(value, valid, |_| Reason::Type(Expected::Text))
            .map_err(|issue| issue.at("install"))
    });
    let program = optional_string(item, "program")?;
    let debugger = Arc::new(Debugger {
        name: text_field(item, "type")?,
        port: optional_bool(item, "port")?.unwrap_or(false),
        arguments: object(item, "arguments")?,
        common: object(item, "commonArguments")?,
        env_list: optional_choice(item, "envFormat", ENV_FORMATS)? == Some("list"),
        program: (!program.is_empty()).then_some(program),
        interpreter: interpreter.transpose()?,
        root_markers: list(item, "rootMarkers", Reason::BadFileName, valid_file_name)?,
        import_variable,
        native: optional_bool(item, "nativePrograms")?.unwrap_or(false),
        install: install.transpose()?,
        commands,
    });
    // 界面中显示的命令取本机系统的，条目不用于本机时取第一个适用的系统的。
    let shown = (platforms
        .contains(Platform::LOCAL)
        .then_some(Platform::LOCAL))
    .or_else(|| platforms.iter().next());
    let command = debugger.commands.on(shown).first();
    let command = command.cloned().unwrap_or_default();
    Ok((languages.into_iter())
        .map(|language| Tool {
            language,
            command: command.clone(),
            env: env.clone(),
            platforms,
            format_on_save: None,
            local_bin: local_bin.clone(),
            when: when.clone(),
            server: None,
            debugger: Some(Arc::clone(&debugger)),
        })
        .collect())
}
