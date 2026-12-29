//! 在 `PATH` 中查找程序的测试：只考虑绝对路径的目录、Windows 上按 `PATHEXT` 补扩展名。

use super::*;
#[cfg(unix)]
use crate::test_util::scratch;
#[cfg(unix)]
use crate::tools::format::tests::fake_tool;

/// 验证 `PATH` 中相对路径的目录被忽略：其含义随当前目录而变，可能指向项目自带的同名程序。
/// 查找与清单给出相同的结果。
#[cfg(unix)] // 用不带扩展名的脚本冒充工具；Windows 上程序要带 PATHEXT 中的扩展名
#[test]
fn relative_path_directories_are_ignored() {
    let root = scratch("relative-path");
    let bin = root.join("bin");
    let tool = fake_tool(&bin, "prettier", "cat");
    // 从当前目录出发、指向同一目录的相对路径。
    let cwd = std::env::current_dir().unwrap();
    let up = "../".repeat(cwd.components().count() - 1);
    let relative = Path::new(&up).join(bin.strip_prefix("/").unwrap());
    assert!(relative.join("prettier").is_file());
    let cases = [
        (std::env::join_paths([&relative]).unwrap(), None),
        (std::env::join_paths([&relative, &bin]).unwrap(), Some(tool)),
    ];
    for (path, expected) in cases {
        assert_eq!(find_in_path("prettier", Some(&path)), expected, "{path:?}");
        let shell = Shell::with_vars(vec![("PATH".into(), path.clone())]);
        assert_eq!(shell.peek("prettier"), Some(expected.clone()), "{path:?}");
        assert_eq!(shell.find("prettier"), expected, "{path:?}");
    }
    std::fs::remove_dir_all(root).unwrap();
}

/// 测试用的语言服务器。
#[cfg(unix)]
fn sample_servers() -> winc_config::plugin::Servers {
    let manifest = r#"{"manifestVersion":1,"type":"declarative","id":"a.b","name":"A","version":"1.0.0","winc":">=0.4.0",
        "permissions":["process"],"contributes":{"languageServers":[
        {"language":"python","command":"basedpyright-langserver","args":["--stdio"]},
        {"language":"python","command":"pyright-langserver","args":["--stdio"]},
        {"language":"rust","command":"rust-analyzer","versionArgs":["--version"],
        "install":[{"via":"rustup","command":"rustup component add rust-analyzer"}]},
        {"language":"lua","command":"lua-language-server"}]}}"#;
    winc_config::plugin::Servers::official(&[
        winc_config::plugin::Plugin::parse(manifest, "0.4.0").unwrap()
    ])
}

/// 验证语言服务器命令复用格式化工具的环境，且自定义命令优先。
#[cfg(unix)]
#[test]
fn lsp_commands_use_formatter_environment_and_override_arguments() {
    let root = scratch("lsp-command");
    let bin = root.join("bin");
    let pyright = fake_tool(&bin, "pyright-langserver", "cat");
    let preferred = fake_tool(&bin, "basedpyright-langserver", "cat");
    let custom = fake_tool(&root.join("custom tools"), "server", "cat");
    let shell = Shell::with_vars(vec![
        ("PATH".into(), std::env::join_paths([bin]).unwrap()),
        ("WINC_LSP_TEST".into(), "value".into()),
    ]);
    let servers = sample_servers();
    let command = shell.lsp_command(&servers, "python", &root, None).unwrap();
    assert_eq!(command.get_program(), preferred);
    assert_eq!(command.get_args().collect::<Vec<_>>(), ["--stdio"]);
    // 此前启动失败的程序排在其他候选之后；没有别的候选时仍选它，失败的原因才看得到。
    let skipping = |failed: &[PathBuf]| {
        let command = shell.lsp_command_skipping(&servers, "python", &root, None, failed);
        command.unwrap().get_program().to_owned()
    };
    assert_eq!(skipping(std::slice::from_ref(&preferred)), pyright);
    assert_eq!(skipping(&[preferred.clone(), pyright.clone()]), preferred);
    std::fs::remove_file(preferred).unwrap();
    assert_eq!(
        shell
            .lsp_command(&servers, "python", &root, None)
            .unwrap()
            .get_program(),
        pyright
    );

    let configured = format!(r#""{}" "--flag value""#, custom.display());
    let command = shell
        .lsp_command(&servers, "python", &root, Some(&configured))
        .unwrap();
    assert_eq!(command.get_program(), custom);
    assert_eq!(command.get_args().collect::<Vec<_>>(), ["--flag value"]);
    assert!(
        command
            .get_envs()
            .any(|(name, value)| name == "WINC_LSP_TEST" && value == Some(OsStr::new("value")))
    );
    // 相对路径不按项目根目录解析：否则会运行各个项目自带的同名程序。
    assert_eq!(
        shell
            .lsp_command(&servers, "python", &root, Some(r#""custom tools/server""#))
            .unwrap_err()
            .to_string(),
        winc_i18n::t!("lsp-command-relative")
    );
    // 拆分命令的错误说明前写明出错的是语言服务器命令。
    let invalid = shell
        .lsp_command(&servers, "python", &root, Some("'"))
        .unwrap_err();
    assert_eq!(invalid.kind(), ErrorKind::InvalidInput);
    let error = crate::tools::format::command::split("'", None).unwrap_err();
    assert_eq!(
        invalid.to_string(),
        winc_i18n::t!("lsp-command-invalid", error = error.as_str())
    );
    let missing = shell
        .lsp_command(&servers, "python", &root, Some("/winc-missing/server"))
        .unwrap_err();
    assert_eq!(missing.kind(), ErrorKind::NotFound);
    assert_eq!(
        missing.to_string(),
        winc_i18n::t!("lsp-command-not-found", command = "/winc-missing/server")
    );
    // 错误说明直接显示在界面上，按界面语言写出。
    assert_eq!(
        shell
            .lsp_command(&servers, "lua", &root, None)
            .unwrap_err()
            .to_string(),
        winc_i18n::t!("lsp-missing-local", servers = "lua-language-server")
    );
    std::fs::remove_dir_all(root).unwrap();
}

/// 验证设置页提交命令前的检查只看写法：相对路径、空命令和无法拆分的命令被拒绝。
#[test]
fn lsp_command_validation_only_reads_the_text() {
    // Windows 上没有盘符的路径不是绝对路径。
    let absolute = if cfg!(windows) {
        "C:/opt/server"
    } else {
        "/opt/server"
    };
    assert_eq!(
        validate_lsp_command(&format!("{absolute} --stdio"), Path::new("/")),
        Ok(())
    );
    assert_eq!(
        validate_lsp_command("winc-missing-server", Path::new("/")),
        Ok(())
    );
    assert_eq!(
        validate_lsp_command("tools/server", Path::new("/")),
        Err(winc_i18n::t!("lsp-command-relative").to_owned())
    );
    assert_eq!(
        validate_lsp_command("\"\"", Path::new("/")),
        Err(winc_i18n::t!("lsp-command-empty").to_owned())
    );
    assert!(validate_lsp_command("'", Path::new("/")).is_err());
    // 远端主机按那里的写法判断，与本机的路径规则无关。
    let target = winc_backend::Target::new("host").unwrap();
    let remote = winc_backend::virtual_path(&target, b"/work");
    for (command, valid) in [
        ("/opt/server serve", true),
        ("~/bin/server", true),
        ("a/b", false),
    ] {
        let result = validate_lsp_command(command, &remote);
        assert_eq!(result.is_ok(), valid, "{command}");
    }
}

/// 验证 Windows 上带盘符的相对命令不被接受。
#[cfg(windows)]
#[test]
fn drive_relative_lsp_commands_are_rejected() {
    let root = std::env::temp_dir();
    let error = Shell::with_vars(Vec::new())
        .lsp_command(&Default::default(), "python", &root, Some("C:server"))
        .unwrap_err();
    assert_eq!(error.to_string(), winc_i18n::t!("lsp-command-relative"));
}

#[test]
fn windows_plugin_path_lookup_uses_only_the_effective_file_name() {
    let root = std::env::temp_dir();
    let first = root.join("first");
    let second = root.join("second");
    let fake = [
        first.join("zls.bat"),
        first.join("zls.cmd"),
        second.join("zls.exe"),
        first.join("prettier.cmd"),
        first.join("missing.exe.cmd"),
    ];
    let lookup = |program: &str| {
        let name = winc_config::plugin::windows_program(program);
        exact_in_dirs(&name, [first.clone(), second.clone()].into_iter(), |path| {
            fake.contains(&path.to_path_buf())
        })
    };
    assert_eq!(lookup("zls"), Some(second.join("zls.exe")));
    assert_eq!(lookup("zls.cmd"), Some(first.join("zls.cmd")));
    assert_eq!(lookup("prettier.cmd"), Some(first.join("prettier.cmd")));
    assert_eq!(lookup("prettier"), None);
    assert_eq!(lookup("missing.exe"), None);
}

#[cfg(unix)]
#[test]
fn an_unavailable_rustup_component_can_be_installed_but_other_version_failures_cannot() {
    let root = scratch("lsp-rustup-component");
    let bin = root.join("bin");
    let analyzer = fake_tool(&bin, "rust-analyzer", "exit 1");
    let rustup = fake_tool(&bin, "rustup", "printf '%s\\n' rustc-example-target");
    let shell = Shell::with_vars(vec![("PATH".into(), bin.into_os_string())]);
    let servers = sample_servers();
    let check = || shell.check_lsp(&servers, "rust", &root, Some("rust-analyzer"));
    let missing = check();
    assert_eq!(missing.program.unwrap(), analyzer);
    assert!(missing.missing);
    winc_backend::testing::write_script(
        &rustup,
        "#!/bin/sh\nprintf '%s\\n' rustc-example-target rust-analyzer-example-target\n",
    );
    assert!(!check().missing);
    winc_backend::testing::write_script(&rustup, "#!/bin/sh\nexit 1\n");
    assert!(!check().missing);
    std::fs::remove_dir_all(root).unwrap();
}

/// 包装程序先退出，子进程仍占用输出管道。回收它应保留包装程序的退出状态。
#[cfg(windows)]
#[test]
fn output_is_released_when_the_windows_launcher_exits_first() {
    use std::os::windows::process::CommandExt;
    use std::time::Duration;

    let mut command = Command::new("cmd.exe");
    command.raw_arg("/d /c start /b ping.exe -n 6 127.0.0.1");
    let output = process::run(
        &mut command,
        Vec::new(),
        Duration::from_secs(2),
        &Cancel::default(),
    )
    .unwrap();
    assert!(output.status.success());

    // 不等待管道自然关闭，超时必须取消仍在等待的异步读取。
    let mut command = Command::new("ping.exe");
    command.args(["-n", "5", "127.0.0.1"]);
    let mut stream = process::Stream::spawn(&mut command).unwrap();
    let result = stream.read_records(0, 1, Duration::from_millis(150));
    assert!(
        matches!(
            result,
            Err(process::StreamError::Run(process::RunError::Timeout))
        ),
        "{result:?}"
    );
}
