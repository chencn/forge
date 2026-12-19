//! 连接的登记与取用、界面线程的限制，以及 `ssh` 命令的组成。

use super::*;

#[test]
fn the_ssh_command_passes_the_program_as_one_quoted_word() {
    let target = Target::new("alice@devbox").unwrap();
    let command = ssh_command(
        &target,
        "/home/alice/.winc-server/it's here/winc-server",
        Ssh::default(),
    );
    let args: Vec<_> = command.get_args().map(|a| a.to_str().unwrap()).collect();
    assert_eq!(command.get_program(), "ssh");
    assert_eq!(
        args,
        [
            "-T",
            "-o",
            "RemoteCommand=none",
            "alice@devbox",
            "--",
            r"'/home/alice/.winc-server/it'\''s here/winc-server'",
        ]
    );
    // 端口由 `-p` 给出，主机参数中不含端口。
    let with_port = Target::new("alice@devbox:22022").unwrap();
    let command = ssh_command(&with_port, "server", Ssh::default());
    let args: Vec<_> = command.get_args().map(|a| a.to_str().unwrap()).collect();
    assert_eq!(args[3..], ["-p", "22022", "alice@devbox", "--", "'server'"]);
    // IPv6 地址作为主机参数时不带方括号。
    let ipv6 = Target::new("root@[2001:db8::1]:22022").unwrap();
    let command = ssh_command(&ipv6, "server", Ssh::default());
    let args: Vec<_> = command.get_args().map(|a| a.to_str().unwrap()).collect();
    assert_eq!(
        args[3..],
        ["-p", "22022", "root@2001:db8::1", "--", "'server'"]
    );
    // 不向用户提问的选项写在主机之前：主机之后的参数属于远端的命令。
    let options = Ssh {
        batch: true,
        keep_alive: true,
        connect_timeout: true,
        share: false,
    };
    let command = ssh_command(&target, "server", options);
    let args: Vec<_> = command.get_args().map(|a| a.to_str().unwrap()).collect();
    assert_eq!(
        args,
        [
            "-T",
            "-o",
            "RemoteCommand=none",
            "-o",
            "BatchMode=yes",
            "-o",
            "ServerAliveInterval=60",
            "-o",
            "ConnectTimeout=15",
            "alice@devbox",
            "--",
            "'server'"
        ]
    );
}

/// 读取配置的命令有时限：没有结束的进程被结束，按读不到处理。
#[cfg(unix)]
#[test]
fn a_command_that_outlives_its_limit_is_stopped() {
    let sh = |script: &str| {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", script]).stdin(Stdio::null());
        command
    };
    let limit = Duration::from_secs(5);
    assert_eq!(output_within(&mut sh("echo hi"), limit).unwrap(), b"hi\n");
    assert_eq!(output_within(&mut sh("echo hi; exit 3"), limit), None);
    let started = Instant::now();
    let brief = Duration::from_millis(100);
    assert_eq!(output_within(&mut sh("exec sleep 30"), brief), None);
    assert!(started.elapsed() < limit);
}

/// `ssh` 使用登录 shell 环境中与本进程不同的 `SSH_AUTH_SOCK`，相同或没有时沿用本进程的。
#[test]
fn ssh_uses_the_agent_socket_of_the_login_shell() {
    let target = Target::new("alice@devbox").unwrap();
    let socket = |target: &Target| {
        let command = ssh_command(target, "server", Ssh::default());
        (command.get_envs())
            .find(|(name, _)| *name == "SSH_AUTH_SOCK")
            .and_then(|(_, value)| value.map(OsString::from))
    };
    assert_eq!(socket(&target), None);

    let agent = OsString::from("/tmp/winc-test-agent.sock");
    set_agent_socket(Some(agent.clone()));
    assert_eq!(socket(&target), Some(agent));

    if let Some(own) = std::env::var_os("SSH_AUTH_SOCK") {
        set_agent_socket(Some(own));
        assert_eq!(socket(&target), None);
    }
    set_agent_socket(None);
    assert_eq!(socket(&target), None);
}
