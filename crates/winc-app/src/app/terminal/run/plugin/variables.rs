//! 展开插件命令的设置值、文件路径和项目路径。

use winc_config::plugin::{ShellSpot, shell_spots, whole_reference};

use super::*;

/// 插件命令无法展开的原因。
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Unresolved {
    /// 引用没有可用的值，内容为引用的写法，例如 `${file:path}`。
    Missing(String),
    /// 值无法在所用的 shell 中原样写出，内容为引用或参数的写法。
    Unsafe(String),
    /// 工作目录不符合路径规则，内容为替换后的写法。
    Cwd(String),
}

impl Unresolved {
    /// 返回向用户说明原因的提示。
    pub(super) fn message(&self) -> String {
        match self {
            Unresolved::Missing(name) => {
                t!("settings-plugin-command-missing", name = name.as_str())
            }
            Unresolved::Unsafe(name) => t!("settings-plugin-command-unsafe", name = name.as_str()),
            Unresolved::Cwd(cwd) => t!("settings-plugin-command-cwd", cwd = cwd.as_str()),
        }
        .to_owned()
    }
}

/// 展开运行配置。`shell` 为假时 `command` 是一个程序，展开后不加引号。`spawned` 表示程序由
/// Winc 直接启动，参数不经 shell 传递。
///
/// `items` 给出引用单独构成 `args` 中一项或 shell 命令行中一个词时代入的参数，返回 `None` 时
/// 按 `get` 给出的文字代入。只能作为整个参数引用的值，`get` 返回 `None`。
pub(super) fn resolve<'a, 'b>(
    (run, shell, spawned): (&RunConfig, bool, bool),
    base: &Path,
    kind: ShellKind,
    (mut get, mut items): (
        impl FnMut(Reference<'_>) -> Option<String>,
        impl FnMut(Reference<'_>) -> Option<Vec<String>>,
    ),
    (file_dir, root, plugin_dir): (Option<&Path>, Option<&Path>, Option<&Path>),
    targets: impl Iterator<Item = &'b Path> + Clone,
    mut folder: impl FnMut(Reference<'_>) -> Option<&'a Path>,
) -> Result<RunConfig, Unresolved> {
    let missing = |name: &str| Unresolved::Missing(name.to_owned());
    let mut config = run.clone();
    config.command = if shell {
        shell_command(&run.command, kind, (&mut get, &mut items), targets.clone())?
    } else {
        substitute_named(&run.command, &mut get)?
    };
    config.args.clear();
    for argument in &run.args {
        let variable = match argument.as_str() {
            "${files:paths}" => Some(ContextVariable::FilesPaths),
            "${files:names}" => Some(ContextVariable::FilesNames),
            _ => None,
        };
        let values = if let Some(variable) = variable {
            target_values(variable, targets.clone()).ok_or_else(|| missing(argument))?
        } else if let Some(values) = whole_reference(argument).and_then(&mut items) {
            values
        } else {
            vec![substitute_named(argument, &mut get)?]
        };
        if kind == ShellKind::Cmd && !values.iter().all(|value| safe_cmd_argument(value)) {
            return Err(Unresolved::Unsafe(argument.clone()));
        }
        let referenced = || winc_config::plugin::references(argument).any(|(_, r)| r.is_some());
        if kind == ShellKind::PowerShell
            && !spawned
            && referenced()
            && !values.iter().all(|value| safe_powershell_argument(value))
        {
            return Err(Unresolved::Unsafe(argument.clone()));
        }
        config.args.extend(values);
    }
    for (_, value) in &mut config.env {
        *value = substitute_named(value, &mut get)?;
    }
    if let Some(cwd) = &run.cwd {
        let invalid = |tail: &str| Unresolved::Cwd(tail.to_owned());
        let (anchor, tail) = if let Some(tail) = cwd.strip_prefix("${file:dir}") {
            let anchor = file_dir.ok_or_else(|| missing("${file:dir}"))?;
            (anchor, anchored_tail(tail).ok_or_else(|| invalid(cwd))?)
        } else if let Some(tail) = cwd.strip_prefix("${project:root}") {
            let anchor = root.ok_or_else(|| missing("${project:root}"))?;
            (anchor, anchored_tail(tail).ok_or_else(|| invalid(cwd))?)
        } else if let Some(tail) = cwd.strip_prefix("${plugin:dir}") {
            let anchor = plugin_dir.ok_or_else(|| missing("${plugin:dir}"))?;
            (anchor, anchored_tail(tail).ok_or_else(|| invalid(cwd))?)
        } else if let Some((folder, tail)) = cwd_anchor(cwd, &mut folder) {
            (folder, anchored_tail(tail).ok_or_else(|| invalid(cwd))?)
        } else {
            (base, cwd.as_str())
        };
        let tail = substitute_named(tail, &mut get)?;
        let dir = if tail == "." {
            anchor.to_path_buf()
        } else {
            relative_path(&tail).ok_or_else(|| invalid(&tail))?;
            winc_backend::join(anchor, &tail)
        };
        config.cwd = Some(dir.to_str().ok_or_else(|| invalid(&tail))?.to_owned());
    }
    Ok(config)
}

/// 同 [`winc_config::plugin::references`]，变量另附写法，例如 `${setting:path}`。
fn named_references(text: &str) -> impl Iterator<Item = (&str, Option<(Reference<'_>, &str)>)> {
    let mut offset = 0;
    winc_config::plugin::references(text).map(move |(before, reference)| {
        offset += before.len();
        let reference = reference.map(|reference| {
            let rest = &text[offset..];
            let name = &rest[..rest.find('}').map_or(rest.len(), |end| end + 1)];
            offset += name.len();
            (reference, name)
        });
        (before, reference)
    })
}

/// 同 [`substitute`]，变量没有值时返回写明该变量的错误。
fn substitute_named(
    text: &str,
    mut get: impl FnMut(Reference<'_>) -> Option<String>,
) -> Result<String, Unresolved> {
    let mut output = String::with_capacity(text.len());
    for (before, reference) in named_references(text) {
        output.push_str(before);
        if let Some((reference, name)) = reference {
            let value = get(reference).ok_or_else(|| Unresolved::Missing(name.to_owned()))?;
            output.push_str(&value);
        }
    }
    Ok(output)
}

/// 返回以输入或 `${file:nearest:<name>}` 开头的工作目录所指的目录和其后的部分。
fn cwd_anchor<'a, 'b>(
    cwd: &'b str,
    folder: &mut impl FnMut(Reference<'_>) -> Option<&'a Path>,
) -> Option<(&'a Path, &'b str)> {
    let (before, reference) = winc_config::plugin::references(cwd).next()?;
    let reference = reference.filter(|_| before.is_empty())?;
    if !matches!(reference, Reference::Input(_) | Reference::Nearest(_)) {
        return None;
    }
    let tail = &cwd[cwd.find('}')? + 1..];
    Some((folder(reference)?, tail))
}

fn anchored_tail(tail: &str) -> Option<&str> {
    if tail.is_empty() {
        Some(".")
    } else {
        tail.strip_prefix('/')
    }
}

fn safe_cmd_argument(text: &str) -> bool {
    !text.contains(['%', '!', '"', '\r', '\n'])
}

/// 引用变量的值能否经 PowerShell 原样传给外部程序。Windows PowerShell 5.1 与 PowerShell 7 中
/// 的 `.cmd`、`.bat` 按旧规则传参：含空白的参数直接加上双引号，不转义其中的 `"` 和结尾的 `\`，
/// 空字符串被丢掉，这三种值都会改变程序收到的参数。
fn safe_powershell_value(text: &str) -> bool {
    !text.contains('"') && !(text.ends_with('\\') && text.contains(char::is_whitespace))
}

/// 同 [`safe_powershell_value`]，参数还不能为空。
fn safe_powershell_argument(text: &str) -> bool {
    !text.is_empty() && safe_powershell_value(text)
}

fn target_values<'a>(
    variable: ContextVariable,
    targets: impl Iterator<Item = &'a Path>,
) -> Option<Vec<String>> {
    let values: Vec<_> = match variable {
        ContextVariable::FilesPaths => targets.map(native_path).collect::<Option<_>>()?,
        ContextVariable::FilesNames => targets
            .map(|path| winc_editor::file_name(path).map(std::borrow::Cow::into_owned))
            .collect::<Option<_>>()?,
        _ => return None,
    };
    (!values.is_empty()).then_some(values)
}

/// 展开交给 shell 的命令行。单独构成一个词的引用有 `items` 时代入其中各项，每项一个词，没有
/// 任何一项时去掉这个词。
fn shell_command<'a>(
    text: &str,
    kind: ShellKind,
    (mut get, mut items): (
        impl FnMut(Reference<'_>) -> Option<String>,
        impl FnMut(Reference<'_>) -> Option<Vec<String>>,
    ),
    targets: impl Iterator<Item = &'a Path> + Clone,
) -> Result<String, Unresolved> {
    let mut result = String::with_capacity(text.len());
    // 清单加载时已经检查过命令行，这里再确认一次。命令提示符不把单引号当作引号，
    // `%`、`!` 和 `^` 也另有读法。
    let mut spots = shell_spots(text).map(Vec::into_iter);
    let unquoted = kind == ShellKind::Cmd && text.contains(['\'', '%', '!', '^']);
    for (before, reference) in named_references(text) {
        result.push_str(before);
        if let Some((reference, name)) = reference {
            let unsafe_value = || Unresolved::Unsafe(name.to_owned());
            let ShellSpot { delimiter, word } = spots
                .as_mut()
                .and_then(Iterator::next)
                .filter(|_| !unquoted)
                .ok_or_else(unsafe_value)?;
            if let Some(values) = items(reference) {
                if word {
                    for (index, value) in values.iter().enumerate() {
                        if index != 0 {
                            result.push(' ');
                        }
                        push_shell_value(&mut result, value, kind, None)
                            .ok_or_else(unsafe_value)?;
                    }
                    continue;
                }
                let value = get(reference).ok_or_else(unsafe_value)?;
                push_shell_value(&mut result, &value, kind, delimiter).ok_or_else(unsafe_value)?;
                continue;
            }
            let missing = || Unresolved::Missing(name.to_owned());
            if let Reference::Context(
                variable @ (ContextVariable::FilesPaths | ContextVariable::FilesNames),
            ) = reference
            {
                let values = target_values(variable, targets.clone()).ok_or_else(missing)?;
                for (index, value) in values.iter().enumerate() {
                    if index != 0 {
                        result.extend(delimiter);
                        result.push(' ');
                        result.extend(delimiter);
                    }
                    push_shell_value(&mut result, value, kind, delimiter)
                        .ok_or_else(unsafe_value)?;
                }
            } else {
                let value = get(reference).ok_or_else(missing)?;
                push_shell_value(&mut result, &value, kind, delimiter).ok_or_else(unsafe_value)?;
            }
        }
    }
    // PowerShell 和 Nushell 中以引号开头的第一个词前加调用运算符（`&`、`^`），使它作为程序运行。
    let head = result.trim_start();
    let call = match head.chars().next() {
        Some('\'' | '"' | '\u{2018}'..='\u{201e}') if kind == ShellKind::PowerShell => "& ",
        Some('\'' | '"') if kind == ShellKind::Nu => "^",
        _ => "",
    };
    result.insert_str(result.len() - head.len(), call);
    Ok(result)
}

fn push_shell_value(
    result: &mut String,
    value: &str,
    kind: ShellKind,
    delimiter: Option<char>,
) -> Option<()> {
    match (kind, delimiter) {
        (ShellKind::Cmd, _) if !safe_cmd_argument(value) => return None,
        (ShellKind::PowerShell, _) if !safe_powershell_value(value) => return None,
        (ShellKind::Cmd, Some(_)) => result.push_str(&msvcrt_quoted(value)),
        (ShellKind::Cmd, None) => {
            result.push('"');
            result.push_str(&msvcrt_quoted(value));
            result.push('"');
        }
        (ShellKind::Nu, Some('"')) => result.push_str(&nu_double(value)),
        (ShellKind::Nu, Some(delimiter)) if value.contains(delimiter) => return None,
        (ShellKind::Nu, Some(_)) => result.push_str(value),
        (_, Some('"')) => {
            let escape = if kind == ShellKind::PowerShell {
                '`'
            } else {
                '\\'
            };
            for c in value.chars() {
                if c == escape
                    || matches!(c, '"' | '$')
                    || c == '`' && kind != ShellKind::Fish
                    || kind == ShellKind::PowerShell && matches!(c, '\u{201c}'..='\u{201f}')
                {
                    result.push(escape);
                }
                result.push(c);
            }
        }
        (ShellKind::PowerShell, Some('\'')) => result.push_str(&powershell_single(value)),
        (ShellKind::Fish, Some('\'')) => result.push_str(&fish_single(value)),
        (_, Some('\'')) => result.push_str(&value.replace('\'', r"'\''")),
        _ => result.push_str(&quoted(value, kind)),
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 所有引用都按文字代入。
    fn text(_: Reference<'_>) -> Option<Vec<String>> {
        None
    }

    #[test]
    fn settings_and_file_variables_preserve_arguments() {
        let setting = "a \"quote\" 'back' \\slash";
        let file = "/work/with space/o'brien.md";
        let get = |reference: Reference<'_>| match reference {
            Reference::Setting("label") => Some(setting.to_owned()),
            Reference::Context(ContextVariable::FilePath) => Some(file.to_owned()),
            _ => None,
        };
        let source = r#"tool --label=${setting:label} ${file:path} $HOME"#;
        let shell =
            shell_command(source, ShellKind::Posix, (get, text), std::iter::empty()).unwrap();
        let expected = format!(
            "tool --label={} {} $HOME",
            quoted(setting, ShellKind::Posix),
            quoted(file, ShellKind::Posix)
        );
        assert_eq!(shell, expected);
        assert_eq!(
            shell_command(
                source,
                ShellKind::Posix,
                (
                    |reference| {
                        if matches!(reference, Reference::Context(_)) {
                            None
                        } else {
                            get(reference)
                        }
                    },
                    text
                ),
                std::iter::empty()
            ),
            Err(Unresolved::Missing("${file:path}".into()))
        );
        let original = r#"tool --label="${setting:label}""#;
        let tool =
            winc_config::plugin::tool_command(original, |_| Some(setting.to_owned())).unwrap();
        assert_eq!(
            winc_config::split_tool_command(&tool, None).unwrap(),
            ["tool", &format!("--label={setting}")]
        );

        let base = Path::new("/project");
        let run = RunConfig {
            name: "Export".into(),
            command: source.into(),
            args: vec!["${file:path}".into()],
            cwd: Some("${file:dir}/out".into()),
            env: vec![("LABEL".into(), "${setting:label}".into())],
            ..RunConfig::default()
        };
        let dir = Path::new("/work/with space");
        let resolved = resolve(
            (&run, true, false),
            base,
            ShellKind::Posix,
            (get, text),
            (Some(dir), Some(base), None),
            std::iter::empty(),
            |_| None,
        )
        .unwrap();
        assert_eq!(resolved.args, [file]);
        assert_eq!(resolved.env, [("LABEL".to_owned(), setting.to_owned())]);
        assert_eq!(resolved.cwd.as_deref(), dir.join("out").to_str());
        let run = RunConfig {
            cwd: Some("${file:dir}/../out".into()),
            ..run
        };
        assert_eq!(
            resolve(
                (&run, true, false),
                base,
                ShellKind::Posix,
                (get, text),
                (Some(dir), Some(base), None),
                std::iter::empty(),
                |_| None
            ),
            Err(Unresolved::Cwd("../out".into()))
        );
    }

    #[cfg(unix)]
    #[test]
    fn accepted_positions_pass_hostile_values_to_sh_unchanged() {
        let value = "a b;$(echo x)`echo y`'\"\\|&>z";
        let get = |_: Reference<'_>| Some(value.to_owned());
        for line in [
            "printf %s ${file:path}",
            "printf %s \"${file:path}\"",
            "printf %s '${file:path}'",
        ] {
            let command =
                shell_command(line, ShellKind::Posix, (get, text), std::iter::empty()).unwrap();
            let output = std::process::Command::new("/bin/sh")
                .args(["-c", &command])
                .output()
                .unwrap();
            assert_eq!(String::from_utf8_lossy(&output.stdout), value, "{line}");
        }
    }

    #[test]
    fn powershell_runs_a_quoted_first_word_as_a_program() {
        let get = |_: Reference<'_>| Some("/opt/my tool".to_owned());
        let run =
            |line| shell_command(line, ShellKind::PowerShell, (get, text), std::iter::empty());
        assert_eq!(run("${setting:p} -x").unwrap(), "& '/opt/my tool' -x");
        assert_eq!(
            run(r#" "${setting:p}" -x"#).unwrap(),
            r#" & "/opt/my tool" -x"#
        );
        assert_eq!(run("'/opt/b c' -x").unwrap(), "& '/opt/b c' -x");
        assert_eq!(run("tool '${setting:p}'").unwrap(), "tool '/opt/my tool'");
    }

    #[test]
    fn fish_and_nushell_receive_the_exact_value() {
        let get = |_: Reference<'_>| Some(r#"it's "a\b$"#.to_owned());
        let run = |line, kind| shell_command(line, kind, (get, text), std::iter::empty());
        let fish = |text| run(text, ShellKind::Fish).unwrap();
        assert_eq!(fish("t ${file:path}"), r#"t 'it\'s "a\\b$'"#);
        assert_eq!(fish(r#"t "${file:path}""#), r#"t "it's \"a\\b\$""#);
        assert_eq!(fish("t '${file:path}'"), r#"t 'it\'s "a\\b$'"#);
        let nu = |text| run(text, ShellKind::Nu);
        assert_eq!(nu("t ${file:path}").unwrap(), r#"t "it's \"a\\b$""#);
        assert_eq!(nu(r#"t "${file:path}""#).unwrap(), r#"t "it's \"a\\b$""#);
        assert_eq!(
            nu("t '${file:path}'"),
            Err(Unresolved::Unsafe("${file:path}".into()))
        );
        assert_eq!(nu("${file:path} -x").unwrap(), r#"^"it's \"a\\b$" -x"#);
    }

    #[test]
    fn file_targets_expand_as_separate_shell_words_and_arguments() {
        let run = RunConfig {
            name: "Export".into(),
            command: "tool ${files:paths} \"${files:names}\"".into(),
            args: vec!["before".into(), "${files:paths}".into(), "after".into()],
            ..RunConfig::default()
        };
        let paths = [
            Path::new("/work/a file.txt"),
            Path::new("/work/o'brien.txt"),
        ];
        let resolved = resolve(
            (&run, true, false),
            Path::new("/work"),
            ShellKind::Posix,
            (|_| None, text),
            (None, None, None),
            paths.into_iter(),
            |_| None,
        )
        .unwrap();
        assert_eq!(
            resolved.command,
            "tool '/work/a file.txt' '/work/o'\\''brien.txt' \"a file.txt\" \"o'brien.txt\""
        );
        assert_eq!(
            resolved.args,
            ["before", "/work/a file.txt", "/work/o'brien.txt", "after"]
        );
    }

    #[test]
    fn whole_references_expand_to_separate_words_in_every_shell() {
        let items = |reference: Reference<'_>| match reference {
            Reference::Setting("opt") => Some(vec!["-O2".to_owned(), "it's x".to_owned()]),
            Reference::Input("off") => Some(Vec::new()),
            _ => None,
        };
        let get = |reference: Reference<'_>| match reference {
            Reference::Context(_) => Some("/a b/c.c".to_owned()),
            _ => None,
        };
        let line = "cc ${setting:opt} ${input:off} ${file:path}";
        for (kind, expected) in [
            (ShellKind::Posix, r"cc '-O2' 'it'\''s x'  '/a b/c.c'"),
            (ShellKind::Wsl, r"cc '-O2' 'it'\''s x'  '/a b/c.c'"),
            (ShellKind::Fish, r"cc '-O2' 'it\'s x'  '/a b/c.c'"),
            (ShellKind::Nu, r#"cc "-O2" "it's x"  "/a b/c.c""#),
            (ShellKind::PowerShell, "cc '-O2' 'it''s x'  '/a b/c.c'"),
            (ShellKind::Cmd, r#"cc "-O2" "it's x"  "/a b/c.c""#),
        ] {
            let command = shell_command(line, kind, (get, items), std::iter::empty());
            assert_eq!(command.as_deref(), Ok(expected), "{kind:?}");
        }
        let unsafe_opt = Err(Unresolved::Unsafe("${setting:opt}".into()));
        for line in [
            "cc -x${setting:opt}",
            r#"cc "${setting:opt}""#,
            r"cc \${setting:opt}",
        ] {
            let command = shell_command(line, ShellKind::Posix, (get, items), std::iter::empty());
            assert_eq!(command, unsafe_opt, "{line}");
        }
        let command = shell_command(
            "${input:off} cc",
            ShellKind::Posix,
            (get, items),
            std::iter::empty(),
        );
        assert_eq!(command.as_deref(), Ok(" cc"));

        let run = RunConfig {
            name: "Build".into(),
            command: "cc".into(),
            args: ["${setting:opt}", "${input:off}", "-x${file:path}"]
                .map(Into::into)
                .into(),
            ..RunConfig::default()
        };
        // 直接启动、写成 WSL 或 SSH 中 shell 的一个词，以及经 shell 运行时，展开的各项都是参数。
        for (shell, spawned, kind) in [
            (false, true, ShellKind::Posix),
            (false, false, ShellKind::Wsl),
            (false, false, ShellKind::PowerShell),
            (true, false, ShellKind::PowerShell),
        ] {
            let resolved = resolve(
                (&run, shell, spawned),
                Path::new("/work"),
                kind,
                (get, items),
                (None, None, None),
                std::iter::empty(),
                |_| None,
            );
            assert_eq!(resolved.unwrap().args, ["-O2", "it's x", "-x/a b/c.c"]);
        }
        let percent = |_: Reference<'_>| Some(vec!["%PATH%".to_owned()]);
        let resolved = resolve(
            (&run, true, false),
            Path::new("/work"),
            ShellKind::Cmd,
            (get, percent),
            (None, None, None),
            std::iter::empty(),
            |_| None,
        );
        assert_eq!(resolved, Err(Unresolved::Unsafe("${setting:opt}".into())));
        // 经 PowerShell 交给外部程序时，展开的参数同样不能含有双引号，直接启动时不受限制。
        let quote = |_: Reference<'_>| Some(vec![r#"a"b"#.to_owned()]);
        for spawned in [false, true] {
            let resolved = resolve(
                (&run, false, spawned),
                Path::new("/work"),
                ShellKind::PowerShell,
                (get, quote),
                (None, None, None),
                std::iter::empty(),
                |_| None,
            );
            let expected = [r#"a"b"#, r#"a"b"#, "-x/a b/c.c"];
            match spawned {
                false => assert_eq!(resolved, Err(Unresolved::Unsafe("${setting:opt}".into()))),
                true => assert_eq!(resolved.unwrap().args, expected),
            }
        }
    }

    /// 清单检查认为单独成词的引用，在每种 shell 中运行时都展开为几个词。检查不接受的写法在运行时
    /// 也不会被当作单独的词展开。
    #[test]
    fn whole_references_the_check_accepts_expand_in_every_shell() {
        let items = |reference: Reference<'_>| match reference {
            Reference::Setting("opt") => Some(vec!["-O2".to_owned(), "-g".to_owned()]),
            _ => None,
        };
        let get = |_: Reference<'_>| None;
        let kinds = [
            ShellKind::Posix,
            ShellKind::Wsl,
            ShellKind::Fish,
            ShellKind::Nu,
            ShellKind::PowerShell,
            ShellKind::Cmd,
        ];
        let unsafe_opt = Err(Unresolved::Unsafe("${setting:opt}".into()));
        for (line, accepted) in [
            ("cc ${setting:opt}", true),
            ("cc\t${setting:opt} x", true),
            (r#"cc "a b" ${setting:opt} 'c'"#, true),
            ("cc %s ${setting:opt} a^b !x", true),
            ("cc a${setting:opt}", false),
            ("cc ${setting:opt}b", false),
            ("cc a\u{a0}${setting:opt}", false),
            ("cc 'a ${setting:opt}'", false),
            (r#"cc "a ${setting:opt}""#, false),
        ] {
            assert_eq!(winc_config::plugin::shell_words(line), [accepted], "{line}");
            for kind in kinds {
                let command = shell_command(line, kind, (get, items), std::iter::empty());
                // 命令提示符另有读法的字符。
                let quoted = kind == ShellKind::Cmd && line.contains(['\'', '%', '!', '^']);
                assert_eq!(command.is_ok(), accepted && !quoted, "{line} {kind:?}");
            }
        }
        // 清单检查拒绝的写法没有位置信息，运行时同样拒绝。
        for line in [
            r"cc a\ ${setting:opt}",
            "cc a` ${setting:opt}",
            "cc ${setting:opt}\nnext",
            "cc ${setting:opt}\r\nnext",
            "cc \u{2018}a ${setting:opt}\u{2019}",
        ] {
            assert!(winc_config::plugin::shell_words(line).is_empty(), "{line}");
            for kind in kinds {
                let command = shell_command(line, kind, (get, items), std::iter::empty());
                assert_eq!(command, unsafe_opt, "{line} {kind:?}");
            }
        }
    }

    #[test]
    fn an_empty_choice_removes_whole_words_and_keeps_embedded_text() {
        let items = |_: Reference<'_>| Some(Vec::new());
        let get = |_: Reference<'_>| Some(String::new());
        let line = "cc ${setting:std} '${setting:std}' -x${setting:std}";
        let command = shell_command(line, ShellKind::Posix, (get, items), std::iter::empty());
        assert_eq!(command.as_deref(), Ok("cc  '' -x''"));
        let run = RunConfig {
            name: "Build".into(),
            command: "cc".into(),
            args: ["${setting:std}", "-std=${setting:std}"]
                .map(Into::into)
                .into(),
            ..RunConfig::default()
        };
        let resolved = resolve(
            (&run, false, false),
            Path::new("/work"),
            ShellKind::Cmd,
            (get, items),
            (None, None, None),
            std::iter::empty(),
            |_| None,
        );
        assert_eq!(resolved.unwrap().args, ["-std="]);
    }

    #[test]
    fn flags_expand_to_the_checked_options_in_every_shell() {
        let text = r#"{"id":"acme.cc","name":"CC","version":"1.0.0","winc":">=0.2.0",
            "contributes":{"settings":[{"key":"warn","title":"Warn","type":"flags",
            "default":["$(id) x","-Wall"],"options":["-Wall","$(id) x","-Werror"]}]}}"#;
        let plugin = winc_config::plugin::Plugin::parse(text, "0.2.500").unwrap();
        let warn = &plugin.settings[0];
        let none = winc_config::Json::Array(Vec::new());
        let items = |reference: Reference<'_>| match reference {
            Reference::Setting("warn") => warn.arguments(&warn.default),
            Reference::Input("none") => warn.arguments(&none),
            _ => None,
        };
        let get = |_: Reference<'_>| None;
        let line = "cc ${setting:warn} ${input:none} a.c";
        for (kind, expected) in [
            (ShellKind::Posix, "cc '-Wall' '$(id) x'  a.c"),
            (ShellKind::Wsl, "cc '-Wall' '$(id) x'  a.c"),
            (ShellKind::Fish, "cc '-Wall' '$(id) x'  a.c"),
            (ShellKind::Nu, r#"cc "-Wall" "$(id) x"  a.c"#),
            (ShellKind::PowerShell, "cc '-Wall' '$(id) x'  a.c"),
            (ShellKind::Cmd, r#"cc "-Wall" "$(id) x"  a.c"#),
        ] {
            let command = shell_command(line, kind, (get, items), std::iter::empty());
            assert_eq!(command.as_deref(), Ok(expected), "{kind:?}");
        }
        let run = RunConfig {
            name: "Build".into(),
            command: "cc".into(),
            args: ["${input:none}", "${setting:warn}", "a.c"]
                .map(Into::into)
                .into(),
            ..RunConfig::default()
        };
        for (shell, spawned, kind) in [
            (false, true, ShellKind::Posix),
            (false, false, ShellKind::Wsl),
            (false, true, ShellKind::Cmd),
            (true, false, ShellKind::PowerShell),
        ] {
            let resolved = resolve(
                (&run, shell, spawned),
                Path::new("/work"),
                kind,
                (get, items),
                (None, None, None),
                std::iter::empty(),
                |_| None,
            );
            assert_eq!(
                resolved.unwrap().args,
                ["-Wall", "$(id) x", "a.c"],
                "{kind:?}"
            );
        }
    }
}
