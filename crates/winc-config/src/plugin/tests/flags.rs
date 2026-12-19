//! 作为整个参数引用的布尔开关与多选：解析、引用位置与权限。

use super::super::issue::{Issue, Reason};
use super::super::*;
use super::expect;

/// 用权限、设置、输入与命令拼出清单。
fn manifest(permissions: &str, settings: &str, inputs: &str, commands: &str) -> String {
    format!(
        r#"{{"id":"acme.cc","name":"CC","version":"1.0.0","winc":">=0.2.0",
        "permissions":{permissions},"contributes":{{"settings":[{settings}],
        "inputs":[{inputs}],"commands":[{commands}]}}}}"#
    )
}

#[test]
fn flag_arguments_never_satisfy_a_permission_prefix() {
    let permissions = r#"[{"kind":"process","command":"tool","args":["--safe"]},
        {"kind":"process","command":"cc"}]"#;
    let boolean = r#"{"key":"mode","title":"Mode","type":"boolean","default":true,
        "flag":"--safe","offFlag":"--unsafe"}"#;
    let flags = r#"{"key":"mode","title":"Mode","type":"flags","default":["--safe"],
        "options":["--safe","--unsafe"]}"#;
    for (settings, on) in [(boolean, Json::Bool(true)), (flags, strings(&["--safe"]))] {
        let parse = |command: &str| {
            let command = format!(r#"{{"id":"c","title":"C","in":"terminal",{command}}}"#);
            Plugin::parse(&manifest(permissions, settings, "", &command), "0.2.500").unwrap()
        };
        let line = r#""command":"tool","shell":false,"args":["--safe","${setting:mode}"]"#;
        assert_eq!(parse(line).problems, Vec::<String>::new(), "{settings}");
        // 开关与多选的参数不算作权限要求的开头参数，即使展开后与之相同。
        let plugin = parse(r#""command":"tool","shell":false,"args":["${setting:mode}","x"]"#);
        let safe = Some(vec!["--safe".to_owned()]);
        assert_eq!(plugin.settings[0].arguments(&on), safe, "{settings}");
        let start = vec!["--safe".to_owned()];
        let issue = Issue::from(Reason::InvocationArgs("tool".to_owned(), start)).at("command");
        let expected = [expect::named("commands", 1, "c", issue)];
        assert_eq!(plugin.problems, expected, "{settings}");
        let line = r#""command":"cc ${setting:mode} a.c""#;
        assert_eq!(parse(line).problems, Vec::<String>::new(), "{settings}");
        // 位于开头的开关或多选可能展开为空，使后面的词成为程序，只有 `process` 权限能覆盖。
        let plugin = parse(r#""command":"${setting:mode} cc a.c""#);
        let issue = Issue::from(Reason::UncoveredLine).at("command");
        let expected = [expect::named("commands", 1, "c", issue)];
        assert_eq!(plugin.problems, expected, "{settings}");
    }
}

/// 由不重复的字符串组成的 JSON 数组。
fn strings(items: &[&str]) -> Json {
    Json::Array(
        items
            .iter()
            .map(|item| Json::String((*item).to_owned()))
            .collect(),
    )
}
