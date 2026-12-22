//! `git` 模块的测试：解析各条命令的输出、在真实仓库里提交与回滚、只提交一部分、信任检查，
//! 分批读取日志，以及操作的 askpass 程序和输出记录。
//!
//! 依赖本机 `git` 的测试在找不到 `git` 时跳过。

use super::*;
use fixtures::{fixture_command, init_repo, remove_repo, set_identity};

mod commit;
mod discover;
pub(super) mod fixtures;
mod history;
#[cfg(unix)]
mod identity;
mod locate;
mod pathspec;

fn root() -> PathBuf {
    PathBuf::from("/repo")
}

#[test]
fn parses_branch_and_every_kind_of_entry() {
    let output = [
        "# branch.oid 1234567890abcdef",
        "# branch.head main",
        "# branch.upstream origin/main",
        "# branch.ab +2 -1",
        "1 .M N... 100644 100644 100644 aaa bbb src/main.rs",
        "1 A. N... 000000 100644 100644 000 bbb new file.rs",
        "2 R. N... 100644 100644 100644 aaa aaa R100 src/new.rs",
        "src/old.rs",
        "u UU N... 100644 100644 100644 100644 a b c conflict.rs",
        "? notes/",
        "? todo.txt",
        "! target/",
        "! src/cache.tmp",
        "",
    ]
    .join("\0");
    let status = parse_status(output.as_bytes(), &root()).unwrap();
    assert_eq!(status.head, Some(Head::Branch("main".into())));
    assert_eq!((status.ahead, status.behind), (2, 1));
    let shown: Vec<_> = status
        .entries
        .iter()
        .map(|e| (e.path.clone(), e.staged, e.unstaged))
        .collect();
    assert_eq!(
        shown,
        [
            (root().join("src/main.rs"), None, Some(Change::Modified)),
            (root().join("new file.rs"), Some(Change::Added), None),
            (root().join("src/new.rs"), Some(Change::Renamed), None),
            (root().join("conflict.rs"), None, Some(Change::Conflicted)),
            (root().join("notes"), None, Some(Change::Untracked)),
            (root().join("todo.txt"), None, Some(Change::Untracked)),
        ]
    );
    assert_eq!(status.entries[2].from, Some(root().join("src/old.rs")));
    // 只有未跟踪的整个目录（以 `/` 结尾的那一项）记成目录。
    let dirs: Vec<bool> = status.entries.iter().map(|e| e.is_dir).collect();
    assert_eq!(dirs, [false, false, false, false, true, false]);
    // 被忽略的项不计为改动，单独列在 `ignored` 里；目录的路径不含末尾的 `/`。
    assert_eq!(
        status.ignored,
        [root().join("target"), root().join("src/cache.tmp")]
    );
}

#[test]
fn an_upstream_that_no_longer_exists_counts_as_none() {
    let output = "refs/heads/gone\0 \0origin/gone\0a\nrefs/heads/kept\0 \0origin/kept\0b\n\
                  refs/heads/local\0 \0kept\0c\nrefs/heads/origin/kept\0 \0remotes/origin/kept\0d\n\
                  refs/remotes/origin/kept\0 \0\0b\n";
    let branches = parse_branches(output);
    let upstream = |name: &str| {
        let branch = branches.iter().find(|b| b.name == name).unwrap();
        branch.upstream.as_deref()
    };
    assert_eq!(upstream("gone"), None);
    assert!(branches.iter().any(|b| b.name == "gone" && b.gone));
    assert!(branches.iter().all(|b| b.name == "gone" || !b.gone));
    assert_eq!(upstream("kept"), Some("origin/kept"));
    // 上游可以是本地分支；和本地分支同名时 `git` 写成带 `remotes/` 的形式。
    assert_eq!(upstream("local"), Some("kept"));
    assert_eq!(upstream("origin/kept"), Some("remotes/origin/kept"));
}

/// 返回不依赖本机全局配置的 `git`：给定提交身份，关掉提交签名。
///
/// 找不到 `git` 时返回 `None`。
pub(super) fn real_git() -> Option<Git> {
    static GIT: std::sync::OnceLock<Option<Git>> = std::sync::OnceLock::new();
    let mut git = GIT.get_or_init(|| real_git_with(None)).clone()?;
    // 信任状态由各测试独立维护。
    git.trust = Arc::default();
    Some(git)
}

/// 同 [`real_git`]，`program` 是代替 `git` 运行的程序（模拟旧版本的脚本）。
pub(super) fn real_git_with(program: Option<&str>) -> Option<Git> {
    let mut vars: Vec<_> = std::env::vars_os().collect();
    for (k, v) in [
        ("GIT_AUTHOR_NAME", "t"),
        ("GIT_AUTHOR_EMAIL", "t@t"),
        ("GIT_COMMITTER_NAME", "t"),
        ("GIT_COMMITTER_EMAIL", "t@t"),
        ("GIT_CONFIG_COUNT", "1"),
        ("GIT_CONFIG_KEY_0", "commit.gpgsign"),
        ("GIT_CONFIG_VALUE_0", "false"),
    ] {
        vars.push((k.into(), v.into()));
    }
    Git::find_with(&Shell::with_vars(vars), program).ok()
}

/// 复用本机程序的探测结果，用指定的环境运行命令。
pub(super) fn git_with_shell(shell: Shell) -> Option<Git> {
    let mut git = real_git()?;
    git.shell = shell;
    Some(git)
}

#[test]
fn risks_only_count_repository_settings_that_run_commands() {
    let out = b"global\0core.pager\nless\0local\0core.fsmonitor\ntrue\0local\0user.name\nt\0\
local\0filter.a.b.smudge\ncat\0worktree\0core.hookspath\n.husky\0local\0diff.x.textconv\nsh\0";
    let risks = parse_risks(out, Path::new("/r"), None, None);
    assert_eq!(
        risks.items,
        [
            "filter.a.b.smudge = cat",
            "core.hookspath = .husky",
            "diff.x.textconv = sh"
        ]
    );
    assert_eq!(risks.filters, ["a.b"]);
    assert!(
        parse_risks(
            b"local\0core.fsmonitor\nfalse\0",
            Path::new("/r"),
            None,
            None
        )
        .is_empty()
    );
    assert_ne!(
        parse_risks(
            b"local\0core.fsmonitor\nsh x\0",
            Path::new("/r"),
            None,
            None
        )
        .fingerprint,
        parse_risks(
            b"local\0core.fsmonitor\nsh y\0",
            Path::new("/r"),
            None,
            None
        )
        .fingerprint,
        "改了命令要重新确认"
    );
}

/// 包装程序可能不向发行版传递环境变量。后台查询仍应读到暂存状态，并保持索引不变。
#[cfg(unix)]
#[test]
fn status_through_a_wrapper_leaves_the_index_untouched() {
    let Some(mut git) = real_git() else { return };
    let root = crate::test_util::scratch("status-index");
    init_repo(&root);
    let file = root.join("added");
    std::fs::write(&file, "contents").unwrap();
    git.stage(&root, std::slice::from_ref(&file)).unwrap();
    let index = root.join(".git/index");
    let before = std::fs::read(&index).unwrap();
    std::fs::File::open(&file)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH)
        .unwrap();
    git.program = root.join(".git/wrapper");
    winc_backend::testing::write_script(
        &git.program,
        "#!/bin/sh\nunset GIT_OPTIONAL_LOCKS\nexec git \"$@\"\n",
    );
    let status = git.status(&root, &Cancel::default()).unwrap();
    assert_eq!(status.entries[0].staged, Some(Change::Added));
    assert_eq!(std::fs::read(index).unwrap(), before);
    let _ = remove_repo(&root);
}

/// 回归：2.26 以前的 `git` 没有 `--show-scope`，读不出仓库的配置，每个仓库都要求信任。改为
/// 按范围分别读取，结果（含 `include` 进来的配置）和指纹与 `--show-scope` 相同。
///
/// 找不到 `git` 时跳过。
#[test]
fn reading_scopes_one_by_one_finds_the_same_risks() {
    let shell = Shell::with_vars(std::env::vars_os().collect());
    let Some(git) = git_with_shell(shell) else {
        return;
    };
    let dir = crate::test_util::scratch("trust-scopes");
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
    sh(&["config", "core.fsmonitor", "sh -c true"]);
    sh(&["config", "core.hooksPath", "tools/hooks"]);
    std::fs::write(root.join(".git/extra"), "[filter \"x\"]\n\tclean = cat\n").unwrap();
    sh(&["config", "include.path", "extra"]);

    let mut command = git.at(&root);
    command.args(["config", "--list", "--show-scope", "-z"]);
    let scoped = git
        .run(&mut command, SHOW_TIMEOUT, &Cancel::default())
        .unwrap();
    let by_scope = git.config_by_scope(&root, &Cancel::default()).unwrap();
    let risks = |out: &[u8]| parse_risks(out, &root, None, None);
    let (expected, found) = (risks(&scoped), risks(&by_scope));
    assert!(
        found.items.contains(&"filter.x.clean = cat".to_owned()),
        "{found:?}"
    );
    assert_eq!(found, expected);

    // 不认识 `--show-scope` 的 `git`（按 2.25 的样子以 129 退出）：检查仍然得出同样的结果。
    #[cfg(unix)]
    {
        let fake = dir.join("old-git");
        let body = "#!/bin/sh\nfor a in \"$@\"; do\n  if [ \"$a\" = --show-scope ]; then\n    \
                    echo \"error: unknown option \\`show-scope'\" >&2; exit 129\n  fi\ndone\n\
                    exec git \"$@\"\n";
        winc_backend::testing::write_script(&fake, body);
        let old = Git::find_with(&git.shell, Some(&fake.to_string_lossy())).unwrap();
        let inspected = old.inspect(&root).unwrap();
        assert_eq!(inspected.items, expected.items);
        assert_eq!(inspected.fingerprint, expected.fingerprint);
    }

    let _ = remove_repo(&dir);
}

#[test]
fn trust_expires_when_config_or_an_included_file_changes() {
    let Some(git) = real_git() else {
        return;
    };
    let root = crate::test_util::scratch("trust-refresh");
    init_repo(&root);
    let config = root.join(".git/config");
    let extra = root.join(".git/extra");
    let first = "[diff]\nexternal = first\n";
    let other = "[diff]\nexternal = other\n";
    let check = |path: &Path| {
        winc_backend::fs::write(path, first).unwrap();
        git.trust(&root, git.inspect(&root).unwrap().fingerprint);
        winc_backend::fs::write(path, other).unwrap();
        git.status(&root, &Cancel::default()).unwrap();
        assert!(
            git.untrusted(&root)
                .unwrap()
                .items
                .contains(&"diff.external = other".to_owned())
        );
    };
    check(&config);
    winc_backend::fs::write(&config, "[include]\npath = extra\n").unwrap();
    check(&extra);
    let _ = remove_repo(&root);
}

/// 回归：设置 `core.hooksPath` 后仍按 `.git/hooks` 判断，配置目录里的钩子内容变化时不会
/// 要求重新确认。
#[cfg(unix)]
#[test]
fn risks_follow_the_configured_hooks_path() {
    use std::os::unix::fs::PermissionsExt;
    let root = crate::test_util::scratch("hooks-path");
    let (custom, default) = (root.join(".husky"), root.join(".git/hooks"));
    let hook = |dir: &Path, body: &str| {
        std::fs::create_dir_all(dir).unwrap();
        let path = dir.join("pre-commit");
        std::fs::write(&path, body).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    };
    hook(&custom, "a");
    hook(&default, "x");
    // 名字不是钩子名的可执行文件（备份、示例）不会运行，不计入。
    for name in ["pre-push.bak-lfs", "pre-commit.sample"] {
        let path = custom.join(name);
        std::fs::write(&path, "b").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let local = b"local\0core.hookspath\n.husky/\0";
    let home = root.join("home");
    let risks = |out: &[u8]| parse_risks(out, &root, Some(&default), Some(&home));

    let before = risks(local);
    assert_eq!(
        before.items,
        ["core.hookspath = .husky/", ".husky/pre-commit"]
    );
    hook(&custom, "b");
    assert_ne!(
        risks(local).fingerprint,
        before.fingerprint,
        "钩子变了要重新确认"
    );
    // `.git/hooks` 不再运行：它变了不影响。
    let after = risks(local).fingerprint;
    hook(&default, "y");
    assert_eq!(risks(local).fingerprint, after);
    // 仓库配置里 `~/` 开头的路径从仓库所在系统的主目录算起。
    hook(&home.join("hooks"), "h");
    let tilde = risks(b"local\0core.hookspath\n~/hooks\0");
    assert_eq!(
        tilde.items,
        ["core.hookspath = ~/hooks", "~/hooks/pre-commit"]
    );
    // 用户自己的配置指向的绝对路径是用户的钩子，不算仓库的风险。
    let global = format!("global\0core.hookspath\n{}\0", custom.display());
    assert!(risks(global.as_bytes()).is_empty());

    let _ = remove_repo(&root);
}

/// 回归（#515）：远端主机上的仓库，用户全局设置的钩子目录（`/home/…`）在 Windows 上不算绝对
/// 路径，被当成仓库的钩子，提交、切换分支都要求先信任。路径按仓库所在系统的写法解析。
#[test]
fn hooks_paths_of_a_remote_repository_use_its_system_paths() {
    let target = winc_backend::Target::new("dev").unwrap();
    let at = |path: &str| winc_backend::virtual_path(&target, path.as_bytes());
    let root = at("/home/dev/repo");
    let hooks = |out: &[u8]| hooks_dir(out, &root, None, None);
    assert_eq!(
        hooks(b"global\0core.hookspath\n/home/dev/.git-global-hooks\0"),
        None
    );
    assert_eq!(hooks(b"system\0core.hookspath\n/etc/git-hooks\0"), None);
    let local = hooks(b"local\0core.hookspath\n/srv/hooks\0");
    assert_eq!(local, Some((at("/srv/hooks"), "/srv/hooks".to_owned())));
    let relative = hooks(b"worktree\0core.hookspath\n.husky/\0");
    assert_eq!(
        relative,
        Some((at("/home/dev/repo/.husky"), ".husky".to_owned()))
    );
}

/// 仓库的配置里有过滤器和 fsmonitor 命令、hooks 目录里有钩子：信任之前读状态、取内容都
/// 不运行它们，提交被拒绝；信任之后仍然运行。
///
/// 找不到 `git` 时跳过。
#[test]
fn untrusted_repository_commands_do_not_run() {
    let shell = Shell::with_vars(std::env::vars_os().collect());
    let Some(git) = git_with_shell(shell) else {
        return;
    };
    let dir = crate::test_util::scratch("trust");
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
    set_identity(&root, "t", "t@t");
    std::fs::write(root.join(".gitattributes"), "*.t filter=x\n").unwrap();
    std::fs::write(root.join("a.t"), "hi\n").unwrap();
    sh(&["add", "."]);
    sh(&["commit", "-q", "-m", "a"]);
    let marker = root.join("ran");
    let touch = format!("touch '{}'; cat", marker.display());
    sh(&["config", "filter.x.smudge", &touch]);
    sh(&["config", "filter.x.clean", &touch]);
    sh(&[
        "config",
        "core.fsmonitor",
        &format!("touch '{}'; false", marker.display()),
    ]);
    std::fs::write(root.join("a.t"), "changed\n").unwrap();

    let cancel = Cancel::default();
    git.status(&root, &cancel).unwrap();
    assert_eq!(
        git.head_content(&root, &root.join("a.t"), &cancel)
            .unwrap()
            .as_deref(),
        Some(&b"hi\n"[..])
    );
    assert!(!marker.exists(), "不可信的仓库里运行了配置中的命令");
    let risks = git.untrusted(&root).expect("应当不可信");
    assert_eq!(risks.filters, ["x"]);
    let refused = git.commit(&root, "m", false);
    assert!(refused.unwrap_err().contains("信任"));
    assert!(git.operate(&root, &["switch", "-c", "b"]).is_err());

    git.trust(&root, risks.fingerprint);
    assert!(git.untrusted(&root).is_none());
    git.head_content(&root, &root.join("a.t"), &cancel).unwrap();
    assert!(marker.exists(), "信任以后照常运行过滤器");

    // 信任以后新增钩子：需要重新确认。
    let hook = root.join(".git/hooks/pre-commit");
    std::fs::write(&hook, "#!/bin/sh\nexit 1\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    git.status(&root, &cancel).unwrap();
    assert!(
        git.untrusted(&root)
            .is_some_and(|r| r.items.contains(&"hooks/pre-commit".to_owned()))
    );

    // 信任所有仓库时不再要求确认；关闭后恢复。
    git.trust_all(true);
    assert!(git.untrusted(&root).is_none() && git.known_untrusted(&root).is_none());
    git.trust_all(false);
    assert!(git.known_untrusted(&root).is_some());

    let _ = remove_repo(&dir);
}

/// 只读命令不验证签名（`gpg.program`），逐行追溯不使用 textconv：这两项配置都会运行
/// 仓库配置中的命令。
#[test]
fn reading_runs_no_signature_or_textconv_program() {
    let shell = Shell::with_vars(std::env::vars_os().collect());
    let Some(git) = git_with_shell(shell) else {
        return;
    };
    let dir = crate::test_util::scratch("trust-read");
    let root = winc_config::files::canonicalize(&dir).unwrap();
    let sh = |args: &[&str], stdin: &str| {
        use std::io::Write;
        let mut command = fixture_command(&root);
        command
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        let mut child = command.spawn().unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(stdin.as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success(), "git {args:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    init_repo(&root);
    set_identity(&root, "t", "t@t");
    std::fs::write(root.join(".gitattributes"), "*.t diff=x\n").unwrap();
    std::fs::write(root.join("a.t"), "hi\n").unwrap();
    sh(&["add", "."], "");
    sh(&["commit", "-q", "-m", "a"], "");
    // 带签名头的提交：签名无效，但验证时仍会运行 `gpg.program`。
    let tree = sh(&["rev-parse", "HEAD^{tree}"], "");
    let signed = format!(
        "tree {tree}\nauthor t <t@t> 1700000000 +0000\ncommitter t <t@t> 1700000000 +0000\n\
         gpgsig -----BEGIN PGP SIGNATURE-----\n \n abc\n -----END PGP SIGNATURE-----\n\nsigned\n"
    );
    let oid = sh(&["hash-object", "-t", "commit", "-w", "--stdin"], &signed);
    let marker = root.join("ran");
    // `gpg.program` 不经由 shell 启动，直接执行该脚本；textconv 经由 shell 启动。
    let script = root.join("run.sh");
    let body = format!("#!/bin/sh\ntouch '{}'\ncat\n", marker.display());
    winc_backend::testing::write_script(&script, &body);
    let script = script.to_str().unwrap();
    sh(&["config", "log.showSignature", "true"], "");
    sh(&["config", "gpg.program", script], "");
    sh(&["config", "diff.x.textconv", script], "");

    let cancel = Cancel::default();
    assert_eq!(git.commit_message(&root, &oid, &cancel).unwrap(), "signed");
    git.blame(&root, &root.join("a.t"), b"changed\nhi\n".to_vec(), &cancel)
        .unwrap();
    assert!(!marker.exists(), "读的命令运行了配置中的命令");

    let _ = remove_repo(&dir);
}

/// 以 `-` 开头的远程名在推送时会被当作选项（`--receive-pack=…` 会运行命令），因此跳过
/// 该远程。
#[test]
fn push_skips_remotes_that_look_like_options() {
    let shell = Shell::with_vars(std::env::vars_os().collect());
    let Some(git) = git_with_shell(shell) else {
        return;
    };
    let dir = crate::test_util::scratch("push-remote");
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
    set_identity(&root, "t", "t@t");
    sh(&["commit", "-q", "--allow-empty", "-m", "a"]);
    let marker = root.join("ran");
    let remote = format!("--receive-pack=touch '{}';", marker.display());
    sh(&["config", &format!("remote.{remote}.url"), "."]);

    assert!(git.untrusted(&root).is_none());
    assert!(git.push(&root, false).is_err());
    assert!(!marker.exists(), "远程的名字被当成了选项");

    let _ = remove_repo(&dir);
}

/// 回归：环境中残留的仓库变量不改变命令作用的仓库。
///
/// `git commit` 启动编辑器时传入指向临时暂存区的 `GIT_INDEX_FILE`，提交结束后该文件即被删除。
/// 从该环境启动的进程如果把这些变量原样传给 `git`，`git` 读到的是空的暂存区：所有已提交的文件
/// 既显示为删除，又显示为未跟踪。
#[test]
fn inherited_repository_variables_do_not_redirect_git() {
    let dir = crate::test_util::scratch("git-inherited-env");
    let mut vars: Vec<(OsString, OsString)> = std::env::vars_os().collect();
    vars.extend([
        ("GIT_INDEX_FILE".into(), dir.join(".git/index.lock").into()),
        ("GIT_DIR".into(), dir.join("elsewhere").into()),
        ("GIT_WORK_TREE".into(), dir.join("elsewhere").into()),
        ("GIT_CONFIG_COUNT".into(), "1".into()),
        ("GIT_CONFIG_KEY_0".into(), "commit.gpgsign".into()),
        ("GIT_CONFIG_VALUE_0".into(), "false".into()),
    ]);
    let Some(git) = git_with_shell(Shell::with_vars(vars)) else {
        return;
    };
    std::fs::create_dir_all(dir.join("src")).unwrap();
    let sh = |args: &[&str]| {
        let ok = Command::new("git")
            .arg("-C")
            .arg(&dir)
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .output()
            .is_ok_and(|o| o.status.success());
        assert!(ok, "git {args:?}");
    };
    init_repo(&dir);
    std::fs::write(dir.join("src/main.rs"), "fn main() {}\n").unwrap();
    std::fs::write(dir.join("README.md"), "# x\n").unwrap();
    sh(&["add", "."]);
    sh(&["commit", "-q", "-m", "first"]);

    let status = git.status(&dir, &Cancel::default()).unwrap();
    assert_eq!(status.entries, []);
    assert_eq!(status.head, Some(Head::Branch("main".into())));
    let _ = remove_repo(&dir);
}

/// 回归：`WSLENV` 列出而未设置的变量进入发行版后取空字符串；启动前去掉这些变量，普通查询
/// 仍使用仓库自己的暂存区。
#[test]
fn unset_wsl_variables_do_not_select_an_empty_index() {
    let Some(git) = real_git() else {
        return;
    };
    let dir = crate::test_util::scratch("git-wsl-index");
    let cancel = Cancel::default();
    let sh = |args: &[&str]| {
        let mut command = git.command(&dir);
        command.args(args);
        git.run(&mut command, STATUS_TIMEOUT, &cancel).unwrap()
    };
    init_repo(&dir);
    std::fs::write(dir.join("a.rs"), "one\n").unwrap();
    sh(&["add", "."]);
    sh(&["commit", "-q", "-m", "first"]);

    // 模拟 `wsl.exe`：启动前去掉未设置的变量，`WSLENV` 中剩下的变量若未设置，在发行版内
    // 取空字符串。
    let mut command = git.command(&dir);
    command.env("WSLENV", crate::wsl::GIT_ENV);
    crate::wsl::drop_unset(&mut command);
    let list = (command.get_envs())
        .find(|(key, _)| *key == "WSLENV")
        .and_then(|(_, value)| value)
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_default();
    assert!(
        !list.split(':').any(|name| name == "GIT_INDEX_FILE"),
        "{list}"
    );
    for name in list.split(':').filter(|name| !name.is_empty()) {
        let set = command
            .get_envs()
            .any(|(key, value)| key == name && value.is_some());
        if !set {
            command.env(name, "");
        }
    }
    command.env_remove("WSLENV");
    command.args(["status", "--porcelain=v2", "-z"]);
    let stdout = git.run(&mut command, STATUS_TIMEOUT, &cancel).unwrap();
    assert!(parse_status(&stdout, &dir).unwrap().entries.is_empty());
    let _ = remove_repo(&dir);
}

#[test]
fn staging_records_edits_and_deletions_literally() {
    let Some(git) = real_git() else {
        return;
    };
    let dir = crate::test_util::scratch("git-stage");
    let sh = |args: &[&str]| {
        let ok = Command::new("git")
            .arg("-C")
            .arg(&dir)
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .output()
            .is_ok_and(|o| o.status.success());
        assert!(ok, "git {args:?}");
    };
    init_repo(&dir);
    for name in ["app/[slug]/page.tsx", "app/s/page.tsx", "gone.txt"] {
        std::fs::create_dir_all(dir.join(name).parent().unwrap()).unwrap();
        std::fs::write(dir.join(name), "a\n").unwrap();
    }
    sh(&["add", "."]);
    sh(&["commit", "-q", "-m", "first"]);
    std::fs::write(dir.join("app/[slug]/page.tsx"), "b\n").unwrap();
    std::fs::write(dir.join("app/s/page.tsx"), "b\n").unwrap();
    std::fs::remove_file(dir.join("gone.txt")).unwrap();

    let paths = [
        dir.join("app").join("[slug]").join("page.tsx"),
        dir.join("gone.txt"),
    ];
    git.stage(&dir, &paths).unwrap();
    let status = git.status(&dir, &Cancel::default()).unwrap();
    let staged = |name: &str| {
        let entry = status.entries.iter().find(|e| e.path == dir.join(name));
        entry.and_then(|e| e.staged)
    };
    assert_eq!(staged("app/[slug]/page.tsx"), Some(Change::Modified));
    assert_eq!(staged("gone.txt"), Some(Change::Deleted));
    // `[slug]` 不作为通配符：按通配符规则会匹配的 `app/s/page.tsx` 不加入暂存区。
    assert_eq!(staged("app/s/page.tsx"), None);
    let _ = remove_repo(&dir);
}

/// 回归：非 UTF-8 的文件名经有损转换后交给 `git`，会指向另一个（通常不存在的）文件。
#[cfg(unix)]
#[test]
fn paths_given_to_git_keep_their_bytes() {
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    let root = Path::new("/repo");
    let name = std::ffi::OsStr::from_bytes(b"caf\xe9.txt");
    let path = root.join("dir").join(name);
    assert_eq!(
        slash_path(root, &path).unwrap().into_vec(),
        b"dir/caf\xe9.txt"
    );
    let arg = joined_arg(&[OsStr::new("HEAD:"), &slash_path(root, &path).unwrap()]);
    assert_eq!(arg.into_vec(), b"HEAD:dir/caf\xe9.txt");
    assert!(slash_path(root, Path::new("/elsewhere/a")).is_err());
}

#[test]
fn undoing_a_commit_keeps_its_changes_staged() {
    let Some(git) = real_git() else {
        return;
    };
    let dir = crate::test_util::scratch("git-undo-commit");
    let root = winc_config::files::canonicalize(&dir).unwrap();
    let sh = |args: &[&str]| {
        let out = Command::new("git").arg("-C").arg(&root).args(args).output();
        String::from_utf8(out.unwrap().stdout).unwrap()
    };
    init_repo(&root);
    let a = root.join("a.rs");
    std::fs::write(&a, "one\n").unwrap();
    let only = std::slice::from_ref(&a);
    git.stage(&root, only).unwrap();
    git.commit(&root, "first", false).unwrap();
    let first = git.last_commit(&root).unwrap();
    std::fs::write(&a, "two\n").unwrap();
    git.stage(&root, only).unwrap();
    git.commit(&root, "second\n\n正文", false).unwrap();
    let second = git.last_commit(&root).unwrap();
    assert_eq!(second.subject, "second");
    assert_eq!(second.message, "second\n\n正文");
    assert_eq!(second.local.len(), "2026-10-26 14:32".len());
    assert!(second.time > 0 && second.oid != first.oid);

    // 分支已经不指向该提交：不撤销。
    assert!(git.undo_commit(&root, &first.oid).is_err());
    assert_eq!(git.last_commit(&root).unwrap().oid, second.oid);

    // 退回上一个提交，改动留在暂存区，工作区的内容不变。
    git.undo_commit(&root, &second.oid).unwrap();
    assert_eq!(git.last_commit(&root).unwrap().oid, first.oid);
    assert_eq!(sh(&["diff", "--cached", "--name-only"]), "a.rs\n");
    assert_eq!(std::fs::read_to_string(&a).unwrap(), "two\n");

    // 第一个提交：分支回到还没有提交的状态，文件仍在暂存区。
    git.undo_commit(&root, &first.oid).unwrap();
    assert_eq!(git.last_commit(&root), None);
    assert_eq!(sh(&["diff", "--cached", "--name-only"]), "a.rs\n");
    let _ = remove_repo(&dir);
}

/// 启动要求 HTTP 基本认证的本地服务：总是返回 401，并把收到的 `Authorization` 写入通道。
#[cfg(unix)]
fn auth_server() -> (u16, std::sync::mpsc::Receiver<String>) {
    use std::io::{Read as _, Write as _};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (sender, received) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let mut request = Vec::new();
            let mut byte = [0];
            while !request.ends_with(b"\r\n\r\n") && stream.read_exact(&mut byte).is_ok() {
                request.push(byte[0]);
            }
            let request = String::from_utf8_lossy(&request).into_owned();
            let auth = request.lines().find(|l| l.starts_with("Authorization:"));
            if let Some(auth) = auth {
                let _ = sender.send(auth.to_owned());
            }
            let _ = stream.write_all(
                b"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"t\"\r\n\
                  Content-Length: 0\r\nConnection: close\r\n\r\n",
            );
        }
    });
    (port, received)
}

/// `operate` 的命令参数：禁用凭据助手和代理，测试不读写本机钥匙串。
#[cfg(unix)]
const ISOLATED_REMOTE: [&str; 4] = ["-c", "credential.helper=", "-c", "http.proxy="];

#[cfg(unix)]
#[test]
fn operations_ask_through_the_askpass_program_and_keep_their_output() {
    let shell = Shell::with_vars(std::env::vars_os().collect());
    let Some(git) = git_with_shell(shell) else {
        return;
    };
    let dir = crate::test_util::scratch("askpass");
    let root = winc_config::files::canonicalize(&dir).unwrap();
    let asked = root.join("asked");
    let program = root.join("askpass.sh");
    let body = format!(
        "#!/bin/sh\necho \"$WINC_GIT_ASKPASS|$1\" >> '{}'\n\
         case \"$1\" in Username*) echo me;; *) echo s3cret;; esac\n",
        asked.display()
    );
    winc_backend::testing::write_script(&program, &body);
    assert!(
        Command::new("git")
            .args(["init", "-q"])
            .arg(&root)
            .status()
            .unwrap()
            .success()
    );
    let (port, received) = auth_server();
    let url = format!("http://127.0.0.1:{port}/repo.git");
    let mut args = ISOLATED_REMOTE.to_vec();
    args.extend(["ls-remote", url.as_str()]);

    // 没有 askpass 程序时直接失败，不向服务发送凭据。
    assert!(git.operate(&root, &args).is_err());
    assert!(received.try_recv().is_err());
    assert!(!asked.exists());

    let git = git.with_askpass(Some(Askpass {
        program,
        endpoint: "the-endpoint".into(),
        credential_helper: false,
    }));
    assert!(git.operate(&root, &args).is_err());
    let auth = received
        .recv_timeout(std::time::Duration::from_secs(10))
        .unwrap();
    // `me:s3cret` 的 Base64。
    assert!(auth.contains("Basic bWU6czNjcmV0"), "{auth}");
    let asked = std::fs::read_to_string(asked).unwrap();
    assert!(asked.starts_with("the-endpoint|Username for"), "{asked}");
    assert!(asked.contains("the-endpoint|Password for"), "{asked}");

    let output = output_text();
    assert!(output.contains(&format!(
        "$ git -c credential.helper= -c http.proxy= ls-remote {url}"
    )));
    let status = winc_i18n::t!("git-output-exit-code", code = "128");
    assert!(output.contains(&status), "{output}");
    assert!(!output.contains("s3cret"), "{output}");
    let _ = remove_repo(&dir);
}

/// 远端主机上的仓库：`git` 在远端运行，输出中的路径换回该连接上的虚拟路径。
#[cfg(unix)]
#[test]
fn a_repository_on_a_remote_host_is_read_through_its_connection() {
    use std::os::unix::ffi::OsStrExt;

    let Some(git) = git_with_shell(Shell::with_vars(std::env::vars_os().collect())) else {
        return;
    };
    let root = crate::test_util::scratch("git-remote");
    let sh = |args: &[&str]| {
        let out = Command::new("git")
            .arg("-C")
            .arg(&root)
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}");
    };
    init_repo(&root);
    std::fs::create_dir(root.join("src")).unwrap();
    std::fs::write(root.join("src/a.txt"), "one\n").unwrap();
    sh(&["add", "."]);
    sh(&["commit", "-q", "-m", "first"]);
    std::fs::write(root.join("src/a.txt"), "two\n").unwrap();
    std::fs::write(root.join("new file.txt"), "x").unwrap();

    let target = crate::test_util::loopback("git-remote");
    let far = winc_backend::virtual_path(&target, root.as_os_str().as_bytes());
    let cancel = Cancel::default();
    assert_eq!(find_root(&far.join("src")), Some(far.clone()));

    // 状态中的路径是该连接上的虚拟路径，可以直接用于打开文件。
    let status = git.status(&far, &cancel).unwrap();
    let paths: Vec<_> = status.entries.iter().map(|e| e.path.clone()).collect();
    assert_eq!(paths, [far.join("src/a.txt"), far.join("new file.txt")]);
    assert!(status.oid.is_some());
    assert_eq!(
        winc_backend::fs::read(&paths[0]).unwrap(),
        b"two\n",
        "工作区的内容经文件操作读取"
    );
    // `HEAD` 中的内容：路径换成相对于仓库的写法传给远端的 `git`。
    let committed = git.head_content(&far, &far.join("src/a.txt"), &cancel);
    assert_eq!(committed.unwrap().as_deref(), Some(b"one\n".as_slice()));
    assert_eq!(
        git.head_content(&far, &far.join("new file.txt"), &cancel),
        Ok(None)
    );
    let branches = git.branches(&far, &cancel).unwrap();
    assert!(branches.iter().any(|b| b.name == "main"), "{branches:?}");
    // 提交列表经连接随到随读；仓库根的向上查找不越过远端的根目录。
    let mut log = git.log_stream(&far, &LogQuery::default()).unwrap();
    let commits = log.next(10).unwrap();
    assert_eq!(commits.len(), 1, "{commits:?}");
    let outside = winc_backend::virtual_path(&target, b"/");
    assert_eq!(find_root(&outside), None);

    // 已取消的操作不发往远端；连接断开后报错，不会转而在本机运行。
    let stopped = Cancel::default();
    stopped.cancel();
    assert!(git.status(&far, &stopped).is_err());
    winc_backend::remote::disconnect(&target);
    assert!(git.status(&far, &cancel).is_err());
    remove_repo(&root).unwrap();
}

/// 依赖 MSYS2 运行时的 `git` 的命令把 `noglob` 放在 `MSYS` 选项的最后；其他 `git` 的命令不改
/// `MSYS`：它会传给 `git` 拉起的 `sh.exe`，改变变基时编辑器命令的引号解析。
#[test]
fn only_msys_git_commands_turn_off_argument_expansion() {
    let Some(mut git) = real_git() else {
        return;
    };
    let msys = |git: &Git| {
        let command = git.command(Path::new("."));
        let value = (command.get_envs())
            .find(|(name, _)| name.eq_ignore_ascii_case("MSYS"))
            .and_then(|(_, value)| value);
        value.map(|value| value.to_string_lossy().into_owned())
    };
    git.msys = true;
    assert!(msys(&git).is_some_and(|value| value.ends_with("noglob")));
    git.msys = false;
    let inherited = std::env::var_os("MSYS").map(|value| value.to_string_lossy().into_owned());
    assert_eq!(msys(&git), inherited);
}
