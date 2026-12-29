//! Git 日志标签的测试：提交图、长说明的悬停、筛选、提交菜单、比较、标签与点选提交图。

use super::*;

/// 在列表中无法完整显示的长说明，用于检查截短与悬停提示。
const LONG_SUBJECT: &str = "重构：把登录、注册、找回密码三处各写一遍的表单校验收拢到一个模块里，错误提示统一走本地化表，顺带删掉早就不用的旧接口和它们的测试";

/// 在 `history_repo` 上追加一次使用 [`LONG_SUBJECT`] 的提交，返回打开日志后该提交所在的行。
fn long_subject_row(app: &mut App, root: &Path) -> usize {
    git_in(
        root,
        &[
            "-c",
            "user.name=张伟",
            "-c",
            "user.email=zhang@example.com",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            LONG_SUBJECT,
        ],
    );
    app.git_refresh();
    app.run_action(Action::GitShowLog);
    paint(app);
    let view = app.editor.active().unwrap().log.as_deref().unwrap();
    view.commits
        .iter()
        .position(|c| c.subject == LONG_SUBJECT)
        .unwrap()
}

/// 将鼠标移到日志列表第 `row` 行的说明上，并重新绘制一帧。
fn hover_log_row(app: &mut App, row: usize) {
    let (rect, _) = *app
        .hits
        .log
        .iter()
        .find(|(_, t)| *t == crate::app::git::log::LogTarget::Row(row))
        .unwrap();
    app.on_mouse_move(rect.x + 200.0, rect.y + rect.h / 2.0);
    paint(app);
}

/// 截图：日志标签，浅色、深色各一张（`log-light`、`log-dark`）。
#[test]
#[ignore]
fn shoot_git_log() {
    for dark in [false, true] {
        let theme = if dark { "dark" } else { "light" };
        let Some((mut app, root)) = history_app(&format!("git-log-shot-{theme}"), 40, dark) else {
            return;
        };
        app.run_action(Action::GitShowLog);
        paint(&mut app);
        // 选中带说明正文的提交。
        let row = app
            .editor
            .active()
            .unwrap()
            .log
            .as_deref()
            .unwrap()
            .commits
            .iter()
            .position(|c| c.subject.starts_with("登录：失败"))
            .unwrap();
        app.select_log_row(row);
        shoot(&mut app, &format!("log-{theme}"));

        // 在详情中选中正文的一段（可以选中并复制）。
        paint(&mut app);
        let body = app.git.log.runs[1].clone();
        let point = |ch| body.point(ch);
        app.git.log.text_sel = Some((point(2), point(body.edges.len() - 3)));
        shoot(&mut app, &format!("log-select-{theme}"));
        app.git.log.text_sel = None;

        // ⌘ 单击另一个提交：合并查看两者的改动。
        let newer = app
            .editor
            .active()
            .unwrap()
            .log
            .as_deref()
            .unwrap()
            .commits
            .iter()
            .position(|c| c.subject == "启动日志写到文件里")
            .unwrap();
        app.pointer.modifiers = command_modifiers();
        app.press_log(crate::app::git::log::LogTarget::Row(newer));
        app.pointer.modifiers = ModifiersState::empty();
        shoot(&mut app, &format!("log-compare-{theme}"));
        app.clear_log_compare();

        // 按说明筛选「登录」，再按作者筛选：不绘制提交图，下拉框使用淡强调色背景，
        // 末尾是「清除筛选」。
        app.press_log(crate::app::git::log::LogTarget::Search);
        app.edit_field(|f| f.insert("登录"));
        app.change_log_query(|q| q.authors = vec!["Alice Chen".into()]);
        app.select_log_row(0);
        shoot(&mut app, &format!("log-filter-{theme}"));

        // 筛选结果为空：不绘制详情一栏，提示在整个标签中居中。
        app.change_log_query(|q| q.text = "没有这样的说明".into());
        shoot(&mut app, &format!("log-empty-{theme}"));
        app.change_log_query(|q| q.text = "登录".into());

        // 工作区有改动时，最上方增加一行「未提交的更改」，并在 `HEAD` 的车道上绘制空心圆。
        app.git.log.filter.set_text("");
        app.change_log_query(|q| {
            q.text.clear();
            q.authors.clear();
        });
        std::fs::write(root.join("README.md"), "changed\n").unwrap();
        app.git_refresh();
        shoot(&mut app, &format!("log-uncommitted-{theme}"));

        // 文件历史。
        app.focus = Focus::Editor;
        app.git_file_history(&root.join("src/main.rs"));
        paint(&mut app);
        shoot(&mut app, &format!("log-history-{theme}"));
        let _ = std::fs::remove_dir_all(&root);
    }
}

/// 截图：提交图、悬停时展开的长说明、拖宽的详情（`log-graph-light`、`log-graph-dark`）。
#[test]
#[ignore]
fn shoot_log_graph() {
    use crate::app::git::log::LogTarget;

    for dark in [false, true] {
        let theme = if dark { "dark" } else { "light" };
        let Some((mut app, root)) = history_app(&format!("git-log-graph-{theme}"), 40, dark) else {
            return;
        };
        let long = long_subject_row(&mut app, &root);
        hover_log_row(&mut app, long);
        app.overlays.tooltip.since = Some(
            std::time::Instant::now()
                - crate::theme::TOOLTIP_DELAY
                - crate::app::animation::TOOLTIP_FADE,
        );
        shoot(&mut app, &format!("log-graph-{theme}"));
        app.overlays.tooltip.since = None;

        // 指针位于合并提交分出的那段线上：这条线高亮并显示手形指针，提示点击后跳转到的提交。
        let (merge, line) = {
            let v = app.editor.active().unwrap().log.as_deref().unwrap();
            let merge = v.commits.iter().position(|c| c.parents.len() == 2).unwrap();
            let tip = v
                .commits
                .iter()
                .position(|c| c.subject == "登录：失败三次后锁定")
                .unwrap();
            (merge, v.graph[tip].line)
        };
        let (rect, _) = *app
            .hits
            .log
            .iter()
            .find(|(_, t)| *t == LogTarget::Line(merge, line))
            .unwrap();
        app.on_mouse_move(rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
        paint(&mut app);
        app.overlays.tooltip.since = Some(
            std::time::Instant::now()
                - crate::theme::TOOLTIP_DELAY
                - crate::app::animation::TOOLTIP_FADE,
        );
        shoot(&mut app, &format!("log-line-{theme}"));
        app.overlays.tooltip.since = None;
        app.set_hover(Hover::Log(LogTarget::Divider));
        app.git.log.details_w = Some(460.0);
        shoot(&mut app, &format!("log-divider-{theme}"));
        let _ = std::fs::remove_dir_all(&root);
    }
}

#[test]
fn an_open_log_follows_new_commits_and_moved_remote_branches() {
    use winc_editor::git::Ref;

    let Some((mut app, root)) = history_app("git-log-follow", 10, false) else {
        return;
    };
    app.run_action(Action::GitShowLog);
    paint(&mut app);
    let first = |app: &App| {
        let log = app.editor.active().unwrap().log.as_deref().unwrap();
        log.commits.first().cloned().unwrap()
    };

    // 默认设置下新打开的日志展示全部分支，并自动定位到当前分支的 `HEAD`。
    let log = app.editor.active().unwrap().log.as_deref().unwrap();
    assert!(log.query.branches.is_empty());
    assert!(
        log.commits
            .iter()
            .any(|c| c.subject == "配置：加入调试开关")
    );
    let head_oid = app.git.status.as_ref().and_then(|s| s.oid.clone());
    assert_eq!(
        log.details.as_ref().map(|d| d.oid.as_str()),
        head_oid.as_deref()
    );

    // 提交后无需手动刷新，新提交出现在最上方。
    git_in(&root, &["commit", "-q", "--allow-empty", "-m", "新的提交"]);
    app.git_refresh();
    paint(&mut app);
    assert_eq!(first(&app).subject, "新的提交");

    // 推送只移动远程分支、`HEAD` 不变：日志同样重新读取，远程分支标在新提交上。
    git_in(&root, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    app.git_refresh();
    paint(&mut app);
    let remote = Ref::Remote("origin/main".into());
    assert!(first(&app).refs.contains(&remote), "{:?}", first(&app).refs);

    // 关闭「默认展示全部分支」设置后，新打开的日志仅展示当前分支。
    app.run_action(Action::CloseTab);
    app.config.git_log_all_branches = Some(false);
    app.run_action(Action::GitShowLog);
    paint(&mut app);
    let log = app.editor.active().unwrap().log.as_deref().unwrap();
    assert_eq!(log.query.branches, ["HEAD"]);
    assert!(
        log.commits
            .iter()
            .all(|c| c.subject != "配置：加入调试开关")
    );
    let _ = std::fs::remove_dir_all(&root);
}
/// 日志里选中别的分支上的几个提交，一起拣选到当前分支，按从旧到新的顺序应用；合并提交和已经在
/// 当前分支上的提交不能一起拣选。
#[test]
fn several_selected_commits_are_cherry_picked_together() {
    let Some((mut app, root)) = git_app("git-log-cherry-pick-many", false) else {
        return;
    };
    let main = app.current_branch_label();
    git_in(&root, &["switch", "-q", "-c", "side"]);
    for name in ["one", "two"] {
        std::fs::write(root.join(format!("{name}.txt")), name).unwrap();
        git_in(&root, &["add", "."]);
        git_in(&root, &["commit", "-q", "-m", name]);
    }
    git_in(&root, &["switch", "-q", &main]);
    app.git_refresh();
    assert!(show_all_log(&mut app));
    paint(&mut app);
    let oids: Vec<String> = {
        let view = app.log_view().unwrap();
        ["two", "one"]
            .map(|subject| view.commits.iter().find(|c| c.subject == subject).unwrap())
            .map(|c| c.oid.clone())
            .to_vec()
    };
    app.open_context_menu(MenuTarget::LogCommits(oids.clone()), (0.0, 0.0));
    assert_eq!(menu_commands(&app)[0], (MenuCommand::LogCherryPick, true));
    app.run_menu_command(MenuCommand::LogCherryPick);
    let log = Command::new("git")
        .arg("-C")
        .arg(&root)
        .args(["log", "--format=%s", "-2"])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&log.stdout), "two\none\n");
    let _ = std::fs::remove_dir_all(&root);
}

/// 引用弹窗打开时行间保留间距，且指针进入弹窗后清除下层提交行悬停，不再穿透触发提示框。
#[test]
fn refs_popover_blocks_underneath_hover_and_spaces_rows() {
    let Some((mut app, root)) = history_app("git-log-refs-popover", 10, false) else {
        return;
    };
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .arg("-C")
            .arg(&root)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}");
    };
    git(&["branch", "extra-branch", "HEAD"]);
    assert!(show_all_log(&mut app));
    paint(&mut app);

    let oid = app
        .log_view()
        .unwrap()
        .commits
        .iter()
        .find(|c| c.labels().len() >= 2)
        .unwrap()
        .oid
        .clone();
    app.open_log_refs_popover_for_oid(&oid);
    paint(&mut app);

    let popover = app.git.log.refs_popover.clone().unwrap();
    let rows: Vec<Rect> = popover
        .hits
        .iter()
        .filter(|(_, hit)| matches!(hit, crate::app::git::log::RefPopoverHit::Row(_)))
        .map(|(rect, _)| *rect)
        .collect();
    assert!(rows.len() >= 2, "应列出多个引用行");
    assert!(
        rows[1].y > rows[0].bottom(),
        "相邻引用行之间应有间隙：first={:?}, second={:?}",
        rows[0],
        rows[1]
    );

    // 模拟此前悬停在下层提交行，再移入弹窗第二行：下层 hover 必须清为 None。
    app.pointer.hover = Hover::Log(crate::app::git::log::LogTarget::Row(3));
    let target = (rows[1].x + 20.0, rows[1].y + rows[1].h / 2.0);
    app.on_mouse_move(target.0, target.1);
    assert_eq!(app.pointer.hover, Hover::None);
    assert_eq!(app.hover_at(target.0, target.1), Hover::None);
    shoot_if_asked(&mut app, "log-refs-popover");

    let _ = std::fs::remove_dir_all(&root);
}

/// 日志提交右键「与本地工作区比较」列出改动文件，打开的差异右侧直接可编辑，已删除文件正常展示。
#[test]
fn compare_commit_with_worktree_opens_editable_diff() {
    let Some((mut app, root)) = history_app("git-log-compare-worktree", 3, false) else {
        return;
    };
    let tracked = root.join("file-1.txt");
    let deleted = root.join("file-2.txt");
    std::fs::write(&tracked, "committed\n").unwrap();
    std::fs::write(&deleted, "to-delete\n").unwrap();
    git_in(&root, &["add", "."]);
    git_in(&root, &["commit", "-q", "-m", "base files"]);

    // 工作区修改 file-1.txt 并删除 file-2.txt。
    std::fs::write(&tracked, "local edited\n").unwrap();
    std::fs::remove_file(&deleted).unwrap();

    assert!(show_all_log(&mut app));
    let oid = app
        .log_view()
        .unwrap()
        .commits
        .iter()
        .find(|c| c.subject == "base files")
        .unwrap()
        .oid
        .clone();

    app.open_context_menu(MenuTarget::LogCommit(oid.clone()), (0.0, 0.0));
    assert!(
        menu_commands(&app).contains(&(MenuCommand::LogCompareWorktree, true)),
        "提交右键菜单应包含「与本地工作区比较」"
    );
    app.run_menu_command(MenuCommand::LogCompareWorktree);

    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        app.poll_git();
        if app
            .log_view()
            .and_then(|v| v.compare.as_ref())
            .and_then(|c| c.files.as_ref())
            .is_some()
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }

    let compare = app.log_view().unwrap().compare.as_ref().unwrap().clone();
    assert!(compare.worktree);
    assert_eq!(compare.from, oid);
    assert!(compare.to.is_empty());
    let files = compare.files.as_ref().expect("compare files should load");
    let tracked_idx = files
        .iter()
        .position(|f| f.path == tracked)
        .expect("modified file should be listed");
    let deleted_idx = files
        .iter()
        .position(|f| f.path == deleted)
        .expect("deleted file should be listed");

    // 渲染比较详情（确保空 `compare.to` 与工作区徽章路径正常绘制）。
    paint(&mut app);

    // 打开已修改文件的差异：右侧为本地工作区文件且可编辑。
    app.run_log_file_command(MenuCommand::GitShowDiff, tracked_idx, tracked.clone());
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        app.poll_git();
        if app.editor.active().and_then(|d| d.diff.as_ref()).is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let diff = app
        .editor
        .active()
        .and_then(|d| d.diff.as_ref())
        .expect("modified file diff should open");
    assert!(diff.old.path.is_none());
    assert_eq!(diff.old.text.to_string(), "committed\n");
    assert_eq!(diff.new.path.as_deref(), Some(tracked.as_path()));
    assert!(!diff.new.missing);
    assert_eq!(diff.new.text.to_string(), "local edited\n");

    // 切换到工作区已删除的文件：右侧标记缺失且不可编辑，不报错。
    app.open_log_diff_file(deleted_idx);
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        app.poll_git();
        if app
            .editor
            .active()
            .and_then(|d| d.diff.as_ref())
            .is_some_and(|d| d.new.missing)
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let diff = app
        .editor
        .active()
        .and_then(|d| d.diff.as_ref())
        .expect("deleted file diff should open");
    assert_eq!(diff.old.text.to_string(), "to-delete\n");
    assert!(diff.new.missing);
    assert!(diff.new.path.is_none());

    let _ = std::fs::remove_dir_all(&root);
}

/// 按住 Shift 选择跨分支提交时，详情汇总整个选中区间的改动。
#[test]
fn selecting_a_log_range_across_branches_merges_its_changes() {
    let Some((mut app, root)) = history_app("git-log-branch-range", 10, false) else {
        return;
    };
    assert!(show_all_log(&mut app));
    let id = app.log_doc().unwrap().id;
    let deadline = Instant::now() + Duration::from_secs(10);
    while !app.log_view().is_some_and(|view| view.complete) {
        app.load_log(id);
        paint(&mut app);
        assert!(
            Instant::now() < deadline,
            "log history did not finish loading"
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    let view = app.log_view().unwrap();
    let row = |subject: &str| {
        view.commits
            .iter()
            .position(|commit| commit.subject == subject)
            .unwrap()
    };
    let (top, bottom) = (row("配置：加入调试开关"), row("登录：失败三次后锁定"));
    assert!(top < bottom);
    assert!(
        (top..bottom).any(|i| view.commits[i].parents.first() != Some(&view.commits[i + 1].oid)),
        "the selected rows should cross a branch"
    );

    app.select_log_row(top);
    app.extend_log_selection(bottom);
    let deadline = Instant::now() + Duration::from_secs(10);
    while app
        .log_view()
        .and_then(|view| view.compare.as_ref())
        .and_then(|compare| compare.files.as_ref())
        .is_none()
    {
        paint(&mut app);
        assert!(
            Instant::now() < deadline,
            "merged commit changes did not load"
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    let view = app.log_view().unwrap();
    let compare = view.compare.as_ref().unwrap();
    assert_eq!(compare.commits, Some(bottom - top + 1));
    let files = compare.files.as_ref().unwrap();
    for path in ["src/config.rs", "src/main.rs", "README.md", "src/login.rs"] {
        assert!(
            files.iter().any(|file| file.path == root.join(path)),
            "merged changes should include {path}"
        );
    }

    let _ = std::fs::remove_dir_all(&root);
}

/// Git 日志左侧竖栏渲染全部 10 个按钮，支持一键定位 HEAD 及全部展开/折叠分支树。
#[test]
fn log_left_rail_locates_head_and_folds_branch_tree() {
    use crate::app::git::log::LogTarget;

    let Some((mut app, root)) = history_app("git-log-left-rail", 5, false) else {
        return;
    };
    git_in(&root, &["branch", "feat/nested-demo", "HEAD"]);
    app.git_refresh();
    assert!(show_all_log(&mut app));
    paint(&mut app);

    for target in [
        LogTarget::Refresh,
        LogTarget::Fetch,
        LogTarget::CompareWorktree,
        LogTarget::CherryPick,
        LogTarget::Columns,
        LogTarget::BranchesToggle,
        LogTarget::DetailsToggle,
        LogTarget::LocateHead,
        LogTarget::BranchesExpandAll,
        LogTarget::BranchesCollapseAll,
    ] {
        assert!(
            app.hits.log.iter().any(|(_, t)| *t == target),
            "左侧竖栏应包含按钮 {target:?}"
        );
    }

    // 视图与列选项菜单包含「仅第一父提交」，切换后立即更新 LogQuery::first_parent。
    assert!(app.log_columns_menu().iter().any(|e| matches!(
        e,
        crate::app::input::context_menu::MenuEntry::Item(MenuCommand::LogFirstParent, true)
    )));
    app.open_context_menu(MenuTarget::LogColumns, (0.0, 0.0));
    app.run_menu_command(MenuCommand::LogFirstParent);
    assert!(app.log_view().unwrap().query.first_parent);

    // 选中较早的提交后点「定位到当前 HEAD」，应立即回到 HEAD 行。
    let head = app.log_view().unwrap().head_row().expect("HEAD row");
    let older = app.log_view().unwrap().commits.len() - 1;
    assert_ne!(head, older);
    app.select_log_row(older);
    assert_eq!(app.log_view().unwrap().selected, Some(older));
    app.press_log(LogTarget::LocateHead);
    assert_eq!(app.log_view().unwrap().selected, Some(head));

    // 全部折叠后再全部展开，嵌套分支应随之收起和露出。
    app.press_log(LogTarget::BranchesCollapseAll);
    let collapsed = app.log_branch_rows().len();
    app.press_log(LogTarget::BranchesExpandAll);
    let expanded = app.log_branch_rows().len();
    assert!(
        expanded > collapsed,
        "全部展开后行数应多于全部折叠：collapsed={collapsed}, expanded={expanded}"
    );

    let _ = std::fs::remove_dir_all(&root);
}

/// 刷新日志命令只在焦点位于日志视图时可用，且在两套预设中按平台绑定（macOS `⌘R`、其他系统 `F5`）。
#[test]
fn git_refresh_log_action_scoped_to_log_view_and_bound_in_presets() {
    use crate::keymap::{Action, Context, KeyCode, Lookup, Mods, Os, Preset, Stroke, lookup};

    // 两套预设在 macOS 上以 `⌘R`、Windows/Linux 上以 `F5` 绑定到编辑区范围，且早于全局替换。
    let cmd_r = Stroke {
        key: KeyCode::Char('r'),
        mods: Mods::META,
    };
    let f5 = Stroke {
        key: KeyCode::F(5),
        mods: Mods::NONE,
    };
    for preset in [Preset::Idea, Preset::VsCode, Preset::Eclipse] {
        let mac = preset.bindings(Os::Mac);
        let Lookup::Run(actions) = lookup(&mac, cmd_r, None, Context::Editor) else {
            panic!("expected cmd+r to resolve in Editor context for {preset:?}");
        };
        assert_eq!(actions.first(), Some(&Action::GitRefreshLog));
        assert!(
            !matches!(
                lookup(&mac, cmd_r, None, Context::Terminal),
                Lookup::Run(ref a) if a.contains(&Action::GitRefreshLog)
            ),
            "GitRefreshLog should not fire in Terminal"
        );

        let win = preset.bindings(Os::Windows);
        // VS Code 方案的 `F5` 在日志视图之外开始调试。
        let mut expected = vec![Action::GitRefreshLog];
        if preset == Preset::VsCode {
            expected.push(Action::StartDebugging);
        }
        assert_eq!(
            lookup(&win, f5, None, Context::Editor),
            Lookup::Run(expected)
        );
    }

    let Some((mut app, root)) = history_app("git-log-refresh-shortcut", 2, false) else {
        return;
    };
    assert!(show_all_log(&mut app));
    app.set_focus(app.log_focus());
    assert!(app.action_available(Action::GitRefreshLog));

    // 在外部新增提交和工作树后，执行刷新日志命令应同时更新提交列表与工作树列表。
    let before_commits = app.log_view().unwrap().commits.len();
    git_in(
        &root,
        &[
            "-c",
            "user.name=Tester",
            "-c",
            "user.email=tester@example.com",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "refresh-check",
        ],
    );
    let wt_dir = root.with_file_name(format!(
        "{}-wt",
        root.file_name().unwrap().to_string_lossy()
    ));
    git_in(
        &root,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "wt-refresh",
            wt_dir.to_str().unwrap(),
            "HEAD",
        ],
    );
    assert!(app.run_action(Action::GitRefreshLog));
    assert_eq!(app.log_view().unwrap().commits.len(), before_commits + 1);
    assert!(
        app.git
            .worktrees
            .iter()
            .any(|w| w.branch() == Some("wt-refresh"))
    );

    // 焦点移入筛选框、终端或普通文件标签后，刷新日志命令不可用。
    app.set_focus(Focus::LogFilter);
    assert!(!app.action_available(Action::GitRefreshLog));
    app.set_focus(Focus::Terminal);
    assert!(!app.action_available(Action::GitRefreshLog));
    assert!(app.run_action(Action::NewFile));
    app.set_focus(Focus::Editor);
    assert!(!app.action_available(Action::GitRefreshLog));

    let _ = std::fs::remove_dir_all(&wt_dir);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn reloading_log_keeps_a_selected_commit_beyond_the_first_batch() {
    use std::fmt::Write as _;
    use std::io::Write;
    use std::process::Stdio;

    let root = search_folder("git-log-refresh-selected-old");
    if !make_repo(&root) {
        return;
    }
    // 一次创建足以跨过日志分页边界的线性历史，避免为每条提交单独启动 Git。
    let mut history = String::new();
    for index in 0..510 {
        let message = format!("history-{index}");
        let timestamp = 1_700_000_000 + index;
        writeln!(
            history,
            "commit refs/heads/history-test\nmark :{}\ncommitter Tester <tester@example.com> {timestamp} +0000\ndata {}\n{message}",
            index + 1,
            message.len()
        )
        .unwrap();
        if index == 0 {
            history.push_str("from refs/heads/main\n");
        } else {
            writeln!(history, "from :{index}").unwrap();
        }
        history.push('\n');
    }
    history.push_str("reset refs/heads/main\nfrom :510\n\n");
    let mut import = Command::new(git_program())
        .arg("-C")
        .arg(&root)
        .args(["-c", "gc.auto=0", "-c", "maintenance.auto=false"])
        .args(["fast-import", "--quiet"])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    import
        .stdin
        .take()
        .unwrap()
        .write_all(history.as_bytes())
        .unwrap();
    assert!(import.wait().unwrap().success());
    git_in(&root, &["branch", "-D", "history-test"]);
    let Some((mut app, root)) = open_git_app(&root, false) else {
        return;
    };
    assert!(show_all_log(&mut app));
    let id = app.log_doc().unwrap().id;
    let deadline = Instant::now() + Duration::from_secs(20);
    while !app.log_view().is_some_and(|view| view.complete) {
        app.load_log(id);
        paint(&mut app);
        assert!(
            Instant::now() < deadline,
            "log history did not finish loading"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    let view = app.log_view().unwrap();
    let row = view.commits.len() - 6;
    let oid = view.commits[row].oid.clone();
    app.select_log_row(row);
    assert_eq!(
        app.log_view().and_then(|view| view.selected_oid()),
        Some(oid.as_str())
    );

    app.reload_log(id);
    let deadline = Instant::now() + Duration::from_secs(15);
    while app.log_view().and_then(|view| view.selected_oid()) != Some(oid.as_str()) {
        paint(&mut app);
        assert!(
            Instant::now() < deadline,
            "reload did not restore selected commit, target={oid}, current={:?}, rows={}, complete={}, error={:?}",
            app.log_view().and_then(|view| view.selected_oid()),
            app.log_view().map_or(0, |view| view.commits.len()),
            app.log_view().is_some_and(|view| view.complete),
            app.log_view().and_then(|view| view.error.as_deref())
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn log_image_diff_keeps_the_old_preview_when_the_new_image_is_corrupt() {
    let root = search_folder("git-log-image-diff");
    if !make_repo(&root) {
        return;
    }
    let path = root.join("image.png");
    write_png(
        &path,
        &Snapshot {
            pixels: vec![0xff_336699; 6],
            width: 3,
            height: 2,
        },
    )
    .unwrap();
    git_in(&root, &["add", "image.png"]);
    git_in(&root, &["commit", "-qm", "add image"]);
    fs::write(&path, b"invalid image").unwrap();
    git_in(&root, &["commit", "-qm", "break image", "--", "image.png"]);
    let Some((mut app, root)) = open_git_app(&root, false) else {
        return;
    };

    assert!(show_all_log(&mut app));
    let row = app
        .log_view()
        .unwrap()
        .commits
        .iter()
        .position(|commit| commit.subject == "break image")
        .unwrap();
    app.select_log_row(row);
    app.run_log_file_command(MenuCommand::GitShowDiff, 0, path.clone());
    let deadline = Instant::now() + Duration::from_secs(5);
    let view = loop {
        app.poll_git();
        if let Some(view) = app.editor.active().and_then(|doc| doc.diff.as_deref()) {
            break view;
        }
        assert!(Instant::now() < deadline, "image diff did not open");
        std::thread::sleep(Duration::from_millis(10));
    };
    let image = view.image.as_ref().unwrap();
    let old = image.sides[0].picture().unwrap();
    assert_eq!((old.width, old.height), (3, 2));
    assert!(matches!(
        &image.sides[1],
        winc_editor::diff_view::ImageSide::Unavailable(_)
    ));
    assert_eq!(view.file_path(), Some(path.as_path()));
    assert!(view.editable_path(0).is_none() && view.editable_path(1).is_none());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn single_file_window_can_open_git_file_history_without_opening_folder() {
    let root = search_folder("git-single-file-history");
    if !make_repo(&root) {
        return;
    }
    let file = root.join("src/example.rs");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, "fn one() {}\n").unwrap();
    git_in(&root, &["add", "src/example.rs"]);
    git_in(&root, &["commit", "-qm", "first example"]);
    fs::write(&file, "fn two() {}\n").unwrap();
    git_in(&root, &["add", "src/example.rs"]);
    git_in(&root, &["commit", "-qm", "second example"]);

    let mut app = blank_app(false);
    app.settings_toggle(Setting::GitModule);
    app.open_path(&file);
    assert!(app.editor.root().is_none());
    assert!(app.git.root.is_none());

    app.git_current_file_history();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        app.poll_log();
        if let Some(view) = app.log_view()
            && !view.commits.is_empty()
        {
            assert_eq!(view.commits[0].subject, "second example");
            assert!(view.commits.iter().any(|c| c.subject == "first example"));
            break;
        }
        assert!(
            Instant::now() < deadline,
            "single-file history did not load"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(app.editor.root().is_none());
    assert!(app.git.root.is_none());
    assert!(app.git.repositories.is_empty());

    // 仓库外单独打开的文件仍提示不在 Git 仓库中。
    let outside_dir = search_folder("git-single-file-outside");
    let outside_file = outside_dir.join("plain.txt");
    fs::write(&outside_file, "hello\n").unwrap();
    let mut outside = blank_app(false);
    outside.settings_toggle(Setting::GitModule);
    outside.open_path(&outside_file);
    outside.git_current_file_history();
    assert!(outside.log_view().is_none());
    assert!(outside.status.message.is_some());

    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&outside_dir);
}

/// 回归：日志面板隐藏期间发生提交或切分支时只标脏、不在后台重跑 `git log`，重新打开面板后立即刷新。
#[test]
fn hidden_log_defers_reload_until_reopened() {
    let Some((mut app, root)) = git_app("git-log-hidden-defer", false) else {
        return;
    };
    app.git.panel.docked = true;
    app.git_show_log();
    paint(&mut app);
    let initial_gen = app.log_view().unwrap().generation();
    let initial_oid = app.log_view().unwrap().commits[0].oid.clone();

    app.hide_git_panel();
    git_in(
        &root,
        &["commit", "-q", "--allow-empty", "-m", "隐藏期间新提交"],
    );
    app.git_refresh();
    paint(&mut app);
    // 面板隐藏期间 `reload_logs` 只标脏，不触发重新读取。
    assert_eq!(app.log_view().unwrap().generation(), initial_gen);
    assert_eq!(app.log_view().unwrap().commits[0].oid, initial_oid);

    // 重新打开面板后立刻触发刷新并显示最新提交。
    app.toggle_git_panel();
    paint(&mut app);
    let view = app.log_view().unwrap();
    assert!(view.generation() > initial_gen);
    assert_eq!(view.commits[0].subject, "隐藏期间新提交");

    let _ = fs::remove_dir_all(&root);
}

/// 回归：多仓库来回切换时直接恢复最近缓存的默认日志视图（无需重跑 `git log`），
/// 离开期间若有新提交则在后台状态刷新发现变化后自动重拉。
#[test]
fn switching_repositories_restores_cached_log_and_reloads_on_ref_change() {
    let Some((mut app, root_a)) = git_app("git-log-repo-cache-a", false) else {
        return;
    };
    git_in(
        &root_a,
        &["commit", "-q", "--allow-empty", "-m", "repo-a-1"],
    );
    git_in(&root_a, &["tag", "v1"]);

    let root_b = search_folder("git-log-repo-cache-b");
    if !make_repo(&root_b) {
        let _ = fs::remove_dir_all(&root_a);
        return;
    }
    git_in(
        &root_b,
        &["commit", "-q", "--allow-empty", "-m", "repo-b-1"],
    );

    app.git_refresh();
    app.git_show_log();
    paint(&mut app);
    assert_eq!(app.log_view().unwrap().commits[0].subject, "repo-a-1");

    // 切换到仓库 B 并加载完成。
    app.git_set_root(Some(root_b.clone()));
    paint(&mut app);
    assert_eq!(app.log_view().unwrap().commits[0].subject, "repo-b-1");

    // 切回仓库 A：未轮询后台即应命中缓存恢复提交且未启动新抓取。
    app.git_set_root(Some(root_a.clone()));
    let restored = app.log_view().unwrap();
    assert_eq!(restored.root.as_deref(), Some(root_a.as_path()));
    assert!(!restored.is_loading());
    assert_eq!(restored.commits[0].subject, "repo-a-1");
    let gen_after_restore = restored.generation();

    // 后台状态与引用刷新完成后，因仓库 A 未发生变化，不应触发多余重拉。
    paint(&mut app);
    assert_eq!(app.log_view().unwrap().generation(), gen_after_restore);

    // 再次切到 B，离开期间在 A 上产生新提交，切回 A 后状态刷新应自动重拉出最新提交。
    app.git_set_root(Some(root_b.clone()));
    paint(&mut app);
    git_in(
        &root_a,
        &["commit", "-q", "--allow-empty", "-m", "repo-a-2"],
    );
    app.git_set_root(Some(root_a.clone()));
    paint(&mut app);
    let updated = app.log_view().unwrap();
    assert_eq!(updated.commits[0].subject, "repo-a-2");

    // 隐藏面板期间在 A 上产生新提交（标脏）后再切仓往返，不得将已过期的脏视图写入缓存。
    app.git.panel.docked = true;
    app.hide_git_panel();
    git_in(
        &root_a,
        &["commit", "-q", "--allow-empty", "-m", "repo-a-3"],
    );
    app.git_refresh();
    paint(&mut app);
    app.git_set_root(Some(root_b.clone()));
    paint(&mut app);
    app.git_set_root(Some(root_a.clone()));
    paint(&mut app);
    app.toggle_git_panel();
    paint(&mut app);
    assert_eq!(app.log_view().unwrap().commits[0].subject, "repo-a-3");

    let _ = fs::remove_dir_all(&root_a);
    let _ = fs::remove_dir_all(&root_b);
}
