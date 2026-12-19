//! 勾选式的测试：勾选记在界面中，提交的是勾上的文件、改动和行在工作区里的内容。

use super::*;

#[test]
fn committing_a_checked_file_saves_its_unsaved_edits_first() {
    let Some((mut app, root)) = git_app("git-commit-dirty", false) else {
        return;
    };
    app.open_path(&root.join("src/main.rs"));
    app.run(winc_editor::Command::Insert("// 还没保存\n".into()));
    assert!(app.editor.active().unwrap().is_dirty());
    app.run_action(Action::ShowCommit);
    app.git.commit.message.set_text("带上没保存的修改");
    app.git_commit();
    // 提交的是编辑器中看到的内容（整个勾选的文件也会先保存），而不是磁盘上的旧内容。
    assert!(!app.editor.active().unwrap().is_dirty());
    let out = Command::new("git")
        .arg("-C")
        .arg(&root)
        .args(["show", "HEAD:src/main.rs"])
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&out.stdout).contains("// 还没保存"));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn commit_only_the_checked_lines() {
    let dir = search_folder("git-partial-lines");
    if !long_repo(&dir) {
        return;
    }
    let mut app = app_with(&dir, false);
    // 勾选式用例，显式关闭暂存区布局以保持原默认行为。
    app.config.git_staging_area = Some(false);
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
    app.git_preview_changes(&file);
    paint(&mut app);

    // 找到 `added_b` 所在的行并把它勾掉，同时只提交第一处改动。
    let view = app.editor.active().unwrap().diff.as_deref().unwrap();
    let text = std::fs::read_to_string(&file).unwrap();
    let line = text.lines().position(|l| l == "let added_b = 2;").unwrap();
    let hunk = view
        .hunks
        .iter()
        .position(|h| h.new.contains(&line))
        .unwrap();
    let hunks = view.hunks.len();
    app.press_diff(DiffTarget::IncludeLine(RIGHT, line));
    paint(&mut app);
    assert!(
        app.hits
            .diff
            .iter()
            .any(|(_, t)| *t == DiffTarget::IncludeLine(RIGHT, line))
    );
    let status = app.git.status.clone().unwrap();
    let entry = status.entries.iter().find(|e| e.path == file).unwrap();
    assert_eq!(app.git.commit.file_state(entry), Some(false));
    for other in (0..hunks).filter(|&h| h != hunk) {
        app.press_diff(DiffTarget::Include(other));
    }

    app.git.commit.message.set_text("only added_a");
    app.git_commit();
    let head = Command::new("git")
        .arg("-C")
        .arg(&root)
        .args(["show", "HEAD:src/main.rs"])
        .output()
        .unwrap();
    let head = String::from_utf8(head.stdout).unwrap();
    assert!(head.contains("let added_a = 1;"), "{head}");
    assert!(!head.contains("added_b"), "{head}");
    // 没提交的行还在工作区里。
    assert!(std::fs::read_to_string(&file).unwrap().contains("added_b"));
}

#[test]
fn line_checks_keep_their_state_until_the_change_is_edited() {
    use winc_core::diff::Pick;
    use winc_editor::diff_view::LEFT;
    let dir = search_folder("git-line-state");
    if !long_repo(&dir) {
        return;
    }
    let mut app = app_with(&dir, false);
    app.config.git_staging_area = Some(false);
    app.settings_toggle(Setting::GitModule);
    if git_unusable(&app) {
        return;
    }
    let file = app.git.root.clone().unwrap().join("src/main.rs");
    let status = app.git.status.clone().unwrap();
    let entry = status
        .entries
        .iter()
        .find(|e| e.path == file)
        .unwrap()
        .clone();
    let (key, old) = (7, 0..2);
    let all = [(key, old.clone())];
    let inclusion = |app: &App, key| {
        app.git
            .commit
            .pick_inclusions(&entry, &[(key, old.clone())])[0]
            .clone()
    };
    assert_eq!(inclusion(&app, key), Pick::Apply);

    // 勾掉一行：按行提交。再勾回来：整处提交。
    app.git.commit.toggle_line(&entry, (0, 1), (RIGHT, 0), &all);
    assert!(matches!(inclusion(&app, key), Pick::Lines(_)));
    app.git.commit.toggle_line(&entry, (0, 1), (RIGHT, 0), &all);
    assert_eq!(inclusion(&app, key), Pick::Apply);

    // 内容变了：行号不再对应，整处不提交。
    app.git.commit.toggle_line(&entry, (0, 1), (RIGHT, 0), &all);
    assert_eq!(inclusion(&app, key + 1), Pick::Skip);

    // 整段的勾选框把只提交部分行的改动恢复为整处提交。
    app.git.commit.toggle_hunk(&entry, 0, &all);
    assert_eq!(inclusion(&app, key), Pick::Apply);

    // 所有行都勾掉时文件也勾掉。
    for (side, line) in [(LEFT, 0), (LEFT, 1), (RIGHT, 0)] {
        app.git
            .commit
            .toggle_line(&entry, (0, 1), (side, line), &all);
    }
    assert_eq!(app.git.commit.file_state(&entry), None);

    // 文件没勾时勾上一行：文件勾上，只提交这一行。
    app.git.commit.toggle_line(&entry, (0, 1), (RIGHT, 0), &all);
    let Pick::Lines(set) = inclusion(&app, key) else {
        panic!("应当按行提交");
    };
    assert_eq!(set.old.len(), 2);
    assert!(set.new.is_empty());
}

/// 回归（#622）：在终端里 `git rm` 删掉文件后提交。删除已经暂存，路径不在暂存区和工作区中，不再
/// 交给 `git add`，否则暂存失败、无法提交。只取消跟踪（`git rm --cached`）时磁盘上的文件不再被
/// 重新暂存，提交后它成为未跟踪的文件。
#[test]
fn deletions_staged_in_the_terminal_commit() {
    let dir = search_folder("git-staged-deletion");
    if !make_repo(&dir) {
        return;
    }
    git_in(&dir, &["rm", "-q", "src/config.rs"]);
    git_in(&dir, &["rm", "-q", "--cached", "Cargo.toml"]);
    let mut app = app_with(&dir, false);
    app.config.git_staging_area = Some(false);
    app.settings_toggle(Setting::GitModule);
    if git_unusable(&app) {
        return;
    }
    let root = app.git.root.clone().unwrap();
    let status = app.git.status.clone().unwrap();
    let deleted = |name: &str| {
        let path = root.join(name);
        (status.entries.iter()).any(|e| e.path == path && e.staged_deletion())
    };
    assert!(deleted("src/config.rs") && deleted("Cargo.toml"));

    app.git.commit.message.set_text("remove config");
    app.git_commit();
    let git = |args: &[&str]| {
        let out = Command::new("git").arg("-C").arg(&root).args(args).output();
        String::from_utf8(out.unwrap().stdout).unwrap()
    };
    let files = git(&["ls-tree", "-r", "--name-only", "HEAD"]);
    assert!(!files.contains("src/config.rs"), "{files}");
    assert!(!files.contains("Cargo.toml"), "{files}");
    assert_eq!(git(&["log", "-1", "--format=%s"]).trim(), "remove config");
    assert!(
        root.join("Cargo.toml").exists(),
        "只取消跟踪的文件留在磁盘上"
    );
    assert!(git(&["status", "--porcelain"]).contains("?? Cargo.toml"));
    let _ = std::fs::remove_dir_all(&dir);
}
