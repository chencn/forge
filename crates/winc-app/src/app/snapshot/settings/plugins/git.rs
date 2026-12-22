//! 从 Git 地址安装与更新插件的流程、状态记录、清理和界面截图测试。

use std::sync::Arc;

use winc_backend::fs;
use winc_editor::format::Cancel;
use winc_editor::git::Git;

use super::*;
use crate::app::plugins::PluginCatalog;

pub(super) fn local_git() -> Option<Git> {
    Git::find(&winc_editor::shell::Shell::with_vars(
        std::env::vars_os().collect(),
    ))
    .ok()
}

pub(super) fn file_url(path: &Path) -> String {
    if cfg!(windows) {
        format!("file:///{}", path.to_string_lossy().replace('\\', "/"))
    } else {
        format!("file://{}", path.display())
    }
}

pub(super) fn git_commit_all(git: &Git, repo: &Path, message: &str) -> String {
    git.operate(repo, &["add", "--all"]).unwrap();
    git.operate(
        repo,
        &[
            "-c",
            "maintenance.auto=false",
            "-c",
            "gc.auto=0",
            "-c",
            "user.name=tester",
            "-c",
            "user.email=tester@example.com",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-m",
            message,
        ],
    )
    .unwrap();
    git.branches(repo, &Cancel::default())
        .unwrap()
        .into_iter()
        .find(|branch| branch.current && !branch.remote)
        .unwrap()
        .oid
}

pub(super) fn init_repo(git: &Git, repo: &Path) {
    fs::create_dir_all(repo).unwrap();
    git.init(repo).unwrap();
}

pub(super) fn write_manifest(dir: &Path, id: &str, name: &str, version: &str) {
    fs::create_dir_all(dir).unwrap();
    let json = format!(r#"{{"id":"{id}","name":"{name}","version":"{version}","winc":">=0.2.0"}}"#);
    fs::write(dir.join("plugin.json"), json.as_bytes()).unwrap();
}

pub(super) fn temp_dirs(root: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .filter(|entry| {
            entry.kind.is_dir() && entry.name.to_string_lossy().starts_with("~winc-plugin-")
        })
        .map(|entry| entry.path())
        .collect()
}

pub(super) fn reload_plugins(app: &mut App, root: &Path) {
    app.receive_plugins(Some(Arc::new(PluginCatalog::load(
        root.to_path_buf(),
        &[],
        || true,
    ))));
}

pub(super) fn plugin_app(dir: &Path, root: &Path) -> App {
    let mut app = app_with(dir, false);
    app.config.plugins_enabled = Some(true);
    reload_plugins(&mut app, root);
    app
}

#[test]
fn update_all_updates_same_origin_plugins_and_keeps_enabled() {
    let Some(git) = local_git() else {
        return;
    };
    let dir = search_folder("plugin-git-update-all");
    let root = dir.join("plugins");
    let mut app = plugin_app(&dir, &root);
    app.use_local_plugin_git_for_test(git.clone());
    let ids = ["acme.first", "acme.second"];
    for id in ids {
        let repo = dir.join(id);
        init_repo(&git, &repo);
        write_manifest(&repo, id, id, "1.0.0");
        fs::write(repo.join("marker.txt"), b"v1").unwrap();
        git_commit_all(&git, &repo, "v1");
        app.open_plugin_git_dialog();
        app.run_plugin_git_local_for_test(&git, &file_url(&repo), None, Cancel::default());
    }
    for id in ids {
        let repo = dir.join(id);
        write_manifest(&repo, id, id, "2.0.0");
        fs::write(repo.join("marker.txt"), b"v2").unwrap();
        let commit = git_commit_all(&git, &repo, "v2");
        app.state.record_plugin_update(id, Ok(&commit));
    }
    // 开启第一个插件，验证全部更新无需逐个点击替换且保留已开启状态。
    app.state.approve_plugin("acme.first", "1.0.0", &[]);
    app.config
        .plugins_active
        .insert("acme.first".to_owned(), true);
    reload_plugins(&mut app, &root);
    assert_eq!(app.settings.listed.plugin_update_count(), 2);

    // 同源「全部更新」直接依次完成替换，不逐个弹出替换确认，且已开启的插件保持开启。
    app.update_all_plugins();
    assert!(app.overlays.alert.is_none());
    assert!(!app.plugin_update_all_running());
    let marker = |id: &str| fs::read_to_string(root.join(id).join("marker.txt")).unwrap();
    assert_eq!(marker("acme.first"), "v2");
    assert_eq!(marker("acme.second"), "v2");
    assert_eq!(app.state.plugin_update("acme.first"), None);
    assert_eq!(app.state.plugin_update("acme.second"), None);
    assert!(
        app.state
            .plugin_grants("acme.first", "2.0.0", &[])
            .is_some()
    );
    assert!(
        app.state
            .plugin_grants("acme.second", "2.0.0", &[])
            .is_none()
    );
    reload_plugins(&mut app, &root);
    assert_eq!(app.settings.listed.plugin_update_count(), 0);
    assert!(temp_dirs(&root).is_empty());
    delete_for_test(&dir).unwrap();
}
