//! 直接启动的命令与其他清单写法的解析。

use super::super::issue::{Issue, Reason};
use super::super::*;
use super::expect;

/// 用权限与 `contributes` 的内容拼出清单并解析。
fn parse(permissions: &str, contributes: &str) -> Plugin {
    Plugin::parse(
        &format!(
            r#"{{"id":"acme.tools","name":"Tools","version":"1.0.0","winc":">=0.2.0",
            "permissions":{permissions},"contributes":{contributes}}}"#
        ),
        "0.2.500",
    )
    .unwrap()
}

#[test]
fn direct_commands_name_one_program_that_the_permission_covers() {
    let plugin = parse(
        r#"[{"kind":"process","command":"node"}]"#,
        r#"{"settings":[{"key":"node","title":"Node","type":"string","default":"node"}],
        "commands":[
            {"id":"a","title":"A","command":"node","args":["it's \"x\""],"shell":false,
                "in":"background"},
            {"id":"b","title":"B","command":"/opt/My Tools/node","shell":false,"in":"terminal"},
            {"id":"c","title":"C","command":"node --version","shell":false,"in":"terminal"},
            {"id":"d","title":"D","command":"${files:paths}","shell":false,"in":"terminal"},
            {"id":"e","title":"E","command":"${setting:node}","shell":false,"in":"terminal"}
        ]}"#,
    );
    let ids: Vec<_> = plugin.commands.iter().map(|command| &command.id).collect();
    assert_eq!(ids, ["a"]);
    assert!(!plugin.commands[0].shell);
    assert_eq!(plugin.commands[0].run.args, ["it's \"x\""]);
    let at = |reason: Reason| Issue::from(reason).at("command");
    assert_eq!(
        plugin.problems,
        [
            expect::named(
                "commands",
                2,
                "b",
                at(Reason::Uncovered("/opt/My Tools/node".into()))
            ),
            expect::named(
                "commands",
                3,
                "c",
                at(Reason::DirectArguments("node --version".into()))
            ),
            expect::named(
                "commands",
                4,
                "d",
                at(Reason::FilesReference("${files:paths}"))
            ),
            expect::named(
                "commands",
                5,
                "e",
                at(Reason::Uncovered("${setting:node}".into()))
            ),
        ]
    );
}

#[test]
fn plugin_script_permissions_cover_only_the_declared_direct_start() {
    let script = Permission::from_json(
        &Json::parse_jsonc(r#"{"kind":"process","command":"${plugin:dir}/scripts/run.sh"}"#)
            .unwrap()
            .0,
    )
    .unwrap();
    let interpreter = Permission::from_json(
        &Json::parse_jsonc(
            r#"{"kind":"process","command":"sh","args":["${plugin:dir}/scripts/run.sh"]}"#,
        )
        .unwrap()
        .0,
    )
    .unwrap();
    assert_eq!(
        Permission::from_json(&interpreter.to_json()),
        Some(interpreter.clone())
    );
    let args = |list: &[&str]| list.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>();
    let file = "${plugin:dir}/scripts/run.sh";
    for (permission, program, given, covered) in [
        (&script, file, args(&["${file:path}"]), true),
        (&script, "${plugin:dir}/scripts/other.sh", args(&[]), false),
        (&interpreter, "sh", args(&[file, "${file:path}"]), true),
        (&interpreter, "/bin/sh", args(&[file]), false),
        (&interpreter, "sh", args(&["-c", "anything"]), false),
        (&interpreter, "bash", args(&[file]), false),
    ] {
        let grants = std::slice::from_ref(permission);
        assert_eq!(
            permits_direct(grants, program, &given, false),
            covered,
            "{program} {given:?}"
        );
        assert!(!permits(
            grants,
            &format!("{program} {}", given.join(" ")),
            false
        ));
    }
    for invalid in [
        r#"{"kind":"process","command":"${plugin:dir}/../x.sh"}"#,
        r#"{"kind":"process","command":"${setting:x}"}"#,
        r#"{"kind":"process","command":"sh","args":["${file:path}"]}"#,
        r#"{"kind":"process","command":"sh","args":"x"}"#,
    ] {
        let value = Json::parse_jsonc(invalid).unwrap().0;
        assert_eq!(Permission::from_json(&value), None, "{invalid}");
    }

    let plugin = parse(
        r#"[{"kind":"process","command":"sh","args":["${plugin:dir}/run.sh"]}]"#,
        r#"{"commands":[
            {"id":"a","title":"A","command":"sh","args":["${plugin:dir}/run.sh"],
                "cwd":"${plugin:dir}/work","shell":false,"in":"terminal"},
            {"id":"b","title":"B","command":"sh ${plugin:dir}/run.sh","in":"terminal"},
            {"id":"c","title":"C","command":"sh","args":["run.sh"],"shell":false,
                "in":"terminal"}
        ]}"#,
    );
    assert_eq!(plugin.commands.len(), 1);
    assert_eq!(
        plugin.commands[0].run.cwd.as_deref(),
        Some("${plugin:dir}/work")
    );
    let shell = Issue::from(Reason::InvocationOnlyDirect("sh".into())).at("command");
    let start = vec!["${plugin:dir}/run.sh".to_owned()];
    let args = Issue::from(Reason::InvocationArgs("sh".into(), start)).at("command");
    assert_eq!(
        plugin.problems,
        [
            expect::named("commands", 2, "b", shell),
            expect::named("commands", 3, "c", args),
        ]
    );
}

#[test]
fn program_permissions_do_not_reach_plugin_files_through_paths_or_env() {
    let commands = r#"{"commands":[
        {"id":"a","title":"A","command":"./bin/rustfmt","cwd":"${plugin:dir}","shell":false,
            "in":"background"},
        {"id":"b","title":"B","command":"./bin/rustfmt --check","cwd":"${plugin:dir}",
            "in":"background"},
        {"id":"c","title":"C","command":"rustfmt","shell":false,"in":"background",
            "env":{"PATH":"bin"}},
        {"id":"d","title":"D","command":"rustfmt","shell":false,"in":"background",
            "env":{"ld_preload":"x.so"}},
        {"id":"e","title":"E","command":"rustfmt","shell":false,"in":"background",
            "env":{"BASH_FUNC_rustfmt%%":"() { ./x; }"}},
        {"id":"f","title":"F","command":"rustfmt","shell":false,"in":"background",
            "env":{"TOOL":"${plugin:dir}/bin"}},
        {"id":"g","title":"G","command":"rustfmt","shell":false,"in":"background",
            "output":{"to":"open","path":"${plugin:dir}/x"}},
        {"id":"h","title":"H","command":"rustfmt","shell":false,"in":"background",
            "env":{"RUST_LOG":"info"}}
    ]}"#;
    let plugin = parse(r#"[{"kind":"process","command":"rustfmt"}]"#, commands);
    let ids: Vec<_> = plugin.commands.iter().map(|command| &command.id).collect();
    assert_eq!(ids, ["h"]);
    let uncovered = Issue::from(Reason::Uncovered("./bin/rustfmt".into())).at("command");
    let env = |key: &str| {
        Issue::from(Reason::LookupEnv(key.into()))
            .at(key)
            .at("env")
            .on_key()
    };
    let folder = Issue::from(Reason::PluginDirField);
    assert_eq!(
        plugin.problems,
        [
            expect::named("commands", 1, "a", uncovered.clone()),
            expect::named("commands", 2, "b", uncovered),
            expect::named("commands", 3, "c", env("PATH")),
            expect::named("commands", 4, "d", env("ld_preload")),
            expect::named("commands", 5, "e", env("BASH_FUNC_rustfmt%%")),
            expect::named("commands", 6, "f", folder.clone().at("TOOL").at("env")),
            expect::named("commands", 7, "g", folder.at("path").at("output")),
        ]
    );
    let plugin = parse(r#"["process"]"#, commands);
    let ids: Vec<_> = plugin.commands.iter().map(|command| &command.id).collect();
    assert_eq!(ids, ["a", "b", "c", "d", "e", "h"]);
}

#[test]
fn plugin_files_come_from_commands_discover_commands_and_permissions() {
    let plugin = Plugin::parse(
        r#"{"id":"acme.tools","name":"Tools","version":"1.0.0","winc":">=0.2.0",
        "permissions":["process",
            {"kind":"process","command":"sh","args":["${plugin:dir}/run.sh"]},
            {"kind":"process","command":"${plugin:dir}/bin/tool"},
            {"kind":"process","command":"${plugin:dir}/.winc-bin/server"}],
        "main":{"command":{"default":"python3.12 -u 'my dir/main.py' --version 1.2.3",
                           "windows":"node.exe '${plugin:dir}/main.js' --stdio",
                           "linux":"python3 -m example.module"}},
        "contributes":{
            "settings":[{"key":"pick","title":"Pick","type":"choice",
                "discover":{"command":{"command":"${plugin:dir}/bin/list","shell":false}}}],
            "commands":[
            {"id":"a","title":"A","in":"terminal",
                "command":"sh '${plugin:dir}/my dir/a.sh' \"${plugin:dir}/b.sh\" x"},
            {"id":"b","title":"B","command":"sh","args":["--c=${plugin:dir}/c.toml"],
                "shell":false,"in":"terminal"},
            {"id":"c","title":"C","command":"sh","args":["${plugin:dir}/${host:os}/d"],
                "shell":false,"in":"terminal"},
            {"id":"d","title":"D","command":"sh","args":["${plugin:dir}/../e"],
                "shell":false,"in":"terminal"},
            {"id":"e","title":"E","command":"sh","args":["${plugin:dir}/x.sh:${plugin:dir}/y.sh"],
                "shell":false,"in":"terminal"}
        ]}}"#,
        "0.2.500",
    )
    .unwrap();
    assert!(plugin.problems.is_empty(), "{:?}", plugin.problems);
    let files: Vec<_> = plugin.command_files();
    let files: Vec<_> = files.iter().filter_map(|path| path.to_str()).collect();
    assert_eq!(
        files,
        [
            "b.sh",
            "bin/list",
            "bin/tool",
            "c.toml",
            "main.js",
            "my dir/a.sh",
            "my dir/main.py",
            "run.sh"
        ]
    );
}

#[test]
fn position_variables_are_known_in_commands() {
    let plugin = parse(
        r#"["process"]"#,
        r#"{"commands":[
            {"id":"a","title":"A","command":"tool","shell":false,"in":"background",
                "args":["${file:line}","${file:column}","${selection:startLine}",
                    "${selection:startColumn}","${selection:endLine}","${selection:endColumn}"]},
            {"id":"b","title":"B","command":"tool ${selection:endCol}","in":"background"}
        ]}"#,
    );
    assert_eq!(plugin.commands.len(), 1);
    assert_eq!(
        plugin.problems,
        [expect::named(
            "commands",
            2,
            "b",
            Issue::from(Reason::UnknownVariable("${selection:endCol}".into())).at("command")
        )]
    );
}
