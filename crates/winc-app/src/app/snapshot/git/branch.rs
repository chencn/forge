//! 分支菜单与新建分支对话框的测试：新建、切换、推送、删除，以及远程分支与提交并推送。

use super::*;

/// 分支选择器测试用的仓库：`feature/login`、`feature/search`、`fix/one` 三个分支，当前在 `main`。
fn picker_repo(name: &str, dark: bool) -> Option<(App, PathBuf)> {
    let (mut app, root) = git_app_in(name, false, dark)?;
    git_in(&root, &["add", "-A"]);
    git_in(&root, &["commit", "-q", "-m", "all"]);
    for branch in ["feature/login", "feature/search", "fix/one"] {
        git_in(&root, &["branch", branch]);
    }
    app.git_refresh();
    app.run_action(Action::ShowCommit);
    paint(&mut app);
    Some((app, root))
}

/// 只有未跟踪的文件阻止切换：选分支时不询问，切换后文件内容在储藏里，并提示无法应用。
#[test]
fn an_untracked_file_in_the_way_is_stashed_and_reported() {
    let Some((mut app, root)) = picker_repo("git-carry-untracked", false) else {
        return;
    };
    let file = root.join("new.txt");
    git_in(&root, &["switch", "-q", "-c", "other"]);
    std::fs::write(&file, "theirs\n").unwrap();
    git_in(&root, &["add", "-A"]);
    git_in(&root, &["commit", "-q", "-m", "other"]);
    git_in(&root, &["switch", "-q", "main"]);
    std::fs::write(&file, "mine\n").unwrap();
    app.git_refresh();
    let other = (app.git.branches.iter())
        .find(|b| b.name == "other")
        .unwrap()
        .clone();

    let other = (app.git.branches.iter()).position(|b| b.name == other.name);
    app.pick_branch(other.unwrap());
    app.git_refresh();
    let current = app.git.branches.iter().find(|b| b.current).unwrap();
    assert_eq!(current.name, "other");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "theirs\n");
    assert_eq!(app.git.stashes.len(), 1, "无法恢复的内容保留在储藏里");
    // 工作区没有冲突标记，提示不能说有。
    let conflict = winc_i18n::t!("git-switch-carry-conflict", branch = "other");
    assert_ne!(app.notices.text(), Some(conflict.as_str()));
    assert!(!app.notices.is_empty());
    let _ = std::fs::remove_dir_all(&root);
}

/// 储藏并签出失败时把更改恢复回来，错误里写明。
#[test]
fn a_failed_switch_restores_the_stashed_changes() {
    let Some((mut app, root)) = picker_repo("git-stash-restore", false) else {
        return;
    };
    let file = root.join("a.txt");
    std::fs::write(&file, "changed\n").unwrap();
    app.git_refresh();
    let changed = app.git.status.as_ref().unwrap().entries.len();
    assert!(changed > 0);
    let mut missing = (app.git.branches.iter())
        .find(|b| b.name == "fix/one")
        .unwrap()
        .clone();
    missing.name = "no-such-branch".to_owned();
    app.stash_then_checkout(missing);
    app.git_refresh();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "changed\n");
    assert!(app.git.stashes.is_empty());
    assert_eq!(app.git.status.as_ref().unwrap().entries.len(), changed);
    let _ = std::fs::remove_dir_all(&root);
}

/// 储藏并签出时没有可储藏的内容、签出又失败：原有的储藏不动。
#[test]
fn a_failed_switch_with_nothing_to_stash_keeps_old_stashes() {
    let Some((mut app, root)) = picker_repo("git-stash-clean", false) else {
        return;
    };
    let file = root.join("a.txt");
    let committed = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, "kept\n").unwrap();
    git_in(&root, &["stash", "push", "-q", "--include-untracked"]);
    app.git_refresh();
    let mut missing = (app.git.branches.iter())
        .find(|b| b.name == "fix/one")
        .unwrap()
        .clone();
    missing.name = "no-such-branch".to_owned();
    app.stash_then_checkout(missing);
    app.git_refresh();
    assert_eq!(app.git.stashes.len(), 1);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), committed);
    let _ = std::fs::remove_dir_all(&root);
}

/// 异步推送预览稍后打开对话框时仍带上选定的本地源分支，不会退回当前分支 / `HEAD`。
/// 分支菜单里推送其他分支：确认框以该分支为源、目标是它的上游，确认后推的是它，不是 `HEAD`；
/// 没有上游的分支发布到同名的分支并设为上游，即使没有新的提交。
#[test]
fn pushing_another_branch_pushes_that_branch() {
    use crate::app::git::branch::BranchOp;
    use crate::app::git::commit::PushIntent;
    use crate::app::git::form::{Direction, FormKind, PushSource};
    use crate::app::input::context_menu::MenuCommand;
    use winc_layout::DialogPart;

    let Some((mut app, root)) = git_app("git-push-other-branch", false) else {
        return;
    };
    git_in(&root, &["add", "-A"]);
    git_in(&root, &["commit", "-q", "-m", "base"]);
    let remote = root.with_extension("remote.git");
    let _ = std::fs::remove_dir_all(&remote);
    git_in(
        root.parent().unwrap(),
        &["init", "-q", "--bare", remote.to_str().unwrap()],
    );
    git_in(
        &root,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    git_in(&root, &["push", "-u", "-q", "origin", "HEAD:main"]);
    git_in(&root, &["branch", "fresh"]);
    git_in(&root, &["switch", "-q", "-c", "feature"]);
    git_in(&root, &["push", "-u", "-q", "origin", "HEAD:feature"]);
    git_in(
        &root,
        &["commit", "-q", "--allow-empty", "-m", "feature tip"],
    );
    git_in(&root, &["switch", "-q", "main"]);
    git_in(&root, &["commit", "-q", "--allow-empty", "-m", "on main"]);
    let rev = |dir: &Path, name: &str| {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["rev-parse", "--verify", "-q", name])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    };
    let push = |app: &mut App, name: &str| {
        app.git_refresh();
        let index = (app.git.branches.iter())
            .position(|b| b.name == name && !b.remote)
            .unwrap();
        choose_in_branch_menu(app, MenuCommand::GitBranch(BranchOp::Push, index));
        paint(app);
    };

    push(&mut app, "feature");
    let dialog = app.overlays.form_dialog.as_ref().unwrap();
    let FormKind::Transfer(form) = &dialog.kind else {
        panic!("{:?}", dialog.kind);
    };
    assert_eq!(form.source, PushSource::Branch("feature".into()));
    assert_eq!(form.branch, "feature");
    let target = (form.remote.as_str(), form.target.as_str());
    assert_eq!(target, ("origin", "feature"));
    assert_eq!(form.commits.as_ref().unwrap().subjects, ["feature tip"]);
    // 与推送当前分支相同，可以勾选「不再询问」。
    let options = app.dialog_layout().options;
    assert!(
        options
            .iter()
            .any(|(part, _)| *part == DialogPart::NewWindow)
    );
    press_alert(&mut app, 0);
    assert_eq!(rev(&remote, "refs/heads/feature"), rev(&root, "feature"));

    push(&mut app, "fresh");
    let dialog = app.overlays.form_dialog.as_ref().unwrap();
    let FormKind::Transfer(form) = &dialog.kind else {
        panic!("{:?}", dialog.kind);
    };
    let publish = Direction::Push(PushIntent::Publish("origin".into()));
    assert_eq!(form.direction, publish);
    assert_eq!(form.target, "fresh");
    press_alert(&mut app, 0);
    assert_eq!(rev(&remote, "refs/heads/fresh"), rev(&root, "fresh"));
    assert_eq!(rev(&root, "fresh@{upstream}"), rev(&root, "fresh"));
    let _ = std::fs::remove_dir_all(&remote);
    let _ = std::fs::remove_dir_all(&root);
}

/// 本地与远程分支的删除：只有同名且跟踪它的一对可以勾选一并删除；从远程主分支新建的分支以主
/// 分支为上游，删它时不提供删除主分支。未完全合并的二次确认沿用第一次的勾选。
#[test]
fn deleting_a_branch_can_take_its_same_named_pair() {
    use crate::app::git::branch::BranchOp;
    use crate::app::input::context_menu::MenuCommand;

    let Some((mut app, root)) = git_app("git-delete-branch-pair", false) else {
        return;
    };
    let remote = root.with_extension("remote.git");
    let _ = std::fs::remove_dir_all(&remote);
    git_in(
        root.parent().unwrap(),
        &["init", "-q", "--bare", remote.to_str().unwrap()],
    );
    git_in(&root, &["add", "."]);
    git_in(&root, &["commit", "-q", "-m", "second"]);
    git_in(
        &root,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    git_in(&root, &["push", "-q", "-u", "origin", "main"]);
    git_in(&root, &["branch", "--track", "topic", "origin/main"]);
    git_in(&root, &["switch", "-q", "-c", "side"]);
    git_in(&root, &["push", "-q", "-u", "origin", "side"]);
    git_in(
        &root,
        &["commit", "-q", "--allow-empty", "-m", "local only"],
    );
    git_in(&root, &["switch", "-q", "main"]);
    app.git_refresh();

    let delete = |app: &mut App, name: &str| {
        let index = app
            .git
            .branches
            .iter()
            .position(|b| b.name == name)
            .unwrap();
        choose_in_branch_menu(app, MenuCommand::GitBranch(BranchOp::Delete, index));
    };
    let offers_pair = |app: &mut App| {
        let offered = app.overlays.alert.as_ref().unwrap().suppression.is_some();
        app.overlays.alert = None;
        offered
    };
    delete(&mut app, "topic");
    assert!(!offers_pair(&mut app));
    delete(&mut app, "origin/main");
    assert!(!offers_pair(&mut app));

    // `side` 有只在本地的提交：勾选一并删除后进入二次确认，两边都删掉。
    delete(&mut app, "side");
    app.overlays.alert.as_mut().unwrap().checked = true;
    press_alert(&mut app, 0);
    press_alert(&mut app, 0);
    let names: Vec<_> = app.git.branches.iter().map(|b| b.name.as_str()).collect();
    assert!(
        !names.contains(&"side") && !names.contains(&"origin/side"),
        "{names:?}"
    );

    // 从远程一侧删除，不勾选时本地分支保留。
    git_in(&root, &["branch", "feat"]);
    git_in(&root, &["push", "-q", "-u", "origin", "feat"]);
    app.git_refresh();
    delete(&mut app, "origin/feat");
    assert!(app.overlays.alert.as_ref().unwrap().suppression.is_some());
    press_alert(&mut app, 0);
    let names: Vec<_> = app.git.branches.iter().map(|b| b.name.as_str()).collect();
    assert!(
        names.contains(&"feat") && !names.contains(&"origin/feat"),
        "{names:?}"
    );
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&remote);
}

#[test]
fn push_dialog_branch_suggestions_respect_visibility_and_selection() {
    use crate::app::git::branch::BranchOp;
    use crate::app::input::context_menu::MenuCommand;
    use winit::keyboard::{Key, NamedKey};

    let Some((mut app, root)) = git_app("git-push-branch-suggestions", false) else {
        return;
    };
    let remote = root.with_extension("remote.git");
    let _ = std::fs::remove_dir_all(&remote);
    git_in(
        root.parent().unwrap(),
        &["init", "-q", "--bare", remote.to_str().unwrap()],
    );
    git_in(&root, &["add", "."]);
    git_in(&root, &["commit", "-q", "-m", "initial"]);
    git_in(
        &root,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    for branch in ["feat/find-word", "fix/find-and-push", "fix/find-history"] {
        git_in(&root, &["branch", branch]);
    }
    git_in(
        &root,
        &[
            "push",
            "-q",
            "-u",
            "origin",
            "main",
            "feat/find-word",
            "fix/find-and-push",
            "fix/find-history",
        ],
    );
    app.git_refresh();

    let main = app
        .git
        .branches
        .iter()
        .position(|b| b.name == "main" && !b.remote)
        .unwrap();
    choose_in_branch_menu(&mut app, MenuCommand::GitBranch(BranchOp::Push, main));
    paint(&mut app);

    let trigger = |app: &mut App, text: &str| {
        let dialog = app.overlays.form_dialog.as_mut().unwrap();
        dialog.name.set_text(text);
        app.suggest_branches();
        for _ in 0..100 {
            app.handle_event(UserEvent::GitStatus);
            if app
                .branch_suggestions()
                .is_some_and(|list| !list.hits().is_empty())
            {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        paint(app);
    };

    // 可见时支持方向键选中与回车回填。
    trigger(&mut app, "find");
    assert!(
        app.branch_suggestions()
            .is_some_and(|list| list.rows > 0 && list.hits().len() >= 3)
    );
    let expected = app.branch_suggestions().unwrap().name(0).to_owned();
    assert!(app.branch_suggestion_key(&Key::Named(NamedKey::ArrowDown)));
    assert!(app.branch_suggestion_key(&Key::Named(NamedKey::Enter)));
    assert_eq!(
        app.overlays.form_dialog.as_ref().unwrap().name.text(),
        expected
    );
    assert!(app.branch_suggestions().is_none());

    // 未选中候选项时按 Enter 不拦截，保留用户自己输入的新分支名。
    trigger(&mut app, "find");
    assert!(!app.branch_suggestion_key(&Key::Named(NamedKey::Enter)));
    assert_eq!(
        app.overlays.form_dialog.as_ref().unwrap().name.text(),
        "find"
    );

    // 窗口过窄导致候选列表放不下（rows == 0）时，不静默选中也不吞掉 Escape。
    app.frame.renderer = Some(offscreen(&app, (100.0, 120.0), SCALE));
    app.relayout();
    trigger(&mut app, "find");
    let list = app.branch_suggestions().unwrap();
    assert_eq!(list.rows, 0);
    assert_eq!(list.card, Rect::default());
    assert!(!app.branch_suggestion_key(&Key::Named(NamedKey::ArrowDown)));
    assert_eq!(app.branch_suggestions().unwrap().selected, None);
    assert!(!app.branch_suggestion_key(&Key::Named(NamedKey::Escape)));
    assert!(!app.branch_suggestion_key(&Key::Named(NamedKey::Enter)));

    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&remote);
}
