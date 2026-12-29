//! `winc-watch` 的测试：判断通知要做的事，以及重新扫描请求的间隔。

use super::*;

use notify::event::Flag;
use notify::{Error, Event};

#[test]
fn lost_notifications_and_errors_ask_for_a_rescan() {
    let lost = Event::new(EventKind::Other).set_flag(Flag::Rescan);
    assert_eq!(classify(&Ok(lost)), Outcome::Rescan);
    assert_eq!(classify(&Err(Error::generic("x"))), Outcome::Rescan);
}

#[cfg(not(windows))]
#[test]
fn watch_subtree_validates_failed_paths_and_skips_failed_direct_child() {
    type FailFn = Box<dyn FnMut(&Path) -> Option<Error>>;
    struct MockWatcher {
        watched: Vec<PathBuf>,
        unwatched: Vec<PathBuf>,
        fail: FailFn,
    }

    impl notify::Watcher for MockWatcher {
        fn new<F: notify::EventHandler>(
            _event_handler: F,
            _config: notify::Config,
        ) -> notify::Result<Self> {
            unimplemented!()
        }

        fn watch(&mut self, path: &Path, _recursive_mode: RecursiveMode) -> notify::Result<()> {
            self.watched.push(path.to_path_buf());
            if let Some(error) = (self.fail)(path) {
                return Err(error);
            }
            Ok(())
        }

        fn unwatch(&mut self, path: &Path) -> notify::Result<()> {
            self.unwatched.push(path.to_path_buf());
            Ok(())
        }

        fn kind() -> notify::WatcherKind {
            notify::WatcherKind::NullWatcher
        }
    }

    let dir = std::env::temp_dir().join(format!("winc-watch-subtree-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let secret = dir.join("secret");
    let ok = dir.join("ok");
    std::fs::create_dir_all(&secret).unwrap();
    std::fs::create_dir_all(&ok).unwrap();

    // 空路径与 `dir` 本身出错时直接返回错误，不降级遍历子目录。
    let mut empty = MockWatcher {
        watched: Vec::new(),
        unwatched: Vec::new(),
        fail: Box::new(|_| Some(Error::generic("boom"))),
    };
    assert!(watch_subtree(&mut empty, &dir, true).is_err());
    assert_eq!(empty.watched, vec![dir.clone()]);

    let root = dir.clone();
    let mut self_fail = MockWatcher {
        watched: Vec::new(),
        unwatched: Vec::new(),
        fail: Box::new(move |_| Some(Error::generic("root").add_path(root.clone()))),
    };
    assert!(watch_subtree(&mut self_fail, &dir, true).is_err());
    assert_eq!(self_fail.watched, vec![dir.clone()]);

    // 直接子目录 `secret` 失败时跳过它，只监视其余子目录 `ok`。
    let root = dir.clone();
    let failed = secret.clone();
    let mut skip = MockWatcher {
        watched: Vec::new(),
        unwatched: Vec::new(),
        fail: Box::new(move |path| {
            (path == root).then(|| Error::generic("denied").add_path(failed.clone()))
        }),
    };
    assert!(watch_subtree(&mut skip, &dir, true).is_ok());
    assert_eq!(skip.watched, vec![dir.clone(), ok.clone()]);

    // 兄弟子目录触发 `MaxFilesWatch` 时撤销 `dir` 的监视并返回错误。
    let root = dir.clone();
    let failed = secret.clone();
    let limited_dir = ok.clone();
    let mut limit = MockWatcher {
        watched: Vec::new(),
        unwatched: Vec::new(),
        fail: Box::new(move |path| {
            if path == root {
                Some(Error::generic("denied").add_path(failed.clone()))
            } else if path == limited_dir {
                Some(Error::new(ErrorKind::MaxFilesWatch))
            } else {
                None
            }
        }),
    };
    let error = watch_subtree(&mut limit, &dir, true).unwrap_err();
    assert!(matches!(error.kind, ErrorKind::MaxFilesWatch));
    assert_eq!(limit.unwatched, vec![ok, dir.clone()]);

    let _ = std::fs::remove_dir_all(&dir);
}
