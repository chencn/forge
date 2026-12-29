//! 插件的进程和文件权限。

use std::borrow::Cow;
use std::path::Path;

use winc_i18n::t;

use crate::{Json, split_tool_command};

use super::issue::{Issue, Reason};
use super::keys::{FILE_SCOPES, PERMISSION_FIELDS, PERMISSION_KINDS};
use super::{ContextVariable, Reference, references, relative_path};

/// 权限中表示插件目录的变量，后接 `/` 与插件内的相对路径。
const PLUGIN_DIR: &str = "${plugin:dir}";

/// 改变程序查找、动态库加载、shell 启动脚本或解释器启动时加载的代码的环境变量，按名称比较，
/// 不区分大小写。命令设置它们须有 `process` 权限，否则程序名权限覆盖的程序可能运行插件或项目中
/// 的文件。
const LOOKUP_ENV: &[&str] = &[
    "PATH",
    "PATHEXT",
    "ComSpec",
    "PSModulePath",
    "HOME",
    "ZDOTDIR",
    "ENV",
    "BASH_ENV",
    "SHELLOPTS",
    "BASHOPTS",
    "PS4",
    "XDG_CONFIG_HOME",
    "XDG_CONFIG_DIRS",
    "XDG_DATA_DIRS",
    "GCONV_PATH",
    "NODE_OPTIONS",
    "NODE_PATH",
    "VSCODE_INSPECTOR_OPTIONS",
    "PYTHONPATH",
    "PYTHONHOME",
    "PYTHONSTARTUP",
    "PERL5OPT",
    "PERL5LIB",
    "PERLLIB",
    "RUBYOPT",
    "RUBYLIB",
    "LUA_INIT",
    "JAVA_TOOL_OPTIONS",
    "JDK_JAVA_OPTIONS",
    "_JAVA_OPTIONS",
];

/// 以这些前缀开头的环境变量同样只能在有 `process` 权限时设置：动态链接器的变量，以及 bash 从
/// 环境中导入的函数。
const LOOKUP_ENV_PREFIXES: &[&str] = &["LD_", "DYLD_", "BASH_FUNC_"];

/// 改变用户目录、默认程序或语言工具链配置的环境变量。清单中的命令可以设置，代码插件在运行时
/// 为终端设置须有 `process` 权限。
const TOOL_ENV: &[&str] = &[
    "USERPROFILE",
    "APPDATA",
    "LOCALAPPDATA",
    "SHELL",
    "EDITOR",
    "VISUAL",
    "PAGER",
    "BROWSER",
    "SSH_ASKPASS",
    "MAKEFLAGS",
    "GNUMAKEFLAGS",
    "GOENV",
    "CC",
    "CXX",
    "RUSTC",
    "RUSTC_WRAPPER",
    "PYTHONUSERBASE",
    "PERL5DB",
];

/// 与 [`TOOL_ENV`] 作用相同的环境变量的前缀。
const TOOL_ENV_PREFIXES: &[&str] = &[
    "GIT_",
    "CARGO_",
    "RUSTC_",
    "LUA_",
    "NPM_CONFIG_",
    "CORECLR_",
    "COR_",
    "DOTNET_",
    "PHP",
];

/// 环境变量 `name` 是否会改变启动的程序或程序加载的代码，设置它须有 `process` 权限。
pub fn changes_program_lookup(name: &str) -> bool {
    listed_env(name, LOOKUP_ENV, LOOKUP_ENV_PREFIXES)
}

/// 环境变量 `name` 是否会改变启动的程序、加载的代码或工具的配置，代码插件在运行时设置它须有
/// `process` 权限。
pub fn changes_tool_setup(name: &str) -> bool {
    changes_program_lookup(name) || listed_env(name, TOOL_ENV, TOOL_ENV_PREFIXES)
}

/// 环境变量 `name` 是否在 `names` 中或以 `prefixes` 之一开头，不区分大小写。
fn listed_env(name: &str, names: &[&str], prefixes: &[&str]) -> bool {
    names.iter().any(|key| key.eq_ignore_ascii_case(name))
        || prefixes.iter().any(|prefix| {
            name.get(..prefix.len())
                .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
        })
}

/// 插件可启动的程序和可读写的文件。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Permission {
    /// 读写工作区内的文件。
    WorkspaceFiles,
    /// 读写本机和工作区主机上可访问的文件。
    AllFiles,
    /// 经编辑器缓冲区修改工作区内的文本文件。
    Edit,
    /// 读取在编辑区中键入的按键。
    Keys,
    /// 执行编辑器命令，向编辑区输入按键。
    Commands,
    /// 读取最近的项目和各窗口开着的项目，并打开它们。
    Projects,
    /// 读取各终端标签的标题和正在运行的程序，并向其中粘贴文字。
    Terminals,
    /// 可以启动任意程序。
    Process,
    /// 只允许启动指定名称、按 `PATH` 查找的程序。
    Program(String),
    /// 只允许不经 shell 直接启动指定的程序，参数须以指定的几项开头。
    Invocation {
        /// 程序名，或以 `${plugin:dir}/` 开头的插件内文件。
        command: String,
        /// 参数开头须逐项相同的几项，可以引用 `${plugin:dir}`。
        args: Vec<String>,
    },
    /// 启动此入口及其文档触发器的同意，仅由清单中的主进程派生。
    CodeActivation(String),
}

impl Permission {
    /// 读取清单或状态文件中的权限条目。
    pub fn from_json(value: &Json) -> Option<Self> {
        if value.get("kind").and_then(Json::as_str) == Some("codeActivation") {
            return value
                .get("signature")?
                .as_str()
                .map(|signature| Self::CodeActivation(signature.to_owned()));
        }
        Self::parse(value).ok()
    }

    /// 读取清单中的权限条目，无效时返回原因。
    pub(super) fn parse(value: &Json) -> Result<Self, Issue> {
        if value
            .as_str()
            .is_some_and(|kind| PERMISSION_KINDS.contains(&kind))
        {
            return Ok(match value.as_str() {
                Some("file") => Self::WorkspaceFiles,
                Some("edit") => Self::Edit,
                Some("keys") => Self::Keys,
                Some("commands") => Self::Commands,
                Some("projects") => Self::Projects,
                Some("terminals") => Self::Terminals,
                _ => Self::Process,
            });
        }
        let invalid = || Issue::from(Reason::BadPermission(value.compact()));
        let Some(object) = value.as_object() else {
            return Err(invalid());
        };
        let kind = value.get("kind").and_then(Json::as_str);
        if kind == Some("file") && object.len() == 2 {
            let scope = value
                .get("scope")
                .and_then(Json::as_str)
                .filter(|s| FILE_SCOPES.contains(s))
                .ok_or_else(invalid)?;
            return Ok(if scope == "all" {
                Self::AllFiles
            } else {
                Self::WorkspaceFiles
            });
        }
        let args = value.get("args");
        if object.len() != 2 + usize::from(args.is_some())
            || object
                .keys()
                .any(|field| !PERMISSION_FIELDS.contains(&field.as_str()))
            || kind != Some("process")
            || value.get("scope").is_some()
        {
            return Err(invalid());
        }
        let name = value
            .get("command")
            .and_then(Json::as_str)
            .unwrap_or_default();
        let args = match args {
            None => Vec::new(),
            Some(args) => {
                let args = args.as_array().ok_or_else(invalid)?;
                let args: Vec<String> = args
                    .iter()
                    .map(|arg| arg.as_str().map(str::to_owned))
                    .collect::<Option<_>>()
                    .filter(|args: &Vec<String>| {
                        !args.iter().any(|arg| arg.chars().any(char::is_control))
                    })
                    .ok_or_else(invalid)?;
                for (index, arg) in args.iter().enumerate() {
                    plugin_dir_only(arg).map_err(|issue| issue.index(index).at("args"))?;
                }
                args
            }
        };
        let plugin_file = name
            .strip_prefix(PLUGIN_DIR)
            .and_then(|path| path.strip_prefix('/'))
            .is_some_and(|path| {
                references(path).all(|(_, reference)| reference.is_none())
                    && relative_path(path).is_some()
            });
        if valid_name(name) && args.is_empty() {
            Ok(Self::Program(name.to_owned()))
        } else if valid_name(name) || plugin_file {
            Ok(Self::Invocation {
                command: name.to_owned(),
                args,
            })
        } else if name.contains("${") {
            plugin_dir_only(name).map_err(|issue| issue.at("command"))?;
            Err(invalid())
        } else if name.split_whitespace().nth(1).is_some() {
            Err(Issue::from(Reason::ProgramArguments(name.to_owned())).at("command"))
        } else {
            Err(invalid())
        }
    }

    /// 返回可写回状态文件的权限条目。
    pub fn to_json(&self) -> Json {
        match self {
            Self::CodeActivation(signature) => Json::object([
                ("kind", Json::String("codeActivation".into())),
                ("signature", Json::String(signature.clone())),
            ]),
            Self::WorkspaceFiles => Json::String("file".into()),
            Self::AllFiles => Json::object([
                ("kind", Json::String("file".into())),
                ("scope", Json::String("all".into())),
            ]),
            Self::Edit => Json::String("edit".into()),
            Self::Keys => Json::String("keys".into()),
            Self::Commands => Json::String("commands".into()),
            Self::Projects => Json::String("projects".into()),
            Self::Terminals => Json::String("terminals".into()),
            Self::Process => Json::String("process".into()),
            Self::Program(command) => Json::object([
                ("kind", Json::String("process".into())),
                ("command", Json::String(command.clone())),
            ]),
            Self::Invocation { command, args } => {
                let args = args.iter().map(|arg| Json::String(arg.clone())).collect();
                Json::object([
                    ("kind", Json::String("process".into())),
                    ("command", Json::String(command.clone())),
                    ("args", Json::Array(args)),
                ])
            }
        }
    }

    /// 返回确认框中权限的名称。
    pub fn label(&self) -> String {
        match self {
            Self::CodeActivation(_) => t!("settings-plugin-permission-code-activation").to_owned(),
            Self::WorkspaceFiles => t!("settings-plugin-permission-workspace").to_owned(),
            Self::AllFiles => t!("settings-plugin-permission-all-files").to_owned(),
            Self::Edit => t!("settings-plugin-permission-edit").to_owned(),
            Self::Keys => t!("settings-plugin-permission-keys").to_owned(),
            Self::Commands => t!("settings-plugin-permission-commands").to_owned(),
            Self::Projects => t!("settings-plugin-permission-projects").to_owned(),
            Self::Terminals => t!("settings-plugin-permission-terminals").to_owned(),
            Self::Process => t!("settings-plugin-permission-process").to_owned(),
            Self::Program(name) => t!("settings-plugin-permission-program", name = name.as_str()),
            Self::Invocation { .. } => {
                let line = self.program();
                t!("settings-plugin-permission-invocation", line = line)
            }
        }
    }

    /// 返回权限允许启动的程序，不带动词，供程序列表使用。`process` 写作任意程序，限定参数的
    /// 权限写出整个命令行。
    pub fn program(&self) -> String {
        match self {
            Self::WorkspaceFiles
            | Self::AllFiles
            | Self::Edit
            | Self::Keys
            | Self::Commands
            | Self::Projects
            | Self::Terminals
            | Self::CodeActivation(_) => self.label(),
            Self::Process => t!("settings-plugin-permission-any-program").to_owned(),
            Self::Program(name) => name.clone(),
            Self::Invocation { command, args } => {
                let folder = t!("settings-plugin-permission-folder");
                let words = std::iter::once(command).chain(args);
                let line: Vec<String> = words.map(|word| label_word(word, folder)).collect();
                line.join(" ")
            }
        }
    }
}

/// 返回确认框中权限的一个词：插件目录换成 `folder`。按原文判断，空的词和含有空白、引号或
/// 尖括号的词加上双引号，使词的边界清楚，原文写出的 `<插件目录>` 也不会与变量混同。
fn label_word(word: &str, folder: &str) -> String {
    let plain = !word.is_empty()
        && !word
            .chars()
            .any(|c| c.is_whitespace() || "\"'<>".contains(c));
    let shown = word.replace(PLUGIN_DIR, folder);
    if plain {
        shown
    } else {
        format!("\"{}\"", shown.replace('"', "\\\""))
    }
}

/// 是否是权限中可写的程序名。
pub(super) fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && !matches!(name, "." | "..")
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || "._-+".contains(c))
}

/// 检查权限中的文字只引用 `${plugin:dir}`。
fn plugin_dir_only(text: &str) -> Result<(), Issue> {
    for (_, reference) in references(text) {
        match reference {
            None | Some(Reference::Context(ContextVariable::PluginDir)) => {}
            Some(reference) => {
                let written = super::variables::written(reference);
                let reason = Reason::PermissionVariable(written.clone());
                return Err(Issue::from(reason).marking(&written));
            }
        }
    }
    Ok(())
}

/// 命令行是否只包含一个程序和普通参数。
///
/// 引号可包住空白。引用的设置值在执行时作为文字处理，不能构成程序名。
pub fn plain_program(line: &str) -> Option<String> {
    let (mut program, mut quote) = (String::new(), None);
    let (mut first, mut started) = (true, false);
    let safe = super::substitute(line, |reference| match reference {
        super::Reference::Unknown(_) => None,
        _ => Some("\u{1}".to_owned()),
    })?;
    let mut rest = safe.as_str();
    let mut word_start = true;
    while let Some(c) = rest.chars().next() {
        if c == '\u{1}' {
            if first {
                return None;
            }
            rest = &rest[1..];
            word_start = false;
            continue;
        }
        rest = &rest[c.len_utf8()..];
        if quote.is_none() && word_start && c == '@' {
            return None;
        }
        word_start = quote.is_none() && matches!(c, ' ' | '\t');
        match c {
            '\r'
            | '\n'
            | '\0'
            | '$'
            | '`'
            | '%'
            | '!'
            | '\u{2018}'..='\u{201f}'
            | '&'
            | '|'
            | ';'
            | '<'
            | '>'
            | '^' => return None,
            '\\' if quote != Some('\'') && rest.starts_with(['\'', '"']) => return None,
            '\'' | '"' if quote == Some(c) => quote = None,
            '\'' | '"' if quote.is_none() => {
                started = true;
                quote = Some(c);
            }
            ' ' | '\t' if quote.is_none() => {
                if started {
                    first = false;
                }
            }
            c if quote.is_none() && !c.is_alphanumeric() && !"._-+/\\:=,@".contains(c) => {
                return None;
            }
            c => {
                started = true;
                if first {
                    program.push(c);
                }
            }
        }
    }
    (quote.is_none() && !program.is_empty()).then_some(program)
}

fn program_name(program: &str, windows: bool) -> &str {
    if windows {
        let name = program.rsplit(['/', '\\']).next().unwrap_or(program);
        match name.as_bytes() {
            [drive, b':', ..] if name == program && drive.is_ascii_alphabetic() => &name[2..],
            _ => name,
        }
    } else {
        program.rsplit('/').next().unwrap_or(program)
    }
}

/// 按 Windows 插件规则补全程序名，纯数字后缀视为版本号的一部分。
pub fn windows_program(program: &str) -> Cow<'_, str> {
    let name = program_name(program, true);
    if Path::new(name).extension().is_some_and(|suffix| {
        suffix
            .as_encoded_bytes()
            .iter()
            .any(|byte| !byte.is_ascii_digit())
    }) {
        Cow::Borrowed(program)
    } else {
        Cow::Owned(format!("{}.exe", program.trim_end_matches(['.', ' '])))
    }
}

/// 是否有权限通过 shell 执行该命令行。
pub fn permits(permissions: &[Permission], line: &str, windows: bool) -> bool {
    covered(permissions, windows, || plain_program(line))
}

/// 是否有权限直接启动工具命令。占位符在拆分后仍是普通参数。
pub fn permits_tool(permissions: &[Permission], line: &str, windows: bool) -> bool {
    covered(permissions, windows, || {
        let program = split_tool_command(line, None).ok()?.into_iter().next()?;
        (!program.is_empty() && references(&program).all(|(_, reference)| reference.is_none()))
            .then_some(program)
    })
}

/// 是否有权限不经 shell 以参数 `args` 直接启动程序 `program`。
///
/// 程序名权限按 [`permits`] 的规则覆盖不含变量的程序。启动方式权限要求程序与所写的程序相同，
/// 参数开头逐项与所写的参数相同，写法中的 `${plugin:dir}` 按原文比较。其余情况只有 `process`
/// 权限能覆盖。
pub fn permits_direct(
    permissions: &[Permission],
    program: &str,
    args: &[String],
    windows: bool,
) -> bool {
    let plain =
        !program.is_empty() && references(program).all(|(_, reference)| reference.is_none());
    if covered(permissions, windows, || plain.then(|| program.to_owned())) {
        return true;
    }
    invocations(permissions, program, windows).any(|start| args.starts_with(start))
}

/// 返回程序与 `program` 相同的各项启动方式权限要求的参数开头。
pub(super) fn invocations<'a>(
    permissions: &'a [Permission],
    program: &'a str,
    windows: bool,
) -> impl Iterator<Item = &'a [String]> {
    let plain =
        !program.is_empty() && references(program).all(|(_, reference)| reference.is_none());
    permissions.iter().filter_map(move |permission| {
        let Permission::Invocation {
            command,
            args: start,
        } = permission
        else {
            return None;
        };
        let same_program = if command.starts_with(PLUGIN_DIR) {
            command == program
        } else {
            plain
                && covered(&[Permission::Program(command.clone())], windows, || {
                    Some(program.to_owned())
                })
        };
        same_program.then_some(start.as_slice())
    })
}

fn covered(
    permissions: &[Permission],
    windows: bool,
    program: impl FnOnce() -> Option<String>,
) -> bool {
    if permissions.contains(&Permission::Process) {
        return true;
    }
    let Some(program) = program() else {
        return false;
    };
    // 程序名权限只覆盖按 `PATH` 查找的程序名。写成路径的程序可能是插件或项目自带的文件。
    if program.is_empty() || program.contains(['/', '\\']) || (windows && program.contains(':')) {
        return false;
    }
    permissions.iter().any(|permission| {
        let Permission::Program(name) = permission else {
            return false;
        };
        if windows {
            windows_program(&program).eq_ignore_ascii_case(&windows_program(name))
        } else {
            program == *name
        }
    })
}

#[cfg(test)]
#[test]
fn plugin_dir_only_reports_disallowed_variable_after_multibyte_prefix() {
    let err = plugin_dir_only("中${plugin:dir}/${file:path}").unwrap_err();
    assert!(matches!(err.reason, Reason::PermissionVariable(ref v) if v == "${file:path}"));
}
