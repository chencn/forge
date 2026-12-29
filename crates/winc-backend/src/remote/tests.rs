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

fn connected_session(name: &str) -> (Target, Session) {
    let target = Target::new(name).unwrap();
    let (requests, output) = io::pipe().unwrap();
    let (input, replies) = io::pipe().unwrap();
    thread::spawn(move || {
        let _ = serve(requests, replies);
    });
    register(target.clone(), Connection::over(input, output).unwrap());
    let session = Session::capture(&target).unwrap();
    (target, session)
}

/// 到达服务端时已经过期的写入不能覆盖文件，后续有效写入仍可使用同一连接。
#[cfg(unix)]
#[test]
fn expired_file_frame_cannot_replace_the_target() {
    use std::os::unix::ffi::OsStrExt;
    let (target, session) = connected_session("file-deadline");
    let connection = connection(&target).unwrap();
    let dir = std::env::temp_dir();
    let (path, file) = crate::local::create_temporary(&dir, "deadline", false).unwrap();
    drop(file);
    let native = path.as_os_str().as_bytes();
    let clock = connection.request(kind::CLOCK, &[]).unwrap();
    let payload = Writer::default()
        .bytes(native)
        .bytes(&[])
        .u64(64)
        .flag(true)
        .bytes(b"expired")
        .u64(u64::from_le_bytes(clock.try_into().unwrap()))
        .finish();
    assert!(connection.request(kind::FILE_UNTIL, &payload).is_err());
    assert!(std::fs::read(&path).unwrap().is_empty());
    let access = crate::fs::FileAccess {
        session: Some(&session),
        deadline: Instant::now() + Duration::from_secs(5),
        root: None,
        limit: 64,
        cancelled: &|| false,
    };
    access
        .transfer(&crate::virtual_path(&target, native), Some(b"current"))
        .unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"current");
    disconnect(&target);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn a_unix_name_stays_in_the_destination_folder_on_a_windows_host() {
    let target = Target::new("windows-copy").unwrap();
    let (input, _writer) = io::pipe().unwrap();
    let mut connection = Connection::attach(input, io::sink(), None);
    connection.host = Host::Windows(Shell::Cmd);
    register(target.clone(), connection);
    let from = crate::virtual_path(&Target::new("source").unwrap(), br"/src/..\notes.txt");
    let dir = crate::virtual_path(&target, b"/C:/project");
    let name = crate::carry_name(from.file_name().unwrap(), &from, &dir);
    let dest = crate::locate(&dir.join(name)).unwrap();
    disconnect(&target);
    assert_eq!(dest.path, b"/C:/project/..%5Cnotes.txt");
}

#[test]
fn remote_save_preserves_a_write_during_upload() {
    let (target, _session) = connected_session("save-during-upload");
    let (path, file) =
        crate::local::create_temporary(&std::env::temp_dir(), "upload", false).unwrap();
    drop(file);
    let remote = crate::virtual_path(&target, &crate::host_path::wire(&path));
    for version in [Some(crate::fs::metadata(&remote).unwrap()), None] {
        let options = crate::fs::SaveOptions {
            in_memory: true,
            expected: Some(&version),
            ..Default::default()
        };
        let result = crate::fs::save(&remote, &options, |out| {
            out.write_all(b"mine")?;
            out.flush()?;
            std::fs::write(&path, b"external edit")
        });
        assert!(
            matches!(result, Err(SaveError::Io(e)) if e.kind() == io::ErrorKind::AlreadyExists)
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"external edit");
        std::fs::remove_file(&path).unwrap();
    }
    disconnect(&target);
}

/// 分段保存不能发布缺失的内容，也不能覆盖受保护或已被替换的文件。
#[cfg(unix)]
#[test]
fn checked_upload_preserves_the_destination_on_failure() {
    use std::io::Read;
    let (target, session) = connected_session("checked-upload");
    let (path, file) =
        crate::local::create_temporary(&std::env::temp_dir(), "upload", false).unwrap();
    drop(file);
    std::fs::write(&path, b"original").unwrap();
    let remote = crate::virtual_path(&target, path.as_os_str().as_encoded_bytes());
    let access = crate::fs::FileAccess {
        session: Some(&session),
        deadline: Instant::now() + Duration::from_secs(5),
        root: None,
        limit: UPLOAD_CHUNK + 1,
        cancelled: &|| false,
    };
    let mut version = None;
    access
        .read_into_checked(&remote, &mut io::sink(), &mut version)
        .unwrap();
    let save = |source: &mut dyn io::Read, len, protected: &[std::path::PathBuf]| {
        let mut expected = version;
        access
            .write_from_checked(&remote, source, len, &mut expected, protected)
            .unwrap_err()
            .kind()
    };
    assert_eq!(
        save(
            &mut io::repeat(1).take(UPLOAD_CHUNK as u64),
            UPLOAD_CHUNK + 1,
            &[]
        ),
        io::ErrorKind::UnexpectedEof
    );
    assert_eq!(
        save(&mut &b"x"[..], 1, std::slice::from_ref(&remote)),
        io::ErrorKind::AlreadyExists
    );
    assert_eq!(std::fs::read(&path).unwrap(), b"original");
    std::fs::write(&path, b"changed").unwrap();
    assert_eq!(save(&mut &b"x"[..], 1, &[]), io::ErrorKind::AlreadyExists);
    assert_eq!(std::fs::read(&path).unwrap(), b"changed");
    disconnect(&target);
    std::fs::remove_file(path).unwrap();
}

/// 写入端被占用时仍按时返回，更换连接后旧会话不能再发起请求。
#[test]
fn queued_requests_expire_and_cannot_cross_a_reconnect() {
    let (target, session) = connected_session("limited-session");
    let connection = connection(&target).unwrap();
    connection.link.set_stalled(true);
    assert!(Session::capture(&target).is_none());
    connection.link.set_stalled(false);
    // 标准错误持续到达时，在处理下一帧前检查取消。
    let (send, receive) = mpsc::channel();
    let (token, _) = connection.link.reserve().unwrap();
    let mut stream = Running::new(Arc::clone(&connection), token, receive, None, None);
    for stream in [kind::STDERR, kind::STDOUT] {
        let payload = Writer::default().u8(stream).bytes(b"x").finish();
        send.send(Frame {
            kind: kind::CHUNK,
            id: token,
            payload,
        })
        .unwrap();
    }
    let cancelled = Arc::new(AtomicBool::new(false));
    let signal = Arc::clone(&cancelled);
    stream.forward_stderr(move |_| signal.store(true, Ordering::Relaxed));
    let error = stream
        .read_cancellable(&mut [0], &|| cancelled.load(Ordering::Relaxed))
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Interrupted);
    drop(stream);
    let held = connection.link.output.lock().unwrap();
    let id = connection.link.waiting.lock().unwrap().next;
    let dir = crate::virtual_path(&target, b"/");
    let deadline = Instant::now() + Duration::from_millis(50);
    let error = session
        .spawn(&dir, Exec::new("unused"), deadline, &|| false)
        .err()
        .unwrap();
    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    assert!(
        !connection
            .link
            .waiting
            .lock()
            .unwrap()
            .replies
            .contains_key(&id)
    );
    drop(held);
    let (_, replacement) = connected_session("limited-session");
    assert!(!session.current());
    assert!(replacement.current());
    let deadline = Instant::now() + Duration::from_secs(1);
    assert!(
        session
            .spawn(&dir, Exec::new("unused"), deadline, &|| false)
            .is_err()
    );
    disconnect(&target);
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

#[cfg(unix)]
#[test]
fn command_exit_drains_a_descendant_pipe_without_changing_the_exit_code() {
    use std::io::Read;

    let (target, session) = connected_session("exit-with-open-pipe");
    let dir = crate::virtual_path(&target, b"/");
    let exec = Exec::new("/bin/sh")
        .arg("-c")
        .arg("/bin/sleep 3 & printf 'fixture\\n'; exit 7");
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut running = session.spawn(&dir, exec, deadline, &|| false).unwrap();
    let mut bytes = Vec::new();
    let delivered = running.read_to_end(&mut bytes);
    let code = running.code();
    disconnect(&target);
    delivered.unwrap();
    assert_eq!(bytes, b"fixture\n");
    assert_eq!(code, Some(Some(7)));
}

#[test]
fn an_old_helper_is_rejected_before_opening_a_file() {
    let (mut requests, output) = io::pipe().unwrap();
    let (input, mut replies) = io::pipe().unwrap();
    let old = thread::spawn(move || {
        let hello = wire::read_frame(&mut requests).unwrap().unwrap();
        assert_eq!(hello.kind, kind::HELLO);
        wire::write_frame(&mut replies, kind::OK, hello.id, &4u32.to_le_bytes()).unwrap();
        assert!(wire::read_frame(&mut requests).unwrap().is_none());
    });
    let error = match Connection::over(input, output) {
        Ok(_) => panic!("protocol v4 should not be accepted"),
        Err(error) => error,
    };
    assert_eq!(error.kind(), io::ErrorKind::Unsupported);
    assert_eq!(error.to_string(), "protocol version mismatch");
    old.join().unwrap();
}

#[test]
fn full_open_prefix_does_not_hide_readable_tail() {
    use std::io::Read;

    let mut metadata = crate::fs::metadata(std::env::current_exe().unwrap()).unwrap();
    let target = Target::new("prefix-tail-fixture").unwrap();
    let (mut requests, output) = io::pipe().unwrap();
    let (input, mut replies) = io::pipe().unwrap();
    let responder = thread::spawn(move || {
        let hello = wire::read_frame(&mut requests).unwrap().unwrap();
        assert_eq!(hello.kind, kind::HELLO);
        wire::write_frame(
            &mut replies,
            kind::OK,
            hello.id,
            &wire::VERSION.to_le_bytes(),
        )
        .unwrap();
        let open = wire::read_frame(&mut requests).unwrap().unwrap();
        assert_eq!(open.kind, kind::OPEN);
        let mut params = Reader::new(&open.payload);
        assert_eq!(params.bytes().unwrap(), b"/fixture.txt");
        let prefix = vec![b'a'; params.u32().unwrap() as usize];
        metadata.len = prefix.len() as u64;
        let response = wire::write_metadata(Writer::default(), &metadata)
            .bytes(b"/fixture.txt")
            .bytes(&prefix)
            .finish();
        wire::write_frame(&mut replies, kind::OK, open.id, &response).unwrap();
        if let Some(read) = wire::read_frame(&mut requests).unwrap() {
            assert_eq!(read.kind, kind::READ);
            let response = Writer::default().bytes(b"tail").u8(1).finish();
            wire::write_frame(&mut replies, kind::OK, read.id, &response).unwrap();
        }
        prefix.len()
    });
    register(target.clone(), Connection::over(input, output).unwrap());
    let mut opened = crate::fs::open(crate::virtual_path(&target, b"/fixture.txt"), 32).unwrap();
    let mut bytes = Vec::new();
    opened.reader().unwrap().read_to_end(&mut bytes).unwrap();
    disconnect(&target);
    let len = responder.join().unwrap();
    assert_eq!(bytes.len(), len + 4);
    assert_eq!(&bytes[len..], b"tail");
}

/// 越出 `access.root` 的超长分段上传不会在范围外创建临时文件，失败的多段上传只产生一个错误应答且不破坏后续请求。
#[cfg(unix)]
#[test]
fn oversized_upload_confines_root_before_spill_and_emits_single_error() {
    use std::io::Read;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    struct Cleanup(PathBuf, PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::set_permissions(&self.1, std::fs::Permissions::from_mode(0o755));
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    let (target, session) = connected_session("checked-upload-confinement");
    let base = std::env::temp_dir().join(format!("winc-upload-root-{}", std::process::id()));
    let allowed = base.join("allowed");
    let outside = base.join("outside");
    let _cleanup = Cleanup(base.clone(), outside.clone());
    let _ = std::fs::set_permissions(&outside, std::fs::Permissions::from_mode(0o755));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&allowed).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, allowed.join("escape")).unwrap();
    std::fs::set_permissions(&outside, std::fs::Permissions::from_mode(0o555)).unwrap();

    let remote_root = crate::virtual_path(&target, allowed.as_os_str().as_encoded_bytes());
    let access = crate::fs::FileAccess {
        session: Some(&session),
        deadline: Instant::now() + Duration::from_secs(5),
        root: Some(&remote_root),
        limit: wire::UPLOAD_MAX + 1,
        cancelled: &|| false,
    };

    for escaped in [outside.join("big.bin"), allowed.join("escape/big.bin")] {
        let remote_escaped = crate::virtual_path(&target, escaped.as_os_str().as_encoded_bytes());
        let mut source = io::repeat(b'x').take(wire::UPLOAD_MAX as u64 + 1);
        let mut version = None;
        let err = access
            .write_from_checked(
                &remote_escaped,
                &mut source,
                wire::UPLOAD_MAX + 1,
                &mut version,
                &[],
            )
            .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
    }
    assert!(std::fs::read_dir(&outside).unwrap().next().is_none());

    let ok_remote = crate::virtual_path(
        &target,
        allowed.join("after.txt").as_os_str().as_encoded_bytes(),
    );
    let mut created = None;
    access
        .write_from_checked(&ok_remote, &mut &b"intact"[..], 6, &mut created, &[])
        .unwrap();
    assert_eq!(access.transfer(&ok_remote, None).unwrap(), b"intact");
    disconnect(&target);

    // 原始帧流水线：无论在 `SAVE_BEGIN` 即被拒绝，还是在 `Spool` 后台线程转存失败后继续收到后续分段与结束帧，
    // 每个失败请求号都严格只回一帧 `ERROR`。
    let blocker = allowed.join("not-a-dir");
    std::fs::write(&blocker, b"file").unwrap();
    let (mut client_in, server_out) = io::pipe().unwrap();
    let (server_in, mut client_out) = io::pipe().unwrap();
    let server = thread::spawn(move || serve(server_in, server_out));
    let checked_end = |path: &Path, root: &[u8]| {
        Writer::default()
            .bytes(&crate::host_path::wire(path))
            .bytes(root)
            .u64(wire::UPLOAD_MAX as u64 + 1)
            .flag(true)
            .bytes(&[])
            .flag(false)
            .u8(2)
            .flag(true)
            .u32(0)
            .u64(u64::MAX)
            .finish()
    };

    let outside_target = outside.join("pipelined-outside.bin");
    let wire_allowed = crate::host_path::wire(&allowed);
    let begin_outside = Writer::default()
        .bytes(&crate::host_path::wire(&outside_target))
        .flag(false)
        .flag(false)
        .u64(wire::UPLOAD_MAX as u64 + 1)
        .bytes(&wire_allowed)
        .finish();
    wire::write_frame(&mut client_out, kind::SAVE_BEGIN, 41, &begin_outside).unwrap();
    wire::write_frame(&mut client_out, kind::SAVE_DATA, 41, &[b'x'; 512]).unwrap();
    wire::write_frame(
        &mut client_out,
        kind::SAVE_END,
        41,
        &checked_end(&outside_target, &wire_allowed),
    )
    .unwrap();
    let rejected = wire::read_frame(&mut client_in).unwrap().unwrap();
    assert_eq!((rejected.id, rejected.kind), (41, kind::ERROR));

    let spool_target = blocker.join("pipelined-spool.bin");
    let begin_spool = Writer::default()
        .bytes(&crate::host_path::wire(&spool_target))
        .flag(false)
        .flag(false)
        .u64(wire::UPLOAD_MAX as u64 + 1)
        .bytes(&[])
        .finish();
    wire::write_frame(&mut client_out, kind::SAVE_BEGIN, 42, &begin_spool).unwrap();
    wire::write_frame(&mut client_out, kind::SAVE_DATA, 42, &[b'z'; 1024]).unwrap();
    let first = wire::read_frame(&mut client_in).unwrap().unwrap();
    assert_eq!((first.id, first.kind), (42, kind::ERROR));
    for _ in 0..2 {
        wire::write_frame(&mut client_out, kind::SAVE_DATA, 42, &[b'z'; 1024]).unwrap();
    }
    wire::write_frame(
        &mut client_out,
        kind::SAVE_END,
        42,
        &checked_end(&spool_target, &[]),
    )
    .unwrap();
    wire::write_frame(&mut client_out, kind::PING, 43, &[]).unwrap();
    drop(client_out);

    let second = wire::read_frame(&mut client_in).unwrap().unwrap();
    assert_eq!((second.id, second.kind), (43, kind::OK));
    assert!(wire::read_frame(&mut client_in).unwrap().is_none());
    server.join().unwrap().unwrap();
}
