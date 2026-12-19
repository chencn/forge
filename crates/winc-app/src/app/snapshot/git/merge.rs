//! 合并冲突的测试：标记行上的按钮、「采用对方」与「两者都保留」、标记为已解决并完成合并。

use winc_editor::git::merge::Pick;

use crate::app::git::merge::MergeTarget;

use super::*;

/// 在 `dir` 中做一次会冲突的合并：`main` 与 `other` 修改了 `src/main.rs` 的同一行。
fn conflicted_repo(dir: &Path) -> bool {
    let made = use_template(dir, Template::Conflict, build_conflicted_repo);
    if !made {
        skip_without_git("无法用 git 建测试仓库");
    }
    made
}

fn build_conflicted_repo(dir: &Path) -> bool {
    let text: String = (0..30).map(|i| format!("let value_{i} = {i};\n")).collect();
    std::fs::write(dir.join("src/main.rs"), &text).unwrap();
    if !build_repo(dir) {
        return false;
    }
    let git = |args: &[&str]| {
        Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .is_ok_and(|o| o.status.success())
    };
    // `make_repo` 修改或新增的文件先储藏，工作区干净后才能合并。
    assert!(git(&["stash", "-u", "-q"]));
    assert!(git(&["switch", "-q", "-c", "other"]));
    std::fs::write(
        dir.join("src/main.rs"),
        text.replace("let value_10 = 10;", "let value_10 = 1000; // other"),
    )
    .unwrap();
    assert!(git(&["commit", "-q", "-am", "other"]));
    assert!(git(&["switch", "-q", "main"]));
    std::fs::write(
        dir.join("src/main.rs"),
        text.replace("let value_10 = 10;", "let value_10 = 100; // main"),
    )
    .unwrap();
    assert!(git(&["commit", "-q", "-am", "main"]));
    assert!(!git(&["merge", "other"]));
    true
}

#[test]
fn files_with_conflict_markers_are_not_committed() {
    let dir = search_folder("git-merge-guard");
    if !conflicted_repo(&dir) {
        return;
    }
    let mut app = app_with(&dir.join("src/main.rs"), false);
    // 这个用例按勾选式提交视图编写，显式关闭暂存区布局。
    app.config.git_staging_area = Some(false);
    app.settings_toggle(Setting::GitModule);
    if git_unusable(&app) {
        return;
    }
    app.run_action(Action::ShowCommit);
    paint(&mut app);
    let status = app.git.status.clone().unwrap();
    assert_eq!(status.unresolved.len(), 1);
    // 冲突的文件单独成组并排在最上方；提交信息上方显示说明条和「中止」。
    let first = app.commit_rows().first().cloned();
    assert!(matches!(
        first,
        Some(CommitRow::Group(CommitGroup::Conflicts))
    ));
    assert!(app.commit_parts().banner.is_some());
    assert!(
        app.hits
            .commit
            .iter()
            .any(|(_, t)| *t == CommitTarget::Abort)
    );
    // 仍有冲突标记时按钮不可用，按下也不会提交。
    let blocker = app.commit_blocker(&status);
    assert_eq!(blocker.as_deref(), Some("1 个文件仍有未解决的冲突"));
    app.git_commit();
    app.git_refresh();
    assert_eq!(
        app.git.status.as_ref().unwrap().operation,
        Some(winc_editor::git::Operation::Merge)
    );

    // 在编辑器中选定一侧但尚未保存时，按下按钮先保存；标记已移除，因此正常提交。
    use crate::app::git::merge::MergeTarget;
    use winc_editor::git::merge::Pick;
    paint(&mut app);
    app.press_merge(MergeTarget::Pick(0, Pick::Theirs));
    app.git_commit();
    app.git_refresh();
    let status = app.git.status.clone().unwrap();
    assert_eq!(status.operation, None);
    assert!(status.unresolved.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

/// 暂存区视图中从文件树回滚冲突的文件：暂存区里没有可还原的版本，回滚到 `HEAD`，冲突随之
/// 解除。
///
/// 回归：暂存区视图中回滚冲突的文件，只提示没有可回滚的未暂存更改。
#[test]
fn rolling_back_a_conflict_in_the_staging_view_restores_head() {
    use crate::app::input::context_menu::{MenuCommand, MenuTarget};
    let dir = search_folder("git-merge-rollback");
    if !conflicted_repo(&dir) {
        return;
    }
    let mut app = app_with(&dir.join("src/main.rs"), false);
    app.settings_toggle(Setting::GitModule);
    if git_unusable(&app) {
        return;
    }
    app.git.commit.set_staging(true);
    let main = dir.join("src/main.rs");
    app.open_context_menu(MenuTarget::Tree(Some(main.clone())), (0.0, 0.0));
    let listed = menu_commands(&app);
    assert!(
        listed
            .iter()
            .any(|(c, _)| *c == MenuCommand::GitRollbackFile),
        "{listed:?}"
    );
    app.run_menu_command(MenuCommand::GitRollbackFile);
    app.git_refresh();
    let text = std::fs::read_to_string(&main).unwrap();
    assert!(text.contains("let value_10 = 100; // main"), "{text}");
    assert!(!text.contains("<<<<<<<"), "{text}");
    let status = app.git.status.as_ref().unwrap();
    assert!(status.entries.iter().all(|e| !e.conflicted()));
    let _ = std::fs::remove_dir_all(&dir);
}

/// 截图：在文件里解决合并冲突，深浅两套配色。
#[test]
#[ignore]
fn shoot_merge_conflict() {
    for dark in [false, true] {
        let dir = search_folder(if dark {
            "git-merge-dark"
        } else {
            "git-merge-light"
        });
        if !conflicted_repo(&dir) {
            return;
        }
        let mut app = app_with(&dir.join("src/main.rs"), dark);
        app.settings_toggle(Setting::GitModule);
        app.run_action(Action::NextDifference);
        shoot(&mut app, if dark { "merge-dark" } else { "merge-light" });
        app.run_action(Action::ShowCommit);
        shoot(
            &mut app,
            if dark {
                "merge-commit-dark"
            } else {
                "merge-commit-light"
            },
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// 打开有一段冲突的文件：两侧都改了第 2 行，对方还改了第 5 行，后者由 `git` 自动合入。
fn three_way_app(name: &str) -> Option<(App, PathBuf)> {
    three_way_app_with(
        name,
        "one\ntwo\nthree\nfour\nfive\n",
        "one\nTWO side\nthree\nfour\nFIVE\n",
        "one\nTWO main\nthree\nfour\nfive\n",
    )
}

/// 与 [`three_way_app`] 相同，文件的共同祖先、`side` 和 `main` 分支上的内容由调用方给出。
fn three_way_app_with(name: &str, base: &str, side: &str, main: &str) -> Option<(App, PathBuf)> {
    let dir = search_folder(name);
    let template = Template::ThreeWay(base.to_owned(), side.to_owned(), main.to_owned());
    let ready = use_template(&dir, template, |root| {
        let run = |args: &[&str]| {
            Command::new("git")
                .arg("-C")
                .arg(root)
                .args(args)
                .output()
                .is_ok_and(|o| o.status.success())
        };
        if !run(&["init", "-q", "-b", "main"]) {
            return false;
        }
        use std::io::Write;
        fs::OpenOptions::new()
            .append(true)
            .open(root.join(".git/config"))
            .unwrap()
            .write_all(b"[user]\n\tname = t\n\temail = t@t\n[commit]\n\tgpgsign = false\n")
            .unwrap();
        let file = root.join("merged.txt");
        fs::write(&file, base).unwrap();
        let ready = run(&["add", "--all"])
            && run(&["commit", "-q", "-m", "base"])
            && run(&["switch", "-q", "-c", "side"]);
        fs::write(&file, side).unwrap();
        let ready = ready && run(&["commit", "-qam", "side"]) && run(&["switch", "-q", "main"]);
        fs::write(&file, main).unwrap();
        if !ready || !run(&["commit", "-qam", "main"]) {
            return false;
        }
        // 合并必然产生冲突，退出码不为零。
        let _ = run(&["merge", "--no-edit", "side"]);
        true
    });
    if !ready {
        skip_without_git("无法用 git 建测试仓库");
        return None;
    }
    let file = dir.join("merged.txt");
    let mut app = app_with(&dir, false);
    app.settings_toggle(Setting::GitModule);
    if git_unusable(&app) {
        return None;
    }
    app.open_path(&file);
    paint(&mut app);
    Some((app, file))
}

#[test]
#[ignore = "截图，手动运行"]
fn snapshot_three_way_view() {
    let Some((mut app, _file)) = three_way_app("merge-three-way-shot") else {
        return;
    };
    app.press_merge(MergeTarget::ThreePane);
    paint(&mut app);
    shoot(&mut app, "git-three-way");
}

/// 命令行要求的三路合并（`winc -m`）：结果文件打开后写入带冲突标记的合并结果，不需要仓库；
/// 三栏合并的两侧读取给出的文件。全部解决后「完成合并」保存结果并关闭标签。
///
/// 样本用 CRLF：还不存在的结果文件沿用合并出的换行，正文中不混入多余的 `\r`。
#[test]
fn command_line_merges_resolve_into_the_result_file() {
    let dir = sample_folder("merge-command-line");
    let write = |name: &str, text: &str| {
        let path = dir.join(name);
        std::fs::write(&path, text.replace('\n', "\r\n")).unwrap();
        path.to_string_lossy().into_owned()
    };
    let base = write("base.txt", "one\ntwo\nthree\n");
    let ours = write("ours.txt", "one\nTWO mine\nthree\n");
    let theirs = write("theirs.txt", "one\nTWO yours\nthree\n");
    let result = dir.join("result.txt");
    let args = ["-m", &ours, &theirs, &base, &result.to_string_lossy()];
    let args = crate::cli::parse(args.map(Into::into)).unwrap();
    let mut app = app_with(&dir, false);
    app.open_files(&args.targets);
    app.start_merges(&args.merges);
    let index = app.editor.active.unwrap();
    if app.conflicts(index).is_empty() {
        // 没有 `git` 时合并失败，提示原因。
        return;
    }
    assert!(app.active_external_merge() && app.active_unmerged());
    let doc = &app.editor.documents[index];
    assert!(doc.is_dirty());
    assert_eq!(doc.line_ending, winc_core::LineEnding::CrLf);
    assert!(!doc.text().rope().unwrap().to_string().contains("\r\r"));

    app.press_merge(MergeTarget::ThreePane);
    let panes = app.git.merge.panes.as_ref().unwrap();
    let sides = (panes.sides.each_ref()).map(|side| side.text.to_string().replace('\r', ""));
    assert_eq!(sides, ["one\nTWO mine\nthree\n", "one\nTWO yours\nthree\n"]);
    app.press_merge(MergeTarget::ThreePane);

    app.press_merge(MergeTarget::All(Pick::Theirs));
    app.press_merge(MergeTarget::MarkResolved);
    assert_eq!(
        std::fs::read_to_string(&result).unwrap(),
        "one\r\nTWO yours\r\nthree\r\n"
    );
    let open = |app: &App| (app.editor.documents.iter()).any(|d| d.name() == "result.txt");
    assert!(!open(&app));
    let _ = std::fs::remove_dir_all(&dir);
}

/// 建一个冲突合并后手工解决的仓库，并从日志打开合并提交里的那个文件（三栏审阅）。
///
/// 返回界面与仓库目录；`git` 不可用时返回 `None`。
fn merge_review_app(name: &str, dark: bool) -> Option<(App, PathBuf)> {
    use crate::app::git::log::LogTarget;

    let dir = search_folder(name);
    // 模板按目录内容缓存：写一个只属于这个测试的文件，避免和别的冲突测试共用同一份仓库。
    std::fs::write(dir.join("note.txt"), name).unwrap();
    let made = use_template(&dir, Template::Conflict, build_conflicted_repo);
    if !made {
        skip_without_git("无法用 git 建测试仓库");
        return None;
    }
    // 手工解决冲突：两边各留一行，结果与两个父提交都不同。
    let base: String = (0..30).map(|i| format!("let value_{i} = {i};\n")).collect();
    let resolved = base.replace(
        "let value_10 = 10;",
        "let value_10 = 100; // main\nlet value_10 = 1000; // other",
    );
    std::fs::write(dir.join("src/main.rs"), &resolved).unwrap();
    let git = |args: &[&str]| {
        assert!(
            Command::new("git")
                .arg("-C")
                .arg(&dir)
                .args(args)
                .output()
                .is_ok_and(|o| o.status.success())
        );
    };
    git(&["add", "src/main.rs"]);
    git(&["commit", "-q", "--no-edit"]);

    let mut app = app_with(&dir, dark);
    // 日志详情按平铺列表验证，显式关闭树形显示。
    app.config.git_commit_tree = Some(false);
    app.settings_toggle(Setting::GitModule);
    if git_unusable(&app) {
        return None;
    }
    assert!(app.run_action(Action::GitShowLog));
    paint(&mut app);
    // 最新的提交就是刚完成的合并。
    {
        let view = app.editor.active().unwrap().log.as_deref().unwrap();
        assert_eq!(view.commits[0].parents.len(), 2);
    }
    app.press_log(LogTarget::Row(0));
    paint(&mut app);
    app.press_log(LogTarget::File(0));
    Some((app, dir))
}

/// 截图：合并提交的三栏审阅（`merge-review-light`、`merge-review-dark`）。
#[test]
#[ignore]
fn shoot_merge_review() {
    for dark in [false, true] {
        let theme = if dark { "dark" } else { "light" };
        let Some((mut app, dir)) = merge_review_app(&format!("git-merge-review-{theme}"), dark)
        else {
            return;
        };
        paint(&mut app);
        shoot(&mut app, &format!("merge-review-{theme}"));
        app.toggle_merge_blame(1);
        paint(&mut app);
        shoot(&mut app, &format!("merge-review-blame-{theme}"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
