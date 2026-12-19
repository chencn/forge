//! 解析器的测试：寄存器、次数、操作符、动作、文本对象的组合，等待后续按键、取消与无效序列。

use super::*;
use crate::key::notation;

/// 在 `mode` 下把 `keys`（按键记法）依次交给一个新的解析器，返回每个按键的结果。
fn feed(mode: Mode, keys: &str) -> Vec<Outcome> {
    let mut parser = Parser::default();
    (notation::parse(keys).into_iter())
        .map(|key| parser.feed(mode, key))
        .collect()
}

/// 返回 `keys` 在 `mode` 下解析出的唯一一条命令；此前的每个按键都必须是等待后续按键。
fn command(mode: Mode, keys: &str) -> Command {
    let outcomes = feed(mode, keys);
    let (last, pending) = outcomes.split_last().expect("按键序列不能为空");
    assert!(
        pending.iter().all(|o| *o == Outcome::Pending),
        "{keys}：{outcomes:?}"
    );
    match last {
        Outcome::Command(command) => *command,
        other => panic!("{keys}：最后一个按键的结果是 {other:?}"),
    }
}

/// 返回 `keys` 在普通模式下解析出的命令。
fn normal(keys: &str) -> Command {
    command(Mode::Normal, keys)
}

#[test]
fn counts_saturate_at_the_limit() {
    assert_eq!(normal("999999999x").count, Some(MAX_COUNT));
    assert_eq!(normal("1000000000x").count, Some(MAX_COUNT));
    assert_eq!(normal("99999999999999999999999x").count, Some(MAX_COUNT));
    assert_eq!(normal("99999d99999w").count, Some(MAX_COUNT));
    assert_eq!(normal("99999999x").count, Some(99_999_999));
}
