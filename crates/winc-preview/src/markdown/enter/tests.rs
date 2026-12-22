//! `enter` 的测试：回车拆分段落、续写和结束列表与引用、闭合围栏，退格逐个删除标记，Tab
//! 嵌套列表项。

use super::*;

/// 在 `before` 末尾按删除键，返回修改后的行；按普通删除处理时返回 `None`。
fn delete(before: &str) -> Option<String> {
    let edit = backspace(before)?;
    Some(format!(
        "{}{}",
        &before[..before.len() - edit.before],
        edit.text
    ))
}

#[test]
fn backspace_removes_one_marker() {
    assert_eq!(delete("- [ ] ").as_deref(), Some("- "));
    assert_eq!(delete("- [x]").as_deref(), Some("- "));
    assert_eq!(delete("- ").as_deref(), Some("  "));
    assert_eq!(delete("  10. ").as_deref(), Some("      "));
    assert_eq!(delete("> - ").as_deref(), Some(">   "));
    assert_eq!(delete("> ").as_deref(), Some(""));
    assert_eq!(delete("> > ").as_deref(), Some("> "));
    assert_eq!(delete("## ").as_deref(), Some(""));
    assert_eq!(delete("> # ").as_deref(), Some("> "));
    assert_eq!(delete("- ### ").as_deref(), Some("- "));
    assert_eq!(delete("#"), None);
    assert_eq!(delete("####### "), None);
    assert_eq!(delete("# 标"), None);
    // 光标前还有文字、只有缩进、或为空行时按普通删除处理。
    assert_eq!(delete("- 甲"), None);
    assert_eq!(delete("  "), None);
    assert_eq!(delete(""), None);
    assert_eq!(delete("**"), None);
}

#[test]
fn task_shorthands_become_task_items_on_space() {
    let run = |before: &str, after: &str| {
        task(before, after).map(|e| {
            format!(
                "{}{}|{}",
                &before[..before.len() - e.before],
                e.text,
                &after[e.after..]
            )
        })
    };
    assert_eq!(run("[]", "").as_deref(), Some("- [ ] |"));
    assert_eq!(run("-[]", "").as_deref(), Some("- [ ] |"));
    assert_eq!(run("- []", "").as_deref(), Some("- [ ] |"));
    assert_eq!(run("1. []", " 文字").as_deref(), Some("1. [ ] | 文字"));
    // 完整的 `- [ ]` 之后输入空格即为任务项，不需要替换。
    assert_eq!(run("- [ ]", ""), None);
    assert_eq!(run("> 【】", "").as_deref(), Some("> - [ ] |"));
    // 括号配对把右括号补在光标之后：连同右括号一起替换。
    assert_eq!(run("- [", "]").as_deref(), Some("- [ ] |"));
    assert_eq!(run("  *[", "]后").as_deref(), Some("  * [ ] |后"));
    // 已经是任务项、不在行首、后面是链接时不处理。
    assert_eq!(run("- [ ] ", ""), None);
    assert_eq!(run("文字 []", ""), None);
    assert_eq!(run("[x]", "(网址)"), None);
}

#[test]
fn renumber_shifts_nested_subitems_when_marker_width_changes() {
    let below = ["9. parent", "   - child 1", "   - child 2"];
    assert_eq!(
        renumber("9. inserted", below.iter().copied()),
        vec![
            (0, 0..1, "10".into()),
            (1, 0..0, " ".into()),
            (2, 0..0, " ".into()),
        ]
    );
    let shrink = ["10. parent", "    - child 1"];
    assert_eq!(
        renumber("8. remaining", shrink.iter().copied()),
        vec![(0, 0..2, "9".into()), (1, 0..1, String::new())]
    );
}
