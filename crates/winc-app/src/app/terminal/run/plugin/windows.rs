//! Windows 插件命令的程序名在交给 shell 前固定扩展名。

use super::*;

pub(super) fn command(line: &str, kind: ShellKind, approved: Option<&str>) -> Option<String> {
    let line = line.trim_start();
    let line = match kind {
        ShellKind::PowerShell => line
            .strip_prefix('&')
            .filter(|tail| tail.starts_with(char::is_whitespace))
            .map_or(line, str::trim_start),
        ShellKind::Nu => line.strip_prefix('^').unwrap_or(line),
        _ => line,
    };
    let (program, tail) = if let Some(delimiter @ ('\'' | '"')) = line.chars().next() {
        let (program, tail) = line[1..].split_once(delimiter)?;
        if !tail.is_empty() && !tail.starts_with(char::is_whitespace) {
            return None;
        }
        (program, tail)
    } else {
        let end = line
            .find(|c: char| c.is_whitespace() || "&|;<>".contains(c))
            .unwrap_or(line.len());
        line.split_at(end)
    };
    if program.is_empty()
        || program
            .chars()
            .any(|c| c.is_control() || "$\x60%!\"'<>|?*^".contains(c))
        || approved.is_some_and(|approved| approved != program)
    {
        return None;
    }
    Some(invoke(program, tail, kind))
}

/// 返回不经 shell 解释、直接启动的程序 `program` 在 `kind` 中的写法。值无法原样写出时返回
/// `None`。
pub(super) fn direct(program: &str, kind: ShellKind) -> Option<String> {
    let unsafe_char = |c: char| c.is_control() || (kind == ShellKind::Cmd && "%!\"".contains(c));
    if program.is_empty() || program.chars().any(unsafe_char) {
        return None;
    }
    Some(invoke(program, "", kind))
}

/// 返回以补全扩展名后的程序 `program` 开头、后接 `tail` 的命令行。
fn invoke(program: &str, tail: &str, kind: ShellKind) -> String {
    let program = winc_config::plugin::windows_program(program);
    match kind {
        ShellKind::PowerShell => {
            let literal = quoted(&program, kind);
            let missing = t!("format-tool-not-found", tool = program.as_ref());
            let missing = quoted(&missing, kind);
            format!("& $( {LOOKUP} {literal} {missing} ){tail}")
        }
        // 程序名一律加双引号：cmd 在未加引号的程序名中把逗号、等号和分号当作分隔符。
        ShellKind::Cmd => format!("\"{program}\"{tail}"),
        ShellKind::Nu => format!("^{}{tail}", quoted(&program, kind)),
        _ => format!("{}{tail}", quoted(&program, kind)),
    }
}

// 使用完整路径调用程序，以免同名的函数、别名或脚本改变实际运行的文件。找不到时直接写标准错误：
// 标准错误被接走时 PowerShell 自己的错误会写成 CLIXML。
const LOOKUP: &str = concat!(
    "& { param($n, $missing) ",
    "if ($n -match '[/\\\\:]') { ",
    "$p = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($n); ",
    "if ([IO.File]::Exists($p)) { return $p } ",
    "} else { foreach ($d in $env:PATH -split ';') { ",
    r#"$d = $d.Trim('"'); "#,
    "if ($d -notmatch '^(?:[A-Za-z]:[/\\\\]|[/\\\\]{2})') { continue } ",
    "$p = [IO.Path]::Combine($d, $n); ",
    "if ([IO.File]::Exists($p)) { return $p } ",
    "} }; [Console]::Error.WriteLine($missing); exit 1 }"
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_shell_uses_the_approved_file_and_preserves_the_tail() {
        let line = r#"  "C:\Program Files\zls" "two words" 'a "quote"'"#;
        let rewritten =
            command(line, ShellKind::PowerShell, Some(r"C:\Program Files\zls")).unwrap();
        assert!(rewritten.contains(r#"'C:\Program Files\zls.exe' "#));
        assert!(rewritten.ends_with(r#" "two words" 'a "quote"'"#));

        let cmd = command(
            r#"prettier.cmd "two words""#,
            ShellKind::Cmd,
            Some("prettier.cmd"),
        );
        assert_eq!(cmd.as_deref(), Some(r#""prettier.cmd" "two words""#));
        assert_eq!(
            command("zls", ShellKind::Cmd, Some("zls")).as_deref(),
            Some(r#""zls.exe""#)
        );
        assert!(command("zls.cmd", ShellKind::PowerShell, Some("zls")).is_none());
    }
}
