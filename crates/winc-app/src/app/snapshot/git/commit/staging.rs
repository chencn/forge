//! 暂存区视图的测试：各项的状态取自暂存区，提交取暂存区的内容。
//!
//! 按段、按行暂存的测试打开整体的差异（上次提交 ↔ 工作区，编辑区中「显示当前文件的改动」
//! 打开的就是它），勾选框显示各段在暂存区中的状态；从两组打开的分开显示的差异见 `split`。

use super::*;
use crate::app::git::Target;

/// 返回 `root` 中 `HEAD` 里的 `src/main.rs`。
fn head_main(root: &Path) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["show", "HEAD:src/main.rs"])
        .output()
        .unwrap();
    String::from_utf8(out.stdout).unwrap()
}

/// 返回 `root` 的暂存区相对 `HEAD` 的差异（`git diff --cached`）。
fn staged_diff(root: &Path) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["diff", "--cached"])
        .output()
        .unwrap();
    String::from_utf8(out.stdout).unwrap()
}

/// 返回文件 `path` 的勾选框状态（见 [`CommitState::file_state`]）。
fn file_state(app: &App, path: &Path) -> Option<bool> {
    let status = app.git.status.as_ref().unwrap();
    let entry = status.entries.iter().find(|e| e.path == path).unwrap();
    app.git.commit.file_state(entry)
}

/// 返回当前差异标签中各段改动的暂存状态。
fn picks(app: &App) -> Vec<winc_core::diff::Pick> {
    let view = app.editor.active().unwrap().diff.as_deref().unwrap();
    let entry = app.diff_entry(view).unwrap();
    app.git
        .commit
        .hunk_inclusions(entry, view, app.active_diff_kind())
}

/// 没有暂存任何内容时提交全部更改（含未跟踪的文件）：先询问，确认后暂存再提交；勾选「不再
/// 询问」后直接提交。「提交并推送」的确认框一并说明，不再询问第二次。
#[test]
fn nothing_staged_stages_everything_and_commits_after_asking() {
    let Some((mut app, root)) = git_app("git-commit-stage-all", false) else {
        return;
    };
    app.git.commit.set_staging(true);
    app.run_action(Action::ShowCommit);
    paint(&mut app);
    let (main, new) = (root.join("src/main.rs"), root.join("src/new.rs"));
    let status = app.git.status.clone().unwrap();
    assert_eq!(
        app.git
            .commit
            .group_state_in(None, &status, CommitGroup::Changes),
        None
    );
    assert_eq!(app.commit_files(), [main.clone(), new.clone()]);
    assert_eq!(app.commit_scope(), Some(CommitScope::All(2)));

    // 收起和展开「更改」不改变暂存状态；收起时不在这组的文件之间切换。
    app.press_commit(CommitTarget::Group(CommitGroup::Changes));
    assert!(app.commit_files().is_empty());
    assert_eq!(file_state(&app, &new), None);
    app.press_commit(CommitTarget::Group(CommitGroup::Changes));
    assert_eq!(app.commit_files(), [main.clone(), new.clone()]);

    // 单独暂存新文件：成为新增的文件，移到「暂存的更改」；这时只提交暂存区里的它。
    app.press_commit(CommitTarget::StageFile(1, true));
    assert_eq!(file_state(&app, &new), Some(true));
    let status = app.git.status.clone().unwrap();
    assert!(status.entries.iter().all(|e| !e.untracked()));
    assert_eq!(app.commit_scope(), Some(CommitScope::Staged(1)));
    app.stage_paths(std::slice::from_ref(&new), false);

    // 取消询问：暂存区和仓库都不变。
    app.git.commit.message.set_text("全部提交");
    app.git_commit();
    let alert = app.overlays.alert.as_ref().unwrap();
    assert_eq!(alert.message, "要暂存全部更改并提交吗？");
    assert!(alert.detail.contains("未跟踪"), "{}", alert.detail);
    press_alert(&mut app, 1);
    assert_eq!(app.commit_scope(), Some(CommitScope::All(2)));

    // 确认：改动和未跟踪的文件一起提交。
    app.git_commit();
    press_alert(&mut app, 0);
    assert!(app.git.status.as_ref().unwrap().entries.is_empty());
    assert_eq!(app.commit_scope(), None);

    // 「提交并推送」只弹一个确认框。
    std::fs::write(&main, "fn main() { let pushed = 1; }\n").unwrap();
    app.git_refresh();
    app.git.commit.message.set_text("提交并推送");
    app.confirm_commit_and_push();
    let detail = &app.overlays.alert.as_ref().unwrap().detail;
    assert!(detail.contains("暂存全部"), "{detail}");
    press_alert(&mut app, 0);
    assert!(app.overlays.alert.is_none());
    assert!(head_main(&root).contains("let pushed = 1;"));

    // 勾选「不再询问」后写入配置，之后直接提交。
    std::fs::write(&main, "fn main() { let asked = 1; }\n").unwrap();
    app.git_refresh();
    app.git.commit.message.set_text("最后一次询问");
    app.git_commit();
    paint(&mut app);
    let alert = app.overlays.alert.as_ref().unwrap();
    let never = alert.parts.checkbox.unwrap();
    click(&mut app, (never.x + 4.0, never.y + 4.0));
    press_alert(&mut app, 0);
    assert_eq!(app.config.git_confirm_commit_all, Some(false));
    std::fs::write(&main, "fn main() { let direct = 1; }\n").unwrap();
    app.git_refresh();
    app.git.commit.message.set_text("直接提交");
    app.git_commit();
    assert!(app.overlays.alert.is_none());
    assert!(head_main(&root).contains("let direct = 1;"));

    // 没有任何更改时提示先暂存（暂存区视图没有勾选框）。
    app.git.commit.message.set_text("没有改动");
    let status = app.git.status.clone().unwrap();
    let hint = Some("请先暂存要提交的文件");
    assert_eq!(app.commit_blocker(&status).as_deref(), hint);
    app.git_commit();
    assert_eq!(app.status.message.as_deref(), hint);

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn only_the_staged_lines_are_committed() {
    let dir = search_folder("git-partial-lines-staging");
    if !long_repo(&dir) {
        return;
    }
    let mut app = app_with(&dir, false);
    app.git.commit.set_staging(true);
    app.settings_toggle(Setting::GitModule);
    if git_unusable(&app) {
        return;
    }
    let root = app.git.root.clone().unwrap();
    let file = root.join("src/main.rs");
    let disk = std::fs::read_to_string(&file).unwrap();
    std::fs::write(
        &file,
        disk.replace(
            "let value_5 = 500;\n",
            "let value_5 = 500;\nlet added_a = 1;\nlet added_b = 2;\n",
        ),
    )
    .unwrap();
    app.git_refresh();
    app.fetch_changes(&file, Target::Open);
    paint(&mut app);

    // 暂存 `added_b` 所在的那处改动，再把 `added_b` 这一行取消暂存；另一处改动不暂存。
    let view = app.editor.active().unwrap().diff.as_deref().unwrap();
    let text = std::fs::read_to_string(&file).unwrap();
    let line = text.lines().position(|l| l == "let added_b = 2;").unwrap();
    let hunk = view
        .hunks
        .iter()
        .position(|h| h.new.contains(&line))
        .unwrap();
    app.press_diff(DiffTarget::Include(hunk));
    assert_eq!(picks(&app)[hunk], winc_core::diff::Pick::Apply);
    app.press_diff(DiffTarget::IncludeLine(RIGHT, line));
    paint(&mut app);
    assert!(
        app.hits
            .diff
            .iter()
            .any(|(_, t)| *t == DiffTarget::IncludeLine(RIGHT, line))
    );
    assert!(matches!(picks(&app)[hunk], winc_core::diff::Pick::Lines(_)));
    assert_eq!(file_state(&app, &file), Some(false));
    let staged = staged_diff(&root);
    assert!(staged.contains("+let added_a = 1;") && !staged.contains("added_b"));

    app.git.commit.message.set_text("only added_a");
    app.git_commit();
    let head = head_main(&root);
    assert!(head.contains("let added_a = 1;"), "{head}");
    assert!(!head.contains("added_b"), "{head}");
    assert!(head.contains("let value_50 = 50;"), "{head}");
    // 没提交的行还在工作区里。
    assert!(std::fs::read_to_string(&file).unwrap().contains("added_b"));

    // 再暂存这一行：这处改动全部暂存。
    app.fetch_changes(&file, Target::Open);
    paint(&mut app);
    let view = app.editor.active().unwrap().diff.as_deref().unwrap();
    let text = std::fs::read_to_string(&file).unwrap();
    let line = text.lines().position(|l| l == "let added_b = 2;").unwrap();
    let hunk = view
        .hunks
        .iter()
        .position(|h| h.new.contains(&line))
        .unwrap();
    app.press_diff(DiffTarget::IncludeLine(RIGHT, line));
    assert_eq!(picks(&app)[hunk], winc_core::diff::Pick::Apply);
    assert!(staged_diff(&root).contains("+let added_b = 2;"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// 暂存区视图中回滚「更改」只放弃未暂存的更改，未跟踪的文件移到废纸篓；「暂存的更改」没有回滚
/// 按钮。
#[test]
fn rolling_back_changes_keeps_what_is_staged() {
    let Some((mut app, root)) = git_app("git-staging-group-rollback", false) else {
        return;
    };
    // Forge 默认随 Git 模块开启暂存区布局，这里显式打开，不靠切换开关的当前状态。
    app.config.git_staging_area = Some(true);
    app.apply_staging_view();
    app.trash = |path| std::fs::remove_file(path);
    let main = root.join("src/main.rs");
    let added = root.join("src/added.rs");
    let config = root.join("src/config.rs");
    let new = root.join("src/new.rs");
    let before_config = std::fs::read_to_string(&config).unwrap();
    std::fs::write(&main, "staged\n").unwrap();
    std::fs::write(&added, "first\n").unwrap();
    git_in(&root, &["add", "src/main.rs", "src/added.rs"]);
    std::fs::write(&main, "staged\nnot staged\n").unwrap();
    std::fs::write(&added, "first\nsecond\n").unwrap();
    std::fs::write(&config, "pub struct Updated;\n").unwrap();
    app.git_refresh();
    app.run_action(Action::ShowCommit);
    paint(&mut app);
    let hover = |app: &mut App, group: CommitGroup| {
        let target = CommitTarget::Group(group);
        let rect = app
            .hits
            .commit
            .iter()
            .find(|(_, t)| *t == target)
            .unwrap()
            .0;
        app.on_mouse_move(rect.x + 40.0, rect.y + 4.0);
        paint(app);
    };
    let shown = |app: &App, target: CommitTarget| app.hits.commit.iter().any(|(_, t)| *t == target);

    hover(&mut app, CommitGroup::Staged);
    assert!(shown(&app, CommitTarget::GroupStage(CommitGroup::Staged)));
    assert!(!shown(&app, CommitTarget::GroupRevert(CommitGroup::Staged)));
    hover(&mut app, CommitGroup::Changes);
    assert!(shown(&app, CommitTarget::GroupStage(CommitGroup::Changes)));
    assert!(shown(&app, CommitTarget::GroupRevert(CommitGroup::Changes)));
    app.press_commit(CommitTarget::GroupRevert(CommitGroup::Changes));

    assert_eq!(std::fs::read_to_string(&main).unwrap(), "staged\n");
    assert_eq!(std::fs::read_to_string(&added).unwrap(), "first\n");
    assert_eq!(std::fs::read_to_string(&config).unwrap(), before_config);
    assert!(!new.exists());
    let diff = staged_diff(&root);
    assert!(
        diff.contains("+staged") && diff.contains("+first"),
        "{diff}"
    );
    let status = app.git.status.as_ref().unwrap();
    assert!(status.entries.iter().all(|e| e.unstaged.is_none()));
    let _ = std::fs::remove_dir_all(&root);
}
