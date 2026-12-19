//! `wrap` 模块的测试：空白与标点处的断行、中日韩文字的断行禁则，
//! 以及行内位置与显示列的换算。

use super::*;

fn split(text: &str, width: usize) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let b = breaks(&chars, width, 4);
    (0..b.rows())
        .map(|r| chars[b.range(r, chars.len())].iter().collect())
        .collect()
}

#[test]
fn code_breaks_after_punctuation_and_positions_map_back() {
    let parts = split("call(alpha,beta,gamma)", 12);
    assert_eq!(parts.concat(), "call(alpha,beta,gamma)");
    assert!(parts.iter().all(|p| p.chars().count() <= 12));
    assert_eq!(parts[0], "call(alpha,");

    let text = "  aaaa bbbb cccc";
    let chars: Vec<char> = text.chars().collect();
    let b = breaks(&chars, 8, 4);
    assert_eq!(b.starts, vec![7, 12]);
    assert_eq!((b.row_of(6), b.row_of(7), b.row_of(15)), (0, 1, 2));
    let slice = RopeSlice::from(text);
    // 第二段从缩进处（2 个显示列）开始。
    assert_eq!(cell_in_row(slice, &b, 7, 4), 2);
    assert_eq!(cell_in_row(slice, &b, 9, 4), 4);
    // 缩进超过行宽的一半时不缩进；行宽为 0 时按 1 处理，字符逐个硬断。
    assert_eq!(
        breaks(&"        abcdefgh".chars().collect::<Vec<_>>(), 10, 4).indent,
        0
    );
    assert_eq!(breaks(&['a', 'b'], 0, 4).rows(), 2);
}
