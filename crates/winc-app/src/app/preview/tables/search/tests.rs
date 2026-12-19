//! `TableSearch` 的测试：按单元格计数、上一处/下一处与绕回、筛选后的显示行、正则错误。

use std::time::Duration;

use super::*;
use winc_preview::table::read_delimited;

fn key(query: &str) -> TableSearchKey {
    TableSearchKey {
        doc: DocumentId(1),
        revision: 1,
        table: 0,
        sheet: 0,
        generation: 0,
        query: query.to_owned(),
        case_sensitive: false,
        whole_word: false,
        regex: false,
    }
}

/// 在样例表上查找 `query`，一次扫描完。
fn search(query: &str) -> TableSearch {
    let sheet = read_delimited("Name,City\nAlice,Paris\nBob,Paris\nCarol,Berlin\n", false);
    let mut search = TableSearch::default();
    search.update(key(query), &sheet, None, Duration::from_secs(1));
    search
}

#[test]
fn matches_count_cells_and_wrap_in_both_directions() {
    let mut search = search("paris");
    assert!(search.is_complete());
    assert_eq!(search.matches(), &[(1, 1), (2, 1)]);
    assert_eq!(search.total(), 2);

    // 从表头开始：第一处；同一格再按「下一处」离开这一格。
    assert_eq!(search.next_from((0, 0), false), Some(0));
    assert_eq!(search.current_match(), Some((1, 1)));
    assert_eq!(search.next_from((1, 1), false), Some(1));
    assert_eq!(search.next_from((2, 1), false), Some(0));

    // 反向：选区之前的最后一处，到开头时绕回末尾。
    assert_eq!(search.next_from((2, 1), true), Some(0));
    assert_eq!(search.next_from((0, 0), true), Some(1));
}

#[test]
fn visible_rows_are_the_only_ones_searched() {
    let sheet = read_delimited("Name,City\nAlice,Paris\nBob,Paris\n", false);
    let mut search = TableSearch::default();
    // 只看表头和第 2 行数据（Bob）。
    search.update(key("paris"), &sheet, Some(&[0, 2]), Duration::from_secs(1));
    assert_eq!(search.matches(), &[(1, 1)]);
}

#[test]
fn bad_regex_reports_an_error_and_finds_nothing() {
    let sheet = read_delimited("A\n1\n", false);
    let mut search = TableSearch::default();
    let mut bad = key("(");
    bad.regex = true;
    search.update(bad, &sheet, None, Duration::from_secs(1));
    assert!(search.error().is_some());
    assert!(search.matches().is_empty());
    assert!(search.is_complete());
}
