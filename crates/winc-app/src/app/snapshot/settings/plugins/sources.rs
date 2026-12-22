//! 一个来源中有多个插件：选择对话框、依次安装、Git 来源的子目录记录、按仓库检查与更新。

use std::sync::Mutex;
use std::time::SystemTime;

use winc_backend::fs;
use winc_config::PluginSource;
use winc_editor::format::Cancel;
use winit::keyboard::{Key, NamedKey};

use super::git::{
    file_url, git_commit_all, init_repo, local_git, plugin_app, reload_plugins, temp_dirs,
    write_manifest,
};
use super::*;

fn write_plugin(dir: &Path, id: &str, version: &str) {
    write_manifest(dir, id, id, version);
    fs::write(dir.join("marker.txt"), version.as_bytes()).unwrap();
}

fn marker(root: &Path, id: &str) -> String {
    fs::read_to_string(root.join(id).join("marker.txt")).unwrap()
}

fn recorded(app: &App, id: &str) -> PluginSource {
    app.state.plugin_source(id).cloned().unwrap()
}

/// 选择对话框中各行的标题、说明、是否勾选与是否不能勾选。
fn rows(app: &App) -> Vec<(String, String, bool, bool)> {
    let dialog = app.overlays.plugin_input.as_ref().unwrap();
    dialog
        .fields
        .iter()
        .map(|field| {
            let spec = &field.spec;
            (
                spec.title.clone(),
                spec.description.clone(),
                field.checked,
                field.disabled,
            )
        })
        .collect()
}

#[test]
fn plugins_from_one_repo_check_once_update_by_path_and_keep_each_record() {
    let Some(git) = local_git() else {
        return;
    };
    let dir = search_folder("plugin-git-several-update");
    let root = dir.join("plugins");
    let mut app = plugin_app(&dir, &root);
    app.use_local_plugin_git_for_test(git.clone());
    let repo = dir.join("repo");
    init_repo(&git, &repo);
    write_plugin(&repo.join("plugins/a"), "acme.a", "1.0.0");
    write_plugin(&repo.join("plugins/b"), "acme.b", "1.0.0");
    git_commit_all(&git, &repo, "v1");
    let url = file_url(&repo);
    app.open_plugin_git_dialog();
    app.run_plugin_git_local_for_test(&git, &url, None, Cancel::default());
    app.submit_plugin_input();
    assert_eq!(marker(&root, "acme.b"), "1.0.0");
    assert_eq!(recorded(&app, "acme.a").path.as_deref(), Some("plugins/a"));
    // 两个插件来自同一仓库，检查更新时只读取一次远端提交号，两个插件都提示更新。
    write_plugin(&repo.join("plugins/a"), "acme.a", "2.0.0");
    write_plugin(&repo.join("plugins/b"), "acme.b", "2.0.0");
    let second = git_commit_all(&git, &repo, "v2");
    reload_plugins(&mut app, &root);
    let calls = Arc::new(Mutex::new(0));
    app.set_plugin_remote_head_for_test({
        let (calls, second) = (Arc::clone(&calls), second.clone());
        move |_| {
            *calls.lock().unwrap() += 1;
            Ok(second.clone())
        }
    });
    app.plugin_updates_page_opened_at(SystemTime::now());
    assert_eq!(*calls.lock().unwrap(), 1);
    assert_eq!(app.settings.listed.plugin_update_count(), 2);

    // 「全部更新」由一次克隆直接更新两个同源插件，无需逐个确认替换。
    app.update_all_plugins();
    assert!(app.overlays.alert.is_none());
    assert!(!app.plugin_update_all_running());
    assert_eq!(marker(&root, "acme.a"), "2.0.0");
    assert_eq!(marker(&root, "acme.b"), "2.0.0");
    assert!(temp_dirs(&root).is_empty());
    assert_eq!(recorded(&app, "acme.b").commit, second);
    assert_eq!(recorded(&app, "acme.b").path.as_deref(), Some("plugins/b"));

    // 插件移到仓库中的另一个子目录后，按标识找到它并记录新的子目录。
    fs::rename(repo.join("plugins/b"), repo.join("plugins/moved")).unwrap();
    write_plugin(&repo.join("plugins/moved"), "acme.b", "3.0.0");
    git_commit_all(&git, &repo, "move b");
    reload_plugins(&mut app, &root);
    app.update_plugin_from_git(&root.join("acme.b"));
    assert!(app.overlays.alert.is_none());
    assert_eq!(marker(&root, "acme.b"), "3.0.0");
    assert_eq!(
        recorded(&app, "acme.b").path.as_deref(),
        Some("plugins/moved")
    );

    // 没有子目录的旧记录同样可以更新，更新后记下子目录。
    app.state
        .set_plugin_source("acme.a", &url, &recorded(&app, "acme.a").commit, None);
    write_plugin(&repo.join("plugins/a"), "acme.a", "3.0.0");
    git_commit_all(&git, &repo, "a 3");
    reload_plugins(&mut app, &root);
    app.update_plugin_from_git(&root.join("acme.a"));
    assert!(app.overlays.alert.is_none());
    assert_eq!(marker(&root, "acme.a"), "3.0.0");
    assert_eq!(recorded(&app, "acme.a").path.as_deref(), Some("plugins/a"));

    // 仓库中已没有该插件时更新失败并说明原因。
    fs::remove_all(repo.join("plugins/a")).unwrap();
    git_commit_all(&git, &repo, "drop a");
    app.update_plugin_from_git(&root.join("acme.a"));
    let missing = t!("settings-plugin-git-missing", id = "acme.a");
    let dialog = app.overlays.form_dialog.as_ref().unwrap();
    assert_eq!(dialog.error.as_deref(), Some(missing.as_str()));
    app.close_form_dialog();
    assert!(temp_dirs(&root).is_empty());

    // 上游把已记录的插件目录替换成符号链接时，不读取或安装链接目标。
    #[cfg(unix)]
    {
        let outside = dir.join("outside");
        write_plugin(&outside, "acme.b", "4.0.0");
        fs::remove_all(repo.join("plugins/moved")).unwrap();
        std::os::unix::fs::symlink(&outside, repo.join("plugins/moved")).unwrap();
        git_commit_all(&git, &repo, "replace plugin with symlink");
        app.update_plugin_from_git(&root.join("acme.b"));
        let dialog = app.overlays.form_dialog.as_ref().unwrap();
        let missing = t!("settings-plugin-git-missing", id = "acme.b");
        assert_eq!(dialog.error.as_deref(), Some(missing.as_str()));
        assert_eq!(marker(&root, "acme.b"), "3.0.0");
        app.close_form_dialog();
        assert!(temp_dirs(&root).is_empty());
    }

    // 移除一个插件只删除它自己的来源记录。
    app.remove_plugin(root.join("acme.a"));
    assert_eq!(app.state.plugin_source("acme.a"), None);
    assert!(app.state.plugin_source("acme.b").is_some());
    delete_for_test(&dir).unwrap();
}

#[test]
fn a_zip_with_two_plugin_folders_installs_both_and_a_duplicate_id_refuses_the_source() {
    let dir = search_folder("plugin-zip-several");
    let root = dir.join("plugins");
    let mut app = plugin_app(&dir, &root);
    let manifest =
        |id: &str| format!(r#"{{"id":"{id}","name":"{id}","version":"1.0.0","winc":">=0.2.0"}}"#);
    let (first, second) = (manifest("acme.za"), manifest("acme.zb"));

    // 两个插件位于仓库包装目录的 plugins/ 下，包中的仓库 README 和其他文件不解压。访达附带的 `__MACOSX`
    // 目录和 `._` 文件不影响查找，也不解压。
    let bytes = winc_preview::zip::write(&[
        ("bundle/README.md", b"readme", false),
        ("bundle/examples/plugin.json", first.as_bytes(), false),
        ("bundle/plugins/za/plugin.json", first.as_bytes(), false),
        ("bundle/plugins/za/marker.txt", b"za", false),
        ("bundle/plugins/za/._marker.txt", b"meta", false),
        ("bundle/plugins/zb/plugin.json", second.as_bytes(), false),
        ("__MACOSX/bundle/plugins/za/._plugin.json", b"meta", false),
    ])
    .unwrap();
    fs::write(dir.join("bundle.zip"), &bytes).unwrap();
    app.prepare_plugin(dir.join("bundle.zip"), true);
    assert_eq!(rows(&app).len(), 2);
    app.submit_plugin_input();
    assert_eq!(marker(&root, "acme.za"), "za");
    assert!(!root.join("acme.za/._marker.txt").exists());
    assert!(root.join("acme.zb/plugin.json").is_file());
    assert!(!root.join("acme.zb/marker.txt").exists());
    assert!(!root.join("examples").exists());

    // 两个插件使用同一标识时整个来源不能安装，提示中写明标识。
    let folder = dir.join("dup");
    write_manifest(&folder.join("x"), "acme.dup", "X", "1.0.0");
    write_manifest(&folder.join("y"), "acme.dup", "Y", "1.0.0");
    app.prepare_plugin(folder, false);
    assert!(app.overlays.plugin_input.is_none());
    let refused = t!("settings-plugin-source-duplicate", id = "acme.dup");
    assert_eq!(app.notices.take_text().as_deref(), Some(refused.as_str()));
    assert!(!root.join("acme.dup").exists());
    delete_for_test(&dir).unwrap();
}

#[test]
fn a_source_with_more_than_32_plugins_scrolls_installs_the_chosen_and_stops_past_64() {
    let dir = search_folder("plugin-many");
    let root = dir.join("plugins");
    let source = dir.join("many");
    let add = |numbers: std::ops::RangeInclusive<usize>| {
        for n in numbers {
            let (folder, name) = (format!("p{n:02}"), format!("Plugin {n:02}"));
            write_manifest(
                &source.join("plugins").join(&folder),
                &format!("acme.{folder}"),
                &name,
                "1.0.0",
            );
        }
    };
    add(1..=40);

    let mut dark = app_with(&dir, true);
    dark.config.plugins_enabled = Some(true);
    reload_plugins(&mut dark, &root);
    dark.prepare_plugin(source.clone(), false);
    assert_eq!(rows(&dark).len(), 40);
    shoot_if_asked(&mut dark, "settings-plugins-choose-many-dark");

    let mut app = plugin_app(&dir, &root);
    app.prepare_plugin(source.clone(), false);
    assert_eq!(rows(&app).len(), 40);
    shoot_if_asked(&mut app, "settings-plugins-choose-many");
    // 字段区在窗口内滚动，底部按钮始终在窗口之内。
    let layout = app.plugin_input_layout();
    let window = app.layout.window;
    assert!(layout.max_scroll > 0.0);
    assert!(layout.card.y >= window.y && layout.card.bottom() <= window.bottom());
    assert!(layout.confirm.y >= layout.viewport.bottom());

    // 用下方向键移到最后一行时字段区随之滚动，空格取消勾选。
    for _ in 0..40 {
        app.plugin_input_key(&Key::Named(NamedKey::ArrowDown));
    }
    let layout = app.plugin_input_layout();
    let last = layout.rows[39].bounds;
    assert!(last.y >= layout.viewport.y && last.bottom() <= layout.viewport.bottom());
    app.plugin_input_key(&Key::Named(NamedKey::Space));
    assert!(!rows(&app)[39].2);
    let dialog = app.overlays.plugin_input.as_ref().unwrap();
    assert_eq!(dialog.chosen_state(), Some(false));
    // 各行在 Tab 顺序中只占一项：从行上按 Tab 到「全选」，Shift+Tab 回到原来的行。
    app.plugin_input_key(&Key::Named(NamedKey::Tab));
    let focus = app.overlays.plugin_input.as_ref().unwrap().focus;
    assert_eq!(focus, crate::layout::PluginInputPart::Remember);
    app.pointer.modifiers = winit::keyboard::ModifiersState::SHIFT;
    app.plugin_input_key(&Key::Named(NamedKey::Tab));
    app.pointer.modifiers = winit::keyboard::ModifiersState::empty();
    let focus = app.overlays.plugin_input.as_ref().unwrap().focus;
    assert_eq!(focus, crate::layout::PluginInputPart::Field(39));

    // 滚轮回到顶部后点击第一行取消勾选，再点击「安装」。
    app.wheel_plugin_input(layout.max_scroll * 2.0);
    let layout = app.plugin_input_layout();
    assert_eq!(layout.rows[0].bounds.y, layout.viewport.y);
    let control = layout.rows[0].control;
    click(
        &mut app,
        (control.x + control.w / 2.0, control.y + control.h / 2.0),
    );
    assert!(!rows(&app)[0].2);
    let confirm = app.plugin_input_layout().confirm;
    click(
        &mut app,
        (confirm.x + confirm.w / 2.0, confirm.y + confirm.h / 2.0),
    );
    assert!(app.overlays.plugin_input.is_none());
    for (id, installed) in [("p01", false), ("p02", true), ("p39", true), ("p40", false)] {
        let manifest = root.join(format!("acme.{id}/plugin.json"));
        assert_eq!(manifest.is_file(), installed, "{id}");
    }

    // 64 个插件仍然列出，超过 64 个时整个来源不能安装。
    add(41..=64);
    app.prepare_plugin(source.clone(), false);
    assert_eq!(rows(&app).len(), 64);
    app.close_plugin_input();
    add(65..=65);
    app.prepare_plugin(source, false);
    assert!(app.overlays.plugin_input.is_none());
    let refused = t!("settings-plugin-source-too-many", max = 64usize);
    assert_eq!(app.notices.take_text().as_deref(), Some(refused.as_str()));
    delete_for_test(&dir).unwrap();
}
