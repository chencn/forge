//! `web` 的测试：联网失败的归类，以及错误输出里的用户名和密码不外露。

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
