//! 远端终端里本机地址的测试：认出回环地址的网址，换成转发后本机的地址。

use super::*;

#[test]
fn loopback_urls_map_to_the_forwarded_local_port() {
    let cases: [(&str, (&str, u16), &str); 6] = [
        (
            "http://localhost:5173/",
            ("localhost", 5173),
            "http://localhost:6000/",
        ),
        (
            "http://127.0.0.1:8000/a?b#c",
            ("127.0.0.1", 8000),
            "http://127.0.0.1:6000/a?b#c",
        ),
        (
            "https://0.0.0.0:3000",
            ("0.0.0.0", 3000),
            "https://localhost:6000",
        ),
        ("http://[::1]:4200/x", ("::1", 4200), "http://[::1]:6000/x"),
        ("http://[::]:4200", ("::", 4200), "http://localhost:6000"),
        (
            "HTTP://LocalHost/",
            ("localhost", 80),
            "http://localhost:6000/",
        ),
    ];
    for (url, remote, local) in cases {
        let found = Loopback::parse(url).unwrap();
        assert_eq!((found.host.as_str(), found.port), remote, "{url}");
        assert_eq!(found.local_url(6000), local, "{url}");
    }
    for other in [
        "https://example.com:5173/",
        "http://localhost.example:80/",
        "ftp://localhost:21/",
        "http://localhost:0/",
        "http://localhost:99999/",
    ] {
        assert_eq!(Loopback::parse(other), None, "{other}");
    }
}
