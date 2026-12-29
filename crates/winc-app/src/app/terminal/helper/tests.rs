//! 辅助进程交互的测试：接上假的辅助进程、读回发出去的消息。

use super::*;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU16, Ordering};
use std::time::{Duration, Instant};

use winc_pty::protocol::Decoder;

impl App {
    /// 测试用：接上一个什么也不做的「辅助进程」，发出去的消息不处理，标签当作已经可以用了。
    pub(crate) fn attach_idle_helper(&mut self) {
        self.terminal.client = Client::start(std::path::Path::new("/usr/bin/true"), || {}).ok();
        self.terminal.ready = true;
    }

    /// 测试用：连着辅助进程没有。
    pub(crate) fn terminal_connected(&self) -> bool {
        self.terminal.client.is_some()
    }

    /// 测试用：接上一个把收到的消息原样记进 `dir` 下的文件的「辅助进程」，标签当作已经可以用了。
    ///
    /// 返回记下的文件，交给 [`App::sent_to_helper`] 读。测试直接放进来的标签（`show_terminal`）
    /// 不占编号，这里补上，之后新建的标签不和它们重号。
    pub(crate) fn attach_recording_helper(&mut self, dir: &Path) -> PathBuf {
        let log = dir.join("sent.bin");
        let script = dir.join("record.sh");
        let body = format!("#!/bin/sh\nexec cat > '{}'\n", log.display());
        winc_backend::testing::write_script(&script, &body);
        let client = Client::start(&script, || {});
        self.terminal.client = Some(client.expect("启动记录消息的脚本"));
        self.terminal.ready = true;
        let t = &mut self.terminal;
        t.next_id = t.tabs.iter().map(|tab| tab.id).fold(t.next_id, u16::max);
        log
    }

    /// 测试用：到现在为止发给 [`App::attach_recording_helper`] 接上的辅助进程的消息。
    ///
    /// 先发一条记号，等辅助进程记下后再读，此前的消息都已经写进文件了。每次的记号都不一样：
    /// 上一次的记号已经在文件里了，如果按它判断，会读到还没写完的内容。
    pub(crate) fn sent_to_helper(&self, log: &Path) -> Vec<ToHelper> {
        static MARKS: AtomicU16 = AtomicU16::new(u16::MAX);
        let is_mark = |m: &ToHelper| matches!(m, ToHelper::Clear { tab } if *tab > u16::MAX / 2);
        let mark = ToHelper::Clear {
            tab: MARKS.fetch_sub(1, Ordering::Relaxed),
        };
        self.terminal.client.as_ref().unwrap().send(&mark);
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let mut decoder = Decoder::default();
            decoder.push(&std::fs::read(log).unwrap_or_default());
            let mut sent = Vec::new();
            while let Ok(Some(message)) = decoder.next_message::<ToHelper>() {
                sent.push(message);
            }
            if sent.last() == Some(&mark) {
                sent.retain(|m| !is_mark(m));
                return sent;
            }
            assert!(Instant::now() < deadline, "辅助进程没有收到记号");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// 测试用：到现在为止发给标签 `tab` 的输入，拼在一起（见 [`App::sent_to_helper`]）。
    pub(crate) fn input_sent_to(&self, log: &Path, tab: u16) -> Vec<u8> {
        self.sent_to_helper(log)
            .iter()
            .filter_map(|m| match m {
                ToHelper::Input { tab: t, bytes, .. } if *t == tab => Some(bytes.as_slice()),
                _ => None,
            })
            .flatten()
            .copied()
            .collect()
    }
}

/// 以字符串表示的 [`launch`] 结果：（程序，参数，目录）。
fn launched(
    shell: Option<&str>,
    cwd: &str,
    windows: bool,
) -> (Option<String>, Vec<String>, String) {
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    let launch = launch(shell, cwd.as_bytes().to_vec(), windows, Integration::Off);
    (
        launch.program.as_deref().map(text),
        launch.args.iter().map(|arg| text(arg)).collect(),
        text(&launch.cwd),
    )
}

#[test]
fn opens_ignore_local_tabs_and_warn_for_disconnected_ssh_tabs() {
    let mut app = App::for_test(
        winc_editor::Editor::default(),
        winc_config::Config::default(),
    );
    app.terminal.tabs.push(TermTab::new(1, Size::default()));
    let mut ssh = TermTab::new(2, Size::default());
    let target = winc_backend::Target::new("terminal-open-offline").unwrap();
    ssh.remote_target = Some(target.clone());
    app.terminal.tabs.push(ssh);
    let open = |tab, path: &[u8]| FromHelper::Event {
        tab,
        event: Event::Open {
            path: path.to_vec(),
            directory: false,
            line: 1,
            col: 0,
        },
    };
    let count = app.editor.tab_count();
    for (tab, path) in [
        (1, &b"/local.rs"[..]),
        (3, b"/missing-tab.rs"),
        (2, b"relative.rs"),
        (2, b"/bad/control\n.rs"),
        (2, b"/bad/../traversal.rs"),
    ] {
        app.terminal_message(open(tab, path));
        assert_eq!(app.editor.tab_count(), count);
        assert!(app.notices.is_empty());
    }
    app.terminal_message(open(2, b"/valid/new.rs"));
    assert_eq!(app.editor.tab_count(), count);
    let notice = t!("workspace-remote-lost", host = target.as_str());
    assert_eq!(app.notices.text(), Some(notice.as_str()));
}

#[test]
fn a_folder_on_a_remote_host_opens_ssh_into_it() {
    let target = winc_backend::Target::new("me@devbox:22022").unwrap();
    let dir = winc_backend::virtual_path(&target, b"/srv/it's here");
    // 设置中的 shell 是本机的命令，对远端的目录不适用。
    for shell in [None, Some("zsh -l")] {
        let (program, args, cwd) = launched(shell, dir.to_str().unwrap(), false);
        assert_eq!(program.as_deref(), Some("ssh"));
        assert_eq!(
            args,
            [
                "-t",
                "-o",
                "RemoteCommand=none",
                "-p",
                "22022",
                "me@devbox",
                "--",
                r"cd '/srv/it'\''s here' && exec env 'COLORTERM=truecolor' $SHELL -l",
            ]
        );
        assert_eq!(cwd, "");
    }
    // 没有指定端口时不加 `-p`，由用户的配置决定。
    let plain = winc_backend::Target::new("devbox").unwrap();
    let root = winc_backend::virtual_path(&plain, b"/");
    let (_, args, _) = launched(None, root.to_str().unwrap(), false);
    assert_eq!(
        args[3..],
        [
            "devbox",
            "--",
            "cd '/' && exec env 'COLORTERM=truecolor' $SHELL -l",
        ]
    );
}

#[test]
fn terminal_paths_belong_to_the_host_the_folder_is_on() {
    let target = winc_backend::Target::new("me@path-host").unwrap();
    let root = winc_backend::virtual_path(&target, b"/srv/app");
    // 打开的目录在远端主机上：shell 报告的绝对路径是那台主机上的路径，重启标签时回到那里。
    assert_eq!(
        terminal_path(&root, PathBuf::from("/srv/app/src")),
        winc_backend::virtual_path(&target, b"/srv/app/src")
    );
    assert_eq!(
        local_cwd(Some(&root), b"/srv/app/src".to_vec()),
        Some(os_bytes(root.join("src").as_os_str()))
    );
    // 相对路径由调用方接在目录后面；本机的目录原样返回。
    assert_eq!(
        terminal_path(&root, PathBuf::from("src/a.rs")),
        PathBuf::from("src/a.rs")
    );
    let local = std::path::Path::new("/tmp/project");
    assert_eq!(
        terminal_path(local, PathBuf::from("/tmp/x")),
        PathBuf::from("/tmp/x")
    );
}

#[test]
fn a_virtual_path_in_terminal_output_is_not_adopted() {
    let target = winc_backend::Target::new("other@elsewhere").unwrap();
    let forged = winc_backend::virtual_path(&target, b"/tmp");
    let local = Path::new("/tmp/project");
    let remote =
        winc_backend::virtual_path(&winc_backend::Target::new("me@own-host").unwrap(), b"/srv");
    // 无论打开的目录在本机还是远端主机上，输出都不能指定另一台主机。
    for root in [None, Some(local), Some(remote.as_path())] {
        assert_eq!(local_cwd(root, os_bytes(forged.as_os_str())), None);
        assert_eq!(reported_path(root, forged.clone()), None);
    }
    assert_eq!(
        reported_path(Some(local), PathBuf::from("/tmp/x")),
        Some(PathBuf::from("/tmp/x"))
    );
}

/// 输出中指向其他主机的路径不访问；打开的目录本身在网络共享上时，其中的路径照常（#1343）。
#[test]
fn a_network_path_outside_the_open_folder_is_not_adopted() {
    let share = Path::new("//host/share/project");
    for forged in ["//192.0.2.1/app/a.rs", r"\\192.0.2.1\share\log.txt"] {
        for root in [None, Some(Path::new("/tmp/project")), Some(share)] {
            assert_eq!(local_cwd(root, forged.into()), None, "{forged}");
            assert_eq!(reported_path(root, forged.into()), None, "{forged}");
        }
    }
    let inside = share.join("src/a.rs");
    assert_eq!(reported_path(Some(share), inside.clone()), Some(inside));
}

#[test]
fn a_windows_host_gets_a_command_its_login_shell_understands() {
    use winc_backend::remote::Shell;

    let target = winc_backend::Target::new("me@winbox").unwrap();
    let at =
        winc_backend::locate(&winc_backend::virtual_path(&target, b"/C:/Users/me/My App")).unwrap();
    let command = |login, shell| {
        let launch = windows_launch(&at, login, shell);
        assert_eq!(launch.program.as_deref(), Some(&b"ssh"[..]));
        String::from_utf8(launch.args.last().unwrap().clone()).unwrap()
    };
    // 没有选定 shell 时启动登录 shell 本身。
    assert_eq!(
        command(Shell::Cmd, None),
        r#"cd /d "C:\Users\me\My App" && cmd.exe"#
    );
    assert_eq!(
        command(Shell::PowerShell, None),
        r"$env:COLORTERM = 'truecolor'; Set-Location -ErrorAction Stop -LiteralPath 'C:\Users\me\My App'; & (Get-Process -Id $PID).Path -NoLogo"
    );
    // 含空格的程序路径：cmd 中加双引号，PowerShell 中加单引号并经调用运算符启动。
    let bash = Some(r#""C:\Program Files\Git\bin\bash.exe" --login -i"#);
    assert_eq!(
        command(Shell::Cmd, bash),
        r#"cd /d "C:\Users\me\My App" && "C:\Program Files\Git\bin\bash.exe" --login -i"#
    );
    assert_eq!(
        command(Shell::PowerShell, bash),
        r"$env:COLORTERM = 'truecolor'; Set-Location -ErrorAction Stop -LiteralPath 'C:\Users\me\My App'; & 'C:\Program Files\Git\bin\bash.exe' '--login' '-i'"
    );
}

#[test]
fn a_docker_container_opens_docker_exec_locally_and_over_ssh() {
    let local = winc_backend::Target::docker("my-dev", None).unwrap();
    let local_at =
        winc_backend::locate(&winc_backend::virtual_path(&local, b"/workspace")).unwrap();
    let launch = remote_launch(&local_at, Integration::Off, None, None, None);
    assert_eq!(launch.program.as_deref(), Some(&b"docker"[..]));
    let args: Vec<String> = launch
        .args
        .into_iter()
        .map(|a| String::from_utf8(a).unwrap())
        .collect();
    assert_eq!(&args[..5], ["exec", "-it", "my-dev", "sh", "-c"]);
    assert!(args[5].starts_with("cd '/workspace' && "));

    let host = winc_backend::Target::new("alice@devbox:2222").unwrap();
    let remote = winc_backend::Target::docker("gpu-box", Some(&host)).unwrap();
    let remote_at =
        winc_backend::locate(&winc_backend::virtual_path(&remote, b"/srv/app")).unwrap();
    let launch = remote_launch(&remote_at, Integration::Off, None, None, None);
    assert_eq!(launch.program.as_deref(), Some(&b"ssh"[..]));
    let args: Vec<String> = launch
        .args
        .into_iter()
        .map(|a| String::from_utf8(a).unwrap())
        .collect();
    assert!(args.windows(2).any(|w| w == ["-p", "2222"]));
    assert!(args.contains(&"alice@devbox".to_owned()));
    let cmd = args.last().unwrap();
    assert!(cmd.starts_with("docker exec -it 'gpu-box' sh -c "));
    assert!(cmd.contains("/srv/app"));
}
