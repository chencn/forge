//! `integration` 的测试：写入脚本时统一换行符、识别进入默认 shell 的 `wsl.exe`、`WSLENV` 的合并，
//! 以及发行版内的启动脚本（以同名脚本代替 `wslpath` 和 shell）。

use super::*;

fn args(list: &[&str]) -> Vec<Vec<u8>> {
    list.iter().map(|arg| arg.as_bytes().to_vec()).collect()
}

#[test]
fn only_plain_entry_into_the_default_shell_is_injected() {
    let wsl = br"C:\Windows\System32\wsl.exe";
    assert!(opens_default_wsl_shell(wsl, &[]));
    assert!(opens_default_wsl_shell(
        wsl,
        &args(&["-d", "Ubuntu", "--cd", "/home/me"])
    ));
    assert!(opens_default_wsl_shell(
        b"WSL.EXE",
        &args(&["--user", "me"])
    ));
    assert!(!opens_default_wsl_shell(wsl, &args(&["--exec", "htop"])));
    assert!(!opens_default_wsl_shell(wsl, &args(&["-d"])));
    assert!(!opens_default_wsl_shell(wsl, &args(&["--", "ls"])));
    assert!(!opens_default_wsl_shell(b"cmd.exe", &[]));
}

#[cfg(unix)]
mod boot {
    use super::*;

    #[test]
    fn environment_for_wsl_keeps_what_the_user_forwards() {
        let mut env = vec![(b"WSLENV".to_vec(), b"GOPATH/l".to_vec())];
        forward_to_wsl(&mut env);
        let mut forwarded = b"GOPATH/l:".to_vec();
        forwarded.extend_from_slice(WSL_ENV);
        assert_eq!(env[0].1, forwarded);
        assert!(WSL_ENV.starts_with(b"WINC_NONCE:WINC_PROMPT:WINC_PYTHON:"));
        assert!(
            !forwarded
                .windows(b"WINC_REMOTE_OPEN".len())
                .any(|v| v == b"WINC_REMOTE_OPEN")
        );

        let mut env = Vec::new();
        forward_to_wsl(&mut env);
        assert_eq!(env[0].1, WSL_ENV);
    }
}

#[test]
fn wsl_and_container_shells_get_a_nonce_without_rewriting_other_commands() {
    let start =
        winc_pty::scripts::remote_command(true, "1", None, true, "/home/me/.winc-server/shell");
    let start = format!("cd '/work' && {start}");
    for (program, launch) in [
        (
            br"C:\Windows\System32\wsl.exe".as_slice(),
            ["-d", "Ubuntu", "--exec", "sh", "-c"],
        ),
        (b"/usr/bin/docker", ["exec", "-it", "box", "sh", "-c"]),
    ] {
        let launch = |command: &str| args(&[launch.as_slice(), &[command]].concat());
        let mut shell = launch(&start);
        let nonce = inject_remote(program, &mut shell).unwrap();
        assert!(shell.last().unwrap().ends_with(nonce.as_bytes()));

        let mut other = launch("echo @WINC_NONCE@");
        assert_eq!(inject_remote(program, &mut other), None);
        assert_eq!(other, launch("echo @WINC_NONCE@"));
    }
}

#[test]
fn a_remote_shell_gets_a_fresh_nonce_in_its_command() {
    let command = |text: &str| vec![b"-t".to_vec(), b"host".to_vec(), text.as_bytes().to_vec()];
    // 只换最后一处：目录名里恰好有这个记号时不动它。
    let mut args = command("cd '/a @WINC_NONCE@' && exec sh -c 'x' winc @WINC_NONCE@ 1");
    let nonce = inject_remote(b"/usr/bin/ssh", &mut args).unwrap();
    assert_eq!(nonce.len(), 32);
    let expected = format!("cd '/a @WINC_NONCE@' && exec sh -c 'x' winc {nonce} 1");
    assert_eq!(args[2], expected.as_bytes());
    assert_eq!(args[..2], command("")[..2]);
    let mut again = command("exec sh -c 'x' winc @WINC_NONCE@ 1");
    assert_ne!(inject_remote(b"ssh", &mut again).unwrap(), nonce);

    // 没有记号的命令、别的程序、没有参数：不注入，参数不变。
    let mut plain = command("cd '/a' && exec $SHELL -l");
    assert_eq!(inject_remote(b"ssh", &mut plain), None);
    assert_eq!(plain, command("cd '/a' && exec $SHELL -l"));
    let mut other = command("@WINC_NONCE@");
    assert_eq!(inject_remote(b"/bin/zsh", &mut other), None);
    assert_eq!(other, command("@WINC_NONCE@"));
    assert_eq!(inject_remote(b"ssh", &mut []), None);
    assert!(
        inject_remote(
            br"C:\Windows\System32\OpenSSH\ssh.exe",
            &mut command("@WINC_NONCE@")
        )
        .is_some()
    );
}
