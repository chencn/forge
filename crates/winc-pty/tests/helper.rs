//! `winc-pty` 的端到端测试：启动真正的 `winc-pty`，通过协议让它在伪终端里运行真实程序，
//! 再按帧还原屏幕。

#![cfg(unix)]

mod common;

use std::thread;
use std::time::{Duration, Instant};

use common::{Client, SIZE, WAIT};
use winc_pty::protocol::{FromHelper, ToHelper};

/// 上次的输出写在程序输出之前；最近的输出按 `Record` 写进新建时给的文件，或者删掉。
#[test]
fn the_replay_comes_first_and_the_recent_output_is_recorded() {
    let dir = std::env::temp_dir().join(format!("winc-pty-record-{}", std::process::id()));
    let file = dir.join("1");
    let mut c = Client::start();
    c.send(ToHelper::Spawn {
        tab: 1,
        program: Some(b"/bin/sh".to_vec()),
        args: vec![b"-c".to_vec(), b"echo output".to_vec()],
        login: false,
        cwd: b"/".to_vec(),
        env: vec![(b"PATH".to_vec(), b"/usr/bin:/bin".to_vec())],
        scrollback: 100,
        size: SIZE,
        integration: None,
        banner: Vec::new(),
        replay: b"earlier\r\n".to_vec(),
        record: Some(file.as_os_str().as_encoded_bytes().to_vec()),
    });
    c.until_exit_showing(|t| t.contains("output"));
    assert!(c.text().starts_with("earlier\noutput"), "{}", c.text());
    // 消息按顺序处理：之后的历史请求有了回答，文件已经写好或删掉。
    let mut record = |save| {
        c.send(ToHelper::Record { tab: 1, save });
        c.send(ToHelper::History {
            tab: 1,
            id: 1,
            start: 0,
            end: 1,
        });
        c.until(|_, m| matches!(m, FromHelper::History { .. }));
        std::fs::read(&file).ok()
    };
    let saved = record(true);
    let removed = record(false);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(saved.as_deref(), Some(&b"earlier\r\noutput\r\n"[..]));
    assert_eq!(removed, None);
}

/// 回归：关闭标签时 SIGHUP、SIGKILL 曾只发给 shell 及其进程组，开启了作业控制的前台程序
/// 在自己的进程组里收不到；忽略 SIGHUP 的程序在 shell 退出后成为孤儿并一直运行。
#[test]
fn closing_a_tab_also_ends_a_foreground_job_that_ignores_hangup() {
    let mut c = Client::start();
    let job = r#"$SIG{HUP} = "IGNORE"; $| = 1; print "$$\n"; sleep 100"#;
    c.spawn(1, "/bin/sh", &["-c", &format!("set -m; perl -e '{job}'")]);
    // 系统没有安装环境中指定的区域设置时 perl 会先输出警告，进程号在最后一行。
    let last = |c: &Client| c.text().trim().lines().last().map(str::to_owned);
    c.until(|c, _| last(c).is_some_and(|l| l.parse::<i32>().is_ok()));
    let pid: i32 = last(&c).unwrap().parse().unwrap();

    c.send(ToHelper::Close { tab: 1 });
    // 挂断之后过一段时间才发 SIGKILL；辅助进程要等它们全部退出才结束。
    let deadline = Instant::now() + WAIT + Duration::from_secs(2);
    let status = loop {
        if let Some(status) = c.child.try_wait().unwrap() {
            break status;
        }
        assert!(Instant::now() < deadline, "辅助进程没有退出");
        thread::sleep(Duration::from_millis(10));
    };
    assert!(status.success());
    assert!(!alive(pid), "忽略 SIGHUP 的前台作业还活着");
}

fn alive(pid: i32) -> bool {
    // 进程退出后可能留下僵尸进程（父进程是 sh 时由它回收）；kill(pid, 0) 返回失败说明进程
    // 已不存在。检查进程是否存在只能用 libc。
    #[allow(unsafe_code)]
    // SAFETY: 信号 0 只检查进程在不在，不发信号。
    let result = unsafe { libc::kill(pid, 0) };
    result == 0
}
