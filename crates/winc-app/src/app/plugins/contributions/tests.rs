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
        install_stamp: 0,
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
    let config = Config {
        plugins_enabled: Some(true),
        ..Default::default()
    };
    let (active, notes, _) =
        Contributions::collect(&plugins, &config, &state, Some(Platform::Windows));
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
    let (stroke, second) = winc_keymap::parse_spec("ctrl+alt+j").unwrap();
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

/// 其他插件的语言服务器代替官方插件的，两者都不报告冲突，官方插件的声明仍在表中，排在最后。
#[test]
fn a_plugin_server_replaces_the_official_one_without_a_conflict() {
    let plugins = Plugins {
        catalog: Some(Arc::new(PluginCatalog {
            folder: PathBuf::new(),
            locale: crate::current_locale(),
            plugins: vec![
                manifest(
                    "winc.python",
                    r#"{"languageServers":[{"language":"python","command":"official"}]}"#,
                ),
                manifest(
                    "other",
                    r#"{"languageServers":[
                        {"language":"python","command":"first"},
                        {"language":"python","command":"second"}
                    ]}"#,
                ),
            ],
            problem: None,
        })),
        on: vec![PluginStatus::On, PluginStatus::On],
        ..Plugins::default()
    };
    let mut state = State::default();
    for id in ["winc.python", "other"] {
        state.approve_plugin(id, "1.0.0", &[Permission::Process]);
    }
    let source = winc_config::PluginSource {
        url: "https://github.com/DEEIX-AI/winc-plugins".to_owned(),
        commit: "a".repeat(40),
        path: Some("plugins/python".to_owned()),
        registry: None,
    };
    state.record_plugin_source("winc.python", source);
    let config = Config {
        plugins_enabled: Some(true),
        ..Default::default()
    };
    let platform = Some(Platform::LOCAL);
    let (active, notes, _) = Contributions::collect(&plugins, &config, &state, platform);
    let (commands, _) = tool_on(&active.lsp, "python", platform).unwrap();
    let command = |line: &str| winc_config::LspCommand::from(line.to_owned());
    assert_eq!(commands, &[command("first"), command("second")]);
    let listed: Vec<_> = (active.servers.iter())
        .map(|server| (server.line.as_str(), server.official))
        .collect();
    assert_eq!(
        listed,
        [("first", false), ("second", false), ("official", true)]
    );
    assert!(notes.iter().all(Vec::is_empty));
}

#[test]
fn load_plugin_localization_rejects_symlinks_and_oversized_files() {
    let dir = tempfile::tempdir().unwrap();
    let plugin_dir = dir.path().join("plugin");
    let outside = dir.path().join("secret.ftl");
    std::fs::create_dir(&plugin_dir).unwrap();
    std::fs::write(&outside, "hello = world\n").unwrap();

    #[cfg(unix)]
    {
        let link = plugin_dir.join("ext.ftl");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        let loc = plugin::PluginLocalization {
            id: "xx-test".to_owned(),
            name: "Test".to_owned(),
            path: PathBuf::from("ext.ftl"),
        };
        assert!(load_plugin_localization(&plugin_dir, &loc).is_err());

        let loc_dir = plugin_dir.join("locales");
        std::fs::create_dir(&loc_dir).unwrap();
        std::os::unix::fs::symlink(&outside, loc_dir.join("leak.ftl")).unwrap();
        let loc = plugin::PluginLocalization {
            id: "xx-test".to_owned(),
            name: "Test".to_owned(),
            path: PathBuf::from("locales"),
        };
        assert!(load_plugin_localization(&plugin_dir, &loc).is_err());
    }

    let huge = plugin_dir.join("huge.ftl");
    std::fs::write(&huge, vec![b'a'; (MAX_LOCALIZATION_BYTES + 1) as usize]).unwrap();
    let loc = plugin::PluginLocalization {
        id: "xx-test".to_owned(),
        name: "Test".to_owned(),
        path: PathBuf::from("huge.ftl"),
    };
    assert!(load_plugin_localization(&plugin_dir, &loc).is_err());
}
