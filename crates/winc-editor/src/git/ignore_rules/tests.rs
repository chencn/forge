//! 忽略规则的写入：保留原有内容与换行方式、不重复写入，以及附属工作树共用的 `info/exclude`。

use super::*;

#[test]
fn rules_are_appended_in_the_style_of_the_file() {
    let cases: [(&[u8], Option<&[u8]>); 6] = [
        (b"", Some(b"/a\n")),
        (b"/x\n", Some(b"/x\n/a\n")),
        (b"/x", Some(b"/x\n/a\n")),
        // 有 CRLF 时新行同样以 CRLF 结尾；无法按 UTF-8 解码的字节原样保留。
        (b"# \xff\r\n/x", Some(b"# \xff\r\n/x\r\n/a\r\n")),
        (b"/x\n/a\n", None),
        (b"/a\r\n/x\r\n", None),
    ];
    for (content, expected) in cases {
        let got = with_rule(content.to_vec(), b"/a");
        assert_eq!(got.as_deref(), expected, "{content:?}");
    }
}

/// 附属工作树的 `.git` 文件指向 `<仓库>/.git/worktrees/<名称>`，其中的 `commondir` 指回仓库的
/// `.git`：`info/exclude` 写入仓库共用的那一份，`.gitignore` 写入工作树自己的根目录。
#[test]
fn a_linked_worktree_shares_the_exclude_file() {
    let base = crate::test_util::scratch("ignore-worktree");
    let (primary, linked) = (base.join("primary"), base.join("linked"));
    let own = primary.join(".git/worktrees/linked");
    std::fs::create_dir_all(&own).unwrap();
    std::fs::write(own.join("commondir"), "../..\n").unwrap();
    std::fs::create_dir_all(&linked).unwrap();
    let gitdir = format!("gitdir: {}\n", own.display());
    std::fs::write(linked.join(".git"), gitdir).unwrap();

    for root in [&primary, &linked] {
        add_ignore_rule(root, IgnoreFile::Exclude, "/out/").unwrap();
    }
    let exclude = std::fs::read(primary.join(".git/info/exclude")).unwrap();
    assert_eq!(exclude, b"/out/\n");
    add_ignore_rule(&linked, IgnoreFile::Gitignore, "*.log").unwrap();
    assert_eq!(
        std::fs::read(linked.join(".gitignore")).unwrap(),
        b"*.log\n"
    );
    assert!(!primary.join(".gitignore").exists());

    // 不是仓库的目录没有 `info/exclude`。
    let plain = base.join("plain");
    std::fs::create_dir_all(&plain).unwrap();
    assert!(add_ignore_rule(&plain, IgnoreFile::Exclude, "/out/").is_err());
    let _ = std::fs::remove_dir_all(&base);
}
