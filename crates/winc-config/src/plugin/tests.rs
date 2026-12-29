use super::*;

mod discover;
pub(crate) mod expect;
mod flags;
mod formats;
mod manifest;
mod settings_when;

#[test]
fn manifest_validation() {
    let valid = r#"{
        // 声明式插件
        "id":"acme.zig","name":"Zig tools","version":"1.2.0","winc":">=0.2.400,<0.3.0",
        "permissions":["process"], "contributes":{
            "themes":["themes/night.json"],
            "languages":[{"language":"zig","extensions":["zon"],"fileNames":["build.zig.zon"]}],
            "settings":[{"key":"zigPath","title":"Zig path","type":"string","default":"zig"}],
            "languageServers":[{"language":"zig","command":"zls --zig ${setting:zigPath}"}],
            "commands":[{
                "id":"test","title":"Run tests","command":"zig build test","cwd":null,
                "in":"terminal"
            }],
        },
    }"#;
    for (from, to, compatible, errors, commands) in [
        ("", "", true, 0, 1),
        ("themes/night.json", "../night.json", true, 1, 1),
        (
            "\"zig\",\"extensions",
            "\"INVALID\",\"extensions",
            true,
            1,
            1,
        ),
        ("\"process\"", "", true, 2, 0),
        ("\"cwd\":null", "\"cwd\":\"../work\"", true, 1, 0),
        ("build test", "build ${host:os} ${host:arch}", true, 0, 1),
        ("build test", "build ${host:cpu}", true, 1, 0),
        ("--zig ${setting:zigPath}", "--zig ${host:os}", true, 1, 1),
    ] {
        let plugin = Plugin::parse(&valid.replacen(from, to, 1), "0.2.441").unwrap();
        assert_eq!(plugin.settings[0].key, "zigPath");
        assert_eq!(
            (
                plugin.compatible,
                plugin.problems.len(),
                plugin.commands.len()
            ),
            (compatible, errors, commands)
        );
    }
    let old = Plugin::parse(&valid.replacen("<0.3.0", "<0.2.400", 1), "0.2.441").unwrap();
    assert!(!old.compatible);
    assert!(old.problems.is_empty());
    assert!(old.settings.is_empty());
    assert!(old.commands.is_empty());
    for (from, to) in [
        ("acme.zig", "ACME.zig"),
        ("acme.zig", ".."),
        ("1.2.0", "1.02.0"),
        ("<0.3.0", "<0.3"),
        ("process", "network"),
    ] {
        assert!(Plugin::parse(&valid.replace(from, to), "0.2.441").is_err());
    }
    for key in [
        "A0.foo-Bar_Baz",
        "",
        "0zigPath",
        ".zigPath",
        "_zigPath",
        "Zig/Path",
        "État",
    ] {
        let plugin = Plugin::parse(&valid.replace("zigPath", key), "0.2.441").unwrap();
        if key == "A0.foo-Bar_Baz" {
            assert_eq!(plugin.settings[0].key, key);
            assert_eq!(plugin.language_servers.len(), 1);
        } else {
            assert!(plugin.settings.is_empty(), "{key}");
            assert!(plugin.language_servers.is_empty(), "{key}");
        }
    }
    let local = format!(
        "{}-{}",
        Platform::LOCAL.key(),
        Arch::local().map_or("none", Arch::key)
    );
    let hash = "ab".repeat(32);
    let code = |platforms: &str, key: &str, url: &str, sha256: &str, size: &str| {
        let entry = format!(r#"{{"url":"{url}","sha256":"{sha256}","size":{size}}}"#);
        format!(
            r#"{{"id":"acme.tool","name":"Tool","version":"1.0.0","winc":">=0.2.0",
            "permissions":["process"],{platforms}"main":{{"command":"${{plugin:dir}}/.winc-bin/tool",
            "binaries":{{"{key}":{entry}}}}}}}"#
        )
    };
    let url = "https://example.com/tool.zip";
    let plugin = Plugin::parse(&code("", &local, url, &hash, "1024"), "0.2.441").unwrap();
    let main = plugin.main.as_ref().unwrap();
    let binary = main.binary().unwrap();
    assert_eq!(
        (binary.url.as_str(), binary.sha256.as_str()),
        (url, hash.as_str())
    );
    assert_eq!(binary.size, 1024);
    assert!(plugin.problems.is_empty(), "{:?}", plugin.problems);
    let other = if local.starts_with("macos") {
        "linux"
    } else {
        "macos"
    };
    let elsewhere = code("", &format!("{other}-x64"), url, &hash, "1024");
    let plugin = Plugin::parse(&elsewhere, "0.2.441").unwrap();
    assert!(plugin.main.is_some_and(|main| main.binary().is_none()));
    for (platforms, key, url, sha256, size) in [
        (
            "",
            local.as_str(),
            "http://example.com/tool.zip",
            hash.as_str(),
            "1024",
        ),
        (
            "",
            local.as_str(),
            "https://example.com/a b.zip",
            hash.as_str(),
            "1024",
        ),
        ("", local.as_str(), "https://", hash.as_str(), "1024"),
        ("", local.as_str(), url, &hash[1..], "1024"),
        ("", local.as_str(), url, &hash.to_uppercase(), "1024"),
        ("", local.as_str(), url, hash.as_str(), "268435457"),
        ("", local.as_str(), url, hash.as_str(), "0"),
        ("", local.as_str(), url, hash.as_str(), "1.5"),
        ("", "macos-riscv", url, hash.as_str(), "1024"),
        ("", "macos-arm32", url, hash.as_str(), "1024"),
        (
            r#""platforms":["macos"],"#,
            "windows-x64",
            url,
            hash.as_str(),
            "1024",
        ),
    ] {
        let text = code(platforms, key, url, sha256, size);
        let plugin = Plugin::parse(&text, "0.2.441").unwrap();
        assert!(plugin.main.is_none(), "{key} {url} {sha256} {size}");
        assert!(!plugin.problems.is_empty(), "{key} {url} {sha256} {size}");
    }
}

#[test]
fn command_options_validate_fields_and_combinations() {
    let manifest = |mode: &str, options: &str| {
        Plugin::parse(
            &format!(
                r#"{{
                    "id":"acme.commands","name":"Commands","version":"1.0.0","winc":">=0.2.0",
                    "permissions":["process"],"contributes":{{
                        "inputs":[{{"key":"text","title":"Text","type":"text"}}],
                        "commands":[{{
                            "id":"run","title":"Run","command":"echo ${{files:paths}}",
                            "in":"{mode}"{options}
                        }}]
                    }}
                }}"#
            ),
            "0.2.500",
        )
        .unwrap()
    };
    let pattern = r#"{"regexp":"^([^:]+):([0-9]+):(.+)$","file":1,"line":2,"message":3}"#;
    let plugin = manifest(
        "background",
        &format!(
            r#", "stdin":"document","output":{{"to":"newDocument","language":"rust"}},
                "save":"all","args":["${{files:names}}"],"problemPattern":[{pattern}]"#
        ),
    );
    assert!(plugin.problems.is_empty(), "{:?}", plugin.problems);
    let command = &plugin.commands[0];
    assert_eq!(command.stdin, CommandStdin::Document);
    assert_eq!(
        command.output,
        CommandOutput::NewDocument {
            language: Some("rust".to_owned()),
        }
    );
    assert_eq!(command.save, CommandSave::All);
    assert_eq!(command.run.args, ["${files:names}"]);
    let matched = command.problem_patterns[0]
        .captures("src/lib.rs:2:message")
        .unwrap();
    assert_eq!(
        (matched.file, matched.line, matched.message),
        ("src/lib.rs", 2, "message")
    );

    let plugin = manifest(
        "background",
        r#", "runOnSave":{"languages":["rust"]},"output":"notify","save":"file""#,
    );
    assert!(plugin.problems.is_empty(), "{:?}", plugin.problems);
    assert_eq!(
        plugin.commands[0]
            .run_on_save
            .as_ref()
            .unwrap()
            .languages
            .as_deref(),
        Some(&["rust".to_owned()][..])
    );
    let plugin = manifest(
        "background",
        r#", "output":{"to":"open","path":"out/${file:stem}.pdf"}"#,
    );
    assert!(plugin.problems.is_empty(), "{:?}", plugin.problems);
    assert_eq!(
        plugin.commands[0].output,
        CommandOutput::Open {
            path: "out/${file:stem}.pdf".to_owned(),
        }
    );
    let plugin = manifest("background", r#", "output":"openFolder""#);
    assert!(plugin.problems.is_empty(), "{:?}", plugin.problems);
    assert_eq!(plugin.commands[0].output, CommandOutput::OpenFolder);
    let plugin = manifest(
        "terminal",
        &format!(r#", "problemPattern":{pattern},"save":"file""#),
    );
    assert!(plugin.problems.is_empty(), "{:?}", plugin.problems);
    assert_eq!(plugin.commands[0].stdin, CommandStdin::None);
    assert_eq!(plugin.commands[0].output, CommandOutput::Notify);
    assert_eq!(plugin.commands[0].problem_patterns.len(), 1);

    for (mode, options) in [
        ("terminal", r#", "runOnSave":true"#),
        ("background", r#", "stdin":true"#),
        ("background", r#", "save":"allFiles""#),
        ("background", r#", "output":"open""#),
        ("terminal", r#", "output":"openFolder""#),
        (
            "background",
            r#", "output":{"to":"openFolder","path":"out"}"#,
        ),
        (
            "background",
            r#", "output":{"to":"open","path":"../escape"}"#,
        ),
        (
            "background",
            r#", "output":{"to":"open","path":"${files:paths}"}"#,
        ),
        (
            "background",
            r#", "output":{"to":"newDocument","language":"Rust"}"#,
        ),
        (
            "background",
            r#", "output":{"to":"notify","language":"rust"}"#,
        ),
        ("background", r#", "cwd":"${files:paths}""#),
        ("background", r#", "env":{"TARGETS":"${files:names}"}"#),
        ("background", r#", "args":["--files=${files:paths}"]"#),
        (
            "background",
            r#", "runOnSave":true,"output":"replaceDocument""#,
        ),
        (
            "background",
            r#", "runOnSave":true,"args":["${input:text}"]"#,
        ),
        (
            "background",
            r#", "runOnSave":true,"env":{"TEXT":"${selection:text}"}"#,
        ),
        ("background", r#", "runOnSave":true,"stdin":"selection""#),
    ] {
        let plugin = manifest(mode, options);
        assert!(plugin.commands.is_empty(), "{mode} {options}");
        assert_eq!(plugin.problems.len(), 1, "{mode} {options}");
    }

    for invalid in [
        pattern.replace("^([^:]+)", "["),
        pattern.replace("^([^:]+)", &"a".repeat(1024)),
        pattern.replace(r#""file":1"#, r#""file":0"#),
        pattern.replace(r#""line":2"#, r#""line":2.5"#),
        pattern.replace(r#""message":3"#, r#""message":9"#),
        pattern.replace(r#","message":3"#, ""),
        format!("[{pattern},{pattern},{pattern},{pattern},{pattern}]"),
    ] {
        let plugin = manifest("background", &format!(r#", "problemPattern":{invalid}"#));
        assert!(plugin.commands.is_empty(), "{invalid}");
        assert_eq!(plugin.problems.len(), 1, "{invalid}");
    }
}

#[test]
fn command_confirm_is_validated_and_replaces_run_on_save() {
    let manifest = |options: &str| {
        Plugin::parse(
            &format!(
                r#"{{
                    "id":"acme.confirm","name":"Confirm","version":"1.0.0","winc":">=0.2.0",
                    "permissions":["process"],"contributes":{{"commands":[{{
                        "id":"clean","title":"Clean","command":"make","in":"background"{options}
                    }}]}}
                }}"#
            ),
            "0.2.500",
        )
        .unwrap()
    };
    let plugin = manifest(r#", "confirm":"Delete the build folder?""#);
    assert!(plugin.problems.is_empty(), "{:?}", plugin.problems);
    let confirm = plugin.commands[0].confirm.as_deref();
    assert_eq!(confirm, Some("Delete the build folder?"));

    // 需要确认的命令保留，`runOnSave` 被忽略并报告。
    let plugin = manifest(r#", "confirm":"%clean.confirm%","runOnSave":true"#);
    assert_eq!(plugin.commands.len(), 1);
    assert_eq!(plugin.commands[0].run_on_save, None);
    let issue = Issue::from(Reason::ConfirmIgnoresSave).at("runOnSave");
    assert_eq!(
        plugin.problems,
        [expect::named("commands", 1, "clean", issue)]
    );

    let longest = "a".repeat(MAX_CONFIRM_CHARS);
    let plugin = manifest(&format!(r#", "confirm":"{longest}""#));
    assert!(plugin.problems.is_empty(), "{:?}", plugin.problems);
    for value in [
        "true".to_owned(),
        r#""""#.to_owned(),
        r#""  ""#.to_owned(),
        format!(r#""{longest}a""#),
    ] {
        let plugin = manifest(&format!(r#", "confirm":{value}"#));
        assert!(plugin.commands.is_empty(), "{value}");
        assert_eq!(plugin.problems.len(), 1, "{value}");
    }

    // 翻译后的文字同样受上限约束，超出时保留引用。
    let mut plugin = manifest(r#", "confirm":"%clean.confirm%""#);
    let mut tables = LocaleTables::default();
    let table = format!(r#"{{"clean.confirm":"{longest}a"}}"#);
    assert!(tables.insert("en-US", parse_locale_table(&table).unwrap()));
    plugin.apply_locales(&tables, winc_i18n::Locale::EnUs);
    assert_eq!(
        plugin.commands[0].confirm.as_deref(),
        Some("%clean.confirm%")
    );
    let expected = winc_i18n::t!(
        "config-plugin-locale-too-long",
        key = "clean.confirm",
        limit = MAX_CONFIRM_CHARS
    );
    assert_eq!(plugin.problems, [expected]);
}

#[test]
fn narrow_process_permissions_follow_the_execution_mode() {
    let grants = [Permission::Program("ruff".to_owned())];
    for (line, windows, shell, tool) in [
        ("ruff format --stdin-filename {file} -", false, false, true),
        ("ruff --range {start-line}:{end-line}", false, false, true),
        ("/opt/bin/ruff 'two words'", false, false, false),
        (r"C:\tools\ruff.EXE check", true, false, false),
        ("ruff.exe check", false, false, false),
        ("ruff check | other", false, false, true),
        ("ruff check > out", false, false, true),
        ("ruff $HOME", false, false, true),
        ("ruff check *.py", false, false, true),
        ("ruff\nother", false, false, true),
        ("ruff check ${setting:config}", false, true, true),
        ("ruff ${file:path}", false, true, true),
        ("${setting:program} check", false, false, false),
    ] {
        assert_eq!(permits(&grants, line, windows), shell, "{line}");
        assert_eq!(permits_tool(&grants, line, windows), tool, "{line}");
        assert!(permits(&[Permission::Process], line, windows));
    }
}

#[test]
fn git_url_validation_accepts_https_with_host_and_rejects_other_forms() {
    for url in [
        "https://example.com/plugin.git",
        "https://github.com/org/plugin",
        "https://git.internal:8443/org/plugin.git",
        "https://127.0.0.1:8080/plugin.git",
        "https://[::1]:8443/plugin.git",
        "https://example.com",
    ] {
        assert_eq!(validate_git_url(url), Ok(()), "{url}");
        assert!(valid_git_url(url), "{url}");
    }

    for url in [
        "",
        "http://example.com/plugin.git",
        "ssh://git@example.com/plugin.git",
        "git@example.com:org/plugin.git",
        "file:///tmp/plugin",
        "ext::sh -c touch% /tmp/x",
        "/tmp/plugin",
        "./plugin",
        r"C:\plugin",
        "https://",
        "https:///plugin.git",
        "https://:443/plugin.git",
        "https://-bad/plugin.git",
        "https://../plugin.git",
        "https://example.com/a b",
    ] {
        assert_eq!(
            validate_git_url(url),
            Err(PluginGitUrlError::HttpsRequired),
            "{url}"
        );
    }

    for url in [
        "https://user:token@example.com/plugin.git",
        "https://token@example.com/plugin.git",
        "https://@example.com/plugin.git",
    ] {
        assert_eq!(
            validate_git_url(url),
            Err(PluginGitUrlError::UserInfoForbidden),
            "{url}"
        );
    }
}

#[test]
fn windows_permissions_cover_the_exact_file_and_every_declared_platform() {
    let zls = Permission::Program("zls".to_owned());
    let prettier = Permission::Program("prettier.cmd".to_owned());
    for (program, zls_allowed, prettier_allowed) in [
        ("zls", true, false),
        ("zls.exe", true, false),
        ("ZLS.EXE", true, false),
        ("zls.cmd", false, false),
        ("prettier.cmd", false, true),
        ("prettier", false, false),
        (r#""C:\Program Files\ZLS.EXE""#, false, false),
        ("zls.cmd.exe", false, false),
    ] {
        for (grant, allowed) in [(&zls, zls_allowed), (&prettier, prettier_allowed)] {
            let grants = std::slice::from_ref(grant);
            assert_eq!(permits(grants, program, true), allowed, "{program}");
            assert_eq!(permits_tool(grants, program, true), allowed, "{program}");
        }
    }
    for (grant, program, allowed) in [
        ("python3.12", "python3.12.exe", true),
        ("python3.12", "python3.12.cmd", false),
        ("node-22.1", "NODE-22.1.EXE", true),
        ("node-22.1", "node-22.exe", false),
        ("node-22.1.exe", "node-22.1", true),
    ] {
        let grants = [Permission::Program(grant.to_owned())];
        assert_eq!(permits(&grants, program, true), allowed, "{program}");
        assert_eq!(permits_tool(&grants, program, true), allowed, "{program}");
    }
    let text = r#"{
        "id":"test","name":"Test","version":"1.0.0","winc":">=1.0.0",
        "permissions":[{"kind":"process","command":"zls"}], "contributes":{"languageServers":[
            {"language":"zig","command":"ZLS.EXE","platforms":["windows"]},
            {"language":"zig","command":"ZLS.EXE","platforms":["windows","linux"]},
            {"language":"zig","command":"zls.cmd","platforms":["windows"]}
        ]}
    }"#;
    let plugin = Plugin::parse(text, "1.0.0").unwrap();
    assert_eq!(plugin.language_servers.len(), 1);
    assert_eq!(plugin.problems.len(), 2);
    assert_eq!(plugin.permissions, [zls]);
    let invalid = text.replace(
        r#"{"kind":"process","command":"zls"}"#,
        r#"{"program":"zls"}"#,
    );
    assert!(Plugin::parse(&invalid, "1.0.0").is_err());
}

#[test]
fn setting_types_constraints_and_secret_references() {
    let raw = r#"{
        "id":"acme.deploy","name":"Deploy","version":"1.0.0","winc":">=0.2.0",
        "permissions":[{"kind":"process","command":"deploy"}],
        "contributes":{
            "settings":[
                {"key":"config","title":"Config","type":"file","default":"",
                 "extensions":["toml"],"placeholder":"deploy.toml"},
                {"key":"outDir","title":"Output","type":"folder","default":"~/out"},
                {"key":"token","title":"Token","type":"secret","pattern":"[A-Za-z0-9]+"},
                {"key":"notes","title":"Notes","type":"string","default":"a\nb","multiline":true},
                {"key":"region","title":"Region","type":"string","default":"eu-1",
                 "pattern":"[a-z]+-[0-9]","patternMessage":"Use a region such as eu-1."},
                {"key":"retries","title":"Retries","type":"number","default":3,
                 "min":0,"max":10,"integer":true},
                {"key":"secretDefault","title":"Bad","type":"secret","default":"x"},
                {"key":"multiNumber","title":"Bad","type":"number","default":1,"multiline":true},
                {"key":"folderExt","title":"Bad","type":"folder","default":"","extensions":["x"]},
                {"key":"badPattern","title":"Bad","type":"string","default":"","pattern":"("},
                {"key":"patternDefault","title":"Bad","type":"string","default":"EU",
                 "pattern":"[a-z]+"},
                {"key":"relative","title":"Bad","type":"folder","default":"out"},
                {"key":"fraction","title":"Bad","type":"number","default":1.5,"integer":true},
                {"key":"lonelyMessage","title":"Bad","type":"string","default":"",
                 "patternMessage":"x"},
                {"key":"patternNumber","title":"Bad","type":"number","default":1,"pattern":"1"}
            ],
            "inputs":[
                {"key":"otp","title":"One-time code","type":"secret","pattern":"[0-9]{6}"},
                {"key":"remembered","title":"Bad","type":"secret","remember":true},
                {"key":"leak","title":"Bad","type":"text","default":"${setting:token}"}
            ],
            "commands":[
                {"id":"push","title":"Push","command":"deploy",
                 "args":["--out","${setting:outDir}"],
                 "env":{"TOKEN":"${setting:token}","OTP":"${input:otp}"},"in":"terminal"},
                {"id":"argLeak","title":"Bad","command":"deploy","args":["${setting:token}"],
                 "in":"terminal"},
                {"id":"cwdLeak","title":"Bad","command":"deploy","cwd":"${input:otp}",
                 "in":"terminal"}
            ]
        }
    }"#;
    let plugin = Plugin::parse(raw, "0.2.500").unwrap();
    let keys: Vec<_> = plugin.settings.iter().map(|s| s.key.as_str()).collect();
    assert_eq!(
        keys,
        ["config", "outDir", "token", "notes", "region", "retries"]
    );
    let inputs: Vec<_> = plugin.inputs.iter().map(|i| i.key.as_str()).collect();
    assert_eq!(inputs, ["otp"]);
    assert!(!plugin.inputs[0].remember);
    let commands: Vec<_> = plugin.commands.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(commands, ["push"]);
    assert_eq!(plugin.problems.len(), 13);

    let [config, out_dir, token, notes, region, retries] = &plugin.settings[..] else {
        unreachable!()
    };
    assert_eq!(config.placeholder, "deploy.toml");
    assert!(notes.multiline);
    assert!(token.is_secret() && out_dir.is_path());
    assert_eq!(
        config.parse_input("/etc/deploy.toml"),
        Ok(Json::String("/etc/deploy.toml".into()))
    );
    assert_eq!(
        config.parse_input(r"C:\etc\deploy.toml"),
        Ok(Json::String(r"C:\etc\deploy.toml".into()))
    );
    assert_eq!(config.parse_input("/etc/deploy.yaml"), Err(None));
    assert_eq!(
        config.parse_input("deploy.toml"),
        Err(Some(Violation::Path))
    );
    assert_eq!(region.parse_input("EU"), Err(Some(Violation::Pattern)));
    assert_eq!(
        region.constraints.pattern_message,
        "Use a region such as eu-1."
    );
    assert_eq!(
        retries.parse_input("11"),
        Err(Some(Violation::Range(Some(0.0), Some(10.0))))
    );
    assert_eq!(retries.parse_input("2.5"), Err(Some(Violation::Integer)));

    // 保存的值不符合声明时回退到默认值，机密设置从不读取保存的值。
    let saved: std::collections::BTreeMap<String, Json> = [
        ("retries".to_owned(), Json::Number(99.0)),
        ("region".to_owned(), Json::String("eu-2".into())),
        ("token".to_owned(), Json::String("leaked".into())),
    ]
    .into();
    assert_eq!(retries.rejected(Some(&saved)), Some(&Json::Number(99.0)));
    assert_eq!(retries.value(Some(&saved)), &Json::Number(3.0));
    assert_eq!(region.rejected(Some(&saved)), None);
    assert_eq!(region.value(Some(&saved)), &Json::String("eu-2".into()));
    assert_eq!(token.rejected(Some(&saved)), None);
    assert_eq!(token.value(Some(&saved)), &Json::String(String::new()));
    assert_eq!(expand_home("~/out", "/home/me/"), "/home/me/out");
    assert_eq!(expand_home("/srv/out", "/home/me"), "/srv/out");
}

#[test]
fn hardened_main_manifest_and_activation() {
    let parse = |extra: &str| {
        let json = format!(
            r#"{{"id":"acme.t","name":"T","version":"1.0.0","winc":">=0.2.0","permissions":["process"],"main":{{"command":"python3 main.py"{extra}}}}}"#
        );
        Plugin::parse(&json, "0.3.1030")
    };
    let sha = "0".repeat(64);
    for bad_url in [
        r"https://evil.com\\@github.com/a.zip",
        "https://user:pass@github.com/a.zip",
        "https:///missing-host",
        "https://127.0.0.1/a.zip",
        "https://127.0.0.1./a.zip",
        "https://2130706433/a.zip",
        "https://0x7f000001/a.zip",
        "https://0177.0.0.1/a.zip",
        "https://127.1/a.zip",
        "https://[::1]/a.zip",
        "https://[::127.0.0.1]/a.zip",
        "https://[64:ff9b::127.0.0.1]/a.zip",
        "https://[::ffff:127.0.0.1]/a.zip",
        "https://[:::]/a.zip",
        "https://localhost/a.zip",
        "https://sub.localhost/a.zip",
        "https://169.254.169.254/a.zip",
    ] {
        let bin = format!(
            r#","binaries":{{"macos-arm64":{{"url":"{bad_url}","sha256":"{sha}","size":10}}}}"#
        );
        assert!(parse(&bin).unwrap().main.is_none(), "{bad_url}");
    }
    assert!(
        parse(r#","documents":["Bad Lang"]"#)
            .unwrap()
            .main
            .is_none()
    );
    assert!(
        parse(r#","documents":["rust"],"completion":{"languages":["python"]}"#)
            .unwrap()
            .main
            .is_none()
    );
    assert!(
        parse(r#","documents":["rust"],"completion":{"languages":["rust"],"triggerCharacters":["\n"]}"#)
            .unwrap()
            .main
            .is_none()
    );

    let base = parse(r#","documents":["rust"]"#).unwrap();
    let with_comp = parse(
        r#","documents":["rust"],"completion":{"languages":["rust"],"triggerCharacters":["."],"transform":true}"#,
    )
    .unwrap();
    assert_ne!(
        base.main.as_ref().unwrap().activation_permission(&[]),
        with_comp.main.as_ref().unwrap().activation_permission(&[]),
    );
}

#[test]
fn incompatible_future_manifest_and_code_main_errors() {
    let future = r#"{
        "manifestVersion": 2,
        "type": "future",
        "id": "acme.future",
        "name": "Future",
        "version": "1.0.0",
        "winc": ">=99.0.0",
        "unknownFutureField": true,
        "permissions": ["quantumAccess"]
    }"#;
    let parsed = Plugin::parse(future, "0.2.0").expect("future manifest should be incompatible");
    assert!(!parsed.compatible);
    assert!(parsed.problems.is_empty());

    let bad_main = r#"{
        "type": "code",
        "id": "acme.badmain",
        "name": "BadMain",
        "version": "1.0.0",
        "winc": ">=0.2.0",
        "main": {"command": ""}
    }"#;
    let err = Plugin::parse(bad_main, "0.2.0").unwrap_err();
    assert!(err.contains("main"), "expected real main error, got: {err}");
    assert!(
        !err.contains("type"),
        "should not misreport as missing main: {err}"
    );

    let missing_main = r#"{
        "type": "code",
        "id": "acme.nomain",
        "name": "NoMain",
        "version": "1.0.0",
        "winc": ">=0.2.0"
    }"#;
    let err = Plugin::parse(missing_main, "0.2.0").unwrap_err();
    assert!(
        err.contains("main") && err.contains("type"),
        "expected missing main error on type, got: {err}"
    );
    let declarative_with_main = r#"{
        "type": "declarative",
        "id": "acme.decl",
        "name": "Decl",
        "version": "1.0.0",
        "winc": ">=0.2.0",
        "permissions": ["process"],
        "main": {"command": "python3 main.py"}
    }"#;
    assert!(Plugin::parse(declarative_with_main, "0.2.0").is_err());
}
