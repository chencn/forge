//! 监视模式的解码、监视范围和变化通知的编码。

use super::*;

/// 用 `json` 中的 `FileSystemWatcher` 解码一条模式，服务器根目录为 `/work`。
fn rule(json: &str) -> Rule {
    Rule::parse(Value::parse(json).unwrap(), Path::new("/work")).unwrap()
}

/// 相对模式以根目录为起点，`*` 不跨目录，`**` 跨任意层。
#[test]
fn relative_patterns_start_at_the_root() {
    let rs = rule(r#"{"globPattern":"**/*.rs"}"#);
    assert_eq!(rs.base, Path::new("/work"));
    assert!(rs.recursive);
    assert!(rs.matches(Path::new("/work/a.rs")));
    assert!(rs.matches(Path::new("/work/src/deep/b.rs")));
    assert!(!rs.matches(Path::new("/other/a.rs")));
    assert!(!rs.matches(Path::new("/work/a.rsx")));

    let top = rule(r#"{"globPattern":"*.toml"}"#);
    assert!(!top.recursive);
    assert!(top.matches(Path::new("/work/Cargo.toml")));
    assert!(!top.matches(Path::new("/work/crate/Cargo.toml")));
}

/// 被递归监视覆盖的目录不再单独监视；根目录的上级目录只监视这一层。
#[test]
fn the_plan_drops_covered_directories_and_never_recurses_above_the_root() {
    let rules = vec![(
        "w".to_owned(),
        vec![
            rule(r#"{"globPattern":"**/*.rs"}"#),
            rule(r#"{"globPattern":"src/*.rs"}"#),
            rule(r#"{"globPattern":"/work/sub/**/*.toml"}"#),
            rule(r#"{"globPattern":"/elsewhere/**/*.rs"}"#),
            rule(r#"{"globPattern":"/**/*.rs"}"#),
        ],
    )];
    assert_eq!(
        plan(&rules, Path::new("/work")),
        [
            (PathBuf::from("/"), false),
            (PathBuf::from("/elsewhere"), true),
            (PathBuf::from("/work"), true),
        ]
    );
}
