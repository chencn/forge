//! 辅助进程的单元测试：覆盖历史回答分条、粘贴的收发判断、行的编码长度和待写入的字节。

use super::*;

fn line(text: &str) -> Line {
    Line {
        text: text.into(),
        ..Line::default()
    }
}

/// 分条按行数累加字节数，行号跟着走，`more` 只在最后一段为 `false`。
#[test]
fn a_long_history_reply_is_split_without_losing_lines() {
    let lines: Vec<Line> = (0..10).map(|i| line(&format!("line{i}"))).collect();
    let limit = lines[0].encoded_len() * 3;
    let chunks = split_lines(100, lines, limit);
    let starts: Vec<u64> = chunks.iter().map(|c| c.0).collect();
    assert_eq!(starts, [100, 103, 106, 109]);
    let more: Vec<bool> = chunks.iter().map(|c| c.2).collect();
    assert_eq!(more, [true, true, true, false]);
    let text: Vec<&str> = chunks
        .iter()
        .flat_map(|c| &c.1)
        .map(Line::trimmed)
        .collect();
    assert_eq!(text.len(), 10);
    assert_eq!(text[9], "line9");
}

#[test]
fn a_paste_is_kept_or_dropped_whole() {
    const MB: usize = 1 << 20;
    // 前面已积压 15 MiB：3 MiB 的粘贴整次丢弃，后面两段也不收，下一次单独按键仍然收下。
    let mut pasting = None;
    let pending = 15 * MB;
    assert!(!admit(&mut pasting, pending, MB, 2 * MB as u64));
    assert!(!admit(&mut pasting, pending - MB, MB, MB as u64));
    assert!(!admit(&mut pasting, 0, MB, 0));
    assert!(admit(&mut pasting, 0, 1, 0));
    // 已收下的粘贴：后面几段仍然收下，即使这期间又积压了其他输入。
    assert!(admit(&mut pasting, 0, MB, 2 * MB as u64));
    assert!(admit(&mut pasting, 15 * MB, MB, MB as u64));
    assert!(admit(&mut pasting, 16 * MB, MB, 0));
    assert_eq!(pasting, None);
}

/// 回归测试：不带 close-on-exec 的描述符由 `close_inherited_on_exec` 补上标志。
///
/// 触发条件：主程序把不带该标志的描述符（例如系统库打开的）原样传给辅助进程，这些描述符会
/// 一路传进每个终端里的 shell。
#[cfg(unix)]
#[test]
#[allow(unsafe_code)] // 测试要自己 `dup` 一个不带 close-on-exec 的描述符
fn inherited_descriptors_are_closed_on_exec() {
    use std::os::fd::AsRawFd;
    let file = std::fs::File::open("/dev/null").unwrap();
    // SAFETY: `dup` 复制一个有效的描述符，新描述符不带 close-on-exec；用完下面关掉。
    let fd = unsafe { libc::dup(file.as_raw_fd()) };
    assert!(fd > 2);
    // SAFETY: 只读描述符的标志位。
    let flags = |fd| unsafe { libc::fcntl(fd, libc::F_GETFD) };
    assert_eq!(flags(fd) & libc::FD_CLOEXEC, 0);
    assert!(pty::close_inherited_on_exec() > 0);
    assert_ne!(flags(fd) & libc::FD_CLOEXEC, 0);
    // SAFETY: `fd` 是上面 `dup` 出来的，只关这一次。
    unsafe { libc::close(fd) };
}

#[test]
fn pending_input_keeps_the_unwritten_bytes_in_order() {
    let mut input = PendingInput::default();
    input.extend(b"abcdef");
    input.advance(2);
    assert_eq!(input.bytes(), b"cdef");
    input.extend(b"gh");
    assert_eq!(input.bytes(), b"cdefgh");
    // 已写入的部分超过一半：移动剩余的字节，内容不变。
    input.advance(3);
    assert_eq!(input.start, 0);
    assert_eq!(input.bytes(), b"fgh");
    assert_eq!(input.len(), 3);
    input.advance(3);
    assert!(input.is_empty());
}

/// 外层终端和复用器的会话变量不传给 shell，用户自己的变量保留；缺少区域设置时只声明编码。
#[test]
fn the_shell_environment_drops_the_outer_session_and_declares_utf8() {
    let pair = |k: &str, v: &str| (k.as_bytes().to_vec(), v.as_bytes().to_vec());
    let env = environment(vec![
        pair("PATH", "/bin"),
        pair("TMUX", "/tmp/tmux-1/default,1,0"),
        pair("TMUX_PANE", "%1"),
        pair("COLUMNS", "80"),
        pair("VSCODE_INJECTION", "1"),
        pair("KITTY_WINDOW_ID", "3"),
        pair("TERM", "screen"),
        pair("WINC_NONCE", "x"),
        pair("WINC_PROMPT", "0"),
        pair("WINC_TERMINAL", "/tmp/winc-app.sock"),
        pair("SSH_AUTH_SOCK", "/tmp/agent"),
    ]);
    let get = |key: &str| lookup(&env, key.as_bytes());
    for gone in [
        "TMUX",
        "TMUX_PANE",
        "COLUMNS",
        "VSCODE_INJECTION",
        "KITTY_WINDOW_ID",
        "WINC_NONCE",
    ] {
        assert_eq!(get(gone), None, "{gone}");
    }
    assert_eq!(get("PATH"), Some(&b"/bin"[..]));
    assert_eq!(get("SSH_AUTH_SOCK"), Some(&b"/tmp/agent"[..]));
    assert_eq!(get("WINC_PROMPT"), Some(&b"0"[..]));
    assert_eq!(get("WINC_TERMINAL"), Some(&b"/tmp/winc-app.sock"[..]));
    assert_eq!(get("TERM"), Some(&b"xterm-256color"[..]));
    // Windows 上也补。
    let utf8: &[u8] = if cfg!(target_os = "macos") {
        b"UTF-8"
    } else {
        b"C.UTF-8"
    };
    assert_eq!(get("LC_CTYPE"), Some(utf8));

    // 已有区域设置时不改。
    let env = environment(vec![pair("LANG", "zh_CN.UTF-8")]);
    assert_eq!(lookup(&env, b"LC_CTYPE"), None);
}

#[cfg(unix)]
#[test]
fn background_budget_caps_feed_work_per_turn() {
    let payload = vec![b'x'; BACKGROUND_BUDGET * 3];

    let mut bg = Terminal::new(80, 24, 100);
    let mut total = 0;
    let fed_bg = feed(&mut bg, &payload, &mut total, BACKGROUND_BUDGET);
    assert_eq!(fed_bg, BACKGROUND_BUDGET);
    assert_eq!(total, BACKGROUND_BUDGET);

    let mut fg = Terminal::new(80, 24, 100);
    let mut total = 0;
    let fed_fg = feed(&mut fg, &payload, &mut total, READ_BUDGET);
    assert_eq!(fed_fg, payload.len());
}

/// 恢复上次输出后：非重画伪终端保留光标位置并能以该位置应答 `ESC[6n]`（供发布版 ConPTY 继承）；
/// 重画伪终端把恢复内容推入回滚缓冲并将光标归位到 `(1, 1)`。
#[test]
fn restore_output_preserves_cursor_or_clears_for_repainting_pty() {
    let replay = b"old line 1\r\nold line 2\r\n";

    let mut inherited = Terminal::new(80, 24, 100);
    restore_output(&mut inherited, replay, false);
    inherited.feed(b"\x1b[6n");
    assert_eq!(inherited.take_responses(), b"\x1b[3;1R");

    let mut repainting = Terminal::new(80, 24, 100);
    restore_output(&mut repainting, replay, true);
    repainting.feed(b"\x1b[6n");
    assert_eq!(repainting.take_responses(), b"\x1b[1;1R");
    let (_, lines) = repainting.history(0, 10);
    assert!(lines.iter().any(|l| l.trimmed() == "old line 1"));
    assert!(lines.iter().any(|l| l.trimmed() == "old line 2"));
}
