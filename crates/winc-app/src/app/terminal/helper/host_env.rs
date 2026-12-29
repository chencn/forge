//! 远端终端的环境变量：用户为那台主机设置的变量（见 `winc_backend::remote::env`）写进交给 `ssh`
//! 的远端命令，由那里的 shell 设置。运行配置自己的变量接在其后，同名时后者生效。

use winc_backend::Target;
use winc_backend::remote::{self, PATH_REFERENCE};
use winc_pty::scripts::single_quoted;

/// 在远端交互终端命令 `start`（以 `exec ` 开头，由 POSIX 写法的 shell 或 csh、fish 解释）中加上
/// 真彩色声明（`COLORTERM=truecolor`）及主机 `target` 的变量：改为经 `env` 设置变量后再运行原来的
/// 程序。用户为该主机显式配置了 `COLORTERM` 时以用户配置为准。
pub(in crate::app::terminal) fn with_posix_env(start: String, target: &Target) -> String {
    let words = posix_env_words(target, &[], true);
    match start.strip_prefix("exec ") {
        Some(rest) if !words.is_empty() => format!("exec env{words} {rest}"),
        _ => start,
    }
}

/// 返回交给 `env` 的各个 `名=值` 参数，每个前面有一个空格：交互终端（`tty` 为真）且未显式覆盖时
/// 先设 `COLORTERM=truecolor`，再是主机 `target` 的变量，最后是 `extra` 中的变量（每项是变量名和
/// 值），`env` 按顺序设置，同名时后者生效。没有变量时为空。
///
/// 每个变量写成一个单引号括起的 `名=值`。主机的 `PATH` 的值中的 `$PATH` 留在引号之外的双引号
/// 里，由那台主机的 shell 展开为它原有的 `PATH`。`extra` 的值按字面传递。以 `-` 开头的变量名
/// 会被 `env` 当作选项，略过。
pub(in crate::app::terminal) fn posix_env_words(
    target: &Target,
    extra: &[(String, String)],
    tty: bool,
) -> String {
    posix_words(&remote::env(target), extra, tty)
}

/// 同 [`posix_env_words`]，主机的变量由 `host` 给出。
pub(in crate::app::terminal) fn posix_words(
    host: &[(String, String)],
    extra: &[(String, String)],
    tty: bool,
) -> String {
    let mut words = String::new();
    if tty
        && !host
            .iter()
            .chain(extra)
            .any(|(name, _)| name == "COLORTERM")
    {
        words.push(' ');
        words.push_str(&single_quoted("COLORTERM=truecolor"));
    }
    for (name, value) in host {
        if name.starts_with('-') {
            continue;
        }
        let text = format!("{name}={value}");
        let quoted: Vec<String> = match name.as_str() {
            "PATH" => text.split(PATH_REFERENCE).map(single_quoted).collect(),
            _ => vec![single_quoted(&text)],
        };
        words.push(' ');
        words.push_str(&quoted.join("\"$PATH\""));
    }
    for (name, value) in extra.iter().filter(|(name, _)| !name.starts_with('-')) {
        words.push(' ');
        words.push_str(&single_quoted(&format!("{name}={value}")));
    }
    words
}

/// 返回在登录 shell 为 PowerShell 的 Windows 主机 `target` 上设置变量的语句，接在远端命令之前：
/// 先是主机的变量，再是 `extra` 中的变量（变量名和值），同名时后者生效。没有变量时为空。
///
/// 值包在单引号里，其中的单引号写成两个。主机的 `PATH` 中的 `$PATH` 换成 `$env:PATH`，主机的
/// 变量名只接受字母、数字和 `_`。`extra` 的变量名写成 `${env:名}`，其中的 `{`、`}` 和反引号前
/// 加反引号。
pub(in crate::app::terminal) fn powershell_env(
    target: &Target,
    extra: &[(String, String)],
    tty: bool,
) -> String {
    let quote = |text: &str| format!("'{}'", super::super::run::powershell_single(text));
    let host = remote::env(target);
    let mut line = String::new();
    if tty
        && !host
            .iter()
            .chain(extra)
            .any(|(name, _)| name.eq_ignore_ascii_case("COLORTERM"))
    {
        line.push_str("$env:COLORTERM = 'truecolor'; ");
    }
    for (name, value) in host {
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            continue;
        }
        let value = match name.eq_ignore_ascii_case("PATH") {
            true => (value.split(PATH_REFERENCE).map(quote))
                .collect::<Vec<_>>()
                .join(" + $env:PATH + "),
            false => quote(&value),
        };
        line.push_str(&format!("$env:{name} = {value}; "));
    }
    for (name, value) in extra {
        let mut escaped = String::new();
        for c in name.chars() {
            if matches!(c, '{' | '}' | '`') {
                escaped.push('`');
            }
            escaped.push(c);
        }
        line.push_str(&format!("${{env:{escaped}}} = {}; ", quote(value)));
    }
    line
}
