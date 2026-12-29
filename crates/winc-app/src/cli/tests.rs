//! 命令行参数的测试：选项、`--` 之后的参数、`文件:行[:列]` 的拆分与用法。

use super::*;

fn args(list: &[&str]) -> Result<Args, String> {
    parse(list.iter().map(OsString::from))
}

/// 打开 `path` 的目标；`line`、`col` 从 0 起。
fn at(path: &str, line: Option<usize>, col: Option<usize>) -> Target {
    Target {
        path: PathBuf::from(path),
        pos: position(line, col),
    }
}

/// 由从 0 起的行号、列号得到位置。
fn position(line: Option<usize>, col: Option<usize>) -> Option<TargetPos> {
    line.map(|line| TargetPos::point(line as i64 + 1, col.map(|col| col + 1)))
}

/// 选中第 `line` 至 `end` 行（从 1 起）的位置。
fn lines(line: i64, end: usize) -> Option<TargetPos> {
    Some(TargetPos {
        line,
        col: None,
        end: Some((end, None)),
    })
}

#[test]
fn existing_files_with_colons_open_as_they_are() {
    let dir = std::env::temp_dir().join(format!("winc-cli-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let odd = dir.join("note:12");
    std::fs::write(&odd, "").unwrap();
    let parsed = parse([odd.clone().into_os_string()]).unwrap();
    assert_eq!(parsed.targets[0].path, odd);
    assert_eq!(parsed.targets[0].pos, None);
    let _ = std::fs::remove_dir_all(&dir);
}

/// `-m`、`--merge` 之后的四个参数依次是当前、对方、共同祖先和结果（不拆出行号，不当作选项）；
/// 结果文件同时作为目标打开。不足四个文件时说明原因，不能与 `ssh://` 参数一起使用。
#[test]
fn merges_take_four_files_and_open_the_result() {
    let parsed = args(&["-w", "-m", "l.rs", "-r.rs", "b.rs", "out.rs:3"]).unwrap();
    let merge = Merge {
        ours: PathBuf::from("l.rs"),
        theirs: PathBuf::from("-r.rs"),
        base: PathBuf::from("b.rs"),
        result: PathBuf::from("out.rs:3"),
    };
    assert_eq!(parsed.merges, [merge]);
    assert_eq!(parsed.targets, [at("out.rs:3", None, None)]);
    for list in [&["-m", "a", "b", "c"][..], &["--merge"]] {
        assert!(args(list).unwrap_err().contains("--merge"), "{list:?}");
    }
    let mixed = args(&["ssh://host/srv/a.rs", "-m", "a", "b", "c", "d"]).unwrap_err();
    assert!(mixed.contains("ssh://"), "{mixed}");
}

#[test]
fn wsl_resolves_absolute_paths_inside_the_distribution() {
    let parsed =
        parse(["--wsl", "Ubuntu", "/home/me/a.rs:3:2", "b.rs"].map(OsString::from)).unwrap();
    let place = winc_editor::wsl::locate(&parsed.targets[0].path).unwrap();
    assert_eq!(
        (place.distro.as_str(), place.path.as_str()),
        ("Ubuntu", "/home/me/a.rs")
    );
    assert_eq!(parsed.targets[0].pos, position(Some(2), Some(1)));
    assert_eq!(parsed.targets[1].path, PathBuf::from("b.rs"));
}

/// `forge://file/<绝对路径>[:行[:列]]` 链接：百分号编码解码，忽略查询和片段，Windows 盘符路径去掉
/// 开头的斜杠；没有盘符的 Windows 路径、编码不完整的链接报错，不当作文件名。
#[test]
fn forge_links_open_files_at_a_line() {
    // 绝对路径：Windows 上带盘符，链接写作 `forge://file/C:/…`。
    let (url, dir) = if cfg!(windows) {
        ("forge://file/C:/no/such", "C:/no/such")
    } else {
        ("forge://file/no/such", "/no/such")
    };
    assert_eq!(
        link(&format!("{url}/a%20b.rs:12:3?windowId=1#x")),
        Some(at(&format!("{dir}/a b.rs"), Some(11), Some(2)))
    );
    // 路径末尾没有位置时，片段可以是行号锚点。
    let anchored = link(&format!("{url}/a.rs#L10-L20")).unwrap();
    assert_eq!(anchored.pos, lines(10, 20));
    let upper = url.replacen("forge", "FORGE", 1);
    assert_eq!(
        link(&format!("{upper}/dir")),
        Some(at(&format!("{dir}/dir"), None, None))
    );
    if cfg!(windows) {
        assert_eq!(link("forge://file/no/drive"), None);
    }
    for bad in [
        "forge://file".to_owned(),
        "forge://open/no/such/a.rs".to_owned(),
        format!("{url}/%e4"),
        format!("{url}/%zz"),
        "vscode://file/no/such/a.rs".to_owned(),
        // 不接管其他程序的链接前缀。
        "other://file/C:/no/such/a.rs".to_owned(),
        // 网络路径和设备路径：链接可以来自网页，不能让本机去连接别的主机。
        "forge://file//host/share/a.rs".to_owned(),
        "forge://file/%5C%5Chost%5Cshare%5Ca.rs".to_owned(),
        "forge://file/%2F%2Fhost/share/a.rs".to_owned(),
        // 虚拟路径指定连接的主机，消去 `..` 之后才成为虚拟路径的同样不接受。
        #[cfg(unix)]
        "forge://file/dev/null/winc-remote:me@host/x".to_owned(),
        #[cfg(unix)]
        "forge://file/x/../dev/null/winc-remote:me@host/x".to_owned(),
    ] {
        assert_eq!(link(&bad), None, "{bad}");
    }
    let parsed = args(&[&format!("{url}/a.rs:2")]).unwrap();
    assert_eq!(parsed.targets, [at(&format!("{dir}/a.rs"), Some(1), None)]);
    assert!(args(&[&format!("{url}/%zz")]).is_err());
}

/// `ssh://` 参数：主机按 `ssh` 的写法校验，路径按百分号编码解码，末尾的行号和列号拆出；按写法
/// 分出项目目录和文件；写回参数后解析出同样的目标。
#[test]
fn ssh_arguments_name_a_remote_folder_and_files() {
    let host = winc_backend::Target::new("me@devbox:2222").unwrap();
    let at = |path: &str, line, col| Target {
        path: winc_backend::virtual_path(&host, path.as_bytes()),
        pos: position(line, col),
    };
    let parsed = args(&[
        "ssh://me@devbox:2222/home/me/project",
        "SSH://me@devbox:2222/home/me/project/src/a%20b.py:12:3?x#y",
    ])
    .unwrap();
    let (folder, file) = (
        at("/home/me/project", None, None),
        at("/home/me/project/src/a b.py", Some(11), Some(2)),
    );
    assert_eq!(parsed.targets, [folder.clone(), file.clone()]);
    let open = remote_open(&parsed.targets).unwrap();
    assert_eq!(
        open,
        RemoteOpen {
            target: host.clone(),
            folder: folder.path.clone(),
            files: vec![file.clone()],
        }
    );
    // 带范围的位置写回参数时用行号锚点，起点的列号不会被读成同一行内的结束列。
    let ranged = Target {
        pos: Some(TargetPos {
            col: Some(5),
            ..lines(10, 20).unwrap()
        }),
        ..file.clone()
    };
    for target in [&folder, &file, &ranged] {
        let again = parse([argument(target)]).unwrap();
        assert_eq!(again.targets, std::slice::from_ref(target));
    }

    // IPv6 地址。
    let scoped = winc_backend::Target::new("me@[fe80::1%eth0]:2222").unwrap();
    let parsed = args(&["ssh://me@[fe80::1%25eth0]:2222/srv/app/a.rs:3"]).unwrap();
    assert_eq!(
        parsed.targets[0].path,
        winc_backend::virtual_path(&scoped, b"/srv/app/a.rs")
    );
    assert_eq!(parsed.targets[0].pos, position(Some(2), None));

    // 只有一个不带行号的参数是目录；只给出文件时项目是它所在的目录；`%3A` 不当作行号。
    let one = |text: &str| remote_open(&args(&[text]).unwrap().targets).unwrap();
    let open = one("ssh://me@devbox:2222/srv/app");
    assert_eq!(
        (open.folder, open.files),
        (at("/srv/app", None, None).path, vec![])
    );
    let open = one("ssh://me@devbox:2222/srv/app/main.rs:3");
    let main = at("/srv/app/main.rs", Some(2), None);
    assert_eq!(
        (open.folder, open.files),
        (at("/srv/app", None, None).path, vec![main])
    );
    let twice = args(&[
        "ssh://me@devbox:2222/srv/app",
        "ssh://me@devbox:2222/srv/app",
    ])
    .unwrap();
    assert_eq!(remote_open(&twice.targets).unwrap().files, []);
    let colon = args(&["ssh://me@devbox:2222/srv/a%3A3"]).unwrap();
    assert_eq!(colon.targets, [at("/srv/a:3", None, None)]);

    // 主机以 `-` 开头会被 `ssh` 当作选项，不接受；没有路径、编码不完整时同样报错。
    for bad in [
        "ssh://-oProxyCommand=x/srv",
        "ssh://devbox",
        "ssh://dev box/srv",
        "ssh://devbox/srv/%zz",
    ] {
        assert!(args(&[bad]).is_err(), "{bad}");
    }
    // 不能与本机路径、其他主机、`--wait` 一起使用；两个互不包含的目录无法决定项目。
    for list in [
        &["ssh://devbox/srv", "/no/such/local"][..],
        &["/no/such/local", "ssh://devbox/srv"],
        &["ssh://devbox/srv", "ssh://other/srv/a.rs:1"],
        &["-w", "ssh://devbox/srv/a.rs:1"],
        &["ssh://devbox/srv/a", "ssh://devbox/srv/b"],
    ] {
        assert!(args(list).is_err(), "{list:?}");
    }
}

#[test]
fn quit_for_update_is_an_internal_flag_without_targets() {
    let parsed = args(&["--quit-for-update"]).unwrap();
    assert!(parsed.quit_for_update);
    assert!(parsed.targets.is_empty());
    assert!(!args(&[]).unwrap().quit_for_update);
}

/// `文件 行 列` 三个独立参数（`launch-editor` 对未知编辑器的调用）是同一个文件的位置，没有文件
/// 参数在前时数字照常是目标，`-g` 之后的 `文件:行:列` 照常拆分。
#[test]
fn numbers_after_a_file_are_its_line_and_column() {
    let parsed = args(&[
        "a.vue", "2", "7", "b.rs", "5", "-g", "c.rs:4:2", "d.rs", "0",
    ])
    .unwrap();
    assert_eq!(
        parsed.targets,
        [
            at("a.vue", Some(1), Some(6)),
            at("b.rs", Some(4), None),
            at("c.rs", Some(3), Some(1)),
            at("d.rs", None, None),
            at("0", None, None),
        ]
    );
    for paths in [
        &["2", "3"][..],
        &[".", "7"],
        &["new-dir/", "7"],
        &["a.rs", "18446744073709551615", "2"],
    ] {
        assert_eq!(args(paths).unwrap().targets.len(), paths.len());
    }
    assert_eq!(args(&["--", "a.rs", "2"]).unwrap().targets.len(), 2);
}
