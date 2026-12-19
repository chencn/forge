//! 检查跨平台的工具、命令和快捷键选择，以及命令条件的冲突判定。

use super::*;

fn manifest(id: &str, entries: &str) -> InstalledPlugin {
    let text = r#"{"id":"ID","name":"ID","version":"1.0.0","winc":">=0.2.0",
        "permissions":["process"],"contributes":ENTRIES}"#
        .replace("ID", id)
        .replace("ENTRIES", entries);
    InstalledPlugin {
        folder: PathBuf::new(),
        raw_manifest: None,
        locales: Arc::default(),
        manifest: Plugin::parse(&text, winc_version::VERSION),
        assets: Arc::default(),
        development: false,
        overridden: false,
        duplicate: None,
        docs: Default::default(),
        reads: Arc::default(),
    }
}

#[test]
fn platform_disjoint_entries_coexist_and_only_overlapping_entries_conflict() {
    let alpha = manifest(
        "alpha",
        r#"{
            "languageServers":[
                {"language":"rust","command":"rust-mac","platforms":["macos"]},
                {"language":"rust","command":"rust-linux","platforms":["linux"]},
                {"language":"rust","command":"rust-win","platforms":["windows"]}
            ],
            "formatters":[{"language":"rust","command":"format-mac","platforms":["macos"]}],
            "fixers":[{"language":"rust","command":"fix-linux","platforms":["linux"]}],
            "commands":[
                {"id":"open","title":"Open Linux","command":"open-linux","in":"terminal","platforms":["linux"]},
                {"id":"open","title":"Open Windows","command":"open-win","in":"terminal","platforms":["windows"]},
                {"id":"open","title":"Overlap","command":"overlap","in":"terminal","platforms":["windows"]}
            ],
            "keybindings":[
                {"key":"ctrl+alt+j","command":"alpha.open","platforms":["linux"]},
                {"key":"ctrl+alt+j","command":"alpha.open","platforms":["windows"]},
                {"key":"ctrl+alt+j","command":"alpha.open","platforms":["windows"]}
            ]
        }"#,
    );
    let beta = manifest(
        "beta",
        r#"{"formatters":[
            {"language":"rust","command":"format-win","platforms":["windows"]},
            {"language":"rust","command":"overlap","platforms":["macos"]}
        ]}"#,
    );
    let plugins = Plugins {
        catalog: Some(Arc::new(PluginCatalog {
            folder: PathBuf::new(),
            locale: crate::current_locale(),
            plugins: vec![alpha, beta],
            problem: None,
        })),
        on: vec![PluginStatus::On, PluginStatus::On],
        ..Plugins::default()
    };
    let mut state = State::default();
    for id in ["alpha", "beta"] {
        state.approve_plugin(id, "1.0.0", &[Permission::Process]);
    }
    let (active, notes, _) = Contributions::collect(
        &plugins,
        &Config::default(),
        &state,
        Some(Platform::Windows),
    );
    let format = |platform| active.tool(Task::Format, "rust", Some(platform));
    assert_eq!(
        format(Platform::Macos).map(|(cmd, _)| cmd.as_str()),
        Some("format-mac")
    );
    assert_eq!(
        format(Platform::Windows).map(|(cmd, _)| cmd.as_str()),
        Some("format-win")
    );
    assert!(format(Platform::Linux).is_none());
    for (platform, server) in [
        (Platform::Macos, "rust-mac"),
        (Platform::Linux, "rust-linux"),
        (Platform::Windows, "rust-win"),
    ] {
        let (commands, _) = tool_on(&active.lsp, "rust", Some(platform)).unwrap();
        assert_eq!(
            commands,
            &[winc_config::LspCommand::from(server.to_owned())]
        );
    }
    assert!(
        active
            .tool(Task::Fix, "rust", Some(Platform::Windows))
            .is_none()
    );
    assert!(
        active
            .tool(Task::Fix, "rust", Some(Platform::Linux))
            .is_some()
    );
    let indices = &active.command_ids["alpha.open"];
    assert_eq!(indices.len(), 2);
    for (index, platform) in indices.iter().zip([Platform::Linux, Platform::Windows]) {
        assert!(active.commands[*index].platforms.contains(platform));
    }
    let (stroke, second) = crate::keymap::parse_spec("ctrl+alt+j").unwrap();
    assert_eq!(
        active.shortcuts.has_key(stroke, second),
        Platform::LOCAL != Platform::Macos
    );
    assert_eq!(
        notes[0],
        [
            repeated("commands", "alpha.open"),
            conflict("keybindings", "ctrl+alt+j")
        ]
    );
    assert_eq!(notes[1], [conflict("formatters", "rust")]);
}
