//! 日志标签数据的测试：重取时保留旧提交、换仓库时清空、同一时刻只有一个请求、批量递增、
//! 详情缓存的上限。

use super::*;

fn commit(oid: &str, parents: &[&str]) -> Commit {
    Commit {
        oid: oid.to_owned(),
        parents: parents.iter().map(|p| (*p).to_owned()).collect(),
        author: String::new(),
        email: String::new(),
        time: 0,
        committed: 0,
        repository: None,
        local: String::new(),
        committed_local: None,
        refs: Vec::new(),
        subject: oid.to_owned(),
        links: None,
    }
}

/// 取一批并交回 `commits`（返回交回结果 `Arrival`，供断言判断）。
fn load(view: &mut LogView, commits: Vec<Commit>) -> Arrival {
    let request = view.begin().expect("应当发出请求");
    view.finish(request.generation, Ok(commits))
}

#[test]
fn another_repository_starts_over_and_drops_the_running_request() {
    let mut view = LogView::new();
    load(&mut view, vec![commit("b", &["a"]), commit("a", &[])]);
    view.selected = Some(0);
    view.details = Some(Details {
        oid: "b".into(),
        ..Details::default()
    });
    view.query.text = "fix".into();
    view.compare = Some(Compare::default());
    view.reset();
    let running = view.begin().unwrap();
    let request = view.compare_request;

    view.restart(Some("/other".into()), vec!["main".into()]);
    assert!(view.commits.is_empty() && !view.stale);
    assert!(view.selected.is_none() && view.details.is_none() && view.compare.is_none());
    assert_eq!(view.root.as_deref(), Some(std::path::Path::new("/other")));
    assert_eq!(view.query.branches, ["main"]);
    assert!(view.query.text.is_empty());
    assert_ne!(view.compare_request, request);

    // 旧仓库的那一批交回来时作废，按新仓库再取一次。
    assert_eq!(view.begin(), None);
    let late = vec![commit("old", &[])];
    assert_eq!(view.finish(running.generation, Ok(late)), Arrival::Refetch);
    assert!(view.commits.is_empty());
    assert!(view.begin().is_some());
}
