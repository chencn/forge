//! 选项的 `discover`：读取、问题的位置、列出命令的检查与输出的每一行。

use super::super::authoring::check;
use super::super::issue::{Expected, Issue, Reason};
use super::super::*;
use super::expect;

/// 用权限、设置与输入拼出清单。
fn manifest(permissions: &str, settings: &str, inputs: &str) -> String {
    format!(
        r#"{{"id":"acme.py","name":"Py","version":"1.0.0","winc":">=0.2.0",
        "permissions":{permissions},"contributes":{{"settings":[{settings}],
        "inputs":[{inputs}]}}}}"#
    )
}

const SETTINGS: &str = r#"
    {"key":"token","title":"Token","type":"secret"},
    {"key":"venv","title":"Venv","type":"string","default":".venv"}"#;

/// 带有 `discover` 的选项设置 `python`。
fn python(discover: &str) -> String {
    format!(
        r#"{SETTINGS},{{"key":"python","title":"Python","type":"choice","discover":{discover}}}"#
    )
}

#[test]
fn discover_rejects_bad_sources_and_reports_where() {
    let at = |issue: Issue| issue.at("discover");
    for (discover, issue) in [
        ("{}", at(Reason::Empty.into())),
        ("[]", at(Reason::Type(Expected::Object).into())),
        (
            r#"{"files":["../python"]}"#,
            at(Issue::from(Reason::DiscoverPattern("../python".to_owned()))
                .index(0)
                .at("files")),
        ),
        (
            r#"{"files":["/usr/bin/python"]}"#,
            at(
                Issue::from(Reason::DiscoverPattern("/usr/bin/python".to_owned()))
                    .index(0)
                    .at("files"),
            ),
        ),
        (
            r#"{"files":{"default":["~python"]}}"#,
            at(Issue::from(Reason::DiscoverPattern("~python".to_owned()))
                .index(0)
                .at("default")
                .at("files")),
        ),
        (
            r#"{"files":{"bsd":["a"]}}"#,
            at(Issue::from(Reason::BadPlatformKey("bsd".to_owned()))
                .at("bsd")
                .on_key()
                .at("files")),
        ),
        (
            r#"{"path":["bin/python"]}"#,
            at(Issue::from(Reason::DiscoverName("bin/python".to_owned()))
                .index(0)
                .at("path")),
        ),
        (
            r#"{"path":["py","py"]}"#,
            at(Issue::from(Reason::Duplicate("\"py\"".to_owned()))
                .index(1)
                .at("path")),
        ),
        (
            r#"{"browse":"dir"}"#,
            at(Issue::from(Reason::NotOneOf(
                "\"dir\"".to_owned(),
                keys::DISCOVER_BROWSE,
            ))
            .at("browse")),
        ),
    ] {
        let plugin = Plugin::parse(&manifest("[]", &python(discover), ""), "0.2.500").unwrap();
        assert_eq!(plugin.settings.len(), 2, "{discover}");
        assert_eq!(
            plugin.problems,
            [expect::named("settings", 3, "python", issue)],
            "{discover}"
        );
    }
    let labels = r#"{"key":"python","title":"P","type":"choice","optionLabels":["A"],
        "discover":{"path":["py"]}}"#;
    let plugin = Plugin::parse(&manifest("[]", labels, ""), "0.2.500").unwrap();
    let issue = Issue::from(Reason::Missing("options"));
    assert_eq!(
        plugin.problems,
        [expect::named("settings", 1, "python", issue)]
    );
    let string =
        r#"{"key":"s","title":"S","type":"string","default":"","discover":{"path":["a"]}}"#;
    let text = r#"{"key":"t","title":"T","type":"text","discover":{"path":["a"]}}"#;
    let plugin = Plugin::parse(&manifest("[]", string, text), "0.2.500").unwrap();
    let not_for = |kind: &str| Issue::from(Reason::NotForType(kind.to_owned())).at("discover");
    let expected = [
        expect::named("settings", 1, "s", not_for("string")),
        expect::named("inputs", 1, "t", not_for("text")),
    ];
    assert_eq!(plugin.problems, expected);
}

#[test]
fn discover_commands_follow_command_rules_and_use_only_values_known_at_menu_time() {
    let command = |body: &str| python(&format!(r#"{{"command":{{{body}}}}}"#));
    let at = |issue: Issue| issue.at("command").at("discover");
    for (body, issue) in [
        (
            r#""command":"pyenv ${input:node}""#,
            Reason::DiscoverVariable("${input:node}".to_owned()),
        ),
        (
            r#""command":"pyenv","env":{"T":"${setting:token}"}"#,
            Reason::DiscoverVariable("${setting:token}".to_owned()),
        ),
        (
            r#""command":"pyenv ${file:path}""#,
            Reason::DiscoverVariable("${file:path}".to_owned()),
        ),
        (
            r#""command":"pyenv ${file:nearest:pyproject.toml}""#,
            Reason::DiscoverVariable("${file:nearest:pyproject.toml}".to_owned()),
        ),
    ] {
        let inputs = r#"{"key":"node","title":"Node","type":"text"}"#;
        let text = manifest(r#"["process"]"#, &command(body), inputs);
        let plugin = Plugin::parse(&text, "0.2.500").unwrap();
        assert_eq!(plugin.settings.len(), 2, "{body}");
        let expected = expect::named("settings", 3, "python", at(issue.into()));
        assert_eq!(plugin.problems, [expected], "{body}");
    }
    let unknown = command(r#""command":"pyenv","in":"terminal""#);
    let plugin = Plugin::parse(&manifest(r#"["process"]"#, &unknown, ""), "0.2.500").unwrap();
    assert_eq!(plugin.settings.len(), 2);
    let issue = Issue::from(Reason::UnknownKey(None, keys::DISCOVER_COMMAND_FIELDS));
    let issue = at(issue.at("in").on_key());
    assert_eq!(
        plugin.problems,
        [expect::named("settings", 3, "python", issue)]
    );

    // 权限须覆盖列出命令，与插件命令相同。
    let covered = r#"[{"kind":"process","command":"pyenv"}]"#;
    let listed = command(r#""command":"pyenv root""#);
    let plugin = Plugin::parse(&manifest(covered, &listed, ""), "0.2.500").unwrap();
    assert_eq!(plugin.problems, Vec::<String>::new());
    assert_eq!(plugin.settings.len(), 3);
    let other = command(r#""command":"python3 -c 1""#);
    let plugin = Plugin::parse(&manifest(covered, &other, ""), "0.2.500").unwrap();
    assert_eq!(plugin.settings.len(), 2);
    assert_eq!(plugin.problems.len(), 1);

    // `winc plugin check` 标出命令中的引用本身。
    let text = manifest(
        r#"["process"]"#,
        &command(r#""command":"pyenv ${setting:token}""#),
        "",
    );
    let problems = check(&text, "0.2.500");
    assert_eq!(problems.len(), 1);
    let line = text.lines().nth(problems[0].start.line).unwrap();
    let start: String = line.chars().skip(problems[0].start.column).collect();
    assert!(start.starts_with("${setting:token}"), "{start}");
}
