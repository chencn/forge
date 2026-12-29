//! 远端运行配置的命令行拼装：配置中的变量和参数按字面传给程序，不被远端的 shell 再次解释。

use winc_backend::{Target, locate, virtual_path};

use super::*;

/// 在虚拟主机 `me@build` 上路径为 `path` 的位置。
fn at(path: &[u8]) -> Location {
    locate(&virtual_path(&Target::new("me@build").unwrap(), path)).unwrap()
}

fn config(env: &[(&str, &str)]) -> RunConfig {
    RunConfig {
        name: "run".to_owned(),
        command: "make".to_owned(),
        args: vec!["a b".to_owned()],
        cwd: None,
        env: env
            .iter()
            .map(|&(name, value)| (name.to_owned(), value.to_owned()))
            .collect(),
        ..RunConfig::default()
    }
}

/// 命令中的目录、变量值和参数含引号、空格、`$` 时，POSIX shell 收到的仍是原文。
#[cfg(unix)]
#[test]
fn the_posix_command_passes_values_literally() {
    let dir = std::env::temp_dir()
        .join(format!("winc-remote-run-{}", std::process::id()))
        .join("it's here");
    std::fs::create_dir_all(&dir).unwrap();
    let mut config = config(&[("A", "x'y $HOME")]);
    config.command = "printf '%s|' \"$A\"".to_owned();
    config.args = vec!["it's".to_owned(), "$HOME".to_owned()];
    let line = posix(&at(dir.as_os_str().as_encoded_bytes()), &config);
    let output = std::process::Command::new("sh")
        .args(["-c", &line])
        .env("SHELL", "/bin/sh")
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "x'y $HOME|it's|$HOME|"
    );
    let _ = std::fs::remove_dir_all(dir.parent().unwrap());
}

/// PowerShell 和 cmd 中变量名与值里的特殊字符都被转义；目录不是 Windows 的写法时只有变量和命令。
#[test]
fn windows_commands_escape_special_characters() {
    let at = at(b"/home/me");
    assert_eq!(
        powershell(&at, &config(&[("A}", "it's")])),
        "$env:COLORTERM = 'truecolor'; ${env:A`}} = 'it''s'; make 'a b'"
    );
    assert_eq!(
        cmd(&at, &config(&[("A", "a&b%c")])),
        "set A=a^&b^%c&& make \"a b\""
    );
}

#[test]
fn windows_cmd_installer_runs_with_the_resolved_path() {
    let at = at(b"/home/me");
    let path = r"C:\Tool Cache\Go;C:\Windows\System32";
    let mut task = config(&[("PATH", path)]);
    task.command = "go".to_owned();
    task.args = vec!["version".to_owned()];
    assert_eq!(cmd(&at, &task), format!("set PATH={path}&& go version"));
}
