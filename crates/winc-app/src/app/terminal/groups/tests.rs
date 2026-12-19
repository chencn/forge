//! 分栏的数据：各栏的位置、换栏、加栏、去掉空栏和按排列顺序找标签。

use super::*;

/// 编号为 `id` 的空标签。
fn tab(id: u16) -> TermTab {
    let size = Size {
        cols: 80,
        rows: 24,
        width: 0,
        height: 0,
    };
    TermTab::new(id, size)
}

/// 各栏的标签编号，按排列顺序；正在用的一栏的标签在 `tabs` 里。
fn ids(t: &TerminalPanel) -> Vec<Vec<u16>> {
    (0..t.group_count())
        .map(|at| t.group_tabs(at).iter().map(|tab| tab.id).collect())
        .collect()
}

/// 面板里有标签 1、2，正在用的是第一栏。
fn panel() -> TerminalPanel {
    TerminalPanel {
        tabs: vec![tab(1), tab(2)],
        ..TerminalPanel::default()
    }
}

#[test]
fn swapping_groups_keeps_each_groups_tabs_and_active_tab() {
    let mut t = panel();
    t.active = 1;
    t.insert_group(1, Dock::Primary);
    t.place_tab(1, tab(3), None);
    t.place_tab(1, tab(4), None);
    assert_eq!(ids(&t), [vec![1, 2], vec![3, 4]]);
    assert_eq!(t.tab().map(|tab| tab.id), Some(2));

    t.swap_group(1);
    assert_eq!(t.group_at, 1);
    assert_eq!(t.tab().map(|tab| tab.id), Some(4));
    assert_eq!(ids(&t), [vec![1, 2], vec![3, 4]]);
    t.swap_group(0);
    assert_eq!(t.tab().map(|tab| tab.id), Some(2));
    assert_eq!(t.tab_count(), 4);
    assert_eq!(t.group_of(3), Some(1));
    assert_eq!(t.group_of(9), None);
}

#[test]
fn an_emptied_focused_group_hands_focus_to_its_neighbour() {
    let mut t = panel();
    t.insert_group(1, Dock::Primary);
    t.place_tab(1, tab(3), None);
    t.insert_group(2, Dock::Primary);
    t.place_tab(2, tab(4), None);
    t.swap_group(1);
    t.tabs.clear();
    assert!(t.drop_empty_groups());
    // 改用前面一栏，空了的那一栏去掉，其余的位置跟着前移。
    assert_eq!(ids(&t), [vec![1, 2], vec![4]]);
    assert_eq!(t.group_at, 0);

    // 只剩一栏时不再分栏。
    t.swap_group(1);
    t.tabs.clear();
    assert!(t.drop_empty_groups());
    assert!(t.groups.is_empty());
    assert_eq!(ids(&t), [vec![1, 2]]);
}
