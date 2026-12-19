//! 超长行的测试：展开后的列换算、按列读取、随修改移动，以及换行时按整行断开。

use winc_core::{Lines, Selection};

use crate::document::Document;
use crate::{Command, DocumentId};

#[test]
fn the_column_index_grows_as_needed_and_follows_edits() {
    // 第 0、2 行各 400 001 个字符，中间有一个宽字符。
    let long = format!("{}中{}", "x".repeat(200_000), "y".repeat(200_000));
    let mut doc = Document::from_text(DocumentId(1), &format!("{long}\nshort\n{long}\n"));
    doc.show_whole_lines(true);
    let epoch = doc.long_lines_epoch();
    // 宽度先按每个字符一列估计，不扫描文字。
    assert_eq!(doc.whole_line_cells(0, 4), Some((400_001, false)));
    assert_eq!(doc.long_lines_epoch(), epoch);
    // 读取开头的列：只扫描到用到的位置，宽度仍是估计值。
    let span = doc.long_line_span(0, 0..300, 4).unwrap();
    assert_eq!((span.col, span.cell, span.ends), (0, 0, false));
    assert_eq!(doc.whole_line_cells(0, 4), Some((400_001, false)));
    assert!(doc.long_lines_epoch() > epoch);
    // 读取行尾的列：索引完整，宽度准确，比字符数多出宽字符的一列。
    assert!(doc.long_line_span(0, 400_000..400_100, 4).unwrap().ends);
    assert_eq!(doc.whole_line_cells(0, 4), Some((400_002, true)));

    // 修改第 2 行：第 0 行的索引保留，第 2 行的重新建立。
    doc.long_line_span(2, 400_000..400_100, 4).unwrap();
    doc.selection = Selection::point(doc.text().line_start(2));
    doc.execute(Command::Insert("z".into()), 10, 4);
    assert_eq!(doc.whole_line_cells(0, 4), Some((400_002, true)));
    assert_eq!(doc.whole_line_cells(2, 4), Some((400_002, false)));
    assert_eq!(doc.col_to_cell(2, 400_002, 4), 400_003);
    // 在第 1 行之后插入一行：其后的索引随行号移动。
    doc.selection = Selection::point(doc.text().line_end(1));
    doc.execute(Command::Insert("\nnew".into()), 10, 4);
    assert_eq!(doc.whole_line_cells(3, 4), Some((400_003, true)));
    assert_eq!(doc.whole_line_cells(2, 4), None);
}

#[test]
fn emoji_sequences_across_an_index_record_map_like_short_lines() {
    // 列索引每 1024 个字符记录一次：序列跨在记录处时，其后的字符仍按序列计。第一处的修饰符、
    // 第二处的键帽（前面是 ASCII 数字）、第三处连接符之后的字符都落在记录之后。
    let long = format!(
        "{}👍\u{1f3fd}{}1\u{fe0f}\u{20e3}{}👨\u{200d}👩{}",
        "x".repeat(1023),
        "y".repeat(1022),
        "z".repeat(1019),
        "w".repeat(40_000),
    );
    let mut doc = Document::from_text(DocumentId(1), &format!("short\n{long}\nlast\n"));
    let cols = [
        0, 1023, 1024, 1025, 2047, 2048, 2049, 2050, 3069, 3071, 3072, 3073, 9000,
    ];
    let naive: Vec<usize> = cols
        .iter()
        .map(|&col| winc_core::text::col_to_cell(doc.text().line_content(1).slice(), col, 4))
        .collect();
    // 三个序列各占 2 列：键帽和连接符组合各 3 个字符，合计比字符数少 2 列。
    assert_eq!(naive[12], 9000 - 2);
    doc.show_whole_line(1);
    for (&col, &cells) in cols.iter().zip(&naive) {
        assert_eq!(doc.col_to_cell(1, col, 4), cells, "{col}");
    }
    // 从显示列换回来时落在序列之后的字符上。
    assert_eq!(doc.cell_to_col(1, naive[12], 4), 9000);
}
