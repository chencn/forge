//! `winc plugin <命令>` 的解析：`new` 生成新的插件目录，`check` 检查插件目录，`pack` 检查后
//! 打包为可安装的压缩包，`import-vscode` 把 VS Code 扩展中的声明式内容转换为新的插件目录。
//!
//! 第一个参数是 `plugin` 且第二个参数是已知的命令或 `-h`、`--help` 时按子命令处理。当前目录中
//! 没有名为 `plugin` 的文件或目录时，`plugin` 之后缺少命令或命令无法识别也按子命令报告错误。
//! 其余情况仍按要打开的目录和文件处理。

use std::ffi::OsString;
use std::path::PathBuf;

use winc_i18n::t;

/// `winc plugin` 的子命令及其参数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// 显示用法。
    Help,
    /// 按插件标识生成新的插件目录，再检查生成结果。
    New {
        /// 新插件的标识。
        id: String,
        /// `-o`、`--output` 指定的插件目录，未给出时为当前目录中以标识命名的目录。
        output: Option<PathBuf>,
        /// 是否给出了 `--code`：生成带页面和 Python 主进程的代码插件。
        code: bool,
    },
    /// 检查插件目录并列出问题。
    Check {
        /// 插件目录，未给出时为当前目录。
        folder: Option<PathBuf>,
    },
    /// 检查插件目录，没有错误时打包为压缩包。
    Pack {
        /// 插件目录，未给出时为当前目录。
        folder: Option<PathBuf>,
        /// `-o`、`--output` 指定的压缩包路径，未给出时为当前目录中的 `<id>-<version>.zip`。
        output: Option<PathBuf>,
    },
    /// 把 VS Code 扩展目录转换为新的插件目录，再检查转换结果。
    ImportVscode {
        /// VS Code 扩展目录。
        folder: PathBuf,
        /// `-o`、`--output` 指定的输出目录，未给出时为当前目录中的 `<发布者>.<名称>-winc`。
        output: Option<PathBuf>,
    },
}

/// 子命令的种类。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verb {
    New,
    Check,
    Pack,
    ImportVscode,
}

impl Verb {
    /// 按命令名查找子命令。
    fn named(name: &str) -> Option<Self> {
        match name {
            "new" => Some(Self::New),
            "check" => Some(Self::Check),
            "pack" => Some(Self::Pack),
            "import-vscode" => Some(Self::ImportVscode),
            _ => None,
        }
    }

    /// 是否接受 `-o`、`--output`。
    fn has_output(self) -> bool {
        matches!(self, Self::New | Self::Pack | Self::ImportVscode)
    }
}

/// 解析命令行参数（不含程序名）。不是 `winc plugin` 子命令时返回 `None`。
///
/// # Errors
///
/// 缺少命令、命令无法识别、出现无法识别的选项、多于一个目录、`-o` 之后缺少文件名、`new` 缺少
/// 插件标识或标识无效、`import-vscode` 缺少扩展目录时，返回面向用户的错误说明（含用法）。
pub fn parse(args: impl IntoIterator<Item = OsString>) -> Option<Result<Command, String>> {
    let mut args = args.into_iter();
    if args.next()? != "plugin" {
        return None;
    }
    let rest: Vec<OsString> = args.collect();
    let name = rest.first().map(|arg| arg.to_string_lossy());
    let known = name
        .as_deref()
        .is_some_and(|name| Verb::named(name).is_some() || matches!(name, "-h" | "--help"));
    if !known && winc_backend::fs::exists("plugin") {
        return None;
    }
    let Some(name) = name else {
        return Some(Err(with_usage(t!("cmd-cli-plugin-needs-command"))));
    };
    if matches!(name.as_ref(), "-h" | "--help") {
        return Some(Ok(Command::Help));
    }
    let Some(verb) = Verb::named(&name) else {
        let message = t!("cmd-cli-plugin-unknown-command", command = name.as_ref());
        return Some(Err(with_usage(&message)));
    };
    Some(parse_verb(verb, &rest[1..]))
}

/// 解析子命令 `verb` 之后的参数。
fn parse_verb(verb: Verb, args: &[OsString]) -> Result<Command, String> {
    let mut folder = None;
    let mut output = None;
    let mut code = false;
    let mut options = true;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if options {
            match arg.to_str() {
                Some("--") => {
                    options = false;
                    continue;
                }
                Some("-h" | "--help") => return Ok(Command::Help),
                Some("-o" | "--output") if verb.has_output() => {
                    let Some(file) = args.next() else {
                        return Err(with_usage(t!("cmd-cli-plugin-output-needs-file")));
                    };
                    output = Some(PathBuf::from(file));
                    continue;
                }
                Some("--code") if verb == Verb::New => {
                    code = true;
                    continue;
                }
                Some(flag) if flag.starts_with('-') => {
                    return Err(with_usage(&t!("cmd-cli-unknown-option", flag = flag)));
                }
                _ => {}
            }
        }
        if folder.is_some() {
            let arg = arg.to_string_lossy();
            let message = match verb {
                Verb::New => t!("cmd-cli-plugin-new-extra-argument", arg = arg.as_ref()),
                _ => t!("cmd-cli-plugin-extra-argument", arg = arg.as_ref()),
            };
            return Err(with_usage(&message));
        }
        folder = Some(PathBuf::from(arg));
    }
    Ok(match verb {
        Verb::New => {
            let id = folder.ok_or_else(|| with_usage(t!("cmd-cli-plugin-new-needs-id")))?;
            let id = id.to_string_lossy().into_owned();
            if !winc_config::plugin::valid_id(&id) {
                return Err(with_usage(&t!("cmd-cli-plugin-new-invalid-id", id = id)));
            }
            Command::New { id, output, code }
        }
        Verb::Check => Command::Check { folder },
        Verb::Pack => Command::Pack { folder, output },
        Verb::ImportVscode => Command::ImportVscode {
            folder: folder.ok_or_else(|| with_usage(t!("cmd-cli-plugin-import-needs-folder")))?,
            output,
        },
    })
}

/// 在错误说明之后附上用法。
fn with_usage(message: &str) -> String {
    format!("{message}\n\n{}", super::usage())
}
