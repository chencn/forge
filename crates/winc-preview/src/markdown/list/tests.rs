use super::split_list_items;

#[test]
fn splits_only_at_sibling_markers() {
    let text = "- 甲\n  - 甲一\n  - 甲二\n- 乙\n";
    let chunks: Vec<&str> = split_list_items(text)
        .unwrap()
        .ranges
        .iter()
        .map(|r| &text[r.clone()])
        .collect();
    assert_eq!(chunks, ["- 甲\n  - 甲一\n  - 甲二\n", "- 乙\n"]);

    let text = "- [ ] 甲\n- [x] 乙\n";
    assert_eq!(split_list_items(text).unwrap().ranges.len(), 2);

    // 围栏代码块里看起来像列表项的行不切分。
    let text = "- 甲\n  ```\n  - 不是项\n  ```\n- 乙\n";
    let chunks: Vec<&str> = split_list_items(text)
        .unwrap()
        .ranges
        .iter()
        .map(|r| &text[r.clone()])
        .collect();
    assert_eq!(chunks, ["- 甲\n  ```\n  - 不是项\n  ```\n", "- 乙\n"]);

    assert!(split_list_items("1. 甲\n").is_none());
    assert!(split_list_items("- 甲\n").is_none());
}
