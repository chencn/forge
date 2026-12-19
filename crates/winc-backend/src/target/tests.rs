//! 连接目标的校验。

use super::*;

#[test]
fn options_metacharacters_and_separators_are_rejected() {
    // 以 `-` 开头会被 `ssh` 当作选项；其余字符在 shell 或路径中有特殊含义。
    for text in [
        "",
        "-oProxyCommand=sh",
        "host name",
        "host;reboot",
        "host$(id)",
        "host/path",
        "host\\path",
        "主机",
    ] {
        assert_eq!(Target::new(text), None, "{text:?}");
    }
    assert!(Target::new(&"a".repeat(200)).is_some());
    assert!(Target::new(&"a".repeat(201)).is_none());
}

#[test]
fn ipv6_addresses_are_written_in_brackets() {
    let target = Target::new("root@[2001:db8::1]:22022").unwrap();
    assert_eq!(
        (&*target.host(), target.port()),
        ("root@2001:db8::1", Some(22022))
    );
    let plain = Target::new("[::1]").unwrap();
    assert_eq!((&*plain.host(), plain.port()), ("::1", None));
    let scoped = Target::new("[fe80::1%eth0]").unwrap();
    assert_eq!(&*scoped.host(), "fe80::1%eth0");
    assert_eq!(
        Target::with_port("root@2001:db8::1", Some(22022)),
        Some(target)
    );
    assert_eq!(Target::with_port("::1", None), Some(plain.clone()));
    assert_eq!(Target::with_port("[::1]", None), Some(plain));
    for text in [
        "2001:db8::1",
        "[2001:db8::1",
        "2001:db8::1]",
        "[]",
        "[devbox]",
        "[10.0.0.8]",
        "[::1]22",
        "[::1]:",
        "[::1]:0",
        "x[::1]",
        "-o@[::1]",
        "[::1%]",
        "[::1%a b]",
        "[::1%$(id)]",
        "[[::1]]",
        "[::1]@host",
    ] {
        assert_eq!(Target::new(text), None, "{text:?}");
    }
    assert_eq!(Target::with_port("abc:22", None), None);
    assert_eq!(Target::with_port("-o@::1", None), None);
}
