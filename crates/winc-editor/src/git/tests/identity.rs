//! 远端仓库提交者身份的借用：缺少的姓名或邮箱取本机的 Git 配置，已有的不动。

use super::fixtures::append_config;
use super::*;

/// 借用的结果：本机的姓名和邮箱各写入作者和提交者两个变量。
fn borrowed(name: bool, email: bool) -> Vec<(&'static str, String)> {
    let mut env = Vec::new();
    if name {
        env.extend(
            ["GIT_AUTHOR_NAME", "GIT_COMMITTER_NAME"].map(|var| (var, "Local Me".to_owned())),
        );
    }
    if email {
        env.extend(
            ["GIT_AUTHOR_EMAIL", "GIT_COMMITTER_EMAIL"].map(|var| (var, "me@local".to_owned())),
        );
    }
    env
}

/// 远端的仓库和主机都没有的项取本机的；仓库或主机变量已有的项不借用；设置关闭时不借用。借来的
/// 身份随提交写入。
#[test]
fn a_remote_commit_borrows_only_the_missing_identity() {
    use std::os::unix::ffi::OsStrExt;

    let dir = crate::test_util::scratch("git-identity");
    let local = dir.join("local-config");
    std::fs::write(&local, "[user]\n\tname = Local Me\n\temail = me@local\n").unwrap();
    // 本机的配置只有这一个文件；回环连接的对端在本进程内，它的全局配置用主机变量改成没有。
    let mut vars: Vec<_> = std::env::vars_os()
        .filter(|(key, _)| key != "GIT_CONFIG_GLOBAL" && key != "GIT_CONFIG_NOSYSTEM")
        .collect();
    vars.push(("GIT_CONFIG_NOSYSTEM".into(), "1".into()));
    vars.push(("GIT_CONFIG_GLOBAL".into(), local.into_os_string()));
    let Some(git) = git_with_shell(Shell::with_vars(vars)) else {
        return;
    };
    let root = crate::test_util::scratch("git-identity-repo");
    init_repo(&root);
    let target = crate::test_util::loopback("git-identity");
    let far = winc_backend::virtual_path(&target, root.as_os_str().as_bytes());
    let none = dir.join("none").into_os_string().into_string().unwrap();
    let host = |extra: &[(&str, &str)]| {
        let mut env = vec![
            ("GIT_CONFIG_NOSYSTEM".to_owned(), "1".to_owned()),
            ("GIT_CONFIG_GLOBAL".to_owned(), none.clone()),
        ];
        env.extend(extra.iter().map(|&(k, v)| (k.to_owned(), v.to_owned())));
        winc_backend::remote::set_envs([(target.clone(), env)]);
    };

    host(&[]);
    assert_eq!(git.borrowed_identity(&far), [], "设置关闭");
    git.borrow_identity(true);
    assert_eq!(git.borrowed_identity(&far), borrowed(true, true));
    // 借来的身份写进提交。
    std::fs::write(root.join("a.txt"), "x").unwrap();
    git.stage(&far, &[far.join("a.txt")]).unwrap();
    git.commit(&far, "first", false).unwrap();
    let author = Command::new("git")
        .arg("-C")
        .arg(&root)
        .args(["log", "-1", "--format=%an <%ae> %cn <%ce>"])
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&author.stdout).trim(),
        "Local Me <me@local> Local Me <me@local>"
    );
    // 主机上为用户设置的变量也算设置了。
    host(&[("GIT_AUTHOR_NAME", "Host")]);
    assert_eq!(git.borrowed_identity(&far), borrowed(false, true));
    host(&[]);
    append_config(&root, "[user]\n\tname = Repo\n");
    assert_eq!(git.borrowed_identity(&far), borrowed(false, true));
    append_config(&root, "[user]\n\temail = repo@host\n");
    assert_eq!(git.borrowed_identity(&far), []);

    remove_repo(&root).unwrap();
}
