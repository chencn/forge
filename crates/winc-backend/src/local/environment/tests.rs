//! 环境合并的测试：合并出错会使终端丢失父 shell 设置的变量或 `PATH` 中的目录。

use super::*;

/// 每行依次为继承来的值、启动时的记录、当前的记录和合并的结果，`PATH` 的目录以空格分隔。
#[test]
fn recorded_changes_keep_what_the_parent_shell_set() {
    let paths = [
        // 有新目录，继承来的与记录一致：与记录的顺序相同。
        ("sys user", "sys user", "sys new user", "sys new user"),
        // 继承来的缺少用户部分，记录没有变化。
        ("sys", "sys user", "sys user", "sys user"),
        // 父 shell 在前后加入的目录保留，新目录插在记录的位置，去掉的目录消失。
        (
            "venv sys old user tail",
            "sys old user",
            "sys new user",
            "venv sys new user tail",
        ),
        // 父 shell 提前的目录不移动，大小写和末尾的分隔符不同视为同一目录。
        (
            "user sys USER/",
            "sys user",
            "sys user new",
            "user sys USER/ new",
        ),
        // 新目录排在记录的最前：仍在父 shell 加入的目录之后。
        ("venv sys", "sys", "new sys", "venv new sys"),
    ];
    let join = |dirs: &str| std::env::join_paths(dirs.split(' ')).unwrap();
    for (own, start, now, expected) in paths {
        let vars = |name: &str, dirs| vec![(OsString::from(name), join(dirs))];
        let merged = merge(vars("Path", own), &vars("PATH", start), &vars("PATH", now));
        assert_eq!(merged, vars("Path", expected), "{own} | {start} | {now}");
    }

    let others = [
        (Some("a"), Some("a"), Some("b"), Some("b")),
        (Some("a"), Some("a"), None, None),
        (Some("shell"), Some("a"), Some("b"), Some("shell")),
        (Some("shell"), Some("a"), None, Some("shell")),
        (Some("shell"), None, None, Some("shell")),
        (None, Some("a"), Some("a"), Some("a")),
    ];
    for case @ (own, start, now, expected) in others {
        let vars = |name: &str, value: Option<&str>| -> Vars {
            value.map(|v| (name.into(), v.into())).into_iter().collect()
        };
        let merged = merge(vars("Name", own), &vars("NAME", start), &vars("NAME", now));
        let value = value_of(&merged, "name".as_ref());
        assert_eq!(value, expected.map(OsStr::new), "{case:?}");
    }
}
