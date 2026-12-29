//! 读取历史的测试：日志、提交、追溯、贮藏和版本的解析。

use super::*;

#[test]
fn head_filter_follows_checkout_and_handles_unborn_head() {
    let Some(git) = real_git() else { return };
    let root = crate::test_util::scratch("git-log-head");
    init_repo(&root);
    set_identity(&root, "t", "t@t");
    let query = LogQuery {
        branches: vec!["HEAD".into()],
        ..LogQuery::default()
    };
    let read = || git.log_stream(&root, &query).unwrap().next(3).unwrap();
    assert!(read().is_empty());
    for subject in ["base", "tip"] {
        assert!(
            fixture_command(&root)
                .args(["commit", "-q", "--allow-empty", "-m", subject])
                .status()
                .unwrap()
                .success()
        );
    }
    let commits = read();
    assert_eq!(commits.len(), 2);
    assert!(
        fixture_command(&root)
            .args(["checkout", "-q", "--detach", "HEAD^"])
            .status()
            .unwrap()
            .success()
    );
    let detached = read();
    assert_eq!(detached.len(), 1);
    assert_eq!(detached[0].oid, commits[1].oid);
    remove_repo(&root).unwrap();
}

#[test]
fn log_subject_cannot_forge_a_record() {
    let (a, p) = ("a".repeat(40), "1".repeat(40));
    // 提交说明中含有 `0x1e`，之后是一条提交号为选项的伪造记录。
    let text = format!(
        "{a}\x1f{p}\x1fAnn\x1fann@x\x1f1700000000\x1f2023-11-15 06:13\x1f\x1fx\x1e--output=/tmp/x\x1f{p}\x1fa\x1fe\x1f0\x1fl\x1f\x1fs\x1e\n\
         {p}\x1f--all\x1fBob\x1fbob@x\x1f1600000000\x1f2020-09-13 20:26\x1f\x1fbad parent\x1e\n"
    );
    let commits = parse_log(&text);
    assert_eq!(commits.len(), 1);
    assert_eq!(commits[0].oid, a);
}

#[test]
fn blame_tracks_paths_when_the_same_commit_appears_under_two_names() {
    let oid = "a".repeat(40);
    let parent = "b".repeat(40);
    let text = format!(
        "{oid} 5 1 2\nauthor Ann\nprevious {parent} first old.rs\nfilename first.rs\n\ta\n\
         {oid} 6 2\nfilename first.rs\n\tb\n\
         {oid} 3 3 1\nprevious {parent} second old.rs\nfilename second.rs\n\tc\n"
    );
    let blame = parse_blame(text.as_bytes());
    let position = |line| {
        let (file, original) = blame.origin(line).unwrap();
        (file.path.as_path(), original)
    };
    assert_eq!(position(0), (Path::new("first.rs"), 5));
    assert_eq!(position(1), (Path::new("first.rs"), 6));
    assert_eq!(position(2), (Path::new("second.rs"), 3));
    assert_eq!(
        blame.origin(2).unwrap().0.previous,
        Some((parent, "second old.rs".into()))
    );
}

#[test]
fn partial_commits_keep_other_staged_files_and_the_execute_bit() {
    let Some(git) = real_git() else {
        return;
    };
    let dir = crate::test_util::scratch("git-partial-index");
    let root = winc_config::files::canonicalize(&dir).unwrap();
    let sh = |args: &[&str]| {
        let out = Command::new("git")
            .arg("-C")
            .arg(&root)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}");
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    };
    init_repo(&root);
    set_identity(&root, "t", "t@t");
    let script = root.join("run.sh");
    std::fs::write(&script, "1\n2\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        sh(&["add", "run.sh"]);
    }
    #[cfg(windows)]
    {
        sh(&["add", "--chmod=+x", "run.sh"]);
    }
    sh(&["commit", "-q", "-m", "first"]);

    // `staged.txt` 已暂存；再把 `run.sh` 的一部分登记到暂存区，其他文件的暂存状态不变。
    std::fs::write(root.join("staged.txt"), "s\n").unwrap();
    sh(&["add", "staged.txt"]);
    std::fs::write(&script, "1\n2\n3\n4\n").unwrap();
    git.stage_content(&root, &script, b"1\n2\n3\n".to_vec())
        .unwrap();
    assert_eq!(
        sh(&["diff", "--cached", "--name-only"]),
        "run.sh\nstaged.txt"
    );
    git.commit(&root, "part", false).unwrap();

    assert_eq!(sh(&["diff", "--cached", "--name-only"]), "");
    assert!(sh(&["ls-tree", "HEAD", "run.sh"]).starts_with("100755 "));
    assert_eq!(sh(&["show", "HEAD:run.sh"]), "1\n2\n3");
    let _ = remove_repo(&dir);
}

#[test]
fn partial_commits_failed_commits_and_missing_contents() {
    let Some(git) = real_git() else {
        return;
    };
    let dir = crate::test_util::scratch("git-unborn");
    let root = winc_config::files::canonicalize(&dir).unwrap();
    let sh = |args: &[&str]| {
        let ok = Command::new("git")
            .arg("-C")
            .arg(&root)
            .args(args)
            .output()
            .unwrap()
            .status
            .success();
        assert!(ok, "git {args:?}");
    };
    init_repo(&root);
    let cancel = Cancel::default();

    // 还没有提交过：文件不在 `HEAD` 里，不算失败；只暂存一部分时同样可以提交，也可以取消暂存。
    let a = root.join("a.txt");
    std::fs::write(&a, "1\n2\n").unwrap();
    assert_eq!(git.head_content(&root, &a, &cancel), Ok(None));
    git.stage_content(&root, &a, b"1\n".to_vec()).unwrap();
    git.unstage(&root, std::slice::from_ref(&a)).unwrap();
    assert_eq!(git.index_content(&root, &a, &cancel), Ok(None));
    git.stage_content(&root, &a, b"1\n".to_vec()).unwrap();
    git.commit(&root, "first", false).unwrap();
    let head = git.head_content(&root, &a, &cancel).unwrap();
    assert_eq!(head.as_deref(), Some(&b"1\n"[..]));
    assert_eq!(std::fs::read_to_string(&a).unwrap(), "1\n2\n");

    // 版本不存在不是「没有该文件」。
    assert!(git.content_at(&root, "no-such-rev", &a, &cancel).is_err());
    assert_eq!(
        git.content_at(&root, "HEAD", &root.join("none.txt"), &cancel),
        Ok(None)
    );

    // 提交被 hooks 拒绝时返回钩子的说明。
    let hook = root.join(".git/hooks/pre-commit");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    winc_backend::testing::write_script(&hook, "#!/bin/sh\necho 不许提交 >&2\nexit 1\n");
    let risks = git.inspect(&root).unwrap();
    git.trust(&root, risks.fingerprint);
    std::fs::write(&a, "1\n2\n3\n").unwrap();
    git.stage(&root, std::slice::from_ref(&a)).unwrap();
    let refused = git.commit(&root, "second", false);
    assert!(refused.unwrap_err().contains("不许提交"));
    // 跳过钩子时可以提交；签署行附加在提交信息末尾。
    let options = CommitOptions {
        sign_off: true,
        no_verify: true,
        ..CommitOptions::default()
    };
    git.commit_with(&root, "second", options).unwrap();
    let message = git.last_message(&root);
    assert!(
        message.starts_with("second\n\nSigned-off-by: t <t@t>"),
        "{message}"
    );

    // 必需的过滤器失败：返回错误，不能当成文件不在 `HEAD` 里。
    std::fs::remove_file(&hook).unwrap();
    std::fs::write(root.join(".gitattributes"), "*.t filter=x\n").unwrap();
    let t = root.join("a.t");
    std::fs::write(&t, "hi\n").unwrap();
    sh(&["add", "a.t", ".gitattributes"]);
    sh(&[
        "-c",
        "user.name=t",
        "-c",
        "user.email=t@t",
        "-c",
        "commit.gpgsign=false",
        "commit",
        "-q",
        "-m",
        "t",
    ]);
    sh(&["config", "filter.x.smudge", "false"]);
    sh(&["config", "filter.x.required", "true"]);
    let risks = git.inspect(&root).unwrap();
    git.trust(&root, risks.fingerprint);
    assert!(git.head_content(&root, &t, &cancel).is_err());

    let _ = remove_repo(&dir);
}

/// `cat-file --batch-check` 的输出：文件给出大小；没有该文件、名称含空格时也认得出，目录和
/// 子模块不是文件内容。
#[test]
fn batch_check_lines_give_file_sizes() {
    let output = b"aaaa blob 12\nHEAD:a b.txt missing\nbbbb tree 40\ncccc blob 0\n";
    assert_eq!(
        super::contents::parse_batch_check(output, 4),
        Ok(vec![Some(12), None, None, Some(0)])
    );
    // 行数不够：输出被截断，不当作全部读到。
    assert!(super::contents::parse_batch_check(b"aaaa blob 12\n", 2).is_err());
}

/// `cat-file --batch` 的输出：每个版本是一行说明和该长度的内容，内容可以含换行符和任意字节。
#[test]
fn batch_output_splits_into_contents() {
    use super::contents::parse_batch;
    let output = b"aaaa blob 4\nx\ny\n\nHEAD:gone missing\nbbbb blob 2\n\x00\xff\n";
    assert_eq!(
        parse_batch(output, 3),
        Ok(vec![
            VersionContent::Bytes(b"x\ny\n".to_vec()),
            VersionContent::Absent,
            VersionContent::Bytes(vec![0, 0xff]),
        ])
    );
    assert!(parse_batch(b"aaaa blob 9\nshort\n", 1).is_err());
}

#[test]
fn merged_logs_keep_repository_identity_and_each_repository_topology() {
    let Some(git) = real_git() else { return };
    let base = crate::test_util::scratch("git-log-repositories");
    let roots = [base.join("a"), base.join("b")];
    let write_commit = |root: &Path, time: i64, subject: &str| {
        assert!(
            fixture_command(root)
                .env("GIT_AUTHOR_DATE", "1000000000 +0000")
                .env("GIT_COMMITTER_DATE", format!("{time} +0000"))
                .args(["commit", "-q", "--allow-empty", "-m", subject])
                .status()
                .unwrap()
                .success()
        );
    };
    // 两个仓库含有同一对象号，仍须分别显示，随后提交的作者时间相同。
    for root in &roots {
        std::fs::create_dir_all(root).unwrap();
        init_repo(root);
        set_identity(root, "t", "t@t");
        write_commit(root, 1100000000, "shared");
    }
    write_commit(&roots[0], 1300000000, "a newer");
    write_commit(&roots[1], 1200000000, "b newer");
    let query = LogQuery::default();
    let mut stream =
        super::log::RepositoryLog::open(&git, &roots[0], &roots, &query, &Cancel::default())
            .unwrap();
    let mut commits = stream.next(1).unwrap();
    assert_eq!(commits[0].subject, "a newer");
    commits.extend(stream.next(8).unwrap());
    assert_eq!(commits.len(), 4);
    assert_eq!(commits[1].subject, "b newer");
    assert_eq!(commits[2].oid, commits[3].oid);
    assert_ne!(commits[2].repository, commits[3].repository);
    let mut view = super::log::LogView::new();
    view.repositories = roots.to_vec();
    let request = view.begin().unwrap();
    view.finish(request.generation, Ok(commits));
    assert_ne!(view.graph[0].line, view.graph[1].line);
    assert_eq!(view.graph[0].line, view.graph[2].line);
    assert_eq!(view.graph[1].line, view.graph[3].line);
    assert!(stream.next(8).unwrap().is_empty());
    remove_repo(&base).unwrap();
}

#[test]
fn commit_graph_detection_and_write_cover_standard_split_and_worktree_repos() {
    let Some(git) = real_git() else { return };
    let base = crate::test_util::scratch("git-log-commit-graph");
    let root = base.join("main");
    let wt = base.join("wt");
    std::fs::create_dir_all(&root).unwrap();
    init_repo(&root);
    set_identity(&root, "t", "t@t");
    for subject in ["first", "second"] {
        assert!(
            fixture_command(&root)
                .args(["commit", "-q", "--allow-empty", "-m", subject])
                .status()
                .unwrap()
                .success()
        );
    }
    let common = root.join(".git");
    let wt_git = common.join("worktrees/wt");
    std::fs::create_dir_all(&wt).unwrap();
    std::fs::create_dir_all(&wt_git).unwrap();
    std::fs::write(wt.join(".git"), format!("gitdir: {}\n", wt_git.display())).unwrap();
    std::fs::write(wt_git.join("commondir"), "../..\n").unwrap();

    // 初始缺少 commit-graph，主仓与附属工作树均应返回 false。
    assert!(!has_commit_graph(&root));
    assert!(!has_commit_graph(&wt));

    // 写入分层 commit-graph 后，主仓与附属工作树均应识别成功。
    git.write_commit_graph(&root, &Cancel::default()).unwrap();
    assert!(has_commit_graph(&root));
    assert!(has_commit_graph(&wt));

    // 同时兼容单体 objects/info/commit-graph 格式。
    let info = common.join("objects/info");
    let _ = std::fs::remove_dir_all(info.join("commit-graphs"));
    assert!(!has_commit_graph(&root));
    std::fs::write(info.join("commit-graph"), b"CGPH").unwrap();
    assert!(has_commit_graph(&root));
    assert!(has_commit_graph(&wt));

    let _ = remove_repo(&base);
}
