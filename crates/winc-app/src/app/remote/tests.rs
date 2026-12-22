use super::*;

#[test]
fn ssh_warnings_take_precedence_over_the_final_authentication_error() {
    let denied = "user@host: Permission denied (publickey).";
    let warning = format!(
        "@@@@@@@@@@@@@@@@@@\r\n@ WARNING: UNPROTECTED PRIVATE KEY FILE! @\r\n@@@@@@@@@@@@@@@@@@\r\n{denied}"
    );
    assert_eq!(
        connection_summary(&warning),
        t!("workspace-remote-key-permissions")
    );
    assert_eq!(
        connection_summary(denied),
        t!("workspace-remote-publickey-failed")
    );
    assert_eq!(
        connection_summary(
            "@ WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED! @\nHost key verification failed."
        ),
        t!("workspace-remote-host-key-changed")
    );
    let other = "user@host: Connection closed";
    assert_eq!(connection_summary(&format!("@@@@@\n{other}")), other);
}

/// 同一台主机的连接共用一把锁，逐个进行；不同主机互不相干。
#[test]
fn connections_to_one_host_take_turns() {
    let (here, there) = (
        Target::new("turn-a").unwrap(),
        Target::new("turn-b").unwrap(),
    );
    let (first, second) = (turn(&here), turn(&here));
    assert!(Arc::ptr_eq(&first, &second));
    let held = first.lock().unwrap();
    assert!(second.try_lock().is_err());
    assert!(turn(&there).try_lock().is_ok());
    drop(held);
    assert!(second.try_lock().is_ok());
}

#[test]
fn hosts_in_included_files_are_listed_once() {
    let dir = std::env::temp_dir().join(format!("winc-ssh-include-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("d")).unwrap();
    let at = |name: &str| dir.join(name).display().to_string();
    let main = format!(
        "Host first\nInclude {} {}\nHost last\n",
        at("d/*.conf"),
        at("gone")
    );
    std::fs::write(dir.join("config"), main).unwrap();
    std::fs::write(dir.join("d/b.conf"), "Host beta first\n").unwrap();
    std::fs::write(dir.join("d/a.conf"), "Host alpha\n").unwrap();
    std::fs::write(dir.join("d/skipped.txt"), "Host hidden\n").unwrap();
    // 引入自己的文件不会一直读下去。
    let again = format!("Host loop\nInclude {}\n", at("d/c.conf"));
    std::fs::write(dir.join("d/c.conf"), again).unwrap();
    let mut hosts = Vec::new();
    hosts_in(&dir.join("config"), 0, &mut hosts);
    assert_eq!(hosts, ["first", "last", "alpha", "beta", "loop"]);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_chosen_key_file_is_written_relative_to_the_home_folder() {
    let home = Path::new("/home/me");
    let shown = |path| key_text(Path::new(path), Some(home));
    assert_eq!(shown("/home/me/.ssh/id_ed25519"), "~/.ssh/id_ed25519");
    assert_eq!(shown("/keys/work"), "/keys/work");
    // 只是名字的前缀相同，不在主目录之下。
    assert_eq!(shown("/home/mercury/key"), "/home/mercury/key");
    assert_eq!(key_text(Path::new("/keys/work"), None), "/keys/work");
}

#[test]
fn a_missing_ssh_config_is_created_empty_and_an_existing_one_is_kept() {
    let home = std::env::temp_dir().join(format!("winc-ssh-config-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    let path = home.join(".ssh").join("config");
    ensure_config(&path).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(path.parent().unwrap()), mode(&path)), (0o700, 0o600));
    }
    std::fs::write(&path, "Host devbox\n").unwrap();
    ensure_config(&path).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"Host devbox\n");
    std::fs::remove_dir_all(&home).unwrap();
}

#[test]
fn destinations_split_into_a_host_and_a_folder() {
    let parsed = |input| {
        parse_destination(input).map(|(target, folder)| (target.as_str().to_owned(), folder))
    };
    let host = "me@devbox".to_owned();
    assert_eq!(
        parsed("me@devbox:/srv/app"),
        Some((host.clone(), "/srv/app"))
    );
    assert_eq!(parsed("  me@devbox:~/x y  "), Some((host.clone(), "~/x y")));
    assert_eq!(parsed("me@devbox"), Some((host.clone(), "")));
    assert_eq!(parsed("me@devbox:"), Some((host, "")));
    // 主机之后的内容原样作为目录，其中的 `:` 不再拆分。
    assert_eq!(parsed("box:/a:b"), Some(("box".to_owned(), "/a:b")));
    // IPv6 地址。
    let ipv6 = "me@[2001:db8::1]".to_owned();
    assert_eq!(parsed("me@2001:db8::1"), Some((ipv6.clone(), "")));
    assert_eq!(parsed("me@[2001:db8::1]"), Some((ipv6.clone(), "")));
    assert_eq!(parsed("me@[2001:db8::1]:~/app"), Some((ipv6, "~/app")));
    assert_eq!(
        parsed("[::1]:22022:/srv/a[1]:b"),
        Some(("[::1]:22022".to_owned(), "/srv/a[1]:b"))
    );
    assert_eq!(
        parsed("box:/srv/a[1]:b"),
        Some(("box".to_owned(), "/srv/a[1]:b"))
    );
    assert_eq!(parsed("[::1]x:/srv"), None);
    // 主机之后全是数字的一段是端口，其后才是目录。
    assert_eq!(
        parsed("me@box:22022"),
        Some(("me@box:22022".to_owned(), ""))
    );
    assert_eq!(
        parsed("me@box:22022:"),
        Some(("me@box:22022".to_owned(), ""))
    );
    assert_eq!(
        parsed("me@box:22022:~/app"),
        Some(("me@box:22022".to_owned(), "~/app"))
    );
    assert_eq!(
        parsed("box:22:/srv:x"),
        Some(("box:22".to_owned(), "/srv:x"))
    );
    assert_eq!(parsed("box:~/2024"), Some(("box".to_owned(), "~/2024")));
    // 不是有效的端口：不当作目录去连接。
    assert_eq!(parsed("box:0"), None);
    assert_eq!(parsed("box:99999"), None);
    // 不能作为 `ssh` 主机参数的输入被拒绝：选项、空白和 shell 的特殊字符。
    for input in [
        "",
        ":/srv",
        "-oProxyCommand=x:/",
        "a b:/",
        "a;b:/",
        "$(x):/",
    ] {
        assert_eq!(parsed(input), None, "{input:?}");
    }
}

#[test]
fn hosts_come_from_the_host_lines_of_the_ssh_configuration() {
    let config = "\
# comment
Host devbox
  HostName 10.0.0.5
  User me
host = staging  \"build box\" *.internal !bastion
Host *
  ServerAliveInterval 30
HOST=prod devbox
Match host other
Hostname not-a-host
Include extra
Host -oProxyCommand=x a;b
";
    // 通配和取反的规则、重复的名字、不能作为 `ssh` 主机参数的名字都不列出。
    assert_eq!(config_hosts(config), ["devbox", "staging", "prod"]);
    assert!(config_hosts("").is_empty());
    // `Include` 的参数和通配的文件名。
    let config = "Include config.d/* \"~/My Hosts/extra\"\ninclude=one\nHost x\n";
    assert_eq!(
        arguments(config, "include"),
        ["config.d/*", "~/My Hosts/extra", "one"]
    );
    assert!(wild("*.conf", "work.conf") && wild("*", "anything") && wild("a?c", "abc"));
    assert!(!wild("*.conf", "work.conf.bak") && !wild("a?c", "ac") && !wild("", "x"));
    assert!(wild("", "") && wild("**", ""));
}

/// 经真实的 `ssh` 连接并取得主目录：需要环境变量 `WINC_TEST_SSH_TARGET`（免输入即可登录的
/// 主机）和 `WINC_SERVER_DIR`（其中有该主机所用系统的服务进程）。
#[test]
#[ignore = "需要一台可以免输入登录的主机"]
fn over_ssh() {
    let target = Target::new(&std::env::var("WINC_TEST_SSH_TARGET").unwrap()).unwrap();
    let progress: programs::Progress = Arc::new(|_| {});
    let failed = Arc::default();
    let visit = |folder| {
        open(
            &target,
            true,
            folder,
            None,
            None,
            &remote::Abort::default(),
            &|_| {},
            &progress,
            &failed,
        )
    };
    let home = visit("~").unwrap().into_folder();
    assert!(winc_backend::fs::is_dir(&home), "{}", home.display());
    let sub = visit(".ssh").unwrap().into_folder();
    assert_eq!(sub, home.join(".ssh"));
    // 不存在的目录：给出主目录和仍然存在的最近一级上级目录。
    let missing = visit("/winc/no/such/folder");
    let Ok(Reached::Missing {
        wanted,
        home: found,
        nearest,
    }) = missing
    else {
        panic!("{missing:?}");
    };
    let root = winc_backend::virtual_path(&target, b"/");
    assert_eq!(
        wanted,
        winc_backend::virtual_path(&target, b"/winc/no/such/folder")
    );
    assert_eq!((found, nearest), (home.clone(), root));
    let gone = home.join(".ssh/winc-no-such-folder/inner");
    let gone = winc_backend::locate(&gone).unwrap().path;
    let gone = String::from_utf8_lossy(&gone).into_owned();
    let missing = visit(&gone);
    assert!(
        matches!(&missing, Ok(Reached::Missing { nearest, .. }) if *nearest == sub),
        "{missing:?}"
    );

    // 那台主机上登录 shell 的 `PATH` 和按名字查找程序：格式化工具由此找到。
    let path = winc_editor::remote_env::login_path(&home).unwrap();
    assert!(path.split(':').any(|dir| dir == "/usr/bin"), "{path}");
    let names = ["sh".to_owned(), "winc-no-such-tool".to_owned()];
    let found = winc_editor::remote_env::find_programs(&target, &names).unwrap();
    let sh = found[0].as_deref().unwrap();
    assert!(sh.is_absolute() && sh.ends_with("sh"), "{}", sh.display());
    assert_eq!(found[1], None);

    // shell 集成脚本在连接之后写到那台主机上，只有用户本人可以读；shell 随后列出。
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while shell_pending(&target) && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(script_root(&target).is_some_and(|dir| dir.ends_with(winc_pty::scripts::REMOTE_DIR)));
    let found = shells(&target);
    assert!(found.iter().all(|shell| shell.command.starts_with('/')));
    assert!(!found.is_empty());
    for (name, content) in winc_pty::scripts::remote() {
        let file = home.join(winc_pty::scripts::REMOTE_DIR).join(name);
        assert_eq!(
            winc_backend::fs::read_to_string(&file).unwrap(),
            content,
            "{name}"
        );
        let mode = winc_backend::fs::metadata(&file)
            .unwrap()
            .unix
            .unwrap()
            .mode;
        assert_eq!(mode & 0o077, 0, "{name}");
    }
    remote::disconnect(&target);
}
