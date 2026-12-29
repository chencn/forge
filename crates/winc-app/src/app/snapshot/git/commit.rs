//! 提交视图的测试：改动列表、勾选、提交、菜单、提交信息、滚动与固定行、折叠。

use super::*;

use crate::app::SyncState;

mod actions;
mod checks;
mod compose;
mod others;
mod staging;
mod stash;
mod sync;

#[test]
fn focus_changes_opens_the_list_and_keeps_preview_navigation_there() {
    use crate::keymap::{Custom, KeyCode, Mods, Preset, Stroke, install};

    let Some((mut app, root)) = git_app("git-focus-changes", false) else {
        return;
    };
    assert!(app.run_action(Action::ShowCommit));
    app.edit_field(|field| field.insert("Draft message"));

    let [first, second] = app.commit_files().try_into().unwrap();
    app.open_path(&first);
    assert!(app.run_action(Action::GitShowChanges));
    app.set_sidebar(false);
    install(Preset::Idea, &Custom::default());
    let key = Stroke {
        key: KeyCode::Char('0'),
        mods: if cfg!(target_os = "macos") {
            Mods::META
        } else {
            Mods::ALT
        },
    };
    assert!(app.on_shortcut(key));
    assert!(app.commit_shown());
    assert_eq!(app.focus, Focus::CommitList);
    assert_eq!(app.git.commit.selected.as_ref(), Some(&first));

    app.commit_list_key(&Key::Named(NamedKey::ArrowDown));
    assert_eq!(app.focus, Focus::CommitList);
    // 未跟踪的文件在预览标签中打开文件本身。
    let doc = app.editor.active().unwrap();
    assert!(doc.diff.is_none());
    assert_eq!(doc.path.as_deref(), Some(second.as_path()));
    assert_eq!(app.preview_index(), app.editor.active);

    app.commit_list_key(&Key::Named(NamedKey::Tab));
    assert_eq!(app.focus, Focus::CommitMessage);
    assert_eq!(app.git.commit.message.text(), "Draft message");
    assert!(app.commit_message_key(&Key::Named(NamedKey::Tab), false, false));
    assert_eq!(app.focus, Focus::CommitList);
    assert_eq!(app.git.commit.selected.as_ref(), Some(&second));
    std::fs::remove_dir_all(root).unwrap();
}

/// 截图：提交视图，深浅两套配色。
#[test]
#[ignore]
fn shoot_commit_view() {
    for dark in [false, true] {
        let dir = search_folder(if dark { "commit-dark" } else { "commit-light" });
        if !long_repo(&dir) {
            return;
        }
        std::fs::write(dir.join("src/config.rs"), "pub struct Config;\n").unwrap();
        std::fs::create_dir_all(dir.join("docs")).unwrap();
        std::fs::write(dir.join("docs/notes.md"), "# notes\n").unwrap();
        std::fs::create_dir_all(dir.join("src/core/model")).unwrap();
        std::fs::write(dir.join("src/core/model/user.rs"), "pub struct User;\n").unwrap();
        std::fs::write(dir.join("src/core/model/order.rs"), "pub struct Order;\n").unwrap();
        let mut app = app_with(&dir, dark);
        app.settings_toggle(Setting::GitModule);
        app.run_action(Action::ShowCommit);
        app.edit_field(|f| f.insert("修复配置读取\n\n启动时配置文件不存在不再错误，改用默认值。"));
        // 选中 `src/main.rs`：列表中高亮，右侧预览该文件的差异。
        let main = app.editor.root().unwrap().join("src/main.rs");
        let index = app
            .git
            .status
            .as_ref()
            .unwrap()
            .entries
            .iter()
            .position(|e| e.path == main);
        paint(&mut app);
        app.press_commit(CommitTarget::File(index.unwrap()));
        app.focus = Focus::CommitMessage;
        // 鼠标停在标题行的「Git 日志」按钮上，提示已显示。
        let log = app.commit_parts().tools[0].0;
        app.on_mouse_move(log.x + 4.0, log.y + 4.0);
        app.overlays.tooltip.since = Some(
            std::time::Instant::now()
                - crate::theme::TOOLTIP_DELAY
                - crate::app::animation::TOOLTIP_FADE,
        );
        shoot(&mut app, if dark { "commit-dark" } else { "commit-light" });
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn clicks_on_rows_drawn_before_a_refresh_are_ignored() {
    let Some((mut app, root)) = git_app("git-stale-click", false) else {
        return;
    };
    app.run_action(Action::ShowCommit);
    paint(&mut app);
    let before = app
        .git
        .commit
        .checked(&app.git.status.as_ref().unwrap().entries[0]);
    // 状态在绘制以后刷新过：按上一帧记下的行号点，不处理。
    git_in(&root, &["add", "src/new.rs"]);
    app.git_refresh();
    app.press_commit(CommitTarget::Check(0));
    assert_eq!(
        app.git
            .commit
            .checked(&app.git.status.as_ref().unwrap().entries[0]),
        before
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// 组展开、收起的动画中后台刷新使改动变少：动画记录的行作废，按新的列表绘制，不越界（#1346）。
#[test]
fn a_refresh_during_a_fold_drops_the_outdated_rows() {
    use crate::app::animation::{Clock, TREE_ANIMATION};
    use crate::app::git::commit::CommitMotion;

    let Some((mut app, root)) = git_app("git-commit-fold-refresh", false) else {
        return;
    };
    let extra = ["f1.txt", "f2.txt", "f3.txt"].map(|name| root.join(name));
    for path in &extra {
        std::fs::write(path, "x\n").unwrap();
    }
    app.set_sidebar_view(SidebarView::Commit);
    app.git_refresh();
    paint(&mut app);
    // 测试中没有窗口，动画的时钟直接构造。
    let rows = app.commit_rows();
    app.git.commit.motion = Some(CommitMotion {
        version: app.commit_rows_version(),
        parent: 0,
        count: rows.len() - 1,
        expanding: true,
        clock: Clock::stopped(TREE_ANIMATION, TREE_ANIMATION / 2),
        rows,
    });
    for path in &extra {
        std::fs::remove_file(path).unwrap();
    }
    app.git_refresh();
    paint(&mut app);
    assert!(app.git.commit.motion.is_none());
}
