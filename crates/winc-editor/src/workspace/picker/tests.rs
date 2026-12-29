//! 快速打开的文件索引的测试：排序与按路径定位、模糊匹配的打分与对齐、并行打分与单线程一致、
//! 按层收录与增量更新遵守忽略规则。

use super::*;

/// 按变化的路径更新文件表，返回新表；表不需要变化时返回 `None`。
fn updated(root: &Path, base: &Files, paths: &[PathBuf], cancel: &AtomicBool) -> Option<Files> {
    patch(root, &[], base, paths, cancel)
        .expect("本机的目录总能查看")
        .files
}

/// 返回表中的文件和遍历过的目录，均已排序。
fn contents(files: &Files) -> (Vec<&str>, Vec<&str>) {
    let dirs: Vec<&str> = files.dirs.iter().collect();
    (
        (0..files.len())
            .map(|i| files.get(i).unwrap().path)
            .collect(),
        dirs,
    )
}

fn write(root: &Path, path: &str) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, "x").unwrap();
}

#[test]
fn patching_with_the_changed_paths_matches_walking_again() {
    let root = crate::test_util::scratch("index-patch");
    for path in [
        "src/a.rs",
        "src/deep/b.rs",
        "docs/x.md",
        "target/junk.rs",
        "x",
        "sub/keep.rs",
        "sub/drop.tmp",
    ] {
        write(&root, path);
    }
    std::fs::write(root.join(".gitignore"), "target/\n*.log\n").unwrap();
    let cancel = AtomicBool::new(false);
    let base = collect(&root, MAX_FILES, &cancel);

    // 只修改了内容：文件表不需要变。
    std::fs::write(root.join("src/a.rs"), "changed").unwrap();
    assert!(updated(&root, &base, &[root.join("src/a.rs")], &cancel).is_none());
    // 被忽略的目录里的变化与文件表无关。
    write(&root, "target/new.rs");
    write(&root, "notes.log");
    let ignored = [root.join("target/new.rs"), root.join("notes.log")];
    assert!(updated(&root, &base, &ignored, &cancel).is_none());

    // 依次覆盖：新建、删除、目录改名、新建多层目录、文件换成同名目录、子目录里新增忽略规则。
    write(&root, "src/b.rs");
    std::fs::remove_file(root.join("docs/x.md")).unwrap();
    std::fs::rename(root.join("src"), root.join("source")).unwrap();
    write(&root, "lib/nested/c.rs");
    std::fs::remove_file(root.join("x")).unwrap();
    write(&root, "x/inside.rs");
    std::fs::write(root.join("sub/.gitignore"), "*.tmp\n").unwrap();
    // 通知送来的路径：改名对应新旧两个路径，新建的目录和里面的文件各一个路径。
    let changed: Vec<PathBuf> = [
        "src/b.rs",
        "docs/x.md",
        "src",
        "source",
        "lib",
        "lib/nested",
        "lib/nested/c.rs",
        "x",
        "x/inside.rs",
        "sub/.gitignore",
        "target/new.rs",
    ]
    .iter()
    .map(|p| root.join(p))
    .collect();

    let patched = updated(&root, &base, &changed, &cancel).unwrap();
    let walked = collect(&root, MAX_FILES, &cancel);
    assert_eq!(contents(&patched), contents(&walked));
    assert!(contents(&patched).0.contains(&"source/b.rs"));
    assert!(!contents(&patched).0.contains(&"sub/drop.tmp"));

    // 通知中路径的顺序不同、同一路径出现两次，结果相同。
    let mut shuffled: Vec<PathBuf> = changed.iter().rev().cloned().collect();
    shuffled.extend(changed.iter().take(3).cloned());
    let again = updated(&root, &base, &shuffled, &cancel).unwrap();
    assert_eq!(contents(&again), contents(&walked));

    // 修改根目录的忽略规则：整个重新遍历。
    std::fs::write(root.join(".gitignore"), "target/\n*.log\nlib/\n").unwrap();
    let rules = updated(&root, &walked, &[root.join(".gitignore")], &cancel).unwrap();
    assert!(!contents(&rules).0.iter().any(|p| p.starts_with("lib/")));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn changes_wait_for_the_running_job_and_are_applied_after_it() {
    let root = crate::test_util::scratch("index-apply");
    write(&root, "a.rs");

    let (sender, woken) = mpsc::channel();
    let mut index = FileIndex::spawn(&root, move || {
        let _ = sender.send(());
    });
    // 第一次建表的结果还没送回时收到变化：先暂存，建好之后再处理。
    write(&root, "b.rs");
    index.apply(Changes {
        paths: vec![root.join("b.rs")],
        ..Default::default()
    });
    // 建表时可能已经看到了 `b.rs`，暂存的变化仍会被处理。
    let mut paths = Vec::new();
    while paths != ["a.rs", "b.rs"] || !index.is_ready() {
        woken
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("后台没做完");
        index.poll();
        paths = (0..index.len())
            .map(|i| index.file(i).unwrap().path.to_owned())
            .collect();
    }

    // 只修改了内容：后台检查后文件表不变。
    index.apply(Changes {
        paths: vec![root.join("a.rs")],
        ..Default::default()
    });
    woken
        .recv_timeout(std::time::Duration::from_secs(10))
        .unwrap();
    assert!(!index.poll());
    assert!(index.is_ready());

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn too_many_changes_while_busy_become_one_walk() {
    let root = crate::test_util::scratch("index-rewalk");
    write(&root, "a.rs");

    let (sender, woken) = mpsc::channel();
    let mut index = FileIndex::spawn(&root, move || {
        let _ = sender.send(());
    });
    // 第一次建表的结果还没取走时收到大量变化：不逐个暂存，取走结果后整个重新遍历。
    write(&root, "b.rs");
    let many = (0..MAX_QUEUED)
        .map(|i| root.join(format!("gone{i}.rs")))
        .chain([root.join("b.rs")])
        .collect();
    index.apply(Changes {
        paths: many,
        ..Default::default()
    });
    assert!(index.queued.is_empty() && index.rewalk);
    // 已经确定要重新遍历，之后收到的变化不必再记录。
    index.apply(Changes {
        paths: vec![root.join("a.rs")],
        ..Default::default()
    });
    assert!(index.queued.is_empty());
    // 后台还在遍历时系统要求重新扫描（编译时持续写入）：不打断它，同样记为完成后重新遍历。
    let cancel = index.cancel.clone().unwrap();
    index.apply(Changes {
        paths: Vec::new(),
        rescan: true,
        ..Default::default()
    });
    assert!(index.rewalk && !cancel.load(Ordering::Relaxed));

    let mut paths = Vec::new();
    while paths != ["a.rs", "b.rs"] || !index.is_ready() {
        woken
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("后台没做完");
        index.poll();
        paths = (0..index.len())
            .map(|i| index.file(i).unwrap().path.to_owned())
            .collect();
    }
    assert!(!index.rewalk);

    let _ = std::fs::remove_dir_all(&root);
}

/// 远端主机上的目录：文件表由远端的服务进程按与本机相同的规则列出，一次往返；是仓库时遵守其
/// 忽略规则，不是仓库时只跳过文件树中不显示的名字。
#[cfg(unix)]
#[test]
fn files_on_a_remote_host_are_listed_by_one_command_there() {
    use std::os::unix::ffi::OsStrExt;

    let local = crate::test_util::scratch("index-remote");
    for file in [
        "src/main.rs",
        "src/deep/lib.rs",
        "target/out.o",
        "README.md",
        ".git-keep",
    ] {
        let path = local.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "").unwrap();
    }
    std::fs::create_dir_all(local.join("node_modules/pkg")).unwrap();
    std::fs::write(local.join("node_modules/pkg/index.js"), "").unwrap();
    let target = crate::test_util::loopback("index-remote");
    let root = winc_backend::virtual_path(&target, local.as_os_str().as_bytes());
    let listed = |index: &FileIndex| -> Vec<String> {
        (0..index.len())
            .map(|i| index.file(i).unwrap().path.to_owned())
            .collect()
    };

    // 不是仓库：全部文件，一次往返。
    let before = winc_backend::remote::requests(&target);
    let index = FileIndex::collect_now(&root);
    assert_eq!(winc_backend::remote::requests(&target) - before, 1);
    let mut all = listed(&index);
    all.sort();
    assert_eq!(
        all,
        [
            ".git-keep",
            "README.md",
            "node_modules/pkg/index.js",
            "src/deep/lib.rs",
            "src/main.rs",
            "target/out.o"
        ]
    );
    assert_eq!(
        index.absolute(index.position_of(&root.join("src/main.rs")).unwrap()),
        Some(root.join("src/main.rs"))
    );

    // 是仓库：被忽略的文件不收录，未跟踪的仍然收录。
    std::fs::write(local.join(".gitignore"), "target/\nnode_modules/\n").unwrap();
    let git = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(&local)
        .status();
    if git.is_ok_and(|status| status.success()) {
        let before = winc_backend::remote::requests(&target);
        let index = FileIndex::collect_now(&root);
        assert_eq!(winc_backend::remote::requests(&target) - before, 1);
        let mut kept = listed(&index);
        kept.sort();
        assert_eq!(
            kept,
            [
                ".git-keep",
                ".gitignore",
                "README.md",
                "src/deep/lib.rs",
                "src/main.rs"
            ]
        );
    }
    winc_backend::remote::disconnect(&target);
}

#[cfg(unix)]
#[test]
fn file_index_follows_symlinked_directories_and_skips_cycles() {
    use std::os::unix::fs::symlink;

    let root = crate::test_util::scratch("picker-symlink-root");
    let ext_a = crate::test_util::scratch("picker-symlink-a");
    let ext_b = crate::test_util::scratch("picker-symlink-b");
    std::fs::create_dir_all(ext_a.join("src")).unwrap();
    std::fs::create_dir_all(ext_b.join("src")).unwrap();
    std::fs::write(ext_a.join("src/a.rs"), "").unwrap();
    std::fs::write(ext_b.join("src/b.rs"), "").unwrap();
    symlink(&ext_a, root.join("project-a")).unwrap();
    symlink(&ext_b, root.join("project-b")).unwrap();
    symlink(&root, root.join("loop")).unwrap();
    symlink(&ext_a, ext_a.join("again")).unwrap();

    let index = FileIndex::collect_now(&root);
    let mut all: Vec<String> = (0..index.len())
        .map(|i| index.file(i).unwrap().path.to_owned())
        .collect();
    all.sort();
    assert_eq!(all, ["project-a/src/a.rs", "project-b/src/b.rs"]);

    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&ext_a);
    let _ = std::fs::remove_dir_all(&ext_b);
}

#[test]
fn extra_folder_changes_patch_incrementally_and_rescan_defers_when_idle() {
    let root = crate::test_util::scratch("index-extra-root");
    let extra = crate::test_util::scratch("index-extra-dir");
    write(&root, "main.rs");
    write(&extra, "lib.rs");
    write(&extra, "gone.rs");

    let (sender, woken) = mpsc::channel();
    let mut index = FileIndex::spawn_with(&root, std::slice::from_ref(&extra), move || {
        let _ = sender.send(());
    });
    while !index.is_ready() {
        woken
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("initial index walk timed out");
        index.poll();
    }

    write(&extra, "new.rs");
    std::fs::remove_file(extra.join("gone.rs")).unwrap();
    let label = extra.file_name().unwrap().to_string_lossy().into_owned();
    let stale = index.apply_when(
        Changes {
            paths: vec![extra.join("new.rs"), extra.join("gone.rs")],
            ..Default::default()
        },
        false,
    );
    assert!(!stale);
    while !index.is_ready() {
        woken
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("extra folder patch timed out");
        index.poll();
    }
    let mut paths: Vec<String> = (0..index.len())
        .map(|i| index.file(i).unwrap().path.to_owned())
        .collect();
    paths.sort();
    assert_eq!(
        paths,
        [
            "main.rs".to_owned(),
            format!("{label}/lib.rs"),
            format!("{label}/new.rs"),
        ]
    );
    assert_eq!(index.take_missing(), vec![extra.join("gone.rs")]);

    let deferred = index.apply_when(
        Changes {
            rescan: true,
            ..Default::default()
        },
        false,
    );
    assert!(deferred);
    assert!(index.is_ready());

    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&extra);
}

/// 索引超限状态：未超限时为假；第 1 层超限、按层截断、附加目录超限及增量更新后均准确标记。
#[test]
fn truncated_tracks_limit_across_collection_parts_and_patches() {
    let root = crate::test_util::scratch("index-truncated-root");
    let extra = crate::test_util::scratch("index-truncated-extra");
    for path in ["a.rs", "b.rs", "sub/c.rs", "sub/d.rs"] {
        write(&root, path);
    }
    for path in ["e.rs", "f.rs"] {
        write(&extra, path);
    }
    let cancel = AtomicBool::new(false);

    // 未超限。
    let full = collect(&root, 4, &cancel);
    assert!(!full.truncated && full.layers.is_none());

    // 第 1 层本身超过上限且无子目录：`layers` 为 `None`，仍标记截断。
    let shallow = collect(&extra, 1, &cancel);
    assert!(shallow.truncated && shallow.layers.is_none() && shallow.len() == 1);

    // 第 2 层超限按层截断：增量更新保留截断标记。
    let layered = collect(&root, 3, &cancel);
    assert!(layered.truncated && layered.layers == Some(1) && layered.len() == 2);
    write(&root, "z.rs");
    let patched = updated(&root, &layered, &[root.join("z.rs")], &cancel).unwrap();
    assert!(patched.truncated && patched.layers == Some(1));

    // 主目录未超限，但附加目录使总数超限。
    let combined = collect_all(&root, &[("extra".to_owned(), extra.clone())], 5, &cancel);
    assert!(combined.truncated);

    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&extra);
}
