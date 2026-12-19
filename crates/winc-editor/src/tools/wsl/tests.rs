//! `wsl` 的测试：识别发行版中的路径、两种路径写法之间的换算、进入发行版的命令，以及保存时保持
//! 文件权限的脚本。

use super::*;

// `stat -c` 是 Linux 上 `stat` 的写法，与发行版内运行脚本的环境相同。
#[cfg(target_os = "linux")]
#[test]
fn the_identity_script_copies_the_mode_and_refuses_hard_links() {
    use std::os::unix::fs::PermissionsExt;

    let dir = crate::test_util::scratch("wsl-keep-identity");
    let target = dir.join("run.sh");
    let temp = dir.join("run.sh.tmp");
    let run = || {
        Command::new("sh")
            .args(["-c", KEEP_IDENTITY, "sh"])
            .args([&target, &temp])
            .status()
            .unwrap()
            .success()
    };
    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    std::fs::write(&target, "a").unwrap();
    std::fs::write(&temp, "b").unwrap();
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o751)).unwrap();
    std::fs::set_permissions(&temp, std::fs::Permissions::from_mode(0o600)).unwrap();

    assert!(run());
    assert_eq!(mode(&temp), 0o751);

    // 有多个硬链接时改名替换会使其他名字指向旧内容，因此拒绝，权限也不改动。
    std::fs::hard_link(&target, dir.join("other")).unwrap();
    std::fs::set_permissions(&temp, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert!(!run());
    assert_eq!(mode(&temp), 0o600);
    let _ = std::fs::remove_dir_all(&dir);
}

/// 复制脚本保留可执行位和符号链接，按需建出上层目录，逐项报告完成的路径；失败时停在该项。
#[cfg(unix)]
#[test]
fn copying_inside_the_distribution_keeps_modes_and_links() {
    use std::os::unix::fs::PermissionsExt;
    let dir = crate::test_util::scratch("wsl-copy");
    let (from, to) = (dir.join("from"), dir.join("to"));
    std::fs::create_dir_all(from.join("node_modules/.bin")).unwrap();
    std::fs::create_dir_all(&to).unwrap();
    let tool = from.join("node_modules/.bin/tool");
    std::fs::write(&tool, "#!/bin/sh\n").unwrap();
    std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::os::unix::fs::symlink(".bin/tool", from.join("node_modules/link")).unwrap();
    std::fs::create_dir_all(from.join("config")).unwrap();
    std::fs::write(from.join("config/.env"), "A=1").unwrap();
    let run = |entries: &[&str]| {
        Command::new("sh")
            .args(["-c", COPY_ENTRIES, "sh"])
            .args([&from, &to])
            .args(entries)
            .output()
            .unwrap()
    };

    let output = run(&["node_modules", "config/.env"]);
    assert!(output.status.success());
    assert_eq!(output.stdout, b"node_modules\0config/.env\0");
    let copied = to.join("node_modules/.bin/tool");
    let mode = std::fs::metadata(&copied).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o755);
    let link = std::fs::read_link(to.join("node_modules/link")).unwrap();
    assert_eq!(link, Path::new(".bin/tool"));
    assert_eq!(std::fs::read(to.join("config/.env")).unwrap(), b"A=1");

    let output = run(&["config/.env", "missing", "config"]);
    assert!(!output.status.success());
    assert_eq!(output.stdout, b"config/.env\0");
    let _ = std::fs::remove_dir_all(&dir);
}

/// 回归：`WSLENV` 只保留命令上设置了的变量，列出而未设置的变量（如普通命令的 `GIT_INDEX_FILE`）
/// 不传入发行版，否则在发行版内取空字符串；只从发行版传回的项保留，已有的顺序不变。
#[test]
fn only_variables_set_on_the_command_are_forwarded() {
    let forwarded = |command: &mut Command| {
        drop_unset(command);
        let list = command
            .get_envs()
            .find(|(name, _)| *name == "WSLENV")
            .and_then(|(_, value)| value)
            .unwrap();
        list.to_string_lossy().into_owned()
    };
    let mut command = Command::new("wsl.exe");
    command
        .env_clear()
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ASKPASS", "/a")
        .env("WSLENV", format!("{GIT_ENV}:{ASKPASS_ENV}"));
    command.env_remove("LC_ALL");
    assert_eq!(
        forwarded(&mut command),
        "GIT_TERMINAL_PROMPT:GIT_ASKPASS/pu:SSH_ASKPASS_PROMPT/w"
    );

    // 部分提交设置了临时暂存区：仍然传递。
    command.env("GIT_INDEX_FILE", "/tmp/my index");
    command.env("WSLENV", GIT_ENV);
    assert_eq!(
        forwarded(&mut command),
        "GIT_TERMINAL_PROMPT:GIT_INDEX_FILE"
    );

    // 没有 `WSLENV` 的命令不受影响。
    let mut command = Command::new("git");
    drop_unset(&mut command);
    assert!(command.get_envs().all(|(name, _)| name != "WSLENV"));
}

#[cfg(windows)]
#[test]
fn windows_converts_paths_inside_a_distribution() {
    let root = Path::new(r"\\wsl.localhost\Ubuntu\repo");
    assert_eq!(
        resolve(root, "/home/me/repo/.git"),
        PathBuf::from(r"\\wsl.localhost\Ubuntu\home\me\repo\.git")
    );
    assert_eq!(resolve(root, ".git"), root.join(".git"));
    let other = Path::new(r"\\wsl.localhost\Ubuntu\repo.worktrees\feat");
    assert_eq!(git_arg(root, other), "/repo.worktrees/feat");
    assert_eq!(
        from_terminal(root, PathBuf::from("/home/me/a.rs")),
        PathBuf::from(r"\\wsl.localhost\Ubuntu\home\me\a.rs")
    );
    assert_eq!(
        from_terminal(root, PathBuf::from("a.rs")),
        PathBuf::from("a.rs")
    );
    let local = Path::new(r"C:\repo");
    assert_eq!(
        from_terminal(local, PathBuf::from("/a")),
        PathBuf::from("/a")
    );
    assert!(same_system(root, other));
    assert!(same_system(root, Path::new(r"\\WSL$\ubuntu\srv")));
    assert!(!same_system(
        root,
        Path::new(r"\\wsl.localhost\Debian\repo")
    ));
    assert!(!same_system(root, local));
    assert!(same_system(local, Path::new(r"D:\work")));
    let temp = temp_dir(root);
    assert_eq!(temp, PathBuf::from(r"\\wsl.localhost\Ubuntu\tmp"));
    assert_eq!(
        locate_here(&temp).map(|place| place.path).as_deref(),
        Some("/tmp")
    );
}
