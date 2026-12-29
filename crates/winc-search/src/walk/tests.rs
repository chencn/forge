//! 遍历规则的测试：名字的自然排序，查看变化了的路径。

use super::*;

/// 查看变化了的路径：按所在目录的忽略规则判断是否收录，目录连同其下的内容收录到限定的层数，
/// 刚收录过的目录之下的路径不再查看。
#[test]
fn changed_paths_are_probed_like_the_walk_sees_them() {
    let root = std::env::temp_dir().join(format!("winc-search-probe-{}", std::process::id()));
    for file in [
        "a.rs",
        "debug.log",
        "dir/x.rs",
        "dir/deep/y.rs",
        "dir/deep/deeper/z.rs",
    ] {
        let path = root.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "").unwrap();
    }
    std::fs::create_dir_all(root.join(".git")).unwrap();
    std::fs::write(root.join(".gitignore"), "*.log\n").unwrap();
    let paths: Vec<String> = [
        "",
        ".git",
        "a.rs",
        "debug.log",
        "dir",
        "dir/x.rs",
        "gone.rs",
    ]
    .map(str::to_owned)
    .to_vec();
    let mut sorted = paths.clone();
    sorted.sort_by(|a, b| Path::new(a).cmp(Path::new(b)));
    assert_eq!(sorted, paths);

    let found = probe(&root, &paths[1..], Some(3), &AtomicBool::new(false));
    assert_eq!(found[0], Probe::Unlisted);
    assert_eq!(found[1], Probe::File);
    assert_eq!(found[2], Probe::Unlisted);
    // 目录下的顺序随文件系统而定，调用方自己排序。
    let Probe::Dir {
        mut files,
        mut dirs,
    } = found[3].clone()
    else {
        panic!("{found:?}");
    };
    files.sort();
    dirs.sort();
    assert_eq!(files, ["dir/deep/y.rs", "dir/x.rs"]);
    assert_eq!(dirs, ["dir", "dir/deep"]);
    assert_eq!(found[4], Probe::Covered);
    assert_eq!(found[5], Probe::Missing);

    // 根目录本身：全部收录的文件。
    let whole = probe(&root, &paths[..1], None, &AtomicBool::new(false));
    let Probe::Dir { mut files, .. } = whole[0].clone() else {
        panic!("{whole:?}");
    };
    files.sort();
    assert_eq!(
        files,
        [
            ".gitignore",
            "a.rs",
            "dir/deep/deeper/z.rs",
            "dir/deep/y.rs",
            "dir/x.rs"
        ]
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// 被上级版本库整个忽略、自身又是版本库的目录是嵌套版本库；被忽略的普通目录（及其中的版本库）、
/// 没被忽略的版本库都不算，嵌套版本库里再被忽略的版本库一并找出。
#[test]
fn ignored_repositories_below_a_folder_are_found() {
    let root = std::env::temp_dir().join(format!("winc-search-nested-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    for dir in [
        ".git",
        "sub/.git",
        "sub/lib/.git",
        "sub/vendor/x/.git",
        "other",
        "kept/.git",
    ] {
        std::fs::create_dir_all(root.join(dir)).unwrap();
    }
    std::fs::write(root.join(".gitignore"), "/sub/\n/other/\n").unwrap();
    std::fs::write(root.join("sub/.gitignore"), "vendor/\n/lib/\n").unwrap();

    let found = nested_repositories(&root, &AtomicBool::new(false));
    assert_eq!(found, [root.join("sub"), root.join("sub/lib")]);

    // 内容搜索遍历这些版本库，各按自己的规则。
    std::fs::write(root.join("sub/pom.xml"), "x").unwrap();
    std::fs::write(root.join("sub/vendor/skip.txt"), "x").unwrap();
    std::fs::write(root.join("other/x.txt"), "x").unwrap();
    let filter = crate::Filter::new(&root, "", "").unwrap();
    let scope = crate::Scope::Tree {
        dirs: vec![root.clone()],
        filter,
        ignored: false,
    };
    let mut paths: Vec<PathBuf> = scope.paths(&AtomicBool::new(false)).collect();
    paths.sort();
    assert!(paths.contains(&root.join("sub/pom.xml")), "{paths:?}");
    assert!(
        !paths.contains(&root.join("sub/vendor/skip.txt")),
        "{paths:?}"
    );
    assert!(!paths.contains(&root.join("other/x.txt")), "{paths:?}");

    std::fs::remove_dir_all(&root).unwrap();
}

/// 指向目录的符号链接在 `probe`、嵌套版本库查找和依赖目录查找中都会跟随，成环链接自动跳过。
#[cfg(unix)]
#[test]
fn symlinked_directories_are_followed_without_cycling() {
    use std::os::unix::fs::symlink;

    let root = std::env::temp_dir().join(format!("winc-search-sym-root-{}", std::process::id()));
    let ext = std::env::temp_dir().join(format!("winc-search-sym-ext-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&ext);
    std::fs::create_dir_all(root.join(".git")).unwrap();
    std::fs::create_dir_all(ext.join(".git")).unwrap();
    std::fs::create_dir_all(ext.join("node_modules/pkg")).unwrap();
    std::fs::write(ext.join("main.rs"), "fn main() {}\n").unwrap();
    std::fs::write(root.join(".gitignore"), "/linked/\n").unwrap();
    symlink(&ext, root.join("linked")).unwrap();
    symlink(&root, root.join("cycle")).unwrap();

    // 被上级忽略的软链版本库仍被识别为嵌套版本库。
    assert_eq!(
        nested_repositories(&root, &AtomicBool::new(false)),
        [root.join("linked")]
    );
    // 依赖目录查找能穿透软链目录，且不因成环卡死。
    assert_eq!(
        dependency_folders(&root),
        [root.join("linked/node_modules")]
    );
    // `probe` 将有效软链目录视为目录收录，将成环链接视为不收录。
    let found = probe(
        &root,
        &["cycle".to_owned(), "linked".to_owned()],
        None,
        &AtomicBool::new(false),
    );
    assert_eq!(found[0], Probe::Unlisted);
    let Probe::Dir { files, .. } = &found[1] else {
        panic!("expected Probe::Dir for symlinked repo, got {:?}", found[1]);
    };
    assert_eq!(files, &["linked/main.rs"]);

    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&ext);
}
