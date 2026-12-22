//! `web` 的测试：请求地址、响应上限与错误信息脱敏。

use super::*;

#[test]
fn credentials_in_addresses_are_hidden() {
    assert_eq!(
        redact("curl: (5) bad proxy http://u:p@proxy.corp:8080/ and https://a@b"),
        "curl: (5) bad proxy http://proxy.corp:8080/ and https://b"
    );
    assert_eq!(redact("mail me at a@b.c"), "mail me at a@b.c");
    assert_eq!(
        redact("see https://winc.si/x?a=b@c"),
        "see https://winc.si/x?a=b@c"
    );
    assert_eq!(
        Failure::from_curl(Some(3), "curl: (3) http://u:p@x", false),
        Failure::Other("curl: (3) http://x".to_owned())
    );
}

#[test]
fn curl_requests_addresses_literally() {
    let curl = curl();
    assert!(curl.get_args().any(|arg| arg == "--globoff"));
}

#[cfg(unix)]
#[test]
fn bounded_download_drains_diagnostics_and_stops_at_overflow() {
    let (send, recv) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut cmd = command("sh");
        cmd.args(["-c", "head -c 262144 /dev/zero >&2; printf 123456789"]);
        let _ = send.send(bounded_output(&mut cmd, 4));
    });
    let output = recv
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap()
        .unwrap();
    // 多读一个字节让调用方区分恰好达到上限与超限。
    assert_eq!(output.stdout, b"12345");
    assert!(output.stderr.len() <= 16 * 1024);
}
