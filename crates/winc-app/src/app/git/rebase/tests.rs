//! `rebase` 的测试：能否开始的判断和步骤的生成。

use super::*;

fn plan(names: &[&str]) -> RebasePlan {
    RebasePlan {
        base: Some("base".into()),
        commits: names
            .iter()
            .map(|name| RebaseCommit {
                oid: (*name).to_owned(),
                subject: (*name).to_owned(),
                message: (*name).to_owned(),
            })
            .collect(),
        pushed: 0,
    }
}

#[test]
fn dropping_everything_is_refused() {
    let mut form = RebaseForm::new(plan(&["a"]));
    form.rows[0].action = RebaseAction::Drop;
    assert!(form.problem("").is_some());
}

#[test]
fn steps_follow_the_list_order() {
    let mut form = RebaseForm::new(plan(&["a", "b"]));
    form.rows.swap(0, 1);
    form.rows[0].action = RebaseAction::Reword;
    form.rows[0].message = Some("new".into());
    let steps = form.steps();
    assert_eq!(steps[0].oid, "b");
    assert_eq!(steps[0].message.as_deref(), Some("new"));
    assert_eq!(steps[1].oid, "a");
    assert_eq!(steps[1].action, RebaseAction::Pick);
}
