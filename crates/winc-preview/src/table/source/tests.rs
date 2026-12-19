//! 数据行与源文本行的对应、字段起点的测试。

use super::*;

/// 字段的起点与读表的规则相同：引号只在开头时括起字段，括起的分隔符不分列。
#[test]
fn fields_are_found_by_column_and_by_offset() {
    let line = "1,\"a, \"\"b\"\"\",x\"y,z";
    let start = |column| field_start(line.chars(), ',', column);
    assert_eq!(
        (start(0), start(1), start(2), start(3)),
        (Some(0), Some(2), Some(13), Some(17))
    );
    assert_eq!(start(4), None);
    let at = |offset| field_at(line.chars(), ',', offset);
    assert_eq!(
        (at(0), at(1), at(2), at(12), at(13), at(17), at(99)),
        (0, 0, 1, 1, 2, 3, 3)
    );

    // 不在引号内的行尾结束这行数据；引号内的换行不结束。
    let quoted = "\"a\nb\",c\nnext,d";
    assert_eq!(field_start(quoted.chars(), ',', 1), Some(6));
    assert_eq!(field_start(quoted.chars(), ',', 2), None);
}
