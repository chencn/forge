//! 文件页的宿主写入资格和路径迁移。

use super::*;

#[test]
fn pending_write_cannot_replace_a_moved_dirty_page() {
    let dir = tempfile::tempdir().unwrap();
    let root = winc_config::files::canonicalize(dir.path()).unwrap();
    let from = root.join("a.csv");
    let to = root.join("b.csv");
    let other = root.join("export.csv");
    fs::create_new(&from, b"original\n").unwrap();
    let mut app = App::for_test(Editor::default(), Config::default());
    app.plugins = Some(Box::default());
    let plugin = "acme.a";
    app.code_fake_start(plugin, "test");
    app.code_fake_file_page(plugin, "grid", &["*.csv"]);
    let (tab, _) = app
        .open_page_tab(plugin, "grid", Some(&from), "grid")
        .unwrap();
    app.page_dirty(plugin, "grid", tab, true, (None, None), None);
    let pending = PageFile::write(&app, plugin, &to, None, Instant::now()).unwrap();
    let unrelated = PageFile::write(&app, plugin, &other, None, Instant::now()).unwrap();
    std::fs::rename(&from, &to).unwrap();
    app.page_files_moved(&from, &to);
    assert_eq!(app.plugin_page_file(tab), Some(to.as_path()));
    let access = fs::FileAccess {
        root: None,
        limit: 1024,
        session: None,
        deadline: Instant::now() + FILE_TIMEOUT,
        cancelled: &|| false,
    };
    assert_eq!(
        pending
            .bytes(&to, Some(b"export\n"), &access)
            .unwrap_err()
            .0,
        CONFLICT
    );
    unrelated.bytes(&other, Some(b"export\n"), &access).unwrap();
    assert!(app.editor.document(tab).unwrap().is_dirty());
    assert_eq!(fs::read(&to).unwrap(), b"original\n");
    assert_eq!(fs::read(&other).unwrap(), b"export\n");
}

#[test]
fn moved_source_revokes_an_issued_save_as() {
    let dir = tempfile::tempdir().unwrap();
    let root = winc_config::files::canonicalize(dir.path()).unwrap();
    let from = root.join("a.csv");
    let moved = root.join("renamed.csv");
    let copy = root.join("copy.csv");
    fs::create_new(&from, b"original\n").unwrap();
    let mut app = App::for_test(Editor::default(), Config::default());
    app.plugins = Some(Box::default());
    let plugin = "acme.a";
    app.code_fake_start(plugin, "test");
    app.code_fake_file_page(plugin, "grid", &["*.csv"]);
    let (tab, _) = app
        .open_page_tab(plugin, "grid", Some(&from), "grid")
        .unwrap();
    app.page_dirty(plugin, "grid", tab, true, (None, None), None);
    app.save_page(tab, Some(copy.clone()), None);
    let save = Json::parse(&app.code_fake_sent(plugin).pop().unwrap()).unwrap();
    let token = save
        .get("params")
        .unwrap()
        .get("saveToken")
        .unwrap()
        .as_str()
        .unwrap();
    let pending = PageFile::write(&app, plugin, &copy, Some(token), Instant::now()).unwrap();
    let destination = fs::Destination::rename(&from, moved.clone(), false).unwrap();
    app.renamed_on_disk(&from, &destination);
    assert!(PageFile::write(&app, plugin, &copy, Some(token), Instant::now()).is_err());
    let access = fs::FileAccess {
        root: None,
        limit: 1024,
        session: None,
        deadline: Instant::now() + FILE_TIMEOUT,
        cancelled: &|| false,
    };
    assert!(pending.bytes(&copy, Some(b"saved\n"), &access).is_err());
    app.page_reply(
        plugin,
        save.get("id").unwrap().as_number().unwrap() as u64,
        true,
        Instant::now(),
    );
    assert_eq!(app.plugin_page_file(tab), Some(moved.as_path()));
    assert!(app.editor.document(tab).unwrap().is_dirty());
    assert_eq!(fs::read(moved).unwrap(), b"original\n");
    assert!(!copy.exists());
}

#[test]
fn a_deleted_dirty_page_can_recreate_only_a_missing_file() {
    for (nested, replaced, relocate) in [
        (false, false, false),
        (false, true, false),
        (true, false, false),
        (true, true, false),
        (true, false, true),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let root = winc_config::files::canonicalize(dir.path())
            .unwrap()
            .join("work");
        let parent = if nested {
            root.join("nested")
        } else {
            root.clone()
        };
        fs::create_dir_all(&parent).unwrap();
        let file = parent.join("grid.csv");
        fs::create_new(&file, b"old\n").unwrap();
        let mut app = App::for_test(Editor::default(), Config::default());
        app.plugins = Some(Box::default());
        let plugin = "acme.a";
        app.code_fake_start(plugin, "test");
        app.code_fake_file_page(plugin, "grid", &["*.csv"]);
        let (tab, _) = app
            .open_page_tab(plugin, "grid", Some(&file), "grid")
            .unwrap();
        let access = fs::FileAccess {
            root: None,
            limit: 1024,
            session: None,
            deadline: Instant::now() + FILE_TIMEOUT,
            cancelled: &|| false,
        };
        let read = |app: &App| {
            PageFile::read(app, plugin, &file, Some(tab))
                .unwrap()
                .bytes(&file, None, &access)
                .unwrap()
        };
        assert_eq!(read(&app), b"old\n");
        app.page_dirty(plugin, "grid", tab, true, (None, None), None);
        let removed = if nested { &parent } else { &file };
        app.delete_entries(std::slice::from_ref(removed), true);
        assert!(!file.exists());
        assert!(app.editor.document(tab).unwrap().is_dirty());
        if replaced {
            fs::create_dir_all(&parent).unwrap();
            fs::create_new(&file, b"external\n").unwrap();
            assert_eq!(read(&app), b"external\n");
        }
        let file = if relocate {
            let moved = root.with_file_name("moved");
            let destination = fs::Destination::rename(&root, moved.clone(), false).unwrap();
            app.renamed_on_disk(&root, &destination);
            moved.join("nested").join("grid.csv")
        } else {
            file
        };
        assert_eq!(app.plugin_page_file(tab), Some(file.as_path()));
        app.save_page(tab, None, None);
        let save = Json::parse(&app.code_fake_sent(plugin).pop().unwrap()).unwrap();
        let token = save
            .get("params")
            .unwrap()
            .get("saveToken")
            .unwrap()
            .as_str()
            .unwrap();
        let pending = PageFile::write(&app, plugin, &file, Some(token), Instant::now()).unwrap();
        let result = pending.bytes(&file, Some(b"edited\n"), &access);
        assert_eq!(result.is_err(), replaced);
        let expected: &[u8] = if replaced { b"external\n" } else { b"edited\n" };
        assert_eq!(fs::read(&file).unwrap(), expected);
        app.page_reply(
            plugin,
            save.get("id").unwrap().as_number().unwrap() as u64,
            result.is_ok(),
            Instant::now(),
        );
        assert_eq!(app.editor.document(tab).unwrap().is_dirty(), replaced);
    }
}

/// 关闭目录后重新打开原路径也不能交付旧目录的读取结果。
#[test]
fn reopened_folder_rejects_a_queued_file_reply() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut app = App::for_test(Editor::default(), Config::default());
    app.plugins = Some(Box::default());
    app.editor.workspace = Some(winc_editor::Workspace::open_later(root).unwrap());
    app.code_fake_start("acme.a", "test");
    let receipt = app.plugins.as_ref().unwrap().code.source.capture();
    let cancel = Cancel::default();
    let process = app
        .plugins
        .as_mut()
        .unwrap()
        .code
        .running
        .get_mut("acme.a")
        .unwrap();
    process.jobs.push(Job {
        request: None,
        token: 1,
        run: false,
        stage: None,
        cancel: cancel.clone(),
    });
    app.close_folder_now();
    assert!(cancel.is_cancelled());
    app.editor.workspace = Some(winc_editor::Workspace::open_later(root).unwrap());
    app.code_watch_host();
    let id = Json::Number(1.0);
    let body = messages::response(id.clone(), Json::String("旧内容".into()));
    let (code, reason) = lost();
    assert_eq!(
        session_response(&receipt, id.clone(), "winc/readFile", body),
        messages::error_response(id, code, &reason)
    );
}

/// 延迟执行的普通写入和已经开始的分块写入都不能覆盖后来的页面保存。
#[test]
fn ordinary_writes_cannot_overwrite_a_completed_save() {
    let dir = tempfile::tempdir().unwrap();
    let path = winc_config::files::canonicalize(dir.path())
        .unwrap()
        .join("save-owner.csv");
    let mut app = App::for_test(Editor::default(), Config::default());
    app.plugins = Some(Box::default());
    let plugin = "acme.a";
    app.code_fake_start(plugin, "test");
    app.code_fake_file_page(plugin, "grid", &["*.csv"]);
    fs::create_new(&path, b"old").unwrap();
    let access = fs::FileAccess {
        root: None,
        limit: 1024,
        session: None,
        deadline: Instant::now() + FILE_TIMEOUT,
        cancelled: &|| false,
    };
    let (tab, _) = app
        .open_page_tab(plugin, "grid", Some(&path), "grid")
        .unwrap();
    PageFile::read(&app, plugin, &path, Some(tab))
        .unwrap()
        .bytes(&path, None, &access)
        .unwrap();
    let ordinary = PageFile::write(&app, plugin, &path, None, Instant::now()).unwrap();
    let transfers = Transfers::default();
    let part = |page: &PageFile, offset| {
        transfers.part(
            &path,
            Some(b"x"),
            Chunk { offset, length: 2 },
            page,
            &access,
        )
    };
    part(&ordinary, 0).unwrap();
    app.page_dirty(plugin, "grid", tab, true, (None, None), None);
    app.save_page(tab, None, None);
    let save = Json::parse(&app.code_fake_sent(plugin).pop().unwrap()).unwrap();
    let token = save
        .get("params")
        .unwrap()
        .get("saveToken")
        .unwrap()
        .as_str();
    let owner = PageFile::write(&app, plugin, &path, token, Instant::now()).unwrap();
    owner.bytes(&path, Some(b"saved"), &access).unwrap();
    app.page_reply(
        plugin,
        save.get("id").unwrap().as_number().unwrap() as u64,
        true,
        Instant::now(),
    );
    assert!(!app.editor.document(tab).unwrap().is_dirty());
    assert_eq!(
        ordinary.bytes(&path, Some(b"late"), &access).unwrap_err().0,
        CONFLICT
    );
    let later = PageFile::write(&app, plugin, &path, None, Instant::now()).unwrap();
    assert_eq!(part(&later, 1).unwrap_err().0, CONFLICT);
    assert_eq!(fs::read(&path).unwrap(), b"saved");
    later.bytes(&path, Some(b"fresh"), &access).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"fresh");
}

/// 后受理的写入先开始工作时仍须等待首块，同名路径在另一窗口的占用不影响本次写入。
#[test]
fn ordinary_writes_publish_in_order_across_a_chunked_transfer() {
    let dir = tempfile::tempdir().unwrap();
    let path = winc_config::files::canonicalize(dir.path())
        .unwrap()
        .join("write-order");
    let mut app = App::for_test(Editor::default(), Config::default());
    app.plugins = Some(Box::default());
    let request = || PageFile::write(&app, "acme.a", &path, None, Instant::now()).unwrap();
    let access = || fs::FileAccess {
        root: None,
        limit: 1024,
        session: None,
        deadline: Instant::now() + FILE_TIMEOUT,
        cancelled: &|| false,
    };
    let transfers = Transfers::default();
    let chunk = |offset| Chunk { offset, length: 2 };
    transfers
        .part(&path, Some(b"a"), chunk(0), &request(), &access())
        .unwrap();
    let next = request();
    Writes::default().changed(&path);
    std::thread::scope(|scope| {
        let (started, ready) = std::sync::mpsc::channel();
        let file = &path;
        scope.spawn(move || {
            let access = fs::FileAccess {
                cancelled: &|| {
                    let _ = started.send(());
                    false
                },
                ..access()
            };
            next.bytes(file, Some(b"last"), &access).unwrap();
        });
        ready.recv_timeout(Duration::from_secs(5)).unwrap();
        transfers
            .part(&path, Some(b"b"), chunk(1), &request(), &access())
            .unwrap();
    });
    assert_eq!(fs::read(&path).unwrap(), b"last");
}

/// 保存标识不能跨进程或目标使用，过期后已受理的写入也必须失效。
#[test]
fn expired_or_foreign_page_save_cannot_write() {
    let dir = tempfile::tempdir().unwrap();
    let path = winc_config::files::canonicalize(dir.path())
        .unwrap()
        .join("page.csv");
    let dest = path.with_extension("new");
    let mut app = App::for_test(Editor::default(), Config::default());
    app.plugins = Some(Box::default());
    let plugin = "acme.a";
    app.code_fake_start(plugin, "test");
    app.code_fake_file_page(plugin, "grid", &["*.csv"]);
    let (tab, _) = app
        .open_page_tab(plugin, "grid", Some(&path), "grid")
        .unwrap();
    app.page_dirty(plugin, "grid", tab, true, (None, None), None);
    app.save_page(tab, Some(dest.clone()), None);
    let save = Json::parse(&app.code_fake_sent(plugin).pop().unwrap()).unwrap();
    let token = save
        .get("params")
        .unwrap()
        .get("saveToken")
        .unwrap()
        .as_str();
    let write = |app: &App, plugin: &str, file: &Path, token| {
        PageFile::write(app, plugin, file, token, Instant::now())
    };
    assert!(write(&app, "acme.b", &dest, token).is_err());
    assert!(write(&app, plugin, &path, token).is_err());
    assert!(write(&app, plugin, &dest, None).is_err());
    let pending = write(&app, plugin, &dest, token).unwrap();
    app.page_save_tick(pending.save.as_ref().unwrap().until);
    let access = fs::FileAccess {
        root: None,
        limit: 1024,
        session: None,
        deadline: Instant::now() + FILE_TIMEOUT,
        cancelled: &|| false,
    };
    assert!(pending.bytes(&dest, Some(b"late"), &access).is_err());
    fs::create_new(&dest, b"other").unwrap();
    assert!(write(&app, plugin, &dest, token).is_err());
    assert!(write(&app, plugin, &path, None).is_err());
    assert!(write(&app, plugin, &dest, None).is_ok());
    assert_eq!(fs::read(&dest).unwrap(), b"other");
}

/// 同类请求允许同时达到 `MAX_JOBS`，仅在待发应答达到 `REPLY_BYTES` 时才因积压返回 `-32005`。
#[test]
fn allows_max_jobs_concurrent_reads_and_throttles_actual_reply_bytes() {
    let mut app = App::for_test(Editor::default(), Config::default());
    app.plugins = Some(Box::default());
    let plugin = "acme.a";
    app.code_fake_start(plugin, "test");
    let receipt = app.plugins.as_ref().unwrap().code.source.capture();
    let (release, gate) = std::sync::mpsc::channel::<()>();
    let gate = Arc::new(Mutex::new(gate));
    for i in 0..MAX_JOBS {
        let gate = Arc::clone(&gate);
        app.code_spawn(
            plugin,
            (Json::Number(i as f64), "winc/readFile", None),
            false,
            receipt.clone(),
            move |_, _| {
                let _ = gate.lock().unwrap().recv();
                Ok(Payload::File(Json::Null))
            },
        );
    }
    assert_eq!(
        app.plugins.as_ref().unwrap().code.running[plugin]
            .jobs
            .len(),
        MAX_JOBS
    );
    assert!(app.code_fake_sent(plugin).is_empty());
    app.code_spawn(
        plugin,
        (Json::Number(MAX_JOBS as f64), "winc/readFile", None),
        false,
        receipt.clone(),
        |_, _| Ok(Payload::File(Json::Null)),
    );
    assert!(app.code_fake_sent(plugin).pop().unwrap().contains("-32005"));
    drop(release);
    app.code_fake_stop(plugin);

    app.code_fake_start(plugin, "test");
    let receipt = app.plugins.as_ref().unwrap().code.source.capture();
    {
        let process = app
            .plugins
            .as_mut()
            .unwrap()
            .code
            .running
            .get_mut(plugin)
            .unwrap();
        process.deferred_bytes = REPLY_BYTES;
    }
    app.code_spawn(
        plugin,
        (Json::Number(1.0), "winc/readFile", None),
        false,
        receipt,
        |_, _| Ok(Payload::File(Json::Null)),
    );
    assert!(app.code_fake_sent(plugin).pop().unwrap().contains("-32005"));
}

#[test]
fn lease_reserved_handles_grown_file() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("grown.txt");
    std::fs::write(&file, b"hello world!").unwrap();
    let alive = std::sync::Arc::new(());
    let code = CodeProcesses::default();
    let room = code.reserve_stage(4).unwrap();
    let bound = code.source.capture();
    let lease = views::wire::Lease::reserved(
        Some(views::wire::Input {
            path: file,
            root: Some(dir.path().to_owned()),
            deadline: Instant::now() + Duration::from_secs(5),
            bound,
            alive: std::sync::Arc::downgrade(&alive),
        }),
        room,
    )
    .unwrap();
    assert_eq!(lease.version.unwrap().len, 12);
    drop(lease);
    assert_eq!(
        code.staging
            .get()
            .unwrap()
            .load(std::sync::atomic::Ordering::Relaxed),
        0
    );
}

#[test]
fn choose_file_cancel_does_not_grant_interaction() {
    let dir = tempfile::tempdir().unwrap();
    let chosen = dir.path().join("secret.txt");
    std::fs::write(&chosen, b"secret").unwrap();
    let mut app = App::for_test(Editor::default(), winc_config::Config::default());
    app.plugins = Some(Box::default());
    app.code_fake_start("acme.a", "test");
    let token = 7;
    let generation = {
        let process = app
            .plugins
            .as_mut()
            .unwrap()
            .code
            .running
            .get_mut("acme.a")
            .unwrap();
        process.asking = Some(asks::Asking::files_for_test(
            token,
            Json::String("cf".into()),
        ));
        process.generation
    };
    let ask = FilesAsk {
        plugin: "acme.a".to_owned(),
        generation,
        token,
        title: "Pick".to_owned(),
        extensions: Vec::new(),
        multiple: false,
    };
    // 1. 请求已取消（token 不匹配）时，即使带有效路径也不得授权或续期交互。
    let stale = FilesAsk {
        token: token + 99,
        ..ask.clone()
    };
    app.code_files_picked(&stale, Ok(vec![chosen.clone()]));
    assert!(!app.code_user_file("acme.a", &chosen));
    assert!(
        app.plugins
            .as_ref()
            .unwrap()
            .code
            .running
            .get("acme.a")
            .unwrap()
            .interaction
            .is_none()
    );
    // 2. 用户取消面板（空路径）不得续期交互授权。
    app.code_files_picked(&ask, Ok(Vec::new()));
    assert!(
        app.plugins
            .as_ref()
            .unwrap()
            .code
            .running
            .get("acme.a")
            .unwrap()
            .interaction
            .is_none()
    );
    assert!(!app.code_user_file("acme.a", &chosen));
}

#[test]
fn red_team_hardening_guards() {
    assert!(crate::system::openable_url("https://example.com/path"));
    assert!(!crate::system::openable_url("http:foo"));
    assert!(!crate::system::openable_url("https://example.com/\"bad"));
    assert!(!crate::system::openable_url(
        "mailto:a@b.com?attach=/etc/passwd"
    ));
    assert!(!crate::system::openable_url(
        "mailto:a@b.com?%61ttach=/etc/passwd"
    ));
    assert!(crate::system::openable_url(
        "https://en.wikipedia.org/wiki/Murphy's_law"
    ));

    let bad_method = Json::object([
        ("document", Json::Number(1.0)),
        ("revision", Json::Number(1.0)),
        ("method", Json::String("rust-analyzer/runSingle".into())),
    ]);
    assert!(language::forward(&bad_method).is_err());

    let foreign = Json::object([(
        "item",
        Json::object([("uri", Json::String("file:///etc/passwd".into()))]),
    )]);
    assert!(language::has_foreign_file_uri(
        &foreign,
        "file:///work/a.rs"
    ));
    // 多字节中文字符串不得触发 UTF-8 切片 panic。
    assert!(!language::has_foreign_file_uri(
        &Json::object([("newName", Json::String("中文".into()))]),
        "file:///work/a.rs"
    ));
    // WorkspaceEdit.changes 对象 key 中的越界 file: URI 同样必须拒绝。
    let foreign_key = Json::object([(
        "changes",
        Json::object([("file:///etc/passwd", Json::Array(Vec::new()))]),
    )]);
    assert!(language::has_foreign_file_uri(
        &foreign_key,
        "file:///work/a.rs"
    ));
    assert!(!language::has_foreign_file_uri(
        &Json::object([("uri", Json::String("file:///work/a.rs".into()))]),
        "file:///work/a.rs"
    ));

    // completion additionalEdits: 允许单行导入插入，拒绝跨行删除与超长注入。
    let doc = ropey::Rope::from_str("line1\nline2\nline3\n");
    let ok_reply = r#"{"result":{"items":[{"label":"foo","additionalEdits":[{"range":{"start":{"line":1,"column":1},"end":{"line":1,"column":1}},"text":"use a;\n"}]}]}}"#;
    let parsed = completion::parse_reply(ok_reply, &doc, (0, 0..0)).unwrap();
    assert_eq!(parsed.reply.items.len(), 1);
    let multiline_del = r#"{"result":{"items":[{"label":"bad","additionalEdits":[{"range":{"start":{"line":1,"column":1},"end":{"line":3,"column":1}},"text":""}]}]}}"#;
    let parsed = completion::parse_reply(multiline_del, &doc, (0, 0..0)).unwrap();
    assert_eq!(parsed.reply.items.len(), 0);
    assert_eq!(parsed.field, Some("additionalEdits"));
    let big_insert = format!(
        r#"{{"result":{{"items":[{{"label":"big","additionalEdits":[{{"range":{{"start":{{"line":1,"column":1}},"end":{{"line":1,"column":1}}}},"text":"{}"}}]}}]}}}}"#,
        "x".repeat(5000)
    );
    let parsed = completion::parse_reply(&big_insert, &doc, (0, 0..0)).unwrap();
    assert_eq!(parsed.reply.items.len(), 0);
    assert_eq!(parsed.field, Some("additionalEdits"));

    // 纯 BiDi 控制符经过清洗后应视为空并拒绝。
    let bidi_label = r#"{"result":{"items":[{"label":"\u202E"}]}}"#;
    let parsed = completion::parse_reply(bidi_label, &doc, (0, 0..0)).unwrap();
    assert_eq!(parsed.reply.items.len(), 0);
    assert_eq!(parsed.field, Some("label"));
    let bidi_notify = Json::object([
        ("method", Json::String("winc/notify".into())),
        (
            "params",
            Json::object([("message", Json::String("\u{202E}".into()))]),
        ),
    ]);
    assert!(matches!(
        messages::decode(bidi_notify.compact(), &workspace::Workspace::default()).inbound,
        messages::Inbound::Invalid(_)
    ));

    // scope: 无文件权限的插件不可见未命名缓冲区和外部路径。
    let root = Path::new("/work");
    assert!(!scope::untitled_permitted(&[]));
    assert!(scope::untitled_permitted(&[Permission::WorkspaceFiles]));
    assert_eq!(
        scope::path_visible(&[], (Some(root), None), Some(Path::new("/work/a.rs"))),
        None
    );
    assert_eq!(
        scope::path_visible(
            &[Permission::WorkspaceFiles],
            (Some(root), None),
            Some(Path::new("/work/a.rs"))
        ),
        Some(Path::new("/work/a.rs"))
    );
    assert_eq!(
        scope::path_visible(
            &[Permission::WorkspaceFiles],
            (Some(root), None),
            Some(Path::new("/etc/passwd"))
        ),
        None
    );

    // ReplyQueue: 超过 REPLY_BYTES 的后续普通 Ok 应答被降级为 BUSY，page_save、writeFile 与首条保留。
    let queue = ReplyQueue::default();
    let make = |token, page_save, method, len| Reply {
        page_save,
        token,
        generation: 1,
        receipt: Receipt::default(),
        id: Json::Number(token as f64),
        method,
        result: Ok(Payload::File(Json::object([(
            "text",
            Json::String("a".repeat(len)),
        )]))),
    };
    queue.push(make(1, false, "winc/readFile", REPLY_BYTES / 2));
    queue.push(make(2, false, "winc/readFile", REPLY_BYTES));
    queue.push(make(3, true, "winc/readFile", REPLY_BYTES));
    queue.push(make(4, false, "winc/writeFile", 16));
    let done = queue.queue.lock().unwrap();
    assert!(done[0].result.is_ok());
    assert!(matches!(&done[1].result, Err((code, _)) if *code == BUSY));
    assert!(done[2].result.is_ok());
    assert!(done[3].result.is_ok());

    // targets::opened_params_for: 对无权限的越界预览源文档脱敏 path/remote。
    let mut pages = crate::app::plugins::pages::PluginPages::default();
    let tab = DocumentId(42);
    pages.register_tab(tab, "demo.plugin", "preview", None);
    let page = pages.get_mut(tab).unwrap();
    page.preview = Some(Box::new(crate::app::plugins::preview_pages::Source {
        doc: DocumentId(7),
        language: "markdown",
        path: Some(PathBuf::from("/etc/passwd")),
        revision: 3,
    }));
    let Json::Object(redacted) =
        targets::opened_params_for(page, &[Permission::WorkspaceFiles], (Some(root), None))
    else {
        panic!("expected object");
    };
    assert_eq!(redacted.get("path"), Some(&Json::Null));
    assert_eq!(redacted.get("remote"), Some(&Json::Null));
    page.preview.as_mut().unwrap().path = Some(PathBuf::from("/work/notes.md"));
    let Json::Object(visible) =
        targets::opened_params_for(page, &[Permission::WorkspaceFiles], (Some(root), None))
    else {
        panic!("expected object");
    };
    assert_eq!(
        visible.get("path"),
        Some(&Json::String("/work/notes.md".into()))
    );
}
