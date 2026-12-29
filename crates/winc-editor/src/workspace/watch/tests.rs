//! 目录监视的测试：只上报仓库状态文件（以及 `.git` 本身）之外的变化、变化过多时改为重扫、隐藏
//! 目录的变化被丢弃、附属工作树能看到主仓库 `.git` 的变化。

use std::fs;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use super::*;
use crate::test_util::scratch;

/// 等待通知送达 `want` 中的全部路径（系统发送通知有延迟，最长等 10 秒），返回累积的所有路径。
fn wait_for(watcher: &Watcher, woken: &mpsc::Receiver<()>, want: &[&Path]) -> Vec<PathBuf> {
    let mut seen = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !want.iter().all(|w| seen.iter().any(|p: &PathBuf| p == w)) {
        let left = deadline.saturating_duration_since(Instant::now());
        assert!(
            woken.recv_timeout(left).is_ok(),
            "没等到 {want:?}，只有 {seen:?}"
        );
        seen.extend(watcher.take().paths);
    }
    seen
}

/// 监视线程一边送通知、界面线程一边改监视的目录时不会互相等待：系统监视器处理改动时要等监视线程
/// 回复，而监视线程送通知时要拿累积变化的锁，改动期间不能拿着这把锁。
#[test]
fn changing_the_git_directory_while_events_arrive_does_not_deadlock() {
    let dir = scratch("watch-deadlock");
    let (folder, git) = (dir.join("folder"), dir.join("main/.git"));
    fs::create_dir_all(&folder).unwrap();
    fs::create_dir_all(git.join("refs")).unwrap();
    let mut watcher = Watcher::start(&folder, || {}).unwrap();

    let writing = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let writer = {
        let (writing, folder) = (Arc::clone(&writing), folder.clone());
        std::thread::spawn(move || {
            let mut i = 0u32;
            while writing.load(std::sync::atomic::Ordering::Relaxed) {
                let _ = fs::write(folder.join(format!("{}.txt", i % 8)), "x");
                i += 1;
            }
        })
    };
    let (done, finished) = mpsc::channel();
    let git_dir = git.clone();
    std::thread::spawn(move || {
        // 重启系统监视的耗时因系统而异（实测单轮从不足 1 毫秒到约 0.4 秒），轮数和时间都设上限：
        // 死锁发生在某一轮之内，表现为这个线程不再结束，与总轮数无关。
        let until = Instant::now() + Duration::from_secs(1);
        for _ in 0..30 {
            watcher.watch_git_dir(Some(&git_dir));
            watcher.watch_git_dir(None);
            if Instant::now() >= until {
                break;
            }
        }
        let _ = done.send(());
    });
    let result = finished.recv_timeout(Duration::from_secs(30));
    writing.store(false, std::sync::atomic::Ordering::Relaxed);
    let _ = writer.join();
    assert!(result.is_ok(), "改监视的目录时卡住了");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn too_many_changes_become_a_rescan() {
    let dir = scratch("overflow");
    let (sender, woken) = mpsc::channel();
    let watcher = Watcher::start(&dir, move || {
        let _ = sender.send(());
    })
    .unwrap();
    fs::write(dir.join("ready.txt"), "x").unwrap();
    wait_for(&watcher, &woken, &[&dir.join("ready.txt")]);
    // 写一个文件可能先后报几次（Windows 上新建、修改各一次）：等晚到的都收完，下面收到的唤醒才是
    // `one.txt` 引起的。
    while woken.recv_timeout(Duration::from_millis(300)).is_ok() {
        watcher.take();
    }

    // 直接向累积的集合写入超过 `MAX_PATHS` 个路径，不必真的改动数千个文件。
    {
        let mut pending = watcher.pending.lock().unwrap();
        pending
            .paths
            .extend((0..=MAX_PATHS).map(|i| dir.join(i.to_string())));
    }
    fs::write(dir.join("one.txt"), "x").unwrap();
    woken.recv_timeout(Duration::from_secs(10)).unwrap();
    let changes = watcher.take();
    assert!(changes.rescan);
    assert!(changes.paths.len() <= 1, "{}", changes.paths.len());

    // 取走后状态清空，下一批变化会重新唤醒界面线程。`one.txt` 的通知可能晚到一次（Windows 上新建、
    // 修改各一次），除此之外不留下任何内容。
    let rest = watcher.take();
    assert!(!rest.rescan);
    assert!(!rest.git);
    assert!(
        rest.paths.iter().all(|p| p.ends_with("one.txt")),
        "{:?}",
        rest.paths
    );

    let _ = fs::remove_dir_all(&dir);
}

/// 运行一段代替监视程序的脚本，把它监视的目录作为打开的目录。
#[cfg(unix)]
fn in_distro(dir: &Path, script: &str) -> (Watcher, mpsc::Receiver<()>) {
    let mut command = std::process::Command::new("sh");
    command.args(["-c", script]);
    let (sender, woken) = mpsc::channel();
    let to_local = |path: &str| PathBuf::from(path);
    let wake = move || {
        let _ = sender.send(());
    };
    (
        Watcher::in_distro(dir, command, to_local, wake).unwrap(),
        woken,
    )
}

/// 等待 `ready` 成立，最长 10 秒，返回最后的结果。
#[cfg(unix)]
fn eventually(ready: impl Fn() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !ready() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    ready()
}

#[cfg(unix)]
#[test]
fn distribution_watchers_become_reliable_only_after_starting_and_rescan_once() {
    let dir = scratch("watch-distro");
    let file = dir.join("a b.txt");
    let git = dir.join(".git/HEAD");
    // 等标准输入收到一行再报告路径，先核对开始监视时的状态。
    let script = format!(
        r#"read -r _go; printf 'S\0'; read -r _go; printf 'P{}\0P{}\0'; cat >/dev/null"#,
        file.display(),
        git.display()
    );
    let (mut watcher, woken) = in_distro(&dir, &script);
    assert!(!watcher.reliable());

    let Inner::Distro(helper) = &mut watcher.inner else {
        panic!("应当是发行版内的监视程序");
    };
    helper.send_line();
    woken.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(eventually(|| watcher.reliable()));
    assert!(watcher.take().rescan);

    let Inner::Distro(helper) = &mut watcher.inner else {
        panic!("应当是发行版内的监视程序");
    };
    helper.send_line();
    let mut seen = Changes::default();
    let deadline = Instant::now() + Duration::from_secs(10);
    while (!seen.git || seen.paths.is_empty()) && Instant::now() < deadline {
        let more = watcher.take();
        seen.git |= more.git;
        seen.rescan |= more.rescan;
        seen.paths.extend(more.paths);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(seen.paths, [file]);
    assert!(seen.git);
    assert!(!seen.rescan);
    let _ = fs::remove_dir_all(&dir);
}

/// 监视一个指向目录的符号链接：其中的变化按链接下的路径报告，文件树按这个路径刷新。
#[cfg(unix)]
#[test]
fn changes_below_a_watched_link_are_reported_under_the_link() {
    let dir = scratch("linked-folder");
    let (real, link) = (dir.join("elsewhere"), dir.join("project/link"));
    fs::create_dir_all(&real).unwrap();
    fs::create_dir_all(dir.join("project")).unwrap();
    std::os::unix::fs::symlink(&real, &link).unwrap();

    let (sender, woken) = mpsc::channel();
    let watcher = Watcher::start(&link, move || {
        let _ = sender.send(());
    })
    .unwrap();
    fs::write(real.join("ready.txt"), "x").unwrap();
    wait_for(&watcher, &woken, &[&link.join("ready.txt")]);
    let _ = fs::remove_dir_all(&dir);
}

/// 非递归监视工作区外文档的父目录时：保留该目录及其直接子项（含隐藏文件与 `.git` 内文件），
/// 过滤掉更深层子目录的事件，也不触发 Git 刷新。
#[test]
fn shallow_pending_records_only_direct_children_without_hiding_files() {
    let base = Path::new("/external/.git");
    let mut pending = Pending {
        shallow: true,
        ..Pending::default()
    };
    pending.add_paths(
        base,
        [
            base.join("config"),
            base.join(".env"),
            base.to_path_buf(),
            base.join("nested/deep.txt"),
        ],
    );
    assert!(pending.paths.contains(&base.join("config")));
    assert!(pending.paths.contains(&base.join(".env")));
    assert!(pending.paths.contains(base));
    assert!(!pending.paths.contains(&base.join("nested/deep.txt")));
    assert!(pending.git.is_none());
}
