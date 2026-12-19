//! `run` 的测试：覆盖 shell 的判断、引号规则和启动参数。

use super::*;

fn config() -> RunConfig {
    RunConfig {
        name: "api".into(),
        command: "cargo run".into(),
        args: vec!["--release".into(), "a b".into(), "it's".into()],
        cwd: Some("crates/api".into()),
        env: vec![("RUST_LOG".into(), "debug info".into())],
    }
}

fn texts(args: &[Vec<u8>]) -> Vec<String> {
    let args = args.iter().map(|arg| String::from_utf8_lossy(arg));
    args.map(|arg| arg.into_owned()).collect()
}

/// 文件名、选区和输入中的特殊字符不能结束引号或改变参数的个数。
#[test]
fn hostile_arguments_stay_one_argument_in_each_shell() {
    let powershell = |arg| quote(arg, ShellKind::PowerShell);
    assert_eq!(powershell("notes’$(calc)’.md"), "'notes’’$(calc)’’.md'");
    assert_eq!(powershell("‘$(calc)‛"), "'‘‘$(calc)‛‛'");
    for word in ["a,--output=x.md", "@name", "--%", "-x"] {
        assert_eq!(powershell(word), format!("'{word}'"));
    }
    let cmd = |arg| quote(arg, ShellKind::Cmd);
    assert_eq!(cmd(r"C:\"), r#""C:\\""#);
    assert_eq!(cmd(r"C:\out dir\"), r#""C:\out dir\\""#);
    assert_eq!(cmd(r#"a\"b"#), r#""a\\""b""#);
    assert_eq!(cmd(r"a\b"), r#""a\b""#);
    for kind in [ShellKind::Posix, ShellKind::Wsl, ShellKind::Fish] {
        assert_eq!(quote("=foo.txt", kind), "'=foo.txt'");
    }
    assert_eq!(quote(r"\'(id)#.md", ShellKind::Fish), r"'\\\'(id)#.md'");
}

/// WSL 中插件的命令行经环境变量交给 `/bin/sh`，登录 shell 只解释固定的一行。后台运行时命令行
/// 守着标准输入，本机一端不在时结束。
#[test]
fn wsl_plugin_lines_reach_the_login_shell_only_through_the_environment() {
    let hostile = RunConfig {
        command: "tool".into(),
        args: vec![r"\'(id)#.md".into()],
        cwd: None,
        env: vec![("A".into(), "1".into())],
        ..config()
    };
    let root = Path::new(r"\\wsl.localhost\Ubuntu\home\me\project");
    let (launch, _) = run_launch_mode(&hostile, root, None, true, Vec::new(), false, Some(&[]));
    let args = texts(&launch.args);
    let tool = format!("tool {}", quote(r"\'(id)#.md", ShellKind::Posix));
    let line = format!("{}={}", plugin::RUN_LINE, plugin::watched_line(&tool));
    assert_eq!(args[args.len() - 3..], [plugin::LOGIN_RUN, "A=1", &line]);
}

/// 名字写成绝对路径、上级目录的配置，许可的键仍在配置文件的路径下面，不会是别的目录的键。
#[test]
fn approval_keys_stay_below_the_run_configs_file() {
    let root = Path::new(if cfg!(windows) { "C:\\work" } else { "/work" });
    let file = run_configs_path(root);
    let mut key = file.join("api");
    key.push("crates/api");
    assert_eq!(trust_key(root, &config()), key);
    for name in ["/work", "/", "C:\\work", "../../.."] {
        let key = trust_key(
            root,
            &RunConfig {
                name: name.into(),
                ..config()
            },
        );
        assert!(key.starts_with(&file), "{name}: {}", key.display());
        assert_ne!(key, root);
    }
}

/// 虚拟环境中的解释器写成相对于脚本所在目录的路径，只由 `.`、`..` 和固定的目录名组成，含空格的
/// 目录也不需要加引号；Windows 上在 `Scripts` 下，分隔符随执行这一行的 shell 而定。选择的解释器
/// 写成绝对路径，按 shell 加引号，PowerShell 中带引号的路径前加 `&`。
#[test]
fn virtual_environments_run_relative_to_the_script() {
    use script::{Python, script_config};

    let root = Path::new("/code/my project");
    let command = |python, kind, windows| {
        let path = root.join("run.py");
        let config = script_config(&path, root, kind, (windows, false), || python);
        config.unwrap().command
    };
    for (python, kind, windows, expected) in [
        (
            Python::Venv(".venv", 0),
            ShellKind::Posix,
            false,
            "./.venv/bin/python",
        ),
        (
            Python::Venv("venv", 2),
            ShellKind::Posix,
            false,
            "../../venv/bin/python",
        ),
        (
            Python::Venv(".venv", 1),
            ShellKind::Cmd,
            true,
            r"..\.venv\Scripts\python.exe",
        ),
        (
            Python::Venv(".venv", 0),
            ShellKind::PowerShell,
            true,
            r".\.venv\Scripts\python.exe",
        ),
        (
            Python::Venv(".venv", 1),
            ShellKind::Posix,
            true,
            "../.venv/Scripts/python.exe",
        ),
        (
            Python::Command("python3"),
            ShellKind::Posix,
            false,
            "python3",
        ),
        (
            Python::Chosen("/opt/py/bin/python3.12".into()),
            ShellKind::Posix,
            false,
            "/opt/py/bin/python3.12",
        ),
        (
            Python::Chosen("/opt/my env/bin/python".into()),
            ShellKind::Posix,
            false,
            "'/opt/my env/bin/python'",
        ),
        (
            Python::Chosen(r"C:\Py 3\python.exe".into()),
            ShellKind::PowerShell,
            true,
            r"& 'C:\Py 3\python.exe'",
        ),
        (
            Python::Chosen(r"C:\Py 3\python.exe".into()),
            ShellKind::Cmd,
            true,
            r#""C:\Py 3\python.exe""#,
        ),
    ] {
        assert_eq!(
            command(python.clone(), kind, windows),
            expected,
            "{python:?} {kind:?}"
        );
    }

    let path = Path::new("/code/my project/tools/ci/run.py");
    let python = || Python::Venv(".venv", 2);
    let config = script_config(path, root, ShellKind::Posix, (false, false), python).unwrap();
    assert_eq!(config.cwd.as_deref(), Some("tools/ci"));
    let (launch, _) = run_launch(&config, root, Some("/bin/zsh"), false, Vec::new());
    let line = "../../.venv/bin/python '/code/my project/tools/ci/run.py'";
    assert_eq!(texts(&launch.args), ["-i", "-c", line]);
}

/// Python 脚本的解释器：用户选择过时用选择的，其次项目由 uv 或 Poetry 管理时交给它们，再次是项目
/// 目录中的虚拟环境（只认有 `pyvenv.cfg` 的目录，`.venv` 优先），都没有或脚本不在项目目录中时用
/// 系统的解释器。
#[test]
fn python_scripts_use_the_project_tool_or_environment() {
    use script::{Python, python_for};

    let dir = std::env::temp_dir().join(format!("winc-python-for-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("tools")).unwrap();
    let script = dir.join("tools/run.py");
    assert_eq!(
        python_for(&script, &dir, false, None),
        Python::Command("python3")
    );
    assert_eq!(
        python_for(&script, &dir, true, None),
        Python::Command("python")
    );

    std::fs::create_dir_all(dir.join(".venv")).unwrap();
    assert_eq!(
        python_for(&script, &dir, false, None),
        Python::Command("python3")
    );
    std::fs::create_dir_all(dir.join("venv")).unwrap();
    std::fs::write(dir.join("venv/pyvenv.cfg"), "").unwrap();
    assert_eq!(
        python_for(&script, &dir, false, None),
        Python::Venv("venv", 1)
    );
    std::fs::write(dir.join(".venv/pyvenv.cfg"), "").unwrap();
    assert_eq!(
        python_for(&script, &dir, false, None),
        Python::Venv(".venv", 1)
    );
    assert_eq!(
        python_for(&dir.join("run.py"), &dir, false, None),
        Python::Venv(".venv", 0)
    );
    let outside = Path::new("/elsewhere/run.py");
    assert_eq!(
        python_for(outside, &dir, false, None),
        Python::Command("python3")
    );

    std::fs::write(dir.join("poetry.lock"), "").unwrap();
    assert_eq!(
        python_for(&script, &dir, false, None),
        Python::Command("poetry run python")
    );
    std::fs::write(dir.join("uv.lock"), "").unwrap();
    assert_eq!(
        python_for(&script, &dir, false, None),
        Python::Command("uv run python")
    );
    let chosen = Path::new("/opt/conda/envs/ml/bin/python");
    assert_eq!(
        python_for(&script, &dir, false, Some(chosen)),
        Python::Chosen(chosen.to_path_buf())
    );

    let _ = std::fs::remove_dir_all(&dir);
}
