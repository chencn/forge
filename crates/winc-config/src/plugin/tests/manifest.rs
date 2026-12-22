//! 清单问题的说明文字、位置与几类取值的校验。

use super::super::authoring::check_with;
use super::super::*;

/// 用 `contributes` 的内容拼出清单。
fn manifest(contributes: &str) -> String {
    format!(
        r#"{{"id":"acme.lua","name":"Lua","version":"1.0.0","winc":">=0.2.0",
        "permissions":["process"],"contributes":{contributes}}}"#
    )
}

#[test]
fn bare_targets_name_commands_of_the_same_plugin() {
    let text = manifest(
        r#"{
  "commands": [
    {"id":"build","title":"B","command":"make","in":"terminal",
      "requires":[{"program":"make","install":"build"}]},
    {"id":"copy","title":"C","command":"make","in":"terminal",
      "requires":[{"program":"cc","install":"setup"}]}
  ],
  "keybindings": [{"key":"ctrl+alt+b","command":"build"}],
  "menus": [{"command":"copy","where":["editor"]}],
  "buttons": [{"command":"paste","where":"toolbar","title":"Paste"}],
  "dialogs": [{"id":"setup","title":"Setup","footer":{
    "left":{"title":"Copy","command":"copy"},"right":[{"title":"Build","command":"build"}]
  }}]
}"#,
    );
    let builtin = |id: &str| ["copy", "paste"].contains(&id);
    // 与内置命令同名的本插件命令遮住内置命令，不带点号的这类目标报告为警告。`install` 须是
    // 本插件的命令，对话框的标识不算。
    let problems: Vec<_> = check_with(&text, "0.2.500", &builtin, &builtin)
        .iter()
        .map(|problem| (problem.start.line + 1, problem.error))
        .collect();
    assert_eq!(problems, [(7, true), (10, false), (13, false)]);
    let plugin = Plugin::parse(&text, "0.2.500").unwrap();
    assert_eq!(
        plugin.commands[0].requires[0].install.as_deref(),
        Some("build")
    );
    assert_eq!(plugin.keybindings[0].target.id(), "acme.lua.build");
    assert_eq!(plugin.menus[0].target.id(), "acme.lua.copy");
    assert_eq!(plugin.buttons[0].target.id(), "paste");
    let footer = &plugin.dialogs[0].footer;
    let command = |button: &DialogFooterButton| match button {
        DialogFooterButton::Command { command, .. } => command.clone(),
        DialogFooterButton::Apply { .. } => String::new(),
    };
    assert_eq!(command(footer.left.as_ref().unwrap()), "acme.lua.copy");
    assert_eq!(command(&footer.right[0]), "acme.lua.build");
}

#[test]
fn a_language_extends_a_built_in_language() {
    let parse = |entry: &str| {
        let text = manifest(&format!(r#"{{"languages":[{entry}]}}"#));
        let plugin = Plugin::parse(&text, "0.2.500").unwrap();
        let problems = check_with(&text, "0.2.500", &|_| false, &|_| false);
        (plugin, problems)
    };
    let (plugin, problems) = parse(
        r#"{"id":"processing","name":"Processing","extends":"java","extensions":["pde"],
        "lineComments":[],"indentAfter":["{"]}"#,
    );
    assert!(problems.is_empty(), "{problems:?}");
    let java = winc_syntax::by_id("java").unwrap();
    let definition = &plugin.definitions[0].definition;
    assert_eq!(definition.extends.as_deref(), Some("java"));
    assert_eq!(
        definition.block_comments,
        [("/*".to_owned(), "*/".to_owned())]
    );
    assert!(definition.triple_quotes);
    assert!(definition.line_comments.is_empty());
    assert_eq!(definition.indent_after, ['{']);
    assert_ne!(java.indent_after, ['{']);

    let messages = |entry: &str| {
        let (plugin, problems) = parse(entry);
        assert!(plugin.definitions.is_empty());
        assert!(problems.iter().all(|problem| problem.error));
        problems
            .into_iter()
            .map(|problem| problem.message)
            .collect::<Vec<_>>()
    };
    let both = messages(r#"{"id":"p","name":"P","extends":"java","grammar":"p.syntax"}"#);
    assert!(both.len() == 1 && both[0].contains("extends") && both[0].contains("grammar"));
    let unknown = messages(r#"{"id":"p","name":"P","extends":"nonesuch"}"#);
    assert!(unknown.len() == 1 && unknown[0].contains("nonesuch"));
}
