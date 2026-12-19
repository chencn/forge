//! 虚拟路径的换算，以及 `Path` 操作在虚拟路径上的行为。

use super::*;

fn target() -> Target {
    Target::new("alice@devbox").unwrap()
}

fn remote(path: &Path) -> String {
    String::from_utf8(locate(path).unwrap().path).unwrap()
}

#[test]
fn remote_paths_survive_a_round_trip() {
    let paths: [&[u8]; 6] = [
        b"/",
        b"/home/alice/project/src/main.rs",
        "/srv/文档/报告 v2.md".as_bytes(),
        br"/tmp/back\slash",
        b"/tmp/100%/a:b*c?",
        b"/tmp/.hidden/..data",
    ];
    for path in paths {
        let located = locate(&virtual_path(&target(), path)).unwrap();
        assert_eq!(located.target, target());
        assert_eq!(located.path, path, "{}", String::from_utf8_lossy(path));
    }
    // 带端口和 IPv6 地址的连接目标。
    for text in [
        "alice@devbox:22022",
        "root@[2001:db8::1]:22022",
        "[fe80::1%eth0]",
    ] {
        let target = Target::new(text).unwrap();
        let located = locate(&virtual_path(&target, b"/srv/app")).unwrap();
        assert_eq!((located.target, &*located.path), (target, &b"/srv/app"[..]));
    }
    // 空段和 `.` 忽略，相对路径按相对于根目录处理。
    assert_eq!(remote(&virtual_path(&target(), b"//a/./b/")), "/a/b");
    assert_eq!(remote(&virtual_path(&target(), b"a/b")), "/a/b");
}

#[test]
fn parent_components_stop_at_the_remote_root() {
    let root = virtual_path(&target(), b"/");
    assert_eq!(remote(&root.join("a").join("..").join("b")), "/b");
    assert_eq!(remote(&root.join("..").join("..").join("etc")), "/etc");
    assert_eq!(remote(&root.join("a").join(".").join("b")), "/a/b");
    assert_eq!(locate(&root.join("..")).unwrap().target, target());
}

#[test]
fn posix_paths_resolve_on_the_same_host() {
    let dir = virtual_path(&target(), b"/home/alice/work");
    let resolved = |path| remote(&resolve(&dir, path).unwrap());
    assert_eq!(resolved("./project"), "/home/alice/work/project");
    assert_eq!(resolved("../shared//lib/."), "/home/alice/shared/lib");
    assert_eq!(resolved("/srv/data"), "/srv/data");
    assert_eq!(resolved("../../../.."), "/");
    assert_eq!(
        locate(&resolve(&dir, "x").unwrap()).unwrap().target,
        target()
    );
    assert_eq!(resolve(Path::new("/home/alice"), "x"), None);
}

/// 虚拟路径误传给本机文件系统时立即失败：虚拟根在本机不存在，也无法创建（以 root 运行时
/// 同样如此），不产生网络访问。
#[test]
fn virtual_paths_fail_at_once_on_the_local_file_system() {
    let file = virtual_path(&target(), b"/etc/hosts");
    assert!(std::fs::metadata(&file).is_err());
    assert!(std::fs::read(&file).is_err());
    assert!(std::fs::read_dir(file.parent().unwrap()).is_err());
    assert!(std::fs::write(&file, b"x").is_err());
    assert!(std::fs::create_dir_all(file.parent().unwrap()).is_err());
    assert!(std::fs::create_dir(virtual_path(&target(), b"/")).is_err());
}
