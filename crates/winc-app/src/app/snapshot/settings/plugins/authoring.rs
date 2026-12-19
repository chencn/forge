//! 命令行 `winc plugin new`、`winc plugin check`、`winc plugin pack` 与 `winc plugin import-vscode`
//! 的测试。

use winc_backend::fs;
use winc_preview::zip::Archive;

use super::*;
use crate::app::plugins::{MAX_OVERVIEW_BYTES, run_command};
use crate::cli::plugin::Command;

/// 执行子命令，返回退出码、标准输出与标准错误的文字。
fn run(command: &Command) -> (i32, String, String) {
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = run_command(command, &mut out, &mut err);
    let text = |bytes| String::from_utf8(bytes).unwrap();
    (code, text(out), text(err))
}

#[test]
fn plugin_pack_is_reproducible_and_installs_through_the_installer() {
    let dir = search_folder("plugin-cli-pack");
    let root = dir.join("plugins");
    let folder = dir.join("work");
    fs::create_dir_all(folder.join("themes")).unwrap();
    fs::create_dir_all(folder.join("locales")).unwrap();
    let manifest = r#"{
  "id": "acme.pack", "name": "%name%", "version": "1.2.0", "winc": ">=0.2.0",
  "contributes": {"themes": ["themes/night.json"]}
}"#;
    for (file, text) in [
        ("plugin.json", manifest),
        (
            "themes/night.json",
            r#"{"name": "Night", "base": "winc-night"}"#,
        ),
        ("themes/unused.json", "{}"),
        ("locales/en-US.json", r#"{"name": "Acme Pack"}"#),
        ("locales/notes.txt", "not a locale"),
        ("README.md", "readme"),
        ("Overview.md", "intro"),
        ("LICENSE", "license"),
        ("notes.txt", "notes"),
        (".env", "secret"),
    ] {
        fs::write(folder.join(file), text.as_bytes()).unwrap();
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(dir.join("a.txt"), folder.join("CHANGELOG.md")).unwrap();
    // 清单引用之外的文件中只有说明文件进包，用其中一个检查可执行位的往返。
    #[cfg(unix)]
    set_mode(&folder.join("README.md"), 0o755);

    let pack = |name: &str| {
        let output = dir.join(name);
        let command = Command::Pack {
            folder: Some(folder.clone()),
            output: Some(output.clone()),
        };
        let (code, out, err) = run(&command);
        assert_eq!((code, err.as_str()), (0, ""), "{out}");
        fs::read(output).unwrap()
    };
    let bytes = pack("first.zip");
    assert_eq!(bytes, pack("second.zip"));
    let zip = Archive::open(&bytes).unwrap();
    let names: Vec<&str> = zip.names().collect();
    assert_eq!(
        names,
        [
            "LICENSE",
            "Overview.md",
            "README.md",
            "locales/en-US.json",
            "plugin.json",
            "themes/night.json"
        ]
    );

    // 经设置页面的安装过程安装压缩包，安装后的插件读取时没有问题。
    let mut app = app_with(&dir, false);
    app.config.plugins_enabled = Some(true);
    let load = |root: &Path| Arc::new(PluginCatalog::load(root.to_path_buf(), &[], || true));
    app.receive_plugins(Some(load(&root)));
    app.prepare_plugin(dir.join("first.zip"), true);
    let installed = root.join("acme.pack");
    for name in names {
        let source = fs::read(folder.join(name)).unwrap();
        assert_eq!(fs::read(installed.join(name)).unwrap(), source, "{name}");
    }
    #[cfg(unix)]
    for (name, executable) in [("README.md", true), ("LICENSE", false)] {
        let mode = fs::symlink_metadata(installed.join(name)).unwrap().unix;
        assert_eq!(mode.unwrap().mode & 0o100 != 0, executable, "{name}");
    }
    app.receive_plugins(Some(load(&root)));
    assert_eq!(app.plugin_row(0).unwrap().0, "Acme Pack");
    let problems = &app.settings.listed.plugin_details_page[0].problems;
    assert!(problems.is_empty(), "{problems:?}");

    // 介绍超过 64 KiB 时检查报告错误，也不打包。
    let big = vec![b'#'; MAX_OVERVIEW_BYTES as usize + 1];
    fs::write(folder.join("Overview.md"), &big).unwrap();
    let (code, out, _) = run(&Command::Check {
        folder: Some(folder.clone()),
    });
    assert_eq!(code, 1);
    let line = format!(
        "{}: {}: {}",
        folder.join("Overview.md").display(),
        t!("cmd-cli-plugin-error"),
        t!("cmd-cli-plugin-overview-too-large")
    );
    assert!(out.lines().any(|text| text == line), "{out}");
    fs::write(folder.join("Overview.md"), b"intro").unwrap();

    // 超过 1 MiB 的清单不读入，检查直接报告。
    let padded = format!("{manifest}{}", " ".repeat(1 << 20));
    fs::write(folder.join("plugin.json"), padded.as_bytes()).unwrap();
    let (code, out, _) = run(&Command::Check {
        folder: Some(folder.clone()),
    });
    assert_eq!(code, 1);
    assert!(
        out.contains(t!("settings-plugin-manifest-too-large")),
        "{out}"
    );
    fs::write(folder.join("plugin.json"), manifest.as_bytes()).unwrap();

    // 清单引用的文件位于符号链接之后时不打包，即使链接指向插件目录之内。
    #[cfg(unix)]
    {
        fs::rename(folder.join("themes"), folder.join("styles")).unwrap();
        std::os::unix::fs::symlink(folder.join("styles"), folder.join("themes")).unwrap();
        let command = Command::Pack {
            folder: Some(folder.clone()),
            output: Some(dir.join("third.zip")),
        };
        let (code, _, err) = run(&command);
        assert_eq!(code, 1);
        let refused = t!("cmd-cli-plugin-pack-unpackable", file = "themes/night.json");
        assert_eq!(err.trim_end(), refused);
        assert!(!fs::exists(dir.join("third.zip")));
    }
    delete_for_test(&dir).unwrap();
}

#[cfg(unix)]
#[test]
fn plugin_pack_includes_files_that_commands_refer_to() {
    let dir = search_folder("plugin-cli-pack-commands");
    let folder = dir.join("work");
    fs::create_dir_all(folder.join("bin")).unwrap();
    let manifest = r#"{
  "id": "acme.tool", "name": "Tool", "version": "0.1.0", "winc": ">=0.2.0",
  "permissions": [{"kind": "process", "command": "${plugin:dir}/bin/tool", "args": []}],
  "contributes": {"commands": [
    {"id": "run", "title": "Run", "command": "${plugin:dir}/bin/tool", "args": [],
     "shell": false, "in": "background"}
  ]}
}"#;
    fs::write(folder.join("plugin.json"), manifest.as_bytes()).unwrap();
    let output = dir.join("out.zip");
    let pack = || {
        run(&Command::Pack {
            folder: Some(folder.clone()),
            output: Some(output.clone()),
        })
    };

    let (code, out, _) = pack();
    assert_eq!(code, 1);
    // 权限与命令各报告一处，位置在引用路径的字符串上。
    let reported: Vec<&str> = out
        .lines()
        .filter(|line| line.contains("bin/tool"))
        .collect();
    let folder_manifest = folder.join("plugin.json").display().to_string();
    assert_eq!(reported.len(), 2, "{out}");
    assert!(
        reported[0].starts_with(&format!("{folder_manifest}:3:")),
        "{out}"
    );
    assert!(
        reported[1].starts_with(&format!("{folder_manifest}:5:")),
        "{out}"
    );
    assert!(!fs::exists(&output));

    fs::write(folder.join("bin/tool"), b"#!/bin/sh\n").unwrap();
    set_mode(&folder.join("bin/tool"), 0o755);
    let (code, out, err) = pack();
    assert_eq!((code, err.as_str()), (0, ""), "{out}");
    let bytes = fs::read(&output).unwrap();
    let zip = Archive::open(&bytes).unwrap();
    let names: Vec<&str> = zip.names().collect();
    assert_eq!(names, ["bin/tool", "plugin.json"]);
    assert!(zip.is_executable(0));
    delete_for_test(&dir).unwrap();
}

#[cfg(unix)]
#[allow(clippy::disallowed_methods, reason = "只修改本机临时目录")]
fn set_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}
