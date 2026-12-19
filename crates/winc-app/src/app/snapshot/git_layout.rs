//! Git 更改列表的跨平台显示模式测试，不依赖外部 Git 进程。

use super::*;
use winc_editor::git::{Change, Entry, Status};

/// 暂存区视图按暂存区和工作区分组；切换视图只改变分组，不改变仓库状态。
#[test]
fn staging_groups_partition_index_and_worktree_changes() {
    use crate::app::CommitGroup::{Changes, Conflicts, Staged, Untracked};

    let folder = sample_folder("git-staging-groups");
    let mut app = app_with(&folder, false);
    let root = app.editor.root().unwrap().to_path_buf();
    let status = Status {
        entries: [
            ("src/added.rs", Some(Change::Added), None),
            ("src/modified.rs", None, Some(Change::Modified)),
            (
                "src/partial.rs",
                Some(Change::Modified),
                Some(Change::Modified),
            ),
            ("src/untracked.rs", None, Some(Change::Untracked)),
            ("src/conflict.rs", None, Some(Change::Conflicted)),
        ]
        .into_iter()
        .map(|(path, staged, unstaged)| Entry {
            path: root.join(path),
            from: None,
            staged,
            unstaged,
            is_dir: false,
        })
        .collect(),
        ..Status::default()
    };
    app.git.root = Some(root);
    app.git.status = Some(status.clone());
    app.settings_toggle(Setting::GitStagingArea);

    let rows = app.commit_rows();
    assert_eq!(rows.group(Staged), [0, 2]);
    assert_eq!(rows.group(Changes), [1, 2, 3]);
    assert_eq!(rows.group(Conflicts), [4]);
    assert!(rows.group(Untracked).is_empty());

    // 显式切回勾选式会重新分组，但不能改动暂存区或工作区的状态。
    app.settings_toggle(Setting::GitStagingArea);
    let rows = app.commit_rows();
    assert!(rows.group(Staged).is_empty());
    assert_eq!(rows.group(Changes), [0, 1, 2]);
    assert_eq!(rows.group(Untracked), [3]);
    assert_eq!(app.git.status.as_ref(), Some(&status));

    std::fs::remove_dir_all(&folder).unwrap();
}

/// Git 模块打开时，暂存区布局、提交全部前确认、树形显示未显式配置时默认开启；
/// 显式关闭仍优先，Git 关闭时保持原来的默认值。
#[test]
fn git_view_defaults_follow_the_git_module_switch() {
    let folder = sample_folder("git-view-defaults");
    let mut app = app_with(&folder, false);

    // Git 关闭时的原默认值。
    assert!(!app.switch_on(Setting::GitStagingArea));
    assert!(app.switch_on(Setting::GitConfirmCommitAll));
    assert!(!app.switch_on(Setting::GitTree));
    assert!(!app.config.git_staging_area_on());
    assert!(app.config.git_confirm_commit_all_on());
    assert!(!app.config.git_commit_tree_on(false));
    assert!(app.config.git_commit_tree_on(true));

    // Git 打开后三项默认开启，状态里的平铺设置也不影响树形默认值。
    app.config.git_enabled = Some(true);
    app.state.commit_tree = false;
    app.apply_commit_layout();
    app.apply_staging_view();
    assert!(app.switch_on(Setting::GitStagingArea));
    assert!(app.switch_on(Setting::GitConfirmCommitAll));
    assert!(app.switch_on(Setting::GitTree));
    assert!(app.git.commit.staging());
    assert!(!app.git.commit.flat());

    // 显式关闭优先于 Git 打开后的默认值。
    app.config.git_commit_tree = Some(false);
    app.config.git_staging_area = Some(false);
    app.config.git_confirm_commit_all = Some(false);
    app.apply_commit_layout();
    app.apply_staging_view();
    assert!(!app.switch_on(Setting::GitTree));
    assert!(!app.switch_on(Setting::GitStagingArea));
    assert!(!app.switch_on(Setting::GitConfirmCommitAll));
    assert!(app.git.commit.flat());
    assert!(!app.git.commit.staging());

    // 配置中没有写时，Git 关闭后恢复原来的默认值。
    app.config.git_enabled = Some(false);
    app.config.git_commit_tree = None;
    app.config.git_staging_area = None;
    app.config.git_confirm_commit_all = None;
    assert!(!app.config.git_staging_area_on());
    assert!(app.config.git_confirm_commit_all_on());
    assert!(!app.config.git_commit_tree_on(false));

    std::fs::remove_dir_all(&folder).unwrap();
}
