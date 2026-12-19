//! 序列解析辅助函数的测试：base64 解码、`file://` 地址取路径、256 色表的颜色值。

use super::*;

#[test]
fn malformed_or_unsigned_open_requests_are_ignored() {
    let mut terminal = crate::Terminal::new(80, 24, 0);
    let send = |terminal: &mut crate::Terminal, request: &str| {
        terminal.feed(format!("\x1b]777;winc-open;{request}\x07").as_bytes());
        assert!(terminal.take_events().is_empty(), "{request}");
    };
    send(&mut terminal, "nonce=secret;file;0;0;/a.rs");
    terminal.set_nonce(String::new());
    send(&mut terminal, "nonce=;file;0;0;/a.rs");
    terminal.set_nonce("secret".into());
    for request in [
        "nonce=wrong;file;0;0;/a.rs",
        "file;0;0;/a.rs",
        "nonce=secret;file;0;0;/a.rs;extra",
        "nonce=secret;other;0;0;/a.rs",
        "nonce=secret;file;0;0;a.rs",
        "nonce=secret;file;0;0;",
        "nonce=secret;file;0;0;/a%00.rs",
        "nonce=secret;file;0;0;/a%0A.rs",
        "nonce=secret;file;0;0;/a%7F.rs",
        "nonce=secret;file;0;0;/a%C2%85.rs",
        "nonce=secret;file;0;0;/a/%2e%2e/b.rs",
        "nonce=secret;dir;1;0;/src",
        "nonce=secret;dir;0;1;/src",
        "nonce=secret;file;0;1;/a.rs",
        "nonce=secret;file;+1;0;/a.rs",
        "nonce=secret;file;18446744073709551616;0;/a.rs",
    ] {
        send(&mut terminal, request);
    }
    send(
        &mut terminal,
        &format!("nonce=secret;file;0;0;/{}", "x".repeat(MAX_OPEN)),
    );
}
