//! 仓库列表的测试：嵌套的仓库、手动添加、从列表中移除，以及附加目录中的仓库。

use std::time::{Duration, Instant};

use super::*;

/// 在 `dir` 下建一个只有 `src/main.rs` 的仓库，返回它经过符号链接解析后的路径。
fn repo_at(dir: &Path) -> Option<PathBuf> {
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("src/main.rs"), "fn main() {}\n").unwrap();
    make_repo(dir).then(|| winc_config::files::canonicalize(dir).unwrap())
}

/// 打开 `dir` 并开启 Git，只查找一层子目录；git 不可用时返回 `None`。
fn open_shallow(dir: &Path) -> Option<App> {
    let mut app = app_with(dir, false);
    app.config.repository_scan_depth = Some(1);
    app.settings_toggle(Setting::GitModule);
    if git_unusable(&app) {
        return None;
    }
    settle(&mut app, |app| !app.git_scanning());
    Some(app)
}

/// 收取后台结果，直到 `done` 成立或超时。
fn settle(app: &mut App, done: impl Fn(&App) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        app.poll_git();
        if done(app) || Instant::now() > deadline {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn an_unreachable_repository_keeps_its_draft() {
    let mut app = blank_app(false);
    let target = winc_backend::Target::new("git-unreachable").unwrap();
    let root = winc_backend::virtual_path(&target, b"/project");
    app.editor.open_folder_later(&root).unwrap();
    app.config.git_enabled = Some(true);
    app.git.repositories.push(root.clone());
    app.git.root = Some(root.clone());
    app.git.commit.message.set_text("写了一半");

    app.git_rediscover();
    settle(&mut app, |app| !app.git_scanning());
    assert!(!app.git_scanning(), "background scan should finish");
    assert_eq!(app.git.repositories, std::slice::from_ref(&root));
    assert_eq!(app.git.root, Some(root));
    assert_eq!(app.git.commit.message.text(), "写了一半");
}

#[test]
fn nested_repositories_join_the_list_and_are_not_the_parent_s_changes() {
    let dir = search_folder("git-repo-list-nested");
    let Some(outer) = repo_at(&dir) else {
        return;
    };
    // 外层仓库提交以后才建的内层仓库：外层只把它看作一个未跟踪的目录。
    let Some(inner) = repo_at(&dir.join("libs/inner")) else {
        return;
    };
    let Some(mut app) = open_shallow(&outer) else {
        return;
    };
    // 只查找一层时找不到 `libs/inner`：它由读外层仓库的状态时发现。
    settle(&mut app, |app| app.git.repositories.contains(&inner));
    assert_eq!(app.git.repositories, [outer.clone(), inner.clone()]);
    assert_eq!(app.git.root.as_ref(), Some(&outer));
    let status = app.git.status.as_ref().unwrap();
    assert_eq!(status.nested, std::slice::from_ref(&inner));
    let entries = status.entries.iter();
    assert!(entries.clone().all(|e| !e.path.starts_with(&inner)));
    assert!(entries.clone().any(|e| e.path.ends_with("src/new.rs")));

    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn nested_repo_supports_tree_git_submenu_pull_and_log_switching() {
    use crate::app::input::context_menu::{MenuCommand, MenuEntry, MenuTarget};

    let dir = search_folder("git-repo-list-actions");
    let remote_dir = search_folder("git-repo-list-actions-remote");
    let Some(outer) = repo_at(&dir) else {
        return;
    };
    let inner_dir = dir.join("libs/inner");
    let Some(inner) = repo_at(&inner_dir) else {
        return;
    };
    // 给子仓建一个本地裸远程并推进一个新提交，验证在主仓视角下可直接拉取子仓。
    let bare = remote_dir.join("inner-remote.git");
    git_in(
        &remote_dir,
        &["init", "--bare", "-b", "main", bare.to_str().unwrap()],
    );
    git_in(&inner, &["remote", "add", "origin", bare.to_str().unwrap()]);
    git_in(&inner, &["push", "-u", "origin", "HEAD"]);
    let clone = remote_dir.join("inner-other");
    git_in(
        &remote_dir,
        &["clone", bare.to_str().unwrap(), clone.to_str().unwrap()],
    );
    git_in(&clone, &["config", "user.name", "Test"]);
    git_in(&clone, &["config", "user.email", "test@example.com"]);
    git_in(&clone, &["config", "commit.gpgsign", "false"]);
    std::fs::write(clone.join("pulled.txt"), "from upstream\n").unwrap();
    git_in(&clone, &["add", "pulled.txt"]);
    git_in(&clone, &["commit", "-m", "upstream commit"]);
    git_in(&clone, &["push"]);

    let Some(mut app) = open_shallow(&outer) else {
        return;
    };
    settle(&mut app, |app| app.git.repositories.contains(&inner));
    assert_eq!(app.git.root.as_ref(), Some(&outer));

    // 文件树右键子仓及其子目录：提供 Git 子菜单，含拉取/获取/推送/显示 Git 日志。
    let inner_src = inner.join("src");
    app.open_context_menu(MenuTarget::Tree(Some(inner_src.clone())), (20.0, 20.0));
    let entries = &app.overlays.context_menu.as_ref().unwrap().entries;
    let git_items = entries
        .iter()
        .find_map(|e| match e {
            MenuEntry::Submenu(title, items) if title == winc_i18n::t!("menu-git") => Some(items),
            _ => None,
        })
        .expect("Git submenu should appear on nested repo directory");
    let has = |cmd: MenuCommand| {
        git_items
            .iter()
            .any(|e| matches!(e, MenuEntry::Item(c, true) if *c == cmd))
    };
    assert!(has(MenuCommand::GitPull));
    assert!(has(MenuCommand::GitFetch));
    assert!(has(MenuCommand::GitPush));
    assert!(has(MenuCommand::GitAction(Action::GitShowLog)));
    app.overlays.context_menu = None;

    // 直接对子仓子目录执行「拉取」，无需先切当前仓库。
    app.run_tree_command(MenuCommand::GitPull, Some(inner_src));
    settle(&mut app, |app| app.git.branch.running.is_none());
    assert!(
        inner.join("pulled.txt").exists(),
        "sub-repo pull should fast-forward pulled.txt"
    );
    assert_eq!(app.git.root.as_ref(), Some(&outer));

    // 多仓库时 Git 日志提供仓库下拉，可从主仓直接切到子仓看日志。
    app.git_show_log();
    use crate::app::git::log::{LogPill, LogTarget};
    app.press_log(LogTarget::Filter(LogPill::Repo));
    app.picker_accept(); // 全部仓库
    assert!(app.log_view().unwrap().repositories.is_empty());
    app.reload_log(app.log_doc().unwrap().id); // 后台刷新不应丢失尚未应用的勾选。
    app.apply_log_choices();
    assert_eq!(app.log_view().unwrap().repositories, app.git.repositories);
    app.git_show_log_for(inner.clone());
    assert_eq!(app.git.root.as_ref(), Some(&inner));
    assert!(app.log_view().unwrap().repositories.is_empty());
    assert_eq!(app.active_log_root(), Some(inner.as_path()));

    std::fs::remove_dir_all(&dir).unwrap();
    std::fs::remove_dir_all(&remote_dir).unwrap();
}

#[test]
fn nested_repo_ignored_by_parent_uses_its_own_gitignore_boundary() {
    let dir = search_folder("git-repo-list-ignored-boundary");
    let Some(outer) = repo_at(&dir) else {
        return;
    };
    std::fs::write(outer.join(".gitignore"), "/inner/\n/tmp/\n").unwrap();
    git_in(&outer, &["add", ".gitignore"]);
    git_in(&outer, &["commit", "-m", "ignore inner and tmp"]);
    std::fs::create_dir_all(outer.join("tmp")).unwrap();
    std::fs::write(outer.join("tmp/junk.txt"), "ignored\n").unwrap();

    let Some(inner) = repo_at(&outer.join("inner")) else {
        return;
    };
    std::fs::write(inner.join(".gitignore"), "/target/\n").unwrap();
    git_in(&inner, &["add", ".gitignore"]);
    git_in(&inner, &["commit", "-m", "ignore target"]);
    std::fs::create_dir_all(inner.join("target")).unwrap();
    std::fs::write(inner.join("target/out.bin"), "ignored\n").unwrap();

    let Some(mut app) = open_shallow(&outer) else {
        return;
    };
    settle(&mut app, |app| {
        app.git.repositories.contains(&inner) && app.git.summaries_version() > 0
    });
    assert_eq!(app.git.root.as_ref(), Some(&outer));

    let outer_tmp = outer.join("tmp/junk.txt");
    let inner_src = inner.join("src/main.rs");
    let inner_target = inner.join("target/out.bin");

    // 主仓为活动仓库时：父仓 .gitignore 不穿透进独立子仓，子仓按自己的 .gitignore 灰显。
    assert!(!app.git.is_ignored(&inner));
    assert!(!app.git.is_ignored(&inner_src));
    assert!(app.git.is_ignored(&inner_target));
    assert!(app.git.is_ignored(&outer_tmp));

    // 切换活动仓库到子仓后，主仓和子仓各自的忽略状态仍保持正确。
    app.git_set_root(Some(inner.clone()));
    settle(&mut app, |app| app.git.status.is_some());
    assert!(!app.git.is_ignored(&inner));
    assert!(!app.git.is_ignored(&inner_src));
    assert!(app.git.is_ignored(&inner_target));
    assert!(app.git.is_ignored(&outer_tmp));

    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn renaming_a_repository_invalidates_stale_menu_caches_and_log_follow() {
    let dir = search_folder("git-repo-list-rename-cleanup");
    let Some(repo_a) = repo_at(&dir.join("a")) else {
        return;
    };
    let Some(repo_b) = repo_at(&dir.join("b")) else {
        return;
    };
    std::fs::write(repo_a.join("untracked.txt"), "hi\n").unwrap();

    let Some(mut app) = open_shallow(&dir) else {
        return;
    };
    settle(&mut app, |app| {
        app.git.repositories.contains(&repo_a)
            && app.git.repositories.contains(&repo_b)
            && app.git.status.is_some()
    });
    app.git_set_root(Some(repo_a.clone()));
    settle(&mut app, |app| app.git.status.is_some());

    // 模拟打开了仓库 A 的分支菜单与文件历史标签。
    app.overlays.context_menu = Some(crate::app::input::context_menu::ContextMenu {
        log_root: None,
        target: MenuTarget::BranchOps(0),
        entries: Vec::new(),
        providers: None,
        branches: Vec::new(),
        stashes: Vec::new(),
        tags: Vec::new(),
        recent: Vec::new(),
        popup: None,
    });
    app.git_file_history(&repo_a.join("src/main.rs"));

    // 外部把仓库 A 重命名为 C 后触发重新发现。
    let repo_c = dir.join("c");
    std::fs::rename(&repo_a, &repo_c).unwrap();
    app.git_rediscover();
    settle(&mut app, |app| !app.git_scanning());

    // P1：旧仓库的分支菜单已关闭，不会在切换后的新仓库执行操作。
    assert!(app.overlays.context_menu.is_none());
    assert_ne!(app.git.root.as_ref(), Some(&repo_a));
    assert!(!app.git.repositories.contains(&repo_a));

    // P2：旧仓库的 summaries 缓存已清理，原路径新建普通目录后不会残留旧仓库的文件树标记。
    std::fs::create_dir_all(&repo_a).unwrap();
    assert_eq!(app.git.change_of(&repo_a), None);

    // P2：在旧文件历史标签上触发 follow_log_root 不会重新激活已消失的仓库 A。
    app.follow_log_root();
    assert_ne!(app.git.root.as_ref(), Some(&repo_a));

    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn multi_repo_push_only_pushes_checked_repositories() {
    use crate::app::git::form::FormKind;
    use winc_layout::DialogPart;

    let dir = search_folder("git-multi-repo-push");
    let remotes = dir.join("_remotes");
    std::fs::create_dir_all(&remotes).unwrap();

    let git_out = |path: &Path, args: &[&str]| {
        String::from_utf8(
            std::process::Command::new("git")
                .arg("-C")
                .arg(path)
                .args(args)
                .output()
                .unwrap()
                .stdout,
        )
        .unwrap()
        .trim()
        .to_owned()
    };
    let setup = |name: &str| -> Option<(PathBuf, PathBuf, String)> {
        let repo = repo_at(&dir.join(name))?;
        let bare = remotes.join(format!("{name}.git"));
        git_in(&remotes, &["init", "--bare", bare.to_str().unwrap()]);
        git_in(&repo, &["remote", "add", "origin", bare.to_str().unwrap()]);
        let branch = git_out(&repo, &["branch", "--show-current"]);
        git_in(&repo, &["push", "-u", "origin", &branch]);
        Some((repo, bare, format!("refs/heads/{branch}")))
    };

    let Some((frontend, frontend_bare, frontend_ref)) = setup("frontend") else {
        return;
    };
    let Some((backend, backend_bare, backend_ref)) = setup("backend") else {
        return;
    };

    for (repo, file, msg) in [
        (&frontend, "ui.txt", "feat: web dashboard"),
        (&backend, "api.txt", "feat: add user api"),
    ] {
        std::fs::write(repo.join(file), "v1\n").unwrap();
        git_in(repo, &["add", file]);
        git_in(repo, &["commit", "-m", msg]);
    }
    let backend_remote_before = git_out(&backend_bare, &["rev-parse", &backend_ref]);

    let Some(mut app) = open_shallow(&dir) else {
        return;
    };
    settle(&mut app, |app| {
        app.git.repositories.contains(&frontend)
            && app.git.repositories.contains(&backend)
            && app.git.status.is_some()
    });
    app.git_set_root(Some(frontend.clone()));
    settle(&mut app, |app| {
        app.git.status.is_some() && !app.git.branches.is_empty() && !app.git.remotes.is_empty()
    });

    // 打开推送对话框，取消勾选 backend，仅推送 frontend；未勾选的仓库绝不能被误推。
    app.push_to();
    settle(&mut app, |app| app.overlays.form_dialog.is_some());
    let backend_idx = {
        let FormKind::Transfer(form) = &app.overlays.form_dialog.as_ref().unwrap().kind else {
            panic!("expected transfer form");
        };
        form.repos.iter().position(|r| r.name == "backend").unwrap()
    };
    let layout = app.dialog_layout();
    let row = layout
        .options
        .iter()
        .find(|(p, _)| *p == DialogPart::PushRepo(backend_idx))
        .unwrap()
        .1;
    app.click_form_dialog(row.x + 8.0, row.y + row.h / 2.0);
    app.submit_form_dialog();
    settle(&mut app, |app| {
        app.overlays.form_dialog.is_none() && app.git.branch.running.is_none()
    });

    assert_eq!(
        git_out(&frontend, &["rev-parse", "HEAD"]),
        git_out(&frontend_bare, &["rev-parse", &frontend_ref])
    );
    assert_eq!(
        git_out(&backend_bare, &["rev-parse", &backend_ref]),
        backend_remote_before
    );

    std::fs::remove_dir_all(&dir).unwrap();
}
