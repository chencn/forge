//! 运行外部程序的测试：大输入输出不会死锁、超时与取消会终止整个进程组、遗留的子进程不阻塞
//! 返回、输出超过上限即停止。

use super::*;
use crate::test_util::scratch;

fn sh(script: &str) -> Command {
    let mut command = Command::new("/bin/sh");
    command.args(["-c", script]).stderr(Stdio::piped());
    command
}

fn alive(pid: &str) -> bool {
    Command::new("kill")
        .args(["-0", pid.trim()])
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// 立即检查进程是否消失，被终止但尚未回收时每 20 毫秒重试一次，最多重试 50 次。
fn gone(pid: &str) -> bool {
    !alive(pid)
        || (0..50).any(|_| {
            thread::sleep(Duration::from_millis(20));
            !alive(pid)
        })
}

#[test]
fn large_input_and_output_do_not_deadlock() {
    let input = vec![b'x'; 1 << 20];
    let len = input.len();
    let output = run(
        &mut sh("cat"),
        input,
        Duration::from_secs(20),
        &Cancel::default(),
    )
    .unwrap();
    assert!(output.status.success());
    assert_eq!(output.stdout.len(), len);

    let output = run(
        &mut sh("echo oops >&2; exit 3"),
        Vec::new(),
        Duration::from_secs(5),
        &Cancel::default(),
    )
    .unwrap();
    assert_eq!(output.status.code(), Some(3));
    assert_eq!(output.stderr, b"oops\n");
}

#[test]
fn exit_keeps_the_group_owned_until_pipes_have_drained() {
    let mut command = sh("exit 7");
    command.stdout(Stdio::piped());
    let cancel = Cancel::default();
    let (mut child, registration) = spawn(&mut command, &cancel).unwrap();
    let pid = child.id();
    let stdout = pipe::capture(child.stdout.take(), &registration.group, None, None);
    let stderr = pipe::capture(child.stderr.take(), &registration.group, None, None);
    assert!(winc_backend::process::exited_unreaped(pid, true).unwrap());
    assert!(!cancel.is_idle());
    let (status, _, _) = registration.finish(
        child,
        Instant::now() + Duration::from_secs(5),
        Some(stdout),
        stderr,
    );
    assert_eq!(status.unwrap().code(), Some(7));
    assert!(cancel.is_idle());
}

#[test]
fn cancellation_ends_a_drain_even_if_its_output_stays_open() {
    let dir = scratch("cancel-drain");
    let pid = dir.join("pid");
    let mut command = Command::new("/bin/bash");
    command
        .args(["-c", r#"set -m; sleep 4 & echo $! > "$1""#, "bash"])
        .arg(&pid)
        .stderr(Stdio::piped());
    let cancel = Cancel::default();
    let handle = cancel.clone();
    let request = thread::spawn(move || {
        thread::sleep(Duration::from_millis(50));
        handle.cancel();
    });
    let began = Instant::now();
    let result = run(&mut command, Vec::new(), Duration::from_secs(2), &cancel);
    request.join().unwrap();
    if let Ok(escaped) = std::fs::read_to_string(&pid) {
        let _ = Command::new("kill").args(["-9", escaped.trim()]).status();
    }
    std::fs::remove_dir_all(dir).unwrap();
    assert!(matches!(result, Err(RunError::Cancelled)), "{result:?}");
    assert!(began.elapsed() < Duration::from_secs(1));
    assert!(cancel.is_idle());
}

#[test]
fn timeouts_kill_the_whole_group() {
    let started = Instant::now();
    let (result, [stdout, _]) = run_local(
        &mut sh("sleep 30 & echo $!; wait"),
        Feed::Once(Vec::new()),
        Duration::from_millis(300),
        &Cancel::default(),
        [None, None],
        [Some(MAX_OUTPUT); 2],
    );
    assert!(matches!(result, Err(RunError::Timeout)), "{result:?}");
    let pid = std::str::from_utf8(&stdout).unwrap().trim();
    assert!(pid.parse::<u32>().is_ok());
    assert!(started.elapsed() < Duration::from_secs(3));
    assert!(gone(pid), "孙进程也要杀掉");
}

#[test]
fn dropping_a_stream_stops_descendants_after_the_launcher_exits() {
    let mut stream = Stream::spawn(&mut sh("sleep 5 >&2 & echo $$ $!")).unwrap();
    // 读到第一条记录后让启动程序先退出，后台进程仍持有标准错误。
    let (pid, _) = stream
        .read_records(b'\n', 1, Duration::from_secs(2))
        .unwrap();
    let pids = std::str::from_utf8(&pid).unwrap();
    let (launcher, pid) = pids.split_once(' ').unwrap();
    assert!(winc_backend::process::exited_unreaped(launcher.parse().unwrap(), true).unwrap());
    assert!(alive(pid));
    drop(stream);
    assert!(gone(pid));
}

#[test]
fn stream_timeout_includes_waiting_after_stdout_closes() {
    let mut stream = Stream::spawn(&mut sh("exec 1>&-; exec sleep 2")).unwrap();
    let result = stream.read_records(b'\n', 1, Duration::from_millis(150));
    assert!(
        matches!(result, Err(StreamError::Run(RunError::Timeout))),
        "{result:?}"
    );
}

#[test]
fn cancelling_shared_streams_stops_each_remaining_process() {
    let cancel = Cancel::default();
    let start = || {
        Stream::spawn_cancellable(&mut sh("printf 'one\\ntwo\\n'; exec sleep 30"), &cancel).unwrap()
    };
    let mut streams = [start(), start()];
    // 取消后即使读取器中还有下一条记录，也不能继续交付。
    streams[0]
        .read_records(b'\n', 1, Duration::from_secs(2))
        .unwrap();
    drop(start()); // 一个仓库提前结束，不应注销其他仓库的进程。
    cancel.cancel();
    for stream in &mut streams {
        assert!(matches!(
            stream.read_records(b'\n', 1, Duration::from_secs(2)),
            Err(StreamError::Exited(_))
        ));
    }
}

#[test]
fn output_held_by_an_escaped_process_times_out_and_forgets_the_pid() {
    // 遗留的子进程不在程序的进程组中（终止进程组时影响不到它），并仍占用输出管道：到期限即
    // 放弃等待，并且清除已被回收的进程号（之后取消不会去终止可能已被复用的进程组）。
    let dir = scratch("escaped");
    let pid = dir.join("pid");
    // `set -m` 使后台任务自成进程组，`&` 返回前已设好，不必等子进程启动；`dash` 不支持，
    // 因此用 `bash`。
    let escaped = |script: &str| {
        let mut command = Command::new("/bin/bash");
        command
            .args(["-c", script])
            .arg("bash")
            .arg(&pid)
            .stderr(Stdio::piped());
        command
    };
    let mut command = escaped(r#"set -m; sleep 4 & echo $! > "$1""#);
    let cancel = Cancel::default();
    let timeout = Duration::from_millis(400);
    let cleanup = || {
        let escaped = std::fs::read_to_string(&pid).unwrap();
        let _ = Command::new("kill").args(["-9", escaped.trim()]).status();
    };
    let result = run(&mut command, Vec::new(), timeout, &cancel);
    cleanup();
    assert!(matches!(result, Err(RunError::Timeout)), "{result:?}");
    assert!(cancel.is_idle());

    let mut stream = Stream::spawn_cancellable(&mut command, &cancel).unwrap();
    let start = Instant::now();
    let result = stream.read_records(b'\n', 1, timeout);
    let elapsed = start.elapsed();
    cleanup();
    assert!(
        matches!(result, Err(StreamError::Run(RunError::Timeout))),
        "{result:?}"
    );
    assert!(elapsed < Duration::from_secs(2), "{elapsed:?}");
    assert!(cancel.is_idle());

    // 仅标准错误仍被占用时，保留命令的退出状态和已经收到的诊断。
    let mut command = escaped(r#"set -m; sleep 4 >&2 & echo $! > "$1"; echo oops >&2; exit 3"#);
    let mut stream = Stream::spawn(&mut command).unwrap();
    let result = stream.read_records(b'\n', 1, Duration::from_secs(2));
    cleanup();
    std::fs::remove_dir_all(dir).unwrap();
    assert!(
        matches!(&result, Err(StreamError::Exited(bytes)) if bytes == b"oops\n"),
        "{result:?}"
    );
}

#[test]
fn runaway_output_is_cut_off() {
    let result = run(
        Command::new("yes").arg("winc"),
        Vec::new(),
        Duration::from_secs(30),
        &Cancel::default(),
    );
    assert!(matches!(result, Err(RunError::TooLarge)), "{result:?}");
}

/// 后台命令只留末尾时输出多少都不终止，标准错误不计上限；要全部输出时超过上限即失败。
#[test]
fn background_output_is_bounded_only_when_all_of_it_is_kept() {
    // 两路各写 17 MiB，超过标准输出 16 MiB 的上限。
    let script = "head -c 17825792 /dev/zero | tr '\\0' a; \
                  head -c 17825792 /dev/zero | tr '\\0' b >&2; printf '中end'";
    let capture = |kept| {
        let cancel = Cancel::default();
        capture_background(
            &mut sh(script),
            Feed::Once(Vec::new()),
            &cancel,
            kept,
            |_, _| {},
        )
    };
    let tail = capture(Kept::Tail(5));
    assert_eq!(tail.exit, BackgroundExit::Code(0));
    assert_eq!((tail.stdout.as_str(), tail.cut), ("end", true));
    let whole = capture(Kept::Whole);
    assert!(
        matches!(whole.exit, BackgroundExit::Failed(_)),
        "{:?}",
        whole.exit
    );
}

#[test]
fn remote_questions_are_answered_by_the_local_askpass_program() {
    let dir = scratch("remote-askpass");
    let program = dir.join("askpass");
    let script = "#!/bin/sh\n[ \"$1\" = refuse ] && exit 1\n\
                  printf '%s|%s|%s\\n' \"$WINC_GIT_ASKPASS\" \"$SSH_ASKPASS_PROMPT\" \"$1\"\n";
    winc_backend::testing::write_script(&program, script);

    let mut command = Command::new("git");
    command.arg("fetch").env("LC_ALL", "C");
    assert!(Askpass::of(&command).is_none());
    command
        .env("GIT_ASKPASS", &program)
        .env("SSH_ASKPASS", &program)
        .env("SSH_ASKPASS_REQUIRE", "force")
        .env(crate::git::ASKPASS_ENDPOINT, "the-endpoint");
    let askpass = Askpass::of(&command).unwrap();
    let ask = |mode: &str, prompt: &str| winc_backend::remote::Ask {
        mode: mode.into(),
        prompt: prompt.into(),
    };
    let answer = |mode, prompt| askpass.answer(&ask(mode, prompt));
    assert_eq!(
        answer("", "Password: ").as_deref(),
        Some(&b"the-endpoint||Password: "[..])
    );
    assert_eq!(
        answer("confirm", "Trust?").as_deref(),
        Some(&b"the-endpoint|confirm|Trust?"[..])
    );
    assert_eq!(answer("", "refuse"), None);
    // 本机的 askpass 程序和端点不发到远端，其余显式设置的变量仍然传递。
    let mut plain = Command::new("git");
    plain.arg("fetch").env("LC_ALL", "C");
    let sent = |command: &Command| format!("{:?}", remote_exec(command, Vec::new()));
    assert_eq!(sent(&command), sent(&plain));
    std::fs::remove_dir_all(&dir).unwrap();
}
