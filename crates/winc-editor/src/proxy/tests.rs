//! `proxy` 的测试：系统代理设置的解析、换成环境变量、例外列表，已有代理变量与自定义地址的先后。

use super::*;

#[test]
fn a_custom_proxy_replaces_inherited_variables_but_keeps_their_exceptions() {
    let custom = |address: &str| {
        let config = Config {
            network_proxy: Some(address.to_owned()),
            ..Config::default()
        };
        Settings::from_config(&config)
    };
    let inherited = |var: &str| PROXY_VARS.contains(&var).then(|| "http://corp:8080".into());
    let mut command = Command::new("git");
    command.env("HTTPS_PROXY", "http://mine:1");
    custom("u:p@[::1]:8080").apply(&mut command, inherited);
    for var in PROXY_VARS {
        let value = variable(&command, var, &inherited);
        assert_eq!(
            value.as_deref(),
            Some(OsStr::new("http://u:p@[::1]:8080")),
            "{var}"
        );
    }
    // 没有例外列表时本机地址不经代理，已有的例外列表保留。
    let bypass = variable(&command, "no_proxy", &inherited);
    assert_eq!(
        bypass.as_deref(),
        Some(OsStr::new("localhost,127.0.0.1,::1"))
    );
    let mut command = Command::new("curl");
    let listed = |var: &str| (var == "NO_PROXY").then(|| "internal.example".into());
    custom("proxy.example:8080").apply(&mut command, listed);
    let bypass = variable(&command, "no_proxy", &listed);
    assert_eq!(bypass.as_deref(), Some(OsStr::new("internal.example")));

    // 无效的地址不用于联网，按未填写处理。
    let mut command = Command::new("curl");
    custom("proxy").apply(&mut command, inherited);
    assert_eq!(command.get_envs().count(), 0);
}
