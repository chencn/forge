//! `graph` 模块的测试：直线历史、分支与合并、多父提交、车道复用与分批推算的一致性。

use super::*;

/// 只列出部分提交时连到最近的列出祖先：跨过提交的连线标记出来，能经另一条线到达的不单独画。
#[test]
fn filtered_history_links_the_nearest_shown_ancestors() {
    // `m` 把分支 `f` 合并进主线 `b`，`f` 与 `b` 都从 `a` 分出。
    let history = [
        ("c", vec!["m"]),
        ("m", vec!["b", "f"]),
        ("f", vec!["a"]),
        ("b", vec!["a"]),
        ("a", vec![]),
    ];
    let link = |oid: &str, skips| Link {
        oid: oid.to_owned(),
        skips,
    };
    let found = links(&history, &["c", "b", "a"].into_iter().collect());
    // `a` 是 `b` 的祖先，`c` 只连到 `b`。
    assert_eq!(found["c"], [link("b", true)]);
    assert_eq!(found["b"], [link("a", false)]);
    assert_eq!(found["a"], []);
    // 两个互不包含的祖先各连一条。
    let found = links(&history, &["c", "b", "f"].into_iter().collect());
    assert_eq!(found["c"], [link("b", true), link("f", true)]);

    let mut graph = Graph::new();
    let row = graph.push_links("c", &found["c"]);
    assert!(row.down.iter().all(|s| s.skips));
}
