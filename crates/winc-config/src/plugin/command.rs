//! 解析插件进程命令及其执行选项。

use crate::{Json, RunConfig};

use super::issue::{
    Expected, Issue, Reason, choice, optional_bool, optional_choice, optional_text, quoted,
    required_choice, string, strings, text_field, unknown_keys,
};
use super::keys::{
    COMMAND_FIELDS, COMMAND_LOCATIONS, COMMAND_SAVE, COMMAND_STDIN, OUTPUT_FIELDS, OUTPUT_TARGETS,
};
use super::scope::{Place, Scope};
use variants::variants;

mod variants;
use super::{
    ContextVariable, Input, Permission, Platforms, ProblemPattern, Reference, Requirement, Setting,
    When, changes_program_lookup, references, relative_path, requires, shell_forbidden, substitute,
};

/// 命令 `confirm` 文字的字符数上限，按翻译前后的文字分别检查。
pub const MAX_CONFIRM_CHARS: usize = 500;

/// 插件提供的程序命令。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Command {
    /// 插件内的命令标识。
    pub id: String,
    /// 运行配置，名称用于显示。
    pub run: RunConfig,
    /// 是否把 `command` 交给 shell 解释。为假时 `command` 是一个程序，与 `args` 一起直接启动。
    pub shell: bool,
    /// 是否优先在终端里运行。
    pub terminal: bool,
    /// 命令可运行的系统。
    pub platforms: Platforms,
    /// 标准输入的来源。
    pub stdin: CommandStdin,
    /// 标准输出的去向。
    pub output: CommandOutput,
    /// 启动进程前的保存范围。
    pub save: CommandSave,
    /// 从进程输出中提取问题位置的模式。
    pub problem_patterns: Vec<ProblemPattern>,
    /// 文档保存后运行命令的条件，未声明时不自动运行。
    pub run_on_save: Option<When>,
    /// 命令可用的条件，不成立时命令不出现在命令面板中，快捷键也不起作用。
    pub when: When,
    /// 运行前请用户确认时显示的文字，未声明时直接运行。
    pub confirm: Option<String>,
    /// 命令自己声明的需要的程序，不含插件顶层的列表，合并见 [`super::merged`]。
    pub requires: Vec<Requirement>,
}

/// 插件命令标准输入的来源。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum CommandStdin {
    /// 不发送文本。
    #[default]
    None,
    /// 当前文档的主选区。
    Selection,
    /// 主选区及其来源，以 JSON 发送。
    SelectionJson,
    /// Markdown 主光标所在的围栏代码块及其来源，以 JSON 发送。
    CodeBlockJson,
    /// 当前文档的全部文本。
    Document,
}

impl CommandStdin {
    /// 是否需要非空主选区。
    pub fn needs_selection(self) -> bool {
        matches!(self, Self::Selection | Self::SelectionJson)
    }
}

/// 插件命令成功退出后标准输出的去向。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub enum CommandOutput {
    /// 显示通知。
    #[default]
    Notify,
    /// 显示通知，成功时只显示输出，不带命令标题。
    NotifyPlain,
    /// 在编辑区中选区末尾或光标处的小卡片里显示。
    Popup,
    /// 替换主选区。
    ReplaceSelection,
    /// 替换主选区，沿用原方向选中替换后的文字。
    ReplaceSelectionAndKeep,
    /// 在主光标处插入。
    Insert,
    /// 替换整个文档。
    ReplaceDocument,
    /// 新建未命名文档。
    NewDocument {
        /// 新文档的语言标识。
        language: Option<String>,
    },
    /// 写入剪贴板。
    Clipboard,
    /// 打开命令生成的文件。
    Open {
        /// 相对于基准目录的路径模板。
        path: String,
    },
    /// 打开标准输出最后一个非空行所指的文件夹。
    OpenFolder,
}

/// 插件命令启动前保存的文档范围。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum CommandSave {
    /// 不保存文档。
    #[default]
    None,
    /// 保存当前有路径的文档。
    File,
    /// 保存所有有路径的文档。
    All,
}

impl Command {
    /// 返回命令中可以引用变量的执行字段。
    pub fn fields(&self) -> impl Iterator<Item = &str> {
        let output_path = match &self.output {
            CommandOutput::Open { path } => Some(path.as_str()),
            _ => None,
        };
        std::iter::once(self.run.command.as_str())
            .chain(self.run.args.iter().map(String::as_str))
            .chain(self.run.cwd.as_deref())
            .chain(self.run.env.iter().map(|(_, value)| value.as_str()))
            .chain(output_path)
    }

    /// 读取命令条目。按系统分别取值的条目得到每组系统各一个命令，命令的系统互不重叠。
    pub(super) fn parse(
        item: &Json,
        scope: &Scope<'_>,
        notes: &mut Vec<Issue>,
    ) -> Result<Vec<Self>, Issue> {
        if item.as_object().is_none() {
            return Err(Reason::Type(Expected::Object).into());
        }
        let platforms = || Platforms::read(item, scope.platforms);
        let mut commands = Vec::new();
        for variant in variants(item, platforms, notes)? {
            let mut found = Vec::new();
            let command = Self::parse_variant(&variant.item, scope, &mut found);
            for note in found.into_iter().map(|note| variant.locate(note)) {
                if !notes.contains(&note) {
                    notes.push(note);
                }
            }
            commands.push(command.map_err(|issue| variant.locate(issue))?);
        }
        Ok(commands)
    }

    fn parse_variant(
        item: &Json,
        scope: &Scope<'_>,
        notes: &mut Vec<Issue>,
    ) -> Result<Self, Issue> {
        notes.extend(unknown_keys(item, COMMAND_FIELDS));
        let id = super::local_id(item)?;
        let title = text_field(item, "title")?;
        let terminal = required_choice(item, "in", COMMAND_LOCATIONS)? == "terminal";
        let run = run_fields(item, title)?;
        let shell = optional_bool(item, "shell")?.unwrap_or(true);
        if !shell {
            let command = &run.command;
            if has_files_reference(command) {
                let reason = Reason::FilesReference(files_name(command));
                return Err(Issue::from(reason).at("command"));
            }
            // 程序路径可以含空格。空白出现在第一个路径分隔符之前，或空白后的词以 `-` 或变量开头
            // 时，空白之后的部分应是参数。
            let plain = substitute(command, |_| Some("/".to_owned())).unwrap_or_default();
            let space = plain.find(char::is_whitespace);
            let separator = plain.find(['/', '\\']);
            let mut words = command.split_whitespace().skip(1);
            if space.is_some_and(|space| separator.is_none_or(|separator| space < separator))
                || words.any(|word| word.starts_with('-') || word.starts_with("${"))
            {
                let reason = Reason::DirectArguments(command.clone());
                return Err(Issue::from(reason).at("command"));
            }
        }
        if let Some(cwd) = run.cwd.as_deref() {
            if has_files_reference(cwd) {
                return Err(Issue::from(Reason::FilesReference(files_name(cwd))).at("cwd"));
            }
            if !valid_cwd(cwd) {
                return Err(Issue::from(Reason::BadCwd(cwd.to_owned())).at("cwd"));
            }
        }
        for (name, text) in &run.env {
            if has_files_reference(text) {
                let reason = Reason::FilesReference(files_name(text));
                return Err(Issue::from(reason).at(name).at("env"));
            }
        }
        for (index, arg) in run.args.iter().enumerate() {
            if !matches!(arg.as_str(), "${files:paths}" | "${files:names}")
                && has_files_reference(arg)
            {
                let reason = Reason::FilesReference(files_name(arg));
                return Err(Issue::from(reason).index(index).at("args"));
            }
        }
        let stdin = match optional_choice(item, "stdin", COMMAND_STDIN)? {
            None | Some("none") => CommandStdin::None,
            Some(_) if terminal => return Err(Issue::from(Reason::OnlyBackground).at("stdin")),
            Some("selection") => CommandStdin::Selection,
            Some("selectionJson") => CommandStdin::SelectionJson,
            Some("codeBlockJson") => CommandStdin::CodeBlockJson,
            Some(_) => CommandStdin::Document,
        };
        let output = match item.get("output") {
            None => CommandOutput::Notify,
            Some(value) => {
                let output =
                    CommandOutput::parse(value, notes).map_err(|issue| issue.at("output"))?;
                if terminal && (output != CommandOutput::Notify || value.get("title").is_some()) {
                    return Err(Issue::from(Reason::OnlyBackground).at("output"));
                }
                output
            }
        };
        let save = match optional_choice(item, "save", COMMAND_SAVE)? {
            None | Some("none") => CommandSave::None,
            Some("file") => CommandSave::File,
            Some(_) => CommandSave::All,
        };
        let problem_patterns = match item.get("problemPattern") {
            Some(value) => {
                let mut found = Vec::new();
                let patterns =
                    ProblemPattern::parse_list(value, scope.problem_patterns, &mut found);
                notes.extend(found.into_iter().map(|issue| issue.at("problemPattern")));
                patterns.map_err(|issue| issue.at("problemPattern"))?
            }
            None => Vec::new(),
        };
        let confirm = optional_text(item, "confirm")?;
        if confirm
            .as_deref()
            .is_some_and(|text| text.chars().count() > MAX_CONFIRM_CHARS)
        {
            return Err(Issue::from(Reason::TooManyChars(MAX_CONFIRM_CHARS)).at("confirm"));
        }
        let requires = match item.get("requires") {
            Some(value) => {
                requires::parse_list(value, scope.settings).map_err(|issue| issue.at("requires"))?
            }
            None => Vec::new(),
        };
        let platforms = Platforms::read(item, scope.platforms)?;
        let when = When::parse(item, notes)?;
        when.check_settings(scope.settings)
            .map_err(|issue| issue.at("when"))?;
        let mut command = Self {
            id,
            run,
            shell,
            terminal,
            platforms,
            stdin,
            output,
            save,
            problem_patterns,
            run_on_save: None,
            when,
            confirm,
            requires,
        };
        command.check_fields(scope)?;
        let permitted = if shell {
            scope.permitted(&command.run.command, true, platforms)
        } else {
            scope.permitted_direct(&command.run.command, &command.run.args, platforms)
        };
        permitted.map_err(|issue| issue.at("command"))?;
        match item.get("runOnSave") {
            None | Some(Json::Bool(false)) => {}
            Some(_) if command.confirm.is_some() => {
                notes.push(
                    Issue::from(Reason::ConfirmIgnoresSave)
                        .at("runOnSave")
                        .on_key(),
                );
            }
            Some(value) => {
                let condition = command.run_on_save(value, notes)?;
                condition
                    .check_settings(scope.settings)
                    .map_err(|issue| issue.at("runOnSave"))?;
                command.run_on_save = Some(condition);
            }
        }
        Ok(command)
    }

    /// 检查执行字段中的引用、只能作为整个参数引用的值所在的位置，以及 `output.path` 中绝对
    /// 路径变量的位置。
    fn check_fields(&self, scope: &Scope<'_>) -> Result<(), Issue> {
        let check = |text: &str, env: bool, place: Place| {
            scope.command_references(text, env)?;
            scope.whole_references(text, place)
        };
        let words = if self.shell {
            Place::Words
        } else {
            Place::Text
        };
        if self.shell
            && let Some(text) = shell_forbidden(&self.run.command)
        {
            return Err(Issue::from(Reason::ShellText(text)).at("command"));
        }
        check(&self.run.command, false, words).map_err(|issue| issue.at("command"))?;
        for (index, arg) in self.run.args.iter().enumerate() {
            check(arg, false, Place::Item).map_err(|issue| issue.index(index).at("args"))?;
        }
        if let Some(cwd) = &self.run.cwd {
            check(cwd, false, Place::Text).map_err(|issue| issue.at("cwd"))?;
        }
        let process = scope.permissions.contains(&Permission::Process);
        for (name, value) in &self.run.env {
            if !process && changes_program_lookup(name) {
                let issue = Issue::from(Reason::LookupEnv(name.clone()));
                return Err(issue.at(name).at("env").on_key());
            }
            check(value, true, Place::Text)
                .and_then(|()| no_plugin_dir(value))
                .map_err(|issue| issue.at(name).at("env"))?;
        }
        if let CommandOutput::Open { path } = &self.output {
            let at = |issue: Issue| issue.at("path").at("output");
            check(path, false, Place::Text).map_err(at)?;
            no_plugin_dir(path).map_err(at)?;
            absolute_first(path, scope).map_err(at)?;
        }
        Ok(())
    }

    /// 读取 `runOnSave` 的条件，命令不能在保存后自动运行时返回原因。
    fn run_on_save(&self, value: &Json, notes: &mut Vec<Issue>) -> Result<When, Issue> {
        let at = |reason: Reason| Issue::from(reason).at("runOnSave");
        if self.terminal {
            return Err(at(Reason::OnlyBackground));
        }
        if !matches!(
            self.output,
            CommandOutput::Notify | CommandOutput::NotifyPlain
        ) {
            return Err(at(Reason::SaveConflict("output", self.output_name())));
        }
        let interactive = match self.stdin {
            CommandStdin::Selection => Some("selection"),
            CommandStdin::SelectionJson => Some("selectionJson"),
            CommandStdin::CodeBlockJson => Some("codeBlockJson"),
            CommandStdin::None | CommandStdin::Document => None,
        };
        if let Some(name) = interactive {
            return Err(at(Reason::SaveConflict("stdin", quoted(name))));
        }
        if self.fields().any(|text| {
            references(text).any(|(_, reference)| {
                matches!(
                    reference,
                    Some(Reference::Input(_) | Reference::Context(ContextVariable::SelectionText))
                )
            })
        }) {
            return Err(at(Reason::SaveInteractive));
        }
        match value {
            Json::Bool(true) => Ok(When::default()),
            Json::Object(_) => When::parse_object(value, "runOnSave", notes),
            _ => Err(at(Reason::Type(Expected::BoolOrObject))),
        }
    }

    /// 返回输出去向在清单中的写法。
    fn output_name(&self) -> String {
        let name = match self.output {
            CommandOutput::Notify | CommandOutput::NotifyPlain => "notify",
            CommandOutput::Popup => "popup",
            CommandOutput::ReplaceSelection => "replaceSelection",
            CommandOutput::ReplaceSelectionAndKeep => "replaceSelectionAndKeep",
            CommandOutput::Insert => "insert",
            CommandOutput::ReplaceDocument => "replaceDocument",
            CommandOutput::NewDocument { .. } => "newDocument",
            CommandOutput::Clipboard => "clipboard",
            CommandOutput::Open { .. } => "open",
            CommandOutput::OpenFolder => "openFolder",
        };
        quoted(name)
    }
}

/// 读取 `command`、`args`、`cwd` 与 `env`。
fn run_fields(item: &Json, name: String) -> Result<RunConfig, Issue> {
    let command = text_field(item, "command")?;
    let args = strings(item, "args")?;
    let cwd = match item.get("cwd") {
        None | Some(Json::Null) => None,
        Some(value) => Some(string(value).map_err(|issue| issue.at("cwd"))?),
    };
    Ok(RunConfig {
        name,
        command,
        args,
        cwd,
        env: environment(item)?,
        ..RunConfig::default()
    })
}

/// 环境变量名是否以 Winc 保留的 `WINC_` 前缀开头，比较时忽略大小写。
fn reserved_env(name: &str) -> bool {
    name.get(..5)
        .is_some_and(|head| head.eq_ignore_ascii_case("WINC_"))
}

/// 检查环境变量名 `name` 是否有效且没有被 Winc 保留。
pub(super) fn check_env_name(name: &str) -> Result<(), Issue> {
    if name.is_empty() || name.contains(['=', '\0']) {
        return Err(Reason::BadEnvName(name.to_owned()).into());
    }
    if reserved_env(name) {
        return Err(Reason::ReservedEnv(name.to_owned()).into());
    }
    Ok(())
}

pub(super) fn environment(item: &Json) -> Result<Vec<(String, String)>, Issue> {
    let mut env = Vec::new();
    if let Some(value) = item.get("env") {
        let object = value
            .as_object()
            .ok_or_else(|| Issue::from(Reason::Type(Expected::Object)).at("env"))?;
        for (key, value) in object {
            check_env_name(key).map_err(|issue| issue.at(key).at("env").on_key())?;
            let value = string(value).map_err(|issue| issue.at(key).at("env"))?;
            env.push((key.clone(), value));
        }
    }
    Ok(env)
}

impl CommandOutput {
    /// 是否需要非空主选区作为替换目标。
    pub fn replaces_selection(&self) -> bool {
        matches!(self, Self::ReplaceSelection | Self::ReplaceSelectionAndKeep)
    }

    /// 读取 `output`，问题的位置相对于该字段。
    fn parse(value: &Json, notes: &mut Vec<Issue>) -> Result<Self, Issue> {
        let target = match value {
            Json::String(_) => choice(value, OUTPUT_TARGETS)?,
            Json::Object(object) => {
                notes.extend(
                    unknown_keys(value, OUTPUT_FIELDS)
                        .into_iter()
                        .map(|issue| issue.at("output")),
                );
                let target = required_choice(value, "to", OUTPUT_TARGETS)?;
                let owned = [
                    ("path", "open"),
                    ("language", "newDocument"),
                    ("title", "notify"),
                ];
                for (field, owner) in owned {
                    if object.contains_key(field) && target != owner {
                        let reason = Reason::NotForType(target.to_owned());
                        return Err(Issue::from(reason).at(field));
                    }
                }
                target
            }
            _ => return Err(Reason::Type(Expected::StringOrObject).into()),
        };
        Ok(match target {
            "notify" => match optional_bool(value, "title")? {
                Some(false) => Self::NotifyPlain,
                _ => Self::Notify,
            },
            "popup" => Self::Popup,
            "replaceSelection" => Self::ReplaceSelection,
            "replaceSelectionAndKeep" => Self::ReplaceSelectionAndKeep,
            "insert" => Self::Insert,
            "replaceDocument" => Self::ReplaceDocument,
            "newDocument" => Self::NewDocument {
                language: match value.get("language") {
                    Some(_) => Some(super::language_field(value, "language")?),
                    None => None,
                },
            },
            "clipboard" => Self::Clipboard,
            "openFolder" => Self::OpenFolder,
            _ => {
                let path = text_field(value, "path")?;
                if has_files_reference(&path) {
                    let reason = Reason::FilesReference(files_name(&path));
                    return Err(Issue::from(reason).at("path"));
                }
                let sample = substitute(&path, |_| Some("value".to_owned()));
                if sample.as_deref().and_then(relative_path).is_none() {
                    return Err(Issue::from(Reason::BadPath(path)).at("path"));
                }
                Self::Open { path }
            }
        })
    }
}

/// 插件目录只能用于 `command`、`args` 与 `cwd`。环境变量和输出路径中的插件目录会让权限之外的
/// 插件文件参与运行，例如经 `PATH` 找到插件自带的同名程序。
fn no_plugin_dir(text: &str) -> Result<(), Issue> {
    let found = references(text)
        .any(|(_, reference)| reference == Some(Reference::Context(ContextVariable::PluginDir)));
    if found {
        return Err(Issue::from(Reason::PluginDirField).marking("${plugin:dir}"));
    }
    Ok(())
}

/// 展开为绝对路径的变量只能写在 `output.path` 的开头。
fn absolute_first(path: &str, scope: &Scope<'_>) -> Result<(), Issue> {
    let mut first = true;
    for (before, reference) in references(path) {
        first &= before.is_empty();
        let Some(reference) = reference else {
            continue;
        };
        let absolute = match reference {
            Reference::Context(variable) => matches!(
                variable,
                ContextVariable::FilePath
                    | ContextVariable::FileDir
                    | ContextVariable::ProjectRoot
                    | ContextVariable::GitRepository
            ),
            Reference::Nearest(_) => true,
            Reference::Setting(key) => scope.setting(key).is_some_and(Setting::is_path),
            Reference::Input(key) => scope.input(key).is_some_and(Input::is_path),
            Reference::Unknown(_) => false,
        };
        if absolute && !first {
            let written = super::variables::written(reference);
            return Err(Issue::from(Reason::AbsoluteInside(written.clone())).marking(&written));
        }
        first = false;
    }
    Ok(())
}

fn has_files_reference(text: &str) -> bool {
    references(text).any(|(_, reference)| {
        matches!(
            reference,
            Some(Reference::Context(
                ContextVariable::FilesPaths | ContextVariable::FilesNames
            ))
        )
    })
}

/// 返回文字中第一个多目标变量的写法。
fn files_name(text: &str) -> &'static str {
    if text.contains("${files:names}") && !text.contains("${files:paths}") {
        "${files:names}"
    } else {
        "${files:paths}"
    }
}

fn valid_cwd(cwd: &str) -> bool {
    let nearest = cwd
        .strip_prefix("${file:nearest:")
        .and_then(|rest| rest.split_once('}'))
        .map(|(_, tail)| tail);
    let candidate = if let Some(tail) = ["${file:dir}", "${project:root}", "${plugin:dir}"]
        .iter()
        .find_map(|anchor| cwd.strip_prefix(anchor))
        .or(nearest)
    {
        if tail.is_empty() {
            return true;
        }
        let Some(tail) = tail.strip_prefix('/') else {
            return false;
        };
        tail
    } else {
        cwd
    };
    let replaced = substitute(candidate, |_| Some("value".to_owned()));
    replaced.is_some_and(|path| path == "." || relative_path(&path).is_some())
}

#[cfg(test)]
#[test]
fn absolute_first_reports_variable_after_multibyte_prefix() {
    let scope = Scope {
        platforms: Platforms::ALL,
        permissions: &[],
        settings: &[],
        inputs: &[],
        problem_patterns: &[],
        picker: false,
    };
    let err = absolute_first("中${file:stem}/${file:path}", &scope).unwrap_err();
    assert!(matches!(err.reason, Reason::AbsoluteInside(ref v) if v == "${file:path}"));
}
