//! 代码插件的 `edit` 权限：经缓冲区写入工作区内的文件，以及撤销写入。

use std::time::Duration;

use winc_config::plugin::Permission;

use super::*;

/// 向插件 `acme.a` 的进程发出请求 `method`，返回 Winc 的应答。
fn call(app: &mut App, method: &str, params: Json) -> Json {
    app.code_message("acme.a", &request(text("call"), method, params));
    reply_to(app, "call", Duration::from_secs(10))
        .unwrap_or_else(|| panic!("等待 {method} 的应答超时"))
}

/// 返回 `winc/writeFile` 的参数：写入 `path`，内容为 `content`。
fn write(path: &Path, content: &str) -> Json {
    Json::object([
        ("path", text(&path.to_string_lossy())),
        ("text", text(content)),
    ])
}

/// 应答的错误码。
fn code(reply: &Json) -> Option<f64> {
    reply.get("error")?.get("code")?.as_number()
}

/// 打开插件可用的窗口，授予 `edit` 权限。
fn app_with_edit(dir: &Path) -> App {
    let mut app = app_with_plugin(dir);
    app.code_fake_grants("acme.a", &[Permission::Edit]);
    app.trash = |path| winc_backend::fs::remove_all(path);
    app
}

/// 写入只能落在工作区内：`..`、指向工作区之外的符号链接和绝对路径都被拒绝，目标不被改动，
/// `.git` 目录内的路径也被拒绝且不建立目录，工作区内的写入经缓冲区保存，缺失的目录随新文件一起
/// 建立。
#[cfg(unix)]
#[test]
fn writes_stay_inside_the_workspace() {
    let dir = sample_folder("settings-plugin-edit-scope");
    let outside = sample_folder("settings-plugin-edit-outside");
    std::os::unix::fs::symlink(&outside, dir.join("link")).unwrap();
    let mut app = app_with_edit(&dir);
    let name = outside.file_name().unwrap();
    let up = dir.join("..").join(name).join("short.rs");
    let escapes = [
        outside.join("short.rs"),
        up,
        dir.join("link/short.rs"),
        dir.join("link/new/made.rs"),
    ];
    for path in escapes {
        let reply = call(&mut app, "winc/writeFile", write(&path, "changed\n"));
        assert_eq!(code(&reply), Some(-32010.0), "{}", path.display());
    }
    let kept = "fn main() {\n    println!(\"hello\");\n}\n";
    assert_eq!(
        winc_backend::fs::read_to_string(outside.join("short.rs")).unwrap(),
        kept
    );
    assert!(!outside.join("new").exists());

    let hook = dir.join(".git/hooks/pre-commit");
    let reply = call(&mut app, "winc/writeFile", write(&hook, "#!/bin/sh\n"));
    assert_eq!(code(&reply), Some(-32010.0), "{}", hook.display());
    assert!(!dir.join(".git").exists());

    let file = dir.join("short.rs");
    let reply = call(&mut app, "winc/writeFile", write(&file, "fn main() {}\n"));
    assert_eq!(reply.get("result"), Some(&Json::object::<&str>([])));
    assert_eq!(
        winc_backend::fs::read_to_string(&file).unwrap(),
        "fn main() {}\n"
    );
    let doc = app
        .editor
        .documents
        .iter()
        .find(|d| d.path.as_deref() == Some(file.as_path()));
    assert!(doc.is_some_and(|doc| {
        !doc.is_dirty()
            && doc
                .text()
                .rope()
                .is_some_and(|rope| rope == "fn main() {}\n")
    }));

    let made = dir.join("deep/er/new.txt");
    let reply = call(&mut app, "winc/writeFile", write(&made, "new\n"));
    assert!(reply.get("result").is_some(), "{}", reply.compact());
    assert_eq!(winc_backend::fs::read_to_string(&made).unwrap(), "new\n");
    delete_for_test(&dir).unwrap();
    delete_for_test(&outside).unwrap();
}

/// 文件尚未建立基线时，也不能保存用户的草稿或用失败的写入污染缓冲区。
#[test]
fn first_write_preserves_local_and_external_edits() {
    let dir = sample_folder("settings-plugin-first-write");
    let file = dir.join("short.rs");
    let mut app = app_with_edit(&dir);
    app.open_path(&file);
    let original = winc_backend::fs::read_to_string(&file).unwrap();
    app.paste_text_as("draft".into(), true);
    let draft = format!("draft{original}");
    let reply = call(&mut app, "winc/writeFile", write(&file, &draft));
    assert_eq!(code(&reply), Some(-32002.0));
    assert!(app.editor.active().unwrap().is_dirty());
    assert_eq!(winc_backend::fs::read_to_string(&file).unwrap(), original);
    app.run(Command::Undo);
    winc_backend::fs::write(&file, b"external").unwrap();
    let reply = call(&mut app, "winc/writeFile", write(&file, "plugin"));
    assert_eq!(code(&reply), Some(-32002.0));
    let doc = app.editor.active().unwrap();
    assert!(!doc.is_dirty());
    assert_eq!(doc.text().rope().unwrap(), original.as_str());
    assert_eq!(winc_backend::fs::read_to_string(&file).unwrap(), "external");
    delete_for_test(&dir).unwrap();
}

/// 撤销写入把已有的文件恢复为首次写入前的内容，缓冲区与磁盘一致，写入时新建的文件被移除，
/// 之后不再有待审阅的文件。
#[test]
fn rejecting_restores_the_baselines() {
    let dir = sample_folder("settings-plugin-edit-reject");
    let mut app = app_with_edit(&dir);
    let file = dir.join("short.rs");
    let original = "one\r\ntwo\nthree\r\n";
    winc_backend::fs::write(&file, original.as_bytes()).unwrap();
    let made = dir.join("made/new.properties");
    let closed = dir.join("closed.txt");
    winc_backend::fs::write(&closed, b"\xef\xbb\xbfkeep\r\n").unwrap();
    for invalid in ["\u{feff}text", "a\0b"] {
        let reply = call(&mut app, "winc/writeFile", write(&made, invalid));
        assert_eq!(code(&reply), Some(-32012.0));
        assert!(!made.exists());
    }
    for (path, content) in [(&file, "one\n"), (&made, "key=\\u4F60\n"), (&file, "two\n")] {
        let reply = call(&mut app, "winc/writeFile", write(path, content));
        assert!(reply.get("result").is_some(), "{}", reply.compact());
    }
    let reply = call(&mut app, "winc/listChanges", Json::object::<&str>([]));
    let listed = reply.get("result").unwrap().get("changes").unwrap();
    assert_eq!(listed.as_array().map(<[Json]>::len), Some(2));
    let params = Json::object([("path", text(&file.to_string_lossy()))]);
    let reply = call(&mut app, "winc/getBaseline", params);
    assert_eq!(
        reply.get("result").unwrap().get("text"),
        Some(&text(original))
    );

    let index = app
        .editor
        .documents
        .iter()
        .position(|doc| doc.path.as_ref() == Some(&file))
        .unwrap();
    app.activate_tab(index);
    app.paste_text_as("temporary".into(), true);
    app.run(Command::Undo);
    assert!(!app.editor.active().unwrap().is_dirty());
    let reply = call(&mut app, "winc/writeFile", write(&closed, "changed"));
    assert!(reply.get("result").is_some());
    let id = app
        .editor
        .documents
        .iter()
        .find(|d| d.path.as_ref() == Some(&closed))
        .unwrap()
        .id;
    app.close_tabs(vec![id]);
    let reply = call(&mut app, "winc/rejectChanges", Json::object::<&str>([]));
    assert_eq!(
        reply.get("result"),
        Some(&Json::object::<&str>([])),
        "{}",
        reply.compact()
    );
    assert_eq!(winc_backend::fs::read_to_string(&file).unwrap(), original);
    let doc = app
        .editor
        .documents
        .iter()
        .find(|d| d.path.as_deref() == Some(file.as_path()));
    let same = doc.is_some_and(|doc| {
        !doc.is_dirty() && doc.text().rope().is_some_and(|rope| rope == original)
    });
    assert!(same);
    assert!(!made.exists());
    assert_eq!(
        winc_backend::fs::read_to_string(&closed).unwrap(),
        "\u{feff}keep\r\n"
    );
    assert!(
        app.editor
            .documents
            .iter()
            .all(|d| d.path.as_ref() != Some(&made) && d.path.as_ref() != Some(&closed))
    );
    let reply = call(&mut app, "winc/listChanges", Json::object::<&str>([]));
    let listed = reply.get("result").unwrap().get("changes").unwrap();
    assert_eq!(listed.as_array().map(<[Json]>::len), Some(0));
    delete_for_test(&dir).unwrap();
}

/// 一次撤销只处理未被改动的文件；冲突的缓冲区、磁盘内容和基线均须保留。
#[test]
fn rejecting_preserves_later_edits() {
    let dir = sample_folder("settings-plugin-edit-conflict");
    let mut app = app_with_edit(&dir);
    let existing = dir.join("short.rs");
    let made = dir.join("created.txt");
    let external = dir.join("external.txt");
    let clean = dir.join("clean.txt");
    let extra = dir.join("extra.txt");
    let locked = dir.join("locked.txt");
    for path in [&existing, &made, &external, &extra, &clean, &locked] {
        let reply = call(&mut app, "winc/writeFile", write(path, "plugin"));
        assert!(reply.get("result").is_some(), "{}", reply.compact());
    }
    for path in [&existing, &made] {
        let index = app
            .editor
            .documents
            .iter()
            .position(|d| d.path.as_ref() == Some(path))
            .unwrap();
        app.activate_tab(index);
        app.paste_text_as("MANUAL".into(), true);
    }
    app.editor
        .documents
        .iter_mut()
        .find(|doc| doc.path.as_ref() == Some(&locked))
        .unwrap()
        .set_locked(true);
    winc_backend::fs::write(&external, b"edited").unwrap();
    let reply = call(&mut app, "winc/rejectChanges", Json::object::<&str>([]));
    assert_eq!(code(&reply), Some(-32002.0));
    assert!(!clean.exists() && !extra.exists());
    assert_eq!(std::fs::read_to_string(&locked).unwrap(), "plugin");
    assert_eq!(
        winc_backend::fs::read_to_string(&external).unwrap(),
        "edited"
    );
    for path in [&existing, &made] {
        let doc = app
            .editor
            .documents
            .iter()
            .find(|d| d.path.as_ref() == Some(path))
            .unwrap();
        assert!(doc.is_dirty() && doc.text().rope().unwrap().to_string().contains("MANUAL"));
        assert_eq!(winc_backend::fs::read_to_string(path).unwrap(), "plugin");
    }
    let reply = call(&mut app, "winc/listChanges", Json::object::<&str>([]));
    assert_eq!(
        reply
            .get("result")
            .unwrap()
            .get("changes")
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
        4
    );
    delete_for_test(&dir).unwrap();
}

/// 关闭标签后撤销仍按首次写入前的编码、换行和 Unicode 转义原貌恢复字节。
#[test]
fn rejecting_closed_files_preserves_their_encoding() {
    let dir = sample_folder("settings-plugin-edit-encoding");
    let mut app = app_with_edit(&dir);
    let cases = [
        (
            "legacy.rs",
            b"\xd6\xd0\xce\xc4\xb2\xe2\xca\xd4\xce\xc4\xbc\xfe\n".as_slice(),
        ),
        ("unmarked.txt", b"a\0b\0c\0d\0e\0f\0g\0h\0\n\0".as_slice()),
        ("sample.properties", b"greeting=\\u4F60\\u597D\n".as_slice()),
        (
            "literal.properties",
            b"greeting=\\u4F60\\u597D\n".as_slice(),
        ),
    ];
    for (name, original) in cases {
        let path = dir.join(name);
        winc_backend::fs::write(&path, original).unwrap();
        if name == "literal.properties" {
            app.open_path(&path);
            let doc = app.editor.active_mut().unwrap();
            doc.reopen_with_encoding(winc_editor::Encoding::Utf8)
                .unwrap();
            assert_eq!(doc.text().rope().unwrap(), "greeting=\\u4F60\\u597D\n");
        }
        let reply = call(&mut app, "winc/writeFile", write(&path, "plugin ascii\n"));
        assert!(reply.get("result").is_some(), "{}", reply.compact());
        let id = app
            .editor
            .documents
            .iter()
            .find(|doc| doc.path.as_deref() == Some(path.as_path()))
            .unwrap()
            .id;
        app.close_tabs(vec![id]);
        let reply = call(&mut app, "winc/rejectChanges", Json::object::<&str>([]));
        assert_eq!(
            reply.get("result"),
            Some(&Json::object::<&str>([])),
            "{}",
            reply.compact()
        );
        assert_eq!(std::fs::read(&path).unwrap(), original, "{name}");
    }
    delete_for_test(&dir).unwrap();
}

/// 外部更换 `.properties` 的转义字节时，即使显示文字相同也不能覆盖外部版本。
#[test]
fn rejecting_properties_detects_external_encoding_changes() {
    let dir = sample_folder("settings-plugin-edit-properties-external");
    let path = dir.join("sample.properties");
    std::fs::write(&path, b"greeting=\\u4F60\n").unwrap();
    let mut app = app_with_edit(&dir);
    let reply = call(&mut app, "winc/writeFile", write(&path, "greeting=好\n"));
    assert!(reply.get("result").is_some(), "{}", reply.compact());
    let external = b"greeting=\\u597d\n";
    assert_eq!(std::fs::read(&path).unwrap(), b"greeting=\\u597D\n");
    std::fs::write(&path, external).unwrap();
    let reply = call(&mut app, "winc/rejectChanges", Json::object::<&str>([]));
    assert_eq!(code(&reply), Some(-32002.0), "{}", reply.compact());
    assert_eq!(std::fs::read(&path).unwrap(), external);
    delete_for_test(&dir).unwrap();
}

/// 通过符号链接打开工作区时，连续写入和撤销使用同一个真实文件身份。
#[cfg(unix)]
#[test]
fn writes_and_rejects_in_symlink_workspace() {
    let dir = sample_folder("settings-plugin-edit-symlink");
    let real = dir.join("real");
    let link = dir.join("link");
    std::fs::create_dir_all(&real).unwrap();
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let path = link.join("sample.txt");
    std::fs::write(&path, "original\n").unwrap();
    let mut app = app_with_edit(&link);
    assert!(
        call(&mut app, "winc/writeFile", write(&path, "first\n"))
            .get("result")
            .is_some()
    );
    assert!(
        call(
            &mut app,
            "winc/writeFile",
            write(&real.join("sample.txt"), "second\n")
        )
        .get("result")
        .is_some()
    );
    let reply = call(&mut app, "winc/rejectChanges", Json::object::<&str>([]));
    assert_eq!(
        reply.get("result"),
        Some(&Json::object::<&str>([])),
        "{}",
        reply.compact()
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "original\n");
    delete_for_test(&dir).unwrap();
}

/// 文件正由文件页面打开时，`edit` 写入与撤销均不得在后台另开文本标签或覆盖、删除页面文件；
/// 撤销新建文件时须关闭所有拆分窗格中的对应标签。
#[test]
fn edit_buffers_do_not_clobber_file_pages_and_close_created_across_panes() {
    let dir = sample_folder("settings-plugin-edit-file-page");
    let mut app = app_with_edit(&dir);
    app.code_fake_file_page("acme.viewer", "grid", &["*.csv"]);
    let csv = dir.join("table.csv");
    winc_backend::fs::write(&csv, b"a,b\n").unwrap();

    // 1. 先经 `edit` 写入（关闭文本标签后换成文件页面打开），再尝试写入或撤销均须返回 -32002。
    let created = dir.join("created.csv");
    assert!(
        call(&mut app, "winc/writeFile", write(&csv, "c,d\n"))
            .get("result")
            .is_some()
    );
    assert!(
        call(&mut app, "winc/writeFile", write(&created, "x,y\n"))
            .get("result")
            .is_some()
    );
    let ids: Vec<_> = app.editor.documents.iter().map(|d| d.id).collect();
    app.close_tabs(ids);
    app.open_path(&csv);
    let page_csv = app.editor.active().unwrap().id;
    assert!(app.plugin_page(page_csv).is_some());

    let reply = call(&mut app, "winc/writeFile", write(&csv, "overwritten\n"));
    assert_eq!(code(&reply), Some(-32002.0));
    assert_eq!(winc_backend::fs::read_to_string(&csv).unwrap(), "c,d\n");
    assert!(
        !app.editor
            .documents
            .iter()
            .any(|d| d.path.as_deref() == Some(csv.as_path()))
    );

    app.open_path(&created);
    let page_created = app.editor.active().unwrap().id;
    assert!(app.plugin_page(page_created).is_some());
    let reply = call(&mut app, "winc/rejectChanges", Json::object::<&str>([]));
    assert_eq!(code(&reply), Some(-32002.0));
    assert!(created.exists());
    assert_eq!(winc_backend::fs::read_to_string(&csv).unwrap(), "c,d\n");

    // 2. 新建的普通文本文件在多个窗格打开时，撤销写入会将其从所有窗格中彻底关闭。
    let split_file = dir.join("split_created.txt");
    assert!(
        call(&mut app, "winc/writeFile", write(&split_file, "hello\n"))
            .get("result")
            .is_some()
    );
    let split_index = app
        .editor
        .documents
        .iter()
        .position(|d| d.path.as_ref() == Some(&split_file))
        .unwrap();
    let split_id = app.editor.documents[split_index].id;
    app.activate_tab(split_index);
    app.split_editor(winc_editor::panes::Axis::Row);
    assert!(app.editor.panes.elsewhere(split_id));

    let only_split = Json::object([(
        "paths",
        Json::Array(vec![text(&split_file.to_string_lossy())]),
    )]);
    let reply = call(&mut app, "winc/rejectChanges", only_split);
    assert_eq!(reply.get("result"), Some(&Json::object::<&str>([])));
    assert!(!split_file.exists());
    assert!(app.editor.document(split_id).is_none());
    assert!(!app.editor.panes.elsewhere(split_id));

    delete_for_test(&dir).unwrap();
}
