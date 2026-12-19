use std::fs;
use std::io;

#[cfg(unix)]
use winc_i18n::t;

use super::*;
use crate::test_util::scratch;

/// 下载目录时跳过特殊文件和无法复制的符号链接，其余内容照常复制；符号链接以复制目标内容的方式
/// 处理，与 Windows 上的下载相同。
#[cfg(unix)]
#[test]
fn downloading_skips_special_files_and_links_that_cannot_be_copied() {
    use std::os::unix::fs::symlink;
    use std::os::unix::net::UnixListener;

    // 套接字路径受 `sun_path` 长度限制（约 104 字节），不使用 `scratch` 的长路径。
    let dir = std::env::temp_dir().join(format!("winc-skip-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let root = dir.join("project");
    fs::create_dir_all(root.join("data")).unwrap();
    fs::write(root.join("main.rs"), "ok").unwrap();
    let _listener = UnixListener::bind(root.join("data/app.sock")).unwrap();
    symlink("../main.rs", root.join("data/link")).unwrap();
    symlink("missing", root.join("dangling")).unwrap();
    symlink("looped", root.join("looped")).unwrap();
    let links: Links = |from, to| winc_backend::fs::copy(from, to).map(drop);
    let mut skips = Skips::new(&root);

    download_item(
        &root,
        &dir.join("out"),
        links,
        &Copying::default(),
        &mut skips,
    )
    .unwrap();

    let mut skipped: Vec<_> = skips
        .list
        .iter()
        .map(|s| (s.name.as_str(), s.reason.as_str()))
        .collect();
    skipped.sort_unstable();
    assert_eq!(
        skipped,
        [
            (
                "project/dangling",
                t!("editor-download-skipped-link-missing")
            ),
            (
                "project/data/app.sock",
                t!("editor-download-skipped-special")
            ),
            ("project/looped", t!("editor-download-skipped-link-loop")),
        ]
    );
    assert_eq!(fs::read_to_string(dir.join("out/main.rs")).unwrap(), "ok");
    assert_eq!(fs::read_to_string(dir.join("out/data/link")).unwrap(), "ok");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_cancelled_copy_leaves_nothing_behind() {
    let dir = scratch("copying-cancel");
    fs::create_dir(dir.join("kit")).unwrap();
    fs::write(dir.join("kit/b.txt"), "abc").unwrap();
    let copying = Copying::default();
    copying.cancel();
    let links: Links = |from, to| winc_backend::fs::copy_symlink(from, to);

    let error = copy_item(&dir.join("kit"), &dir.join("kit2"), links, &copying).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Interrupted);
    assert!(!dir.join("kit2").exists());
    // 取消不影响源。
    assert!(dir.join("kit/b.txt").exists());
}
