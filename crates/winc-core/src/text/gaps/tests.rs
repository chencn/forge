//! 带虚拟宽度的列换算与自动换行的测试。

use ropey::Rope;

use super::*;

/// 光标位置不含该列之前的虚拟宽度；字符绘制在虚拟宽度之后，制表位从虚拟宽度之后算起；点击
/// 虚拟内容落在其后字符的列上；三种换算的结果一致。
#[test]
fn gapped_cells_place_carets_before_the_gap() {
    let text = Rope::from_str("a\t中b");
    let line = text.slice(..);
    let chars: Vec<char> = line.chars().collect();
    // 第 1 列（制表符）之前 2 列，第 3 列（`b`）之前 3 列，行尾 4 列。
    let gaps = Gaps(&[(1, 2), (3, 3), (4, 4)]);
    let cells = prefix_cells_gapped(&chars, 4, gaps);
    // `a` 占 0；提示占 1..3，制表符从 3 排到制表位 4；`中` 占 4..6；提示占 6..9，`b` 占 9。
    assert_eq!(cells, [0, 1, 4, 6, 10]);
    for (col, &cell) in cells.iter().enumerate() {
        assert_eq!(col_to_cell_gapped(line, col, 4, gaps), cell, "列 {col}");
    }
    let layout = Gapped {
        rule: CellRule::plain(4),
        gaps,
    };
    for (cell, col) in [
        (0, 0),
        (1, 1),
        (2, 1),
        (3, 1),
        (5, 2),
        (6, 3),
        (8, 3),
        (9, 3),
        (10, 4),
        (20, 4),
    ] {
        assert_eq!(layout.cell_to_col(line, cell), col, "显示列 {cell}");
    }
    assert_eq!((gaps.at(3), gaps.at(2), gaps.before(4)), (3, 0, 5));
    assert_eq!(
        prefix_cells_gapped(&chars, 4, Gaps::NONE),
        crate::text::prefix_cells(&chars, 4)
    );
}
