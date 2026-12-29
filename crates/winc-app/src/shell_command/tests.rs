//! `shell_command` 的测试：链接的位置、安装和卸载的边界情况、授权脚本的转义。

use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;

/// 新建测试目录，返回目录和其中的链接位置。
fn sandbox() -> (std::path::PathBuf, Placement) {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let serial = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("forge-shell-{}-{serial}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let target = dir.join("Forge.app/Contents/MacOS/forge");
    std::fs::create_dir_all(target.parent().unwrap()).unwrap();
    std::fs::write(&target, "").unwrap();
    let placement = Placement {
        link: dir.join("bin/forge"),
        target,
    };
    (dir, placement)
}

#[test]
fn another_program_at_the_link_is_left_alone() {
    let (dir, placement) = sandbox();
    std::fs::create_dir_all(placement.link.parent().unwrap()).unwrap();

    // 普通文件。
    std::fs::write(&placement.link, "other").unwrap();
    assert_eq!(install(&placement), Outcome::Occupied);
    assert_eq!(uninstall(&placement), Outcome::Occupied);
    assert_eq!(std::fs::read_to_string(&placement.link).unwrap(), "other");
    std::fs::remove_file(&placement.link).unwrap();

    // 指向其他存在的程序的链接。
    let other = dir.join("other-tool");
    std::fs::write(&other, "").unwrap();
    std::os::unix::fs::symlink(&other, &placement.link).unwrap();
    assert_eq!(install(&placement), Outcome::Occupied);
    assert_eq!(uninstall(&placement), Outcome::Occupied);
    assert_eq!(std::fs::read_link(&placement.link).unwrap(), other);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_authorized_script_quotes_paths() {
    let placement = Placement {
        link: "/usr/local/bin/forge".into(),
        target: "/Applications/Bob's \"Apps\"/Forge.app/Contents/MacOS/forge".into(),
    };
    let command = authorized_command(&placement, true);
    assert_eq!(
        command,
        "/bin/mkdir -p /usr/local/bin && /bin/ln -sfn \
         '/Applications/Bob'\\''s \"Apps\"/Forge.app/Contents/MacOS/forge' /usr/local/bin/forge"
    );
    assert_eq!(
        authorized_command(&placement, false),
        "/bin/rm -f /usr/local/bin/forge"
    );
    // AppleScript 字符串内的反斜杠和双引号要转义。
    assert_eq!(
        authorized_script(r#"a "b" \c"#, None),
        r#"do shell script "a \"b\" \\c" with administrator privileges"#
    );
    // 对话框中的说明同样转义。
    assert_eq!(
        authorized_script("cmd", Some(r#"save "hosts""#)),
        r#"do shell script "cmd" with prompt "save \"hosts\"" with administrator privileges"#
    );
}

/// 相对路径的链接属于其他程序，目标是否存在都不改动；判断与当前工作目录无关。
#[test]
fn relative_links_belong_to_other_programs() {
    let (dir, placement) = sandbox();
    let bin = placement.link.parent().unwrap();
    std::fs::create_dir_all(bin).unwrap();
    std::os::unix::fs::symlink("../Cellar/other/1.0/bin/forge", &placement.link).unwrap();
    assert_eq!(install(&placement), Outcome::Occupied);
    assert_eq!(uninstall(&placement), Outcome::Occupied);
    assert!(std::fs::symlink_metadata(&placement.link).is_ok());
    std::fs::remove_dir_all(&dir).unwrap();
}

/// 命名管道不会被打开：没有写入端时打开会一直阻塞。
#[test]
fn a_named_pipe_is_not_opened() {
    let (dir, _) = sandbox();
    let pipe = dir.join("pipe");
    let made = std::process::Command::new("mkfifo").arg(&pipe).status();
    if made.is_ok_and(|status| status.success()) {
        assert_eq!(unreadable(&pipe), None);
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// 经管道读取 `-` 会转到后台，提前报告并移除不可读的目标；从终端读取 `-` 与 `--wait` 留在前台。
#[test]
fn piped_stdin_reports_unreadable_targets_while_foreground_modes_defer() {
    let (dir, _) = sandbox();
    let missing_dir = format!("{}/", dir.join("missing").display());
    let good = dir.join("good.txt");
    std::fs::write(&good, "").unwrap();
    let parse_args = |extra: &[&str]| {
        let mut raw: Vec<std::ffi::OsString> = extra.iter().map(Into::into).collect();
        raw.push(missing_dir.as_str().into());
        raw.push(good.as_os_str().to_owned());
        crate::cli::parse(raw).unwrap()
    };

    // 管道输入：提前报告并移除不可读目标，保留可读目标。
    let mut piped = parse_args(&["-"]);
    assert!(report_unreadable_with(&mut piped, false));
    assert_eq!(piped.targets.len(), 1);
    assert_eq!(piped.targets[0].path, good);

    // 终端交互读取 `-` 和 `--wait`：留在前台，交由后续流程报告。
    let mut tty_stdin = parse_args(&["-"]);
    assert!(!report_unreadable_with(&mut tty_stdin, true));
    assert_eq!(tty_stdin.targets.len(), 2);

    let mut waiting = parse_args(&["-w", "-"]);
    assert!(!report_unreadable_with(&mut waiting, false));
    assert_eq!(waiting.targets.len(), 2);

    let _ = std::fs::remove_dir_all(&dir);
}
