//! 按键的归并与按键记法的测试。

use super::notation::parse;

#[test]
fn parsing_reads_a_bounded_distance_after_each_bracket() {
    // 每个 `<` 之后最多向后读取固定的长度，全是 `<` 的长文本在线性时间内解析完。
    let text = "<".repeat(200_000);
    assert_eq!(parse(&text).len(), 200_000);
    let text = "<C-".repeat(100_000);
    assert_eq!(parse(&text).len(), 300_000);
}
