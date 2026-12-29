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

    assert!(create_run_configs(&root, "lldb").unwrap());
    let (configs, _, problems) = load_run_configs(&root);
    assert_eq!(configs.len(), 1);
    assert_eq!(configs[0].cwd.as_deref(), Some("."));
    assert_eq!(configs[0].command, "echo \"Hello from Winc\"");
    assert!(problems.is_empty());

    std::fs::write(run_configs_path(&root), "{}").unwrap();
    assert!(!create_run_configs(&root, "lldb").unwrap());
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

    assert_eq!(
        add_debug_config(&root, "lldb", &draft).unwrap(),
        "main file"
    );
    let (_, debug, problems) = load_run_configs(&root);
    assert!(debug.len() == 1 && problems.is_empty());

    for source in [
        "{ // note\n}",
        "{\n  \"debug\": [ /* none */ ], // note\n}",
        "{\"debug\": [\n  {\"name\": \"main file\", \"type\": \"go\"}, // note\n]}",
    ] {
        std::fs::write(&path, source).unwrap();
        let name = add_debug_config(&root, "lldb", &draft).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let (_, debug, problems) = parse_run_configs(&path, &text);
        assert!(text.contains("// note") && problems.is_empty(), "{text}");
        assert_eq!(debug.last().unwrap().name, name);
        assert_eq!(debug.len(), 1 + usize::from(source.contains("go")));
    }

    for source in ["{ \"debug\": {} }", "{ \"debug\": ["] {
        std::fs::write(&path, source).unwrap();
        assert!(add_debug_config(&root, "lldb", &draft).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), source);
    }
    std::fs::remove_dir_all(&root).unwrap();
}

/// 复合任务支持 `dependsOn`（单项或列表）与 `dependsOrder`（parallel / sequence），
/// 展开为阶段计划时共享依赖只执行一次，缺失目标和循环依赖报告诊断。
#[test]
fn compound_tasks_resolve_parallel_sequence_and_detect_errors() {
    let source = r#"{
      "configurations": [
        { "name": "clean", "command": "rm -rf out" },
        { "name": "build", "command": "cargo build", "dependsOn": "clean" },
        { "name": "lint", "command": "cargo clippy", "dependsOn": ["clean"] },
        {
          "name": "all",
          "dependsOn": ["build", "lint"],
          "dependsOrder": "parallel"
        },
        {
          "name": "release",
          "command": "echo done",
          "dependsOn": ["clean", "build"],
          "dependsOrder": "sequence"
        }
      ]
    }"#;
    let (configs, _, problems) = parse_run_configs(Path::new(".winc/run.json"), source);
    assert!(problems.is_empty(), "{problems:?}");

    fn names(stages: Vec<Vec<&RunConfig>>) -> Vec<Vec<&str>> {
        stages
            .into_iter()
            .map(|stage| stage.into_iter().map(|c| c.name.as_str()).collect())
            .collect()
    }
    assert_eq!(
        names(resolve_run_plan(&configs, "all").unwrap()),
        vec![vec!["clean"], vec!["build", "lint"]]
    );
    assert_eq!(
        names(resolve_run_plan(&configs, "release").unwrap()),
        vec![vec!["clean"], vec!["build"], vec!["release"]]
    );

    let bad = r#"{
      "configurations": [
        { "name": "a", "command": "echo a", "dependsOn": ["b"] },
        { "name": "b", "command": "echo b", "dependsOn": ["a"] },
        { "name": "c", "dependsOn": ["ghost"] }
      ]
    }"#;
    let (bad_configs, _, bad_problems) = parse_run_configs(Path::new(".winc/run.json"), bad);
    assert!(matches!(
        resolve_run_plan(&bad_configs, "a"),
        Err(RunPlanError::Cycle(_))
    ));
    assert_eq!(
        resolve_run_plan(&bad_configs, "c"),
        Err(RunPlanError::Missing("ghost".into()))
    );
    assert!(bad_problems.len() >= 2, "{bad_problems:?}");
}
