//! `detect` 的测试：覆盖各语言的命令和证据要求、工作区、名字校验、同名和数量上限。

use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;

/// 新建空的临时目录；用例并行运行且名字可能相同，用序号区分。
fn temporary(name: &str) -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let serial = NEXT.fetch_add(1, Ordering::Relaxed);
    let process = std::process::id();
    let root = std::env::temp_dir().join(format!("winc-detect-{name}-{process}-{serial}"));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

fn commands(root: &Path) -> Vec<String> {
    detect_commands(root).into_iter().map(|(_, c)| c).collect()
}

/// 在 `files`（路径，内容）组成的项目里识别命令。
fn commands_in(name: &str, files: &[(&str, &str)]) -> Vec<String> {
    let root = temporary(name);
    for (file, text) in files {
        let path = root.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let found = commands(&root);
    std::fs::remove_dir_all(&root).unwrap();
    found
}

/// 含 shell 特殊字符的名字不会拼进命令。
#[test]
fn unsafe_names_are_skipped() {
    let scripts = r#"{"scripts": {"ok": "x", "a;rm -rf": "x", "$(evil)": "x", "-flag": "x"}}"#;
    assert_eq!(
        commands_in("unsafe", &[("package.json", scripts)]),
        ["npm run ok"]
    );
    let makefile = "a b:\n\ttrue\n`evil`:\n\ttrue\nfine:\n\ttrue\n";
    assert_eq!(
        commands_in("unsafe-make", &[("Makefile", makefile)]),
        ["make"]
    );
    assert!(safe_component("api:check"));
    assert!(!safe_component(""));
}

fn write_files(root: &Path, files: &[(&str, &str)]) {
    for (file, text) in files {
        let path = root.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
}

#[test]
fn detects_forge_languages_and_scenarios() {
    let root = temporary("maven-spring");
    write_files(
        &root,
        &[
            (
                "pom.xml",
                "<project><artifactId>demo</artifactId><dependencies></dependencies><build><plugins><plugin><artifactId>spring-boot-maven-plugin</artifactId></plugin></plugins></build></project>",
            ),
            (
                "src/main/java/com/example/App.java",
                "package com.example;\n@SpringBootApplication\npublic class App { public static void main(String[] args) {} }",
            ),
        ],
    );
    let configs = detect_configs(&root);
    assert!(
        configs
            .iter()
            .any(|c| c.name == "demo [spring-boot:run]" && c.command == "mvn spring-boot:run"),
        "{:?}",
        configs
            .iter()
            .map(|c| (&c.name, &c.command))
            .collect::<Vec<_>>()
    );
    std::fs::remove_dir_all(&root).unwrap();

    let root = temporary("wails");
    write_files(&root, &[("go.mod", "module demo\n"), ("wails.json", "{}")]);
    let configs = detect_configs(&root);
    assert_eq!(configs[0].command, "wails dev");
    std::fs::remove_dir_all(&root).unwrap();

    let root = temporary("bare-java");
    write_files(
        &root,
        &[(
            "App.java",
            "public class App { public static void main(String[] args) {} }",
        )],
    );
    let configs = detect_configs(&root);
    assert_eq!(configs[0].command, "java App.java");
    std::fs::remove_dir_all(&root).unwrap();

    let root = temporary("clojure");
    write_files(&root, &[("deps.edn", "{:aliases {:dev {}}}")]);
    let configs = detect_configs(&root);
    assert_eq!(configs[0].command, "clojure -M:dev");
    std::fs::remove_dir_all(&root).unwrap();
}

/// npm 脚本按 `package.json` 里书写的次序出（不按字典序），并按工作目录分块；不同子目录的
/// 同名脚本各是各的一条。
#[test]
fn npm_scripts_keep_file_order_and_working_dirs() {
    let root = temporary("npm-order");
    write_files(
        &root,
        &[
            (
                "frontend-desktop/package.json",
                r#"{"name":"desk","scripts":{"dev":"vite","build:dev":"x","build":"x","test":"x"}}"#,
            ),
            (
                "frontend-mobile/package.json",
                r#"{"name":"mob","scripts":{"dev":"vite","prebuild":"x","build":"x"}}"#,
            ),
        ],
    );
    let configs = detect_configs(&root);
    let listed: Vec<(&str, Option<&str>)> = configs
        .iter()
        .filter(|c| c.command.starts_with("npm run"))
        .map(|c| (c.name.as_str(), c.cwd.as_deref()))
        .collect();
    assert_eq!(
        listed,
        [
            ("dev", Some("frontend-desktop")),
            ("build:dev", Some("frontend-desktop")),
            ("build", Some("frontend-desktop")),
            ("test", Some("frontend-desktop")),
            ("dev", Some("frontend-mobile")),
            ("prebuild", Some("frontend-mobile")),
            ("build", Some("frontend-mobile")),
        ]
    );
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn detects_local_lua_make_and_shell() {
    let root = temporary("make");
    write_files(&root, &[("Makefile", "run:\n\techo hi\n")]);
    assert_eq!(detect_configs(&root)[0].command, "make run");
    std::fs::remove_dir_all(&root).unwrap();

    let root = temporary("lua");
    write_files(&root, &[("conf.lua", "function love.conf() end")]);
    assert_eq!(detect_configs(&root)[0].command, "love .");
    std::fs::remove_dir_all(&root).unwrap();

    let root = temporary("shell");
    write_files(&root, &[("run.sh", "#!/bin/sh\n")]);
    assert!(detect_configs(&root)[0].command.ends_with("run.sh"));
    std::fs::remove_dir_all(&root).unwrap();
}
