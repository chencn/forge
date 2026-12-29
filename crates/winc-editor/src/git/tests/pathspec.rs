//! 作用于大量文件的命令：路径参数分批，储藏由标准输入读取路径。

use super::fixtures::{Template, copy_template};
use super::*;
use crate::git::pathspec::{PATHS_PER_CALL, merge_folders, relative_all};

/// 新建仓库：`.gitignore` 忽略 `ignored/`，此外有 `count` 个名字很长的源文件、名字含 `[` 的
/// `[ab].rs`，以及按通配符会被 `[ab].rs` 匹配上的 `a.rs`。都未跟踪，返回仓库目录和各源文件。
fn many_files(name: &str, count: usize) -> (PathBuf, Vec<PathBuf>) {
    let dir = crate::test_util::scratch(name);
    let paths = |root: &Path| {
        let deep = root.join("src/main/java/example/application/service/impl");
        (0..count).map(move |i| deep.join(format!("Feature{i:04}ServiceImplementation.java")))
    };
    copy_template(&dir, Template::ManyFiles(count), |root| {
        init_repo(root);
        std::fs::write(root.join(".gitignore"), "ignored/\n").unwrap();
        std::fs::create_dir_all(root.join("ignored")).unwrap();
        std::fs::write(root.join("ignored/local.txt"), "local\n").unwrap();
        let deep = root.join("src/main/java/example/application/service/impl");
        std::fs::create_dir_all(deep).unwrap();
        for file in paths(root) {
            std::fs::write(file, "class Example {}\n").unwrap();
        }
        for name in ["[ab].rs", "a.rs"] {
            std::fs::write(root.join(name), "fn a() {}\n").unwrap();
        }
    });
    let files = paths(&dir).collect();
    (dir, files)
}

#[test]
fn path_batches_stay_under_the_command_line_limit_in_order() {
    let root = Path::new("/repo");
    let paths: Vec<PathBuf> = (0..2000)
        .map(|i| root.join(format!("src/very/long/folder/name/file{i:04}.rs")))
        .collect();
    let batches = path_batches(root, &paths);
    assert!(batches.len() > 1);
    for batch in &batches {
        let length: usize = batch.iter().map(|s| s.len() + 3).sum();
        assert!(length <= PATHS_PER_CALL, "{length}");
    }
    let all: Vec<OsString> = batches.into_iter().flatten().collect();
    let expected: Vec<OsString> = relative_all(root, &paths).collect();
    assert_eq!(all, expected);
    // 没有路径时仍运行一次，参数与原来相同。
    assert_eq!(path_batches(root, &[]), [Vec::<OsString>::new()]);
}

#[test]
fn whole_selected_folders_merge_into_one_path() {
    let root = Path::new("/repo");
    let p = |s: &str| root.join(s);
    let changed = [
        p("a/x/1.rs"),
        p("a/x/2.rs"),
        p("a/y.rs"),
        p("b/1.rs"),
        p("b/2.rs"),
        p("top.rs"),
    ];
    // `a` 下的改动全部选中，合并到最上层的 `a`；`b` 下有一个没选中，逐个保留。
    let chosen = [
        p("a/x/1.rs"),
        p("a/y.rs"),
        p("a/x/2.rs"),
        p("b/1.rs"),
        p("top.rs"),
    ];
    assert_eq!(
        merge_folders(root, &chosen, &changed),
        [p("a"), p("b/1.rs"), p("top.rs")]
    );
    // 仓库根目录本身不合并。
    assert_eq!(merge_folders(root, &changed, &changed).len(), 3);
}

/// 回归：储藏大量文件时只生成一份储藏；整个选中的目录合并成一项，Windows 上 `git` 内部的
/// 命令不因路径过多而无法运行（`Filename too long`）。
#[test]
fn stashing_many_files_makes_one_stash() {
    let Some(git) = real_git() else {
        return;
    };
    let (dir, files) = many_files("git-stash-many", 1500);
    git.stage(&dir, &[dir.join(".gitignore"), dir.join("a.rs")])
        .unwrap();
    git.commit(&dir, "first", false).unwrap();
    git.stash_paths(&dir, "many", &files).unwrap();
    let list = Command::new("git")
        .arg("-C")
        .arg(&dir)
        .args(["stash", "list"])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&list.stdout).lines().count(), 1);
    assert!(files.iter().all(|f| !f.exists()));
    // 未选中的文件留在工作区。
    assert!(dir.join("[ab].rs").exists());
    let _ = remove_repo(&dir);
}

/// Windows 上远端的文件名在虚拟路径中经过转义：状态中的路径指向的仍是原名的文件，交给 `git` 的
/// 是原名。
#[cfg(windows)]
#[test]
fn remote_names_survive_the_virtual_path() {
    let root = winc_backend::virtual_path(&winc_backend::Target::new("host").unwrap(), b"/repo");
    let status = parse_status(b"? foo%20bar.md\0", &root).unwrap();
    let path = status.entries[0].path.clone();
    assert_eq!(
        winc_backend::locate(&path).unwrap().path,
        b"/repo/foo%20bar.md"
    );
    let specs: Vec<OsString> = relative_all(&root, &[path]).collect();
    assert_eq!(specs, [":(literal)foo%20bar.md"]);
}
