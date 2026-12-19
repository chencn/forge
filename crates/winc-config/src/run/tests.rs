//! `run` 的测试：覆盖配置的解析、校验、指纹和按项目生成的文件。

use super::*;

/// 无效的项和重名的项被跳过并报告，其余仍可用。
#[test]
fn bad_entries_are_skipped_and_reported() {
    let (configs, problems) = parse_run_configs(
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
    assert_eq!(load_run_configs(&root), (Vec::new(), Vec::new()));

    assert!(create_run_configs(&root).unwrap());
    let (configs, problems) = load_run_configs(&root);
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
