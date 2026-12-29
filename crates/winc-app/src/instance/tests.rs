//! 单实例转交的测试：消息编解码与版本兼容、套接字路径、规范路径与目录权限。

use super::*;

/// 打开 `path` 的目标；`line`、`col` 从 0 起，同消息中的写法。
fn target(path: &str, line: Option<usize>, col: Option<usize>) -> Target {
    Target {
        path: PathBuf::from(path),
        pos: line.map(|line| TargetPos::point(line as i64 + 1, col.map(|col| col + 1))),
    }
}

#[cfg(unix)]
#[test]
fn only_private_runtime_dirs_are_used() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("winc-runtime-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mode = |m| std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(m)).unwrap();
    mode(0o700);
    assert!(private_dir(&dir));
    // 别人能进的目录（例如大家共用的 /tmp）不用。
    mode(0o755);
    assert!(!private_dir(&dir));
    assert!(!private_dir(Path::new("/tmp")));
    assert!(!private_dir(&dir.join("missing")));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(unix)]
#[test]
fn paths_keep_symlinks_when_handed_over() {
    let dir = winc_config::files::canonicalize(std::env::temp_dir())
        .unwrap()
        .join(format!("winc-absolute-{}", std::process::id()));
    let real = dir.join("real");
    std::fs::create_dir_all(&real).unwrap();
    std::fs::write(real.join("a.txt"), "").unwrap();
    let link = dir.join("link");
    std::os::unix::fs::symlink(&real, &link).unwrap();

    // 经过符号链接的已有文件、新文件，以及所在目录也还不存在的新文件，都保留链接；`.` 和
    // `..` 按字面消去。
    assert_eq!(absolute(&link.join("a.txt")), link.join("a.txt"));
    assert_eq!(absolute(&link.join("new.txt")), link.join("new.txt"));
    assert_eq!(
        absolute(&link.join("sub/./deeper/../new.txt")),
        link.join("sub/new.txt")
    );

    // 相对路径相对于 shell 记下的当前目录，它与进程的当前目录是同一个目录时才用。
    assert_eq!(pick_cwd(Some(link.clone()), real.clone()), link);
    assert_eq!(pick_cwd(Some(dir.clone()), real.clone()), real);
    assert_eq!(pick_cwd(Some("relative".into()), real.clone()), real);
    assert_eq!(pick_cwd(None, real.clone()), real);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(any(unix, windows))]
#[test]
fn only_one_winc_waits_for_launches_and_gets_them() {
    let lock = AppLock::acquire().expect("拿到整个应用的锁");
    assert!(AppLock::acquire().is_none(), "同时只有一个 winc 拿得到");
    // 锁被持有时把目标交给持有者，对方拒绝时自己打开。
    assert!(matches!(claim(|| Handoff::Accepted), Claim::Forwarded));
    assert!(matches!(claim(|| Handoff::Refused), Claim::Own(None)));

    let (tx, rx) = std::sync::mpsc::channel();
    let listener = Listener::bind_app(move |launch, answer| {
        if answer.send(true).is_ok() {
            let _ = tx.send((launch, answer));
        }
    })
    .unwrap();
    // 没有目标也交：对方把当前窗口切到前台。激活令牌和要比较的文件随目标一起交出。
    let diff = Diff {
        left: PathBuf::from("/p/a"),
        right: PathBuf::from("/p/b"),
    };
    for (targets, diffs, token) in [
        (vec![target("/p/q", None, None)], Vec::new(), None),
        (Vec::new(), Vec::new(), None),
        (Vec::new(), Vec::new(), Some("winc-token")),
        (Vec::new(), vec![diff], Some("winc-token")),
    ] {
        let launch = Launch {
            targets,
            diffs,
            token: token.map(str::to_owned),
            ..Launch::default()
        };
        assert_eq!(forward_to_app(&launch), Handoff::Accepted);
        let (got, _) = rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
        assert_eq!(got, launch);
    }

    // 要求等待时，对方丢弃答复通道之前一直等着。
    let waiting = Launch {
        wait: true,
        ..Launch::with_targets(vec![target("/p/q", None, None)])
    };
    let caller = std::thread::spawn({
        let waiting = waiting.clone();
        move || forward_to_app(&waiting)
    });
    let (got, answer) = rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
    assert_eq!(got, waiting);
    std::thread::sleep(std::time::Duration::from_millis(100));
    assert!(!caller.is_finished());
    drop(answer);
    assert_eq!(caller.join().unwrap(), Handoff::Accepted);

    drop(listener);
    assert_ne!(
        forward_to_app(&Launch::default()),
        Handoff::Accepted,
        "不再等了：新进程自己开"
    );
    drop(lock);
    // 其他测试启动外部程序时，子进程在 exec 之前短暂继承锁文件的描述符，等它释放。
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
    let mut again = AppLock::acquire();
    while again.is_none() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(5));
        again = AppLock::acquire();
    }
    assert!(again.is_some(), "放开以后别的 winc 能拿到");
}

#[cfg(unix)]
#[test]
fn oversized_messages_are_dropped() {
    use std::io::{Read, Write};
    let path = std::env::temp_dir().join(format!("winc-big-{}.sock", std::process::id()));
    let (tx, rx) = std::sync::mpsc::channel();
    let listener = imp::Listener::bind_at(path.clone(), move |launch: Launch, answer| {
        if answer.send(true).is_ok() {
            let _ = tx.send(launch.targets);
        }
    })
    .unwrap();

    // 回归：消息不限长度时全部读进内存。超过上限的消息不交给界面线程，也不答复。
    let mut stream = std::os::unix::net::UnixStream::connect(&path).unwrap();
    // 前 `MESSAGE_LIMIT + 1` 字节和整条消息都是格式正确的消息，只能靠长度拒绝。
    let mut message = HELLO.as_bytes().to_vec();
    message.resize(imp::MESSAGE_LIMIT as usize + 1 - 3, b'a');
    message.extend_from_slice(b"\0\0\0/b\0\0\0");
    let _ = stream.write_all(&message);
    let _ = stream.shutdown(std::net::Shutdown::Write);
    let mut reply = Vec::new();
    let _ = stream.read_to_end(&mut reply);
    assert!(reply.is_empty());
    // 超长消息之后的正常消息仍然收下，且是收到的第一条。
    let targets = vec![target("/p/q", Some(1), None)];
    let launch = Launch {
        targets: targets.clone(),
        ..Launch::default()
    };
    assert_eq!(imp::forward_to(&path, &launch), Handoff::Accepted);
    let got = rx.recv_timeout(std::time::Duration::from_secs(2));
    assert_eq!(got, Ok(targets));
    drop(listener);
}

/// 回归 #2848：4 个并发命令行转交在首位尚未应答前必须同时抵达分发端，证明监听端并行处理
/// 而非串行排队阻塞（确定性同步，无定时等待与抖动）。
#[cfg(unix)]
#[test]
fn concurrent_handoffs_do_not_block_each_other() {
    let dir = std::env::temp_dir();
    let path = dir.join(format!("winc-concurrent-{}.sock", std::process::id()));
    let (tx, rx) = std::sync::mpsc::channel();
    let pending = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let listener = Listener::bind_at(path.clone(), {
        let pending = pending.clone();
        move |launch, answer| {
            let mut guard = pending.lock().unwrap();
            guard.push((launch.folders, answer));
            if guard.len() == INSTANCE_WORKERS {
                for (folders, answer) in guard.drain(..) {
                    if answer.send(true).is_ok() {
                        let _ = tx.send(folders);
                    }
                }
            }
        }
    })
    .unwrap();

    let workers: Vec<_> = (0..INSTANCE_WORKERS)
        .map(|i| {
            let path = path.clone();
            std::thread::spawn(move || {
                let launch = Launch {
                    folders: vec![PathBuf::from(format!("/remote/{i}"))],
                    ..Launch::default()
                };
                imp::forward_to(&path, &launch)
            })
        })
        .collect();
    for worker in workers {
        assert_eq!(worker.join().unwrap(), Handoff::Accepted);
    }
    let mut got = Vec::new();
    for _ in 0..INSTANCE_WORKERS {
        got.extend(rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap());
    }
    got.sort();
    assert_eq!(
        got,
        (0..INSTANCE_WORKERS)
            .map(|i| PathBuf::from(format!("/remote/{i}")))
            .collect::<Vec<_>>()
    );
    drop(listener);
}

/// 回归：消息不限长度时会全部读进内存；管道上的长度前缀超过上限时不读消息，也不交给界面线程。
#[cfg(windows)]
#[test]
fn oversized_pipe_messages_are_dropped() {
    let message = encode(&Launch {
        targets: vec![target(r"C:\p", None, None)],
        ..Launch::default()
    });
    let framed = |length: u64| {
        let mut bytes = length.to_le_bytes().to_vec();
        bytes.extend_from_slice(&message);
        std::io::Cursor::new(bytes)
    };
    let read = |mut bytes| imp::read_message(&mut bytes);
    assert_eq!(read(framed(message.len() as u64)).unwrap().targets.len(), 1);
    assert_eq!(read(framed(imp::MESSAGE_LIMIT + 1)), None);
    assert_eq!(read(framed(message.len() as u64 + 1)), None, "读不全");
}
