//! 拆分不经过 shell 的命令行。

use std::path::Path;

use winc_i18n::t;

/// 把命令按空白拆成参数列表，不经过 shell。
///
/// 单引号内的字符原样保留，双引号内 `\"` 和 `\\` 是转义，引号之外、位于参数开头的 `~/`
/// 替换为 `home`（`home` 为 `None` 时保留 `~`）。
///
/// # Errors
///
/// 单引号或双引号没有配对时返回错误说明。
pub fn split_tool_command(command: &str, home: Option<&Path>) -> Result<Vec<String>, String> {
    let mut args = Vec::new();
    let mut current: Option<String> = None;
    let mut chars = command.chars().peekable();

    while let Some(c) = chars.next() {
        match c {
            c if c.is_whitespace() => {
                if let Some(arg) = current.take() {
                    args.push(arg);
                }
            }
            '\'' => {
                let arg = current.get_or_insert_with(String::new);
                loop {
                    match chars.next() {
                        Some('\'') => break,
                        Some(c) => arg.push(c),
                        None => return Err(t!("format-command-unclosed-single-quote").to_owned()),
                    }
                }
            }
            '"' => {
                let arg = current.get_or_insert_with(String::new);
                loop {
                    match chars.next() {
                        Some('"') => break,
                        Some('\\') if matches!(chars.peek(), Some('"' | '\\')) => {
                            arg.extend(chars.next());
                        }
                        Some(c) => arg.push(c),
                        None => return Err(t!("format-command-unclosed-double-quote").to_owned()),
                    }
                }
            }
            '~' if current.is_none() && chars.peek() == Some(&'/') => {
                let arg = current.insert(String::new());
                match home {
                    Some(home) => arg.push_str(&home.to_string_lossy()),
                    None => arg.push('~'),
                }
            }
            c => current.get_or_insert_with(String::new).push(c),
        }
    }

    args.extend(current);
    Ok(args)
}
