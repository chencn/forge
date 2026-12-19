//! 命令表的测试：记录的写法、各模式下的前缀关系，以及前缀树的查找。

use super::*;
use crate::key::{Key, notation};

/// 在 `mode` 的前缀树中依次查找 `keys`，返回最后一步的结果。
fn walk(mode: Mode, keys: &str) -> Lookup {
    let table = Table::get();
    let mut node = ROOT;
    let mut last = Lookup::None;
    for key in notation::parse(keys) {
        last = table.step(mode, node, key);
        match last {
            Lookup::Prefix(next) => node = next,
            Lookup::Entry(_) | Lookup::None => node = ROOT,
        }
    }
    last
}

/// 返回 `mode` 下 `keys` 匹配的记录的种类。
fn kind(mode: Mode, keys: &str) -> Option<Kind> {
    match walk(mode, keys) {
        Lookup::Entry(index) => Table::get().entry(index).map(|e| e.kind),
        _ => None,
    }
}

#[test]
fn lookups_walk_multi_key_sequences_and_reject_unknown_keys() {
    let table = Table::get();
    assert!(matches!(walk(Mode::Normal, "g"), Lookup::Prefix(_)));
    assert_eq!(
        kind(Mode::Normal, "gg"),
        Some(Kind::Motion(Motion::FirstLine))
    );
    assert_eq!(
        kind(Mode::Normal, "ge"),
        Some(Kind::Motion(Motion::WordEndBackward))
    );
    assert_eq!(walk(Mode::Normal, "gZ"), Lookup::None);
    assert_eq!(walk(Mode::Normal, "\\"), Lookup::None);
    assert_eq!(
        kind(Mode::Normal, "<Left>"),
        Some(Kind::Motion(Motion::Left))
    );
    assert_eq!(walk(Mode::Normal, "<S-Home>"), Lookup::None);

    // 越界的节点与下标不 panic。
    assert_eq!(
        table.step(Mode::Normal, u16::MAX, Key::char('g')),
        Lookup::None
    );
    assert!(table.entry(u16::MAX).is_none());
    assert!(table.keys(u16::MAX).is_empty());
    let index = u16::try_from(ENTRIES.len() - 1).unwrap();
    assert_eq!(
        table.keys(index),
        notation::parse(ENTRIES[usize::from(index)].keys)
    );
}
