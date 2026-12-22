//! `run` 的测试：覆盖配置的解析、校验、指纹和按项目生成的文件。

use super::*;

/// 无效的项和重名的项被跳过并报告，其余仍可用。
#[test]
fn bad_entries_are_skipped_and_reported() {
    let (configs, _, problems) = parse_run_configs(
        Path::new(".winc/run.json"),
        r#"{"configurations": [
            {"name": "ok", "command": "a"},
            {"name": "ok", "command": "b"},
            {"name": "", "command": "c"},
            {"name": "no command"},
            {"name": "bad args", "command": "d", "args": [1]},
            {"name": "bad env", "command": "e", "env": {"A=B": "1"}}
        ]}"#,
    );
    assert_eq!(configs.len(), 1);
    assert_eq!(configs[0].command, "a");
    assert_eq!(problems.len(), 5);
}

fn temporary(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("winc-run-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

/// 没有项目文件时写出全部字段的示例；文件已存在时不覆盖，没有文件时什么也不报告。
#[test]
fn the_template_is_valid_and_never_overwrites() {
    let root = temporary("template");
    assert_eq!(load_run_configs(&root), LoadedConfigs::default());

    assert!(create_run_configs(&root).unwrap());
    let (configs, _, problems) = load_run_configs(&root);
    assert_eq!(configs.len(), 1);
    assert_eq!(configs[0].cwd.as_deref(), Some("."));
    assert_eq!(configs[0].command, "echo \"Hello from Winc\"");
    assert!(problems.is_empty());

    std::fs::write(run_configs_path(&root), "{}").unwrap();
    assert!(!create_run_configs(&root).unwrap());
    assert_eq!(
        std::fs::read_to_string(run_configs_path(&root)).unwrap(),
        "{}"
    );
    std::fs::remove_dir_all(&root).unwrap();
}

/// 加入调试配置时保留原有的内容和注释，重名时加上序号，内容无效时不改动文件。
#[test]
fn adding_a_debug_config_keeps_the_rest_of_the_file() {
    let root = temporary("debug-draft");
    let path = run_configs_path(&root);
    let file = root.join("src/main file.c");
    let draft = debug_draft(&root, &file, false, |_| true).unwrap();
    let build = "clang -g \"src/main file.c\" -o \"src/main file.out\"";
    assert_eq!(draft.build.as_deref(), Some(build));

    assert_eq!(add_debug_config(&root, &draft).unwrap(), "main file");
    let (_, debug, problems) = load_run_configs(&root);
    assert!(debug.len() == 1 && problems.is_empty());

    for source in [
        "{ // note\n}",
        "{\n  \"debug\": [ /* none */ ], // note\n}",
        "{\"debug\": [\n  {\"name\": \"main file\", \"type\": \"go\"}, // note\n]}",
    ] {
        std::fs::write(&path, source).unwrap();
        let name = add_debug_config(&root, &draft).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let (_, debug, problems) = parse_run_configs(&path, &text);
        assert!(text.contains("// note") && problems.is_empty(), "{text}");
        assert_eq!(debug.last().unwrap().name, name);
        assert_eq!(debug.len(), 1 + usize::from(source.contains("go")));
    }

    for source in ["{ \"debug\": {} }", "{ \"debug\": ["] {
        std::fs::write(&path, source).unwrap();
        assert!(add_debug_config(&root, &draft).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), source);
    }
    std::fs::remove_dir_all(&root).unwrap();
}
