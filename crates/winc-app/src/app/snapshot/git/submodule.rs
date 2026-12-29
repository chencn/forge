//! 子模块的端到端测试：父仓库归属、指针变化只读差异以及回滚同步更新子模块工作区。

use std::path::{Path, PathBuf};

use crate::app::git::commit::RollbackTo;
use winc_editor::diff_view::RIGHT;

use super::*;

/// 临时本地子模块仓库：`base` 下是子模块的 `origin` 和父仓库 `parent`。
struct SubmoduleRepo {
    base: PathBuf,
    parent: PathBuf,
    sub: PathBuf,
    old: String,
    new: String,
}

/// 在 `name` 的测试目录里建立子模块仓库（`file://` 本地 remote，不联网）。
///
/// 机器上没有可用的 `git` 时返回 `None`（测试跳过）。
fn submodule_repo(name: &str) -> Option<SubmoduleRepo> {
    if !Command::new(git_program())
        .arg("--version")
        .output()
        .is_ok_and(|out| out.status.success())
    {
        skip_without_git("无法用 git 建子模块测试仓库");
        return None;
    }
    let base = search_folder(name);
    let origin = base.join("origin");
    let parent = base.join("parent");
    std::fs::create_dir_all(&origin).unwrap();
    std::fs::create_dir_all(&parent).unwrap();
    for dir in [&origin, &parent] {
        git_in(dir, &["init", "-q", "-b", "main"]);
        git_in(dir, &["config", "user.name", "t"]);
        git_in(dir, &["config", "user.email", "t@t"]);
        git_in(dir, &["config", "commit.gpgsign", "false"]);
    }
    std::fs::write(origin.join("a.txt"), "one\n").unwrap();
    git_in(&origin, &["add", "a.txt"]);
    git_in(&origin, &["commit", "-q", "-m", "one"]);
    let old = output(&origin, &["rev-parse", "HEAD"]);
    std::fs::write(origin.join("a.txt"), "two\n").unwrap();
    git_in(&origin, &["add", "a.txt"]);
    git_in(&origin, &["commit", "-q", "-m", "two"]);
    let new = output(&origin, &["rev-parse", "HEAD"]);
    std::fs::write(parent.join("p.txt"), "p\n").unwrap();
    git_in(&parent, &["add", "p.txt"]);
    git_in(&parent, &["commit", "-q", "-m", "parent"]);
    let url = if cfg!(windows) {
        format!("file:///{}", origin.to_string_lossy().replace('\\', "/"))
    } else {
        format!("file://{}", origin.display())
    };
    git_in(
        &parent,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            &url,
            "sub",
        ],
    );
    let sub = parent.join("sub");
    git_in(&parent, &["commit", "-q", "-m", "add submodule"]);
    Some(SubmoduleRepo {
        base,
        parent,
        sub,
        old,
        new,
    })
}

/// 在 `dir` 中运行 `git args`，返回标准输出（去掉末尾换行）。
fn output(dir: &Path, args: &[&str]) -> String {
    let out = Command::new(git_program())
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}");
    String::from_utf8_lossy(&out.stdout).trim_end().to_owned()
}

/// 子模块工作区当前检出的提交号。
fn submodule_head(sub: &Path) -> String {
    output(sub, &["rev-parse", "HEAD"])
}

/// 父仓库暂存区中记录的 gitlink 提交号。
fn staged_gitlink(parent: &Path) -> String {
    let staged = output(parent, &["ls-files", "--stage", "--", "sub"]);
    staged
        .split_whitespace()
        .nth(1)
        .unwrap_or_default()
        .to_owned()
}

/// 子模块指针变化归属父仓库，可打开只读差异，回滚时同步恢复暂存区与子模块工作区。
#[test]
fn submodule_diff_and_rollback_in_parent_repository() {
    let Some(repo) = submodule_repo("git-submodule-flow") else {
        return;
    };
    // 父仓库记录新提交，子模块工作区切回旧提交：未暂存的指针变化。
    git_in(&repo.sub, &["checkout", "-q", &repo.old]);
    let Some((mut app, _root)) = open_git_app(&repo.parent, false) else {
        return;
    };
    git_wait(&mut app, |app| {
        app.git.repositories.contains(&repo.sub)
            && app.git.status.as_ref().is_some_and(|status| {
                status
                    .entries
                    .iter()
                    .any(|entry| entry.path == repo.sub && entry.is_submodule)
            })
    });
    assert_eq!(
        app.repo_of(&repo.sub),
        Some((repo.parent.clone(), repo.sub.clone()))
    );

    // 点击子模块打开只读差异：两侧显示父仓库视角下的新旧提交号。
    app.run_action(Action::ShowCommit);
    paint(&mut app);
    let index = app
        .git
        .status
        .as_ref()
        .unwrap()
        .entries
        .iter()
        .position(|entry| entry.path == repo.sub)
        .unwrap();
    app.press_commit(CommitTarget::File(index));
    let view = app
        .editor
        .documents
        .iter()
        .find_map(|doc| doc.diff.as_deref())
        .expect("子模块差异没有打开");
    assert_eq!(
        view.old.text.to_string(),
        format!("Subproject commit {}\n", repo.new)
    );
    assert_eq!(
        view.new.text.to_string(),
        format!("Subproject commit {}\n", repo.old)
    );
    assert!(view.new.path.is_none() && view.editable_path(RIGHT).is_none());

    // 未暂存的指针变化：回滚到暂存区后子模块工作区恢复到父仓库记录的提交。
    app.git_rollback(vec![repo.sub.clone()], RollbackTo::Index);
    git_wait(&mut app, |app| !app.git.commit.busy);
    assert_eq!(submodule_head(&repo.sub), repo.new);
    assert_eq!(staged_gitlink(&repo.parent), repo.new);

    // 已暂存的指针变化：回滚到 HEAD 后先恢复暂存区，再恢复子模块工作区。
    git_in(&repo.sub, &["checkout", "-q", &repo.old]);
    git_in(&repo.parent, &["add", "sub"]);
    app.git_refresh();
    git_wait(&mut app, |app| {
        app.git.status.as_ref().is_some_and(|status| {
            status
                .entries
                .iter()
                .any(|entry| entry.path == repo.sub && entry.staged.is_some())
        })
    });
    app.git_rollback(vec![repo.sub.clone()], RollbackTo::Head);
    git_wait(&mut app, |app| !app.git.commit.busy);
    assert_eq!(staged_gitlink(&repo.parent), repo.new);
    assert_eq!(submodule_head(&repo.sub), repo.new);

    let _ = std::fs::remove_dir_all(&repo.base);
}
