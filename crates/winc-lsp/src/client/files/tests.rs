//! 监视模式的解码、监视范围和变化通知的编码。

use super::*;

/// 用 `json` 中的 `FileSystemWatcher` 解码一条模式，服务器根目录为 `/work`。
fn rule(json: &str) -> Rule {
    Rule::parse(Value::parse(json).unwrap(), Path::new("/work"), None).unwrap()
}

/// 相对模式以根目录为起点，`*` 不跨目录，`**` 跨任意层。
#[test]
fn relative_patterns_start_at_the_root() {
    let rs = rule(r#"{"globPattern":"**/*.rs"}"#);
    assert_eq!(rs.base, Path::new("/work"));
    assert!(rs.recursive);
    assert!(rs.matches(Path::new("/work/a.rs")));
    assert!(rs.matches(Path::new("/work/src/deep/b.rs")));
    assert!(!rs.matches(Path::new("/other/a.rs")));
    assert!(!rs.matches(Path::new("/work/a.rsx")));

    let top = rule(r#"{"globPattern":"*.toml"}"#);
    assert!(!top.recursive);
    assert!(top.matches(Path::new("/work/Cargo.toml")));
    assert!(!top.matches(Path::new("/work/crate/Cargo.toml")));
}

/// 被递归监视覆盖的目录不再单独监视；根目录的上级目录只监视这一层。
#[test]
fn the_plan_drops_covered_directories_and_never_recurses_above_the_root() {
    let rules = vec![(
        "w".to_owned(),
        vec![
            rule(r#"{"globPattern":"**/*.rs"}"#),
            rule(r#"{"globPattern":"src/*.rs"}"#),
            rule(r#"{"globPattern":"/work/sub/**/*.toml"}"#),
            rule(r#"{"globPattern":"/elsewhere/**/*.rs"}"#),
            rule(r#"{"globPattern":"/**/*.rs"}"#),
        ],
    )];
    assert_eq!(
        plan(&rules, Path::new("/work")),
        [
            (PathBuf::from("/"), false),
            (PathBuf::from("/elsewhere"), true),
            (PathBuf::from("/work"), true),
        ]
    );
}

/// 一台 Windows 主机，只有 `new.go` 和 `old.go` 存在。
#[derive(Debug)]
struct WindowsHost;

impl RemoteFiles for WindowsHost {
    fn windows(&self) -> bool {
        true
    }

    fn watch(&self, _: &Path, _: bool, _: RemoteReport) -> std::io::Result<Box<dyn RemoteWatch>> {
        Err(std::io::ErrorKind::Unsupported.into())
    }

    fn exist(&self, paths: &[&Path]) -> Vec<bool> {
        let exists = |path: &&Path| path.ends_with("new.go") || path.ends_with("old.go");
        paths.iter().map(exists).collect()
    }
}

/// 模式和 URI 按服务器所在主机的写法解释，新建、修改和删除分别报告。
#[test]
fn changes_on_a_remote_host_follow_the_paths_of_that_host() {
    let remote = Some(&WindowsHost as &dyn RemoteFiles);
    let root = remote::path(remote, "file:///c%3A/work").unwrap();
    let parse = |json| Rule::parse(Value::parse(json).unwrap(), &root, remote).unwrap();
    let rules = vec![
        parse(r#"{"globPattern":{"baseUri":"file:///c%3A/work","pattern":"**/*.go"}}"#),
        parse(r#"{"globPattern":"c:\\lib\\**\\*.go"}"#),
    ];
    let rules = Mutex::new(Rules {
        registered: vec![("w".to_owned(), rules)],
        watched: Vec::new(),
    });
    assert_eq!(
        plan(&lock(&rules).registered, &root),
        [
            (PathBuf::from("/C:/lib"), true),
            (PathBuf::from("/C:/work"), true),
        ]
    );

    let mut batch = Batch::default();
    for (path, arrived) in [
        ("/C:/work/a/new.go", true),
        ("/C:/work/a/old.go", false),
        ("/C:/work/a/GONE.GO", true),
        ("/C:/work/a/notes.txt", true),
        ("/C:/lib/old.go", false),
    ] {
        let path = PathBuf::from(path);
        batch.add_remote(RemoteChange::Path { path, arrived });
    }
    let message = notification(&rules, batch, remote).unwrap();
    let changes = Value::parse(&message)
        .and_then(|message| message.field("params")?.field("changes"))
        .unwrap();
    assert_eq!(
        changes.0,
        concat!(
            r#"[{"uri":"file:///C:/lib/old.go","type":2},"#,
            r#"{"uri":"file:///C:/work/a/GONE.GO","type":3},"#,
            r#"{"uri":"file:///C:/work/a/new.go","type":1},"#,
            r#"{"uri":"file:///C:/work/a/old.go","type":2}]"#,
        )
    );
}

/// 远端监视长时间不发出 `Started` 时，释放 `FileWatch` 须立即中止等待并释放监视句柄。
#[test]
fn dropping_file_watch_unblocks_stalled_remote_start() {
    struct StalledWatch {
        _report: RemoteReport,
        dropped: mpsc::Sender<()>,
    }

    impl RemoteWatch for StalledWatch {
        fn live(&self) -> bool {
            false
        }
    }

    impl Drop for StalledWatch {
        fn drop(&mut self) {
            let _ = self.dropped.send(());
        }
    }

    #[derive(Debug)]
    struct StalledHost {
        started: mpsc::Sender<()>,
        dropped: mpsc::Sender<()>,
    }

    impl RemoteFiles for StalledHost {
        fn windows(&self) -> bool {
            false
        }

        fn watch(
            &self,
            _: &Path,
            _: bool,
            report: RemoteReport,
        ) -> std::io::Result<Box<dyn RemoteWatch>> {
            let _ = self.started.send(());
            Ok(Box::new(StalledWatch {
                _report: report,
                dropped: self.dropped.clone(),
            }))
        }

        fn exist(&self, paths: &[&Path]) -> Vec<bool> {
            vec![true; paths.len()]
        }
    }

    let (started_tx, started_rx) = mpsc::channel();
    let (dropped_tx, dropped_rx) = mpsc::channel();
    let host = Arc::new(StalledHost {
        started: started_tx,
        dropped: dropped_tx,
    });
    let (client, _input) = super::super::Client::channel(|| {}, super::super::INITIALIZE_TIMEOUT);
    let mut watch = FileWatch::new(
        PathBuf::from("/work"),
        "file:///work",
        Some(host),
        client.send.clone(),
        Arc::clone(&client.shared),
    );
    let params = Value::parse(
        r#"{"registrations":[{"id":"w","method":"workspace/didChangeWatchedFiles","registerOptions":{"watchers":[{"globPattern":"**/*.rs"}]}}]}"#,
    )
    .unwrap();
    watch.register(params, r#"{"jsonrpc":"2.0","id":1,"result":null}"#.into());
    started_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("remote watch should start");
    drop(watch);
    dropped_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("dropping FileWatch should immediately stop stalled remote watch");
}
