//! 居中容器：把纵排各行中同一排的行作为整体，横向居中到容器的内容范围内。

use super::*;

/// 把 `rows` 中纵坐标相同的相邻行视为一排，按这一排占的横向范围居中到起点为 `x`、宽 `width` 的
/// 范围内。高度为零的行和激活范围不参与，宽度已占满的一排不移动。
pub(super) fn rows(rows: &mut [PageRow], (x, width): (f32, f32)) {
    let movable = |row: &PageRow| row.h > 0.0 && !matches!(row.kind, RowKind::Activation(_));
    let mut start = 0;
    while start < rows.len() {
        if !movable(&rows[start]) {
            start += 1;
            continue;
        }
        let top = rows[start].y;
        let mut end = start + 1;
        while end < rows.len() && (rows[end].y == top || !movable(&rows[end])) {
            end += 1;
        }
        let line = &mut rows[start..end];
        let (mut left, mut right) = (f32::MAX, f32::MIN);
        for row in line.iter().filter(|row| movable(row)) {
            left = left.min(row.x);
            right = right.max(row.x + row.w);
        }
        let shift = x + ((width - (right - left)) / 2.0).floor() - left;
        if shift > 0.0 {
            for row in line.iter_mut().filter(|row| movable(row)) {
                row.x += shift;
            }
        }
        start = end;
    }
}
