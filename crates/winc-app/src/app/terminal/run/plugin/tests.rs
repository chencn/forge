//! 插件命令的文件和选区变量。

use super::*;
use winc_config::Config;
use winc_editor::DocumentId;

#[test]
fn plugin_context_uses_clicked_file_folder_and_tab() {
    let dir = tempfile::tempdir().unwrap();
    let root = winc_config::files::canonicalize(dir.path()).unwrap();
    let folder = root.join("some.dir");
    let active = root.join("active.rs");
    let other = folder.join("other.txt");
    winc_backend::fs::create_dir_all(&folder).unwrap();
    winc_backend::fs::write(&active, b"one\ntwo\n").unwrap();
    winc_backend::fs::write(&other, b"other").unwrap();

    let mut editor = winc_editor::Editor::default();
    editor.workspace = Some(winc_editor::Workspace::open(&root).unwrap());
    let tab = editor.open(&other);
    editor.documents[tab].selection = winc_core::Selection::new(0, 2);
    let tab = editor.documents[tab].id;
    editor.open(&active);
    editor.active_mut().unwrap().selection = winc_core::Selection::new(4, 7);
    let mut app = App::for_test(editor, Config::default());

    for (target, path, parent, name, stem, line, selection) in [
        (
            PluginTarget::File(&active),
            &active,
            root.as_path(),
            "active.rs",
            "active",
            Some("2"),
            Some("two"),
        ),
        (
            PluginTarget::File(&other),
            &other,
            folder.as_path(),
            "other.txt",
            "other",
            None,
            Some("ot"),
        ),
        (
            PluginTarget::Tab(tab),
            &other,
            folder.as_path(),
            "other.txt",
            "other",
            None,
            Some("ot"),
        ),
        (
            PluginTarget::Folder(&folder),
            &folder,
            folder.as_path(),
            "some.dir",
            "some.dir",
            None,
            None,
        ),
    ] {
        let context = app.plugin_command_context_at(target);
        assert_eq!(context.value(ContextVariable::FilePath), native_path(path));
        assert_eq!(context.value(ContextVariable::FileDir), native_path(parent));
        assert_eq!(
            context.value(ContextVariable::FileName).as_deref(),
            Some(name)
        );
        assert_eq!(
            context.value(ContextVariable::FileStem).as_deref(),
            Some(stem)
        );
        assert_eq!(context.value(ContextVariable::FileLine).as_deref(), line);
        assert_eq!(
            context.value(ContextVariable::ProjectRoot),
            native_path(&root)
        );
        assert_eq!(
            context.value(ContextVariable::SelectionText).as_deref(),
            selection
        );
    }

    let context = app.plugin_command_context_at(PluginTarget::Folder(&root));
    assert_eq!(context.value(ContextVariable::FilePath), native_path(&root));
    assert_eq!(context.value(ContextVariable::FileDir), native_path(&root));

    app.editor.active_mut().unwrap().selection = winc_core::Selection::point(0);
    assert!(
        app.plugin_command_context()
            .value(ContextVariable::SelectionText)
            .is_none()
    );
    let mut doc = winc_editor::Document::from_text(DocumentId(99), &"界".repeat(30_000));
    doc.selection = winc_core::Selection::new(0, 30_000);
    app.editor.documents.push(doc);
    app.editor.active = Some(app.editor.documents.len() - 1);
    assert!(
        app.plugin_command_context()
            .value(ContextVariable::SelectionText)
            .is_none()
    );
}

#[test]
fn plugin_position_variables_count_characters_from_the_line_start() {
    let dir = tempfile::tempdir().unwrap();
    let root = winc_config::files::canonicalize(dir.path()).unwrap();
    let file = root.join("wide.txt");
    winc_backend::fs::write(&file, "a界b\n😀xy\n".as_bytes()).unwrap();
    let mut editor = winc_editor::Editor::default();
    editor.workspace = Some(winc_editor::Workspace::open(&root).unwrap());
    editor.open(&file);
    let mut app = App::for_test(editor, Config::default());

    let positions = |app: &App| {
        let context = app.plugin_command_context_at(PluginTarget::File(&file));
        [
            ContextVariable::FileLine,
            ContextVariable::FileColumn,
            ContextVariable::SelectionStartLine,
            ContextVariable::SelectionStartColumn,
            ContextVariable::SelectionEndLine,
            ContextVariable::SelectionEndColumn,
        ]
        .map(|variable| context.value(variable).unwrap())
    };
    // 光标在 `b` 之前，选区延伸到 `y` 之前。字节或 UTF-16 码元的列号在这两处都与字符不同。
    app.editor.active_mut().unwrap().selection = winc_core::Selection::new(6, 2);
    assert_eq!(positions(&app), ["1", "3", "1", "3", "2", "3"]);
    app.editor.active_mut().unwrap().selection = winc_core::Selection::point(6);
    assert_eq!(positions(&app), ["2", "3", "2", "3", "2", "3"]);

    let context = app.plugin_command_context_at(PluginTarget::Folder(&root));
    assert_eq!(context.value(ContextVariable::FileColumn), None);
}

#[test]
fn plugin_selection_text_uses_shell_argument_rules() {
    let run = RunConfig {
        command: "echo ${selection:text}".to_owned(),
        name: "Selection".to_owned(),
        args: Vec::new(),
        cwd: None,
        env: Vec::new(),
    };
    let resolve = |kind, value: &str| {
        variables::resolve(
            (&run, true, false),
            Path::new("."),
            kind,
            (
                |reference| {
                    (reference == Reference::Context(ContextVariable::SelectionText))
                        .then(|| value.to_owned())
                },
                |_| None,
            ),
            (None, None, None),
            std::iter::empty(),
            |_| None,
        )
    };
    for value in ["%", "!", "\"", "\n", "\r"] {
        assert_eq!(
            resolve(ShellKind::Cmd, value),
            Err(variables::Unresolved::Unsafe("${selection:text}".into()))
        );
    }
    assert_eq!(
        resolve(ShellKind::Cmd, "a & b").unwrap().command,
        "echo \"a & b\""
    );
    assert_eq!(
        resolve(ShellKind::Posix, "a'b").unwrap().command,
        "echo 'a'\\''b'"
    );
}

#[test]
fn direct_programs_stay_one_word_in_every_shell() {
    assert_eq!(direct_word("cargo", ShellKind::Posix), "cargo");
    assert_eq!(
        direct_word("/opt/my tool", ShellKind::Posix),
        "'/opt/my tool'"
    );
    assert_eq!(direct_word("A=b", ShellKind::Posix), "'A=b'");
    assert_eq!(direct_word("time", ShellKind::Fish), "'time'");
    assert_eq!(direct_word("eval", ShellKind::Posix), "env -- 'eval'");
    assert_eq!(
        direct_word("/opt/my tool", ShellKind::PowerShell),
        "& '/opt/my tool'"
    );
    assert_eq!(direct_word("tool", ShellKind::Nu), "^\"tool\"");
    assert_eq!(
        windows::direct(r"C:\Tools\fmt", ShellKind::Cmd).as_deref(),
        Some(r#""C:\Tools\fmt.exe""#)
    );
    assert!(windows::direct("50%", ShellKind::Cmd).is_none());
}

#[test]
fn powershell_refuses_values_that_native_programs_would_split() {
    let run = RunConfig {
        command: "tool".to_owned(),
        name: "Selection".to_owned(),
        args: vec!["--text".into(), "${selection:text}".into()],
        cwd: None,
        env: Vec::new(),
    };
    let resolve = |value: &str, spawned| {
        variables::resolve(
            (&run, false, spawned),
            Path::new("."),
            ShellKind::PowerShell,
            (|_| Some(value.to_owned()), |_| None),
            (None, None, None),
            std::iter::empty(),
            |_| None,
        )
        .map(|config| config.args)
    };
    let unsafe_value = Err(variables::Unresolved::Unsafe("${selection:text}".into()));
    for value in [r#"a b" --evil "c"#, r"C:\out dir\", ""] {
        assert_eq!(resolve(value, false), unsafe_value, "{value}");
        assert_eq!(resolve(value, true).unwrap()[1], value);
    }
    assert_eq!(resolve(r"C:\", false).unwrap()[1], r"C:\");
}

#[test]
fn ssh_scripts_survive_any_login_shell_as_printf_escapes() {
    let script = "cd '/a b' && exec env -- 'K=\\'\\'' \"${SHELL:-/bin/sh}\" -lc '%s 中文’$(id)!'";
    let literal = printf_literal(script);
    assert!(!literal.contains(['\'', '"', '$', '`', '%', '!']));
    assert!(!literal.contains(r"\\") && !literal.ends_with('\\'));
    let mut decoded = Vec::new();
    let mut rest = literal.as_bytes();
    while let Some((&byte, tail)) = rest.split_first() {
        if byte == b'\\' {
            let digits = std::str::from_utf8(&tail[..3]).unwrap();
            decoded.push(u8::from_str_radix(digits, 8).unwrap());
            rest = &tail[3..];
        } else {
            decoded.push(byte);
            rest = tail;
        }
    }
    assert_eq!(String::from_utf8(decoded).unwrap(), script);
}

#[test]
fn cmd_plugin_runs_quote_the_program_and_skip_the_current_folder() {
    let run = RunConfig {
        command: windows::direct("cmd,/zig", ShellKind::Cmd).unwrap(),
        name: "Zig".to_owned(),
        args: Vec::new(),
        cwd: None,
        env: Vec::new(),
    };
    let root = Path::new(r"C:\code\project");
    let (launch, env) = run_launch_mode(
        &run,
        root,
        Some("cmd.exe"),
        true,
        Vec::new(),
        true,
        Some(&[]),
    );
    let last = String::from_utf8_lossy(launch.args.last().unwrap()).into_owned();
    assert_eq!(last, r#"""cmd,/zig.exe"""#);
    let key = b"NoDefaultCurrentDirectoryInExePath".to_vec();
    assert!(env.contains(&(key, b"1".to_vec())));
}

#[test]
fn secret_values_stay_out_of_launch_arguments() {
    let secret = "s3cret '$(id)\nline";
    let run = RunConfig {
        name: "Deploy".to_owned(),
        command: "deploy".to_owned(),
        args: Vec::new(),
        cwd: None,
        env: vec![
            ("MODE".to_owned(), "fast".to_owned()),
            ("TOKEN".to_owned(), secret.to_owned()),
        ],
    };
    let hidden = |args: &[Vec<u8>]| !args.iter().any(|a| a.windows(6).any(|w| w == b"s3cret"));
    let root = Path::new("/p");
    let (launch, env) = run_launch_mode(
        &run,
        root,
        Some("wsl.exe"),
        true,
        vec![(b"WSLENV".to_vec(), b"OLD/p".to_vec())],
        true,
        Some(&["TOKEN"]),
    );
    assert!(hidden(&launch.args) && launch.args.contains(&b"MODE=fast".to_vec()));
    assert!(env.contains(&(b"TOKEN".to_vec(), secret.as_bytes().to_vec())));
    assert!(env.contains(&(b"WSLENV".to_vec(), b"OLD/p:TOKEN/u".to_vec())));

    // 远程主机从标准输入读取机密值，其后的内容仍留给命令。
    #[cfg(unix)]
    {
        let mut input = secret_input(&run, &["TOKEN"], ShellKind::Posix);
        input.extend_from_slice(b"rest");
        let script = format!("{READ_SECRETS_SH}printf %s \"$TOKEN\" && cat");
        let mut child = std::process::Command::new("/bin/sh")
            .args(["-c", &script])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        std::io::Write::write_all(&mut child.stdin.take().unwrap(), &input).unwrap();
        let output = child.wait_with_output().unwrap();
        assert_eq!(output.stdout, format!("{secret}rest").into_bytes());
    }
}
