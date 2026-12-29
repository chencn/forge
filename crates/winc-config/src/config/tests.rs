//! [`Config`] 的测试：各节的读入、校验、问题报告、序列化，以及写回时保留不认识的键。

use super::*;

/// `editor.autoSave` 读三个取值，也读早先版本的开关。
#[test]
fn auto_save_reads_its_values_and_the_old_switch() {
    for (value, expected) in [
        (r#""off""#, AutoSave::Off),
        (r#""onFocusChange""#, AutoSave::OnFocusChange),
        (r#""afterDelay""#, AutoSave::AfterDelay),
        ("true", AutoSave::OnFocusChange),
        ("false", AutoSave::Off),
    ] {
        let (config, problems) = Config::parse(&format!(r#"{{"editor":{{"autoSave":{value}}}}}"#));
        assert!(problems.is_empty(), "{value}");
        assert_eq!(config.auto_save, Some(expected));
        assert_eq!(Config::parse(&config.to_json()).0, config);
    }
    let (config, problems) = Config::parse(r#"{"editor":{"autoSave":"always"}}"#);
    assert_eq!(config.auto_save, None);
    assert!(!problems.is_empty());
}

/// 映射中一项写错时只略过该项，其余各项仍然读入，之后修改这个映射时不会被删去。
#[test]
fn a_malformed_entry_does_not_discard_the_rest_of_its_map() {
    let (config, problems) = Config::parse(
        r#"{"keyboard":{"shortcuts":{"save":"Ctrl+S","undo":[5],"find":["Ctrl+F"]}},
            "remote":{"env":{"TOKEN":"a","PORT":3000}}}"#,
    );
    assert_eq!(
        config.shortcuts,
        BTreeMap::from([("find".to_owned(), vec!["Ctrl+F".to_owned()])])
    );
    let env = BTreeMap::from([("TOKEN".to_owned(), "a".to_owned())]);
    assert_eq!(config.remote_env, env);
    assert_eq!(problems.len(), 3, "{problems:?}");
}

/// `remote.localFolders`：键规范为 `目标:/路径`（空段、`.`、`..` 与远端位置的比较方式相同），
/// 写法不对、目标无效、规范后重复的项逐项报告。
#[test]
fn remote_local_folders_are_normalised_and_checked() {
    let (config, problems) = Config::parse(
        r#"{"remote": {"localFolders": {
                "devbox:/home//me/./proj/../": "Z:\\",
                "devbox:/home/me": "W:\\",
                "devbox:2222:/": " /mnt/devbox ",
                "devbox:/srv": "",
                "devbox": "Y:\\",
                "/srv": "X:\\",
                "-oProxyCommand=x:/": "V:\\",
                "devbox:/opt": 3
            }}}"#,
    );
    assert_eq!(
        config.remote_local_folders,
        BTreeMap::from([
            ("devbox:/home/me".to_string(), r"Z:\".to_string()),
            ("devbox:2222:/".to_string(), "/mnt/devbox".to_string()),
        ])
    );
    for expected in [
        "remote.localFolders.devbox：键应写成「主机:/远端目录」",
        "remote.localFolders./srv：键应写成「主机:/远端目录」",
        "remote.localFolders.-oProxyCommand=x:/：键应写成「主机:/远端目录」",
        "remote.localFolders.devbox:/home/me：与前面的一项是同一个远端目录",
        "remote.localFolders.devbox:/opt 应为字符串",
    ] {
        assert!(
            problems.iter().any(|p| p.contains(expected)),
            "{expected}：{problems:?}"
        );
    }
    assert_eq!(problems.len(), 5, "{problems:?}");
    let (wrong, problems) = Config::parse(r#"{"remote": {"localFolders": ["Z:"]}}"#);
    assert!(wrong.remote_local_folders.is_empty());
    assert!(
        problems[0].contains("remote.localFolders 应为对象"),
        "{problems:?}"
    );
}

#[test]
fn project_configs_accept_format_and_file_settings_and_reject_editor_settings() {
    let (config, problems) = Config::parse_at(
        Path::new(".winc/config.json"),
        r#"{
                "format": { "onSave": true, "commands": { "TypeScript": "biome format --stdin-file-path={file}" } },
                "files": { "exclude": ["**/.vscode", 3] },
                "editor": { "size": 30 }
            }"#,
        true,
    );
    let config = config.unwrap();
    assert_eq!(config.files_exclude, Some(vec!["**/.vscode".to_owned()]));
    assert_eq!(config.format_on_save, Some(true));
    assert_eq!(
        config.format_commands.get("typescript").map(String::as_str),
        Some("biome format --stdin-file-path={file}")
    );
    assert_eq!(config.editor_size, None, "项目改不了编辑器的字号");
    let expected = [
        "files.exclude 中的项应为字符串，已忽略。实际值为 3",
        "项目设置仅支持 format、files、plugins.active、lsp.servers、lsp.select 和 window.color，已忽略 editor",
    ];
    assert_eq!(
        problems
            .iter()
            .map(|p| p.message.as_str())
            .collect::<Vec<_>>(),
        expected
    );
    assert!(
        !Config::parse_at(Path::new(".winc/config.json"), "[]", true)
            .1
            .is_empty()
    );

    let dir = std::env::temp_dir().join(format!("forge-project-config-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    assert!(Config::load_project(&dir).is_none());
    std::fs::create_dir_all(dir.join(".winc")).unwrap();
    std::fs::write(
        project_config_path(&dir),
        r#"{"format": {"onSave": false}}"#,
    )
    .unwrap();
    let (config, problems) = Config::load_project(&dir).unwrap();
    assert_eq!(
        (config.unwrap().format_on_save, problems.len()),
        (Some(false), 0)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn saving_keeps_keys_this_version_does_not_know() {
    let dir = std::env::temp_dir().join(format!("winc-config-merge-{}", std::process::id()));
    let path = dir.join("config.json");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        &path,
        r#"{"editor": {"size": 99, "font": "Menlo", "future": [1]}, "ui": 3, "later": {"a": 1}}"#,
    )
    .unwrap();

    let (mut config, problems) = Config::load_from(&path);
    assert_eq!(problems.len(), 4, "{problems:?}");
    let base = config.clone();
    config.editor_font = None;
    config.tab_width = Some(2);
    assert_eq!(config.save_to(&path, &base).unwrap().backup, None);

    let text = std::fs::read_to_string(&path).unwrap();
    let root = Json::parse(&text).unwrap();
    let root = root.as_object().unwrap();
    let editor = root["editor"].as_object().unwrap();
    // 不认识的键原样保留。修改过的项以内存中的设置为准：改了值的写新值，清除的不再写出。
    // 读入时忽略的值（`size: 99`）没有修改，原样保留，下次启动时仍然报告。
    assert_eq!(editor["future"], Json::Array(vec![Json::Number(1.0)]));
    assert_eq!(editor["tabWidth"], Json::Number(2.0));
    assert!(!editor.contains_key("font"));
    assert_eq!(editor["size"], Json::Number(99.0));
    assert_eq!(root["ui"], Json::Number(3.0));
    assert_eq!(root["later"], Json::object([("a", Json::Number(1.0))]));
    assert!(!path.with_extension("json.bak").exists());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn saving_writes_only_what_changed_and_keeps_edits_made_meanwhile() {
    let dir = std::env::temp_dir().join(format!("winc-config-edits-{}", std::process::id()));
    let path = dir.join("config.json");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(&path, r#"{"editor": {"size": 13, "font": "Menlo"}}"#).unwrap();
    let (mut config, _) = Config::load_from(&path);
    let base = config.clone();

    // 程序运行期间，用户在其他位置修改了文件：改了字号，删除了字体，增加了主题。
    let edited = r#"{"editor": {"size": 16}, "theme": "dark", "ui": {"size": 14}}"#;
    std::fs::write(&path, edited).unwrap();
    // 设置页同时修改了自动换行和界面字号：只写入这两项，手动修改的项保留。
    // 两边都修改的项（界面字号）以设置页的值为准。
    config.word_wrap = Some(true);
    config.ui_size = Some(12.0);
    let saved = config.save_to(&path, &base).unwrap();

    let expected = Config {
        editor_size: Some(16.0),
        ui_size: Some(12.0),
        word_wrap: Some(true),
        theme: Some(ThemeChoice::Dark),
        ..Config::default()
    };
    assert_eq!(
        saved,
        Saved {
            config: expected.clone(),
            backup: None
        }
    );
    assert_eq!(Config::load_from(&path), (expected, Vec::new()));

    // 文件已被删除：只写入修改的那一项，内存中的其余设置不再写回。
    std::fs::remove_file(&path).unwrap();
    let mut config = saved.config.clone();
    config.tab_width = Some(4);
    let saved = config.save_to(&path, &saved.config).unwrap();
    let expected = Config {
        tab_width: Some(4),
        ..Config::default()
    };
    assert_eq!(saved.config, expected);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), expected.to_json());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn saving_over_an_unreadable_file_backs_it_up_first() {
    let dir = std::env::temp_dir().join(format!("winc-config-backup-{}", std::process::id()));
    let path = dir.join("config.json");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // 文件无法解码，备份仍须保留原始字节。
    let broken = b"{\"editor\": {\"font\": \"Menlo\"}\xff";
    std::fs::write(&path, broken).unwrap();

    let (mut config, problems) = Config::load_from(&path);
    assert_eq!(config, Config::default());
    assert_eq!(problems.len(), 1);
    let base = config.clone();
    config.word_wrap = Some(true);
    let backup = config.save_to(&path, &base).unwrap().backup.unwrap();

    assert_eq!(backup.path, path.with_extension("json.bak"));
    assert!(!backup.comments);
    assert_eq!(std::fs::read(&backup.path).unwrap(), broken);
    assert_eq!(Config::load_from(&path), (config.clone(), Vec::new()));
    // 新文件能读懂，之后的保存不再备份。
    assert_eq!(config.save_to(&path, &config).unwrap().backup, None);

    // 只有空白的文件没有可丢的内容，不备份。
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(&path, " \n").unwrap();
    assert_eq!(config.save_to(&path, &base).unwrap().backup, None);
    assert!(!path.with_extension("json.bak").exists());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn configs_are_read_as_jsonc_and_comments_are_kept_aside_when_writing() {
    let dir = std::env::temp_dir().join(format!("winc-config-jsonc-{}", std::process::id()));
    let path = dir.join("config.json");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // 按 JSONC 解析：允许注释、最后一项后面的逗号和开头的 BOM。
    let text = "\u{feff}{\n  // 写代码用的字号\n  \"editor\": {\"size\": 16,},\n}\n";
    std::fs::write(&path, text).unwrap();
    let (mut config, problems) = Config::load_from(&path);
    assert!(problems.is_empty(), "{problems:?}");
    assert_eq!(config.editor_size, Some(16.0));

    // 写出的文件不保留注释：先另存原文件，再正常写入设置。
    let base = config.clone();
    config.word_wrap = Some(true);
    let saved = config.save_to(&path, &base).unwrap();
    let backup = saved.backup.unwrap();
    assert!(backup.comments);
    assert_eq!(std::fs::read_to_string(&backup.path).unwrap(), text);
    assert_eq!(saved.config, config);
    assert_eq!(Config::load_from(&path), (config.clone(), Vec::new()));
    // 文件中已没有注释，之后不再另存；只有末尾逗号的文件同样不另存。
    assert_eq!(config.save_to(&path, &config).unwrap().backup, None);
    std::fs::write(&path, "{\"editor\": {\"size\": 16,},}").unwrap();
    assert_eq!(config.save_to(&path, &config).unwrap().backup, None);

    let (project, problems) = Config::parse_at(
        Path::new(".winc/config.json"),
        "{\n  // 团队用的\n  \"format\": {\"onSave\": true,},\n}",
        true,
    );
    let project = project.unwrap();
    assert!(problems.is_empty(), "{problems:?}");
    assert_eq!(project.format_on_save, Some(true));

    let _ = std::fs::remove_dir_all(&dir);
}

/// 无凭据时保持原有权限，写出可能含凭据的最终配置时使用私有权限。
#[cfg(unix)]
#[test]
fn a_config_with_credentials_is_private() {
    use std::os::unix::fs::PermissionsExt;

    let dir = std::env::temp_dir().join(format!("winc-config-key-{}", std::process::id()));
    let path = dir.join("config.json");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(&path, "{}").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;

    let plain = Config {
        tab_width: Some(2),
        ..Config::default()
    };
    plain.save_to(&path, &Config::default()).unwrap();
    assert_eq!(mode(&path), 0o644);
    let keyed = Config {
        ai_api_key: Some("sk-test".into()),
        ..plain.clone()
    };
    keyed.save_to(&path, &plain).unwrap();
    assert_eq!(mode(&path), 0o600);
    // 代理地址可能带着用户名和密码。
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    let proxied = Config {
        network_proxy: Some("http://u:p@proxy.example:8080".into()),
        ..plain.clone()
    };
    proxied.save_to(&path, &plain).unwrap();
    assert_eq!(mode(&path), 0o600);

    // 编辑设置期间，磁盘上新加入的服务器环境变量仍须受保护。
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    std::fs::write(
        &path,
        r#"{"lsp":{"commands":{"rust":{"command":"fake-ls","env":{"FIXTURE":"value"}}}}}"#,
    )
    .unwrap();
    let mut edited = plain.clone();
    edited.tab_width = Some(4);
    let saved = edited.save_to(&path, &plain).unwrap();
    assert_eq!(saved.config.lsp_commands["rust"][0].env[0].1, "value");
    assert_eq!(mode(&path), 0o600);
    let _ = std::fs::remove_dir_all(&dir);
}

/// 代理地址：协议省略时补上 HTTP 并且必须写端口，末尾可以带 `/`；无效的地址留在配置中供修改，
/// 报告的问题不带地址本身。
#[test]
fn proxy_addresses_are_checked_and_bare_ones_use_http() {
    for (address, used) in [
        ("127.0.0.1:7890", "http://127.0.0.1:7890"),
        ("http://127.0.0.1:7890/", "http://127.0.0.1:7890/"),
        ("https://proxy.example", "https://proxy.example"),
        (
            "socks5h://u:p%40ss@[::1]:1080",
            "socks5h://u:p%40ss@[::1]:1080",
        ),
    ] {
        assert_eq!(Config::proxy_address(address).as_deref(), Some(used));
    }
    for address in [
        "",
        "proxy.example",
        "http://:8080",
        "gopher://proxy.example:70",
        "http://proxy.example:0",
        "http://proxy.example:65536",
        "http://proxy.example:80/path",
        "http://proxy.example:80?query",
        "https://user:secret@",
        "http://[bad]:80",
        "http://proxy.example:80 ",
    ] {
        assert_eq!(Config::proxy_address(address), None, "{address}");
    }

    let (config, problems) = Config::parse(r#"{"network":{"proxy":"https://user:secret@"}}"#);
    assert_eq!(
        config.network_proxy.as_deref(),
        Some("https://user:secret@")
    );
    assert_eq!(problems.len(), 1);
    assert!(!problems[0].contains("secret"));
}

/// 转发的端口写法：端口、主机加端口、方括号中的 IPv6 地址；不合法的写法认不出，且不能含可以
/// 改变 `-L` 参数的字符。
#[test]
fn forwarded_ports_are_parsed_from_their_remote_side() {
    let parsed = |text: &str| ForwardPort::parse(text).map(|p| (p.host, p.port));
    assert_eq!(parsed("5173"), Some(("localhost".into(), 5173)));
    assert_eq!(
        parsed(" db.internal:5432 "),
        Some(("db.internal".into(), 5432))
    );
    assert_eq!(parsed("[::1]:80"), Some(("::1".into(), 80)));
    for bad in [
        "",
        "0",
        "65536",
        "::1:80",
        "a b:1",
        "a/b:1",
        "me@host:1",
        "host:",
        ":80",
    ] {
        assert_eq!(parsed(bad), None, "{bad:?}");
    }
    assert_eq!(ForwardPort::parse("[::1]:80").unwrap().remote(), "[::1]:80");
    assert_eq!(ForwardPort::parse("localhost:80").unwrap().remote(), "80");
}

#[test]
fn server_option_fix_preserves_conflicts_comments_and_other_servers() {
    let text = r#"{"lsp":{"servers":{
        "basedpyright-langserver":{"mode":1, /* 保留 */ "settings":{"basedpyright":{"mode":2}},
        "analysis":{"a":true}, "paths":[1,2]},
        "custom":{"setting":1}
    }}}"#;
    let edits =
        edit::move_options_into(text, "basedpyright-langserver", false, Some("basedpyright"));
    let mut fixed = text.to_owned();
    for (span, insert) in edits {
        fixed.replace_range(span, &insert);
    }
    assert!(fixed.contains("/* 保留 */"));
    assert!(fixed.contains(r#""custom":{"setting":1}"#));
    let entry = Json::parse_jsonc(&fixed).unwrap().0;
    let entry = entry
        .get("lsp")
        .unwrap()
        .get("servers")
        .unwrap()
        .get("basedpyright-langserver")
        .unwrap();
    assert_eq!(entry.get("mode").unwrap().as_number(), Some(1.0));
    assert_eq!(
        entry.get("settings").unwrap().compact(),
        r#"{"basedpyright":{"analysis":{"a":true},"mode":2,"paths":[1,2]}}"#
    );
    for (span, insert) in edit::move_options_into(&fixed, "custom", false, None) {
        fixed.replace_range(span, &insert);
    }
    assert!(fixed.contains(r#""custom":{"settings": {"setting":1}}"#));
}

#[test]
fn saving_a_server_preserves_comments_and_other_entries_without_a_backup() {
    use crate::LspCommand;
    let text = r#"{
      // 自定义
      "lsp":{"commands":{"Python":["ruff server", " ", "ruff server", /* 保留 */
        {"command":"old","args":[],"env":{"A":"1"}}],
        "Rust":false, "go":[], "C":["clangd"], "json":"one", "unknown":{"x":1}}},
      "remote":{"hosts":{"devbox":{"lspCommands":{"Python":"remote --stdio","Rust":[]}}}}
    }"#;
    let dir = std::env::temp_dir().join(format!("winc-lsp-write-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("config.json");
    std::fs::write(&path, text).unwrap();
    let mut config = Config::parse(text).0;
    let base = config.clone();
    let list = config.lsp_commands.get_mut("python").unwrap();
    list[1] = LspCommand::edited(Some(&list[1]), "new --stdio".into());
    let saved = config.save_to(&path, &base).unwrap();
    let changed = std::fs::read_to_string(&path).unwrap();
    assert!(saved.backup.is_none());
    assert!(!path.with_extension("json.bak").exists());
    let mut remote = saved.config.clone();
    remote
        .remote_hosts
        .get_mut("devbox")
        .unwrap()
        .lsp_commands
        .get_mut("python")
        .unwrap()[0] = "changed".to_owned().into();
    remote.save_to(&path, &saved.config).unwrap();
    let result = std::fs::read_to_string(&path).unwrap();
    let single = r#"{"lsp":{"commands":{"python":{"command":"one",/* 保留 */"env":{"A":"B"}}}}}"#;
    std::fs::write(&path, single).unwrap();
    let base = Config::parse(single).0;
    let mut two = base.clone();
    two.lsp_commands
        .get_mut("python")
        .unwrap()
        .push(LspCommand::edited(None, "two --stdio".into()));
    two.save_to(&path, &base).unwrap();
    let added = std::fs::read_to_string(&path).unwrap();
    let source = r#"{"lsp":{"commands":{"cpp":[" "], /* 保留 */
        "go":["a",{"command":"b","extra":1},{"command":"c","extra":2}],"C":"one",
        "JSON":"one", "json":" "}}}"#;
    std::fs::write(&path, source).unwrap();
    let mut base = Config::parse(source).0;
    let mut promoted = base.clone();
    let go = promoted.lsp_commands.get_mut("go").unwrap();
    go[0] = go.pop().unwrap();
    let saved = promoted.save_to(&path, &base).unwrap();
    assert_eq!(saved.config, promoted);
    base = saved.config;
    for (id, lines) in [
        ("cpp", &["clangd"][..]),
        ("c", &["one", "two"]),
        ("json", &["one", "two"]),
    ] {
        let mut config = base.clone();
        let commands = lines
            .iter()
            .map(|line| LspCommand::edited(None, (*line).into()))
            .collect();
        config.lsp_commands.insert(id.into(), commands);
        let saved = config.save_to(&path, &base).unwrap();
        assert_eq!(saved.config, config);
        base = saved.config;
    }
    let final_text = std::fs::read_to_string(&path).unwrap();
    assert!(final_text.contains("/* 保留 */"));
    assert!(final_text.contains(r#"[{"command":"c","extra":2}, {"command":"b","extra":1}]"#));
    assert!(final_text.contains(r#""C":["one", "two"]"#));
    assert!(!path.with_extension("json.bak").exists());
    std::fs::write(&path, "{").unwrap();
    let mut removed = base.clone();
    removed.lsp_commands.remove("go");
    let saved = removed.save_to(&path, &base).unwrap();
    let backup = saved.backup.unwrap();
    assert!(!backup.comments);
    assert_eq!(std::fs::read_to_string(backup.path).unwrap(), "{");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), removed.to_json());
    assert_eq!(saved.config, removed);
    std::fs::remove_dir_all(dir).unwrap();
    assert!(added.contains(r#"[{"command":"one",/* 保留 */"env":{"A":"B"}},"#));
    assert_eq!(Config::parse(&added).0, two);
    assert_eq!(
        changed,
        text.replace("\"old\"", "\"new\"")
            .replace("\"args\":[]", r#""args":["--stdio"]"#)
    );
    assert_eq!(result, changed.replace("remote --stdio", "changed"));
}

#[test]
fn saving_lsp_commands_updates_environment_and_removes_language_aliases() {
    let dir = std::env::temp_dir().join(format!("winc-lsp-alias-write-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("config.json");
    let text = r#"{"lsp":{"commands":{"JSON":"old","json":{"command":"new","env":{"FIXTURE":"before"}}}}}"#;
    std::fs::write(&path, text).unwrap();
    let base = Config::parse(text).0;
    let mut config = base.clone();
    config.lsp_commands.get_mut("json").unwrap()[0].env[0].1 = "after".into();
    let saved = config.save_to(&path, &base).unwrap();
    assert_eq!(saved.config, config);
    let base = saved.config;
    config.lsp_commands.remove("json");
    let saved = config.save_to(&path, &base).unwrap();
    assert_eq!(saved.config, config);
    assert!(saved.backup.is_none());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn saving_lsp_command_edits_merges_environment_changes_and_preserves_conflicts() {
    let dir = std::env::temp_dir().join(format!("winc-lsp-write-conflict-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("config.json");
    let text = r#"{"lsp":{"commands":{"python":[
        {"command":"old", /* keep */ "env":{"FIXTURE":"before"}}, "other"
    ]}}}"#;
    let base = Config::parse(text).0;
    let edit = |base: &Config, line: &str| {
        let mut config = base.clone();
        let entry = &mut config.lsp_commands.get_mut("python").unwrap()[0];
        *entry = crate::LspCommand::edited(Some(entry), line.to_owned());
        config
    };
    std::fs::write(&path, text.replace("before", "updated")).unwrap();
    let saved = edit(&base, "new").save_to(&path, &base).unwrap();
    let entry = &saved.config.lsp_commands["python"][0];
    assert_eq!(entry.line, "new");
    assert_eq!(entry.env[0].1, "updated");
    assert!(saved.backup.is_none());
    let merged = std::fs::read_to_string(&path).unwrap();
    assert!(merged.contains("/* keep */"));

    let disk = merged.replace("\"new\"", "\"external\"");
    std::fs::write(&path, &disk).unwrap();
    assert!(
        edit(&saved.config, "ours")
            .save_to(&path, &saved.config)
            .is_err()
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), disk);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn structured_lsp_commands_preserve_program_boundaries_with_or_without_empty_args() {
    let (config, problems) = Config::parse(
        r#"{"lsp":{"commands":{
        "rust":{"command":"/opt/Test Tools/ls"},
        "go":{"command":"/opt/Test Tools/ls","args":[]}
    }}}"#,
    );
    assert!(problems.is_empty());
    for id in ["rust", "go"] {
        assert_eq!(
            crate::split_tool_command(&config.lsp_commands[id][0].line, None).unwrap(),
            ["/opt/Test Tools/ls"]
        );
    }
}

#[test]
fn configuration_diagnostics_hide_malformed_credential_values() {
    let (_, problems) = Config::parse_at(
        Path::new("config.json"),
        r#"{"ai":{"apiKey":1234567890123456}}"#,
        false,
    );
    assert_eq!(problems.len(), 1);
    assert_eq!(problems[0].field, "ai.apiKey");
    assert!(!problems[0].message.contains("1234567890123456"));
}

#[test]
fn saving_server_settings_preserves_other_servers_and_reports_same_entry_conflicts() {
    let dir =
        std::env::temp_dir().join(format!("winc-server-settings-merge-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("config.json");
    let base = Config::parse(r#"{"lsp":{"servers":{"gopls":{}}}}"#).0;
    let edited = Config::parse(r#"{"lsp":{"servers":{"gopls":{"settings":{}},"ruff":{}}}}"#).0;
    std::fs::write(
        &path,
        r#"{"lsp":{"servers":{"gopls":{"future":true,"env":{}},"clangd":{"initializationOptions":{"current":true}}}}}"#,
    )
    .unwrap();
    let saved = edited.save_to(&path, &base).unwrap();
    assert!(saved.config.lsp_servers.contains_key("ruff"));
    assert!(saved.config.lsp_servers["gopls"].settings.is_some());
    assert!(
        saved.config.lsp_servers["clangd"]
            .initialization_options
            .is_some()
    );
    let written = std::fs::read_to_string(&path).unwrap();
    let raw = Json::parse(&written).unwrap();
    assert_eq!(
        raw.get("lsp")
            .unwrap()
            .get("servers")
            .unwrap()
            .get("gopls")
            .unwrap()
            .get("future"),
        Some(&Json::Bool(true))
    );

    let disk = r#"{"lsp":{"servers":{"gopls":{"settings":{"current":true}},"ruff":{}}}}"#;
    std::fs::write(&path, disk).unwrap();
    let mut remove = saved.config.clone();
    remove.lsp_servers.remove("gopls");
    assert!(remove.save_to(&path, &saved.config).is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), disk);

    // 有效 JSON 中未完成的手工编辑，也不能被新增条目覆盖。
    for disk in [
        r#"{"lsp":{"servers":{"gopls":{},"ruff":["unfinished"]}}}"#,
        r#"{"lsp":{"servers":{"gopls":{"settings":"unfinished"}}}}"#,
        r#"{"lsp":{"servers":["unfinished"]}}"#,
    ] {
        std::fs::write(&path, disk).unwrap();
        assert!(edited.save_to(&path, &base).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), disk);
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn command_writes_do_not_replace_unreadable_raw_entries() {
    let dir = std::env::temp_dir().join(format!("winc-lsp-raw-command-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("config.json");
    let edited = Config::parse(r#"{"lsp":{"commands":{"rust":"new-server"}}}"#).0;
    let remote =
        Config::parse(r#"{"remote":{"hosts":{"me@build":{"lspCommands":{"rust":"new-server"}}}}}"#)
            .0;
    for (base, edited, disk) in [
        ("{}", &edited, r#"{"lsp":{"commands":{"rust":42}}}"#),
        (
            r#"{"lsp":{"commands":{"rust":"server"}}}"#,
            &edited,
            r#"{"lsp":{"commands":{"rust":["server",42]}}}"#,
        ),
        (
            "{}",
            &remote,
            r#"{"remote":{"hosts":{"me@build":{"lspCommands":{"rust":42}}}}}"#,
        ),
    ] {
        std::fs::write(&path, disk).unwrap();
        assert!(edited.save_to(&path, &Config::parse(base).0).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), disk);
        assert!(!path.with_extension("json.bak").exists());
    }

    let disk = r#"{"lsp":{"commands":{"go":42}}}"#;
    std::fs::write(&path, disk).unwrap();
    let result = edited.save_to(&path, &Config::default()).unwrap();
    assert!(result.config.lsp_commands.contains_key("rust"));
    assert!(
        std::fs::read_to_string(&path)
            .unwrap()
            .contains(r#""go":42"#)
    );
    std::fs::remove_dir_all(dir).unwrap();
}

/// 全局远端 `remote.serverDir` 与 `remote.env` 正常解析与写回，非法环境变量名被忽略并报告。
#[test]
fn remote_default_server_dir_and_env_round_trip() {
    let text = r#"{
        "remote": {
            "serverDir": "  ~/.local/share/winc-server  ",
            "env": {
                "HTTP_PROXY": "http://127.0.0.1:7890",
                "BAD=NAME": "ignored"
            }
        }
    }"#;
    let (config, problems) = Config::parse(text);
    assert_eq!(
        config.remote_server_dir.as_deref(),
        Some("~/.local/share/winc-server")
    );
    assert_eq!(
        config.remote_env.get("HTTP_PROXY").map(String::as_str),
        Some("http://127.0.0.1:7890")
    );
    assert!(!config.remote_env.contains_key("BAD=NAME"));
    assert_eq!(problems.len(), 1);

    let (reparsed, reparsed_problems) = Config::parse(&config.to_json());
    assert!(reparsed_problems.is_empty());
    assert_eq!(reparsed.remote_server_dir, config.remote_server_dir);
    assert_eq!(reparsed.remote_env, config.remote_env);
}
