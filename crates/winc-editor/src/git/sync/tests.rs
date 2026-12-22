//! `sync` 的测试：本地改写已推送的提交后以本地版本推送；上游有其他人推送的提交时先拉取再推送；
//! 拉取、变基拉取、同步时未提交的更改的去向。
//!
//! 远程是同一台机器上的裸仓库；依赖本机 `git`，找不到时跳过。

use super::super::tests::fixtures::{
    Template, append_config, copy_template, fixture_command, init_repo,
};
use super::super::tests::real_git;
use super::*;

/// 在 `dir` 中运行 `git args`，失败时 panic。
fn sh(dir: &Path, args: &[&str]) -> String {
    let output = fixture_command(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}");
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

/// 复制裸仓库和已跟踪 `origin/main` 的工作仓库。
fn cloned(name: &str) -> (PathBuf, PathBuf) {
    cloned_with(name, false)
}

/// 复制已推送三行内容的仓库，各测试在不同的行上改动。
fn three_lines(name: &str) -> (PathBuf, PathBuf) {
    cloned_with(name, true)
}

fn cloned_with(name: &str, three_lines: bool) -> (PathBuf, PathBuf) {
    let dir = crate::test_util::scratch(name);
    copy_sync(&dir, three_lines);
    (dir.join("work"), dir.join("remote"))
}

fn copy_sync(root: &Path, three_lines: bool) {
    copy_template(root, Template::Sync(three_lines), |dir| {
        let remote = dir.join("remote");
        let work = dir.join("work");
        if three_lines {
            copy_sync(dir, false);
            std::fs::write(work.join("a.txt"), "one\ntwo\nthree\n").unwrap();
            sh(&work, &["commit", "-q", "-am", "three lines"]);
            sh(&work, &["push", "-q"]);
        } else {
            std::fs::create_dir(&remote).unwrap();
            std::fs::create_dir(&work).unwrap();
            init_bare(&remote);
            init_repo(&work);
            std::fs::write(work.join("a.txt"), "one\n").unwrap();
            sh(&work, &["add", "."]);
            sh(&work, &["commit", "-q", "-m", "one"]);
            sh(
                &work,
                &["remote", "add", "origin", remote.to_str().unwrap()],
            );
            sh(&work, &["push", "-q", "-u", "origin", "main"]);
        }
    });
    set_origin(&root.join("work"), &root.join("remote"));
}

fn init_bare(root: &Path) {
    copy_template(root, Template::Bare, |dir| {
        sh(dir, &["init", "-q", "--bare", "-b", "main"]);
        // 推到本机路径时 `git` 不把 `-c` 的设置传给接收端，接收端随后在后台运行自动维护
        // （`git maintenance run --auto --detach`），推送返回后仍可能在仓库中建立、删除文件，
        // 复制模板或删除目录时读到的条目随即消失。在仓库的配置中关掉。
        sh(dir, &["config", "receive.autoGc", "false"]);
    });
}

fn set_origin(work: &Path, remote: &Path) {
    // 带引号的配置值保留空格，转义反斜杠以保留 Windows 路径。
    let value = remote
        .to_str()
        .unwrap()
        .replace('\\', "\\\\")
        .replace('"', r#"\""#)
        .replace('\n', "\\n")
        .replace('\t', "\\t");
    let config = work.join(".git/config");
    let original = std::fs::read_to_string(&config).unwrap();
    assert_eq!(
        original
            .lines()
            .filter(|line| line.trim_start().starts_with("url = "))
            .count(),
        1
    );
    let mut updated = String::new();
    for line in original.lines() {
        if line.trim_start().starts_with("url = ") {
            updated.push_str(&format!("\turl = \"{value}\"\n"));
        } else {
            updated.push_str(line);
            updated.push('\n');
        }
    }
    std::fs::write(config, updated).unwrap();
}

#[test]
fn commits_pushed_by_others_are_pulled_before_pushing() {
    let Some(git) = real_git() else {
        return;
    };
    let (work, remote) = cloned("sync-others");
    // 另一个工作仓库推送了本地从未有过的提交，本地同时有自己的新提交。
    let other = initial_peer("sync-others-peer", &remote, false);
    std::fs::write(other.join("b.txt"), "theirs\n").unwrap();
    sh(&other, &["add", "."]);
    sh(&other, &["commit", "-q", "-m", "theirs"]);
    sh(&other, &["push", "-q"]);
    std::fs::write(work.join("c.txt"), "ours\n").unwrap();
    sh(&work, &["add", "."]);
    sh(&work, &["commit", "-q", "-m", "ours"]);

    git.sync(&work, false, None).unwrap();
    // 两边的提交都在远程上，没有提交被覆盖。
    let subjects = sh(&remote, &["log", "--format=%s", "main"]);
    assert!(
        subjects.contains("theirs") && subjects.contains("ours"),
        "{subjects}"
    );
    assert_eq!(
        sh(&work, &["rev-parse", "HEAD"]),
        sh(&remote, &["rev-parse", "main"])
    );
}

fn initial_peer(name: &str, remote: &Path, three_lines: bool) -> PathBuf {
    let peer = crate::test_util::scratch(name);
    copy_template(&peer, Template::SyncPeer(three_lines), |dir| {
        sh(dir, &["clone", "-q", remote.to_str().unwrap(), "."]);
    });
    set_origin(&peer, remote);
    peer
}

/// 将同伴的提交推到远程，工作仓库还没有此提交。
fn push_from_peer(name: &str, remote: &Path, file: &str, text: &str) {
    push_peer(&initial_peer(name, remote, true), file, text);
}

fn push_from_updated_peer(name: &str, remote: &Path, file: &str, text: &str) {
    let peer = crate::test_util::scratch(name);
    sh(&peer, &["clone", "-q", remote.to_str().unwrap(), "."]);
    push_peer(&peer, file, text);
}

fn push_peer(peer: &Path, file: &str, text: &str) {
    std::fs::write(peer.join(file), text).unwrap();
    sh(peer, &["add", "."]);
    sh(peer, &["commit", "-q", "-m", "theirs"]);
    sh(peer, &["push", "-q"]);
}

#[test]
fn a_conflicting_restore_is_marked_and_keeps_the_stash() {
    let Some(git) = real_git() else {
        return;
    };
    let (work, remote) = three_lines("pull-carry-conflict");
    push_from_peer(
        "pull-carry-conflict-peer",
        &remote,
        "a.txt",
        "theirs\ntwo\nthree\n",
    );
    std::fs::write(work.join("a.txt"), "mine\ntwo\nthree\n").unwrap();
    let before = git.stash_tip(&work);
    git.pull(&work, None).unwrap();
    // 拉取完成，冲突标记写在工作区里，原更改仍在储藏中。
    assert_eq!(git.carried(&work, before.as_deref()), Carried::Conflicted);
    let text = std::fs::read_to_string(work.join("a.txt")).unwrap();
    assert!(text.contains("<<<<<<<") && text.contains("mine"), "{text}");
    assert!(git.stash_tip(&work).is_some());
    assert_eq!(
        sh(&work, &["rev-parse", "HEAD"]),
        sh(&remote, &["rev-parse", "main"])
    );
}

#[test]
fn rebase_pulls_and_syncs_carry_uncommitted_changes() {
    let Some(git) = real_git() else {
        return;
    };
    // 拉取并变基：本地与上游各有新提交，工作区还有改动（不加 `--autostash` 时 `git` 拒绝变基）。
    let (work, remote) = three_lines("pull-carry-rebase");
    push_from_peer("pull-carry-rebase-peer", &remote, "b.txt", "theirs\n");
    std::fs::write(work.join("c.txt"), "ours\n").unwrap();
    sh(&work, &["add", "c.txt"]);
    sh(&work, &["commit", "-q", "-m", "ours"]);
    std::fs::write(work.join("a.txt"), "one\ntwo\nTHREE\n").unwrap();
    let before = git.stash_tip(&work);
    git.pull(&work, Some(true)).unwrap();
    assert_eq!(git.carried(&work, before.as_deref()), Carried::Restored);
    // 变基而不是合并：历史是一条线，本地提交在上游之上。
    assert_eq!(sh(&work, &["rev-list", "--merges", "--count", "HEAD"]), "0");
    assert_eq!(sh(&work, &["log", "-1", "--format=%s"]), "ours");
    assert_eq!(sh(&work, &["status", "--porcelain"]), "M a.txt");

    // 同步：落后时先拉取，工作区的改动同样保留。
    let (work, remote) = three_lines("sync-carry");
    push_from_peer("sync-carry-peer", &remote, "a.txt", "ONE\ntwo\nthree\n");
    std::fs::write(work.join("a.txt"), "one\ntwo\nTHREE\n").unwrap();
    let before = git.stash_tip(&work);
    assert!(matches!(
        git.sync(&work, false, None).unwrap(),
        Synced::Done(_)
    ));
    assert_eq!(git.carried(&work, before.as_deref()), Carried::Restored);
    let text = std::fs::read_to_string(work.join("a.txt")).unwrap();
    assert_eq!(text, "ONE\ntwo\nTHREE\n");
}

#[test]
fn an_untracked_file_in_the_way_stops_the_pull_without_losing_changes() {
    let Some(git) = real_git() else {
        return;
    };
    // 上游新增的文件在本地是未跟踪的文件：拉取失败，原因说明了是哪个文件；工作区原样不动，
    // 也不留下储藏。
    let (work, remote) = three_lines("pull-carry-untracked");
    push_from_peer("pull-carry-untracked-peer", &remote, "new.txt", "theirs\n");
    std::fs::write(work.join("new.txt"), "mine\n").unwrap();
    std::fs::write(work.join("a.txt"), "one\ntwo\nTHREE\n").unwrap();
    let error = git.pull(&work, None).unwrap_err();
    assert!(error.contains("new.txt"), "{error}");
    assert_eq!(
        std::fs::read_to_string(work.join("new.txt")).unwrap(),
        "mine\n"
    );
    let text = std::fs::read_to_string(work.join("a.txt")).unwrap();
    assert_eq!(text, "one\ntwo\nTHREE\n");
    assert_eq!(git.stash_tip(&work), None);
}

/// 上游与当前分支不同名（从别人的合并请求签出的分支常常这样）：推送、同步写明推到上游；
/// 推送去另一个远程或设置了 `push.default` 时交给 `git` 按配置推送。
#[test]
fn a_differently_named_upstream_is_pushed_to_explicitly() {
    let config = |lines: &[(&str, &str)]| {
        lines
            .iter()
            .map(|(k, v)| format!("{k}\n{v}\0"))
            .collect::<String>()
    };
    let tracking = [
        ("branch.pr/316.remote", "fork"),
        ("branch.pr/316.merge", "refs/heads/feat/x"),
        ("branch.main.remote", "origin"),
    ];
    assert_eq!(
        upstream_target(&config(&tracking), "pr/316"),
        Some(("fork".to_owned(), "refs/heads/feat/x".to_owned()))
    );
    // 同名、上游在本仓库、远程名像选项：交给 `git`。
    assert_eq!(upstream_target(&config(&tracking), "main"), None);
    let local = [("branch.a.remote", "."), ("branch.a.merge", "refs/heads/b")];
    assert_eq!(upstream_target(&config(&local), "a"), None);
    let option = [
        ("branch.a.remote", "-x"),
        ("branch.a.merge", "refs/heads/b"),
    ];
    assert_eq!(upstream_target(&config(&option), "a"), None);
    // 推送去另一个远程、设置了 `push.default`：交给 `git`。推送去的就是上游所在的远程时仍然
    // 写明目标。
    for (extra, expected) in [
        (("push.default", "upstream"), false),
        (("remote.pushdefault", "mine"), false),
        (("branch.pr/316.pushremote", "mine"), false),
        (("remote.pushdefault", "fork"), true),
    ] {
        let lines = [tracking[0], tracking[1], extra];
        let found = upstream_target(&config(&lines), "pr/316");
        assert_eq!(found.is_some(), expected, "{extra:?}");
    }

    let Some(git) = real_git() else {
        return;
    };
    let (work, remote) = cloned("push-renamed");
    sh(
        &work,
        &["switch", "-q", "-c", "pr/1", "--track", "origin/main"],
    );
    std::fs::write(work.join("b.txt"), "two\n").unwrap();
    sh(&work, &["add", "."]);
    sh(&work, &["commit", "-q", "-m", "two"]);
    git.push(&work, true).unwrap();
    assert_eq!(
        sh(&remote, &["rev-parse", "main"]),
        sh(&work, &["rev-parse", "HEAD"])
    );
    assert_eq!(sh(&remote, &["branch", "--list", "pr/1"]), "");

    // 同步：先拉取别人推送的提交，再推回不同名的上游。
    push_from_updated_peer("push-renamed-peer", &remote, "c.txt", "three\n");
    std::fs::write(work.join("d.txt"), "four\n").unwrap();
    sh(&work, &["add", "."]);
    sh(&work, &["commit", "-q", "-m", "four"]);
    assert!(matches!(
        git.sync(&work, false, Some(false)).unwrap(),
        Synced::Done(_)
    ));
    assert_eq!(
        sh(&remote, &["rev-parse", "main"]),
        sh(&work, &["rev-parse", "HEAD"])
    );

    // 推送去另一个远程（从一个仓库拉取、推到自己的仓库）：按 `git` 的规则推到那里同名的
    // 分支，不改上游。
    let mine = crate::test_util::scratch("push-renamed-mine");
    init_bare(&mine);
    sh(&work, &["remote", "add", "mine", mine.to_str().unwrap()]);
    sh(&work, &["config", "remote.pushDefault", "mine"]);
    std::fs::write(work.join("e.txt"), "five\n").unwrap();
    sh(&work, &["add", "."]);
    sh(&work, &["commit", "-q", "-m", "five"]);
    let before = sh(&remote, &["rev-parse", "main"]);
    git.push(&work, true).unwrap();
    assert_eq!(sh(&remote, &["rev-parse", "main"]), before);
    assert_eq!(
        sh(&mine, &["rev-parse", "pr/1"]),
        sh(&work, &["rev-parse", "HEAD"])
    );
}

/// 推送的引用规则（`remote.<名字>.push`）只取对应当前分支的一项；推送去的远程配置了时
/// `push.default` 不起作用（与 `git` 相同），别的远程的配置不算。
#[test]
fn a_push_refspec_maps_only_the_current_branch() {
    let map = |specs: &[&str], branch| refspec_target(specs.iter().copied(), branch);
    let specs = ["+refs/heads/dev:refs/for/dev", "HEAD:refs/for/main"];
    assert_eq!(map(&specs, "x").as_deref(), Some("refs/for/main"));
    assert_eq!(map(&specs, "dev").as_deref(), Some("refs/for/dev"));
    let glob = ["refs/heads/*:refs/for/*"];
    assert_eq!(map(&glob, "feat/x").as_deref(), Some("refs/for/feat/x"));
    // 没有 `:` 的推到同名引用，与不配置相同；排除规则和删除规则不对应分支。
    let none = ["refs/heads/main", "^refs/heads/main", ":refs/for/main"];
    assert_eq!(map(&none, "main"), None);

    let config = |extra: (&str, &str)| {
        [
            ("branch.main.remote", "origin"),
            ("branch.main.merge", "refs/heads/main"),
            extra,
        ]
        .map(|(k, v)| format!("{k}\n{v}\0"))
        .concat()
    };
    let review = config(("remote.origin.push", "HEAD:refs/for/main")) + "push.default\ncurrent\0";
    assert!(upstream_target(&review, "main").is_some());
    let other = config(("remote.fork.push", "HEAD:refs/for/main"));
    assert_eq!(upstream_target(&other, "main"), None);
}

/// 后台获取推进了远程跟踪分支，不能放宽预览时确认的强制推送条件。
#[test]
fn force_push_checks_the_previewed_tip_even_after_fetch() {
    let Some(git) = real_git() else {
        return;
    };
    let (work, remote) = three_lines("push-lease");
    let target = Outgoing::To {
        remote: "origin",
        branch: "main",
    };
    let preview = || {
        git.outgoing(&work, target, "HEAD", 1)
            .unwrap()
            .expected
            .unwrap()
    };
    let before = preview();
    push_from_peer("push-lease-peer", &remote, "peer.txt", "theirs");
    sh(&work, &["fetch", "origin"]);
    let after = preview();
    let push = |oid: &str| git.push_to(&work, ("HEAD", "origin", "main"), false, false, Some(oid));
    assert!(push(&before).is_err());
    assert_eq!(sh(&remote, &["rev-parse", "main"]), after);
    push(&after).unwrap();
    assert_eq!(sh(&remote, &["rev-parse", "main"]), before);
}

/// 切换到尚未发布的分支后，菜单中的推送目标和变基选项应按该分支的配置更新。
#[test]
fn refresh_respects_branch_overrides_and_publish_refspecs() {
    let Some(git) = real_git() else { return };
    let (work, _) = cloned("refresh-sync");
    // 末尾的全角空格属于分支名，不能套用去掉它后的分支配置。
    let branch = "topic.v2\u{3000}";
    append_config(
        &work,
        &format!(
            r#"
[remote "review"]
    url = .
    push = refs/heads/*:refs/for/*
[remote]
    pushDefault = origin
[pull]
    rebase = true
[branch "{branch}"]
    pushRemote = review
    rebase = false
"#
        ),
    );
    let cancel = Cancel::default();
    let main = git.sync_settings(&work, Some(&Head::Branch("main".into())), &cancel);
    assert!(main.pull_rebase);
    assert_eq!(main.destination, Some(("origin".into(), "main".into())));
    // 同名标签会让 symbolic-ref --short 加上 heads/ 前缀。
    sh(&work, &["switch", "-q", "-c", branch]);
    sh(&work, &["tag", branch]);
    let status = git.status(&work, &cancel).unwrap();
    let topic = git.sync_settings(&work, status.head.as_ref(), &cancel);
    assert!(!topic.pull_rebase);
    assert_eq!(topic.publish_remote.as_deref(), Some("review"));
    assert_eq!(git.publish_target(&work, None).unwrap(), "review");
    assert_eq!(git.pull_rebases(&work), Some(topic.pull_rebase));
    assert_eq!(
        git.push_destination(&work, Some("review")),
        topic.destination
    );
    assert_eq!(
        topic.destination,
        Some(("review".into(), format!("refs/for/{branch}")))
    );
}

/// 推到代码评审：对话框里写的完整引用名按原样推送；远程配置了通配的规则时，推送、发布都只把
/// 当前分支推到规则给出的引用，不推其他分支、不建同名的分支，发布也不设上游。
#[test]
fn review_refs_are_pushed_without_touching_branches() {
    let Some(git) = real_git() else {
        return;
    };
    let (work, remote) = cloned("push-review");
    sh(&work, &["commit", "-q", "--allow-empty", "-m", "two"]);
    git.push_to(&work, ("HEAD", "origin", "refs/for/dev"), false, true, None)
        .unwrap();
    // 没有配置推送的引用时去向是上游分支。
    let target = git.push_destination(&work, None);
    assert_eq!(target, Some(("origin".into(), "main".into())));

    sh(
        &work,
        &["config", "remote.origin.push", "refs/heads/*:refs/for/*"],
    );
    sh(&work, &["branch", "other"]);
    let target = git.push_destination(&work, None);
    assert_eq!(target, Some(("origin".into(), "refs/for/main".into())));
    git.push(&work, true).unwrap();
    sh(&work, &["switch", "-q", "-c", "fix"]);
    sh(&work, &["commit", "-q", "--allow-empty", "-m", "fix"]);
    git.push(&work, false).unwrap();

    let refs = sh(&remote, &["for-each-ref", "--format=%(refname)"]);
    assert_eq!(
        refs,
        "refs/for/dev\nrefs/for/fix\nrefs/for/main\nrefs/heads/main"
    );
    let upstream = fixture_command(&work)
        .args(["rev-parse", "--abbrev-ref", "@{upstream}"])
        .output()
        .unwrap();
    assert!(!upstream.status.success(), "发布到代码评审不设上游");
}

/// 推送不签出的分支：按推送去的远程、远程配置的推送的引用和 `push.default` 算出签出后推到的
/// 目标；没有上游时不推送。
#[test]
fn another_branch_is_pushed_where_its_checkout_would_push() {
    let target = |extra: &[(&str, &str)]| {
        let lines = [
            ("branch.pr.remote", "fork"),
            ("branch.pr.merge", "refs/heads/feat"),
        ];
        let config = (lines.iter().chain(extra))
            .map(|(k, v)| format!("{k}\n{v}\0"))
            .collect::<String>();
        SyncConfig::parse(&config, "pr").branch_target("pr")
    };
    let to = |remote: &str, target: &str| Some((remote.to_owned(), target.to_owned()));
    assert_eq!(target(&[]), to("fork", "refs/heads/feat"));
    assert_eq!(
        target(&[("push.default", "current")]),
        to("fork", "refs/heads/pr")
    );
    assert_eq!(target(&[("push.default", "nothing")]), None);
    let mine = ("branch.pr.pushremote", "mine");
    assert_eq!(target(&[mine]), to("mine", "refs/heads/pr"));
    let review = ("remote.fork.push", "refs/heads/*:refs/for/*");
    assert_eq!(target(&[review]), to("fork", "refs/for/pr"));
    assert_eq!(SyncConfig::parse("", "pr").branch_target("pr"), None);
}

/// 不签出的分支：拉取快进到上游，与上游分叉时拒绝、不改分支；推送到上游，没有上游时发布并设为
/// 上游。
#[test]
fn other_branches_are_pulled_and_pushed_without_a_checkout() {
    let Some(git) = real_git() else {
        return;
    };
    let (work, remote) = cloned("other-branches");
    sh(&work, &["branch", "side"]);
    sh(&work, &["push", "-q", "-u", "origin", "side"]);
    sh(&work, &["commit", "-q", "--allow-empty", "-m", "two"]);
    sh(&work, &["push", "-q", "origin", "HEAD:side"]);
    git.fast_forward(&work, "side").unwrap();
    let head = || sh(&work, &["rev-parse", "HEAD"]);
    assert_eq!(sh(&work, &["rev-parse", "side"]), head());

    sh(&work, &["commit", "-q", "--allow-empty", "-m", "three"]);
    sh(&work, &["branch", "-f", "side", "HEAD"]);
    git.push_branch(&work, "side", false).unwrap();
    assert_eq!(sh(&remote, &["rev-parse", "side"]), head());

    sh(&work, &["branch", "fresh"]);
    git.push_branch(&work, "fresh", true).unwrap();
    assert_eq!(sh(&remote, &["rev-parse", "fresh"]), head());
    let merge = sh(&work, &["config", "branch.fresh.merge"]);
    assert_eq!(merge, "refs/heads/fresh");

    let local = head();
    sh(&work, &["reset", "-q", "--hard", "HEAD~1"]);
    sh(&work, &["commit", "-q", "--allow-empty", "-m", "elsewhere"]);
    sh(&work, &["push", "-q", "-f", "origin", "HEAD:side"]);
    assert!(git.fast_forward(&work, "side").is_err());
    assert_eq!(sh(&work, &["rev-parse", "side"]), local);
}
