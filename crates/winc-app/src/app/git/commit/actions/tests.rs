//! 提交与回滚的测试：在指定仓库提交完成之后收下结果。

use super::*;

impl App {
    /// 测试用：在 `root` 里提交好了，收下结果。
    pub(in crate::app) fn committed_in(&mut self, root: &Path) {
        let outcome = Outcome::Committed(Ok("abc1234".into()), "msg".into(), root.into(), false);
        let _ = self.git.commit.results.0.send(outcome);
        self.poll_commit();
    }
}

/// `git` 没有写入冲突标记的冲突文件，勾选式和暂存区视图都先询问，取消以后不提交。
#[test]
fn unmarked_conflicts_are_not_committed_without_asking() {
    for staging in [false, true] {
        let mut app = App::for_test(Default::default(), Default::default());
        let root = std::env::temp_dir().join("winc-unmarked-conflict");
        let path = root.join("image.png");
        app.git.root = Some(root);
        app.git.status = Some(Status {
            entries: vec![Entry {
                path: path.clone(),
                from: None,
                staged: None,
                unstaged: Some(Change::Conflicted),
                is_dir: false,
                is_submodule: false,
            }],
            unmarked: [path].into(),
            operation: Some(Operation::Merge),
            ..Status::default()
        });
        app.git.commit.set_staging(staging);
        app.git.commit.message.set_text("merge");
        app.git_commit();
        assert!(app.overlays.alert.take().is_some());
        assert!(!app.git.commit.busy);
        app.unmarked_confirmed(None);
        assert!(!app.git.commit.busy && !app.git.commit.pending());
    }
}

/// 恢复已删除的文件会删除占用原处的其他文件，这些文件没有选中时不能回滚。
#[test]
fn rollback_spares_unselected_files_in_the_way() {
    let root = std::env::temp_dir().join("winc-rollback-occupied");
    let at = |name: &str| root.join(name);
    let status = Status {
        entries: vec![Entry {
            path: at("a/new"),
            from: None,
            staged: None,
            unstaged: Some(Change::Untracked),
            is_dir: false,
            is_submodule: false,
        }],
        ignored: vec![at("build"), at("old")],
        ..Status::default()
    };
    let occupied = |wanted: &[&str], target: &str| {
        let wanted: Vec<PathBuf> = wanted.iter().map(|name| at(name)).collect();
        occupied_by(&status, &wanted.iter().collect(), [&*at(target)].into())
    };
    assert_eq!(occupied(&["a"], "a"), Some(at("a/new")));
    assert_eq!(occupied(&["a", "a/new"], "a"), None);
    assert_eq!(occupied(&["a/new/b"], "a/new/b"), Some(at("a/new")));
    assert_eq!(occupied(&["renamed"], "old"), Some(at("old")));
    assert_eq!(occupied(&["build/x"], "build/x"), None);
}
