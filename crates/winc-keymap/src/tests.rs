//! `keymap` 的测试：三个系统上绑定表不冲突、组合键等第二段，以及输入法接管的按键。

use super::*;

/// `keyboard.shortcuts` 中插件目标的三种写法：插件命令、命名片段和对话框。写法不对的目标单独报告。
/// 插件目标的条目不进入键位表，改动其他命令时原样写回，只在设置中改动它时才重写。
#[test]
fn plugin_targets_in_shortcuts_parse_and_stay_as_written() {
    let plugin = |id| match parse_target(id) {
        Target::Plugin(target) => Some((target.kind, target.owned_by("acme.keys"))),
        _ => None,
    };
    let command = Some((PluginTargetKind::Command, true));
    assert_eq!(plugin("acme.keys.build"), command);
    // 命令标识不含点号，最后一个点号之前都是插件标识。
    assert_eq!(
        plugin("acme.keys.build.release"),
        Some((PluginTargetKind::Command, false))
    );
    let snippet = Some((PluginTargetKind::Snippet, true));
    assert_eq!(plugin("snippet:acme.keys.Bold Wrap"), snippet);
    assert_eq!(
        plugin("dialog:acme.keys.main"),
        Some((PluginTargetKind::Dialog, true))
    );
    assert_eq!(
        plugin("dialog:other.main"),
        Some((PluginTargetKind::Dialog, false))
    );
    assert_eq!(parse_target("quickOpen"), Target::Action(Action::QuickOpen));
    assert_eq!(parse_target("noSuchCommand"), Target::Unknown);
    for bad in [
        "Acme.Build",
        "acme.",
        "snippet:acme",
        "dialog:acme.Main",
        "snippet:.x",
    ] {
        assert_eq!(parse_target(bad), Target::Malformed, "{bad}");
    }

    let mut map = std::collections::BTreeMap::new();
    map.insert("acme.keys.build".to_owned(), vec!["Ctrl+Alt+B".to_owned()]);
    map.insert(
        "snippet:acme.keys.wrap".to_owned(),
        vec!["nonsense".to_owned()],
    );
    map.insert("dialog:acme.keys.main".to_owned(), vec![]);
    map.insert("Acme.Build".to_owned(), vec!["cmd+j".to_owned()]);
    let (mut custom, problems) = Custom::from_config(&map);
    assert_eq!(problems.len(), 2, "{problems:?}");
    let preset = Custom::default().apply(Preset::Idea, Os::Mac);
    assert_eq!(custom.apply(Preset::Idea, Os::Mac), preset);
    custom.set(Action::Format, vec![]);
    let mut written = map.clone();
    written.remove("Acme.Build");
    written.insert("format".to_owned(), vec![]);
    assert_eq!(custom.to_config(Os::Mac), written);
    let b = parse_spec("ctrl+alt+b").unwrap();
    custom.release_plugin("acme.keys.build", b, Os::Mac);
    custom.set_plugin("dialog:acme.keys.main", &[b], Os::Mac);
    custom.reset_plugin("snippet:acme.keys.wrap");
    let written = custom.to_config(Os::Mac);
    assert_eq!(written["acme.keys.build"], Vec::<String>::new());
    assert_eq!(written["dialog:acme.keys.main"], ["ctrl+alt+b"]);
    assert!(!written.contains_key("snippet:acme.keys.wrap"));
}

#[test]
fn vscode_linux_navigation_and_f13_to_f24_parse_roundtrip() {
    let bindings_of = |all: &[Binding], action: Action| -> Vec<(Stroke, Option<Stroke>)> {
        all.iter()
            .filter(|b| b.action == action)
            .map(|b| (b.first, b.second))
            .collect()
    };
    let linux = Custom::default().apply(Preset::VsCode, Os::Linux);
    assert_eq!(
        bindings_of(&linux, Action::GoBack),
        vec![
            parse_spec("alt+left").unwrap(),
            parse_spec("ctrl+alt+-").unwrap(),
            (
                Stroke {
                    key: KeyCode::MouseBack,
                    mods: Mods::NONE,
                },
                None
            ),
        ]
    );
    assert_eq!(
        bindings_of(&linux, Action::GoForward),
        vec![
            parse_spec("alt+right").unwrap(),
            parse_spec("ctrl+shift+-").unwrap(),
            (
                Stroke {
                    key: KeyCode::MouseForward,
                    mods: Mods::NONE,
                },
                None
            ),
        ]
    );
    let mac_vs = Custom::default().apply(Preset::VsCode, Os::Mac);
    assert_eq!(
        bindings_of(&mac_vs, Action::ToggleBlockComment),
        vec![parse_spec("shift+alt+a").unwrap()]
    );
    assert_eq!(
        bindings_of(&mac_vs, Action::ToggleTerminalPanel),
        vec![parse_spec("cmd+j").unwrap()]
    );
    let win_vs = Custom::default().apply(Preset::VsCode, Os::Windows);
    assert_eq!(
        bindings_of(&win_vs, Action::ToggleBlockComment),
        vec![parse_spec("shift+alt+a").unwrap()]
    );
    assert_eq!(
        bindings_of(&linux, Action::ToggleBlockComment),
        vec![parse_spec("ctrl+shift+a").unwrap()]
    );
    for n in 13..=24 {
        let spec = format!("ctrl+f{n}");
        let binding = parse_spec(&spec).unwrap_or_else(|| panic!("failed to parse {spec}"));
        assert_eq!(binding_spec(binding.0, binding.1, Os::Linux), spec);
    }
}

#[test]
fn jetbrains_import_supports_multi_profile_standalone_xml_and_skipped_list() {
    let bindings_of = |all: &[Binding], action: Action| -> Vec<(Stroke, Option<Stroke>)> {
        all.iter()
            .filter(|b| b.action == action)
            .map(|b| (b.first, b.second))
            .collect()
    };
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("IntelliJIdea2025.3");
    let options = root.join("options");
    let keymaps = root.join("keymaps");
    std::fs::create_dir_all(&options).unwrap();
    std::fs::create_dir_all(&keymaps).unwrap();
    std::fs::write(
        options.join("keymap.xml"),
        r#"<application><component name="KeymapManager"><active_keymap name="Beta" /></component></application>"#,
    )
    .unwrap();
    std::fs::write(
        keymaps.join("Alpha.xml"),
        r#"<keymap version="1" name="Alpha" parent="$default">
            <action id="RenameElement"><keyboard-shortcut first-keystroke="ctrl alt r" /></action>
            <action id="Unknown.CustomAction"><keyboard-shortcut first-keystroke="ctrl alt k" /></action>
        </keymap>"#,
    )
    .unwrap();
    std::fs::write(
        keymaps.join("Beta.xml"),
        r#"<keymap version="1" name="Beta" parent="VSCode">
            <action id="GotoTypeDeclaration"><keyboard-shortcut first-keystroke="F13" /></action>
        </keymap>"#,
    )
    .unwrap();

    // Standalone XML file import resolves shared non-overlapping actions and records exact skipped IDs.
    let imported = import::read_file(&keymaps.join("Alpha.xml"), Os::Linux).unwrap();
    assert_eq!(imported.preset, Preset::Idea);
    assert_eq!(imported.skipped, vec!["Unknown.CustomAction"]);
    let applied = imported.custom.apply(imported.preset, Os::Linux);
    let expected = parse_spec("ctrl+alt+r").unwrap();
    assert_eq!(bindings_of(&applied, Action::RenameFile), vec![expected]);
    assert_eq!(bindings_of(&applied, Action::LspRename), vec![expected]);

    // Standalone VS Code keybindings.json import also works through the unified file importer.
    let vs_file = dir.path().join("keybindings.json");
    std::fs::write(
        &vs_file,
        r#"[
            { "key": "ctrl+alt+p", "command": "workbench.action.quickOpen" },
            { "key": "ctrl+alt+u", "command": "unknown.custom.command" }
        ]"#,
    )
    .unwrap();
    let imported = import::read_file(&vs_file, Os::Linux).unwrap();
    assert_eq!(imported.preset, Preset::VsCode);
    assert_eq!(imported.skipped, vec!["unknown.custom.command"]);
    let applied = imported.custom.apply(imported.preset, Os::Linux);
    assert!(bindings_of(&applied, Action::QuickOpen).contains(&parse_spec("ctrl+alt+p").unwrap()));

    // Profile selection reads the chosen profile and F13 binding.
    let beta = import::Source {
        kind: import::Editor::Idea,
        name: "IntelliJ IDEA 2025.3 · Beta".into(),
        dir: root,
        profile: Some("Beta".into()),
    };
    let imported = import::read(&beta, Os::Linux).unwrap();
    assert_eq!(imported.preset, Preset::VsCode);
    assert!(imported.skipped.is_empty());
    let applied = imported.custom.apply(imported.preset, Os::Linux);
    assert_eq!(
        bindings_of(&applied, Action::GoToTypeDefinition),
        vec![parse_spec("f13").unwrap()]
    );
}

/// 回归 #1771：焦点在终端里时，全局「在文件中查找/替换」快捷键（如 macOS 上的 `Shift+Cmd+F`）
/// 仍应触发，而文档内查找/替换仍不作用于终端。
#[test]
fn global_find_in_files_reaches_terminal_while_editor_find_does_not() {
    let table = Custom::default().apply(Preset::Idea, Os::Mac);
    let lookup_mac = |spec: &str| {
        let (first, second) = parse_spec(spec).unwrap();
        assert!(second.is_none());
        lookup(&table, first, None, Context::Terminal)
    };
    assert_eq!(
        lookup_mac("shift+cmd+f"),
        Lookup::Run(vec![Action::FindInFiles])
    );
    assert_eq!(
        lookup_mac("shift+cmd+r"),
        Lookup::Run(vec![Action::ReplaceInFiles])
    );
    assert!(!Action::Replace.reaches_terminal());
    assert!(Action::OpenSearchDialog.reaches_terminal());
}

/// 回归 #1796：严格包含的作用域（如文件树 `FindInFolder` 与全局 `FindInFiles`）绑定到同一个键时
/// 应共存并按窄范围优先匹配；同作用域冲突与挡住组合键的宽范围单键仍按让位处理。
#[test]
fn narrower_scope_coexists_with_global_while_same_scope_yields() {
    let key = parse_spec("ctrl+shift+f").unwrap();
    let mut custom = Custom::default();
    custom.set(Action::FindInFolder, vec![key]);
    custom.set(Action::FindInFiles, vec![key]);
    let table = custom.apply(Preset::VsCode, Os::Windows);

    assert_eq!(
        lookup(&table, key.0, None, Context::Tree),
        Lookup::Run(vec![Action::FindInFolder, Action::FindInFiles])
    );
    assert_eq!(
        lookup(&table, key.0, None, Context::Editor),
        Lookup::Run(vec![Action::FindInFiles])
    );

    // 仅自定义窄范围时，不删掉宽范围的同一键。
    let mut tree_only = Custom::default();
    tree_only.set(Action::FindInFolder, vec![key]);
    let table = tree_only.apply(Preset::VsCode, Os::Windows);
    assert_eq!(
        lookup(&table, key.0, None, Context::Tree),
        Lookup::Run(vec![Action::FindInFolder, Action::FindInFiles])
    );
    assert_eq!(
        lookup(&table, key.0, None, Context::Editor),
        Lookup::Run(vec![Action::FindInFiles])
    );

    // 同作用域冲突仍让位：全局 `FindInFiles` 占用全局 `CommandPalette` 的键时，后者让出。
    let palette_key = parse_spec("ctrl+shift+p").unwrap();
    let mut same_scope = Custom::default();
    same_scope.set(Action::FindInFiles, vec![palette_key]);
    let table = same_scope.apply(Preset::VsCode, Os::Windows);
    assert_eq!(
        lookup(&table, palette_key.0, None, Context::Editor),
        Lookup::Run(vec![Action::FindInFiles])
    );

    // 宽范围单键与窄范围两段组合键（非终端）双向冲突；窄范围单键与宽范围组合键可共存。
    let single = parse_spec("ctrl+k").unwrap();
    let chord = parse_spec("ctrl+k ctrl+f").unwrap();
    assert!(conflicts((single, When::Global), (chord, When::Tree)));
    assert!(conflicts((chord, When::Tree), (single, When::Global)));
    assert!(!conflicts((single, When::Tree), (chord, When::Global)));
    assert!(!conflicts((single, When::Global), (chord, When::Terminal)));

    // 清空绑定后重新查询生效范围时，`FindInFolder` 仍保持 `When::Tree`，不会误退回 `Global`。
    assert_eq!(
        action_scopes(Action::FindInFolder, Preset::VsCode, Os::Windows),
        vec![When::Tree]
    );
    assert_eq!(Action::FindInFolder.unbound_scope(), When::Tree);

    // 没有预设快捷键的编辑区导航命令自定义绑定后应保持 `When::Editor`，
    // 这样才能正确与同范围的预设快捷键（如 `GoToImplementation` 的 ⌘F12）互斥替换。
    assert_eq!(Action::GoToDefinitionBeside.unbound_scope(), When::Editor);
    assert_eq!(Action::OpenLink.unbound_scope(), When::Editor);
    assert_eq!(
        action_scopes(Action::GoToDefinitionBeside, Preset::VsCode, Os::Mac),
        vec![When::Editor]
    );
    assert_eq!(
        action_scopes(Action::OpenLink, Preset::VsCode, Os::Mac),
        vec![When::Editor]
    );
}
