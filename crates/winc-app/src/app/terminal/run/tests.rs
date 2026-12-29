//! `run` 的测试：覆盖 shell 的判断、引号规则和启动参数。

use super::*;

fn config() -> RunConfig {
    RunConfig {
        name: "api".into(),
        command: "cargo run".into(),
        args: vec!["--release".into(), "a b".into(), "it's".into()],
        cwd: Some("crates/api".into()),
        env: vec![("RUST_LOG".into(), "debug info".into())],
        ..RunConfig::default()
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

fn entry(name: &str, command: &str, args: &[&str]) -> RunEntry {
    RunEntry {
        folder: PathBuf::from("/tmp/project"),
        config: RunConfig {
            name: name.into(),
            command: command.into(),
            args: args.iter().map(|arg| (*arg).into()).collect(),
            cwd: None,
            env: Vec::new(),
            depends_on: Vec::new(),
            depends_order: Default::default(),
        },
        detected: false,
        install: None,
        plugin: None,
        debug: false,
        code: false,
    }
}

/// Spring 目标拆进 `args`、全限定插件目标、Gradle 任务路径都要认出 Spring，
/// 不能落到命令行分组（名字是识别生成的 `模块 [spring-boot:run]` 时同理）。
#[test]
fn spring_goals_are_recognised_in_command_args_and_name() {
    let cases = [
        // 识别生成的原样配置。
        (
            "nzygyt-admin [spring-boot:run]",
            "mvn spring-boot:run",
            &[][..],
        ),
        // 目标拆进 args。
        (
            "nzygyt-admin [spring-boot:run]",
            "mvn",
            &["spring-boot:run"][..],
        ),
        (
            "admin",
            "mvnw.cmd",
            &["-pl", "admin", "spring-boot:run"][..],
        ),
        // shell 包装，真正的命令在 args 里。
        (
            "nzygyt-admin [spring-boot:run]",
            "cmd",
            &["/c", "mvn", "spring-boot:run"][..],
        ),
        (
            "nzygyt-admin [spring-boot:run]",
            "cmd.exe",
            &["/c", "mvn spring-boot:run"][..],
        ),
        // 全限定插件目标。
        (
            "admin",
            "mvn org.springframework.boot:spring-boot-maven-plugin:3.2.0:run",
            &[][..],
        ),
        // Gradle bootRun：带参数、任务路径、拆进 args。
        (
            "admin [bootRun]",
            "./gradlew bootRun --args=--spring.profiles.active=dev",
            &[][..],
        ),
        ("admin", "gradlew", &[":admin:bootRun"][..]),
        ("admin", "gradle", &["bootRun"][..]),
        // 命令被改掉、只剩名字里的目标时兜底。
        ("nzygyt-admin [spring-boot:run]", "run-admin.bat", &[][..]),
        ("nzygyt-admin [spring-boot:run]", "mvn -pl admin", &[][..]),
    ];
    for (name, command, args) in cases {
        assert_eq!(
            entry(name, command, args).icon_kind(),
            RunIconKind::Spring,
            "{name} / {command} / {args:?}"
        );
    }
}

/// 普通词和明确的其他工具不被 Spring 兜底误伤。
#[test]
fn spring_fallback_does_not_override_other_tools_or_plain_words() {
    // bootrun 只是普通词的一部分。
    assert_eq!(
        entry("reboot", "./rebootrun.sh", &[]).icon_kind(),
        RunIconKind::Shell
    );
    assert_eq!(
        entry("runner", "bootrunner --help", &[]).icon_kind(),
        RunIconKind::Shell
    );
    // 名字带 Spring 目标但命令明确是 npm：以命令为准。
    assert_eq!(
        entry("web [spring-boot:run]", "npm", &["run", "dev"]).icon_kind(),
        RunIconKind::Npm
    );
    // 名字中间出现方括号目标、末尾不是：不兜底。
    assert_eq!(
        entry("[spring-boot:run] 备份", "backup.bat", &[]).icon_kind(),
        RunIconKind::Shell
    );
}

/// 其他类型拆进 `args` 或被 shell 包装时仍认得出真实类型。
#[test]
fn args_split_and_shell_wrappers_keep_their_kind() {
    let cases = [
        ("dev", "npm", &["run", "dev"][..], RunIconKind::Npm),
        (
            "dev",
            "cmd",
            &["/c", "npm", "run", "dev"][..],
            RunIconKind::Npm,
        ),
        (
            "dev",
            "powershell",
            &["-Command", "npm run dev"][..],
            RunIconKind::Npm,
        ),
        (
            "package",
            "mvn",
            &["clean", "package"][..],
            RunIconKind::Maven,
        ),
        (
            "package",
            "cmd",
            &["/c", "mvnw.cmd", "clean"][..],
            RunIconKind::Maven,
        ),
        (
            "main",
            "mvn",
            &["compile", "exec:java"][..],
            RunIconKind::Java,
        ),
        ("shell", "bash", &["-c", "echo hi"][..], RunIconKind::Shell),
        (
            "echo",
            "echo",
            &["npm", "run", "dev"][..],
            RunIconKind::Shell,
        ),
    ];
    for (name, command, args, kind) in cases {
        assert_eq!(
            entry(name, command, args).icon_kind(),
            kind,
            "{name} / {command} / {args:?}"
        );
    }
}
