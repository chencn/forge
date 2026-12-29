//! 命令行中的插件编写工具：`winc plugin new` 生成新插件，`winc plugin check` 检查插件目录，
//! `winc plugin pack` 打包插件，`winc plugin import-vscode` 把 VS Code 扩展转换为插件。
//!
//! 它们都在创建窗口之前运行，按开发插件的加载过程读取目录，结果按系统语言输出。

use std::io::Write;

use crate::cli::plugin::Command;

mod check;
mod new;
mod pack;
mod vscode;

/// 清单诊断和命令行检查使用相同的内置命令及编辑区作用范围。
pub(in crate::app) fn check_manifest(text: &str) -> Vec<winc_config::plugin::authoring::Problem> {
    use winc_keymap::Action;
    winc_config::plugin::authoring::check_with(
        text,
        winc_version::VERSION,
        &|id| Action::from_id(id).is_some(),
        &|id| Action::editor_step(id).is_some(),
    )
}

/// 没有错误时的退出码。
const EXIT_OK: i32 = 0;
/// 插件有错误或无法写出结果时的退出码。
const EXIT_FAILED: i32 = 1;
/// 插件目录或扩展目录无法读取、输出目录不为空时的退出码。
const EXIT_UNREADABLE: i32 = 2;

/// 执行 `winc plugin` 子命令，结果写到 `out`，无法继续的原因写到 `err`，返回进程的退出码。
pub(crate) fn run_command(command: &Command, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let code = match command {
        Command::Help => {
            let _ = writeln!(out, "{}", crate::cli::usage());
            EXIT_OK
        }
        Command::New { id, output, code } => new::run(id, output.as_deref(), *code, out, err),
        Command::Check { folder } => check::run(folder.as_deref(), out, err),
        Command::Pack { folder, output } => {
            pack::run(folder.as_deref(), output.as_deref(), out, err)
        }
        Command::ImportVscode { folder, output } => {
            vscode::run(folder, output.as_deref(), out, err)
        }
    };
    let _ = out.flush();
    let _ = err.flush();
    code
}
