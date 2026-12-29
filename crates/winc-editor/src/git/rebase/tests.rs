//! `rebase` 的测试：待办列表的生成、输出解析，以及在真实仓库中重排、丢弃、压缩、改写和暂停。

use super::super::tests::fixtures::{
    Template, copy_template, fixture_command, init_repo, remove_repo, set_identity,
};
use super::super::tests::real_git;
use super::*;

fn step(oid: &str, action: RebaseAction, message: Option<&str>) -> RebaseStep {
    RebaseStep {
        oid: oid.to_owned(),
        action,
        message: message.map(str::to_owned),
    }
}

/// 在临时目录建立仓库，依次提交 `names`：每个提交新增一个同名文件。
fn repository(name: &str, names: &[&'static str]) -> Option<(Git, PathBuf)> {
    let git = real_git()?;
    let root = crate::test_util::scratch(name);
    copy_commits(&root, names);
    Some((git, root))
}

fn copy_commits(root: &Path, names: &[&'static str]) {
    let Some((name, before)) = names.split_last() else {
        init_repo(root);
        set_identity(root, "t", "t@t");
        return;
    };
    copy_template(root, Template::Rebase(names.to_vec()), |dir| {
        copy_commits(dir, before);
        std::fs::write(dir.join(name), name).unwrap();
        run(dir, &["add", "--all"]);
        run(dir, &["commit", "-q", "-m", name]);
    });
}

fn run(root: &Path, args: &[&str]) -> String {
    let output = fixture_command(root).args(args).output().unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap()
}

fn subjects(root: &Path) -> Vec<String> {
    run(root, &["log", "--format=%s"])
        .lines()
        .map(str::to_owned)
        .collect()
}

fn oid_of(root: &Path, subject: &str) -> String {
    let log = run(root, &["log", "--format=%H %s"]);
    let line = log.lines().find(|l| l.ends_with(subject)).unwrap();
    line.split(' ').next().unwrap().to_owned()
}

#[test]
fn a_plan_refuses_commits_off_the_branch_and_merges() {
    let Some((git, root)) = repository("rebase-refuse", &["a", "b"]) else {
        return;
    };
    run(&root, &["switch", "-q", "-c", "side", "HEAD~1"]);
    std::fs::write(root.join("s"), "s").unwrap();
    run(&root, &["add", "--all"]);
    run(&root, &["commit", "-q", "-m", "s"]);
    let side = oid_of(&root, "s");
    run(&root, &["switch", "-q", "main"]);
    assert!(git.rebase_plan(&root, &side).is_err());
    let first = oid_of(&root, "b");
    run(&root, &["merge", "-q", "--no-edit", "--no-ff", "side"]);
    assert!(git.rebase_plan(&root, &first).is_err());
    let _ = remove_repo(&root);
}

/// 随变基移动的分支写在并入其提交的各步之后，根提交丢弃时，指向它的分支不移动。
#[test]
fn branches_follow_the_commits_merged_into_theirs() {
    use RebaseAction::*;
    let branches = [("a", "refs/heads/low"), ("b", "refs/heads/mid")];
    let branches = branches.map(|(oid, name)| (oid.to_owned(), name.to_owned()));
    let steps = [("a", Drop), ("b", Pick), ("c", Fixup), ("d", Pick)];
    let steps = steps.map(|(oid, action)| step(oid, action, None));
    let rest = "pick b\nfixup c\nupdate-ref refs/heads/mid\npick d\n";
    assert_eq!(
        rebase_todo(&steps, &branches, true),
        format!("drop a\n{rest}")
    );
    assert_eq!(
        rebase_todo(&steps, &branches, false),
        format!("drop a\nupdate-ref refs/heads/low\n{rest}")
    );
}

#[test]
fn commits_can_be_reordered_dropped_squashed_and_reworded() {
    use RebaseAction::*;
    let Some((git, root)) = repository("rebase-run", &["a", "b", "c", "d", "e"]) else {
        return;
    };
    // 未提交的更改应当保留。
    std::fs::write(root.join("a"), "changed").unwrap();
    let oid = |name: &str| oid_of(&root, name);
    let steps = [
        step(&oid("c"), Reword, Some("it's new\n\nC:\\x 100% \"q\"")),
        step(&oid("b"), Pick, None),
        step(&oid("d"), Fixup, None),
        step(&oid("e"), Drop, None),
    ];
    let stopped = git
        .interactive_rebase(&root, Some(&oid("a")), &steps)
        .unwrap();
    assert!(!stopped);
    assert_eq!(subjects(&root), ["b", "it's new", "a"]);
    let message = run(&root, &["log", "-1", "--format=%B", "HEAD~1"]);
    assert_eq!(message.trim_end(), "it's new\n\nC:\\x 100% \"q\"");
    // `fixup` 的文件并入 `b`，丢弃的文件不存在。
    assert!(root.join("d").exists() && !root.join("e").exists());
    assert_eq!(std::fs::read_to_string(root.join("a")).unwrap(), "changed");
    // 待办文件不留在仓库里。
    let todo = run(&root, &["rev-parse", "--git-path", "winc-rebase-todo"]);
    assert!(!root.join(todo.trim()).exists());
    let _ = remove_repo(&root);
}

/// 改写 `HEAD` 的信息只改信息：暂存区里的更改不并入，合并提交也可以改。
#[test]
fn rewording_head_amends_only_the_message() {
    let Some((git, root)) = repository("rebase-reword-head", &["a", "b"]) else {
        return;
    };
    let head = oid_of(&root, "b");
    let plan = git.reword_plan(&root, &head).unwrap();
    assert_eq!(plan.commits.len(), 1);
    assert_eq!(plan.commits[0].message, "b");
    std::fs::write(root.join("a"), "staged").unwrap();
    run(&root, &["add", "a"]);
    git.reword_head(&root, &head, "b2\n\nbody").unwrap();
    assert_eq!(subjects(&root), ["b2", "a"]);
    let staged = run(&root, &["diff", "--cached", "--name-only"]);
    assert_eq!(staged.trim(), "a");
    // `HEAD` 已经变了：不改。
    assert!(git.reword_head(&root, &head, "b3").is_err());

    run(&root, &["commit", "-qm", "c"]);
    run(&root, &["switch", "-q", "-c", "side", "HEAD~1"]);
    std::fs::write(root.join("s"), "s").unwrap();
    run(&root, &["add", "--all"]);
    run(&root, &["commit", "-qm", "s"]);
    run(&root, &["switch", "-q", "main"]);
    run(
        &root,
        &["merge", "-q", "--no-edit", "--no-ff", "-m", "m", "side"],
    );
    let merge = oid_of(&root, "m");
    let plan = git.reword_plan(&root, &merge).unwrap();
    assert_eq!(plan.commits.len(), 1);
    git.reword_head(&root, &merge, "merged").unwrap();
    assert_eq!(subjects(&root)[0], "merged");
    let _ = remove_repo(&root);
}

/// 读出范围以后分支又有了提交：不变基，新的提交不会因为不在待办列表里而丢失。
#[test]
fn a_branch_that_moved_is_not_rebased() {
    use RebaseAction::*;
    let Some((git, root)) = repository("rebase-moved", &["a", "b", "c"]) else {
        return;
    };
    let plan = git.rebase_plan(&root, &oid_of(&root, "b")).unwrap();
    std::fs::write(root.join("d"), "d").unwrap();
    run(&root, &["add", "--all"]);
    run(&root, &["commit", "-q", "-m", "d"]);
    let steps: Vec<RebaseStep> = (plan.commits.iter())
        .map(|c| step(&c.oid, if c.subject == "b" { Drop } else { Pick }, None))
        .collect();
    assert!(
        git.interactive_rebase(&root, plan.base.as_deref(), &steps)
            .is_err()
    );
    assert_eq!(subjects(&root), ["d", "c", "b", "a"]);
    let _ = remove_repo(&root);
}
