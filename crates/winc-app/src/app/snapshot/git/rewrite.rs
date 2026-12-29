//! 日志里提交菜单上改写历史的操作的测试：编辑提交说明、删除提交、撤销提交、推送此前所有提交。

use crate::app::input::context_menu::{MenuCommand, MenuTarget};

use super::rebase::{four_commits, rev, subjects};
use super::*;

/// 按住 `Shift` 选中连续的几个提交，压缩成一个：说明预填它们的说明（从早到晚），编辑后变基，
/// 之后的提交保留；不连续的提交不压缩；`⌘` 单击拆开选中的一段后，它不再是一段。
#[test]
fn squashing_selected_commits_folds_them_into_one() {
    use crate::app::git::log::LogTarget;
    let Some((mut app, dir)) = four_commits("rewrite-squash-range") else {
        return;
    };
    app.run_action(Action::GitShowLog);
    paint(&mut app);
    let row = |app: &App, subject: &str| {
        let view = app.editor.active().unwrap().log.as_deref().unwrap();
        view.commits
            .iter()
            .position(|c| c.subject == subject)
            .unwrap()
    };
    app.press_log(LogTarget::Row(row(&app, "c")));
    app.pointer.modifiers = ModifiersState::SHIFT;
    app.press_log(LogTarget::Row(row(&app, "b")));
    app.pointer.modifiers = ModifiersState::empty();
    let oids = vec![rev(&dir, "HEAD~1"), rev(&dir, "HEAD~2")];
    let at = app
        .hits
        .log
        .iter()
        .find(|(_, t)| *t == LogTarget::Row(row(&app, "b")));
    let at = at.map(|(r, _)| (r.x + 10.0, r.y + 5.0)).unwrap();
    assert_eq!(app.log_range_context_target(at.0, at.1), Some(oids.clone()));
    app.open_context_menu(MenuTarget::LogCommits(oids), (0.0, 0.0));
    let menu = [
        (MenuCommand::LogCherryPick, false),
        (MenuCommand::LogSquashCommits, true),
        (MenuCommand::LogDropCommit, true),
        (MenuCommand::LogCompareCommits, true),
    ];
    assert_eq!(menu_commands(&app), menu);
    app.run_menu_command(MenuCommand::LogSquashCommits);
    paint(&mut app);
    let dialog = app.overlays.form_dialog.as_ref().unwrap();
    assert_eq!(dialog.name.text(), "b\n\nc");

    app.overlays
        .form_dialog
        .as_mut()
        .unwrap()
        .name
        .set_text("b 和 c");
    assert!(app.dialog_key(&Key::Named(NamedKey::Enter), "", true));
    assert_eq!(subjects(&dir), ["d", "b 和 c", "a"]);
    assert!(dir.join("b.txt").exists() && dir.join("c.txt").exists());

    // 非连续提交也可以压缩：将 `d` 与 `a` 合并到最早提交位置，`b 和 c` 保持在其后重新应用。
    app.start_squash_commits(vec![rev(&dir, "HEAD"), rev(&dir, "HEAD~2")]);
    paint(&mut app);
    let dialog = app.overlays.form_dialog.as_ref().unwrap();
    assert_eq!(dialog.name.text(), "a\n\nd");
    app.overlays
        .form_dialog
        .as_mut()
        .unwrap()
        .name
        .set_text("a 和 d");
    assert!(app.dialog_key(&Key::Named(NamedKey::Enter), "", true));
    assert_eq!(subjects(&dir), ["b 和 c", "a 和 d"]);
    assert!(dir.join("a.txt").exists() && dir.join("d.txt").exists());

    let range = |app: &App| app.log_view().and_then(|v| v.selected_range());
    app.press_log(LogTarget::Row(row(&app, "b 和 c")));
    app.pointer.modifiers = ModifiersState::SHIFT;
    app.press_log(LogTarget::Row(row(&app, "a 和 d")));
    assert!(range(&app).is_some());
    app.pointer.modifiers = command_modifiers();
    app.press_log(LogTarget::Row(row(&app, "b 和 c")));
    app.pointer.modifiers = ModifiersState::empty();
    assert_eq!(range(&app), None);
}

#[test]
fn dropping_multiple_non_consecutive_commits_keeps_the_rest() {
    let Some((mut app, dir)) = four_commits("rewrite-drop-multi") else {
        return;
    };
    app.run_action(Action::GitShowLog);
    paint(&mut app);
    // 间隔选中 `d`（HEAD）和 `b`（HEAD~2）批量删除，保留 `c` 和 `a`。
    let oids = vec![rev(&dir, "HEAD"), rev(&dir, "HEAD~2")];
    app.open_context_menu(MenuTarget::LogCommits(oids), (0.0, 0.0));
    app.run_menu_command(MenuCommand::LogDropCommit);
    assert_eq!(subjects(&dir), ["c", "a"]);
    assert!(!dir.join("d.txt").exists() && !dir.join("b.txt").exists());
    assert!(dir.join("c.txt").exists() && dir.join("a.txt").exists());
}
