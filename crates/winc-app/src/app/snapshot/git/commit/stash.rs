//! 提交视图中贮藏列表的测试。

use super::*;

#[test]
fn drop_all_stashes_confirms_the_list_and_leaves_a_new_stash() {
    let Some((mut app, root)) = git_app("git-drop-stashes", false) else {
        return;
    };
    let path = root.join("src/main.rs");
    let stash = |name: &str| {
        std::fs::write(&path, format!("{name}\n")).unwrap();
        git_in(&root, &["stash", "push", "-qm", name]);
    };
    for name in ["first", "second", "third"] {
        stash(name);
    }
    app.git_refresh();
    app.run_action(Action::ShowCommit);
    paint(&mut app);
    let (head, _) = app
        .hits
        .commit
        .iter()
        .find(|(_, target)| *target == CommitTarget::Stashes)
        .copied()
        .unwrap();
    app.on_mouse_move(head.x + 12.0, head.y + head.h / 2.0);
    paint(&mut app);
    let (button, _) = app
        .hits
        .commit
        .iter()
        .find(|(_, target)| *target == CommitTarget::StashDropAll)
        .copied()
        .unwrap();
    click(
        &mut app,
        (button.x + button.w / 2.0, button.y + button.h / 2.0),
    );
    assert_eq!(
        app.overlays.alert.as_ref().unwrap().message,
        winc_i18n::t!("git-stash-drop-all-confirm", count = 3)
    );

    git_in(&root, &["stash", "drop", "-q", "stash@{1}"]);
    stash("new");
    app.git_refresh();
    assert!(app.alert_key(&Key::Named(NamedKey::Enter), false));
    assert_eq!(app.git.stashes.len(), 1);
    assert!(app.git.stashes[0].message.ends_with("new"));

    app.confirm_drop_all_stashes();
    let other = search_folder("git-drop-stashes-other");
    assert!(make_repo(&other));
    let started = app.git.branch.started;
    app.git_set_root(Some(other));
    assert!(app.alert_key(&Key::Named(NamedKey::Enter), false));
    assert_eq!(app.git.branch.started, started);
    app.git_set_root(Some(root.clone()));
    assert_eq!(app.git.stashes.len(), 1);

    app.confirm_drop_all_stashes();
    assert!(app.alert_key(&Key::Named(NamedKey::Enter), false));
    assert!(app.git.stashes.is_empty());
}
