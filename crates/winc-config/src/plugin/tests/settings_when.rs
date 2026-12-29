//! 设置项的显示条件：读取本插件设置，检查引用的设置与取值。

use super::super::*;

fn manifest(settings: &str) -> String {
    format!(
        r#"{{"id":"acme.fim","name":"FIM","version":"1.0.0","winc":">=0.2.0",
        "contributes":{{"settings":[{settings}]}}}}"#
    )
}

#[test]
fn invalid_setting_when_conditions_drop_only_the_affected_setting() {
    let text = manifest(
        r#"
        {"key":"provider","title":"Provider","type":"choice",
         "options":["local","remote"],"default":"local"},
        {"key":"token","title":"Token","type":"secret"},
        {"key":"features","title":"Features","type":"flags",
         "options":["a","b"],"default":["a"]},
        {"key":"unknown","title":"Unknown","type":"string","default":"",
         "when":{"settings":{"missing":["x"]}}},
        {"key":"secretRef","title":"Secret ref","type":"string","default":"",
         "when":{"settings":{"token":["x"]}}},
        {"key":"flagsRef","title":"Flags ref","type":"string","default":"",
         "when":{"settings":{"features":["a"]}}},
        {"key":"badValue","title":"Bad value","type":"string","default":"",
         "when":{"settings":{"provider":["other"]}}},
        {"key":"selfRef","title":"Self ref","type":"bool","default":false,
         "when":{"settings":{"selfRef":true}}}
        "#,
    );
    let plugin = Plugin::parse(&text, "0.2.500").unwrap();
    let keys: Vec<_> = plugin
        .settings
        .iter()
        .map(|setting| setting.key.as_str())
        .collect();
    assert_eq!(keys, ["provider", "token", "features"]);
    assert!(
        plugin
            .problems
            .iter()
            .any(|problem| problem.contains("missing")),
        "{:?}",
        plugin.problems
    );
}
