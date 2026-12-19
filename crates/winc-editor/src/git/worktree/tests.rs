//! 工作树的测试：解析 `worktree list` 的输出、默认目录与避免重名、复制被忽略的文件、移除前的
//! 检查结果。

use super::super::tests::fixtures::{init_repo, remove_repo};
use super::*;

/// 配置的目录与仓库不在同一系统中时用默认位置；对发行版中的仓库，`~/` 指发行版内的主目录。
#[cfg(windows)]
#[test]
fn configured_roots_on_another_system_are_not_used() {
    let main = Path::new(r"\\wsl.localhost\Ubuntu\home\me\winc");
    let beside = Path::new(r"\\wsl.localhost\Ubuntu\home\me\winc.worktrees");
    assert_eq!(worktree_parent(main, Some(r"D:\trees"), None), beside);
    let windows_home = Path::new(r"C:\Users\me");
    assert_eq!(
        worktree_parent(main, Some("~/trees"), Some(windows_home)),
        beside
    );
    let linux_home = Path::new(r"\\wsl.localhost\Ubuntu\home\me");
    assert_eq!(
        worktree_parent(main, Some("~/trees"), Some(linux_home)),
        linux_home.join("trees").join("winc")
    );
    // 发行版内的绝对路径接在仓库的访问路径上，仍在同一发行版中。
    assert_eq!(
        worktree_parent(main, Some("/srv/trees"), None),
        Path::new(r"\\wsl.localhost\Ubuntu\srv\trees\winc")
    );
    let local = Path::new(r"C:\work\winc");
    assert_eq!(
        worktree_parent(local, Some(r"\\wsl.localhost\Ubuntu\trees"), None),
        Path::new(r"C:\work\winc.worktrees")
    );
}

/// 新建的工作树复制被忽略、匹配 glob 的文件；移除前数出改动、判断分支是否已合并。
#[test]
fn copies_ignored_files_and_checks_before_removing() {
    let Some(git) = super::super::tests::real_git() else {
        return;
    };
    let dir = crate::test_util::scratch("worktree-copy");
    let main = dir.join("repo");
    std::fs::create_dir_all(main.join("config")).unwrap();
    let sh = |args: &[&str]| {
        let ok = Command::new("git")
            .arg("-C")
            .arg(&main)
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .output()
            .unwrap()
            .status
            .success();
        assert!(ok, "git {args:?}");
    };
    init_repo(&main);
    std::fs::write(main.join(".gitignore"), ".env*\ntarget/\nconfig/\n").unwrap();
    std::fs::write(main.join("README"), "hi").unwrap();
    sh(&["add", "."]);
    sh(&["commit", "-q", "-m", "first"]);
    std::fs::write(main.join(".env"), "KEY=1").unwrap();
    std::fs::write(main.join(".env.local"), "KEY=2").unwrap();
    std::fs::write(main.join("config").join("local.toml"), "x").unwrap();
    std::fs::create_dir_all(main.join("target")).unwrap();
    std::fs::write(main.join("target").join("big"), "x").unwrap();

    let linked = dir.join("repo.worktrees").join("feat");
    sh(&[
        "worktree",
        "add",
        "-q",
        "-b",
        "feat",
        linked.to_str().unwrap(),
    ]);
    let cancel = Cancel::default();
    let globs = [".env*".to_owned(), "config".to_owned()];
    assert_eq!(git.copy_ignored(&main, &linked, &globs, &cancel), Ok(3));
    assert_eq!(
        std::fs::read_to_string(linked.join(".env.local")).unwrap(),
        "KEY=2"
    );
    assert!(linked.join("config").join("local.toml").is_file());
    assert!(!linked.join("target").exists());
    // 再复制一次时不覆盖 `to` 里已有的同名文件。
    std::fs::write(linked.join(".env"), "mine").unwrap();
    assert_eq!(git.copy_ignored(&main, &linked, &globs, &cancel), Ok(0));
    assert_eq!(
        std::fs::read_to_string(linked.join(".env")).unwrap(),
        "mine"
    );
    assert!(
        git.copy_ignored(&main, &linked, &["a[".to_owned()], &cancel)
            .is_err()
    );
    // 新工作树位于被忽略的目录 `target/` 里面时不复制 `target/`，否则会无休止地嵌套。
    let inside = main.join("target").join("wt");
    std::fs::create_dir_all(&inside).unwrap();
    let target = ["target".to_owned()];
    assert_eq!(git.copy_ignored(&main, &inside, &target, &cancel), Ok(0));

    let list = git.worktrees(&main, &cancel).unwrap();
    // 新分支仍在 `main` 上，算已合并；改动一个文件、新增一个未跟踪文件后各计数为 1。
    std::fs::write(linked.join("README"), "changed").unwrap();
    std::fs::write(linked.join("new.txt"), "x").unwrap();
    let check = git.check_worktree(&main, &list[1], &cancel).unwrap();
    assert_eq!(
        check,
        WorktreeCheck {
            changed: 1,
            untracked: 1,
            merged: true,
            unreachable: 0,
        }
    );
    // 游离地提交两次：这两个提交不在任何分支上，移除工作树后无法再找回。
    let commit = |dir: &Path| {
        let ok = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(["-c", "commit.gpgsign=false"])
            .args(["commit", "-q", "--allow-empty", "-m", "x"])
            .status()
            .unwrap()
            .success();
        assert!(ok);
    };
    let detached = dir.join("repo.worktrees").join("detached");
    sh(&[
        "worktree",
        "add",
        "-q",
        "--detach",
        detached.to_str().unwrap(),
    ]);
    commit(&detached);
    commit(&detached);
    let list = git.worktrees(&main, &cancel).unwrap();
    let i = list.iter().position(|w| w.branch().is_none()).unwrap();
    assert_eq!(
        git.check_worktree(&main, &list[i], &cancel)
            .unwrap()
            .unreachable,
        2
    );
    // 有上游的分支看上游：分支已合并到 `HEAD`，但上游落后时不能用 `-d` 删除。
    sh(&["remote", "add", "origin", main.to_str().unwrap()]);
    sh(&["update-ref", "refs/remotes/origin/feat", "HEAD"]);
    sh(&["branch", "--set-upstream-to=origin/feat", "feat"]);
    commit(&linked);
    sh(&["merge", "-q", "--ff-only", "feat"]);
    let list = git.worktrees(&main, &cancel).unwrap();
    let i = list
        .iter()
        .position(|w| w.branch() == Some("feat"))
        .unwrap();
    assert!(!git.check_worktree(&main, &list[i], &cancel).unwrap().merged);

    // 上游引用已不存在（远程分支被删除后获取时清掉了）：和 `git branch -d` 一样改看 `HEAD`，
    // 检查不会失败。
    sh(&["update-ref", "-d", "refs/remotes/origin/feat"]);
    let list = git.worktrees(&main, &cancel).unwrap();
    let i = list
        .iter()
        .position(|w| w.branch() == Some("feat"))
        .unwrap();
    assert!(git.check_worktree(&main, &list[i], &cancel).unwrap().merged);
    commit(&linked);
    assert!(!git.check_worktree(&main, &list[i], &cancel).unwrap().merged);
    let _ = remove_repo(&dir);
}
