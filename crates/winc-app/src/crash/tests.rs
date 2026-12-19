//! `crash` 的测试：日志内容的格式、信息长度上限，以及日志过大时的轮换。

use super::*;

#[test]
fn long_messages_are_cut_on_a_character() {
    let text = entry(0, "main", "a", &"中".repeat(MAX_MESSAGE + 10));
    assert_eq!(text.matches('中').count(), MAX_MESSAGE);
}
