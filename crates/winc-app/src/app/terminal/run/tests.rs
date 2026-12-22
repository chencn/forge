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
