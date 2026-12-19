//! 显示条件中按运行主机的系统判断的字段。

use super::*;

#[test]
fn platforms_condition_waits_for_the_remote_system_and_follows_it() {
    let plugin = Plugin::parse(
        r#"{"id":"acme.hosts","name":"Hosts","version":"1.0.0","winc":">=0.2.0",
            "contributes":{"menus":[
                {"command":"selectAll","where":["editor"],"when":{"platforms":["linux"]}},
                {"command":"selectAll","where":["editor"],
                 "when":{"platforms":["macos","linux"]}},
                {"command":"selectAll","where":["editor"],"when":{"remote":true}}
            ]}}"#,
        "0.2.500",
    )
    .unwrap();
    let conditions: Vec<_> = (plugin.menus.iter())
        .map(|menu| Conditions::new(&menu.when, true))
        .collect();
    let holds = |platform: Option<Platform>| -> Vec<bool> {
        let input = MatchInput {
            language: None,
            lower_name: None,
            name: None,
            windows: platform == Some(Platform::Windows),
            windows_name: None,
            root: None,
            git_hosts: None,
            remote: true,
            platform,
        };
        conditions.iter().map(|when| when.matches(&input)).collect()
    };
    // 远端主机的系统尚未识别时，只有同时列出 macOS 和 Linux 的条件成立。
    assert_eq!(holds(None), [false, true, true]);
    // 识别之后按实际的系统判断。
    assert_eq!(holds(Some(Platform::Linux)), [true, true, true]);
    assert_eq!(holds(Some(Platform::Macos)), [false, true, true]);
    assert_eq!(holds(Some(Platform::Windows)), [false, false, true]);
}

#[test]
fn compound_extensions_are_accepted_and_match_the_file_name_suffix() {
    let manifest = |extensions: &str| {
        format!(
            r#"{{"id":"acme.blade","name":"Blade","version":"1.0.0","winc":">=0.2.0",
                "contributes":{{
                    "languages":[{{"language":"php","extensions":[{extensions}]}}],
                    "menus":[{{"command":"selectAll","where":["editor"],
                               "when":{{"extensions":[{extensions}]}}}}]
                }}}}"#
        )
    };
    let problems = |extensions: &str| {
        let plugin = Plugin::parse(&manifest(extensions), "0.2.500").unwrap();
        plugin.problems.len()
    };
    assert_eq!(problems(r#""blade.php""#), 0);
    for bad in [r#""blade.""#, r#"".php""#, r#""blade..php""#] {
        assert!(problems(bad) > 0, "{bad}");
    }

    let plugin = Plugin::parse(&manifest(r#""test.ts""#), "0.2.500").unwrap();
    let conditions = Conditions::new(&plugin.menus[0].when, true);
    let holds = |name: &str| {
        let input = MatchInput {
            language: None,
            lower_name: Some(name.to_lowercase()),
            name: None,
            windows: false,
            windows_name: None,
            root: None,
            git_hosts: None,
            remote: false,
            platform: None,
        };
        conditions.matches(&input)
    };
    assert!(holds("a.test.ts"));
    assert!(holds("A.TEST.TS"));
    assert!(!holds("a.ts"));
    assert!(!holds(".test.ts"));
}
